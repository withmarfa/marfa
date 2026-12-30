//! The pass ends at the first failure of the environment: going on would ask a server that cannot answer once for every row, a connection timeout each.

use std::sync::atomic::AtomicBool;

use crate::error::CoreError;
use crate::http::{Http, INSTANCE_CHANGED};
use crate::model::{BlockedReason, QueuedWrite, Verdict, WriteKind};
use crate::telemetry;
use crate::{Core, Result, reach, store};

mod address;
mod answered;
mod classify;
mod create_edges;
mod ends;
mod flush;
mod lookups;
mod outgoing;
mod pages;
mod read_back;
mod report;
mod resend;
mod rows;
mod send;
mod settle;
mod stuck;
#[cfg(test)]
mod tests;
mod unshown;
mod walk;

pub(crate) use ends::ends_the_drain;
pub(crate) use flush::Flushed;
#[cfg(test)]
pub(crate) use flush::TEST_AFTER_FLUSH;
use read_back::ReachChange;
pub(crate) use read_back::{
    ReadBack, apply_read_back, finds_made, land_lost_create, let_go_outside_slice, read_back,
    withdraw_read_backs,
};
pub(crate) use report::Cut;
pub use report::{DrainReport, DrainVerdict};
pub(crate) use send::any_owed;
use send::{Pass, send_queue};
pub(crate) use settle::against_its_own;
pub(crate) use unshown::{
    Base, decide_edits_behind, keep_late, place_edits_behind, place_over, place_queued, typed_over,
};

fn judged(conn: &rusqlite::Connection, row: &QueuedWrite) -> Result<bool> {
    let (WriteKind::WriteRows, Some(item), Some(table)) =
        (row.kind, row.item_id.as_deref(), row.table.as_deref())
    else {
        return Ok(false);
    };
    Ok(store::read_of(conn, &row.id)?.is_some()
        && crate::tables::state(conn, item, table)?.as_deref() == Some(crate::tables::WHOLE))
}

/// A dead write, or one blocked until something outside the queue changes, is no reason to drain.
pub(crate) fn would_send(core: &Core) -> Result<bool> {
    let conn = core.conn()?;
    let sendable = store::waiting_writes(&conn)?
        .iter()
        .any(|row| match row.verdict {
            None => true,
            Some(Verdict::Blocked) => {
                row.blocked_reason() == Some(BlockedReason::CredentialRefused)
                    || row.reason.as_deref() == Some(crate::model::AWAITING_DEPENDENCY)
            }
            Some(_) => false,
        });
    Ok(sendable
        || send::any_owed(&conn)?
        || crate::body::rule::waiting(&conn)?
        || crate::body::rule::has_answer_work(&conn)?)
}

pub fn drain(core: &Core, stop: &AtomicBool) -> Result<DrainReport> {
    drain_keeping(core, stop).map_err(|cut| cut.error)
}

pub(crate) fn drain_keeping(
    core: &Core,
    stop: &AtomicBool,
) -> std::result::Result<DrainReport, Cut> {
    let op = telemetry::operation!("drain", answered, held, undelivered, unsent, unmade);
    let result = drain_checked(core, stop);
    // A lost renewal record can make the next drain resend an upload.
    if let Ok(conn) = core.conn() {
        let _ = core.write_down_renewals(&conn);
    }
    if let Ok(report) = &result {
        core.owe_drain(report.undelivered > 0 || report.unavailable.is_some());
    }
    telemetry::ended!(op, result.as_ref().map_err(|cut| &cut.error), |report| {
        outcome = if report.stopped.is_some() {
            "credential_refused"
        } else if report.unavailable.is_some() {
            "unavailable"
        } else {
            "ok"
        },
        answered = report.answered,
        held = report.held,
        undelivered = report.undelivered,
        unsent = report.unsent,
        unmade = report.unmade,
    });
    result
}

fn drain_checked(core: &Core, stop: &AtomicBool) -> std::result::Result<DrainReport, Cut> {
    // The handle before the server, so a second opener with no server is
    // told the real reason it may not write.
    core.lock.refuse_unless_writer()?;
    // Whatever opened the store, a folder's queue holds only what its scan
    // read until the person agrees.
    if crate::folder::waiting(&*core.conn()?)? {
        return Err(crate::error::CoreError::FirstSyncWaiting.into());
    }
    // Each answer is read back under the copy's reach, so a copy without
    // one would send a write and then fail to settle it, on every pass.
    crate::catch_up::refuse_unless_current(&mut *core.conn()?)?;
    let _late = core.late_edges()?;
    let result = drain_inner(core, stop);
    // An answer that came in is settled before a stop raised during its
    // request is honored, including for the last write in the queue.
    match crate::catch_up::refuse_if_stopped(stop) {
        Ok(()) => result,
        Err(error) => Err(Cut {
            error,
            settled: result.map_or_else(|cut| cut.settled, Box::new),
        }),
    }
}

