//! Starts a transfer on the server, follows it to the phase a command waits for, and confirms or cancels it.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use marfa_core::CoreError;
use serde_json::Value;

use super::super::transfers::{cancel_request, confirm_request, show_request, start_request};
use crate::error::CliError;
use crate::interrupt;
use crate::remote::Remote;

const FIRST_WAIT: Duration = Duration::from_millis(100);
const LONGEST_WAIT: Duration = Duration::from_millis(1500);
/// How long a request that keeps dropping, or keeps being asked to wait, is sent again before the command gives up.
const RETRY_FOR: Duration = Duration::from_secs(120);
const SLICE: Duration = Duration::from_millis(50);

pub const ENDED: [&str; 4] = ["completed", "failed", "canceled", "expired"];

pub fn phase(transfer: &Value) -> &str {
    transfer
        .get("phase")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

pub fn ended(transfer: &Value) -> bool {
    ENDED.contains(&phase(transfer))
}

/// How long to wait before sending a request again, or `None` when another send would fare no better.
fn retry_wait(error: &CliError) -> Option<Option<Duration>> {
    match error {
        CliError::Core(core) if core.is_unreachable() => Some(core.retry_after()),
        CliError::Core(CoreError::Decoding(_)) => Some(None),
        CliError::Refused {
            status: 408 | 429 | 502 | 503 | 504,
            retry_after_seconds,
            ..
        } => Some(retry_after_seconds.map(Duration::from_secs)),
        _ => None,
    }
}

/// Sleeps in slices; with `watching`, a Ctrl-C ends the sleep early and answers true.
fn pause(wait: Duration, watching: bool) -> bool {
    let until = Instant::now() + wait;
    loop {
        if watching && interrupt::stop().load(Ordering::Acquire) {
            return true;
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return false;
        }
        std::thread::sleep(left.min(SLICE));
    }
}

pub enum Sent<T> {
    Answered(T),
    Stopped,
}

/// Sends a request that is safe to send again until it is answered: a dropped connection, a timeout, a `429` or a `503` is sent again after a wait, a `Retry-After` honored.
fn patiently(
    remote: &Remote,
    request: &crate::remote::request::Request,
    watching: bool,
) -> Result<Sent<Value>, CliError> {
    let mut first_failure: Option<Instant> = None;
    let mut backoff = FIRST_WAIT;
    loop {
        match remote.json(request) {
            Ok(answer) => return Ok(Sent::Answered(answer)),
            Err(error) => {
                let Some(asked) = retry_wait(&error) else {
                    return Err(error);
                };
                let since = *first_failure.get_or_insert_with(Instant::now);
                if since.elapsed() > RETRY_FOR {
                    return Err(error);
                }
                let wait = asked.unwrap_or(backoff);
                backoff = (backoff * 2).min(LONGEST_WAIT);
                if wait >= Duration::from_secs(5) {
                    crate::errln!(
                        "Marfa asked for a wait of {} seconds; sending again then.",
                        wait.as_secs()
                    );
                }
                if pause(wait, watching) {
                    return Ok(Sent::Stopped);
                }
            }
        }
    }
}

fn answered(sent: Sent<Value>) -> Value {
    match sent {
        Sent::Answered(value) => value,
        Sent::Stopped => Value::Null,
    }
}

/// Uploads the file as a blob and answers its hash.
pub fn upload(remote: &Remote, path: &Path) -> Result<String, CliError> {
    let mime = marfa_core::mime_type_for(path, None);
    let blob = remote.json(&super::super::items::upload_request(path, &mime))?;
    blob.get("hash")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| {
            CliError::Invalid("the upload answered no hash, so nothing can reference it".into())
        })
}

fn idempotency_key() -> String {
    let mut bytes = [0u8; 16];
    if getrandom::fill(&mut bytes).is_err() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_nanos());
        return format!("marfa-cli-transfer-{nanos}-{}", std::process::id());
    }
    format!("marfa-cli-transfer-{}", hex::encode(bytes))
}

