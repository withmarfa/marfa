use std::sync::atomic::AtomicBool;

use super::events::{judged, refused};
use crate::catch_up;
use crate::error::CoreError;
use crate::http::Http;
use crate::model::HydrateRestart;
use crate::sse::Frame;
use crate::store::restored::CarriedRow;
use crate::store::{self, LogPosition, LogProgress};
use crate::wire::{EventPayload, RowsEvent};
use crate::{Core, Result};

/// How many events a replay reads between two records of how far it got, where none shows a write.
const PASSED_PER_RECORD: u32 = 1_000;

/// What a read of the log to the head found: why the copy starts afresh, or whether it could read every event.
type Read = std::result::Result<bool, HydrateRestart>;

/// `device/restored-checked-before-clear`, for a copy that dropped its cursor: records what each event shows in one transaction with the event as the kept position's progress, and starts each read from that progress. Such a copy cannot catch up, so the next read of its log compares that event first.
pub(super) fn replayed(core: &Core, http: &Http, head: &str, stop: &AtomicBool) -> Result<Read> {
    let (position, asked, asked_rows, folder) = {
        let conn = core.conn()?;
        (
            store::log_position(&conn)?.ok_or_else(crate::reach::invalid)?,
            store::restored::asked_of_the_log(&conn)?,
            crate::restored_rows::asked_of_the_log(&conn)?,
            store::restored::in_folder(&conn)?,
        )
    };
    let mut passed = 0;
    read_on(
        core,
        http,
        position,
        head,
        stop,
        &mut |kind, payload, progress| {
            passed += 1;
            let rows = payload.rows.as_ref();
            let rows = rows.filter(|event| crate::restored_rows::names_any(&asked_rows, event));
            // In a folder each event also settles what an earlier fill found of its item.
            let row = (folder || store::restored::names_any(&asked, payload))
                .then(|| CarriedRow::of(kind, payload))
                .flatten();
            if rows.is_none() && row.is_none() && passed % PASSED_PER_RECORD != 0 {
                return Ok(());
            }
            crate::busy::retrying(&core.conn, stop, || {
                let mut conn = core.conn()?;
                let tx = conn.transaction()?;
                if let Some(rows) = rows {
                    crate::restored_rows::seen_by(&tx, rows)?;
                }
                if let Some(row) = &row {
                    store::restored::logged_seen(&tx, row)?;
                }
                store::log_progressed(&tx, progress.clone())?;
                tx.commit()?;
                Ok(())
            })
        },
    )
}

/// What the log showed of the writes asked about, to record once the copy's cursor is replaced.
#[derive(Default)]
pub(super) struct Shown {
    rows: Vec<CarriedRow>,
    batches: Vec<RowsEvent>,
}

impl Shown {
    pub(super) fn record(&self, conn: &rusqlite::Connection) -> Result<()> {
        for row in &self.rows {
            store::restored::logged_seen(conn, row)?;
        }
        for batch in &self.batches {
            crate::restored_rows::seen_by(conn, batch)?;
        }
        Ok(())
    }
}

/// Whether every event could be read, and what those that name a write asked about show, for a copy that holds its cursor. A catch-up can start from that cursor again, so only the transaction that replaces it may record them.
pub(super) fn logged_since(
    core: &Core,
    http: &Http,
    position: LogPosition,
    head: &str,
    stop: &AtomicBool,
) -> Result<std::result::Result<(bool, Shown), HydrateRestart>> {
    let (asked, asked_rows) = {
        let conn = core.conn()?;
        (
            store::restored::asked_of_the_log(&conn)?,
            crate::restored_rows::asked_of_the_log(&conn)?,
        )
    };
    let mut shown = Shown::default();
    let read = read_on(core, http, position, head, stop, &mut |kind, payload, _| {
        if let Some(event) = &payload.rows
            && crate::restored_rows::names_any(&asked_rows, event)
        {
            shown.batches.push(event.without_values());
        }
        if store::restored::names_any(&asked, payload) {
            shown.rows.extend(CarriedRow::of(kind, payload));
        }
        Ok(())
    })?;
    Ok(read.map(|whole| (whole, shown)))
}

