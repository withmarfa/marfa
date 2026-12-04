use std::collections::HashSet;
use std::sync::atomic::AtomicBool;

use marfa_rules::catalog::Catalog;

use super::take::in_slice;
use super::{Slice, refuse_if_stopped, start_build};
use crate::http::Http;
use crate::model::Subject;
use crate::reach::{self, Context};
use crate::store;
use crate::{Core, Result};

pub(super) fn may_owe(kind: &str) -> bool {
    kind.starts_with("edge.") || kind == "item.purged"
}

pub(super) const SETTLE_EVERY: usize = 500;

const SETTLE_PAGE: usize = 500;

/// `device/catch-up-beneath-enters`, `device/catch-up-beneath-leaves`. Each page is written in its own transaction with its reach, so a settle stopped part way keeps what it wrote; the count of changes is cleared only where no change was made while it ran.
pub(super) fn settle_beneath(
    core: &Core,
    context: &Context,
    http: &Http,
    catalog: &Catalog,
    slice: &Slice,
    stop: &AtomicBool,
    changed: &mut u64,
) -> Result<()> {
    let Some(root) = slice
        .query
        .as_ref()
        .and_then(|query| query.beneath.as_deref())
    else {
        return Ok(());
    };
    let http = &context.http(http);
    let (owed, whole, leaving, entering) = {
        let conn = core.conn()?;
        context.same_copy(&conn)?;
        let Some(owed) = store::meta_get(&conn, store::META_BENEATH_SETTLE)? else {
            return Ok(());
        };
        // The edges are not yet whole while a hydration lists them.
        if crate::hydrate::listing(&conn)? {
            return Ok(());
        }
        let whole = store::meta_get(&conn, store::META_BENEATH_WHOLE)?.is_some();
        let reach = crate::slice::beneath_ids(&conn, root)?;
        let held_reach = store::beneath_reach(&conn)?;
        let mut leaving: Vec<String> = held_reach.difference(&reach).cloned().collect();
        if whole {
            for id in store::item_ids(&conn)? {
                if !reach.contains(&id) && !held_reach.contains(&id) {
                    leaving.push(id);
                }
            }
        }
        let mut entering: Vec<String> = if whole {
            reach.into_iter().collect()
        } else {
            reach.difference(&held_reach).cloned().collect()
        };
        leaving.sort();
        entering.sort();
        (owed, whole, leaving, entering)
    };
    for page in leaving.chunks(SETTLE_PAGE) {
        refuse_if_stopped(stop)?;
        *changed += crate::busy::transaction(core, context, stop, |tx| {
            store::leave_beneath_reach(tx, page)?;
            let mut let_go = 0;
            for id in page {
                if store::item_held(tx, id)? && store::let_go_unless_kept(tx, catalog, id)? {
                    let_go += 1;
                }
            }
            Ok(let_go)
        })?;
    }
    let mut unread = Vec::new();
    for page in entering.chunks(SETTLE_PAGE) {
        refuse_if_stopped(stop)?;
        unread.extend(crate::busy::transaction(core, context, stop, |tx| {
            let mut held = Vec::new();
            let mut unheld = Vec::new();
            for id in page {
                if holds_answered(tx, id)? || store::removed(tx, Subject::Item, id)? {
                    held.push(id.clone());
                } else {
                    unheld.push(id.clone());
                }
            }
            #[cfg(debug_assertions)]
            crate::fault::hold(|| format!("settle-entering:{core:p}"));
            store::enter_beneath_reach(tx, &held)?;
            Ok(unheld)
        })?);
    }
    let mut left_out = Vec::new();
    for ids in unread.chunks(crate::http::BULK_GET_LIMIT) {
        refuse_if_stopped(stop)?;
        let rows = http.items_by_id(ids)?;
        let answered: HashSet<&str> = rows.iter().map(|row| row.item.id.as_str()).collect();
        // A row in the bin, which a read by id leaves out, is listed.
        left_out.extend(
            ids.iter()
                .filter(|id| !answered.contains(id.as_str()))
                .cloned(),
        );
        let answered: Vec<String> = ids
            .iter()
            .filter(|id| answered.contains(id.as_str()))
            .cloned()
            .collect();
        *changed += hold_beneath(core, context, http, catalog, slice, stop, &rows, &answered)?;
    }
    if !left_out.is_empty() {
        let wanted: HashSet<&str> = left_out.iter().map(String::as_str).collect();
        let bin = crate::slice::Listing {
            state: "trashed".into(),
            filter: None,
            beneath: Some(root.to_string()),
            tags: None,
        };
        crate::hydrate::walk_listing(http, stop, &slice.types, slice.tier, &bin, |page| {
            let rows: Vec<crate::wire::WireItemWithMetadata> = page
                .iter()
                .filter(|row| wanted.contains(row.item.id.as_str()))
                .cloned()
                .collect();
            let reached: Vec<String> = rows.iter().map(|row| row.item.id.clone()).collect();
            *changed += hold_beneath(core, context, http, catalog, slice, stop, &rows, &reached)?;
            Ok(())
        })?;
        // An id neither read answered names no row the key may read, and
        // stays reached and unheld until a change says otherwise.
        crate::busy::transaction(core, context, stop, |tx| {
            store::enter_beneath_reach(tx, &left_out)
        })?;
    }
    crate::busy::transaction(core, context, stop, |tx| {
        if whole {
            store::meta_delete(tx, store::META_BENEATH_WHOLE)?;
        }
        tx.execute(
            "DELETE FROM meta WHERE key = ?1 AND value = ?2",
            [store::META_BENEATH_SETTLE, owed.as_str()],
        )?;
        Ok(())
    })
}

