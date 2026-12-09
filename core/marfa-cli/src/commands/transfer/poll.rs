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
/// How long a transfer may read `queued` before the command says it waits for another.
const QUEUE_NOTICE_AFTER: Duration = Duration::from_secs(2);
const SLICE: Duration = Duration::from_millis(50);
const IN_FLIGHT: &str = "idempotency_key_in_flight";

fn retry_for() -> Duration {
    crate::test_hooks::transfer_retry_budget(RETRY_FOR)
}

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

/// How long to wait before sending a request again, or `None` when another send would fare no better. A start alone is also sent again while the server holds its key for a first send.
fn retry_wait(error: &CliError, starting: bool) -> Option<Option<Duration>> {
    match error {
        CliError::Core(core) if core.is_unreachable() => Some(core.retry_after()),
        CliError::Core(CoreError::Decoding(_)) => Some(None),
        CliError::Refused {
            status: 408 | 429 | 502 | 503 | 504,
            retry_after_seconds,
            ..
        } => Some(retry_after_seconds.map(Duration::from_secs)),
        _ if starting && held_by_first_send(error) => Some(None),
        _ => None,
    }
}

/// Whether a request that failed this way is sent again within the retry budget.
pub(super) fn is_retried(error: &CliError) -> bool {
    retry_wait(error, false).is_some()
}

fn held_by_first_send(error: &CliError) -> bool {
    matches!(error, CliError::Refused { status: 409, code, .. } if code == IN_FLIGHT)
}

