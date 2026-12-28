use std::sync::atomic::AtomicBool;

use super::Fill;
use super::events::log_held;
use super::reached::Reached;
use crate::http::Http;
use crate::model::{HydrateRestart, SliceTier};
use crate::restored::Opening;
use crate::slice::SliceQuery;
use crate::store::{self, restored::CarriedRow};
use crate::{Core, Result};
use marfa_rules::wire::WireCatalog;

pub(super) enum Start {
    Fresh(Option<HydrateRestart>),
    Resume(Reached),
    Reread(HydrateRestart),
}

pub(super) struct Built<'a> {
    pub(super) instance: &'a str,
    pub(super) cursor: &'a str,
    pub(super) fence: &'a str,
    pub(super) types: &'a [String],
    pub(super) tier: SliceTier,
    pub(super) edge_types: &'a [String],
    pub(super) query: Option<&'a SliceQuery>,
}

/// `None` where the fill would be in place: same instance, reach and slice. Anything else may hold rows the key no longer reads, so it is cleared first.
pub(super) fn not_in_place(
    conn: &rusqlite::Connection,
    built: &Built<'_>,
    fill: Fill,
) -> Result<Option<&'static str>> {
    let refill = match store::refill(conn)? {
        None if fill == Fill::Again => crate::reach::refill_of_current(conn)?,
        refill => refill,
    };
    let Some(refill) = refill else {
        let elsewhere = store::meta_get(conn, store::META_INSTANCE_ID)?
            .is_some_and(|held| !held.is_empty() && held != built.instance);
        return Ok(Some(if elsewhere {
            HydrateRestart::InstanceChanged.as_str()
        } else if store::restored::restore_held(conn)? {
            HydrateRestart::HeadPastLog.as_str()
        } else {
            NOT_STALE
        }));
    };
    Ok(if refill.instance != built.instance {
        Some(HydrateRestart::InstanceChanged.as_str())
    } else if store::restored::restore_held(conn)? {
        Some(HydrateRestart::HeadPastLog.as_str())
    } else if refill.reach != built.fence {
        Some(HydrateRestart::ReachChanged.as_str())
    } else if !holds_built_slice(conn, built)? {
        Some(HydrateRestart::SliceChanged.as_str())
    } else if !not_behind(built.cursor, &refill.cursor) {
        Some(HydrateRestart::HeadPastLog.as_str())
    } else {
        None
    })
}

fn holds_built_slice(conn: &rusqlite::Connection, built: &Built<'_>) -> Result<bool> {
    Ok(
        store::meta_get(conn, store::META_SLICE_TYPES)?
            == Some(serde_json::to_string(built.types)?)
            && store::meta_get(conn, store::META_SLICE_TIER)?.as_deref()
                == Some(built.tier.as_str())
            && store::whole_edge_types(conn)? == built.edge_types
            && store::slice_query(conn)?.as_ref() == built.query,
    )
}

pub(crate) const NOT_STALE: &str = "not_stale";

fn not_behind(head: &str, held: &str) -> bool {
    matches!(
        (crate::reach::cursor(head), crate::reach::cursor(held)),
        (Some(head), Some(held)) if head >= held
    )
}

/// Stops answering at once, before a later step can fail and leave the copy answering.
pub(super) fn expire_if_built_elsewhere(
    core: &Core,
    instance: &str,
    fence: &str,
) -> Result<Option<HydrateRestart>> {
    let mut conn = core.conn()?;
    let elsewhere = if store::hydrated(&conn)? {
        if store::meta_get(&conn, store::META_INSTANCE_ID)?.as_deref() != Some(instance) {
            Some(HydrateRestart::InstanceChanged)
        } else if store::meta_get(&conn, crate::reach::FENCE)?.as_deref() != Some(fence) {
            Some(HydrateRestart::ReachChanged)
        } else {
            None
        }
    } else {
        store::refill(&conn)?.and_then(|built| {
            if built.instance != instance {
                Some(HydrateRestart::InstanceChanged)
            } else if built.reach != fence {
                Some(HydrateRestart::ReachChanged)
            } else {
                None
            }
        })
    };
    let Some(reason) = elsewhere else {
        return Ok(None);
    };
    let interrupted = store::meta_get(&conn, store::META_HYDRATE_RESUME)?.is_some();
    let tx = conn.transaction()?;
    match reason {
        HydrateRestart::InstanceChanged => crate::reach::expire_for_another_instance(&tx)?,
        _ => crate::reach::expire(&tx)?,
    }
    tx.commit()?;
    Ok(interrupted.then_some(reason))
}

/// A copy of this instance built under another reach, or under one it never recorded, with no restore found.
pub(super) fn checks_another_reach(
    conn: &rusqlite::Connection,
    instance: &str,
    fence: &str,
) -> Result<bool> {
    Ok(
        store::meta_get(conn, store::META_INSTANCE_ID)?.as_deref() == Some(instance)
            && crate::reach::built_under(conn)?.as_deref() != Some(fence)
            && !store::restored::restore_held(conn)?,
    )
}

