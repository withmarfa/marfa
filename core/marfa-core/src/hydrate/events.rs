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

/// An event the log shows past the position it was read from.
pub(super) type Replay<'a> = &'a mut dyn FnMut(&str, &EventPayload) -> Result<()>;

/// Reads the log from `from`, sending `fingerprint` for the event at it, as far as the first event after its cursor, for the copy holding `head`, comparing `anchor`'s event where one is given; with `replay`, reads on to the log's end and hands it each event past the cursor.
pub(super) fn log_held(
    http: &Http,
    from: &str,
    fingerprint: Option<&str>,
    head: &str,
    mut anchor: Option<&mut crate::restored::Opening>,
    mut replay: Option<Replay<'_>>,
    stop: &AtomicBool,
) -> Result<Option<HydrateRestart>> {
    let mut renewed = false;
    for _ in 0..HEAD_ATTEMPTS {
        crate::catch_up::refuse_if_stopped(stop)?;
        let (asked, sent) = (from.to_string(), fingerprint.map(str::to_string));
        // `reach/copy-reach-refused`.
        let reader = match crate::catch_up::ask_unless_stopped(stop, http, move |http| {
            http.open_events(Some(&asked), sent.as_deref(), HEAD_READ_TIMEOUT)
        }) {
            Err(CoreError::CopyExpired { reason, .. }) if reason == "reach_changed" => {
                return Ok(Some(HydrateRestart::ReachChanged));
            }
            // `device/expire-log-went-back`.
            Err(CoreError::CopyExpired { reason, .. })
                if crate::catch_up::divergence(&reason) == Some(HydrateRestart::HeadPastLog) =>
            {
                return Ok(Some(HydrateRestart::HeadPastLog));
            }
            reader => reader?,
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
                    if kind == "stream_cursor"
                        && fingerprint.is_some()
                        && payload.resume_checked.is_none()
                    {
                        return Err(crate::catch_up::resume_unchecked());
                    }
                    let mut again = false;
                    if let Some(opening) = anchor.as_deref_mut() {
                        match opening.heard(kind, id.as_deref(), &payload) {
                            crate::restored::Heard::Went(_) => {
                                return Ok(Some(HydrateRestart::HeadPastLog));
                            }
                            crate::restored::Heard::Unchecked => {
                                return Err(crate::catch_up::resume_unchecked());
                            }
                            crate::restored::Heard::AgedOut => {
                                return Ok(Some(HydrateRestart::HeadAgedOut));
                            }
                            crate::restored::Heard::Again => again = true,
                            crate::restored::Heard::Take => {}
                        }
                    }
                    if let Some(reason) = crate::catch_up::diverged(kind, &payload, head) {
                        return Ok(Some(
                            crate::catch_up::divergence(&reason)
                                .unwrap_or(HydrateRestart::HeadPastLog),
                        ));
                    }
                    match kind {
                        "reach_changed" => return Ok(Some(HydrateRestart::ReachChanged)),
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
                        _ if opened => match replay.as_deref_mut() {
                            None => return Ok(None),
                            Some(_) if kind == "stream_live" => return Ok(None),
                            Some(replay) if id.is_some() && !again => replay(kind, &payload)?,
                            Some(_) => {}
                        },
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
