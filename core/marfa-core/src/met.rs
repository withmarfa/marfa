use marfa_rules::catalog::Catalog;
use rusqlite::Connection;
use serde_json::Value;

use crate::Result;
use crate::folder::state::After;
use crate::wire::WireEdge;

/// The log head a server named in refusing an edge create, on the instance the copy follows.
pub(crate) fn refused_at(conn: &Connection, answer: Option<&str>) -> Result<Option<After>> {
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
    Ok(
        crate::store::meta_get(conn, crate::store::META_INSTANCE_ID)?
            .filter(|instance| !instance.is_empty())
            .map(|instance| After { instance, head }),
    )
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
