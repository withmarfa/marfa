use super::report::{DrainReport, DrainVerdict};
use crate::Result;
use crate::error::CoreError;
use crate::http::Answer;
use crate::model::{BlockedReason, LastFailure, QueuedWrite, Refusal, WriteKind};
use crate::store;

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Classified {
    Success,
    Environmental,
    Contract,
    Counted,
    InFlight,
    Block(BlockedReason),
    BlockQueue(BlockedReason),
    Landed { id: String, code: String },
    Unclaimed { source: String },
    Trashed,
    Delivered,
}

pub(super) fn tell(report: &mut DrainReport, entry: DrainVerdict) -> bool {
    match report.verdicts.iter_mut().find(|told| told.id == entry.id) {
        Some(told) => {
            *told = entry;
            false
        }
        None => {
            report.verdicts.push(entry);
            true
        }
    }
}

pub(super) fn put_verdict(report: &mut DrainReport, replacing: Option<usize>, entry: DrainVerdict) {
    match replacing.and_then(|at| report.verdicts.get_mut(at)) {
        Some(slot) => *slot = entry,
        None => report.verdicts.push(entry),
    }
}

pub(super) fn rate_limited(answer: &std::result::Result<Answer, CoreError>) -> bool {
    match answer {
        Ok(answer) => answer.status == 429,
        Err(error) => error.is_rate_limited(),
    }
}

pub(super) fn limited_by_server(answer: &std::result::Result<Answer, CoreError>) -> bool {
    match answer {
        Ok(answer) => answer.status == 429 && answer.contract_named,
        Err(error) => error.is_limit_named(),
    }
}

pub(super) fn limiting(wait: Option<u64>) -> String {
    match held_to_most(wait) {
        Some(wait) => {
            format!("the server is limiting requests (429) and asked for a wait of {wait}s")
        }
        None => "the server is limiting requests (429)".into(),
    }
}

pub(super) fn held_to_most(wait: Option<u64>) -> Option<u64> {
    wait.map(|wait| wait.min(crate::error::RETRY_AFTER_MOST.as_secs()))
}

pub(super) fn unconfirmed(error: &CoreError) -> String {
    if error.is_limit_named() {
        limiting(error.retry_after().map(|wait| wait.as_secs()))
    } else {
        format!("the server could not say which instance it is, so nothing was sent: {error}")
    }
}

pub(super) fn not_the_writes(answer: &std::result::Result<Answer, CoreError>) -> bool {
    matches!(
        answer,
        Err(CoreError::RenewalFailed(_) | CoreError::StorageFull(_) | CoreError::Io(_))
    )
}

pub(super) fn failure_of(answer: &std::result::Result<Answer, CoreError>) -> LastFailure {
    match answer {
        Ok(answer) => LastFailure::of(Some(answer.status), answer.body.as_bytes()),
        Err(CoreError::Unnamed { status, .. } | CoreError::Server { status, .. }) => {
            LastFailure::of(Some(*status), b"")
        }
        Err(CoreError::RateLimited { .. }) => LastFailure::of(Some(429), b""),
        Err(_) => LastFailure::of(None, b""),
    }
}

pub(super) fn refine(
    row: &QueuedWrite,
    payload: &str,
    answer: &std::result::Result<Answer, CoreError>,
    class: Classified,
    resent: bool,
) -> Classified {
    let Ok(answer) = answer else {
        return class;
    };
    if matches!(
        row.kind,
        WriteKind::WriteExtension | WriteKind::DeleteExtension
    ) {
        return refine_extension(row, payload, answer, class, resent);
    }
    if row.kind != WriteKind::CreateItem {
        return class;
    }
    let sent = serde_json::from_str::<serde_json::Value>(payload).unwrap_or_default();
    let body = serde_json::from_str::<serde_json::Value>(&answer.body).unwrap_or_default();
    let keyed = sent
        .get("source_id")
        .is_some_and(serde_json::Value::is_string);
    match &class {
        // A keyed create names no id of its own, so an acknowledgment is
        // never a replay of this device's create. Taking it as `accepted`
        // would bind the file to a trashed row and drop what it holds.
        Classified::Success
            if keyed
                && body
                    .get("acknowledged")
                    .and_then(serde_json::Value::as_bool)
                    == Some(true)
                && body
                    .pointer("/item/state")
                    .and_then(serde_json::Value::as_str)
                    == Some("trashed") =>
        {
            Classified::Trashed
        }
        Classified::Block(
            BlockedReason::AncestorUnavailable | BlockedReason::ConflictUnresolved,
        ) if keyed => {
            match body
                .pointer("/current/id")
                .and_then(serde_json::Value::as_str)
            {
                Some(id) if Some(id) != row.item_id.as_deref() => Classified::Landed {
                    id: id.to_string(),
                    code: answer.code.clone(),
                },
                _ => class,
            }
        }
        // The source allow-list's refusal has the same status and code but
        // names the type beside the list, and no claim granted later clears
        // it. Only a refusal naming the source alone is the claim's.
        Classified::Contract if answer.status == 403 && answer.code == "forbidden" => {
            let named = body
                .pointer("/error/details")
                .and_then(serde_json::Value::as_object)
                .filter(|details| details.len() == 1)
                .and_then(|details| details.get("source"))
                .and_then(serde_json::Value::as_str);
            match named {
                Some(source)
                    if sent.get("source").and_then(serde_json::Value::as_str) == Some(source) =>
                {
                    Classified::Unclaimed {
                        source: source.to_string(),
                    }
                }
                _ => class,
            }
        }
        // A create naming no id lands on whatever row its key resolves, so
        // no read by id finds the row it wrote.
        Classified::Delivered if !sent.get("id").is_some_and(serde_json::Value::is_string) => {
            Classified::Contract
        }
        _ => class,
    }
}

