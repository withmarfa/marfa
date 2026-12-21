use std::sync::atomic::AtomicBool;

use super::events::{judged, refused};
use crate::catch_up;
use crate::error::CoreError;
use crate::http::Http;
use crate::model::HydrateRestart;
use crate::sse::Frame;
use crate::store::{self, LogProgress};
use crate::{Core, Result};

/// Reads in a row that take no event before the replay gives up.
const IDLE_READS: usize = 3;

/// `device/restored-checked-before-clear`: marks the receipts each event from the kept position to `head` shows, recording each event as the position's progress in the same transaction, and starts each read from that progress.
pub(super) fn replayed(
    core: &Core,
    http: &Http,
    head: &str,
    stop: &AtomicBool,
) -> Result<Option<HydrateRestart>> {
    let pace = core.watch.follow_pace();
    let head = crate::reach::cursor(head).ok_or_else(crate::reach::invalid)?;
    let mut idle = 0;
    let mut renewed_at: Option<String> = None;
    'reads: loop {
        catch_up::refuse_if_stopped(stop)?;
        let position = store::log_position(&*core.conn()?)?.ok_or_else(crate::reach::invalid)?;
        let (mut reached, fingerprint, anchor) = position.reading();
        let held = reached.clone();
        let mut opening = crate::restored::Opening::compared(&reached, fingerprint, anchor)?;
        let (from, sent) = (opening.from(), opening.fingerprint().map(str::to_string));
        let checked = sent.is_some();
        let frames = match refused(catch_up::ask_unless_stopped(stop, http, move |http| {
            catch_up::open(http, &from, sent.as_deref(), catch_up::STREAM_HARD_BOUND)
        }))? {
            Ok(frames) => frames,
            Err(went) => return Ok(Some(went)),
        };
        let opened_under = http.authorization();
        let (mut connected, mut opened, mut took) = (false, false, false);
        loop {
            let wait = match connected {
                true => pace.between_frames,
                false => pace.first_frame,
            };
            let Ok(Ok(frame)) = catch_up::next_frame(&frames, wait, stop)? else {
                break;
            };
            connected = true;
            let Frame::Event { id, name, data } = frame else {
                continue;
            };
            let payload = crate::reach::event_payload(name.as_deref(), id.as_deref(), &data)?;
            let kind = name.as_deref().unwrap_or(&payload.event_type);
            let again = match judged(
                checked,
                Some(&mut opening),
                kind,
                id.as_deref(),
                &payload,
                &held,
            )? {
                Err(went) => return Ok(Some(went)),
                Ok(again) => again,
            };
            match (kind, id) {
                ("stream_incomplete", _) => {
                    let ended = catch_up::stream_ended(&payload);
                    if !catch_up::credential_ended_the_stream(&ended)
                        || renewed_at.as_deref() == Some(reached.as_str())
                    {
                        return Err(ended);
                    }
                    catch_up::renew_for_ended_stream(http, stop, opened_under, ended)?;
                    renewed_at = Some(reached);
                    continue 'reads;
                }
                ("stream_cursor", None) if !opened => opened = true,
                ("stream_live", None) if opened => {
                    let live = payload
                        .cursor
                        .as_deref()
                        .and_then(crate::reach::cursor)
                        .ok_or_else(crate::reach::invalid)?;
                    return Ok((live < head).then_some(HydrateRestart::HeadPastLog));
                }
                (_, Some(_)) if opened && again => {}
                (_, Some(id)) if opened => {
                    if crate::reach::cursor(&id).ok_or_else(crate::reach::invalid)? > head {
                        return Ok(None);
                    }
                    let progress = LogProgress {
                        cursor: id.clone(),
                        fingerprint: payload.event_fingerprint.clone(),
                        print: store::restored::event_print(kind, &payload),
                    };
                    crate::busy::retrying(&core.conn, stop, || {
                        let mut conn = core.conn()?;
                        let tx = conn.transaction()?;
                        store::restored::receipts_seen(&tx, kind, &payload)?;
                        store::log_progressed(&tx, progress.clone())?;
                        tx.commit()?;
                        Ok(())
                    })?;
                    (reached, took) = (id, true);
                }
                _ => return Err(crate::reach::invalid()),
            }
        }
        idle = if took { 0 } else { idle + 1 };
        if idle == IDLE_READS {
            return Err(CoreError::StreamIncomplete {
                reason: "read_failed".into(),
                server: None,
            });
        }
    }
}
