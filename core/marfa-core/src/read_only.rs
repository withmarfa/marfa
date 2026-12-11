//! The server works `read_only` out as it answers a row (`items/read-only-current`); a registration or key change moves no row and sends no event, so a copy asks, every so often, what the server answers for one row of each source and type it holds, and one that holds a mark, and holds every row of that to it (`device/read-only-refresh`, `device/read-only-hold`, `device/read-only-marks-hold`).
//! A look moves rows a page at a time so a read of the copy gets through between two pages. It counts as made only after the last page: one that fails, is stopped or dies midway leaves the copy owing a look.

use std::collections::HashSet;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use rusqlite::Connection;

use crate::catch_up::{Pace, ask_unless_stopped, refuse_if_stopped};
use crate::error::CoreError;
use crate::http::{BULK_GET_LIMIT, Http};
use crate::reach::Context;
use crate::store::ReadOnlyKnown;
use crate::{Core, Result, store, telemetry};

/// The most rows of a source and type a look asks of, where the server leaves
/// the ones before out of its answer (`device/read-only-omitted`).
const ROWS_ASKED: usize = 3;

/// How long a look leaves the copy between two pages. The lock on the copy is
/// not fair, so one taken again at once could go on shutting a read out.
const BETWEEN_PAGES: Duration = Duration::from_millis(1);

/// Adds the rows it changed to `held`, which stands however the look ends.
pub(crate) fn refresh(
    core: &Core,
    context: &Context,
    http: &Http,
    stop: &AtomicBool,
    pace: &Pace,
    held: &mut u64,
) -> Result<()> {
    {
        let conn = core.conn()?;
        context.same_copy(&conn)?;
        if !store::read_only_owed(&conn, pace.read_only_every)? {
            return Ok(());
        }
    }
    let known = ask(core, context, http, stop)?;
    hold(core, context, stop, pace.read_only_page, &known, held)?;
    in_a_page(core, context, stop, store::mark_read_only_read)
}

/// Each source and type is asked of for its rows that hold no mark and for those that do, again with the next row of a kind it has not answered for. A row answered without the field has been answered for.
pub(crate) fn ask(
    core: &Core,
    context: &Context,
    http: &Http,
    stop: &AtomicBool,
) -> Result<ReadOnlyKnown> {
    let mut answered = HashSet::new();
    let mut known = ReadOnlyKnown::new();
    for skip in 0..ROWS_ASKED {
        let samples = {
            let conn = core.conn()?;
            context.same_copy(&conn)?;
            store::read_only_samples(&conn, skip)?
        };
        let (wanted, ids): (Vec<_>, Vec<_>) = samples
            .into_iter()
            .map(|sample| ((sample.source, sample.r#type, sample.marked), sample.id))
            .filter(|(kind, _)| !answered.contains(kind))
            .unzip();
        for ids in ids.chunks(BULK_GET_LIMIT) {
            let ids = ids.to_vec();
            let answers = ask_unless_stopped(stop, http, move |http| http.read_only_of(&ids))?;
            for answer in answers {
                let (source, r#type) = (answer.source, answer.r#type);
                let mut kinds = |marked: bool| {
                    answered.insert((source.clone(), r#type.clone(), marked));
                };
                let Some(read_only) = answer.read_only else {
                    kinds(false);
                    kinds(true);
                    continue;
                };
                let entry = known.entry((source.clone(), r#type.clone())).or_default();
                match (answer.read_only_reason.is_some(), read_only) {
                    (false, read_only) => {
                        entry.read_only = Some(read_only);
                        kinds(false);
                    }
                    (true, true) => {
                        entry.marks = Some(true);
                        kinds(true);
                    }
                    // A mark out of force: no registration may write the type, so no row of it is read only.
                    (true, false) => {
                        *entry = store::ReadOnlyAnswer {
                            read_only: Some(false),
                            marks: Some(false),
                        };
                        kinds(false);
                        kinds(true);
                    }
                }
            }
        }
        if wanted.iter().all(|kind| answered.contains(kind)) {
            break;
        }
    }
    Ok(known)
}

pub(crate) fn hold(
    core: &Core,
    context: &Context,
    stop: &AtomicBool,
    page: usize,
    known: &ReadOnlyKnown,
    held: &mut u64,
) -> Result<()> {
    for ((source, r#type), answer) in known {
        for part in [
            store::ReadOnlyPart::SourceAndType,
            store::ReadOnlyPart::Marks,
        ] {
            let mut after = 0;
            loop {
                let (changed, last) = in_a_page(core, context, stop, |conn| {
                    store::hold_read_only_page(conn, (source, r#type), *answer, part, after, page)
                })?;
                *held += changed;
                let Some(last) = last else { break };
                after = last;
                between_pages(source)?;
            }
        }
    }
    let mut after = String::new();
    loop {
        let (changed, last) = in_a_page(core, context, stop, |conn| {
            store::hold_read_only_beneath(conn, known, &after, page)
        })?;
        *held += changed;
        let Some(last) = last else { return Ok(()) };
        after = last;
        between_pages("beneath")?;
    }
}

/// A write of its own, so the copy's lock is let go as it ends.
fn in_a_page<T>(
    core: &Core,
    context: &Context,
    stop: &AtomicBool,
    write: impl FnMut(&Connection) -> Result<T>,
) -> Result<T> {
    refuse_if_stopped(stop)?;
    crate::busy::transaction(core, context, stop, write)
}

fn between_pages(of: &str) -> Result<()> {
    #[cfg(debug_assertions)]
    {
        let point = || format!("read-only-page:{of}");
        crate::fault::hold(point);
        if crate::fault::fails(point) {
            return Err(CoreError::Fault(format!("{} failed", point())));
        }
    }
    #[cfg(not(debug_assertions))]
    let _ = of;
    std::thread::sleep(BETWEEN_PAGES);
    Ok(())
}

/// Nothing, since the flag is advice and the next one asks again; only a server saying the copy has expired goes on.
pub(crate) fn contained(error: CoreError) -> Result<()> {
    if matches!(error, CoreError::CopyExpired { .. }) {
        return Err(error);
    }
    if !matches!(error, CoreError::Canceled) && !crate::folder::copy_changed(&error) {
        telemetry::degraded!(&error);
    }
    Ok(())
}