/// Blocking an exact update would keep its change laid over the server's, and releasing it would meet the same refusal (`queue-and-verdicts/exact-update-refused`).
pub(super) fn refused_when_moved(
    conn: &rusqlite::Connection,
    row: &QueuedWrite,
    class: Classified,
) -> Result<Classified> {
    Ok(
        if row.kind == WriteKind::UpdateItem
            && class == Classified::Block(BlockedReason::ConflictUnresolved)
            && store::refused_when_moved(conn, &row.id)?
        {
            Classified::Contract
        } else {
            class
        },
    )
}

/// A guarded extension write sent again after its answer was lost meets the revision its own first send made.
fn refine_extension(
    row: &QueuedWrite,
    payload: &str,
    answer: &Answer,
    class: Classified,
    resent: bool,
) -> Classified {
    if !resent || class != Classified::Block(BlockedReason::ConflictUnresolved) {
        return class;
    }
    let body = serde_json::from_str::<serde_json::Value>(&answer.body).unwrap_or_default();
    let Some(held) = body.pointer("/current/document") else {
        return class;
    };
    let holds = if row.kind == WriteKind::WriteExtension {
        serde_json::from_str::<serde_json::Value>(payload)
            .is_ok_and(|sent| marfa_rules::conflict::same(held, &sent))
    } else {
        held.is_null()
    };
    if holds { Classified::Delivered } else { class }
}

/// A write naming a fingerprint refused where the server holds the version it names with no fingerprint yet: the server is still filling them, so the write goes again as it is.
pub(super) fn print_unfilled(
    conn: &rusqlite::Connection,
    row: &QueuedWrite,
    answer: &std::result::Result<Answer, CoreError>,
) -> Result<bool> {
    let Ok(answer) = answer else {
        return Ok(false);
    };
    if answer.status != 409
        || row.kind.rows()
        || !matches!(
            answer.code.as_str(),
            "ancestor_unavailable" | "version_conflict"
        )
        || store::base_fingerprint(conn, &row.id)?.is_none()
    {
        return Ok(false);
    }
    let body = serde_json::from_str::<serde_json::Value>(&answer.body).unwrap_or_default();
    Ok(body
        .pointer("/current/fingerprint")
        .is_some_and(serde_json::Value::is_null)
        && body
            .pointer("/current/version")
            .and_then(serde_json::Value::as_i64)
            .is_some_and(|version| Some(version) == row.base_version))
}

pub(super) fn classify(answer: &std::result::Result<Answer, CoreError>) -> Classified {
    let answer = match answer {
        Ok(answer) => answer,
        Err(error) if error.is_environmental() => return Classified::Environmental,
        // An answer on another contract never reaches here; the pass ends on
        // it first. Anything else is about the request, such as a header the
        // transport would not build, so it is counted and reaches the ceiling
        // rather than retrying forever.
        Err(_) => return Classified::Counted,
    };
    if answer.is_success() {
        return Classified::Success;
    }
    match (answer.status, answer.code.as_str()) {
        // Naming no contract, it says nothing of the write or the key: were
        // it counted, a proxy restarting under a watch that drains each
        // second would kill every queued write within seconds. And 408 says a
        // body did not arrive in time, 425 asks for the same request again.
        _ if answer.is_environmental() => Classified::Environmental,
        // Looks environmental, but clears only when a person replaces the
        // credential.
        (401, _) => Classified::BlockQueue(BlockedReason::CredentialRefused),
        (403, _)
            if Refusal::read(&answer.code, Some(&answer.body))
                .grant
                .is_some() =>
        {
            Classified::Block(BlockedReason::CredentialRefused)
        }
        (422, "idempotency_key_reused") => Classified::Block(BlockedReason::KeySpent),
        (422, "idempotency_result_not_retained" | "idempotency_contract_changed")
            if first_succeeded(answer) =>
        {
            Classified::Delivered
        }
        (422, "idempotency_contract_changed") if first_refused(answer) => {
            Classified::Block(BlockedReason::KeySpent)
        }
        (409, "ancestor_unavailable") => Classified::Block(BlockedReason::AncestorUnavailable),
        (409, "version_conflict") => Classified::Block(BlockedReason::ConflictUnresolved),
        (409, "idempotency_key_in_flight") => Classified::InFlight,
        // Not only 400, 403 and 404: a 405 or 410 read as retryable would
        // loop on a refusal that never changes.
        (400..=499, _) => Classified::Contract,
        _ => Classified::Counted,
    }
}

/// The server keeps the status of a first answer it could not keep whole
/// (`errors/idem-not-retained-status`).
fn first_succeeded(answer: &Answer) -> bool {
    original_status(answer).is_some_and(|status| (200..300).contains(&status))
}

fn first_refused(answer: &Answer) -> bool {
    original_status(answer).is_some_and(|status| (400..600).contains(&status))
}

fn original_status(answer: &Answer) -> Option<u64> {
    serde_json::from_str::<serde_json::Value>(&answer.body)
        .ok()
        .and_then(|body| body.pointer("/error/details/original_status")?.as_u64())
}
