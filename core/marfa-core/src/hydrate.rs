mod check;
mod declare;
mod events;
mod listings;
mod pins;
mod queue;
mod reached;
mod replay;
mod rows;
mod start;

#[cfg(test)]
mod answers_tests;
#[cfg(test)]
mod check_tests;
#[cfg(test)]
mod declare_tests;
#[cfg(test)]
mod early_pins_tests;
#[cfg(test)]
mod every_type_tests;
#[cfg(test)]
mod filling_tests;
#[cfg(test)]
mod pin_many_tests;
#[cfg(test)]
mod test_support;

use std::collections::HashSet;
use std::sync::atomic::AtomicBool;

use crate::error::CoreError;
use crate::http::{Http, ItemsQuery};
use crate::model::{HydrateReport, HydrateRestart, SliceTier};
use crate::slice::SliceQuery;
use crate::store;
use crate::wire::WireEdge;
use crate::{Core, Result};

use check::{
    declared_edge_types, declared_query, declared_types, refuse_unheld, refuse_unlisted_query,
    refuse_unreadable,
};
use declare::declare_on_instance;
use events::{confirmed_as, read_head};
use listings::{counted, expected, listed_tier, listing_of, listings};
use pins::{read_pins, take_pins};
pub(crate) use queue::lay_queue_over;
pub(crate) use reached::listing;
use reached::{Phase, Reached};
use replay::Shown;
pub(crate) use rows::{
    drawn_edges, fetch_overflow, hold_row, read_binned_with_edges, read_with_edges,
    read_with_edges_answered, walk_listing,
};
use rows::{walk, with_overflow};
pub(crate) use start::NOT_STALE;
use start::{
    Built, LogSince, Start, checks_another_reach, expire_if_built_elsewhere, not_in_place,
    position_checked, readable_now, refill_compared, start_compared,
};

/// Whether a hydration may clear the copy to fill it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Fill {
    Any,
    /// Refused where a stale copy cannot be filled in place (`device/refill-in-place-only`).
    InPlaceOnly,
    /// `InPlaceOnly` for a current copy too (`device/refill-current`).
    Again,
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

pub(crate) fn refill(core: &Core, http: &Http, stop: &AtomicBool) -> Result<HydrateReport> {
    let (types, tier, edge_types, query) = {
        let mut conn = core.conn()?;
        if !store::refilling(&conn)? {
            crate::catch_up::refuse_unless_current(&mut conn)?;
        }
        let (types, tier) = store::slice(&conn)?.ok_or_else(crate::reach::invalid)?;
        let edge_types = store::whole_edge_types(&conn)?;
        (types, tier, edge_types, store::slice_query(&conn)?)
    };
    hydrate(
        core,
        http,
        &types,
        tier,
        &edge_types,
        query.as_ref(),
        Fill::Again,
        stop,
    )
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
        let before = {
            let conn = core.conn()?;
            // `device/refill-current-unstarted`
            match fill == Fill::Again && store::hydrated(&conn)? {
                true => None,
                false => Some(crate::reach::Before::capture(&conn)?),
            }
        };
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
        .map_err(|error| match &before {
            Some(before) => before.failed(core, error).unwrap_or_else(|error| error),
            None => error,
        })? {
            Attempt::Done(report) => return Ok(*report),
            // Not through `failed`, which would end the stale copy this
            // refusal keeps.
            Attempt::NotInPlace(reason) => {
                return Err(CoreError::CopyExpired {
                    reason: reason.into(),
                    server: None,
                });
            }
            // A restart never resumes, so this goes round again only for a reach that changed again.
            Attempt::Again(reason) => restart = Some(reason),
        }
    }
}

