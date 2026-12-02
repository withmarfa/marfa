use std::collections::{HashMap, HashSet};
use std::io::BufReader;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::catch_up::Pending;
use crate::error::CoreError;
use crate::http::{Http, ItemsQuery, Registration, Replacement};
use crate::model::{
    Draft, EdgeDraft, HydrateReport, HydrateRestart, SliceTier, Tier, UnregisteredType, WriteKind,
};
use crate::slice::SliceQuery;
use crate::sse::{Frame, Frames};
use crate::store;
use crate::wire::{WireEdge, WireEdgeBlock, WireItemWithMetadata, WirePage};
use crate::{Core, Result};
use marfa_rules::catalog::Catalog;
use marfa_rules::wire::WireCatalog;

const HEAD_ATTEMPTS: usize = 3;
const HEAD_READ_TIMEOUT: Duration = Duration::from_secs(15);

/// Whether a hydration may clear the copy to fill it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fill {
    Any,
    /// Refused, leaving the copy as it was, where a stale copy cannot be
    /// filled again in place (`device/refill-in-place-only`).
    InPlaceOnly,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn hydrate(
    core: &Core,
    http: &Http,
    types: &[String],
    tier: SliceTier,
    edge_types: &[String],
    query: Option<&SliceQuery>,
    fill: Fill,
    stop: &AtomicBool,
) -> Result<HydrateReport> {
    let result = hydrate_inner(core, http, types, tier, edge_types, query, fill, stop);
    crate::catch_up::unless_stopped(result, stop)
}

#[allow(clippy::too_many_arguments)]
fn hydrate_inner(
    core: &Core,
    http: &Http,
    types: &[String],
    tier: SliceTier,
    edge_types: &[String],
    query: Option<&SliceQuery>,
    fill: Fill,
    stop: &AtomicBool,
) -> Result<HydrateReport> {
    let types = declared_types(types)?;
    let edge_types = declared_edge_types(edge_types)?;
    if let Some(query) = query {
        declared_query(query, &edge_types)?;
    }
    crate::catch_up::refuse_an_old_server(http, stop)?;
    let mut restart = None;
    let mut pages = 0;
    loop {
        let before = crate::reach::Before::capture(&*core.conn()?)?;
        match attempt(
            core,
            http,
            &types,
            tier,
            &edge_types,
            query,
            fill,
            restart,
            &mut pages,
            stop,
        )
        .map_err(|error| before.failed(core, error).unwrap_or_else(|error| error))?
        {
            Attempt::Done(report) => return Ok(*report),
            // Not through `failed`, which would end the stale copy this
            // refusal keeps.
            Attempt::NotInPlace(reason) => {
                return Err(CoreError::CopyExpired {
                    reason: reason.into(),
                    server: None,
                });
            }
            // Only an attempt that would resume asks to start again, and one
            // that starts again never resumes, so this goes round at most
            // twice.
            Attempt::Again(reason) => restart = Some(reason),
        }
    }
}

enum Attempt {
    Done(Box<HydrateReport>),
    Again(HydrateRestart),
    /// A fill asked to happen only in place that cannot, with the reason,
    /// before the attempt changed the copy.
    NotInPlace(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Items,
    Edges,
    Pins,
    Replay,
}

/// Every pinned row, each with the edges it was read with, as the server
/// holds them now (`device/hydrate-pins-first`). They are read before the
/// copy is replaced, so a row an app depends on, such as a folder's own, is
/// never missing from it while the listings fill it, and a read that fails
/// leaves the copy as it was. The walk of pins then skips them, so each pin is
/// read once; a change after the read comes with the replay of the log.
fn read_pins(core: &Core, http: &Http, stop: &AtomicBool) -> Result<EarlyPins> {
    let ids = store::pins(&*core.conn()?)?;
    let mut read = Vec::new();
    for chunk in ids.chunks(crate::http::BULK_GET_LIMIT) {
        crate::catch_up::refuse_if_stopped(stop)?;
        for row in http.items_by_id(chunk)? {
            let mut edges = Vec::new();
            for (edge_type, block) in row.item.edges.iter().flatten() {
                edges.extend(block.data.iter().cloned());
                edges.extend(fetch_overflow(http, stop, &row.item.id, edge_type, block)?);
            }
            read.push((row, edges));
        }
    }
    Ok(EarlyPins { ids, rows: read })
}

/// What `read_pins` asked and what it was answered.
struct EarlyPins {
    ids: Vec<String>,
    rows: Vec<(WireItemWithMetadata, Vec<WireEdge>)>,
}

/// Lays the rows `read_pins` read over the cleared copy. A row the server
/// holds is marked answered, as the walk of pins marks what it reads, and
/// every pin asked is marked early, so the walk does not read any of them
/// again, a pin the answer left out included. The listings still count a row
/// they bring as theirs once, which the early mark lets them tell.
fn take_pins(tx: &rusqlite::Connection, pins: &EarlyPins) -> Result<()> {
    let catalog = crate::catalog::load(tx)?;
    for id in &pins.ids {
        crate::reach::set_early(tx, id)?;
    }
    for (row, edges) in &pins.rows {
        crate::reach::set_listed(
            tx,
            &row.item.id,
            row.listed.ok_or_else(crate::reach::invalid)?,
        )?;
        store::take_server_item(tx, &row.item, Some(&row.metadata.tags), &catalog)?;
        for edge in edges {
            store::put_server_edge(tx, edge)?;
        }
    }
    Ok(())
}

/// Where a hydration has reached, kept in `store::META_HYDRATE_RESUME` in the
/// transaction of each page it commits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Reached {
    phase: Phase,
    /// The item listing (`listings` names them) or the edge type whose
    /// listing is walked next.
    listing: Option<String>,
    /// The page cursor to send next, `None` for the listing's first page.
    cursor: Option<String>,
    pages: u64,
}

impl Reached {
    fn first(types: &[String], edge_types: &[String]) -> Self {
        Self::after_items(types, edge_types, 0, 0)
    }

    /// The first page of the listing at `index` of `types`, or of what
    /// follows the item listings.
    fn after_items(types: &[String], edge_types: &[String], index: usize, pages: u64) -> Self {
        match types.get(index) {
            Some(listing) => Reached {
                phase: Phase::Items,
                listing: Some(listing.clone()),
                cursor: None,
                pages,
            },
            None => Self::after_edges(edge_types, 0, pages),
        }
    }

    fn after_edges(edge_types: &[String], index: usize, pages: u64) -> Self {
        match edge_types.get(index) {
            Some(listing) => Reached {
                phase: Phase::Edges,
                listing: Some(listing.clone()),
                cursor: None,
                pages,
            },
            None => Reached {
                phase: Phase::Pins,
                listing: None,
                cursor: None,
                pages,
            },
        }
    }

    fn at(phase: Phase, pages: u64) -> Self {
        Reached {
            phase,
            listing: None,
            cursor: None,
            pages,
        }
    }

    /// The index of the item listing to walk next, and of the edge listing,
    /// each past its end where the walk has gone beyond it. `None` where the
    /// listing it names is not one the slice walks.
    fn indices(&self, types: &[String], edge_types: &[String]) -> Option<(usize, usize)> {
        let position = |listings: &[String]| {
            let named = self.listing.as_deref()?;
            listings.iter().position(|listing| listing == named)
        };
        match self.phase {
            Phase::Items => Some((position(types)?, 0)),
            Phase::Edges => Some((types.len(), position(edge_types)?)),
            Phase::Pins | Phase::Replay => Some((types.len(), edge_types.len())),
        }
    }

    fn keep(&self, conn: &rusqlite::Connection) -> Result<()> {
        store::meta_set(
            conn,
            store::META_HYDRATE_RESUME,
            &serde_json::to_string(self)?,
        )
    }
}

enum Start {
    Fresh(Option<HydrateRestart>),
    Resume(Reached),
    /// Start again from the first page, under a head and catalog read again:
    /// the ones read for this attempt are of a reach that has gone.
    Reread(HydrateRestart),
}

