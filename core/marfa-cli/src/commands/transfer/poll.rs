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

/// How long to wait before sending again within what is left of the retry budget, or `None` when the server asked for longer than that.
fn wait_within(asked: Option<Duration>, backoff: Duration, left: Duration) -> Option<Duration> {
    match asked {
        Some(asked) if asked > left => None,
        Some(asked) => Some(asked),
        None => Some(backoff.min(left)),
    }
}

/// The waits between sends of one request, bounded together by `RETRY_FOR`.
struct Patience {
    first_failure: Option<Instant>,
    backoff: Duration,
}

impl Patience {
    fn new() -> Patience {
        Patience {
            first_failure: None,
            backoff: FIRST_WAIT,
        }
    }

    /// How long to wait before sending again, or the error when another send would fare no better or the budget would be passed.
    fn wait(&mut self, error: CliError) -> Result<Duration, CliError> {
        let Some(asked) = retry_wait(&error) else {
            return Err(error);
        };
        let since = *self.first_failure.get_or_insert_with(Instant::now);
        let left = RETRY_FOR.saturating_sub(since.elapsed());
        if left.is_zero() {
            return Err(error);
        }
        let Some(wait) = wait_within(asked, self.backoff, left) else {
            crate::errln!(
                "Marfa asked for a wait of {} seconds before the request is sent again, more than the {} seconds left to try, so nothing more is sent.",
                asked.unwrap_or_default().as_secs(),
                left.as_secs()
            );
            return Err(error);
        };
        self.backoff = (self.backoff * 2).min(LONGEST_WAIT);
        if wait >= Duration::from_secs(5) {
            crate::errln!(
                "Marfa asked for a wait of {} seconds; sending again then.",
                wait.as_secs()
            );
        }
        Ok(wait)
    }
}

/// Sends a request that is safe to send again until it is answered: a dropped connection, a timeout, a `429` or a `503` is sent again after a wait, a `Retry-After` honored within the retry budget.
fn patiently(
    remote: &Remote,
    request: &crate::remote::request::Request,
    watching: bool,
) -> Result<Sent<Value>, CliError> {
    let mut patience = Patience::new();
    loop {
        match remote.json(request) {
            Ok(answer) => return Ok(Sent::Answered(answer)),
            Err(error) => {
                if pause(patience.wait(error)?, watching) {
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

/// The largest file a transfer reads. The server holds the limit; this check only spares sending a file it would refuse.
const FILE_MOST: u64 = 64 * 1024 * 1024;

/// Uploads the file as a blob and answers its hash.
pub fn upload(remote: &Remote, path: &Path) -> Result<String, CliError> {
    let size = std::fs::metadata(path).map_or(0, |held| held.len());
    if size > FILE_MOST {
        return Err(CliError::Invalid(format!(
            "the file is {size} bytes, more than the {FILE_MOST} bytes (64 MiB) a transfer reads; nothing was sent or saved"
        )));
    }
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

/// Reads the transfer until it ends, whatever the stop says, as after a cancel; a transfer still open after `RETRY_FOR` is left.
pub fn until_ended(remote: &Remote, id: &str) -> Result<Value, CliError> {
    let since = Instant::now();
    let mut wait = FIRST_WAIT;
    loop {
        let transfer = answered(patiently(remote, &show_request(id), false)?);
        if ended(&transfer) {
            return Ok(transfer);
        }
        if since.elapsed() > RETRY_FOR {
            return Err(CliError::Invalid(format!(
                "the transfer {id} had not ended {} seconds after its cancel",
                RETRY_FOR.as_secs()
            )));
        }
        pause(wait, false);
        wait = (wait * 2).min(LONGEST_WAIT);
    }
}

/// A confirm whose answer was lost is sent again only while the transfer still reads as previewed, so the write is never asked for twice.
pub fn confirm(remote: &Remote, id: &str) -> Result<(), CliError> {
    let mut patience = Patience::new();
    loop {
        let error = match remote.json(&confirm_request(id)) {
            Ok(_) => return Ok(()),
            Err(error) => error,
        };
        pause(patience.wait(error)?, false);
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

/// Names a transfer the command leaves without seeing it end, so its id is never lost.
pub fn goes_on(kind: &str, id: &str) {
    crate::errln!(
        "The {kind} goes on in Marfa: marfa transfers show {} reads how it ends.",
        crate::hint::shell_word(id)
    );
}

/// A cancel that fails names the transfer before the error is returned.
pub fn cancel_or_name(remote: &Remote, id: &str, kind: &str) -> Result<(), CliError> {
    cancel(remote, id).inspect_err(|_| goes_on(kind, id))
}

/// Cancels after a Ctrl-C and reads the transfer until it ends. Its id is named first, since a second Ctrl-C ends the process at once.
pub fn stop(remote: &Remote, id: &str, kind: &str) -> Result<Value, CliError> {
    crate::errln!(
        "Canceling the {kind} in Marfa. A second Ctrl-C leaves it to end there, and marfa transfers show {} reads how it ends.",
        crate::hint::shell_word(id)
    );
    cancel(remote, id)
        .and_then(|()| until_ended(remote, id))
        .inspect_err(|_| {
            goes_on(kind, id);
            crate::interrupt::ended_by_interrupt();
        })
}

/// Cancels a transfer the command leaves early, when the server can still be reached: a preview left open holds the server's runner until it expires.
pub fn leave(remote: &Remote, id: &str) {
    let _ = remote.json(&cancel_request(id));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wait_is_held_to_what_is_left_of_the_retry_budget() {
        let second = Duration::from_secs(1);
        let left = Duration::from_secs(120);
        assert_eq!(
            wait_within(Some(3 * second), second, left),
            Some(3 * second)
        );
        assert_eq!(wait_within(Some(3600 * second), second, left), None);
        assert_eq!(
            wait_within(None, second, Duration::from_millis(300)),
            Some(Duration::from_millis(300))
        );
    }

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