/// Starts the transfer once: a start sent again after a dropped answer carries the same `Idempotency-Key`, which the server answers with the transfer it made.
pub fn start(remote: &Remote, body: Value) -> Result<Value, CliError> {
    let request = start_request(body).header("Idempotency-Key", idempotency_key());
    let transfer = answered(patiently(remote, &request, false)?);
    if transfer.get("id").and_then(Value::as_str).is_none() {
        return Err(CliError::Invalid(
            "the server answered the start with no transfer id".into(),
        ));
    }
    Ok(transfer)
}

pub fn id(transfer: &Value) -> &str {
    transfer
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// Reads the transfer until `reached` holds or it ends, calling `watch` with each reading. A Ctrl-C stops the wait.
pub fn follow(
    remote: &Remote,
    id: &str,
    reached: impl Fn(&Value) -> bool,
    mut watch: impl FnMut(&Value),
) -> Result<Sent<Value>, CliError> {
    let mut wait = FIRST_WAIT;
    loop {
        if interrupt::stop().load(Ordering::Acquire) {
            return Ok(Sent::Stopped);
        }
        let transfer = match patiently(remote, &show_request(id), true)? {
            Sent::Answered(transfer) => transfer,
            Sent::Stopped => return Ok(Sent::Stopped),
        };
        watch(&transfer);
        if reached(&transfer) || ended(&transfer) {
            return Ok(Sent::Answered(transfer));
        }
        if pause(wait, true) {
            return Ok(Sent::Stopped);
        }
        wait = (wait * 2).min(LONGEST_WAIT);
    }
}

/// Reads the transfer until it ends, whatever the stop says, as after a cancel.
pub fn until_ended(remote: &Remote, id: &str) -> Result<Value, CliError> {
    let mut wait = FIRST_WAIT;
    loop {
        let transfer = answered(patiently(remote, &show_request(id), false)?);
        if ended(&transfer) {
            return Ok(transfer);
        }
        pause(wait, false);
        wait = (wait * 2).min(LONGEST_WAIT);
    }
}

/// A confirm whose answer was lost is sent again only while the transfer still reads as previewed, so the write is never asked for twice.
pub fn confirm(remote: &Remote, id: &str) -> Result<(), CliError> {
    let mut first_failure: Option<Instant> = None;
    let mut backoff = FIRST_WAIT;
    loop {
        let error = match remote.json(&confirm_request(id)) {
            Ok(_) => return Ok(()),
            Err(error) => error,
        };
        let Some(asked) = retry_wait(&error) else {
            return Err(error);
        };
        let since = *first_failure.get_or_insert_with(Instant::now);
        if since.elapsed() > RETRY_FOR {
            return Err(error);
        }
        pause(asked.unwrap_or(backoff), false);
        backoff = (backoff * 2).min(LONGEST_WAIT);
        let transfer = answered(patiently(remote, &show_request(id), false)?);
        if phase(&transfer) != "previewed" {
            return Ok(());
        }
    }
}

/// A cancel of an ended transfer changes nothing, so a lost answer is sent again.
pub fn cancel(remote: &Remote, id: &str) -> Result<(), CliError> {
    patiently(remote, &cancel_request(id), false).map(|_| ())
}

/// Cancels a transfer the command leaves early, when the server can still be reached: a preview left open holds the server's runner until it expires.
pub fn leave(remote: &Remote, id: &str) {
    let _ = remote.json(&cancel_request(id));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dropped_or_limited_answer_is_sent_again_and_a_refusal_is_not() {
        let network = CliError::Core(CoreError::Network("reset".into()));
        assert_eq!(retry_wait(&network), Some(None));
        let limited = CliError::Refused {
            status: 429,
            code: "rate_limited".into(),
            message: "slow down".into(),
            retry_after_seconds: Some(3),
            details: None,
            request_id: None,
        };
        assert_eq!(retry_wait(&limited), Some(Some(Duration::from_secs(3))));
        let missing = CliError::Refused {
            status: 404,
            code: "transfer_not_found".into(),
            message: "no".into(),
            retry_after_seconds: None,
            details: None,
            request_id: None,
        };
        assert_eq!(retry_wait(&missing), None);
    }
}