pub(crate) fn settle_listed(
    core: &Core,
    context: &Context,
    http: &Http,
    stop: &AtomicBool,
) -> Result<()> {
    let (slice, catalog) = {
        let conn = core.conn()?;
        (start_build(&conn)?.0, crate::catalog::load(&conn)?)
    };
    settle_beneath(core, context, http, &catalog, &slice, stop, &mut 0)
}

fn holds_answered(conn: &rusqlite::Connection, id: &str) -> Result<bool> {
    Ok(store::item_held(conn, id)? && !(store::refilling(conn)? && !reach::answered(conn, id)?))
}

/// Of the edges each row draws, those of a type the copy does not hold whole are held; a `parent-of` edge comes from the stream alone, which a read can run ahead of.
#[allow(clippy::too_many_arguments)]
fn hold_beneath(
    core: &Core,
    context: &Context,
    http: &Http,
    catalog: &Catalog,
    slice: &Slice,
    stop: &AtomicBool,
    rows: &[crate::wire::WireItemWithMetadata],
    reached: &[String],
) -> Result<u64> {
    let mut takes = Vec::new();
    for row in rows {
        if row.listed == Some(true) && in_slice(catalog, slice, &row.item)? {
            let edges = crate::hydrate::drawn_edges(http, stop, row, &slice.whole)?;
            takes.push((row, edges));
        }
    }
    crate::busy::transaction(core, context, stop, |tx| {
        store::enter_beneath_reach(tx, reached)?;
        let mut entered = Vec::new();
        for (row, _) in &takes {
            let id = &row.item.id;
            if entered.contains(id)
                || holds_answered(tx, id)?
                || store::removed(tx, Subject::Item, id)?
            {
                continue;
            }
            crate::hydrate::hold_row(tx, catalog, row, &[])?;
            entered.push(id.clone());
        }
        for (row, edges) in &takes {
            if !entered.contains(&row.item.id) {
                continue;
            }
            for edge in edges {
                if !store::removed(tx, Subject::Edge, &edge.id)?
                    && !store::removed(tx, Subject::Item, &edge.to_id)?
                {
                    store::take_server_edge(tx, edge)?;
                }
            }
        }
        let mut kept = 0;
        for id in &entered {
            if !store::let_go_unless_kept(tx, catalog, id)? {
                kept += 1;
            }
        }
        Ok(kept)
    })
}
