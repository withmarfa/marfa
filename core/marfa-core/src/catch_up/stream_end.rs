use std::sync::atomic::AtomicBool;

use super::ask_unless_stopped;
use crate::Result;
use crate::error::CoreError;
use crate::http::Http;
use crate::wire::EventPayload;

const CREDENTIAL_ENDED: &str = "credential_ended";

const AGED_OUT: &str = "the event log no longer holds the cursor";
pub(crate) const CATCHUP_TOO_OLD: &str = "catchup_too_old";
pub(crate) const RESTORED: &str = "as a server restored from an earlier point does";

/// `device/expire-log-went-back`.
pub(crate) fn log_went_back() -> String {
    format!("the server's event log holds another event at the cursor this copy holds, {RESTORED}")
}

pub(crate) fn log_aged_past(held: impl std::fmt::Display) -> String {
    format!("{AGED_OUT} {held}")
}

/// `device/resume-checked-required`.
pub(crate) fn resume_unchecked() -> CoreError {
    CoreError::StreamIncomplete {
        reason: "resume_unchecked".into(),
        server: None,
    }
}

/// A position behind `held`, whichever frame names it, is a server restored to an earlier point.
pub(crate) fn diverged(kind: &str, payload: &EventPayload, held: &str) -> Option<String> {
    let behind = |head: Option<&str>| {
        let (Ok(head), Ok(have)) = (head?.parse::<u64>(), held.parse::<u64>()) else {
            return None;
        };
        (head < have).then(|| {
            format!(
                "the server's event log ends at {head}, behind the cursor {held} this copy holds, {RESTORED}"
            )
        })
    };
    match kind {
        "catchup_too_old" => Some(format!(
            "{} (oldest retained id {})",
            log_aged_past(held),
            payload.min_retained_id.as_deref().unwrap_or("unknown")
        )),
        "cursor_ahead" => Some(behind(payload.head.as_deref()).unwrap_or_else(|| {
            format!(
                "the server says the cursor {held} this copy holds is past its event log, {RESTORED}"
            )
        })),
        "stream_cursor" | "stream_live" => behind(payload.cursor.as_deref()),
        _ => None,
    }
}

pub(crate) fn divergence(reason: &str) -> Option<crate::model::HydrateRestart> {
    if reason.starts_with(AGED_OUT) || reason == CATCHUP_TOO_OLD {
        Some(crate::model::HydrateRestart::HeadAgedOut)
    } else if reason.ends_with(RESTORED) {
        Some(crate::model::HydrateRestart::HeadPastLog)
    } else {
        None
    }
}

pub(crate) fn stream_ended(payload: &EventPayload) -> CoreError {
    CoreError::StreamIncomplete {
        reason: payload.reason.clone().unwrap_or_default(),
        server: None,
    }
}

pub(crate) fn credential_ended_the_stream(ended: &CoreError) -> bool {
    matches!(ended, CoreError::StreamIncomplete { reason, .. } if reason == CREDENTIAL_ENDED)
}

pub(crate) fn renew_for_ended_stream(
    http: &Http,
    stop: &AtomicBool,
    opened_under: String,
    ended: CoreError,
) -> Result<()> {
    match ask_unless_stopped(stop, http, move |http| {
        http.renew_for_ended_stream(&opened_under)
    }) {
        Ok(true) => Ok(()),
        Ok(false) => Err(ended),
        Err(error) if error.is_signed_out() => Err(ended),
        Err(error) => Err(error),
    }
}
