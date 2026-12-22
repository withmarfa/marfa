use std::sync::atomic::AtomicBool;

use super::events::log_held;
use super::reached::Reached;
use crate::http::Http;
use crate::model::{HydrateRestart, SliceTier};
use crate::slice::SliceQuery;
use crate::store;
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
) -> Result<Option<&'static str>> {
    let Some(refill) = store::refill(conn)? else {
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
    /// The log still holds the position, and under another reach showed the receipts each event since it names.
    pub(super) proven: bool,
    /// A replay, in this attempt or an earlier one whose progress this attempt proved, marked receipts seen.
    pub(super) replayed: bool,
}

/// `device/hydrate-log-checked`, and under another reach `device/restored-checked-before-clear`: reads on to `head`, the head this hydration read, only while a receipt is unseen.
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
        let replays =
            checks_another_reach(&conn, instance, fence)? && store::restored::any_unseen(&conn)?;
        (position, replays)
    };
    // Progress exists only where a replay committed seen marks with it, so proving the log from it proves those marks too.
    let replayed_before = position.progress.is_some();
    let (cursor, fingerprint, anchor) = position.reading();
    let mut opening = crate::restored::Opening::compared(&cursor, fingerprint, anchor)?;
    if !opening.compares() && crate::reach::cursor(&cursor) != Some(0) {
        return Ok(unproven);
    }
    let went = if replays {
        super::replay::replayed(core, http, head, stop)?
    } else {
        let (from, fingerprint) = (opening.from(), opening.fingerprint().map(str::to_string));
        log_held(
            http,
            &from,
            fingerprint.as_deref(),
            &cursor,
            Some(&mut opening),
            stop,
        )?
    };
    Ok(match went {
        None => Checked {
            went: None,
            proven: true,
            replayed: replays || replayed_before,
        },
        Some(HydrateRestart::HeadAgedOut) => unproven,
        went => Checked {
            went,
            proven: false,
            replayed: false,
        },
    })
}

/// What the credential reads of the types the receipts still unseen name, where a copy of this instance is built under another reach.
pub(super) fn readable_now(
    core: &Core,
    http: &Http,
    catalog: &WireCatalog,
) -> Result<crate::reach::Readable> {
    let (types, edge_types) = store::restored::unseen_types(&*core.conn()?)?;
    crate::reach::Readable::asked(http, catalog, &types, &edge_types)
}

pub(super) fn resume_point(
    core: &Core,
    http: &Http,
    instance: &str,
    fence: &str,
    built: &Built<'_>,
    listings: &[String],
    stop: &AtomicBool,
) -> Result<Start> {
    let (reached, head, from_start, fingerprint) = {
        let conn = core.conn()?;
        if store::hydration_complete(&conn)? {
            return Ok(Start::Fresh(None));
        }
        let point = store::meta_get(&conn, store::META_HYDRATE_RESUME)?;
        let head = store::meta_get(&conn, store::META_EVENT_CURSOR)?;
        let fingerprint = store::cursor_fingerprint(&conn)?;
        let (Some(point), Some(head)) = (point, head) else {
            return Ok(Start::Fresh(None));
        };
        let from_start = store::meta_get(&conn, store::META_HYDRATE_FROM_START)?.is_some();
        let Ok(reached) = serde_json::from_str::<Reached>(&point) else {
            return Ok(Start::Fresh(None));
        };
        if store::meta_get(&conn, store::META_INSTANCE_ID)?.as_deref() != Some(instance) {
            return Ok(Start::Fresh(Some(HydrateRestart::InstanceChanged)));
        }
        if store::meta_get(&conn, crate::reach::FENCE)?.as_deref() != Some(fence) {
            return Ok(Start::Fresh(Some(HydrateRestart::ReachChanged)));
        }
        if !holds_built_slice(&conn, built)?
            || reached.indices(listings, built.edge_types).is_none()
        {
            return Ok(Start::Fresh(Some(HydrateRestart::SliceChanged)));
        }
        (reached, head, from_start, fingerprint)
    };
    Ok(
        match log_held(http, &head, fingerprint.as_deref(), &head, None, stop)? {
            Some(HydrateRestart::ReachChanged) => Start::Reread(HydrateRestart::ReachChanged),
            Some(gap) => Start::Fresh(Some(gap)),
            // `device/schema-upgrade-restarts-fill`.
            None if from_start => Start::Fresh(None),
            None => Start::Resume(reached),
        },
    )
}

/// `device/schema-upgrade-refill-compares`: `None` where the refill may fill in place, as far as the last event the copy took says.
pub(super) fn refill_compared(
    core: &Core,
    http: &Http,
    stop: &AtomicBool,
) -> Result<Option<Start>> {
    let (mut opening, cursor) = {
        let conn = core.conn()?;
        let Some(refill) = store::refill(&conn)? else {
            return Ok(None);
        };
        if crate::reach::cursor(&refill.cursor).is_none() {
            return Ok(None);
        }
        (
            crate::restored::Opening::refilled(&conn, &refill.cursor, refill.fingerprint)?,
            refill.cursor,
        )
    };
    if !opening.compares() {
        return Ok(None);
    }
    let (from, fingerprint) = (opening.from(), opening.fingerprint().map(str::to_string));
    Ok(
        match log_held(
            http,
            &from,
            fingerprint.as_deref(),
            &cursor,
            Some(&mut opening),
            stop,
        )? {
            Some(HydrateRestart::ReachChanged) => Some(Start::Reread(HydrateRestart::ReachChanged)),
            Some(HydrateRestart::HeadPastLog) => {
                Some(Start::Fresh(Some(HydrateRestart::HeadPastLog)))
            }
            _ => None,
        },
    )
}

/// `device/hydrate-icon-only-catalog`: a catalog differing only in icons or creatability is adopted.
pub(super) fn catalog_differs(core: &Core, catalog: &WireCatalog) -> Result<bool> {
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