/// The items purged between the last event a folder's copy took and `head`. `None` where the log does not show every event between them.
pub(super) fn purged_since(
    core: &Core,
    http: &Http,
    head: &str,
    stop: &AtomicBool,
) -> Result<Option<Vec<String>>> {
    let position = {
        let conn = core.conn()?;
        match store::place_in_log(&conn)? {
            Some(place) => Some(place),
            None => store::log_position(&conn)?,
        }
    };
    let Some(position) = position else {
        return Ok(None);
    };
    let position = LogPosition {
        progress: None,
        ..position
    };
    let mut purged = Vec::new();
    let read = read_on(core, http, position, head, stop, &mut |kind, payload, _| {
        if kind == "item.purged" {
            purged.extend(payload.item.as_ref().map(|item| item.id.clone()));
        }
        Ok(())
    });
    match read {
        Ok(Ok(true)) => Ok(Some(purged)),
        // An event this release cannot read may be a purge.
        Ok(_) | Err(CoreError::Decoding(_) | CoreError::CopyExpired { .. }) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Tells `keep` each event after `position`, with how far it read.
fn read_on(
    core: &Core,
    http: &Http,
    mut position: LogPosition,
    head: &str,
    stop: &AtomicBool,
    keep: &mut dyn FnMut(&str, &EventPayload, &LogProgress) -> Result<()>,
) -> Result<Read> {
    let folder = store::restored::in_folder(&*core.conn()?)?;
    let mut unread = position.progress.as_ref().is_some_and(|read| read.unread);
    let pace = core.watch.follow_pace();
    let head = crate::reach::cursor(head).ok_or_else(crate::reach::invalid)?;
    let mut idle = 0;
    let mut renewed_at: Option<String> = None;
    'reads: loop {
        catch_up::refuse_if_stopped(stop)?;
        let (held, fingerprint, anchor) = position.reading();
        let mut opening =
            crate::restored::Opening::compared(&*core.conn()?, &held, fingerprint, anchor)?;
        let (from, sent) = (opening.from(), opening.fingerprint().map(str::to_string));
        let checked = sent.is_some();
        let frames = match refused(catch_up::ask_unless_stopped(stop, http, move |http| {
            catch_up::open(http, &from, sent.as_deref(), pace.whole_stream)
        }))? {
            Ok(frames) => frames,
            Err(went) => return Ok(Err(went)),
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
                // A copy that met an event this release cannot read still has to fill.
                Err(error) if !folder && id.is_some() && opened && opening.settled() => {
                    crate::telemetry::degraded!(&error);
                    unread = true;
                    continue;
                }
                payload => payload?,
            };
            let kind = name.unwrap_or_else(|| payload.event_type.clone());
            let settled = opening.settled();
            let again = match judged(checked, &mut opening, &kind, id.as_deref(), &payload, &held)?
            {
                Err(went) => return Ok(Err(went)),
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
                    return Ok(match live < head {
                        true => Err(HydrateRestart::HeadPastLog),
                        false => Ok(!unread),
                    });
                }
                // A log without the event it was read from, or with one the copy never took up to its cursor, proves nothing of what follows.
                (_, Some(_))
                    if opened && !folder && if again { settled } else { !opening.proven() } =>
                {
                    return Ok(Err(HydrateRestart::HeadAgedOut));
                }
                (_, Some(_)) if opened && again => {}
                (_, Some(id)) if opened => {
                    if crate::reach::cursor(&id).ok_or_else(crate::reach::invalid)? > head {
                        return Ok(Ok(!unread));
                    }
                    let progress = LogProgress {
                        unread,
                        ..LogProgress::at(id, &kind, &payload)
                    };
                    keep(&kind, &payload, &progress)?;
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