// With no server and writes waiting, a run that holds sends records the restore check it could not make.
fn http_or_check_unmade<'a>(core: &'a Core, stop: &AtomicBool) -> Result<&'a Http> {
    core.http().or_else(|unreached| {
        if !store::waiting_writes(&*core.conn()?)?.is_empty() {
            core.cleared_to_send(stop)?;
        }
        Err(unreached)
    })
}

fn drain_inner(core: &Core, stop: &AtomicBool) -> std::result::Result<DrainReport, Cut> {
    crate::catch_up::refuse_if_stopped(stop)?;
    // Queued writes and their natural-key lookups name the copy's instance
    // so a replacement refuses them even after the pass confirmed the origin.
    // Credential renewal uses the exempt authentication endpoints.
    let (http, generation) =
        crate::catch_up::naming_instance(core, http_or_check_unmade(core, stop)?)?;
    let mut pass = ReachChange::default();
    pass.confirmation = http.confirmation().cloned();
    let mut report = DrainReport::empty();
    let mut caught_up = false;
    let mut sent = send_queue(&mut Pass::new(
        core,
        &http,
        generation,
        stop,
        &mut pass,
        &mut report,
        &mut caught_up,
    ));
    // No host owes a drain for a write it was not told is waiting, so one an
    // answer queued goes out in this drain, as a pass of its own, as does a
    // create held back for the answers it waits on, whose own answer can queue
    // one more. One write that failed for a reason of its own keeps no held
    // create for the next drain.
    //
    // Each pass cut short was answered an upload, so those end with the uploads.
    let mut closing = 0;
    while sent.is_ok() && !pass.changed() {
        if !std::mem::take(&mut pass.cut_short) {
            let goes_on = (pass.follow_up && report.has_nothing_left())
                || (pass.deferred > 0 && report.server_takes_writes());
            if !goes_on || closing == 2 {
                break;
            }
            closing += 1;
            pass.closing = true;
        }
        pass.follow_up = false;
        pass.deferred = 0;
        pass.later = true;
        let mut later = DrainReport::empty();
        sent = send_queue(&mut Pass::new(
            core,
            &http,
            generation,
            stop,
            &mut pass,
            &mut later,
            &mut caught_up,
        ));
        // A later pass leaves alone what an earlier one did not deliver.
        later.undelivered += report.undelivered;
        report.absorb(later);
    }
    // Held back for a pass that did not run, they still wait. Those a refused
    // credential parked are counted in `stopped`.
    if report.stopped.is_none() {
        report.undelivered += pass.deferred;
    }
    let result = match sent {
        // A failed lookup can report an instance change without expiring the copy.
        Err(CoreError::CopyExpired { reason, server }) if reason == INSTANCE_CHANGED => {
            expire_for_another_instance(core, generation)
                .and(Err(CoreError::CopyExpired { reason, server }))
        }
        result => result,
    };
    // Expiry must persist even when the caller needs the pass's own outcome first.
    let ended = match (result, pass.expire(core)) {
        (Err(error), _) | (Ok(()), Err(error)) => Some(error),
        (Ok(()), Ok(Some(expired))) if report.has_nothing_left() => Some(expired),
        (Ok(()), Ok(_)) => None,
    };
    match ended {
        Some(error) => Err(Cut {
            error,
            settled: Box::new(report),
        }),
        None => Ok(report),
    }
}

fn expire_for_another_instance(core: &Core, generation: u64) -> Result<()> {
    let mut conn = core.conn()?;
    let tx = conn.transaction()?;
    if reach::generation(&tx)? == generation {
        crate::catch_up::expire_for_another_instance(&tx, generation, None)?;
    }
    tx.commit()?;
    Ok(())
}

/// Nothing waits on this read, so a server that does not answer fails nothing, and the next drain asks again.
fn read_limit_refused(core: &Core, http: &Http, stop: &AtomicBool) -> Result<()> {
    if !store::limit_refused(&*core.conn()?)? {
        return Ok(());
    }
    match crate::catch_up::refuse_another_instance_until(core, http, stop) {
        Err(error) if error.is_environmental() => {
            telemetry::degraded!(&error);
            Ok(())
        }
        other => other.map(drop),
    }
}
