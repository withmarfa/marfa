use std::sync::atomic::{AtomicBool, Ordering};

use super::listings::listed_tier;
use crate::Result;
use crate::catch_up::Pending;
use crate::error::CoreError;
use crate::http::{Http, ItemsQuery};
use crate::model::SliceTier;
use crate::store;
use crate::wire::{WireEdge, WireEdgeBlock, WireItemWithMetadata, WirePage};
use marfa_rules::catalog::Catalog;

pub(crate) fn read_with_edges(
    http: &Http,
    id: &str,
) -> Result<Option<(WireItemWithMetadata, Vec<WireEdge>)>> {
    match read_with_edges_answered(http, id)?.row() {
        Some(read) => Ok(Some(read)),
        // A read by id answers an item in the bin as one that is gone (`items/get-missing`).
        None => in_bin_with_edges(http, id),
    }
}

/// As `read_with_edges`, for an item last seen going to the bin: it can have come out since.
pub(crate) fn read_binned_with_edges(
    http: &Http,
    id: &str,
) -> Result<Option<(WireItemWithMetadata, Vec<WireEdge>)>> {
    match in_bin_with_edges(http, id)? {
        Some(read) => Ok(Some(read)),
        None => Ok(read_with_edges_answered(http, id)?.row()),
    }
}

fn in_bin_with_edges(
    http: &Http,
    id: &str,
) -> Result<Option<(WireItemWithMetadata, Vec<WireEdge>)>> {
    let Some(row) = http.trashed_item_with_edges(id)? else {
        return Ok(None);
    };
    let edges = drawn_edges(http, &crate::NEVER_STOPPED, &row, &[])?;
    Ok(Some((row, edges)))
}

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

/// The copy holds an edge of a whole type from the stream alone, which a read can run ahead of.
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

/// Each page goes to `write` before the next is asked for; `stop` is checked before each request.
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

pub(super) fn walk<P: Send + 'static, R>(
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

pub(super) fn with_overflow(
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

/// Fetched before any write so no transaction waits on the network.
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