enum Attempt {
    Done(Box<HydrateReport>),
    Again(HydrateRestart),
    NotInPlace(&'static str),
}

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
    let mut asked = store::now_millis();
    let events::Head {
        mut instance,
        mut cursor,
        mut fence,
        fingerprint: mut head_fingerprint,
    } = read_head(http, stop)?;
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
            fill,
        )
    };
    // Before `expire_if_built_elsewhere`, which ends a stale copy built under another instance or reach.
    if let Some(reason) = refusal(&instance, &cursor, &fence)? {
        return Ok(Attempt::NotInPlace(reason));
    }
    let mut ended = expire_if_built_elsewhere(core, &instance, &fence)?;
    let mut under_reach = confirmed.for_reach(&fence).naming(&instance);
    crate::catch_up::refuse_if_stopped(stop)?;
    let mut catalog_rows = under_reach.catalog()?;
    let declared = match fill {
        // `device/refill-registers-nothing`: a registration changes the reach the copy was built under.
        Fill::Again => declare::Declared::default(),
        _ => declare_on_instance(core, &under_reach, &catalog_rows, stop)?,
    };
    if declared.changed {
        asked = store::now_millis();
        // A registration or replacement changes the reach, so the head and catalog read before it are stale.
        events::Head {
            instance,
            cursor,
            fence,
            fingerprint: head_fingerprint,
        } = read_head(&confirmed, stop)?;
        if let Some(reason) = refusal(&instance, &cursor, &fence)? {
            return Ok(Attempt::NotInPlace(reason));
        }
        ended = ended.or(expire_if_built_elsewhere(core, &instance, &fence)?);
        confirmed = confirmed_as(http, &instance)?;
        under_reach = confirmed.for_reach(&fence).naming(&instance);
        catalog_rows = under_reach.catalog()?;
    }
    let plain = &confirmed;
    let http = &under_reach;
    refuse_unheld(&catalog_rows, types, edge_types)?;
    let generation = crate::reach::generation(&*core.conn()?)?;
    let checked = position_checked(core, http, &instance, &fence, &cursor, stop)?;
    if checked.went == Some(HydrateRestart::ReachChanged) {
        return Ok(Attempt::Again(HydrateRestart::ReachChanged));
    }
    let built = Built {
        instance: &instance,
        cursor: &cursor,
        fence: &fence,
        types,
        tier,
        edge_types,
        query,
    };
    let restart = checked.went.or(restart).or(ended);
    let mut log = LogSince {
        proven: checked.proven,
        aged: false,
        shown: (checked.replayed && !store::restored::in_folder(&*core.conn()?)?)
            .then(Shown::default),
        whole: checked.proven,
    };
    let refused = match restart {
        Some(_) => None,
        None => refill_compared(core, http, &cursor, &mut log, stop)?,
    };
    let start = match refused {
        Some(start) => start,
        None => start_compared(
            core,
            http,
            restart,
            &built,
            &listings,
            &catalog_rows,
            &mut log,
            stop,
        )?,
    };
    if fill != Fill::Any
        && let Start::Fresh(Some(HydrateRestart::HeadPastLog)) = start
    {
        return Ok(Attempt::NotInPlace(HydrateRestart::HeadPastLog.as_str()));
    }
    let (reached, restarted) = match start {
        Start::Reread(reason) => return Ok(Attempt::Again(reason)),
        Start::Resume(reached) => (Some(reached), None),
        Start::Fresh(reason) => (None, reason),
    };
    // `items/source-own`: the key it reads names the source a keyless create is stamped with.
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
        store::forget_log_position(&tx)?;
        tx.commit()?;
    }
    let resumed = reached.is_some();
    let reached = match reached {
        Some(reached) => reached,
        None => {
            let counts = counted(plain, types, tier, query);
            let pinned = read_pins(core, http, stop)?;
            let asks = {
                let conn = core.conn()?;
                restarted != Some(HydrateRestart::HeadPastLog)
                    && (checked.proven || !store::restored::in_folder(&conn)?)
                    && checks_another_reach(&conn, &instance, &fence)?
            };
            let other_reach = if asks {
                Some(readable_now(core, http)?)
            } else {
                None
            };
            let purged = match log.proven && store::restored::in_folder(&*core.conn()?)? {
                true => replay::purged_since(core, http, &cursor, stop)?,
                false => None,
            };
            crate::catch_up::refuse_if_stopped(stop)?;
            let mut conn = core.conn()?;
            let tx = conn.transaction()?;
            let not_in_place = match restarted {
                Some(HydrateRestart::HeadPastLog) => Some(HydrateRestart::HeadPastLog.as_str()),
                _ => not_in_place(&tx, &built, fill)?,
            };
            if fill != Fill::Any
                && let Some(reason) = not_in_place
            {
                return Ok(Attempt::NotInPlace(reason));
            }
            let in_place = not_in_place.is_none();
            let moved = store::meta_get(&tx, store::META_INSTANCE_ID)?
                .is_some_and(|built| !built.is_empty() && built != instance);
            if !moved
                && not_in_place == Some(HydrateRestart::HeadPastLog.as_str())
                && let Some(stopped) = store::restored::rolled_back(&tx)?
            {
                tx.commit()?;
                return Err(stopped);
            }
            // `device/queue-other-instance-held`, `device/queue-other-origin-held`.
            store::block_for_another_instance(&tx, &instance, &http.origin())?;
            let of_instance = store::meta_get(&tx, store::META_INSTANCE_ID)?.as_deref()
                == Some(instance.as_str());
            let of_reach = crate::reach::built_under(&tx)?.as_deref() == Some(fence.as_str());
            let checked_reach = other_reach.as_ref().filter(|_| checked.proven);
            // A copy expired since the log was read can owe that to a server put back meanwhile.
            let shown = match crate::reach::generation(&tx)? == generation {
                true => log.shown.as_ref(),
                false => None,
            };
            let refills = in_place && !store::refilling(&tx)?;
            if refills {
                crate::reach::owe_refill(&tx)?;
            }
            if let Some(shown) = shown {
                shown.record(&tx)?;
            }
            if moved {
                store::restored::release_held_back(&tx)?;
                store::restored::forget_receipts(&tx)?;
                store::forget_own_text(&tx)?;
            } else if not_in_place == Some(HydrateRestart::HeadPastLog.as_str()) {
                if !store::restored::restore_held(&tx)? {
                    store::restored::hold_copy(&tx)?;
                }
            } else if of_instance && (checked_reach.is_some() || of_reach) {
                // `device/restored-checked-before-clear`; under another reach, only once the log showed what it could.
                if checked_reach.is_some() && checked.replayed {
                    crate::restored_rows::let_go_seen(&tx)?;
                }
                let whole = shown.is_some() && log.whole;
                store::restored::log_read(&tx, whole.then_some(asked))?;
                store::restored::hold_unseen(&tx, checked_reach)?;
            } else if !store::restored::restore_held(&tx)? {
                if store::restored::in_folder(&tx)? {
                    store::restored::release_held_back(&tx)?;
                    crate::restored_rows::release(&tx)?;
                } else {
                    store::restored::release_compared(&tx)?;
                    crate::restored_rows::release_unproven(&tx)?;
                }
            }
            crate::folder::descents_broken_by_fill(&tx, purged.as_deref())?;
            let compares = refills || of_reach && log.aged || store::restored::in_folder(&tx)?;
            if of_instance && !log.proven && compares {
                // `device/restored-aged-cursor-checked`, `folder-setup/restored-aged-history-silent`
                store::restored::hold_answered(&tx)?;
            }
            if of_instance
                && (other_reach.is_some() || of_reach)
                && !store::restored::restore_held(&tx)?
            {
                store::fill_aside::hold(&tx, other_reach.as_ref())?;
            }
            if shown.is_some() {
                store::restored::forget_anchor_alone(&tx)?;
            } else {
                store::restored::forget_anchor(&tx)?;
            }
            store::forget_log_position(&tx)?;
            store::meta_delete(&tx, store::META_HYDRATE_FROM_START)?;
            crate::reach::advance_generation(&tx)?;
            store::meta_set(&tx, store::META_HYDRATE_STATE, store::HYDRATE_IN_PROGRESS)?;
            store::attachments_start_growing(&tx)?;
            store::set_cursor(&tx, &cursor, head_fingerprint.as_deref())?;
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
            store::restored::forget_judged(&tx)?;
            if in_place {
                store::start_refill(&tx)?;
            } else {
                store::meta_delete(&tx, store::META_REFILL)?;
                store::clear_slice(&tx)?;
                store::meta_delete(&tx, store::META_SYNCED_AT)?;
            }
            store::owe_whole_settle(&tx)?;
            store::replace_catalog(&tx, &catalog_rows)?;
            // What the copy held is set aside by now.
            crate::tables::reconcile_all(&tx)?;
            take_pins(&tx, &pinned)?;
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
            // Release the store so a waiting drain does not wait out the hold.
            drop(conn);
            #[cfg(debug_assertions)]
            crate::fault::hold(|| "hydration-replacing");
            first
        }
    };
    let (mut context, in_place) = {
        let conn = core.conn()?;
        (
            crate::reach::Context::capture_build(&conn)?,
            store::refilling(&conn)?,
        )
    };
    let _log = core.long_log()?;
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
                move |http, cursor| {
                    with_overflow(http, &crate::NEVER_STOPPED, read(http, Some(cursor))?)
                },
                |(page, overflow)| {
                    *pages += 1;
                    pages_total += 1;
                    store::with_page_write(&mut *core.conn()?, |tx| {
                        context.check(tx)?;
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

        // The listings held the rows the root reached; the edges, whole now, say what it reaches.
        crate::catch_up::settle_listed(core, &context, http, stop)?;

        if reached.phase != Phase::Replay {
            // `device/pin-gone-kept`; a pin only the queue holds is not skipped, as its create's answer may be lost.
            // `device/keep-held-hidden`: a hidden row the server no longer answers stays unmarked and the sweep takes it.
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
                // `device/keep-held-hidden`: hidden rows the bulk read left out are asked of the bin.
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

        #[cfg(debug_assertions)]
        crate::fault::gate("gate-hydration-replay");
        let replay = match crate::catch_up::replay_build(
            core,
            http,
            &context,
            core.catch_up_idle,
            stop,
            &mut false,
        ) {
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
        // filled copy does not hold is asked of the server. The answers come
        // first: the comparison lets go of those of a row whose read says nothing.
        let write_lost = crate::restored::unshown_lost(core, &context.http(http), stop)?;
        let lost = match write_lost {
            true => None,
            false => crate::restored::compare(core, &mut context, http, stop)?,
        };
        if write_lost || lost.as_ref().is_some_and(crate::restored::Lost::went_back) {
            let mut conn = core.conn()?;
            let tx = conn.transaction()?;
            if let Some(stopped) = store::restored::rolled_back(&tx)? {
                tx.commit()?;
                return Err(stopped);
            }
        }
        let (items, edges) = {
            let mut conn = core.conn()?;
            let tx = conn.transaction()?;
            context.check(&tx)?;
            let catalog = crate::catalog::load(&tx)?;
            if store::restored::in_folder(&tx)? {
                crate::restored::keep_taken(&tx, &catalog, lost)?;
            } else {
                crate::restored::keep(&tx, &catalog, lost)?;
            }
            store::restored::release_held_back(&tx)?;
            lay_queue_over(
                &tx,
                &catalog,
                edge_types,
                Some(&store::credential_digest(&http.authorization())),
            )?;
            crate::restored_rows::keep_undeclared(&tx, &catalog, None)?;
            store::restored::take_filled_edges(&tx)?;
            store::meta_delete(&tx, store::META_HYDRATE_STATE)?;
            store::meta_delete(&tx, store::META_ITEMS_EXPECTED)?;
            store::meta_delete(&tx, store::META_ITEMS_LISTED)?;
            store::meta_delete(&tx, store::META_HYDRATE_RESUME)?;
            // The fill compared what the copy held with the server, which checks what it read.
            store::restored::stream_checked(&tx)?;
            store::restored::log_filled(&tx)?;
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
    result.map_err(|error| context.failed(core, error).unwrap_or_else(|error| error))
}
