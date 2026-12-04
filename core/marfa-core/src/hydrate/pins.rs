use std::sync::atomic::AtomicBool;

use super::fetch_overflow;
use crate::http::Http;
use crate::store;
use crate::wire::{WireEdge, WireItemWithMetadata};
use crate::{Core, Result};

/// Read before the copy is replaced (`device/hydrate-pins-first`), so a failed read leaves the copy as it was; the walk of pins then skips them.
pub(super) fn read_pins(core: &Core, http: &Http, stop: &AtomicBool) -> Result<EarlyPins> {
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

pub(super) struct EarlyPins {
    ids: Vec<String>,
    rows: Vec<(WireItemWithMetadata, Vec<WireEdge>)>,
}

/// Marks every pin asked as early, a pin the answer left out included, so the walk does not read any again.
pub(super) fn take_pins(tx: &rusqlite::Connection, pins: &EarlyPins) -> Result<()> {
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