/// One walk of the slice, adding each listing page it reads to `pages`,
/// which counts every page of the call.
#[allow(clippy::too_many_arguments)]
fn attempt(
    core: &Core,
    http: &Http,
    types: &[String],
    tier: SliceTier,
    edge_types: &[String],
    query: Option<&SliceQuery>,
    fill: Fill,
    restart: Option<HydrateRestart>,
    pages: &mut u64,
    stop: &AtomicBool,
) -> Result<Attempt> {
    let listings = listings(types, query);
    // Nothing is cleared until the copy is about to be replaced, so a stop
    // raised before then leaves it as it was.
    crate::catch_up::refuse_if_stopped(stop)?;
    let (mut instance, mut cursor, mut fence) = read_head(http, stop)?;
    // The head names the instance the copy is built from, whose root is read
    // only once the credential is renewed.
    let mut confirmed = confirmed_as(http, &instance)?;
    let refusal = |instance: &str, cursor: &str, fence: &str| -> Result<Option<&'static str>> {
        if fill == Fill::Any {
            return Ok(None);
        }
        not_in_place(
            &*core.conn()?,
            &Built {
                instance,
                cursor,
                fence,
                types,
                tier,
                edge_types,
                query,
            },
        )
    };
    // Before `expire_if_built_elsewhere`, which ends a stale copy built
    // under another instance or reach.
    if let Some(reason) = refusal(&instance, &cursor, &fence)? {
        return Ok(Attempt::NotInPlace(reason));
    }
    let mut ended = expire_if_built_elsewhere(core, &instance, &fence)?;
    let mut under_reach = confirmed.for_reach(&fence);
    crate::catch_up::refuse_if_stopped(stop)?;
    let mut catalog_rows = under_reach.catalog()?;
    let declared = declare_on_instance(core, &under_reach, &catalog_rows, stop)?;
    if declared.changed {
        // A registration or a replacement changes what the instance's reach
        // certifies, so the head and the catalog read before it are of a reach
        // that has gone.
        (instance, cursor, fence) = read_head(&confirmed, stop)?;
        if let Some(reason) = refusal(&instance, &cursor, &fence)? {
            return Ok(Attempt::NotInPlace(reason));
        }
        ended = ended.or(expire_if_built_elsewhere(core, &instance, &fence)?);
        confirmed = confirmed_as(http, &instance)?;
        under_reach = confirmed.for_reach(&fence);
        catalog_rows = under_reach.catalog()?;
    }
    let plain = &confirmed;
    let http = &under_reach;
    refuse_unheld(&catalog_rows, types, edge_types)?;
    let start = match restart.or(ended) {
        Some(reason) => Start::Fresh(Some(reason)),
        None => resume_point(
            core,
            http,
            &instance,
            &fence,
            &Built {
                instance: &instance,
                cursor: &cursor,
                fence: &fence,
                types,
                tier,
                edge_types,
                query,
            },
            &listings,
            stop,
        )?,
    };
    if fill == Fill::InPlaceOnly
        && let Start::Fresh(Some(HydrateRestart::HeadPastLog)) = start
    {
        return Ok(Attempt::NotInPlace(HydrateRestart::HeadPastLog.as_str()));
    }
    let (reached, restarted) = match start {
        Start::Reread(reason) => return Ok(Attempt::Again(reason)),
        // Rows already taken were indexed by the catalog the copy holds, and
        // a resumed walk would index the rest by another.
        Start::Resume(_) if catalog_differs(core, &catalog_rows)? => {
            (None, Some(HydrateRestart::CatalogChanged))
        }
        Start::Resume(reached) => (Some(reached), None),
        Start::Fresh(reason) => (None, reason),
    };
    // The key it reads names the source a write naming none is stamped with
    // (`items/source-own`), so a copy's first such create finds the row it
    // holds under it. A resume carries on under the reach its walk was
    // allowed under, so it asks no first page again.
    if reached.is_none()
        && let Some(query) = query.filter(|query| !query.nothing)
    {
        refuse_unlisted_query(http, types, tier, query)?;
    }
    if let Some(source) = refuse_unreadable(http, types, tier, &catalog_rows, reached.is_none())? {
        store::learn_source(
            &*core.conn()?,
            &store::credential_digest(&http.authorization()),
            source.as_deref(),
        )?;
    }
    crate::catch_up::refuse_if_stopped(stop)?;
    if reached.is_some() {
        let mut conn = core.conn()?;
        let tx = conn.transaction()?;
        crate::reach::advance_generation(&tx)?;
        store::meta_set(&tx, store::META_SERVER_ORIGIN, &http.origin())?;
        tx.commit()?;
    }
    let resumed = reached.is_some();
    let reached = match reached {
        Some(reached) => reached,
        None => {
            let counts = counted(plain, types, tier, query);
            let pinned = read_pins(core, http, stop)?;
            // A log that ends before the head the refill began from, or
            // before the cursor the copy held when it went stale, is a server
            // restored to an earlier point, whose rows the later versions held
            // would refuse.
            let built = Built {
                instance: &instance,
                cursor: &cursor,
                fence: &fence,
                types,
                tier,
                edge_types,
                query,
            };
            crate::catch_up::refuse_if_stopped(stop)?;
            let mut conn = core.conn()?;
            let tx = conn.transaction()?;
            // A copy whose cursor aged out is filled again over what it holds
            // when the instance, the reach and the slice are those it was
            // built under; anything else may hold rows the key no longer
            // reads, so it is cleared first.
            let not_in_place = match restarted {
                Some(HydrateRestart::HeadPastLog) => Some(HydrateRestart::HeadPastLog.as_str()),
                _ => not_in_place(&tx, &built)?,
            };
            if fill == Fill::InPlaceOnly
                && let Some(reason) = not_in_place
            {
                return Ok(Attempt::NotInPlace(reason));
            }
            let in_place = not_in_place.is_none();
            let moved = store::meta_get(&tx, store::META_INSTANCE_ID)?
                .is_some_and(|built| !built.is_empty() && built != instance);
            // Writes made for another instance would land on rows the copy
            // never held (`device/queue-other-instance-held`,
            // `device/queue-other-origin-held`).
            store::block_for_another_instance(&tx, &instance, &http.origin())?;
            if moved {
                // What the copy held is compared with no other instance.
                store::restored::release_held_back(&tx)?;
                store::restored::forget_receipts(&tx)?;
            } else if not_in_place == Some(HydrateRestart::HeadPastLog.as_str()) {
                if !store::restored::restore_held(&tx)? {
                    store::restored::hold_copy(&tx)?;
                }
            } else if store::meta_get(&tx, store::META_INSTANCE_ID)?.as_deref()
                == Some(instance.as_str())
                && crate::reach::built_under(&tx)?.as_deref() == Some(fence.as_str())
            {
                // A copy of this instance cleared or filled again for another
                // reason still keeps what the server has lost of its writes
                // (`device/restored-checked-before-clear`). One built under
                // another reach is not checked, nor kept checking from an
                // earlier attempt: a row its key no longer reads answers as
                // a lost one does.
                store::restored::hold_unseen(&tx)?;
            } else if !store::restored::restore_held(&tx)? {
                store::restored::release_held_back(&tx)?;
                crate::restored_rows::release(&tx)?;
            }
            store::restored::forget_anchor(&tx)?;
            crate::reach::advance_generation(&tx)?;
            store::meta_set(&tx, store::META_HYDRATE_STATE, store::HYDRATE_IN_PROGRESS)?;
            store::attachments_start_growing(&tx)?;
            store::meta_set(&tx, store::META_EVENT_CURSOR, &cursor)?;
            crate::reach::build_under(&tx, &fence)?;
            store::meta_set(&tx, store::META_INSTANCE_ID, &instance)?;
            store::meta_delete(&tx, store::META_ANOTHER_INSTANCE)?;
            store::meta_set(&tx, store::META_SERVER_ORIGIN, &http.origin())?;
            store::meta_set(&tx, store::META_SLICE_TYPES, &serde_json::to_string(types)?)?;
            store::meta_set(&tx, store::META_SLICE_TIER, tier.as_str())?;
            store::meta_set(
                &tx,
                store::META_SLICE_EDGE_TYPES,
                &serde_json::to_string(edge_types)?,
            )?;
            match query {
                Some(query) => {
                    store::meta_set(&tx, store::META_SLICE_QUERY, &serde_json::to_string(query)?)?
                }
                None => store::meta_delete(&tx, store::META_SLICE_QUERY)?,
            }
            crate::body::rule::before_rebuild(&tx)?;
            store::forget_removals(&tx)?;
            if in_place {
                store::start_refill(&tx)?;
            } else {
                store::meta_delete(&tx, store::META_REFILL)?;
                store::clear_slice(&tx)?;
                store::meta_delete(&tx, store::META_SYNCED_AT)?;
            }
            store::owe_whole_settle(&tx)?;
            store::replace_catalog(&tx, &catalog_rows)?;
            take_pins(&tx, &pinned)?;
            // A copy filling up answers reads, so it shows what is waiting
            // from the start, as each row that arrives does.
            lay_queue_over(
                &tx,
                &crate::catalog::load(&tx)?,
                edge_types,
                Some(&store::credential_digest(&http.authorization())),
            )?;
            match &counts {
                Some(counts) => store::meta_set(
                    &tx,
                    store::META_ITEMS_EXPECTED,
                    &expected(&crate::catalog::load(&tx)?, types, counts).to_string(),
                )?,
                None => store::meta_delete(&tx, store::META_ITEMS_EXPECTED)?,
            }
            store::meta_set(&tx, store::META_ITEMS_LISTED, "0")?;
            let first = Reached::first(&listings, edge_types);
            first.keep(&tx)?;
            tx.commit()?;
            // A drain waiting on the store would otherwise wait out the hold
            // too, and never see that the copy it read has been replaced.
            drop(conn);
            #[cfg(debug_assertions)]
            crate::fault::hold(|| "hydration-replacing");
            first
        }
    };
    let (context, in_place) = {
        let conn = core.conn()?;
        (
            crate::reach::Context::capture_build(&conn)?,
            store::refilling(&conn)?,
        )
    };
    let kept_interval = store::lengthen_log_interval(&*core.conn()?)?;
    let result = (|| {
        let catalog = {
            let conn = core.conn()?;
            crate::catalog::load(&conn)?
        };
        let Some((item_from, edge_from)) = reached.indices(&listings, edge_types) else {
            return Ok(Attempt::Again(HydrateRestart::SliceChanged));
        };
        let mut pages_total = reached.pages;

        for (index, key) in listings.iter().enumerate().skip(item_from) {
            let (declared, conflicted) = listing_of(key);
            let listing = (declared != store::EVERY_TYPE).then(|| declared.to_string());
            let narrowing = query.map(|query| query.listing(conflicted));
            let from = if index == item_from {
                reached.cursor.clone()
            } else {
                None
            };
            let read = move |http: &Http, cursor: Option<&str>| {
                let listing = listing.as_deref();
                http.items_page(&ItemsQuery {
                    r#type: listing,
                    tier: listed_tier(listing, tier),
                    narrowing: narrowing.as_ref(),
                    cursor,
                })
            };
            crate::catch_up::refuse_if_stopped(stop)?;
            let first = match read(http, from.as_deref()) {
                // Only a cursor an earlier call kept can be one the server has
                // since stopped taking.
                Err(CoreError::Validation { .. }) if resumed && from.is_some() => {
                    return Ok(Attempt::Again(HydrateRestart::CursorRefused));
                }
                page => page?,
            };
            walk(
                http,
                stop,
                from,
                with_overflow(http, stop, first)?,
                |(page, _)| page.next_cursor.clone(),
                // Ended by the transport's `let_go` once the walk stops waiting.
                move |http, cursor| {
                    with_overflow(http, &crate::NEVER_STOPPED, read(http, Some(cursor))?)
                },
                |(page, overflow)| {
                    *pages += 1;
                    pages_total += 1;
                    store::with_page_write(&mut *core.conn()?, |tx| {
                        context.check(tx)?;
                        // The expected count is of the slice's listings, so pinned
                        // rows and queued creates, which `items` also counts, stay
                        // out of this one, as do the conflicted copies a query
                        // lists apart. A row two listings bring counts once.
                        let mut listed: u64 = store::meta_get(tx, store::META_ITEMS_LISTED)?
                            .and_then(|count| count.parse().ok())
                            .unwrap_or(0);
                        for row in &page.data {
                            if !conflicted
                                && (!crate::reach::answered(tx, &row.item.id)?
                                    || crate::reach::early(tx, &row.item.id)?)
                            {
                                listed += 1;
                            }
                            crate::reach::forget_early(tx, &row.item.id)?;
                            crate::reach::set_listed(
                                tx,
                                &row.item.id,
                                row.listed.ok_or_else(crate::reach::invalid)?,
                            )?;
                            store::take_server_item(
                                tx,
                                &row.item,
                                Some(&row.metadata.tags),
                                &catalog,
                            )?;
                            for block in row.item.edges.iter().flat_map(|blocks| blocks.values()) {
                                for edge in &block.data {
                                    store::put_server_edge(tx, edge)?;
                                }
                            }
                        }
                        for edge in &overflow {
                            store::put_server_edge(tx, edge)?;
                        }
                        store::meta_set(tx, store::META_ITEMS_LISTED, &listed.to_string())?;
                        match page.next_cursor {
                            Some(next) => Reached {
                                phase: Phase::Items,
                                listing: Some(key.clone()),
                                cursor: Some(next),
                                pages: pages_total,
                            },
                            None => {
                                Reached::after_items(&listings, edge_types, index + 1, pages_total)
                            }
                        }
                        .keep(tx)
                    })
                },
            )?;
        }

        for (index, edge_type) in edge_types.iter().enumerate().skip(edge_from) {
            let from = if index == edge_from && reached.phase == Phase::Edges {
                reached.cursor.clone()
            } else {
                None
            };
            crate::catch_up::refuse_if_stopped(stop)?;
            let first = match http.edges_page(edge_type, from.as_deref()) {
                Err(CoreError::Validation { .. }) if resumed && from.is_some() => {
                    return Ok(Attempt::Again(HydrateRestart::CursorRefused));
                }
                page => page?,
            };
            // Rows the key cannot read leave a page short or empty, not last.
            let listed = edge_type.clone();
            walk(
                http,
                stop,
                from,
                first,
                |page| page.next_cursor.clone(),
                move |http, cursor| http.edges_page(&listed, Some(cursor)),
                |page| {
                    *pages += 1;
                    pages_total += 1;
                    store::with_page_write(&mut *core.conn()?, |tx| {
                        context.check(tx)?;
                        for edge in &page.data {
                            store::put_server_edge(tx, edge)?;
                        }
                        match page.next_cursor {
                            Some(next) => Reached {
                                phase: Phase::Edges,
                                listing: Some(edge_type.clone()),
                                cursor: Some(next),
                                pages: pages_total,
                            },
                            None => Reached::after_edges(edge_types, index + 1, pages_total),
                        }
                        .keep(tx)
                    })
                },
            )?;
        }

        // The listings held the rows the root reached as each page was
        // read; the edges, whole now, say what it reaches.
        crate::catch_up::settle_listed(core, &context, http, stop)?;

        if reached.phase != Phase::Replay {
            // A pin the answer leaves out names no row the key may read
            // outside the bin, and stays without one (`device/pin-gone-kept`).
            // A pin the queue alone holds is a create whose answer may have
            // been lost after the server took it, so only a row the listings
            // or the early read answered is skipped, and a pin the early read
            // asked is not asked again.
            //
            // A refill also reads each hidden row the copy holds, which no
            // listing brings, so it keeps them at the server's versions as a
            // catch-up would (`device/keep-held-hidden`). One the server no
            // longer answers is left unmarked, and the sweep takes it out.
            let (pinned, hidden): (Vec<String>, HashSet<String>) = {
                let conn = core.conn()?;
                let mut unheld = Vec::new();
                for id in store::pins(&conn)? {
                    if !crate::reach::answered(&conn, &id)? && !crate::reach::early(&conn, &id)? {
                        unheld.push(id);
                    }
                }
                let mut hidden = HashSet::new();
                if in_place {
                    for id in store::held_hidden(&conn, &catalog)? {
                        if !crate::reach::answered(&conn, &id)? {
                            hidden.insert(id.clone());
                            unheld.push(id);
                        }
                    }
                }
                (unheld, hidden)
            };
            for ids in pinned.chunks(crate::http::BULK_GET_LIMIT) {
                crate::catch_up::refuse_if_stopped(stop)?;
                let rows = http.items_by_id(ids)?;
                let mut overflow: Vec<WireEdge> = Vec::new();
                for row in &rows {
                    for (edge_type, block) in row.item.edges.iter().flatten() {
                        overflow.extend(fetch_overflow(
                            http,
                            stop,
                            &row.item.id,
                            edge_type,
                            block,
                        )?);
                    }
                }
                store::with_page_write(&mut *core.conn()?, |tx| {
                    context.check(tx)?;
                    for row in &rows {
                        crate::reach::set_listed(
                            tx,
                            &row.item.id,
                            row.listed.ok_or_else(crate::reach::invalid)?,
                        )?;
                        store::take_server_item(tx, &row.item, Some(&row.metadata.tags), &catalog)?;
                        for block in row.item.edges.iter().flat_map(|blocks| blocks.values()) {
                            for edge in &block.data {
                                store::put_server_edge(tx, edge)?;
                            }
                        }
                        if hidden.contains(&row.item.id) {
                            store::let_go_unless_kept(tx, &catalog, &row.item.id)?;
                        }
                    }
                    for edge in &overflow {
                        store::put_server_edge(tx, edge)?;
                    }
                    Ok(())
                })?;
                // The bulk read leaves out an item in the bin, which a
                // catch-up keeps (`device/keep-held-hidden`): the hidden rows
                // it did not answer are asked of the bin, as many to a read as
                // a filter takes.
                let answered: HashSet<&str> = rows.iter().map(|row| row.item.id.as_str()).collect();
                let unanswered: Vec<&str> = ids
                    .iter()
                    .map(String::as_str)
                    .filter(|id| hidden.contains(*id) && !answered.contains(id))
                    .collect();
                for asked in unanswered.chunks(crate::http::BIN_READ_IDS) {
                    crate::catch_up::refuse_if_stopped(stop)?;
                    let binned = http.trashed_items(asked)?;
                    store::with_page_write(&mut *core.conn()?, |tx| {
                        context.check(tx)?;
                        for row in &binned {
                            crate::reach::set_listed(
                                tx,
                                &row.item.id,
                                row.listed.ok_or_else(crate::reach::invalid)?,
                            )?;
                            store::take_server_item(
                                tx,
                                &row.item,
                                Some(&row.metadata.tags),
                                &catalog,
                            )?;
                            store::let_go_unless_kept(tx, &catalog, &row.item.id)?;
                        }
                        Ok(())
                    })?;
                }
            }
            let conn = core.conn()?;
            context.check(&conn)?;
            store::meta_delete_under(&conn, "item_early/")?;
            Reached::at(Phase::Replay, pages_total).keep(&conn)?;
        }

        let replay = match crate::catch_up::replay_build(
            core,
            http,
            &context,
            core.catch_up_idle,
            stop,
            &mut false,
        ) {
            // The head a resumed hydration kept is older than this call, so
            // the log may have let it go; filled again, the copy starts from
            // a head read now.
            Err(CoreError::CopyExpired { reason, server }) if resumed => {
                match crate::catch_up::divergence(&reason) {
                    Some(gap) => return Ok(Attempt::Again(gap)),
                    None => return Err(CoreError::CopyExpired { reason, server }),
                }
            }
            replay => replay?,
        };
        let cursor = replay.cursor;
        // Read before the transaction, which holds the store: a row the
        // filled copy does not hold is asked of the server.
        let lost = crate::restored::compare(core, &context.http(http), stop)?;
        let (items, edges) = {
            let mut conn = core.conn()?;
            let tx = conn.transaction()?;
            context.check(&tx)?;
            let catalog = crate::catalog::load(&tx)?;
            crate::restored::keep(&tx, &catalog, lost)?;
            lay_queue_over(
                &tx,
                &catalog,
                edge_types,
                Some(&store::credential_digest(&http.authorization())),
            )?;
            store::meta_delete(&tx, store::META_HYDRATE_STATE)?;
            store::meta_delete(&tx, store::META_ITEMS_EXPECTED)?;
            store::meta_delete(&tx, store::META_ITEMS_LISTED)?;
            store::meta_delete(&tx, store::META_HYDRATE_RESUME)?;
            if in_place {
                store::sweep_refill(&tx)?;
            }
            store::attachments_whole(&tx)?;
            store::mark_synced(&tx)?;
            store::mark_read_only_read(&tx)?;
            let counts = (store::count(&tx, "items")?, store::count(&tx, "edges")?);
            tx.commit()?;
            counts
        };

        Ok(Attempt::Done(Box::new(HydrateReport {
            types: types.to_vec(),
            tier,
            edge_types: edge_types.to_vec(),
            query: query.cloned(),
            items,
            edges,
            pages: *pages,
            pages_total,
            resumed,
            restarted,
            in_place,
            cursor,
            registered_types: declared.registered.clone(),
            unregistered_types: declared.unregistered.clone(),
            replaced_types: declared.replaced.clone(),
            unreplaced_types: declared.unreplaced.clone(),
        })))
    })();
    let settled = core
        .conn()
        .and_then(|conn| store::restore_log_interval(&conn, kept_interval));
    let attempt =
        result.map_err(|error| context.failed(core, error).unwrap_or_else(|error| error))?;
    settled?;
    Ok(attempt)
}

/// What a hydration reads the copy against: the server's head and the slice
/// it is asked for.
struct Built<'a> {
    instance: &'a str,
    cursor: &'a str,
    fence: &'a str,
    types: &'a [String],
    tier: SliceTier,
    edge_types: &'a [String],
    query: Option<&'a SliceQuery>,
}