/// What reading the log from the position an expiry kept found.
pub(super) struct Checked {
    pub(super) went: Option<HydrateRestart>,
    /// The log still holds the position, and where it was read on, every event since could be read.
    pub(super) proven: bool,
    /// A replay, in this attempt or an earlier one whose progress this attempt proved, marked receipts seen.
    pub(super) replayed: bool,
}

/// `device/hydrate-log-checked`, and under another reach `device/restored-checked-before-clear`: reads on to `head`, the head this hydration read, only while a receipt is unseen or a write it sent waits for its answer.
pub(super) fn position_checked(
    core: &Core,
    http: &Http,
    instance: &str,
    fence: &str,
    head: &str,
    stop: &AtomicBool,
) -> Result<Checked> {
    let unproven = Checked {
        went: None,
        proven: false,
        replayed: false,
    };
    let (position, replays) = {
        let conn = core.conn()?;
        // A refill compares its own cursor, and a restore already found keeps the copy aside.
        if store::refilling(&conn)? || store::restored::restore_held(&conn)? {
            return Ok(unproven);
        }
        let Some(position) = store::log_position(&conn)?.filter(|kept| kept.instance == instance)
        else {
            return Ok(unproven);
        };
        let replays = checks_another_reach(&conn, instance, fence)?
            && store::restored::any_unseen(&conn)?
            || asks_the_log(&conn)?;
        (position, replays)
    };
    // Progress exists only where a replay committed seen marks with it, so proving the log from it proves those marks too.
    let replayed_before = position.progress.is_some();
    let (cursor, fingerprint, anchor) = position.reading();
    if !position.reads_on() {
        return Ok(unproven);
    }
    let mut opening = Opening::compared(&*core.conn()?, &cursor, fingerprint, anchor)?;
    let read = if replays {
        super::replay::replayed(core, http, head, stop)?
    } else {
        log_held(http, &mut opening, &cursor, stop)?.map_or(Ok(true), Err)
    };
    Ok(match read {
        Ok(whole) => Checked {
            went: None,
            proven: whole,
            replayed: replays || replayed_before,
        },
        Err(HydrateRestart::HeadAgedOut) => unproven,
        Err(went) => Checked {
            went: Some(went),
            proven: false,
            replayed: false,
        },
    })
}

/// What the credential reads of the types the kept receipts name, where a copy of this instance is built under another reach.
pub(super) fn readable_now(
    core: &Core,
    http: &Http,
    catalog: &WireCatalog,
) -> Result<crate::reach::Readable> {
    let (types, edge_types) = store::restored::receipt_types(&*core.conn()?)?;
    crate::reach::Readable::asked(http, catalog, &types, &edge_types)
}

/// `device/hydrate-log-shows-writes`
fn asks_the_log(conn: &rusqlite::Connection) -> Result<bool> {
    Ok(!store::restored::in_folder(conn)? && !store::restored::asked_of_the_log(conn)?.is_empty())
}

pub(super) struct LogSince {
    /// The log holds the event at the copy's cursor.
    pub(super) proven: bool,
    /// Set where the log was read on to the head: what the transaction that replaces the cursor has yet to record of it.
    pub(super) shown: Option<Vec<CarriedRow>>,
    /// Every event since could be read, so a write none of them shows is one the log lacks.
    pub(super) whole: bool,
}

/// `device/hydrate-log-checked`, for the cursor the copy holds.
#[allow(clippy::too_many_arguments)]
pub(super) fn start_compared(
    core: &Core,
    http: &Http,
    restart: Option<HydrateRestart>,
    built: &Built<'_>,
    listings: &[String],
    catalog: &WireCatalog,
    log: &mut LogSince,
    stop: &AtomicBool,
) -> Result<Start> {
    let planned = match restart {
        Some(HydrateRestart::HeadPastLog | HydrateRestart::HeadAgedOut) => {
            return Ok(Start::Fresh(restart));
        }
        Some(_) => Start::Fresh(restart),
        None => resume_point(&*core.conn()?, built, listings)?,
    };
    // Rows already taken were indexed by the catalog the copy holds; a resumed walk would index the rest by another.
    let planned = match planned {
        Start::Resume(_) if catalog_differs(core, catalog)? => {
            Start::Fresh(Some(HydrateRestart::CatalogChanged))
        }
        planned => planned,
    };
    let held = {
        let conn = core.conn()?;
        let same_instance =
            store::meta_get(&conn, store::META_INSTANCE_ID)?.as_deref() == Some(built.instance);
        match store::meta_get(&conn, store::META_EVENT_CURSOR)?
            .filter(|cursor| same_instance && crate::reach::cursor(cursor).is_some())
        {
            Some(cursor) => {
                let opening = Opening::read(&conn, &cursor, true)?;
                // A fill that goes on replays the log from the same cursor itself.
                let place = match !matches!(planned, Start::Resume(_)) && asks_the_log(&conn)? {
                    true => store::place_in_log(&conn)?.filter(store::LogPosition::reads_on),
                    false => None,
                };
                Some((opening, cursor, place))
            }
            None => None,
        }
    };
    let Some((mut opening, cursor, place)) = held else {
        return Ok(planned);
    };
    let went = match place {
        Some(place) => match super::replay::logged_since(core, http, place, built.cursor, stop)? {
            Ok((whole, rows)) => {
                (log.whole, log.shown) = (whole, Some(rows));
                None
            }
            Err(went) => Some(went),
        },
        None => log_held(http, &mut opening, &cursor, stop)?,
    };
    log.proven = went.is_none() && (log.shown.is_some() || compared(core, &opening)?);
    Ok(match (went, planned) {
        (None, planned) => planned,
        (Some(HydrateRestart::ReachChanged), _) => Start::Reread(HydrateRestart::ReachChanged),
        // A log aged past the cursor shows no restore.
        (Some(HydrateRestart::HeadAgedOut), Start::Fresh(reason)) => Start::Fresh(reason),
        (Some(gap), _) => Start::Fresh(Some(gap)),
    })
}

