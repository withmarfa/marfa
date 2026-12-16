use marfa_rules::catalog::Catalog;
use rusqlite::{Connection, OptionalExtension};
use serde_json::Value;

use crate::Result;
use crate::folder::state::After;
use crate::wire::WireEdge;

/// The log head a server named in refusing the edge create `write`, on the instance the copy follows.
pub(crate) fn refused_at(
    conn: &Connection,
    write: &str,
    answer: Option<&str>,
) -> Result<Option<After>> {
    let Some(head) = answer
        .and_then(|answer| serde_json::from_str::<Value>(answer).ok())
        .and_then(|answer| {
            answer["error"]["details"]["log_head"]
                .as_str()
                .and_then(crate::reach::cursor)
        })
    else {
        return Ok(None);
    };
    let Some(instance) = crate::store::meta_get(conn, crate::store::META_INSTANCE_ID)?
        .filter(|instance| !instance.is_empty())
    else {
        return Ok(None);
    };
    // A write made before the copy moved to another instance names the one it was made for.
    let made_for: Option<String> = conn
        .query_row("SELECT made_for FROM queue WHERE id = ?1", [write], |row| {
            row.get(0)
        })
        .optional()?
        .flatten();
    Ok(made_for
        .is_none_or(|made_for| made_for == instance)
        .then_some(After { instance, head }))
}

/// Called in the transaction that stores `edge` from the copy stream's event at `position`.
pub(crate) fn edge_stored(
    tx: &Connection,
    catalog: &Catalog,
    edge: &WireEdge,
    instance: &str,
    position: u64,
) -> Result<()> {
    crate::folder::refusals_met(tx, catalog, edge, instance, position)?;
    crate::body::rule::refusals_met(tx, catalog, edge, instance, position)?;
    #[cfg(debug_assertions)]
    if crate::fault::fails(|| "refusals-met") {
        return Err(crate::CoreError::Store("injected: refusals met".into()));
    }
    Ok(())
}
