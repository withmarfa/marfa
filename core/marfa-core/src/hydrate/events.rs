use std::io::BufReader;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use crate::Result;
use crate::error::CoreError;
use crate::http::Http;
use crate::model::HydrateRestart;
use crate::sse::{Frame, Frames};
use crate::wire::EventPayload;

const HEAD_ATTEMPTS: usize = 3;
const HEAD_READ_TIMEOUT: Duration = Duration::from_secs(15);

/// What a frame of a log read says before it is taken: `Err` ends the read with what it found, and `Ok(true)` is an event at or before the cursor.
pub(super) fn judged(
    sent: bool,
    opening: Option<&mut crate::restored::Opening>,
    kind: &str,
    id: Option<&str>,
    payload: &EventPayload,
    held: &str,
) -> Result<std::result::Result<bool, HydrateRestart>> {
    if kind == "stream_cursor" && sent && payload.resume_checked.is_none() {
        return Err(crate::catch_up::resume_unchecked());
    }
    let again = match opening.map(|opening| opening.heard(kind, id, payload)) {
        Some(crate::restored::Heard::Went(_)) => return Ok(Err(HydrateRestart::HeadPastLog)),
        Some(crate::restored::Heard::Unchecked) => {
            return Err(crate::catch_up::resume_unchecked());
        }
        Some(crate::restored::Heard::AgedOut) => return Ok(Err(HydrateRestart::HeadAgedOut)),
        Some(crate::restored::Heard::Again) => true,
        Some(crate::restored::Heard::Take) | None => false,
    };
    if let Some(reason) = crate::catch_up::diverged(kind, payload, held) {
        return Ok(Err(
            crate::catch_up::divergence(&reason).unwrap_or(HydrateRestart::HeadPastLog)
        ));
    }
    if kind == "reach_changed" {
        return Ok(Err(HydrateRestart::ReachChanged));
    }
    Ok(Ok(again))
}

/// The refusal a log read's stream opens with, as what the read found.
pub(super) fn refused<T>(opened: Result<T>) -> Result<std::result::Result<T, HydrateRestart>> {
    match opened {
        Err(CoreError::CopyExpired { reason, .. }) if reason == "reach_changed" => {
            Ok(Err(HydrateRestart::ReachChanged))
        }
        // `device/expire-log-went-back`.
        Err(CoreError::CopyExpired { reason, .. })
            if crate::catch_up::divergence(&reason) == Some(HydrateRestart::HeadPastLog) =>
        {
            Ok(Err(HydrateRestart::HeadPastLog))
        }
        opened => opened.map(Ok),
    }
}

/// Reads the log from `from`, sending `fingerprint` for the event at it, as far as the first event after its cursor, for the copy holding `head`, comparing `anchor`'s event where one is given.
pub(super) fn log_held(
    http: &Http,
    from: &str,
    fingerprint: Option<&str>,
    head: &str,
    mut anchor: Option<&mut crate::restored::Opening>,
    stop: &AtomicBool,
) -> Result<Option<HydrateRestart>> {
    let mut renewed = false;
    for _ in 0..HEAD_ATTEMPTS {
        crate::catch_up::refuse_if_stopped(stop)?;
        let (asked, sent) = (from.to_string(), fingerprint.map(str::to_string));
        // `reach/copy-reach-refused`.
        let reader = match refused(crate::catch_up::ask_unless_stopped(
            stop,
            http,
            move |http| http.open_events(Some(&asked), sent.as_deref(), HEAD_READ_TIMEOUT),
        ))? {
            Ok(reader) => reader,
            Err(went) => return Ok(Some(went)),
        };
        let opened_under = http.authorization();
        let mut frames = Frames::new(BufReader::new(reader));
        let mut opened = false;
        loop {
            crate::catch_up::refuse_if_stopped(stop)?;
            let frame = frames.next_frame();
            crate::catch_up::refuse_if_stopped(stop)?;
            match frame {
                Ok(Some(Frame::Comment(_))) => continue,
                Ok(Some(Frame::Event { id, name, data })) => {
                    let payload =
                        crate::reach::event_payload(name.as_deref(), id.as_deref(), &data)?;
                    let kind = name.as_deref().unwrap_or(&payload.event_type);
                    if let Err(went) = judged(
                        fingerprint.is_some(),
                        anchor.as_deref_mut(),
                        kind,
                        id.as_deref(),
                        &payload,
                        head,
                    )? {
                        return Ok(Some(went));
                    }
                    match kind {
                        "stream_incomplete" => {
                            let ended = crate::catch_up::stream_ended(&payload);
                            if renewed || !crate::catch_up::credential_ended_the_stream(&ended) {
                                return Err(ended);
                            }
                            crate::catch_up::renew_for_ended_stream(
                                http,
                                stop,
                                opened_under,
                                ended,
                            )?;
                            renewed = true;
                            break;
                        }
                        "stream_cursor" if !opened => opened = true,
                        _ if opened => return Ok(None),
                        _ => return Err(crate::reach::invalid()),
                    }
                }
                Ok(None) | Err(_) => break,
            }
        }
    }
    Err(CoreError::StreamIncomplete {
        reason: "read_failed".into(),
        server: None,
    })
}