/// Whether the log held the event at the cursor. A folder's copy goes on from one that let go of it.
fn compared(core: &Core, opening: &Opening) -> Result<bool> {
    Ok(opening.proven() || store::restored::in_folder(&*core.conn()?)?)
}

fn resume_point(
    conn: &rusqlite::Connection,
    built: &Built<'_>,
    listings: &[String],
) -> Result<Start> {
    if store::hydration_complete(conn)? {
        return Ok(Start::Fresh(None));
    }
    let Some(reached) = store::meta_get(conn, store::META_HYDRATE_RESUME)?
        .and_then(|point| serde_json::from_str::<Reached>(&point).ok())
    else {
        return Ok(Start::Fresh(None));
    };
    let fence = store::meta_get(conn, crate::reach::FENCE)?;
    Ok(
        if store::meta_get(conn, store::META_INSTANCE_ID)?.as_deref() != Some(built.instance) {
            Start::Fresh(Some(HydrateRestart::InstanceChanged))
        } else if fence.as_deref() != Some(built.fence) {
            Start::Fresh(Some(HydrateRestart::ReachChanged))
        } else if !holds_built_slice(conn, built)?
            || reached.indices(listings, built.edge_types).is_none()
        {
            Start::Fresh(Some(HydrateRestart::SliceChanged))
        } else if store::meta_get(conn, store::META_EVENT_CURSOR)?.is_none()
            // `device/schema-upgrade-restarts-fill`.
            || store::meta_get(conn, store::META_HYDRATE_FROM_START)?.is_some()
        {
            Start::Fresh(None)
        } else {
            Start::Resume(reached)
        },
    )
}

/// `device/schema-upgrade-refill-compares`: `None` where the refill may fill in place, as far as the last event the copy took says.
pub(super) fn refill_compared(
    core: &Core,
    http: &Http,
    head: &str,
    log: &mut LogSince,
    stop: &AtomicBool,
) -> Result<Option<Start>> {
    let ((cursor, fingerprint, anchor), asks) = {
        let conn = core.conn()?;
        let Some(refill) = store::refill(&conn)? else {
            return Ok(None);
        };
        if crate::reach::cursor(&refill.cursor).is_none() {
            return Ok(None);
        }
        let (fingerprint, anchor) = (refill.fingerprint, store::restored::anchor(&conn)?);
        // A refill owed because the log aged past the cursor compares nothing.
        if !Opening::compared(&conn, &refill.cursor, fingerprint.clone(), anchor.clone())?
            .compares()
        {
            return Ok(None);
        }
        // The position goes once the fill begins, which then replays the log from its own cursor.
        match store::log_position(&conn)? {
            Some(position) => (position.reading(), asks_the_log(&conn)?),
            None => ((refill.cursor, fingerprint, anchor), false),
        }
    };
    let mut opening = Opening::compared(&*core.conn()?, &cursor, fingerprint, anchor)?;
    let went = match asks {
        true => {
            let read = super::replay::replayed(core, http, head, stop)?;
            log.whole = read == Ok(true);
            read.err()
        }
        false => log_held(http, &mut opening, &cursor, stop)?,
    };
    log.proven = went.is_none() && (asks || compared(core, &opening)?);
    log.shown = (asks && log.proven).then(Vec::new);
    Ok(match went {
        Some(HydrateRestart::ReachChanged) => Some(Start::Reread(HydrateRestart::ReachChanged)),
        Some(HydrateRestart::HeadPastLog) => Some(Start::Fresh(Some(HydrateRestart::HeadPastLog))),
        _ => None,
    })
}

/// `device/hydrate-icon-only-catalog`: a catalog differing only in icons or creatability is adopted.
fn catalog_differs(core: &Core, catalog: &WireCatalog) -> Result<bool> {
    let mut conn = core.conn()?;
    let tx = conn.transaction()?;
    match store::replace_catalog(&tx, catalog)? {
        store::CatalogChange::Unchanged => Ok(false),
        store::CatalogChange::UnindexedOnly => {
            tx.commit()?;
            Ok(false)
        }
        store::CatalogChange::Changed => Ok(true),
    }
}