/// `None` where a fill of the copy under `built` would be in place: a stale
/// copy whose cursor aged out, built under the same instance and reach and
/// holding the same slice. A copy whose cursor aged out is filled again over
/// what it holds only then; anything else may hold rows the key no longer
/// reads, so it is cleared first. A log that ends before the cursor the copy
/// held when it went stale is a server restored to an earlier point, whose
/// rows the later versions held would refuse, as is a copy that set its rows
/// aside on finding one. Otherwise why not, as a `copy_expired` reason.
fn not_in_place(conn: &rusqlite::Connection, built: &Built<'_>) -> Result<Option<&'static str>> {
    let Some(refill) = store::refill(conn)? else {
        // An expiry keeps the instance a copy was built from, so a copy that
        // is whole, or was expired by a drain that met another instance, is
        // still told apart from one that is merely not stale.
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

/// Whether the copy declares the slice `built` asks for: its types, tier,
/// edge types held whole and query.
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

/// The item listings a slice walks, in order: one for each declared type,
/// and, under a query that leaves conflicted copies out of it, one more
/// beside it for them (`device/hydrate-listing-conflicted`).
fn listings(types: &[String], query: Option<&SliceQuery>) -> Vec<String> {
    if query.is_some_and(|query| query.nothing) {
        return Vec::new();
    }
    let apart = query.is_some_and(SliceQuery::lists_conflicted_apart);
    types
        .iter()
        .flat_map(|declared| {
            let conflicted =
                apart.then(|| format!("{declared} {}", crate::slice::CONFLICTED_COPY_LISTING));
            std::iter::once(declared.clone()).chain(conflicted)
        })
        .collect()
}

/// The declared type a listing walks, and whether it is the one of its
/// conflicted copies.
fn listing_of(key: &str) -> (&str, bool) {
    match key.strip_suffix(crate::slice::CONFLICTED_COPY_LISTING) {
        Some(declared) => (declared.trim_end(), true),
        None => (key, false),
    }
}

/// A query a copy can be narrowed by: one whose every filter term the row
/// and its tags answer, so an event can be judged by the row it carries, and
/// whose `beneath` the `parent-of` edges the copy holds whole answer, so an
/// edge event can be judged by the edges held.
fn declared_query(query: &SliceQuery, edge_types: &[String]) -> Result<()> {
    query.check()?;
    if query.relational()? {
        return Err(CoreError::Invalid(
            "a slice's query narrows by edges or another row, which a working copy cannot yet be narrowed by; hydrate with its states alone".into(),
        ));
    }
    if query.beneath.is_some()
        && !edge_types
            .iter()
            .any(|edge_type| edge_type == crate::filter::PARENT_OF)
    {
        return Err(CoreError::Invalid(format!(
            "a slice's query searches beneath an item, which needs the {} edges held whole",
            crate::filter::PARENT_OF
        )));
    }
    Ok(())
}

/// The server refuses a filter it cannot read only once asked to list by
/// it, so one narrowed listing of a row is asked for before anything is
/// cleared (`device/hydrate-query-refused`).
fn refuse_unlisted_query(
    http: &Http,
    types: &[String],
    tier: SliceTier,
    query: &SliceQuery,
) -> Result<()> {
    let Some(declared) = types.first() else {
        return Ok(());
    };
    let listing = (declared != store::EVERY_TYPE).then_some(declared.as_str());
    http.lists_narrowed(listing, listed_tier(listing, tier), &query.listing(false))
}

/// The `copy_expired` reason a fill asked to happen only in place gives a
/// copy that is not waiting to be filled again.
pub(crate) const NOT_STALE: &str = "not_stale";

/// Whether the head `head` is at or past the cursor `held`: a log that ends
/// before the cursor a copy held is a server restored to an earlier point.
fn not_behind(head: &str, held: &str) -> bool {
    matches!(
        (crate::reach::cursor(head), crate::reach::cursor(held)),
        (Some(head), Some(held)) if head >= held
    )
}

/// A whole or stale copy built under another instance or reach than the head
/// names may hold rows the key no longer reads, so it stops answering at once,
/// before a later step of the hydration can fail and leave it answering. The
/// expiry takes the resume point too, so it answers why an interrupted refill
/// it ended starts again.
fn expire_if_built_elsewhere(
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

/// Where an interrupted hydration of this slice reached, if it can carry on
/// from there: under the same instance, reach and slice, with the head it
/// started from still in the server's event log, so the replay after its
/// pages can start there. The catalog is held to the copy's as the resume
/// begins. Otherwise why it cannot, where there was one.
fn resume_point(
    core: &Core,
    http: &Http,
    instance: &str,
    fence: &str,
    built: &Built<'_>,
    listings: &[String],
    stop: &AtomicBool,
) -> Result<Start> {
    let (reached, head) = {
        let conn = core.conn()?;
        if store::hydration_complete(&conn)? {
            return Ok(Start::Fresh(None));
        }
        let point = store::meta_get(&conn, store::META_HYDRATE_RESUME)?;
        let head = store::meta_get(&conn, store::META_EVENT_CURSOR)?;
        let (Some(point), Some(head)) = (point, head) else {
            return Ok(Start::Fresh(None));
        };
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
        (reached, head)
    };
    Ok(match head_held(http, &head, stop)? {
        Some(HydrateRestart::ReachChanged) => Start::Reread(HydrateRestart::ReachChanged),
        Some(gap) => Start::Fresh(Some(gap)),
        None => Start::Resume(reached),
    })
}

/// Whether `catalog` differs from the one the copy holds in anything a row's
/// index reads, leaving the copy's. A catalog that differs only in types' icons
/// or in whether they are creatable is adopted on the spot: the rows taken are
/// indexed as the rest would be, so the walk resumes under it
/// (`device/hydrate-icon-only-catalog`).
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

/// Asks the log for the events after `head` and reads only as far as the
/// frame after `stream_cursor`: `None` where the log would replay them, and
/// otherwise why it cannot.
fn head_held(http: &Http, head: &str, stop: &AtomicBool) -> Result<Option<HydrateRestart>> {
    let mut renewed = false;
    for _ in 0..HEAD_ATTEMPTS {
        crate::catch_up::refuse_if_stopped(stop)?;
        let asked = head.to_string();
        // A stream resumed under a reach that is no longer the key's is
        // refused before it starts (`reach/copy-reach-refused`).
        let reader = match crate::catch_up::ask_unless_stopped(stop, http, move |http| {
            http.open_events(Some(&asked), HEAD_READ_TIMEOUT)
        }) {
            Err(CoreError::CopyExpired { reason, .. }) if reason == "reach_changed" => {
                return Ok(Some(HydrateRestart::ReachChanged));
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
                        // A replayed event or the end of the replay: the log
                        // holds what follows the head.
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

/// The queue survives a hydration and the copy does not, so without this a
/// create still waiting is a row a local read no longer finds, and an edit
/// still waiting reads as undone.
pub(crate) fn lay_queue_over(
    conn: &rusqlite::Connection,
    catalog: &Catalog,
    whole: &[String],
    credential: Option<&str>,
) -> Result<()> {
    let waiting = store::current_waiting_writes(conn, &store::waiting_writes(conn)?)?;
    let mut items: Vec<&str> = Vec::new();
    let mut edges: Vec<&str> = Vec::new();
    for row in &waiting {
        match row.kind {
            WriteKind::CreateItem => {
                let draft = Draft::from_payload(&store::payload_of(conn, &row.id)?)?;
                let Some(id) = row.item_id.clone() else {
                    return Err(CoreError::Store(format!(
                        "the queued create {} names no item, so its row cannot be held",
                        row.id
                    )));
                };
                if !store::item_held(conn, &id)? {
                    let mut wire = draft.wire(&id);
                    // A keyed create sent with no tier lands on the row its
                    // key names, at that row's tier, and is shown until the
                    // answer at the tier the slice chose where the copy does
                    // not hold that row.
                    if draft.tier.is_none()
                        && let Some(source_id) = &draft.source_id
                    {
                        let held =
                            match store::source_of(conn, draft.source.as_deref(), credential)? {
                                Some(source) => store::item_under_key(conn, &source, source_id)?,
                                None => None,
                            };
                        if let Some(held) = held {
                            wire.tier = held.tier.map(|tier| tier.as_str().into());
                        } else if let Some(tier) = store::chosen_tier(conn, &row.id)? {
                            wire.tier = Some(tier.as_str().into());
                        }
                    }
                    if draft.occurred_at.is_none() {
                        wire.occurred_at.clone_from(&row.queued_at);
                        wire.created_at.clone_from(&row.queued_at);
                        wire.updated_at.clone_from(&row.queued_at);
                    }
                    store::upsert_item(conn, &wire, Some(&[]), &catalog.indexing(&draft.r#type))?;
                    for edge in draft.projected_edges(&id, &row.queued_at) {
                        store::upsert_edge(conn, &edge)?;
                    }
                }
            }
            WriteKind::CreateEdge => {
                let (id, draft) = EdgeDraft::from_payload(&store::payload_of(conn, &row.id)?)?;
                if store::edge_ends(conn, &id)?.is_none()
                    && store::takes_edge(conn, &draft.from_id, &draft.edge_type, whole)?
                {
                    let mut wire = draft.wire(&id);
                    wire.created_at.clone_from(&row.queued_at);
                    wire.updated_at.clone_from(&row.queued_at);
                    store::upsert_edge(conn, &wire)?;
                }
            }
            _ => {}
        }
        if let Some(id) = row.edge_id.as_deref() {
            if !edges.contains(&id) {
                edges.push(id);
            }
        } else if let Some(id) = row.item_id.as_deref()
            && !items.contains(&id)
        {
            items.push(id);
        }
    }
    for id in items {
        store::lay_waiting_writes_over(conn, id, &|laid| catalog.indexing(laid))?;
    }
    for id in edges {
        store::lay_waiting_edge_writes_over(conn, id)?;
    }
    Ok(())
}

/// What a hydration did to the instance's types for the ones the app declared.
#[derive(Default)]
struct Declared {
    registered: Vec<String>,
    unregistered: Vec<UnregisteredType>,
    replaced: Vec<String>,
    unreplaced: Vec<UnregisteredType>,
    /// Whether any call changed what the instance holds, which leaves the
    /// catalog and the head the caller read stale.
    changed: bool,
}

/// The server takes a type only once it holds its parent and constraint types.
fn registration_needs(id: &str, json: &str) -> Vec<String> {
    let Ok(definition) = serde_json::from_str::<serde_json::Value>(json) else {
        return Vec::new();
    };
    let parent = definition.get("parent").and_then(serde_json::Value::as_str);
    let constraints = definition
        .get("tables")
        .and_then(serde_json::Value::as_object)
        .into_iter()
        .flat_map(|tables| tables.values())
        .filter_map(|table| table.get("columns")?.as_object())
        .flat_map(|columns| columns.values())
        .filter_map(|column| column.get("type_constraints")?.as_array())
        .flatten()
        .filter_map(serde_json::Value::as_str);
    let mut needs: Vec<String> = Vec::new();
    for named in parent.into_iter().chain(constraints) {
        if named != id && !needs.iter().any(|held| held == named) {
            needs.push(named.to_string());
        }
    }
    needs
}

fn parent_need(id: &str, json: &str) -> Vec<String> {
    serde_json::from_str::<serde_json::Value>(json)
        .ok()
        .and_then(|row| row.get("parent")?.as_str().map(str::to_string))
        .filter(|parent| parent != id)
        .into_iter()
        .collect()
}

/// A declared type's id and definition.
type Row = (String, String);

/// Stable: rows keep their order except where one needs another. Answers the
/// rows in order, then those left waiting on each other, in the order they came.
fn in_order_of_need(
    mut rows: Vec<Row>,
    needs: fn(&str, &str) -> Vec<String>,
) -> (Vec<Row>, Vec<Row>) {
    let mut waits: Vec<Vec<String>> = rows.iter().map(|(id, json)| needs(id, json)).collect();
    let mut ordered = Vec::with_capacity(rows.len());
    while let Some(at) = (0..rows.len()).find(|&at| {
        !waits[at]
            .iter()
            .any(|need| rows.iter().any(|(id, _)| id == need))
    }) {
        waits.remove(at);
        ordered.push(rows.remove(at));
    }
    (ordered, rows)
}

/// Types left waiting on each other can never be registered, whatever the order.
fn in_order_of_registration(rows: Vec<(String, String)>) -> Result<Vec<(String, String)>> {
    let (ordered, left) = in_order_of_need(rows, registration_needs);
    if left.is_empty() {
        return Ok(ordered);
    }
    let waits: Vec<Vec<String>> = left
        .iter()
        .map(|(id, json)| registration_needs(id, json))
        .collect();
    Err(waiting_on_each_other(&left, &waits))
}

/// Names the rows on the loop that following each row's first need reaches.
fn waiting_on_each_other(rows: &[(String, String)], waits: &[Vec<String>]) -> CoreError {
    let mut path: Vec<usize> = Vec::new();
    let mut at = 0;
    let ring: Vec<&str> = loop {
        if let Some(from) = path.iter().position(|&seen| seen == at) {
            break path[from..]
                .iter()
                .chain(std::iter::once(&at))
                .map(|&at| rows[at].0.as_str())
                .collect();
        }
        path.push(at);
        match waits[at]
            .iter()
            .find_map(|need| rows.iter().position(|(id, _)| id == need))
        {
            Some(next) => at = next,
            None => break rows.iter().map(|(id, _)| id.as_str()).collect(),
        }
    };
    CoreError::Invalid(format!(
        "the declared types {} each need the next registered first, as a parent \
         or in a table column's type_constraints, so none of them can be registered",
        ring.join(" -> ")
    ))
}

/// Brings the instance's types up to what the app declared, each after the
/// types it needs: registers the ones it does not hold, then replaces each
/// type it holds in another definition. A key that may not register or
/// replace is no reason to refuse the hydration: what it queued waits for the
/// server's verdict like any write, and the type stays as the server holds it.
///
/// "Another definition" is the server's judgement: it normalizes the
/// declaration and the registered type alike (`POST /types/normalize`), so key
/// order, a default written out or left out, and a label the server derives
/// never make a declaration differ. A declaration an earlier build stored
/// outside `app.`, the namespace an app owns, is neither registered nor
/// replaced, and neither is one that names `provenance`: each is reported as
/// `invalid` like a declaration refused today, and none is sent.
fn declare_on_instance(
    core: &Core,
    http: &Http,
    catalog: &WireCatalog,
    stop: &AtomicBool,
) -> Result<Declared> {
    let declared: Vec<(String, String)> = {
        let conn = core.conn()?;
        store::declared_type_rows(&conn)?
    };
    let mut done = Declared::default();
    let mut owned = Vec::new();
    for (id, json) in declared {
        match stored_declaration(&id, &json) {
            Ok(()) => owned.push((id, json)),
            Err(refusal) => done.unregistered.push(UnregisteredType {
                id,
                code: refusal.code.as_str().to_string(),
                message: refusal.message,
            }),
        }
    }
    let held = |id: &str| catalog.types.iter().any(|held| held.id == id);
    let (present, missing): (Vec<_>, Vec<_>) = owned.into_iter().partition(|(id, _)| held(id));
    let missing = in_order_of_registration(missing)?;
    // The server judges each replacement, a parent loop included.
    let (mut own, looped) = in_order_of_need(present, parent_need);
    own.extend(looped);
    for (id, json) in missing {
        crate::catch_up::refuse_if_stopped(stop)?;
        match http.register_type(&json)? {
            Registration::Registered => {
                done.registered.push(id);
                done.changed = true;
            }
            Registration::Held => done.changed = true,
            Registration::Refused { code, message } => {
                done.unregistered
                    .push(UnregisteredType { id, code, message })
            }
        }
    }
    for (id, json) in own {
        crate::catch_up::refuse_if_stopped(stop)?;
        // A normalization the server refuses is no verdict that the type
        // matches: the replacement is asked for, and its refusal is the one
        // reported.
        let differs = match http.normalized_type(&json) {
            Ok(normalized) => !normalized.is_held(),
            Err(error) if error.is_environmental() => return Err(error),
            Err(
                CoreError::Validation { .. }
                | CoreError::Forbidden { .. }
                | CoreError::NotFound { .. }
                | CoreError::Server { .. },
            ) => true,
            Err(error) => return Err(error),
        };
        if !differs {
            continue;
        }
        match http.replace_type(&id, &json)? {
            Replacement::Replaced => {
                done.replaced.push(id);
                done.changed = true;
            }
            Replacement::Refused { code, message } => {
                done.unreplaced.push(UnregisteredType { id, code, message })
            }
        }
    }
    Ok(done)
}

/// What a copy's store may still hold that a declaration is refused today:
/// a type outside `app.`, or a key only the server writes. A row that cannot
/// be read is left to the registration, which the server judges.
fn stored_declaration(id: &str, json: &str) -> std::result::Result<(), marfa_rules::RuleError> {
    marfa_rules::catalog::app_declaration(id)?;
    match serde_json::from_str::<serde_json::Value>(json) {
        Ok(serde_json::Value::Object(row)) => {
            marfa_rules::catalog::refuse_declared_provenance(id, &row)
        }
        _ => Ok(()),
    }
}

/// The server's count of the rows the slice takes, by type, read once as a
/// hydration starts so a copy filling up can say how far it has come. `None`
/// where the server does not answer, and where one count cannot say it: a
/// slice at one tier that names a `system.*` type lists that type at both.
fn counted(
    http: &Http,
    types: &[String],
    tier: SliceTier,
    query: Option<&SliceQuery>,
) -> Option<HashMap<String, u64>> {
    if query.is_some_and(|query| query.nothing) {
        return Some(HashMap::new());
    }
    if tier != SliceTier::All && types.iter().any(|declared| store::is_system(declared)) {
        return None;
    }
    let hidden = types.iter().any(|declared| store::is_hidden(declared));
    let narrowing = query.map(|query| query.listing(false));
    http.counts_by_type(tier, hidden, narrowing.as_ref()).ok()
}

/// The counts were read at the slice's tier, so only the types are matched.
fn expected(catalog: &Catalog, types: &[String], counts: &HashMap<String, u64>) -> u64 {
    counts
        .iter()
        .filter(|(row_type, _)| {
            store::slice_takes(
                catalog,
                types,
                SliceTier::All,
                row_type,
                Some(Tier::Library),
            )
        })
        .map(|(_, count)| count)
        .sum()
}

/// A `system.*` type is listed at both tiers, as the slice takes it
/// (`store::slice_takes`).
fn listed_tier(declared: Option<&str>, tier: SliceTier) -> SliceTier {
    match declared {
        Some(declared) if store::is_system(declared) => SliceTier::All,
        _ => tier,
    }
}

/// `*` is every type but the hidden ones, so it stands beside hidden types,
/// which it adds, and beside no other.
fn declared_types(types: &[String]) -> Result<Vec<String>> {
    let mut declared = Vec::new();
    for raw in types {
        let name = raw.trim();
        if name != store::EVERY_TYPE && !marfa_rules::grammar::type_pattern(name)? {
            return Err(CoreError::Invalid(format!(
                "not a type to declare: {raw:?}; {}, or a namespace under .*",
                marfa_rules::grammar::GRAMMAR
            )));
        }
        if !declared.iter().any(|seen| seen == name) {
            declared.push(name.to_string());
        }
    }
    if declared.is_empty() {
        return Err(CoreError::Invalid("declare at least one type".into()));
    }
    if declared.iter().any(|name| name == store::EVERY_TYPE)
        && declared
            .iter()
            .any(|name| name != store::EVERY_TYPE && !store::is_hidden(name))
    {
        return Err(CoreError::Invalid(format!(
            "`{}` is every type but the hidden ones (system.* and app.*), so it stands beside hidden types only: leave out the other types, or name the types without it",
            store::EVERY_TYPE
        )));
    }
    Ok(declared)
}

/// The listing refuses a type the credential cannot read `403
/// type_not_permitted`, but only once the copy has been cleared, so it is
/// refused here first, whatever the credential. A key's own map says which
/// types it reads. A credential that is not a key cannot read its own map, so
/// the first page of each named type is asked for instead and the listing's
/// refusal is taken as the answer. A wildcard may match nothing, so it is
/// taken as declared.
///
/// A named type is readable when the credential reads it or any type under
/// it, because the server serves a named type's readable descendants and
/// refuses it only when nothing it selects is readable.
/// Answers the key's own source where it read the key: `Some(None)` for a
/// credential that is not a key.
/// A key that may not read itself, as an app's sign-in may not, is asked
/// for the first page of each named type where `probe` holds; where it does
/// not, the types are taken as readable.
fn refuse_unreadable(
    http: &Http,
    types: &[String],
    tier: SliceTier,
    catalog: &WireCatalog,
    probe: bool,
) -> Result<Option<Option<String>>> {
    let named: Vec<&str> = types
        .iter()
        .map(String::as_str)
        .filter(|name| *name != store::EVERY_TYPE && !name.ends_with(".*"))
        .collect();
    if named.is_empty() {
        return Ok(None);
    }
    let key = http.current_key()?;
    let learned = key.as_ref().and_then(|key| {
        key.get("source")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
    });
    let mut said = None;
    let unreadable: Vec<&str> = match &key {
        Some(key) => named
            .into_iter()
            .filter(|name| !reads_under(key, name, catalog))
            .collect(),
        None if !probe => Vec::new(),
        None => {
            let mut refused = Vec::new();
            for name in named {
                match http.lists(name, listed_tier(Some(name), tier)) {
                    Err(CoreError::Forbidden { code, server, .. })
                        if code == "type_not_permitted" =>
                    {
                        said = said.or(server);
                        refused.push(name);
                    }
                    Err(error) => return Err(error),
                    Ok(_) => {}
                }
            }
            refused
        }
    };
    if unreadable.is_empty() {
        return Ok(Some(learned));
    }
    Err(CoreError::Forbidden {
        server: said,
        code: "type_not_permitted".into(),
        message: format!(
            "this credential cannot read {}, nor any type under it, so a slice naming it would hold none of it: hydrate with a credential that reads it, or leave it out",
            unreadable.join(", ")
        ),
    })
}

/// Whether the key reads `name` or a type the catalog places under it, by
/// its name or by a declared parent.
fn reads_under(key: &serde_json::Value, name: &str, catalog: &WireCatalog) -> bool {
    use crate::folder::placement::reads;
    reads(key, name)
        || catalog.types.iter().any(|candidate| {
            candidate.id != name && under(catalog, &candidate.id, name) && reads(key, &candidate.id)
        })
}

fn under(catalog: &WireCatalog, id: &str, root: &str) -> bool {
    if id.starts_with(&format!("{root}.")) {
        return true;
    }
    let mut current = id;
    for _ in 0..64 {
        let Some(parent) = catalog
            .types
            .iter()
            .find(|entry| entry.id == current)
            .and_then(|entry| entry.parent.as_deref())
        else {
            return false;
        };
        if parent == root {
            return true;
        }
        current = parent;
    }
    false
}

/// Checked against the catalog just read, before the copy is cleared: the
/// listing refuses a type nobody registered only once the copy is gone.
fn refuse_unheld(catalog: &WireCatalog, types: &[String], edge_types: &[String]) -> Result<()> {
    if let Some(unheld) = types.iter().find(|name| {
        *name != store::EVERY_TYPE
            && !name.ends_with(".*")
            && !catalog.types.iter().any(|held| &held.id == *name)
    }) {
        return Err(CoreError::UnknownType {
            server: None,
            message: format!(
                "the server holds no type {unheld}, so a slice naming it would hold none of it: register it, or leave it out"
            ),
        });
    }
    if let Some(unheld) = edge_types.iter().find(|name| {
        !catalog
            .edge_types
            .iter()
            .any(|held| held.get("id").and_then(|id| id.as_str()) == Some(name.as_str()))
    }) {
        return Err(CoreError::UnknownType {
            server: None,
            message: format!(
                "the server holds no edge type {unheld}, so a slice holding it whole would hold none of it: register it, or leave it out"
            ),
        });
    }
    Ok(())
}

/// A comma is refused because the listing reads one as a list of types.
fn declared_edge_types(edge_types: &[String]) -> Result<Vec<String>> {
    let mut declared: Vec<String> = Vec::new();
    for raw in edge_types {
        let name = raw.trim();
        if name.is_empty()
            || name == "*"
            || name.contains(char::is_whitespace)
            || name.contains(',')
        {
            return Err(CoreError::Invalid(format!(
                "not an edge type to hold whole: {raw:?}"
            )));
        }
        if !declared.iter().any(|seen| seen == name) {
            declared.push(name.to_string());
        }
    }
    Ok(declared)
}

pub(crate) fn read_with_edges(
    http: &Http,
    id: &str,
) -> Result<Option<(WireItemWithMetadata, Vec<WireEdge>)>> {
    Ok(read_with_edges_answered(http, id)?.row())
}

/// `read_with_edges`, keeping the server's `404` where the row is gone.
pub(crate) fn read_with_edges_answered(
    http: &Http,
    id: &str,
) -> Result<crate::http::ByIdRead<(WireItemWithMetadata, Vec<WireEdge>)>> {
    let read = match http.item_with_edges(id)? {
        crate::http::ByIdRead::Row(read) => read,
        crate::http::ByIdRead::Absent(answer) => return Ok(crate::http::ByIdRead::Absent(answer)),
    };
    let mut edges = Vec::new();
    for (edge_type, block) in read.item.edges.iter().flatten() {
        edges.extend(block.data.iter().cloned());
        edges.extend(fetch_overflow(
            http,
            &crate::NEVER_STOPPED,
            id,
            edge_type,
            block,
        )?);
    }
    Ok(crate::http::ByIdRead::Row((read, edges)))
}

/// The edges `row` draws of each type not in `whole`, its overflow read
/// too: the copy holds an edge of a whole type from the stream alone, which
/// a read can run ahead of.
pub(crate) fn drawn_edges(
    http: &Http,
    stop: &AtomicBool,
    row: &WireItemWithMetadata,
    whole: &[String],
) -> Result<Vec<WireEdge>> {
    let mut edges = Vec::new();
    for (edge_type, block) in row.item.edges.iter().flatten() {
        if whole.contains(edge_type) {
            continue;
        }
        edges.extend(block.data.iter().cloned());
        edges.extend(fetch_overflow(http, stop, &row.item.id, edge_type, block)?);
    }
    Ok(edges)
}

/// Walks the slice's item listings narrowed by `narrowing`, a listing of each
/// of `types` in turn. Each page goes to `write` before the next is asked
/// for, and `stop` is looked at before each request.
pub(crate) fn walk_listing(
    http: &Http,
    stop: &AtomicBool,
    types: &[String],
    tier: SliceTier,
    narrowing: &crate::slice::Listing,
    mut write: impl FnMut(&[WireItemWithMetadata]) -> Result<()>,
) -> Result<()> {
    for declared in types {
        let listing = (declared != store::EVERY_TYPE).then_some(declared.as_str());
        let mut seen = std::collections::HashSet::new();
        let mut cursor: Option<String> = None;
        loop {
            crate::catch_up::refuse_if_stopped(stop)?;
            let page = http.items_page(&ItemsQuery {
                r#type: listing,
                tier: listed_tier(listing, tier),
                narrowing: Some(narrowing),
                cursor: cursor.as_deref(),
            })?;
            write(&page.data)?;
            match page.next_cursor {
                // A server handing back a cursor it gave before would loop.
                Some(next) if !seen.insert(next.clone()) => return Err(crate::reach::invalid()),
                Some(next) => cursor = Some(next),
                None => break,
            }
        }
    }
    Ok(())
}

/// Whether a hydration is listing the rows or the edges, which leaves the
/// edges the copy holds short of whole.
pub(crate) fn listing(conn: &rusqlite::Connection) -> Result<bool> {
    let Some(reached) = store::meta_get(conn, store::META_HYDRATE_RESUME)? else {
        return Ok(false);
    };
    let reached: Reached = serde_json::from_str(&reached)?;
    Ok(matches!(reached.phase, Phase::Items | Phase::Edges))
}

/// A row held at a later stamp came from an event since the read, and
/// stays.
pub(crate) fn hold_row(
    conn: &rusqlite::Connection,
    catalog: &Catalog,
    row: &WireItemWithMetadata,
    edges: &[WireEdge],
) -> Result<()> {
    crate::reach::set_listed(
        conn,
        &row.item.id,
        row.listed.ok_or_else(crate::reach::invalid)?,
    )?;
    store::take_server_item(conn, &row.item, Some(&row.metadata.tags), catalog)?;
    for edge in edges {
        store::take_server_edge(conn, edge)?;
    }
    Ok(())
}

/// Walks a listing from `first`, the page `from` brought, writing each page
/// with `write` while `read` asks for the one after it, so a page's transfer
/// and the write of the page before it overlap.
fn walk<P: Send + 'static, R>(
    http: &Http,
    stop: &AtomicBool,
    from: Option<String>,
    first: P,
    next: impl Fn(&P) -> Option<String>,
    read: R,
    mut write: impl FnMut(P) -> Result<()>,
) -> Result<()>
where
    R: Fn(&Http, &str) -> Result<P> + Clone + Send + 'static,
{
    let mut seen: std::collections::HashSet<String> = from.into_iter().collect();
    let mut page = first;
    loop {
        let cursor = next(&page);
        // A server can report more while handing back the same cursor;
        // without this check a hydration spins forever.
        if let Some(cursor) = &cursor
            && !seen.insert(cursor.clone())
        {
            return Err(crate::reach::invalid());
        }
        let ahead = cursor
            .clone()
            .filter(|_| !stop.load(Ordering::Relaxed))
            .map(|cursor| {
                let read = read.clone();
                Pending::start(http, move |http| read(http, &cursor))
            });
        write(page)?;
        match (cursor, ahead) {
            (None, _) => return Ok(()),
            (Some(_), None) => return Err(CoreError::Canceled),
            (Some(_), Some(ahead)) => page = ahead.answer(stop)?,
        }
    }
}

/// `page` with the edges its rows' blocks hold past their first page.
fn with_overflow(
    http: &Http,
    stop: &AtomicBool,
    page: WirePage<WireItemWithMetadata>,
) -> Result<(WirePage<WireItemWithMetadata>, Vec<WireEdge>)> {
    let mut overflow = Vec::new();
    for row in &page.data {
        if let Some(blocks) = &row.item.edges {
            for (edge_type, block) in blocks {
                overflow.extend(fetch_overflow(http, stop, &row.item.id, edge_type, block)?);
            }
        }
    }
    Ok((page, overflow))
}

/// Fetched before any write so no transaction waits on the network. Ended
/// with `Canceled` before the next request once `stop` is raised.
pub(crate) fn fetch_overflow(
    http: &Http,
    stop: &AtomicBool,
    item_id: &str,
    edge_type: &str,
    block: &WireEdgeBlock,
) -> Result<Vec<WireEdge>> {
    let mut edges = Vec::new();
    let mut cursor = block.next_cursor.clone();
    let mut seen = std::collections::HashSet::new();
    while let Some(asked_for) = cursor {
        if !seen.insert(asked_for.clone()) {
            return Err(crate::reach::invalid());
        }
        crate::catch_up::refuse_if_stopped(stop)?;
        let page = http.item_edges_page(item_id, edge_type, Some(&asked_for))?;
        edges.extend(page.data);
        // A repeated cursor would loop forever.
        if page.next_cursor.as_deref() == Some(asked_for.as_str()) {
            return Err(crate::reach::invalid());
        }
        cursor = page.next_cursor;
    }
    Ok(edges)
}

/// `instance` must be what a head just read under `http`'s credential named.
fn confirmed_as(http: &Http, instance: &str) -> Result<Http> {
    let confirmed = http.confirming(&crate::http::Confirmation::new(instance));
    confirmed.admit(instance)?;
    Ok(confirmed)
}

/// Read before the first page so the snapshot has a resume point from before
/// it.
fn read_head(http: &Http, stop: &AtomicBool) -> Result<(String, String, String)> {
    let mut renewed = false;
    for _ in 0..HEAD_ATTEMPTS {
        crate::catch_up::refuse_if_stopped(stop)?;
        let reader = crate::catch_up::ask_unless_stopped(stop, http, |http| {
            http.open_events(None, HEAD_READ_TIMEOUT)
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
                    return Ok((instance, cursor, fence));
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

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use serde_json::{Value, json};

    use crate::scripted::{self, Answer, Scripted, Then};
    use crate::stop_tests::copy;

    fn declared(id: &str, definition: Value) -> (String, String) {
        let mut definition = definition;
        definition["id"] = json!(id);
        (id.to_string(), definition.to_string())
    }

    fn naming(types: &[&str]) -> Value {
        json!({"tables": {"links": {"columns": {"to": {"type": "item", "type_constraints": types}}}}})
    }

    fn order(rows: Vec<(String, String)>) -> crate::Result<Vec<String>> {
        Ok(super::in_order_of_registration(rows)?
            .into_iter()
            .map(|(id, _)| id)
            .collect())
    }

    #[test]
    fn a_type_is_registered_after_the_types_its_table_columns_name_and_its_parent() {
        assert_eq!(
            order(vec![
                declared("app.r.areferring", naming(&["app.r.zreferenced"])),
                declared("app.r.child", json!({"parent": "app.r.zreferenced"})),
                declared("app.r.zreferenced", json!({})),
                declared("app.r.outside", naming(&["core.note"])),
            ])
            .unwrap(),
            [
                "app.r.zreferenced",
                "app.r.areferring",
                "app.r.child",
                "app.r.outside"
            ]
        );
        // The witness: in the order they came, the first names the second.
        assert_eq!(
            super::registration_needs(
                "app.r.areferring",
                &naming(&["app.r.zreferenced"]).to_string()
            ),
            ["app.r.zreferenced"]
        );
    }

    #[test]
    fn a_type_whose_table_names_itself_waits_for_nothing() {
        assert_eq!(
            order(vec![
                declared("app.r.tree", naming(&["app.r.tree", "app.r.leaf"])),
                declared("app.r.leaf", json!({})),
            ])
            .unwrap(),
            ["app.r.leaf", "app.r.tree"]
        );
    }

    #[test]
    fn held_types_go_after_their_parents_and_a_parent_loop_goes_last_in_declared_order() {
        let (ordered, looped) = super::in_order_of_need(
            vec![
                declared("app.r.child", json!({"parent": "app.r.parent"})),
                declared("app.r.a", json!({"parent": "app.r.b"})),
                declared("app.r.own", json!({"parent": "app.r.own"})),
                declared("app.r.b", json!({"parent": "app.r.a"})),
                declared("app.r.parent", json!({})),
            ],
            super::parent_need,
        );
        let ids =
            |rows: Vec<(String, String)>| rows.into_iter().map(|(id, _)| id).collect::<Vec<_>>();
        assert_eq!(ids(ordered), ["app.r.own", "app.r.parent", "app.r.child"]);
        assert_eq!(ids(looped), ["app.r.a", "app.r.b"]);
    }

    #[test]
    fn types_that_need_each_other_are_refused_by_name_before_any_is_sent() {
        for (rows, ring) in [
            (
                vec![
                    declared("app.r.alone", json!({})),
                    declared("app.r.a", naming(&["app.r.b"])),
                    declared("app.r.b", naming(&["app.r.a"])),
                ],
                "app.r.a -> app.r.b -> app.r.a",
            ),
            (
                vec![
                    declared("app.r.a", json!({"parent": "app.r.b"})),
                    declared("app.r.b", naming(&["app.r.c"])),
                    declared("app.r.c", naming(&["app.r.a"])),
                ],
                "app.r.a -> app.r.b -> app.r.c -> app.r.a",
            ),
            (
                vec![
                    declared("app.r.waits", json!({"parent": "app.r.p"})),
                    declared("app.r.p", json!({"parent": "app.r.q"})),
                    declared("app.r.q", json!({"parent": "app.r.p"})),
                ],
                "app.r.p -> app.r.q -> app.r.p",
            ),
        ] {
            match order(rows) {
                Err(crate::CoreError::Invalid(message)) => {
                    assert!(message.contains(ring), "{message} does not name {ring}")
                }
                other => panic!("a cycle was answered {other:?}"),
            }
        }
    }

    use crate::{Core, CoreError, Hydration, SliceTier, store};

    /// A copy whose slice lists nothing, holding `count` pins, and a server
    /// whose head and replay end live.
    fn pinned_copy(server: &Scripted, count: usize) -> (std::sync::Arc<Core>, Vec<String>) {
        let core = copy(server);
        let pinned: Vec<String> = (0..count).map(|at| format!("pin-{at:03}")).collect();
        {
            let conn = core.conn().unwrap();
            for id in &pinned {
                store::pin(&conn, id).unwrap();
            }
        }
        server.on(
            "/items",
            vec![scripted::certified(scripted::json(
                200,
                r#"{"data":[],"next_cursor":null}"#,
            ))],
        );
        server.on(
            "/events",
            vec![
                scripted::stream(
                    vec![scripted::copy_marker("stream_cursor", "10")],
                    Then::End,
                ),
                scripted::stream(
                    vec![
                        scripted::copy_marker("stream_cursor", "10"),
                        scripted::copy_marker("stream_live", "11"),
                    ],
                    Then::End,
                ),
            ],
        );
        (core, pinned)
    }

    /// The body `POST /items/bulk-get` answers for `rows`, each an id and
    /// its `listed`.
    fn bulk_body(rows: &[(&str, bool)]) -> Value {
        let items: Vec<Value> = rows
            .iter()
            .map(|(id, _)| {
                serde_json::from_str::<Value>(&scripted::item_payload(
                    "item.updated",
                    id,
                    "core.note",
                    1,
                ))
                .unwrap()["item"]
                    .clone()
            })
            .collect();
        let metadata: Vec<Value> = rows
            .iter()
            .map(|(id, _)| json!({"item_id": id, "tags": [], "extensions": {}}))
            .collect();
        let listed: Vec<bool> = rows.iter().map(|(_, listed)| *listed).collect();
        json!({"data": items, "metadata": metadata, "listed": listed})
    }

    fn bulk(rows: &[(&str, bool)]) -> Answer {
        scripted::certified(scripted::json(200, &bulk_body(rows).to_string()))
    }

    fn hydrate(core: &Core) -> crate::Result<crate::HydrateReport> {
        core.hydrate_until(
            &["core.note".into()],
            SliceTier::Library,
            &[],
            &AtomicBool::new(false),
        )
    }

    #[test]
    fn a_hydration_with_a_changed_catalog_repairs_unreadable_properties() {
        for damaged in [r#"{"title":"#, "[1]"] {
            let server = Scripted::start();
            let core = copy(&server);
            {
                let conn = core.conn().unwrap();
                store::replace_catalog(
                    &conn,
                    &marfa_rules::wire::WireCatalog {
                        types: vec![store::testing::wire_type("core.note", None, Some("title"))],
                        edge_types: vec![],
                    },
                )
                .unwrap();
                store::put_server_item(
                    &conn,
                    &store::testing::note("damaged", "original", "body", "2026-01-01T00:00:00Z"),
                    Some(&[]),
                    &crate::catalog::load(&conn).unwrap(),
                )
                .unwrap();
                conn.execute(
                    "UPDATE items SET properties = ?1 WHERE id = 'damaged'",
                    [damaged],
                )
                .unwrap();
            }
            let before = store::catalog_version(&core.conn().unwrap()).unwrap();
            assert!(
                core.get_kept("damaged")
                    .unwrap()
                    .unwrap()
                    .1
                    .unreadable_properties
                    .is_some()
            );
            server.on(
                "/types",
                vec![scripted::certified(scripted::types(&[
                    ("core.note", None),
                    ("user.late", Some("core.note")),
                ]))],
            );
            let payload: Value = serde_json::from_str(&scripted::item_payload(
                "item.updated",
                "damaged",
                "core.note",
                2,
            ))
            .unwrap();
            let page = json!({
                "data": [{
                    "item": payload["item"],
                    "metadata": payload["metadata"],
                    "listed": true,
                }],
                "next_cursor": null,
            });
            server.on(
                "/items",
                vec![scripted::certified(scripted::json(200, &page.to_string()))],
            );
            server.on(
                "/events",
                vec![
                    scripted::stream(
                        vec![scripted::copy_marker("stream_cursor", "10")],
                        Then::End,
                    ),
                    scripted::stream(
                        vec![
                            scripted::copy_marker("stream_cursor", "10"),
                            scripted::copy_marker("stream_live", "10"),
                        ],
                        Then::End,
                    ),
                ],
            );

            assert_eq!(hydrate(&core).unwrap().items, 1);

            assert_ne!(
                store::catalog_version(&core.conn().unwrap()).unwrap(),
                before
            );
            assert!(core.item_type("user.late").is_ok());
            let repaired = core.get_shown("damaged").unwrap().unwrap();
            assert_eq!(repaired.0.properties["title"], "damaged");
            assert_eq!(repaired.0.version, 2);
            assert_eq!(repaired.1.unreadable_properties, None);
            assert!(!server.seen("/items").is_empty());
        }
    }

    /// `POST /items/bulk-get` answering each `(id, type, version)` as listed.
    fn bulk_typed(rows: &[(&str, &str, i64)]) -> Answer {
        let mut body = bulk_body(
            &rows
                .iter()
                .map(|(id, _, _)| (*id, true))
                .collect::<Vec<_>>(),
        );
        for (at, (id, r#type, version)) in rows.iter().enumerate() {
            let mut item: Value = serde_json::from_str::<Value>(&scripted::item_payload(
                "item.updated",
                id,
                r#type,
                *version,
            ))
            .unwrap()["item"]
                .clone();
            item["properties"] = json!({"title": format!("{id} v{version}")});
            body["data"][at] = item;
        }
        scripted::certified(scripted::json(200, &body.to_string()))
    }

    /// Where the first page of a listing is refused, the copy is left as the
    /// hydration had made it, so what a read can reach part way through is
    /// what the hydration laid down before the first page.
    #[test]
    fn a_hydration_reads_every_pinned_row_before_the_first_page_of_a_listing() {
        let server = Scripted::start();
        let (core, _) = pinned_copy(&server, 0);
        for id in ["sys", "other"] {
            store::pin(&core.conn().unwrap(), id).unwrap();
        }
        server.on(
            "/items/bulk-get",
            vec![bulk_typed(&[
                ("sys", "system.folder", 1),
                ("other", "core.note", 1),
            ])],
        );
        server.on("/items", vec![scripted::json(500, "{}")]);

        assert!(hydrate(&core).is_err());

        let paths = server.paths();
        let bulk_at = paths.iter().position(|path| path == "/items/bulk-get");
        let page_at = paths.iter().position(|path| path == "/items");
        assert!(
            bulk_at.zip(page_at).is_some_and(|(bulk, page)| bulk < page),
            "{paths:?}"
        );
        let body: Value = serde_json::from_slice(&server.seen("/items/bulk-get")[0].body).unwrap();
        assert_eq!(body["ids"], json!(["other", "sys"]));
        assert_eq!(core.get("sys").unwrap().unwrap().r#type, "system.folder");
        assert_eq!(core.get("other").unwrap().unwrap().r#type, "core.note");
    }

    /// A pinned row that the server changes after the early read is read once,
    /// and the replay of the log from the head read before it brings the newer
    /// version; the older one the early read took does not win.
    #[test]
    fn a_pinned_row_that_changes_after_the_early_read_ends_at_the_newer_version() {
        let server = Scripted::start();
        let (core, _) = pinned_copy(&server, 0);
        store::pin(&core.conn().unwrap(), "sys").unwrap();
        server.on(
            "/items/bulk-get",
            vec![bulk_typed(&[("sys", "system.folder", 1)])],
        );
        let mut changed: Value = serde_json::from_str(&scripted::item_payload(
            "item.updated",
            "sys",
            "system.folder",
            2,
        ))
        .unwrap();
        changed["listed"] = true.into();
        let changed = changed.to_string();
        server.on(
            "/events",
            vec![
                scripted::stream(
                    vec![scripted::copy_marker("stream_cursor", "10")],
                    Then::End,
                ),
                scripted::stream(
                    vec![
                        scripted::copy_marker("stream_cursor", "12"),
                        scripted::event("11", "item.updated", &changed),
                        scripted::copy_marker("stream_live", "12"),
                    ],
                    Then::End,
                ),
            ],
        );

        hydrate(&core).unwrap();

        assert_eq!(
            server.seen("/items/bulk-get").len(),
            1,
            "each pin is read once"
        );
        assert_eq!(core.get("sys").unwrap().unwrap().version, 2);
    }

    /// The early read of an older version never replaces a newer row the
    /// listing brought.
    #[test]
    fn an_early_read_does_not_replace_a_newer_row_a_listing_brought() {
        let server = Scripted::start();
        let (core, _) = pinned_copy(&server, 0);
        store::pin(&core.conn().unwrap(), "note").unwrap();
        server.on(
            "/items/bulk-get",
            vec![bulk_typed(&[("note", "core.note", 1)]), bulk_typed(&[])],
        );
        let payload: Value = serde_json::from_str(&scripted::item_payload(
            "item.updated",
            "note",
            "core.note",
            2,
        ))
        .unwrap();
        server.on(
            "/items",
            vec![scripted::certified(scripted::json(
                200,
                &json!({"data": [{
                    "item": payload["item"],
                    "metadata": payload["metadata"],
                    "listed": true,
                }], "next_cursor": null})
                .to_string(),
            ))],
        );

        hydrate(&core).unwrap();

        assert_eq!(core.get("note").unwrap().unwrap().version, 2);
    }

    #[test]
    fn a_hydration_reads_pinned_rows_a_hundred_to_a_request_and_each_once() {
        let server = Scripted::start();
        let (core, pinned) = pinned_copy(&server, 250);
        // The server answers every pin, and the listings bring none.
        let answers: Vec<Answer> = pinned
            .chunks(100)
            .map(|ids| {
                let rows: Vec<(&str, bool)> = ids
                    .iter()
                    .map(|id| (id.as_str(), id != "pin-001"))
                    .collect();
                bulk(&rows)
            })
            .collect();
        server.on("/items/bulk-get", answers);

        let report = hydrate(&core).unwrap();

        // The early read of every pin is 100 to a request and answers each
        // one; the walk after the listings asks for none again.
        let asked = server.seen("/items/bulk-get");
        let mut sizes = Vec::new();
        let mut named = Vec::new();
        for seen in &asked {
            assert_eq!(seen.reach.as_deref(), Some(scripted::FENCE));
            let body: Value = serde_json::from_slice(&seen.body).unwrap();
            assert_eq!(body["include"], json!(["edges", "metadata", "hidden"]));
            let ids: Vec<String> = body["ids"]
                .as_array()
                .unwrap()
                .iter()
                .map(|id| id.as_str().unwrap().to_string())
                .collect();
            sizes.push(ids.len());
            named.extend(ids);
        }
        assert_eq!(
            sizes,
            [100, 100, 50],
            "the pinned rows were not read 100 to a request, each once"
        );
        assert_eq!(named, pinned);
        assert_eq!(report.items, 250);
        let conn = core.conn().unwrap();
        assert_eq!(
            store::pins(&conn).unwrap(),
            pinned,
            "a pin left out was dropped"
        );
        for (id, held) in [
            ("pin-000", true),
            ("pin-001", true),
            ("pin-100", true),
            ("pin-249", true),
        ] {
            assert_eq!(store::item_held(&conn, id).unwrap(), held, "{id}");
        }
        assert!(crate::reach::listed(&conn, "pin-000").unwrap());
        assert!(
            !crate::reach::listed(&conn, "pin-001").unwrap(),
            "the answer's listed was not kept for the row it pairs with"
        );
    }

    /// A hundred pinned rows in one answer can pass ureq's default 10 MiB
    /// where each read alone did not, and every hydration of such a copy
    /// would fail.
    #[test]
    fn a_hydration_takes_a_read_of_pinned_rows_over_ten_mib() {
        let server = Scripted::start();
        let (core, pinned) = pinned_copy(&server, 12);
        let mut body = bulk_body(
            &pinned
                .iter()
                .map(|id| (id.as_str(), true))
                .collect::<Vec<_>>(),
        );
        for item in body["data"].as_array_mut().unwrap() {
            item["properties"]["body"] = "x".repeat(900_000).into();
        }
        let body = body.to_string();
        assert!(body.len() > 10 * 1024 * 1024);
        server.on(
            "/items/bulk-get",
            vec![scripted::certified(scripted::json(200, &body))],
        );

        assert_eq!(hydrate(&core).unwrap().items, 12);
    }

    /// Each is an answer the hydration cannot take as the server's word on
    /// its reach, so the copy expires as on any other conditional read.
    #[test]
    fn a_bulk_answer_of_pinned_rows_that_cannot_be_trusted_expires_the_copy() {
        let mut short = bulk_body(&[("pin-000", true), ("pin-001", true)]);
        short["listed"] = json!([true]);
        let mut unlisted = bulk_body(&[("pin-000", true)]);
        unlisted.as_object_mut().unwrap().remove("listed");
        let mut unpaired = bulk_body(&[("pin-000", true), ("pin-001", true)]);
        unpaired["metadata"][0]["item_id"] = json!("pin-001");
        let cases = [
            (
                "listed shorter than items",
                scripted::certified(scripted::json(200, &short.to_string())),
                "reach_invalid",
            ),
            (
                "no listed",
                scripted::certified(scripted::json(200, &unlisted.to_string())),
                "reach_invalid",
            ),
            (
                "metadata of another row",
                scripted::certified(scripted::json(200, &unpaired.to_string())),
                "reach_invalid",
            ),
            (
                "a row not asked for",
                bulk(&[("stranger", true)]),
                "reach_invalid",
            ),
            (
                "a row twice",
                bulk(&[("pin-000", true), ("pin-000", true)]),
                "reach_invalid",
            ),
            (
                "no certificate",
                scripted::json(200, &bulk_body(&[("pin-000", true)]).to_string()),
                "reach_invalid",
            ),
            (
                "a changed reach",
                scripted::refusal(409, "reach_changed"),
                "reach_changed",
            ),
        ];
        for (case, answer, reason) in cases {
            let server = Scripted::start();
            let (core, pinned) = pinned_copy(&server, 2);
            server.on("/items/bulk-get", vec![answer]);
            let ended = hydrate(&core).unwrap_err();
            assert!(
                matches!(&ended, CoreError::CopyExpired { reason: said, .. } if said == reason),
                "{case}"
            );
            assert_eq!(
                ended.answer().map(|answer| answer.status),
                (reason == "reach_changed").then_some(409),
                "{case}"
            );
            let conn = core.conn().unwrap();
            assert!(crate::reach::expired(&conn).unwrap(), "{case}");
            assert_eq!(store::pins(&conn).unwrap(), pinned, "{case}");
        }
        // The witness: the same copy hydrates on an answer it can trust.
        let server = Scripted::start();
        let (core, _) = pinned_copy(&server, 2);
        server.on(
            "/items/bulk-get",
            vec![bulk(&[("pin-000", true), ("pin-001", true)])],
        );
        assert_eq!(hydrate(&core).unwrap().items, 2);
    }

    fn row_of(id: &str) -> Value {
        let payload: Value =
            serde_json::from_str(&scripted::item_payload("item.updated", id, "core.note", 1))
                .unwrap();
        payload["item"].clone()
    }

    fn page_body() -> Value {
        json!({
            "data": [{"item": row_of("row"), "metadata": {"tags": []}, "listed": true}],
            "next_cursor": null,
        })
    }

    /// The first half of `body`, which no JSON reader takes.
    fn cut_short(body: &Value) -> String {
        let text = body.to_string();
        text[..text.len() / 2].to_string()
    }

    /// An answer that is not JSON says nothing against the copy's reach,
    /// and reading it again fails the same way, so the hydration ends
    /// `decoding` and does not expire the copy.
    #[test]
    fn an_answer_that_is_not_json_ends_a_hydration_decoding_and_keeps_the_copy() {
        let page = page_body();
        let bulk_json = bulk_body(&[("pin-000", true)]);
        let edge_types = json!({"data": [{"id": "link"}], "next_cursor": null});
        let cases = [
            (
                "an items page",
                "/items",
                cut_short(&page),
                scripted::certified(scripted::json(200, &page.to_string())),
            ),
            (
                "a bulk read",
                "/items/bulk-get",
                cut_short(&bulk_json),
                bulk(&[("pin-000", true)]),
            ),
            (
                "the edge types",
                "/edge-types",
                cut_short(&edge_types),
                scripted::certified(scripted::edge_types(&[("link", None)])),
            ),
        ];
        for (case, path, cut, witness) in cases {
            let server = Scripted::start();
            let (core, pinned) = pinned_copy(&server, 1);
            server.on("/items/bulk-get", vec![bulk(&[("pin-000", true)])]);
            server.on(path, vec![scripted::certified(scripted::json(200, &cut))]);
            match hydrate(&core) {
                Err(CoreError::Decoding(message)) => {
                    assert!(message.starts_with(path), "{case}: {message}");
                }
                other => panic!("{case}: ended {other:?}"),
            }
            let conn = core.conn().unwrap();
            assert!(!crate::reach::expired(&conn).unwrap(), "{case}");
            assert_eq!(store::pins(&conn).unwrap(), pinned, "{case}");
            drop(conn);

            // The witness: the whole answer is read.
            let server = Scripted::start();
            let (core, _) = pinned_copy(&server, 1);
            server.on(path, vec![witness]);
            if path != "/items/bulk-get" {
                server.on("/items/bulk-get", vec![bulk(&[("pin-000", true)])]);
            }
            assert!(hydrate(&core).is_ok(), "{case}: the witness");
        }
    }

    /// Each is an answer that is JSON and is not what a certified answer
    /// carries, so the copy cannot take it as the server's word.
    #[test]
    fn an_answer_that_is_json_and_does_not_fit_expires_the_copy() {
        let edges_without_cursor = |mut row: Value| {
            row["edges"] = json!({"link": {"data": []}});
            row
        };
        let mut pages = Vec::new();
        for listed in [json!("yes"), json!(1), json!(false), json!(null)] {
            let mut page = page_body();
            page["data"][0]["listed"] = listed;
            pages.push(page);
        }
        let mut page = page_body();
        page.as_object_mut().unwrap().remove("next_cursor");
        pages.push(page);
        let mut page = page_body();
        page["data"][0]["item"] = edges_without_cursor(row_of("row"));
        pages.push(page);

        let mut bulks = Vec::new();
        let mut bulk = bulk_body(&[("pin-000", true)]);
        bulk["listed"] = json!([true, "yes"]);
        bulks.push(bulk);
        let mut bulk = bulk_body(&[("pin-000", true)]);
        bulk["listed"] = json!("yes");
        bulks.push(bulk);
        let mut bulk = bulk_body(&[("pin-000", true)]);
        bulk["data"][0] = edges_without_cursor(bulk["data"][0].clone());
        bulks.push(bulk);

        let cases = pages
            .into_iter()
            .map(|body| ("/items", body))
            .chain(bulks.into_iter().map(|body| ("/items/bulk-get", body)))
            .chain([(
                "/edge-types",
                json!({"data": [{"unexpected": 1}], "next_cursor": null}),
            )]);
        for (path, body) in cases {
            let server = Scripted::start();
            let (core, _) = pinned_copy(&server, 1);
            server.on(
                path,
                vec![scripted::certified(scripted::json(200, &body.to_string()))],
            );
            assert_eq!(
                hydrate(&core).unwrap_err(),
                CoreError::CopyExpired {
                    reason: "reach_invalid".into(),
                    server: None,
                },
                "{path}: {body}"
            );
            assert!(crate::reach::expired(&core.conn().unwrap()).unwrap());
        }
    }

    #[test]
    fn a_hydration_stopped_between_reads_of_pinned_rows_asks_for_no_more() {
        let server = Scripted::start();
        let (core, _) = pinned_copy(&server, 101);
        let before = core.status().unwrap().hydration;
        server.on(
            "/items/bulk-get",
            vec![
                Answer::Slow {
                    after: std::time::Duration::from_millis(400),
                    answer: Box::new(bulk(&[("pin-000", true)])),
                },
                bulk(&[("pin-100", true)]),
            ],
        );
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let hydrating = scope.spawn(|| {
                core.hydrate_until(&["core.note".into()], SliceTier::Library, &[], &stop)
            });
            server.wait_for("/items/bulk-get", 1, std::time::Duration::from_secs(5));
            stop.store(true, Ordering::Relaxed);
            assert!(matches!(
                hydrating.join().unwrap(),
                Err(CoreError::Canceled)
            ));
        });
        assert_eq!(
            server.seen("/items/bulk-get").len(),
            1,
            "a read of pinned rows was sent after the stop"
        );
        // The read before the replacement was cut short, so the copy is as it
        // was and holds none of the rows it had read.
        assert_eq!(core.status().unwrap().hydration, before);
        assert!(core.get("pin-000").unwrap().is_none());
        assert!(core.get("pin-100").unwrap().is_none());
    }

    #[test]
    fn a_refused_listing_carries_the_request_id_the_server_sent() {
        let server = Scripted::start();
        let core = copy(&server);
        server.on(
            "/types",
            vec![scripted::certified(scripted::types(&[("core.note", None)]))],
        );
        server.on(
            "/items",
            vec![scripted::with_request_id(
                scripted::certified(scripted::refusal(403, "type_not_permitted")),
                "req-hydrate-1",
            )],
        );
        let refused = core
            .hydrate_until(
                &["core.note".into()],
                SliceTier::Library,
                &[],
                &AtomicBool::new(false),
            )
            .unwrap_err();
        assert_eq!(
            refused
                .answer()
                .and_then(|answer| answer.request_id)
                .as_deref(),
            Some("req-hydrate-1"),
            "{refused:?}"
        );
    }

    /// A credential that is not a key cannot read its own map, so the device
    /// cannot tell before listing whether it may read a type. The listing's
    /// refusal has to arrive before the copy is cleared, or the old slice,
    /// its declaration and the queue are gone and the copy stays empty.
    #[test]
    fn a_type_a_non_key_credential_may_not_read_is_refused_before_anything_is_cleared() {
        let server = Scripted::start();
        let core = copy(&server);
        server.on(
            "/types",
            vec![scripted::certified(scripted::types(&[
                ("core.note", None),
                ("core.bookmark", None),
            ]))],
        );
        server.on(
            "/keys/current",
            vec![scripted::certified(scripted::refusal(403, "forbidden"))],
        );
        server.on(
            "/items",
            vec![
                scripted::certified(scripted::json(200, r#"{"data":[],"next_cursor":null}"#)),
                scripted::certified(scripted::refusal(403, "type_not_permitted")),
            ],
        );
        core.create_item(&crate::Draft {
            r#type: "core.note".into(),
            properties: serde_json::from_value(serde_json::json!({
                "title": "queued before hydration",
                "body": "keep this save"
            }))
            .unwrap(),
            ..Default::default()
        })
        .unwrap();
        let queue = core.queue().unwrap();
        let before = core.status().unwrap();

        let refused = core
            .hydrate_until(
                &["core.note".into(), "core.bookmark".into()],
                SliceTier::Library,
                &[],
                &AtomicBool::new(false),
            )
            .unwrap_err();
        match refused {
            CoreError::Forbidden {
                code,
                message,
                server,
            } => {
                assert_eq!(code, "type_not_permitted");
                assert!(message.contains("core.bookmark"), "{message}");
                assert!(!message.contains("core.note,"), "{message}");
                assert_eq!(
                    server.as_deref(),
                    Some(&crate::error::ServerAnswer {
                        status: 403,
                        code: Some("type_not_permitted".into()),
                        details: None,
                        request_id: None,
                    }),
                    "the listing's refusal was a server's answer"
                );
            }
            other => panic!("expected the listing's refusal, got {other:?}"),
        }

        assert_eq!(core.queue().unwrap(), queue, "the queue was touched");
        let after = core.status().unwrap();
        assert_eq!(after.slice_types, before.slice_types);
        assert_eq!(after.hydration, before.hydration);
        let conn = core.conn().unwrap();
        assert_eq!(
            store::meta_get(&conn, store::META_HYDRATE_STATE).unwrap(),
            None,
            "the copy was left mid-hydration"
        );
        assert_eq!(
            store::meta_get(&conn, store::META_SLICE_TYPES)
                .unwrap()
                .as_deref(),
            Some("[\"core.note\"]"),
            "the slice declaration was overwritten"
        );
    }

    /// The server serves a named type's readable descendants, so a key that
    /// reads only a type under the one declared is not refused for it.
    #[test]
    fn a_hydration_learns_the_source_its_credential_stamps_a_write_naming_none_with() {
        let server = Scripted::start();
        let core = copy(&server);
        server.on(
            "/types",
            vec![scripted::certified(scripted::types(&[("core.note", None)]))],
        );
        server.on(
            "/keys/current",
            vec![scripted::certified(scripted::json(
                200,
                r#"{"source":"reader","type_permissions":{"core.note":"write"}}"#,
            ))],
        );
        server.on(
            "/items",
            vec![scripted::certified(scripted::json(
                200,
                r#"{"data":[],"next_cursor":null}"#,
            ))],
        );
        // What the scripted stream does after the key is read is not this
        // test's subject.
        let _ = hydrate(&core);
        let credential = store::credential_digest(&core.http().unwrap().authorization());
        assert_eq!(
            store::learned_source(&core.conn().unwrap(), &credential).unwrap(),
            Some(Some("reader".into())),
            "a hydration read the key and did not keep its source, so a fresh copy's first create naming none cannot find the row it holds"
        );
    }

    #[test]
    fn a_key_that_reads_only_a_descendant_of_a_declared_type_hydrates_it() {
        let server = Scripted::start();
        let catalog = || {
            server.on(
                "/types",
                vec![scripted::certified(scripted::types(&[
                    ("core.note", None),
                    ("core.entity", None),
                    ("core.entity.person", Some("core.entity")),
                    ("acme.contact", Some("core.entity")),
                ]))],
            )
        };
        for readable in ["core.entity.person", "acme.contact"] {
            // A copy of its own, since a hydration the scripted stream left
            // unfinished would resume past its listings.
            let core = copy(&server);
            catalog();
            server.on(
                "/keys/current",
                vec![scripted::certified(scripted::json(
                    200,
                    &format!(
                        r#"{{"type_permissions":{{"core.note":"read","{readable}":"read"}}}}"#
                    ),
                ))],
            );
            server.on(
                "/items",
                vec![scripted::certified(scripted::json(
                    200,
                    r#"{"data":[],"next_cursor":null}"#,
                ))],
            );
            let listed = server.seen("/items").len();
            let hydrated = core.hydrate_until(
                &["core.note".into(), "core.entity".into()],
                SliceTier::Library,
                &[],
                &AtomicBool::new(false),
            );
            // Past the refusal: what the scripted stream does after that is
            // not this test's subject, the listing being asked is.
            assert!(
                !matches!(hydrated, Err(CoreError::Forbidden { .. })),
                "{readable}: {hydrated:?}"
            );
            assert!(
                server.seen("/items").len() > listed,
                "{readable}: no page was asked for"
            );
        }

        let core = copy(&server);
        catalog();
        server.on(
            "/keys/current",
            vec![scripted::certified(scripted::json(
                200,
                r#"{"type_permissions":{"core.note":"read"}}"#,
            ))],
        );
        match core.hydrate_until(
            &["core.note".into(), "core.entity".into()],
            SliceTier::Library,
            &[],
            &AtomicBool::new(false),
        ) {
            Err(CoreError::Forbidden {
                code,
                message,
                server,
            }) => {
                assert_eq!(code, "type_not_permitted");
                assert!(message.contains("core.entity"), "{message}");
                assert!(!message.contains("core.note,"), "{message}");
                assert_eq!(server, None, "the key's own map refused, not a server");
            }
            other => panic!("a key reading nothing under the type was not refused: {other:?}"),
        }
    }

    /// A page of the listing holding the notes named, naming the page after
    /// it by `next`.
    fn page(ids: &[&str], next: Option<&str>) -> Answer {
        let data: Vec<Value> = ids
            .iter()
            .map(|id| {
                let payload: Value = serde_json::from_str(&scripted::item_payload(
                    "item.updated",
                    id,
                    "core.note",
                    1,
                ))
                .unwrap();
                json!({"item": payload["item"], "metadata": payload["metadata"], "listed": true})
            })
            .collect();
        let body = json!({"data": data, "next_cursor": next});
        scripted::certified(scripted::json(200, &body.to_string()))
    }

    /// A copy holding `first` with a tag queued on it, hydrating again in a
    /// thread whose second page waits for the signal returned, once the
    /// first page is in the copy.
    fn filling(
        server: &Scripted,
    ) -> (
        std::sync::Arc<Core>,
        std::sync::Arc<AtomicBool>,
        std::thread::JoinHandle<crate::Result<crate::HydrateReport>>,
    ) {
        let core = copy(server);
        {
            let conn = core.conn().unwrap();
            store::replace_catalog(&conn, &marfa_rules::builtin::catalog().unwrap()).unwrap();
            store::put_server_item(
                &conn,
                &store::testing::note("first", "first", "body", "2026-01-01T00:00:00Z"),
                Some(&[]),
                &crate::catalog::load(&conn).unwrap(),
            )
            .unwrap();
        }
        core.add_tag("first", "kept").unwrap();
        let ready = std::sync::Arc::new(AtomicBool::new(false));
        server.on(
            "/items",
            vec![
                page(&["first"], Some("2")),
                Answer::WaitFor {
                    ready: std::sync::Arc::clone(&ready),
                    answer: Box::new(page(&["second", "third"], None)),
                },
            ],
        );
        server.on(
            "/events",
            vec![
                scripted::stream(
                    vec![scripted::copy_marker("stream_cursor", "10")],
                    Then::End,
                ),
                scripted::stream(
                    vec![
                        scripted::copy_marker("stream_cursor", "10"),
                        scripted::copy_marker("stream_live", "10"),
                    ],
                    Then::End,
                ),
            ],
        );
        let hydrating = {
            let core = std::sync::Arc::clone(&core);
            std::thread::spawn(move || hydrate(&core))
        };
        server.wait_for("/items", 2, std::time::Duration::from_secs(10));
        // The second page is asked for while the first is written.
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while core.status().unwrap().items_listed != Some(1) {
            assert!(
                std::time::Instant::now() < until,
                "the first page never reached the copy"
            );
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        (core, ready, hydrating)
    }

    #[test]
    fn a_hydration_asks_for_the_next_page_while_it_writes_the_one_before() {
        let server = Scripted::start();
        let core = copy(&server);
        let ready = std::sync::Arc::new(AtomicBool::new(false));
        server.on(
            "/items",
            vec![
                Answer::WaitFor {
                    ready: std::sync::Arc::clone(&ready),
                    answer: Box::new(page(&["first"], Some("2"))),
                },
                page(&["second"], None),
            ],
        );
        server.on(
            "/events",
            vec![
                scripted::stream(
                    vec![scripted::copy_marker("stream_cursor", "10")],
                    Then::End,
                ),
                scripted::stream(
                    vec![
                        scripted::copy_marker("stream_cursor", "10"),
                        scripted::copy_marker("stream_live", "10"),
                    ],
                    Then::End,
                ),
            ],
        );
        let hydrating = {
            let core = std::sync::Arc::clone(&core);
            std::thread::spawn(move || hydrate(&core))
        };
        server.wait_for("/items", 1, std::time::Duration::from_secs(10));
        // Holding the store keeps the first page from being written.
        let store = core.conn().unwrap();
        ready.store(true, Ordering::SeqCst);
        server.wait_for("/items", 2, std::time::Duration::from_secs(5));
        drop(store);
        assert_eq!(hydrating.join().unwrap().unwrap().items, 2);
    }

    #[test]
    fn a_hydration_stopped_while_it_writes_a_page_ends_without_waiting_on_the_next() {
        let server = Scripted::start();
        let core = copy(&server);
        let ready = std::sync::Arc::new(AtomicBool::new(false));
        server.on(
            "/items",
            vec![
                Answer::WaitFor {
                    ready: std::sync::Arc::clone(&ready),
                    answer: Box::new(page(&["first"], Some("2"))),
                },
                Answer::Stall,
            ],
        );
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let hydrating = {
            let (core, stop) = (std::sync::Arc::clone(&core), std::sync::Arc::clone(&stop));
            std::thread::spawn(move || {
                core.hydrate_until(&["core.note".into()], SliceTier::Library, &[], &stop)
            })
        };
        server.wait_for("/items", 1, std::time::Duration::from_secs(10));
        let store = core.conn().unwrap();
        ready.store(true, Ordering::SeqCst);
        server.wait_for("/items", 2, std::time::Duration::from_secs(5));
        stop.store(true, Ordering::SeqCst);
        drop(store);
        let stopped = std::time::Instant::now();
        assert_eq!(hydrating.join().unwrap(), Err(CoreError::Canceled));
        assert!(
            stopped.elapsed() < std::time::Duration::from_secs(5),
            "the stop waited on the request for the next page"
        );
        assert_eq!(core.status().unwrap().items_listed, Some(1));
    }

    #[test]
    fn a_hydration_stopped_while_it_writes_a_page_asks_for_no_more_edges_of_the_next() {
        let server = Scripted::start();
        let core = copy(&server);
        let ready = std::sync::Arc::new(AtomicBool::new(false));
        let edges_ready = std::sync::Arc::new(AtomicBool::new(false));
        // Each row of the second page holds edges past its block's first page.
        let Answer::Json { body, .. } = page(&["a", "b", "c"], None) else {
            unreachable!()
        };
        let mut overflowing: Value = serde_json::from_str(&body).unwrap();
        for row in overflowing["data"].as_array_mut().unwrap() {
            row["item"]["edges"] = json!({"references": {"data": [], "next_cursor": "more"}});
        }
        server.on(
            "/items",
            vec![
                Answer::WaitFor {
                    ready: std::sync::Arc::clone(&ready),
                    answer: Box::new(page(&["first"], Some("2"))),
                },
                scripted::certified(scripted::json(200, &overflowing.to_string())),
            ],
        );
        let no_more =
            || scripted::certified(scripted::json(200, r#"{"data":[],"next_cursor":null}"#));
        server.on(
            "/items/a/edges",
            vec![Answer::WaitFor {
                ready: std::sync::Arc::clone(&edges_ready),
                answer: Box::new(no_more()),
            }],
        );
        server.on("/items/b/edges", vec![no_more()]);
        server.on("/items/c/edges", vec![no_more()]);
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let hydrating = {
            let (core, stop) = (std::sync::Arc::clone(&core), std::sync::Arc::clone(&stop));
            std::thread::spawn(move || {
                core.hydrate_until(&["core.note".into()], SliceTier::Library, &[], &stop)
            })
        };
        server.wait_for("/items", 1, std::time::Duration::from_secs(10));
        let store = core.conn().unwrap();
        ready.store(true, Ordering::SeqCst);
        server.wait_for("/items/a/edges", 1, std::time::Duration::from_secs(5));
        stop.store(true, Ordering::SeqCst);
        drop(store);
        assert_eq!(hydrating.join().unwrap(), Err(CoreError::Canceled));
        edges_ready.store(true, Ordering::SeqCst);
        // The first row's edges were asked for while the hydration ran; the
        // second's would follow at once if the read ahead carried on.
        let until = std::time::Instant::now() + std::time::Duration::from_millis(500);
        while std::time::Instant::now() < until {
            assert!(
                server.seen("/items/b/edges").is_empty(),
                "the page read ahead kept asking for edges after the hydration stopped"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(server.seen("/items/c/edges").is_empty());
    }

    #[test]
    fn a_copy_filling_up_answers_what_it_holds_and_says_it_is_partial() {
        let server = Scripted::start();
        server.on(
            "/items/stats",
            vec![scripted::json(200, r#"{"core.note":3}"#)],
        );
        let (core, ready, hydrating) = filling(&server);

        let listed = core
            .list(&crate::ListFilters::default(), crate::Sort::default())
            .unwrap();
        assert_eq!(listed.completeness, crate::Completeness::Partial);
        assert_eq!(
            listed
                .rows
                .iter()
                .map(|item| item.id.as_str())
                .collect::<Vec<_>>(),
            vec!["first"]
        );
        let found = core
            .search("first", &crate::SearchFilters::default(), 10)
            .unwrap();
        assert_eq!(found.completeness, crate::Completeness::Partial);
        assert_eq!(found.rows.len(), 1);
        let held = core.get("first").unwrap().unwrap();
        assert_eq!(
            held.tags,
            vec!["kept".to_string()],
            "a row taken while the copy fills did not show the tag waiting on it"
        );
        assert_eq!(
            core.get("second"),
            Err(CoreError::HydrationIncomplete),
            "a row not given yet was answered as absent"
        );
        let status = core.status().unwrap();
        assert_eq!(status.items, 1);
        assert_eq!(status.items_listed, Some(1));
        assert_eq!(status.items_expected, Some(3));

        ready.store(true, Ordering::SeqCst);
        assert_eq!(hydrating.join().unwrap().unwrap().items, 3);

        let listed = core
            .list(&crate::ListFilters::default(), crate::Sort::default())
            .unwrap();
        assert_eq!(listed.completeness, crate::Completeness::Complete);
        assert_eq!(listed.rows.len(), 3);
        assert_eq!(
            core.get("first").unwrap().unwrap().tags,
            vec!["kept".to_string()],
            "the queue laid over the row more than once"
        );
        // The witness for the refusal above: a whole copy answers a row it
        // does not hold as absent.
        assert_eq!(core.get("fourth"), Ok(None));
        assert_eq!(core.status().unwrap().items_expected, None);
    }

    /// The queue is laid over the copy before the walk of pins, so a pinned
    /// create the server committed, whose answer never came back, is held as
    /// its queued placeholder when the walk asks which pins it holds.
    #[test]
    fn a_pinned_create_whose_answer_was_lost_is_read_from_the_server() {
        let server = Scripted::start();
        let (core, _) = pinned_copy(&server, 0);
        let queued = core
            .create_item(&crate::Draft {
                r#type: "core.note".into(),
                properties: serde_json::from_value(json!({"title": "sent", "body": "kept"}))
                    .unwrap(),
                ..Default::default()
            })
            .unwrap();
        let id = queued.item_id.unwrap();
        store::pin(&core.conn().unwrap(), &id).unwrap();
        let committed: Value =
            serde_json::from_str(&scripted::item_payload("item.updated", &id, "core.note", 2))
                .unwrap();
        let body = json!({
            "data": [committed["item"]],
            "metadata": [{"item_id": id, "tags": [], "extensions": {}}],
            "listed": [false],
        });
        server.on(
            "/items/bulk-get",
            vec![scripted::certified(scripted::json(200, &body.to_string()))],
        );

        hydrate(&core).unwrap();

        // The read before the copy is replaced answered it, so the walk of
        // pins does not read it again.
        assert_eq!(
            server.seen("/items/bulk-get").len(),
            1,
            "the pinned create was not read"
        );
        assert_eq!(core.get(&id).unwrap().unwrap().version, 2);
    }

    #[test]
    fn a_copy_filling_up_reports_the_rows_its_listings_brought_apart_from_pins_and_the_queue() {
        let server = Scripted::start();
        let core = copy(&server);
        store::replace_catalog(
            &core.conn().unwrap(),
            &marfa_rules::builtin::catalog().unwrap(),
        )
        .unwrap();
        core.create_item(&crate::Draft {
            r#type: "core.note".into(),
            properties: serde_json::from_value(json!({"title": "waiting", "body": "unsent"}))
                .unwrap(),
            ..Default::default()
        })
        .unwrap();
        store::pin(&core.conn().unwrap(), "pinned").unwrap();
        server.on(
            "/items/stats",
            vec![scripted::json(200, r#"{"core.note":2}"#)],
        );
        server.on("/items", vec![page(&["first", "second"], None)]);
        server.on("/items/bulk-get", vec![bulk(&[("pinned", false)])]);
        let ready = std::sync::Arc::new(AtomicBool::new(false));
        server.on(
            "/events",
            vec![
                scripted::stream(
                    vec![scripted::copy_marker("stream_cursor", "10")],
                    Then::End,
                ),
                Answer::WaitFor {
                    ready: std::sync::Arc::clone(&ready),
                    answer: Box::new(scripted::stream(
                        vec![
                            scripted::copy_marker("stream_cursor", "10"),
                            scripted::copy_marker("stream_live", "10"),
                        ],
                        Then::End,
                    )),
                },
            ],
        );
        let hydrating = {
            let core = std::sync::Arc::clone(&core);
            std::thread::spawn(move || hydrate(&core))
        };
        server.wait_for("/events", 2, std::time::Duration::from_secs(10));

        let status = core.status().unwrap();
        assert_eq!(status.hydration, Hydration::InProgress);
        // The witness: `items` counts the pin and the waiting create, so set
        // against the server's count it passes the whole.
        assert_eq!(status.items, 4);
        assert_eq!(
            (status.items_listed, status.items_expected),
            (Some(2), Some(2)),
            "the rows the listings brought counted a pin or a waiting create"
        );

        ready.store(true, Ordering::SeqCst);
        hydrating.join().unwrap().unwrap();
        let status = core.status().unwrap();
        assert_eq!((status.items_listed, status.items_expected), (None, None));
    }

    #[test]
    fn a_copy_filling_up_reports_no_expected_count_where_the_server_gave_none() {
        let server = Scripted::start();
        let (core, ready, hydrating) = filling(&server);
        let status = core.status().unwrap();
        assert_eq!(status.hydration, crate::Hydration::InProgress);
        assert_eq!(status.items_expected, None);
        ready.store(true, Ordering::SeqCst);
        assert!(hydrating.join().unwrap().is_ok());
    }

    /// A page of the listing holding rows of the types named, each an id and
    /// a type.
    fn page_of(rows: &[(&str, &str)]) -> Answer {
        page_then(rows, None)
    }

    fn page_then(rows: &[(&str, &str)], next: Option<&str>) -> Answer {
        let data: Vec<Value> = rows
            .iter()
            .map(|(id, row_type)| {
                let payload: Value =
                    serde_json::from_str(&scripted::item_payload("item.updated", id, row_type, 1))
                        .unwrap();
                json!({"item": payload["item"], "metadata": payload["metadata"], "listed": true})
            })
            .collect();
        let body = json!({"data": data, "next_cursor": next});
        scripted::certified(scripted::json(200, &body.to_string()))
    }

    fn at_head(server: &Scripted) {
        server.on(
            "/events",
            vec![
                scripted::stream(
                    vec![scripted::copy_marker("stream_cursor", "10")],
                    Then::End,
                ),
                scripted::stream(
                    vec![
                        scripted::copy_marker("stream_cursor", "10"),
                        scripted::copy_marker("stream_live", "10"),
                    ],
                    Then::End,
                ),
            ],
        );
    }

    fn hydrate_every_type(core: &Core) -> crate::Result<crate::HydrateReport> {
        core.hydrate_until(
            &["*".into()],
            SliceTier::Library,
            &[],
            &AtomicBool::new(false),
        )
    }

    #[test]
    fn a_slice_of_every_type_reads_the_listing_naming_no_type_and_holds_every_type_but_system() {
        let server = Scripted::start();
        let core = copy(&server);
        server.on(
            "/types",
            vec![scripted::certified(scripted::types(&[
                ("core.note", None),
                ("acme.thing", None),
                ("system.connection", None),
            ]))],
        );
        server.on(
            "/items",
            vec![page_of(&[("a", "core.note"), ("b", "acme.thing")])],
        );
        at_head(&server);

        let report = hydrate_every_type(&core).unwrap();

        assert_eq!(report.items, 2);
        assert_eq!(report.types, vec!["*".to_string()]);
        let listings = server.seen("/items");
        assert_eq!(listings.len(), 1);
        assert!(
            !listings[0].query.contains("type="),
            "a slice of every type named a type: {}",
            listings[0].query
        );
        assert_eq!(core.status().unwrap().slice_types, vec!["*".to_string()]);
        assert!(core.get("b").unwrap().is_some());
    }

    #[test]
    fn a_slice_of_every_type_refuses_the_star_beside_another_type_before_any_request() {
        for types in [
            vec!["*", "core.note"],
            vec!["core.note", "*"],
            vec!["*", "acme.*"],
        ] {
            let server = Scripted::start();
            let core = copy(&server);
            let before = server.asked();
            let refused = core
                .hydrate_until(
                    &types
                        .iter()
                        .map(|name| name.to_string())
                        .collect::<Vec<_>>(),
                    SliceTier::Library,
                    &[],
                    &AtomicBool::new(false),
                )
                .unwrap_err();
            assert!(
                matches!(refused, CoreError::Invalid(_)),
                "{types:?}: {refused:?}"
            );
            assert_eq!(server.asked(), before, "{types:?} reached the server");
        }
        // The witnesses: the star alone, repeated, is one declaration, and
        // an empty list is still refused.
        let server = Scripted::start();
        let core = copy(&server);
        server.on("/items", vec![page_of(&[])]);
        at_head(&server);
        assert!(
            core.hydrate_until(
                &["*".into(), " * ".into()],
                SliceTier::Library,
                &[],
                &AtomicBool::new(false),
            )
            .is_ok()
        );
        assert!(matches!(
            core.hydrate_until(&[], SliceTier::Library, &[], &AtomicBool::new(false)),
            Err(CoreError::Invalid(_))
        ));
    }

    #[test]
    fn a_slice_of_every_type_takes_a_named_app_type_beside_it_and_refuses_a_visible_one() {
        let server = Scripted::start();
        let core = copy(&server);
        server.on(
            "/types",
            vec![scripted::certified(scripted::types(&[
                ("core.note", None),
                ("app.acme.setting", None),
            ]))],
        );
        server.on(
            "/keys/current",
            vec![scripted::certified(scripted::refusal(403, "forbidden"))],
        );
        server.on(
            "/items",
            vec![
                page_of(&[]),
                page_of(&[("a", "core.note")]),
                page_of(&[("s", "app.acme.setting")]),
            ],
        );
        at_head(&server);
        let beside: Vec<String> = ["*", "app.acme.setting"].map(String::from).to_vec();

        core.hydrate_until(&beside, SliceTier::Library, &[], &AtomicBool::new(false))
            .unwrap();

        assert!(core.get("a").unwrap().is_some());
        assert!(
            core.get("s").unwrap().is_some(),
            "an app type named beside the star was left out"
        );
        let visible: Vec<String> = ["*", "core.note"].map(String::from).to_vec();
        assert!(
            core.hydrate_until(&visible, SliceTier::Library, &[], &AtomicBool::new(false))
                .is_err()
        );
    }

    #[test]
    fn a_slice_of_every_type_takes_named_system_types_beside_it() {
        for types in [vec!["*", "system.folder"], vec!["system.folder", " * "]] {
            let server = Scripted::start();
            let core = copy(&server);
            server.on(
                "/types",
                vec![scripted::certified(scripted::types(&[
                    ("core.note", None),
                    ("system.folder", None),
                ]))],
            );
            server.on(
                "/keys/current",
                vec![scripted::certified(scripted::refusal(403, "forbidden"))],
            );
            // The first answer is the probe of the named type.
            server.on(
                "/items",
                vec![
                    page_of(&[]),
                    page_of(&[("a", "core.note")]),
                    page_of(&[("f", "system.folder")]),
                ],
            );
            at_head(&server);
            let types: Vec<String> = types.iter().map(|name| name.to_string()).collect();

            let report = core
                .hydrate_until(&types, SliceTier::Library, &[], &AtomicBool::new(false))
                .unwrap();

            assert_eq!(report.items, 2, "{types:?}");
            assert!(core.get("a").unwrap().is_some(), "{types:?}");
            assert!(
                core.get("f").unwrap().is_some(),
                "{types:?}: a system type named beside the star was left out"
            );
        }
    }

    #[test]
    fn a_slice_of_every_type_expects_every_type_but_system_and_leaves_the_count_out_where_none_came()
     {
        let server = Scripted::start();
        server.on(
            "/items/stats",
            vec![scripted::json(
                200,
                r#"{"core.note":2,"acme.thing":3,"system.connection":7}"#,
            )],
        );
        server.on("/items", vec![page_of(&[("a", "core.note")])]);
        let core = copy(&server);
        let ready = std::sync::Arc::new(AtomicBool::new(false));
        server.on(
            "/events",
            vec![
                scripted::stream(
                    vec![scripted::copy_marker("stream_cursor", "10")],
                    Then::End,
                ),
                Answer::WaitFor {
                    ready: std::sync::Arc::clone(&ready),
                    answer: Box::new(scripted::stream(
                        vec![
                            scripted::copy_marker("stream_cursor", "10"),
                            scripted::copy_marker("stream_live", "10"),
                        ],
                        Then::End,
                    )),
                },
            ],
        );
        let hydrating = {
            let core = std::sync::Arc::clone(&core);
            std::thread::spawn(move || hydrate_every_type(&core))
        };
        server.wait_for("/events", 2, std::time::Duration::from_secs(10));
        let status = core.status().unwrap();
        assert_eq!(
            status.items_expected,
            Some(5),
            "the count of a slice of every type took a system type, or left a type out"
        );
        let asked = server.seen("/items/stats");
        assert!(
            !asked[0].query.contains("include=hidden"),
            "{}",
            asked[0].query
        );
        ready.store(true, Ordering::SeqCst);
        hydrating.join().unwrap().unwrap();

        // The count is left out, not zero, where the server gives none.
        let server = Scripted::start();
        server.on("/items/stats", vec![scripted::refusal(500, "internal")]);
        server.on("/items", vec![page_of(&[("a", "core.note")])]);
        let core = copy(&server);
        let ready = std::sync::Arc::new(AtomicBool::new(false));
        server.on(
            "/events",
            vec![
                scripted::stream(
                    vec![scripted::copy_marker("stream_cursor", "10")],
                    Then::End,
                ),
                Answer::WaitFor {
                    ready: std::sync::Arc::clone(&ready),
                    answer: Box::new(scripted::stream(
                        vec![
                            scripted::copy_marker("stream_cursor", "10"),
                            scripted::copy_marker("stream_live", "10"),
                        ],
                        Then::End,
                    )),
                },
            ],
        );
        let hydrating = {
            let core = std::sync::Arc::clone(&core);
            std::thread::spawn(move || hydrate_every_type(&core))
        };
        server.wait_for("/events", 2, std::time::Duration::from_secs(10));
        assert_eq!(core.status().unwrap().items_expected, None);
        ready.store(true, Ordering::SeqCst);
        hydrating.join().unwrap().unwrap();
    }

    #[test]
    fn a_slice_of_every_type_stopped_part_way_resumes_naming_no_type() {
        let server = Scripted::start();
        let core = copy(&server);
        server.on(
            "/items",
            vec![
                Answer::Slow {
                    after: std::time::Duration::from_millis(300),
                    answer: Box::new(page_then(&[("a", "core.note")], Some("after-a"))),
                },
                page_of(&[("b", "acme.thing")]),
            ],
        );
        at_head(&server);
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let hydrating =
                scope.spawn(|| core.hydrate_until(&["*".into()], SliceTier::Library, &[], &stop));
            server.wait_for("/items", 1, std::time::Duration::from_secs(5));
            stop.store(true, Ordering::Relaxed);
            let _ = hydrating.join().unwrap();
        });
        assert_eq!(core.status().unwrap().hydration, Hydration::InProgress);

        let report = hydrate_every_type(&core).unwrap();
        assert!(report.resumed, "the second run did not resume the first");
        assert_eq!(report.restarted, None);
        assert_eq!([report.items, report.pages, report.pages_total], [2, 1, 2]);
        assert_eq!(core.status().unwrap().hydration, Hydration::Complete);
        let seen = server.seen("/items");
        assert_eq!(seen.len(), 2, "the resumed run read a page it held");
        assert!(seen[1].query.contains("after-a"), "{}", seen[1].query);
        assert!(
            server
                .seen("/items")
                .iter()
                .all(|seen| !seen.query.contains("type=")),
            "a run named a type"
        );
    }

    /// A hydrated copy with no pins, over a server that answers bulk reads.
    fn hydrated_copy(server: &Scripted) -> std::sync::Arc<Core> {
        let (core, _) = pinned_copy(server, 0);
        hydrate(&core).unwrap();
        server.on("/items", Vec::new());
        core
    }

    fn ids(range: std::ops::Range<usize>) -> Vec<String> {
        range.map(|at| format!("end-{at:03}")).collect()
    }

    fn bulk_of(ids: &[String]) -> Answer {
        let rows: Vec<(&str, bool)> = ids.iter().map(|id| (id.as_str(), true)).collect();
        bulk(&rows)
    }

    #[test]
    fn a_finished_hydration_has_nothing_to_ask_of_read_only() {
        let server = Scripted::start();
        let (core, _) = pinned_copy(&server, 0);
        let every = std::time::Duration::from_secs(60);
        store::meta_delete(&core.conn().unwrap(), store::META_READ_ONLY_READ).unwrap();
        assert!(store::read_only_owed(&core.conn().unwrap(), every).unwrap());

        hydrate(&core).unwrap();

        assert!(!store::read_only_owed(&core.conn().unwrap(), every).unwrap());
    }

    #[test]
    fn pinning_many_rows_reads_a_hundred_to_a_request() {
        let server = Scripted::start();
        let core = hydrated_copy(&server);
        let wanted = ids(0..250);
        server.on(
            "/items/bulk-get",
            wanted.chunks(100).map(bulk_of).collect::<Vec<_>>(),
        );

        let answered = core.pin_many(&wanted);

        let sizes: Vec<usize> = server
            .seen("/items/bulk-get")
            .iter()
            .map(|seen| {
                serde_json::from_slice::<Value>(&seen.body).unwrap()["ids"]
                    .as_array()
                    .unwrap()
                    .len()
            })
            .collect();
        assert_eq!(sizes, [100, 100, 50]);
        assert_eq!(answered.len(), 250);
        assert!(answered.iter().all(|(_, held)| matches!(held, Ok(true))));
        let conn = core.conn().unwrap();
        assert_eq!(store::pins(&conn).unwrap(), wanted);
        assert!(wanted.iter().all(|id| store::item_held(&conn, id).unwrap()));
    }

    #[test]
    fn pinning_a_page_with_rows_that_are_gone_or_refused_pins_only_the_rest() {
        let server = Scripted::start();
        let core = hydrated_copy(&server);
        // `gone` and `refused` are left out of the answer.
        server.on("/items/bulk-get", vec![bulk(&[("fresh", true)])]);

        let wanted: Vec<String> = ["gone", "refused", "fresh"].map(String::from).into();
        let answered: Vec<(String, bool)> = core
            .pin_many(&wanted)
            .into_iter()
            .map(|(id, held)| (id, held.unwrap()))
            .collect();

        assert_eq!(
            answered,
            [
                ("gone".to_string(), false),
                ("refused".to_string(), false),
                ("fresh".to_string(), true),
            ]
        );
        let conn = core.conn().unwrap();
        assert_eq!(store::pins(&conn).unwrap(), ["fresh"]);
        assert!(!store::item_held(&conn, "gone").unwrap());
        assert!(!store::item_held(&conn, "refused").unwrap());
        assert!(!store::pinned(&conn, "gone").unwrap());
    }

    #[test]
    fn a_page_that_ends_the_pass_leaves_the_later_pages_unread() {
        let server = Scripted::start();
        let core = hydrated_copy(&server);
        let wanted = ids(0..250);
        server.on(
            "/items/bulk-get",
            vec![
                bulk_of(&wanted[..100]),
                scripted::refusal(429, "rate_limited"),
                bulk_of(&wanted[200..]),
            ],
        );

        let answered = core.pin_many(&wanted);

        assert_eq!(
            server.seen("/items/bulk-get").len(),
            2,
            "a page was read after it"
        );
        assert_eq!(answered.len(), 250);
        assert!(
            answered[..100]
                .iter()
                .all(|(_, held)| matches!(held, Ok(true)))
        );
        assert!(answered[100..].iter().all(|(_, held)| held.is_err()));
        let conn = core.conn().unwrap();
        assert_eq!(store::pins(&conn).unwrap(), wanted[..100].to_vec());
    }

    #[test]
    fn a_page_the_server_fails_with_a_5xx_fails_only_its_own_rows() {
        let server = Scripted::start();
        let core = hydrated_copy(&server);
        let wanted = ids(0..250);
        server.on(
            "/items/bulk-get",
            vec![
                bulk_of(&wanted[..100]),
                scripted::refusal(503, "unavailable"),
                bulk_of(&wanted[200..]),
            ],
        );

        let answered = core.pin_many(&wanted);

        assert_eq!(server.seen("/items/bulk-get").len(), 3);
        assert!(
            answered[..100]
                .iter()
                .all(|(_, held)| matches!(held, Ok(true)))
        );
        assert!(answered[100..200].iter().all(|(_, held)| held.is_err()));
        assert!(
            answered[200..]
                .iter()
                .all(|(_, held)| matches!(held, Ok(true)))
        );
    }

    #[test]
    fn only_a_failure_that_reaches_every_page_ends_the_pass() {
        let ends = |error: CoreError| crate::pin_pass_ends(&error);
        assert!(ends(CoreError::Canceled));
        assert!(ends(CoreError::NoServer));
        assert!(ends(CoreError::Network("offline".into())));
        assert!(ends(CoreError::RateLimited {
            code: "rate_limited".into(),
            message: String::new(),
            retry_after_seconds: None,
            details: None,
            request_id: None,
        }));
        assert!(!ends(CoreError::Server {
            status: 503,
            code: "unavailable".into(),
            message: String::new(),
            details: None,
            request_id: None,
        }));
        assert!(!ends(CoreError::Invalid("bad".into())));
    }

    #[test]
    fn a_pin_page_whose_pins_cannot_all_be_taken_leaves_none() {
        let server = Scripted::start();
        let core = hydrated_copy(&server);
        {
            let conn = core.conn().unwrap();
            conn.execute_batch(
                "CREATE TRIGGER refuse_third BEFORE INSERT ON pins WHEN NEW.item_id = 'end-002'
                 BEGIN SELECT RAISE(ABORT, 'refused'); END",
            )
            .unwrap();
        }
        let wanted = ids(0..3);

        let answered = core.pin_many(&wanted);

        assert!(answered.iter().all(|(_, held)| held.is_err()));
        assert!(store::pins(&core.conn().unwrap()).unwrap().is_empty());
    }

    #[test]
    fn a_failed_unpin_leaves_no_later_pin_and_the_reads_own_error_wins() {
        let server = Scripted::start();
        let core = hydrated_copy(&server);
        {
            let conn = core.conn().unwrap();
            conn.execute_batch(
                "CREATE TRIGGER keep_first BEFORE DELETE ON pins WHEN OLD.item_id = 'end-000'
                 BEGIN SELECT RAISE(ABORT, 'refused'); END",
            )
            .unwrap();
        }
        server.on(
            "/items/bulk-get",
            vec![scripted::refusal(400, "invalid_request")],
        );
        let wanted = ids(0..3);

        let answered = core.pin_many(&wanted);

        assert!(
            answered
                .iter()
                .all(|(_, held)| matches!(held, Err(CoreError::Validation { .. })))
        );
        assert_eq!(store::pins(&core.conn().unwrap()).unwrap(), ["end-000"]);
    }

    #[test]
    fn a_page_that_fails_leaves_its_rows_unpinned_and_the_others_pinned() {
        let server = Scripted::start();
        let core = hydrated_copy(&server);
        let wanted = ids(0..250);
        server.on(
            "/items/bulk-get",
            vec![
                bulk_of(&wanted[..100]),
                scripted::refusal(400, "invalid_request"),
                bulk_of(&wanted[200..]),
            ],
        );

        let answered = core.pin_many(&wanted);

        let failed: Vec<&str> = answered
            .iter()
            .filter(|(_, held)| held.is_err())
            .map(|(id, _)| id.as_str())
            .collect();
        assert_eq!(
            failed,
            wanted[100..200]
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
        );
        assert_eq!(server.seen("/items/bulk-get").len(), 3);
        let conn = core.conn().unwrap();
        let mut held: Vec<String> = wanted[..100].to_vec();
        held.extend_from_slice(&wanted[200..]);
        assert_eq!(store::pins(&conn).unwrap(), held);
        assert!(
            wanted[100..200]
                .iter()
                .all(|id| !store::item_held(&conn, id).unwrap())
        );
    }

    #[test]
    fn a_stored_declaration_naming_provenance_is_reported_refused_and_never_sent() {
        let server = Scripted::start();
        let core = copy(&server);
        let kept = json!({
            "id": "app.recipe.stored", "fields": {},
            "provenance": { "origin": "plugin", "plugin": { "name": "tickets", "version": "1" } }
        });
        let control = json!({ "id": "app.recipe.control", "fields": {} });
        {
            let conn = core.conn().unwrap();
            for definition in [&kept, &control] {
                store::declare_type(
                    &conn,
                    definition["id"].as_str().unwrap(),
                    &definition.to_string(),
                )
                .unwrap();
            }
        }
        // One hydration, with a registration answered for each type it sends.
        let hydrated = |registrations: usize| {
            let mut answers = vec![scripted::certified(scripted::types(&[("core.note", None)]))];
            answers.extend(
                (0..registrations)
                    .map(|_| scripted::certified(scripted::json(201, r#"{"type":{}}"#))),
            );
            answers.push(scripted::certified(scripted::types(&[("core.note", None)])));
            server.on("/types", answers);
            server.on("/items", vec![page_of(&[])]);
            at_head(&server);
            hydrate(&core).unwrap()
        };
        let sent = |naming: &str| {
            server
                .seen("/types")
                .into_iter()
                .filter(|seen| seen.method != "GET")
                .filter(|seen| String::from_utf8_lossy(&seen.body).contains(naming))
                .count()
        };

        let first = hydrated(1);

        // The control shows a registration was possible and was made.
        assert_eq!(first.registered_types, ["app.recipe.control"]);
        let refused: Vec<_> = first
            .unregistered_types
            .iter()
            .map(|refused| (refused.id.as_str(), refused.code.as_str()))
            .collect();
        assert_eq!(refused, [("app.recipe.stored", "invalid")]);
        assert!(
            first.unregistered_types[0].message.contains("provenance"),
            "the refusal did not name the key: {}",
            first.unregistered_types[0].message
        );
        assert_eq!(sent("app.recipe.control"), 1);
        assert_eq!(sent("app.recipe.stored"), 0);
        assert!(
            server
                .paths()
                .iter()
                .all(|path| !path.contains("app.recipe.stored")),
            "the stored type was asked about"
        );
        assert_eq!(
            core.declared_types().unwrap().len(),
            2,
            "the refused declaration was left in the store as the app made it"
        );

        let second = hydrated(1);

        assert_eq!(second.unregistered_types.len(), 1);
        assert_eq!(second.unregistered_types[0].id, "app.recipe.stored");
        assert_eq!(sent("app.recipe.stored"), 0);

        // The app declares the type again without the key.
        core.declare_types(&[
            json!({ "id": "app.recipe.stored", "fields": {} }),
            control.clone(),
        ])
        .unwrap();

        let third = hydrated(2);

        assert_eq!(
            third.registered_types,
            ["app.recipe.control", "app.recipe.stored"]
        );
        assert!(third.unregistered_types.is_empty());
        assert_eq!(sent("app.recipe.stored"), 1);
    }
}
