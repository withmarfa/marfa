use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

use marfa_rules::catalog::Catalog;

use super::{Change, ChangeEvent, Slice};
use crate::model::{Subject, Tier};
use crate::reach::{self, Context};
use crate::slice::SliceQuery;
use crate::store;
use crate::wire::{EventPayload, WireEdge, WireItem};
use crate::{Core, Result};

const ITEM_CHANGES: [&str; 6] = [
    "item.created",
    "item.updated",
    "item.trashed",
    "item.restored",
    "item.state_changed",
    "metadata.changed",
];

pub(super) type Unexplained = (String, Option<String>);

pub(super) fn unexplained(
    catalog: &Catalog,
    slice: &Slice,
    kind: &str,
    payload: &EventPayload,
    refreshed: &HashSet<Unexplained>,
    pinned: bool,
) -> Option<Unexplained> {
    if !ITEM_CHANGES.contains(&kind) {
        return None;
    }
    let item = payload.item.as_ref()?;
    // A `system.*` row is held at either tier (`store::slice_takes`).
    if !pinned
        && !store::is_system(&item.r#type)
        && !slice
            .tier
            .takes(Tier::parse_wire(item.tier.as_deref()).ok()?)
    {
        return None;
    }
    if !catalog.known(&item.r#type) {
        let named = (item.r#type.clone(), None);
        return (!refreshed.contains(&named)).then_some(named);
    }
    if !pinned && !store::declares_type(catalog, &slice.types, &item.r#type) {
        return None;
    }
    let thumbnail = catalog.thumbnail_field(&item.r#type);
    item.properties
        .iter()
        .filter(|(name, value)| {
            thumbnail != Some(name.as_str())
                && value
                    .as_str()
                    .is_some_and(|text| text.starts_with("data:image/"))
        })
        .map(|(name, _)| (item.r#type.clone(), Some(name.clone())))
        .find(|named| !refreshed.contains(named))
}

pub(super) fn pinned_row(core: &Core, payload: &EventPayload) -> Result<bool> {
    match &payload.item {
        Some(item) => store::pinned(&*core.conn()?, &item.id),
        None => Ok(false),
    }
}

pub(super) struct Taken {
    pub(super) change: Option<Change>,
    pub(super) rows: Vec<Change>,
    pub(super) behind: bool,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn take(
    core: &Core,
    context: &Context,
    catalog: &Catalog,
    slice: &Slice,
    id: &str,
    kind: &str,
    payload: &EventPayload,
    leave_skipped: bool,
    stop: &AtomicBool,
) -> Result<Taken> {
    if leave_skipped && untouched(core, context, catalog, slice, kind, payload)? {
        let conn = core.conn()?;
        if !(store::restored::removes_row(kind) && store::restored::restore_held(&conn)?) {
            store::restored::receipts_seen(&conn, kind, payload)?;
        }
        return Ok(Taken {
            change: None,
            rows: Vec::new(),
            behind: true,
        });
    }
    // Each event's reads take the pins as they are now and confirm the instance afresh: a held stream outlives pin changes.
    let operation = {
        let conn = core.conn()?;
        context.same_copy(&conn)?;
        Context::capture_build(&conn)?
    };
    let entering = entering_row(core, &operation, catalog, slice, kind, payload)?;
    let read_rows = match &payload.rows {
        Some(rows) => crate::tables::rows_to_read(core, &operation, rows)?,
        None => None,
    };
    let reread = match &payload.item {
        Some(item) if kind == "item.purged" => Some(crate::tables::reread_naming(
            core, &operation, &item.id, stop,
        )?),
        _ => None,
    };
    let rows_changed = |item: String| Change {
        event: ChangeEvent::Applied(crate::tables::ROWS_CHANGED.into()),
        item_id: Some(item),
        edge_id: None,
        cursor: id.to_string(),
    };
    #[cfg(debug_assertions)]
    if payload.rows.is_some() {
        crate::fault::gate("gate-rows-event");
    }
    crate::busy::retrying(&core.conn, stop, || {
        store::with_journals_in_memory(&mut *core.conn()?, |tx| {
            operation.check(tx)?;
            let position = reach::cursor(id).ok_or_else(reach::invalid)?;
            if let Some(rows) = &payload.rows {
                let moved = store::move_last_activity(tx, &rows.item.id, &rows.last_activity_at)?;
                let applied = crate::tables::apply(tx, rows, read_rows.as_ref())?;
                store::restored::receipts_seen(tx, kind, payload)?;
                let behind =
                    leave_skipped && !moved.held && applied == crate::tables::Applied::Nothing;
                if !behind {
                    store::set_cursor(tx, id, payload.event_fingerprint.as_deref())?;
                    store::restored::set_anchor(
                        tx,
                        id,
                        &store::restored::event_print(kind, payload),
                    )?;
                }
                return Ok(Taken {
                    change: (moved.shown || applied == crate::tables::Applied::Changed)
                        .then(|| rows_changed(rows.item.id.clone())),
                    rows: Vec::new(),
                    behind,
                });
            }
            // Read before this event marks the row listed or removes it: `device/restored-purge-replayed`.
            let removes = store::restored::removes_row(kind);
            let restore_found = removes && store::restored::restore_held(tx)?;
            let life = store::restored::life_before(tx, kind, payload)?;
            let release = removes
                && !restore_found
                && context.building()
                && crate::restored::brought_as_set_aside(tx, payload)?;
            // Judged outside the transaction, and again once taken.
            let outside = entering.outside
                && match &payload.item {
                    Some(item) => !store::item_held(tx, &item.id)? && !store::pinned(tx, &item.id)?,
                    None => false,
                };
            if ITEM_CHANGES.contains(&kind) || kind == "item.purged" {
                payload.listed.ok_or_else(reach::invalid)?;
                let item = payload.item.as_ref().ok_or_else(reach::invalid)?;
                if outside {
                    reach::forget_listed(tx, &item.id)?;
                } else if kind == "item.purged" {
                    reach::set_listed(tx, &item.id, payload.listed == Some(true))?;
                }
            }
            if !outside {
                store::restored::hold_before_taking(tx, payload)?;
            }
            let at = At {
                instance: &operation.instance,
                position,
            };
            let applied = !outside
                && apply(
                    tx,
                    catalog,
                    slice,
                    kind,
                    payload,
                    entering.tags.as_deref(),
                    Some(&at),
                )?;
            if let Some(edge) = &payload.edge
                && kind != "edge.created"
                && core.late_edges.load(Ordering::SeqCst) > 0
                && store::stamp(tx, Subject::Edge, &edge.id)?.is_none()
            {
                store::note_edge_let_go(tx, edge, kind == "edge.deleted")?;
            }
            if applied {
                for edge in &entering.edges {
                    store::take_server_edge(tx, edge)?;
                }
            }
            if let Some(item) = &payload.item {
                crate::tables::reconcile_item(tx, &item.id)?;
            }
            let reread = match &reread {
                Some(reread) => crate::tables::take_reread(tx, reread)?,
                None => Vec::new(),
            };
            // A purge on a restored server's log says nothing of what this device wrote before the restore.
            if !restore_found {
                store::restored::receipts_seen_in(tx, kind, payload, life.as_deref())?;
            }
            // A fill lets go of what it set aside only once it has compared it.
            if !context.building() {
                store::restored::let_go_shown_by(tx, payload)?;
            }
            if removes {
                store::fill_aside::let_go_removed(tx, payload)?;
            }
            if release {
                // The fill brought the row as set aside, so a later version was made over it.
                store::restored::release_purged(tx, kind, payload, true)?;
            }
            // The last id applied, never the highest seen: where an event is not
            // applied, a high-water mark would step over it forever.
            let behind = leave_skipped && !applied && reread.is_empty();
            if !behind {
                store::set_cursor(tx, id, payload.event_fingerprint.as_deref())?;
                store::restored::set_anchor(tx, id, &store::restored::event_print(kind, payload))?;
            }
            Ok(Taken {
                behind,
                change: applied.then(|| Change {
                    event: ChangeEvent::Applied(kind.to_string()),
                    item_id: payload.item.as_ref().map(|item| item.id.clone()),
                    edge_id: payload.edge.as_ref().map(|edge| edge.id.clone()),
                    cursor: id.to_string(),
                }),
                rows: reread
                    .into_iter()
                    .map(|(item, _)| rows_changed(item))
                    .collect(),
            })
        })
    })
}

fn untouched(
    core: &Core,
    context: &Context,
    catalog: &Catalog,
    slice: &Slice,
    kind: &str,
    payload: &EventPayload,
) -> Result<bool> {
    let (Some(item), None, Some(_)) = (&payload.item, &payload.rows, payload.listed) else {
        return Ok(false);
    };
    if !ITEM_CHANGES.contains(&kind) || in_slice(catalog, slice, item)? {
        return Ok(false);
    }
    let conn = core.conn()?;
    Ok(store::holds_nothing_of(&conn, &item.id)?
        && (context.building() || store::restored::held_item(&conn, &item.id)?.is_none()))
}

pub(super) fn in_slice(catalog: &Catalog, slice: &Slice, item: &WireItem) -> Result<bool> {
    Ok(store::slice_takes(
        catalog,
        &slice.types,
        slice.tier,
        &item.r#type,
        Tier::parse_wire(item.tier.as_deref())?,
    ))
}

fn keeps(
    tx: &rusqlite::Connection,
    catalog: &Catalog,
    slice: &Slice,
    item: &WireItem,
) -> Result<bool> {
    if in_slice(catalog, slice, item)? {
        return Ok(true);
    }
    Ok(store::item_held(tx, &item.id)?
        && store::slice_keeps_held(
            catalog,
            &slice.types,
            slice.tier,
            &item.r#type,
            Tier::parse_wire(item.tier.as_deref())?,
        ))
}

#[derive(Default)]
struct Entering {
    edges: Vec<WireEdge>,
    tags: Option<Vec<String>>,
    outside: bool,
}

impl Entering {
    fn outside() -> Self {
        Entering {
            outside: true,
            ..Entering::default()
        }
    }
}

/// Read outside the transaction (`device/catch-up-unknown-tags`, `device/catch-up-unknown-tags-unread`).
fn entering_row(
    core: &Core,
    context: &Context,
    catalog: &Catalog,
    slice: &Slice,
    kind: &str,
    payload: &EventPayload,
) -> Result<Entering> {
    let Some(item) = &payload.item else {
        return Ok(Entering::default());
    };
    if !ITEM_CHANGES.contains(&kind) {
        return Ok(Entering::default());
    }
    let (held, pinned) = {
        let conn = core.conn()?;
        if store::removed(&conn, Subject::Item, &item.id)? {
            return Ok(Entering::default());
        }
        let held = store::item_held(&conn, &item.id)?;
        // A refill keeps the rows it held until its sweep, which takes the
        // edges of a held row neither its walk nor its replay brought: one
        // only the replay brings enters as a row the copy does not hold.
        let entering = !held || (store::refilling(&conn)? && !reach::answered(&conn, &item.id)?);
        let pinned = store::pinned(&conn, &item.id)?;
        if !entering || !(in_slice(catalog, slice, item)? || pinned) {
            return Ok(Entering::default());
        }
        (held, pinned)
    };
    let http = context.http(core.http()?);
    let read_whole = || match kind {
        "item.trashed" => crate::hydrate::read_binned_with_edges(&http, &item.id),
        _ => crate::hydrate::read_with_edges(&http, &item.id),
    };
    let mut whole = None;
    let mut tags = None;
    if !pinned && let Some(query) = &slice.query {
        let judged = match &payload.metadata {
            Some(metadata) => Some(metadata.tags.clone()),
            // A query of states alone reads no tags, so the row is judged
            // without them and held with those its read below answers.
            None if query.filter.is_none() => None,
            // The copy held every row the query took before the event, so a
            // row it does not hold enters by a move alone only where the
            // move changes what the query reads.
            None if !held && !query.move_may_take(kind, &item.state)? => {
                return Ok(Entering::outside());
            }
            None => {
                whole = read_whole()?;
                // Tags the server would not give leave the row out: a copy
                // cannot take a row it cannot judge.
                let Some((row, _)) = &whole else {
                    return Ok(Entering::outside());
                };
                tags = Some(row.metadata.tags.clone());
                tags.clone()
            }
        };
        if !query_takes(core, catalog, query, payload, item, judged.as_deref())? {
            return Ok(Entering::outside());
        }
    }
    if kind == "item.created" {
        return Ok(Entering {
            tags,
            ..Entering::default()
        });
    }
    let read = match whole {
        Some(whole) => Some(whole),
        None => read_whole()?,
    };
    if tags.is_none() && payload.metadata.is_none() {
        tags = read.as_ref().map(|(row, _)| row.metadata.tags.clone());
    }
    Ok(Entering {
        edges: read.map(|(_, edges)| edges).unwrap_or_default(),
        tags,
        outside: false,
    })
}

fn query_takes(
    core: &Core,
    catalog: &Catalog,
    query: &SliceQuery,
    payload: &EventPayload,
    item: &WireItem,
    tags: Option<&[String]>,
) -> Result<bool> {
    let conn = core.conn()?;
    let takes = crate::slice::judge_staged(
        &conn,
        catalog,
        query,
        crate::slice::Reading::Holds,
        crate::slice::Scope::default(),
        |trial| {
            reach::set_listed(trial, &item.id, payload.listed == Some(true))?;
            store::put_server_item(trial, item, tags, catalog)?;
            Ok(Some(item.id.clone()))
        },
    )?;
    Ok(takes == Some(true))
}

pub(super) struct At<'a> {
    pub(super) instance: &'a str,
    pub(super) position: u64,
}

pub(super) fn apply(
    tx: &rusqlite::Connection,
    catalog: &Catalog,
    slice: &Slice,
    kind: &str,
    payload: &EventPayload,
    read_tags: Option<&[String]>,
    at: Option<&At<'_>>,
) -> Result<bool> {
    match kind {
        "item.purged" => {
            let Some(item) = &payload.item else {
                return Ok(false);
            };
            store::removal_read(tx, Subject::Item, &item.id)?;
            store::purge_item(tx, &item.id)
        }
        kind if ITEM_CHANGES.contains(&kind) => {
            let Some(item) = &payload.item else {
                return Ok(false);
            };
            let listed = payload.listed == Some(true);
            if store::removed(tx, Subject::Item, &item.id)? {
                reach::set_listed(tx, &item.id, listed)?;
                return Ok(false);
            }
            // Strictly older, not "no newer": the stream's order decides a
            // tie, and the copy can hold a row read ahead of the stream.
            if store::holds_later(tx, Subject::Item, &item.id, item.version, &item.updated_at)?
                || kind == "item.updated" && store::awaits_own_conflict(tx, item)?
            {
                reach::set_listed(tx, &item.id, listed)?;
                return Ok(false);
            }
            if (listed && keeps(tx, catalog, slice, item)?) || store::pinned(tx, &item.id)? {
                reach::set_listed(tx, &item.id, listed)?;
                let tags = payload
                    .metadata
                    .as_ref()
                    .map(|metadata| metadata.tags.as_slice())
                    .or(read_tags);
                let taken = store::take_server_item(tx, item, tags, catalog)?;
                // `device/catch-up-query-takes`.
                if taken && slice.query.is_some() {
                    store::let_go_unless_kept(tx, catalog, &item.id)?;
                }
                Ok(true)
            } else {
                store::evict_item(tx, &item.id, &slice.whole)
            }
        }
        "edge.created" | "edge.updated" => {
            let Some(edge) = &payload.edge else {
                return Ok(false);
            };
            if store::removed(tx, Subject::Edge, &edge.id)?
                || store::removed(tx, Subject::Item, &edge.from_id)?
                || store::removed(tx, Subject::Item, &edge.to_id)?
                || store::holds_later(tx, Subject::Edge, &edge.id, edge.version, &edge.updated_at)?
            {
                return Ok(false);
            }
            // Kept where it waits on this device's own write, until that is
            // answered. A pin not filled yet is about to hold its item.
            if store::item_held(tx, &edge.from_id)?
                || store::pinned(tx, &edge.from_id)?
                || slice.whole.contains(&edge.edge_type)
                || store::edge_write_waits(tx, &edge.id)?
            {
                if store::take_server_edge(tx, edge)?
                    && let Some(at) = at
                {
                    crate::met::edge_stored(tx, catalog, edge, at.instance, at.position)?;
                }
                Ok(true)
            } else {
                // An edge moved to a source the copy does not hold leaves it.
                store::forget_edge(tx, &edge.id)
            }
        }
        "edge.deleted" => {
            let Some(edge) = &payload.edge else {
                return Ok(false);
            };
            store::removal_read(tx, Subject::Edge, &edge.id)?;
            store::forget_edge(tx, &edge.id)
        }
        _ => Ok(false),
    }
}
