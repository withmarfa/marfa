use std::sync::atomic::AtomicBool;

use super::events::{judged, refused};
use crate::catch_up;
use crate::error::CoreError;
use crate::http::Http;
use crate::model::HydrateRestart;
use crate::sse::Frame;
use crate::store::restored::LogEvent;
use crate::store::{self, LogPosition, LogProgress};
use crate::{Core, Result};

/// How many events a replay reads between two records of how far it got, where none shows a write.
const PASSED_PER_RECORD: u32 = 1_000;

/// `device/restored-checked-before-clear`, for a copy that dropped its cursor: records what each event shows in one transaction with the event as the kept position's progress, and starts each read from that progress. Such a copy cannot catch up, so the next read of its log compares that event first.
pub(super) fn replayed(
    core: &Core,
    http: &Http,
    head: &str,
    stop: &AtomicBool,
) -> Result<Option<HydrateRestart>> {
    let position = store::log_position(&*core.conn()?)?.ok_or_else(crate::reach::invalid)?;
    let mut passed = 0;
    read_on(core, http, position, head, stop, &mut |shown, progress| {
        passed += 1;
        if shown.is_none() && passed % PASSED_PER_RECORD != 0 {
            return Ok(());
        }
        crate::busy::retrying(&core.conn, stop, || {
            let mut conn = core.conn()?;
            let tx = conn.transaction()?;
            if let Some(event) = &shown {
                event.record(&tx)?;
            }
            store::log_progressed(&tx, progress.clone())?;
            tx.commit()?;
            Ok(())
        })
    })
}

/// The same for a copy that holds its cursor, recording nothing: a catch-up can start from that cursor again, so only the transaction that replaces it may record what the log showed since.
pub(super) fn shown_since(
    core: &Core,
    http: &Http,
    position: LogPosition,
    head: &str,
    stop: &AtomicBool,
) -> Result<std::result::Result<Vec<LogEvent>, HydrateRestart>> {
    let mut events = Vec::new();
    let went = read_on(core, http, position, head, stop, &mut |shown, _| {
        events.extend(shown);
        Ok(())
    })?;
    Ok(went.map_or(Ok(events), Err))
}

/// Tells `keep` how far it read at each event, with the event where it is of a row asked about.
fn read_on(
    core: &Core,
    http: &Http,
    mut position: LogPosition,
    head: &str,
    stop: &AtomicBool,
    keep: &mut dyn FnMut(Option<LogEvent>, &LogProgress) -> Result<()>,
) -> Result<Option<HydrateRestart>> {
    // In a folder each event also settles what an earlier fill found of its item.
    let asked = {
        let conn = core.conn()?;
        match store::restored::in_folder(&conn)? {
            true => None,
            false => Some(store::restored::asked_of_the_log(&conn)?),
        }
    };
    let pace = core.watch.follow_pace();
    let head = crate::reach::cursor(head).ok_or_else(crate::reach::invalid)?;
    let mut idle = 0;
    let mut renewed_at: Option<String> = None;
    'reads: loop {
        catch_up::refuse_if_stopped(stop)?;
        let (held, fingerprint, anchor) = position.reading();
        let mut opening = crate::restored::Opening::compared(&held, fingerprint, anchor)?;
        let (from, sent) = (opening.from(), opening.fingerprint().map(str::to_string));
        let checked = sent.is_some();
        let frames = match refused(catch_up::ask_unless_stopped(stop, http, move |http| {
            catch_up::open(http, &from, sent.as_deref(), pace.whole_stream)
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
            let payload = match crate::reach::event_payload(name.as_deref(), id.as_deref(), &data) {
                // An event this release cannot read shows nothing, and a copy that met one still has to fill.
                Err(error) if id.is_some() && opened && opening.settled() => {
                    crate::telemetry::degraded!(&error);
                    continue;
                }
                payload => payload?,
            };
            let kind = name.unwrap_or_else(|| payload.event_type.clone());
            let settled = opening.settled();
            let again = match judged(checked, &mut opening, &kind, id.as_deref(), &payload, &held)?
            {
                Err(went) => return Ok(Some(went)),
                Ok(again) => again,
            };
            match (kind.as_str(), id) {
                ("stream_incomplete", _) => {
                    let ended = catch_up::stream_ended(&payload);
                    let (reached, ..) = position.reading();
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
                // A log without the event it was read from, or with one the copy never took up to its cursor, proves nothing of what follows.
                (_, Some(_))
                    if opened
                        && asked.is_some()
                        && if again { settled } else { !opening.proven() } =>
                {
                    return Ok(Some(HydrateRestart::HeadAgedOut));
                }
                (_, Some(_)) if opened && again => {}
                (_, Some(id)) if opened => {
                    if crate::reach::cursor(&id).ok_or_else(crate::reach::invalid)? > head {
                        return Ok(None);
                    }
                    let progress = LogProgress::at(id, &kind, &payload);
                    let event = LogEvent::of(&kind, payload);
                    let event = event
                        .filter(|event| asked.as_ref().is_none_or(|asked| event.named_in(asked)));
                    keep(event, &progress)?;
                    (position.progress, took) = (Some(progress), true);
                }
                _ => return Err(crate::reach::invalid()),
            }
        }
        idle = if took { 0 } else { idle + 1 };
        if idle == catch_up::IDLE_READS {
            return Err(CoreError::StreamIncomplete {
                reason: "read_failed".into(),
                server: None,
            });
        }
    }
}