/// `instance` must be what a head just read under `http`'s credential named.
pub(super) fn confirmed_as(http: &Http, instance: &str) -> Result<Http> {
    let confirmed = http.confirming(&crate::http::Confirmation::new(instance));
    confirmed.admit(instance)?;
    Ok(confirmed)
}

pub(super) struct Head {
    pub(super) instance: String,
    pub(super) cursor: String,
    pub(super) fence: String,
    /// The event fingerprint of the event at `cursor`, `None` on an empty log.
    pub(super) fingerprint: Option<String>,
}

/// Read before the first page so the snapshot has a resume point from before
/// it.
pub(super) fn read_head(http: &Http, stop: &AtomicBool) -> Result<Head> {
    let mut renewed = false;
    for _ in 0..HEAD_ATTEMPTS {
        crate::catch_up::refuse_if_stopped(stop)?;
        let reader = crate::catch_up::ask_unless_stopped(stop, http, |http| {
            http.open_events(None, None, HEAD_READ_TIMEOUT)
        })?;
        let opened_under = http.authorization();
        let mut frames = Frames::new(BufReader::new(reader));
        loop {
            crate::catch_up::refuse_if_stopped(stop)?;
            let frame = frames.next_frame();
            crate::catch_up::refuse_if_stopped(stop)?;
            match frame {
                Ok(Some(Frame::Comment(_))) => continue,
                Ok(Some(Frame::Event { id, name, data })) => {
                    let payload =
                        crate::reach::event_payload(name.as_deref(), id.as_deref(), &data)?;
                    if id.is_some() || name.as_deref() != Some(payload.event_type.as_str()) {
                        return Err(crate::reach::invalid());
                    }
                    if payload.event_type == "stream_incomplete" {
                        let ended = crate::catch_up::stream_ended(&payload);
                        if renewed || !crate::catch_up::credential_ended_the_stream(&ended) {
                            return Err(ended);
                        }
                        crate::catch_up::renew_for_ended_stream(http, stop, opened_under, ended)?;
                        renewed = true;
                        break;
                    }
                    if payload.event_type == "reach_changed" {
                        return Err(CoreError::CopyExpired {
                            reason: "reach_changed".into(),
                            server: None,
                        });
                    }
                    if payload.event_type != "stream_cursor" {
                        return Err(crate::reach::invalid());
                    }
                    let cursor = payload.cursor.ok_or_else(crate::reach::invalid)?;
                    let instance = payload
                        .instance_id
                        .filter(|s| !s.is_empty())
                        .ok_or_else(crate::reach::invalid)?;
                    let fence = payload
                        .reach
                        .filter(|s| crate::reach::valid_fence(s))
                        .ok_or_else(crate::reach::invalid)?;
                    crate::reach::cursor(&cursor).ok_or_else(crate::reach::invalid)?;
                    return Ok(Head {
                        instance,
                        cursor,
                        fence,
                        fingerprint: payload.cursor_fingerprint,
                    });
                }
                Ok(None) | Err(_) => break,
            }
        }
    }
    Err(CoreError::StreamIncomplete {
        reason: "read_failed".into(),
        server: None,
    })
}