/// Sleeps in slices; with `watching`, a Ctrl-C ends the sleep early and answers true.
pub(super) fn pause(wait: Duration, watching: bool) -> bool {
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

/// What a wait answered: the value, or that it ended early, by Ctrl-C or by its limit.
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

/// The waits between sends of one request, bounded together by the retry budget.
pub(super) struct Patience {
    first_failure: Option<Instant>,
    backoff: Duration,
    starting: bool,
}

impl Patience {
    pub(super) fn new() -> Patience {
        Patience {
            first_failure: None,
            backoff: FIRST_WAIT,
            starting: false,
        }
    }

    fn starting() -> Patience {
        Patience {
            starting: true,
            ..Patience::new()
        }
    }

    /// How long to wait before sending again, or the error when another send would fare no better or the budget would be passed.
    pub(super) fn wait(&mut self, error: CliError) -> Result<Duration, CliError> {
        let Some(asked) = retry_wait(&error, self.starting) else {
            return Err(error);
        };
        let since = *self.first_failure.get_or_insert_with(Instant::now);
        let left = retry_for().saturating_sub(since.elapsed());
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

/// Sends a request that is safe to send again until it is answered: a dropped connection, an unreadable answer, or a `408`, `429`, `502`, `503` or `504` is sent again after a wait, a `Retry-After` honored within the retry budget.
fn patiently(
    remote: &Remote,
    request: &crate::remote::request::Request,
) -> Result<Value, CliError> {
    let mut patience = Patience::new();
    loop {
        match remote.json(request) {
            Ok(answer) => return Ok(answer),
            Err(error) => {
                pause(patience.wait(error)?, false);
            }
        }
    }
}

/// As `patiently`, but a Ctrl-C ends the wait between sends.
fn patiently_following(
    remote: &Remote,
    request: &crate::remote::request::Request,
) -> Result<Sent<Value>, CliError> {
    let mut patience = Patience::new();
    loop {
        match remote.json(request) {
            Ok(answer) => return Ok(Sent::Answered(answer)),
            Err(error) => {
                if pause(patience.wait(error)?, true) {
                    return Ok(Sent::Stopped);
                }
            }
        }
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

/// Starts the transfer once and names it on standard error as soon as the server answers, so the id outlives a command that is killed. A start sent again after a dropped answer carries the same `Idempotency-Key`, which the server answers with the transfer it made.
pub fn start(remote: &Remote, body: Value) -> Result<Value, CliError> {
    let request = start_request(body).header("Idempotency-Key", idempotency_key());
    let transfer = send_start(remote, &request)?;
    let Some(id) = transfer.get("id").and_then(Value::as_str) else {
        return Err(CliError::Invalid(
            "the server answered the start with no transfer id".into(),
        ));
    };
    crate::errln!(
        "Transfer {id} started: marfa transfers show {} reads it.",
        crate::hint::shell_word(id)
    );
    Ok(transfer)
}

/// Sends the start until it is answered. A start the server still holds for its first send is sent again, and once more when the budget ends, since that send may finish at last. Once an answer was lost, any final error says a transfer may have started.
fn send_start(
    remote: &Remote,
    request: &crate::remote::request::Request,
) -> Result<Value, CliError> {
    let mut patience = Patience::starting();
    let mut lost = false;
    loop {
        let error = match remote.json(request) {
            Ok(transfer) => return Ok(transfer),
            Err(error) => error,
        };
        let held = held_by_first_send(&error);
        lost |= held || answer_lost(&error);
        match patience.wait(error) {
            Ok(wait) => {
                pause(wait, false);
            }
            Err(_) if held => {
                return remote.json(request).inspect_err(|_| may_have_started());
            }
            Err(error) => {
                if lost {
                    may_have_started();
                }
                return Err(error);
            }
        }
    }
}

/// Whether the server may have acted on a request whose answer did not arrive whole.
fn answer_lost(error: &CliError) -> bool {
    match error {
        CliError::Core(CoreError::Network(_) | CoreError::Decoding(_)) => true,
        CliError::Core(CoreError::Server { status, .. } | CoreError::Unnamed { status, .. })
        | CliError::Refused { status, .. } => matches!(status, 408 | 502 | 504),
        _ => false,
    }
}

fn may_have_started() {
    crate::errln!(
        "The start was sent more than once and never answered with a transfer, so one may have started: marfa transfers list shows the open transfers."
    );
}

pub fn id(transfer: &Value) -> &str {
    transfer
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

/// Reads the transfer until `reached` holds or it ends, calling `watch` with each reading. Following also stops at Ctrl-C and says once when the transfer waits in the queue; a `limit` ends the wait with `Stopped` when it is passed.
fn poll(
    remote: &Remote,
    id: &str,
    following: bool,
    limit: Option<Duration>,
    reached: impl Fn(&Value) -> bool,
    mut watch: impl FnMut(&Value),
) -> Result<Sent<Value>, CliError> {
    let began = Instant::now();
    let queue_notice = crate::test_hooks::transfer_queue_notice(QUEUE_NOTICE_AFTER);
    let mut said_queued = !following;
    let mut wait = FIRST_WAIT;
    loop {
        if following && interrupt::stop().load(Ordering::Acquire) {
            return Ok(Sent::Stopped);
        }
        let transfer = if following {
            match patiently_following(remote, &show_request(id))? {
                Sent::Answered(transfer) => transfer,
                Sent::Stopped => return Ok(Sent::Stopped),
            }
        } else {
            patiently(remote, &show_request(id))?
        };
        watch(&transfer);
        if reached(&transfer) || ended(&transfer) {
            return Ok(Sent::Answered(transfer));
        }
        if limit.is_some_and(|limit| began.elapsed() > limit) {
            return Ok(Sent::Stopped);
        }
        let mut next = wait;
        if !said_queued && phase(&transfer) == "queued" {
            match queue_notice.checked_sub(began.elapsed()) {
                Some(left) => next = next.min(left.max(SLICE)),
                None => {
                    crate::errln!(
                        "The transfer waits for another transfer in Marfa to finish, so it has not begun."
                    );
                    said_queued = true;
                }
            }
        }
        if pause(next, following) {
            return Ok(Sent::Stopped);
        }
        wait = (wait * 2).min(LONGEST_WAIT);
    }
}

/// Reads the transfer until `reached` holds or it ends, calling `watch` with each reading. A Ctrl-C stops the wait.
pub fn follow(
    remote: &Remote,
    id: &str,
    reached: impl Fn(&Value) -> bool,
    watch: impl FnMut(&Value),
) -> Result<Sent<Value>, CliError> {
    poll(remote, id, true, None, reached, watch)
}

/// Reads the transfer until it ends, whatever the stop says, as after a cancel; a transfer still open after the retry budget is left.
pub fn until_ended(remote: &Remote, id: &str) -> Result<Value, CliError> {
    match poll(remote, id, false, Some(retry_for()), |_| false, |_| {})? {
        Sent::Answered(transfer) => Ok(transfer),
        Sent::Stopped => Err(CliError::Invalid(format!(
            "the transfer {id} had not ended {} seconds after its cancel",
            retry_for().as_secs()
        ))),
    }
}

/// Reads the transfer once, sent again while the connection drops.
pub fn read(remote: &Remote, id: &str) -> Result<Value, CliError> {
    patiently(remote, &show_request(id))
}

/// A confirm whose answer was lost is sent again only while the transfer still reads as previewed, so the write is never asked for twice. A failure says whether the import goes on in Marfa, when an answer was lost, or stays previewed.
pub fn confirm(remote: &Remote, id: &str) -> Result<(), CliError> {
    let mut lost = false;
    confirm_sending(remote, id, &mut lost).inspect_err(|_| {
        if lost {
            goes_on("import", id);
        } else {
            let id = crate::hint::shell_word(id);
            crate::errln!(
                "The import was not confirmed, so nothing was saved; it stays previewed in Marfa until marfa transfers cancel {id} stops it or it expires."
            );
        }
    })
}

fn confirm_sending(remote: &Remote, id: &str, lost: &mut bool) -> Result<(), CliError> {
    let mut patience = Patience::new();
    loop {
        let error = match remote.json(&confirm_request(id)) {
            Ok(_) => return Ok(()),
            Err(error) => error,
        };
        *lost |= answer_lost(&error);
        pause(patience.wait(error)?, false);
        if phase(&read(remote, id)?) != "previewed" {
            return Ok(());
        }
    }
}

/// A cancel of an ended transfer changes nothing, so a lost answer is sent again.
pub fn cancel(remote: &Remote, id: &str) -> Result<(), CliError> {
    patiently(remote, &cancel_request(id)).map(|_| ())
}

/// Names a transfer the command leaves without seeing it end, so its id is never lost, with the commands that read it and stop it.
pub fn goes_on(kind: &str, id: &str) {
    let id = crate::hint::shell_word(id);
    crate::errln!(
        "The {kind} goes on in Marfa: marfa transfers show {id} reads how it ends, and marfa transfers cancel {id} stops it."
    );
}

/// Names the export whose file was not written, and the command that fetches it again.
pub fn file_not_written(id: &str) {
    crate::errln!(
        "The export's file was not written; the export is kept in Marfa, and marfa transfers file {} fetches it again.",
        crate::hint::shell_word(id)
    );
}

/// Cancels a transfer the command leaves, and names it when the cancel fails.
pub fn cancel_or_name(remote: &Remote, id: &str, kind: &str) -> Result<(), CliError> {
    cancel(remote, id).inspect_err(|_| goes_on(kind, id))
}

/// Sends one cancel for a transfer left after a follow that used its retry budget, and names it when that fails. Its id is already printed, so no budget of its own holds the command up.
pub fn cancel_once_or_name(remote: &Remote, id: &str, kind: &str) {
    if remote.json(&cancel_request(id)).is_err() {
        goes_on(kind, id);
    }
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
        assert_eq!(retry_wait(&network, false), Some(None));
        let limited = CliError::Refused {
            status: 429,
            code: "rate_limited".into(),
            message: "slow down".into(),
            retry_after_seconds: Some(3),
            details: None,
            request_id: None,
        };
        assert_eq!(
            retry_wait(&limited, false),
            Some(Some(Duration::from_secs(3)))
        );
        let missing = CliError::Refused {
            status: 404,
            code: "transfer_not_found".into(),
            message: "no".into(),
            retry_after_seconds: None,
            details: None,
            request_id: None,
        };
        assert_eq!(retry_wait(&missing, false), None);
    }

    #[test]
    fn a_key_held_by_a_first_send_is_waited_out_for_a_start_alone() {
        let held = CliError::Refused {
            status: 409,
            code: IN_FLIGHT.into(),
            message: "held".into(),
            retry_after_seconds: None,
            details: None,
            request_id: None,
        };
        assert_eq!(retry_wait(&held, true), Some(None));
        assert_eq!(retry_wait(&held, false), None);
        let other = CliError::Refused {
            status: 409,
            code: "transfer_not_previewed".into(),
            message: "no".into(),
            retry_after_seconds: None,
            details: None,
            request_id: None,
        };
        assert_eq!(retry_wait(&other, true), None);
    }
}
