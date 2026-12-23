//! The edges the copy showed a create by natural key, kept as what the create read, for `queue-and-verdicts/keyed-create-names-edges`.

use super::verdicts::{payload_of, read_of, record_read};
use crate::error::CoreError;
use crate::model::Draft;
use crate::wire::WireEdge;
use marfa_rules::conflict::same;
use rusqlite::{Connection, params};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

pub(crate) fn items_under_key(
    conn: &Connection,
    source: &str,
    source_id: &str,
) -> Result<Vec<String>, CoreError> {
    let mut statement =
        conn.prepare_cached("SELECT id FROM items WHERE source = ?1 AND source_id = ?2")?;
    let ids = statement
        .query_map(params![source, source_id], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    Ok(ids)
}

/// Records, of the types `create` names, the edges the copy shows from `items` and those it holds beneath a waiting write.
pub(crate) fn record_shown_edges(
    conn: &Connection,
    create: &str,
    items: &[String],
) -> Result<(), CoreError> {
    let named = Draft::from_payload(&payload_of(conn, create)?)?.edges;
    let mut shown: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let mut statement = conn.prepare_cached(
        "SELECT edge_type, to_id, properties FROM edges WHERE from_id = ?1
         UNION ALL
         SELECT json_extract(row, '$.edge_type'), json_extract(row, '$.to_id'),
                json_extract(row, '$.properties')
           FROM beneath
          WHERE subject = 'edge' AND json_valid(row)
            AND json_extract(row, '$.from_id') = ?1",
    )?;
    for item in items {
        let mut rows = statement.query([item])?;
        while let Some(row) = rows.next()? {
            let edge_type: String = row.get(0)?;
            // An edge whose properties do not read was not shown.
            if let Ok(properties) = serde_json::from_str::<Value>(&row.get::<_, String>(2)?)
                && named.contains_key(&edge_type)
            {
                shown.entry(edge_type).or_default().push(json!({
                    "to_id": row.get::<_, String>(1)?,
                    "properties": properties,
                }));
            }
        }
    }
    record_read(conn, create, &json!({ "edges": shown }))
}

/// Of the edges the server holds, those `create` names again or the copy showed it with, as `read_edges` takes them. The server refuses the create where it holds any other.
pub(crate) fn edges_read(
    conn: &Connection,
    create: &str,
    named: &Map<String, Value>,
    served: &[WireEdge],
) -> Result<Value, CoreError> {
    let read: Value = match read_of(conn, create)? {
        Some(read) => serde_json::from_str(&read)?,
        None => Value::Null,
    };
    let listed = |value: Option<&Value>| value.and_then(Value::as_array).cloned();
    let mut edges = Map::new();
    for (edge_type, targets) in named {
        let targets = listed(Some(targets)).unwrap_or_default();
        let shown = listed(
            read.pointer("/edges")
                .and_then(|shown| shown.get(edge_type)),
        )
        .unwrap_or_default();
        let known = served
            .iter()
            .filter(|edge| edge.edge_type == *edge_type)
            .filter(|edge| {
                targets.iter().any(|to| *to == *edge.to_id)
                    || shown.iter().any(|shown| {
                        shown["to_id"] == *edge.to_id
                            && same(
                                &shown["properties"],
                                &Value::Object(edge.properties.clone()),
                            )
                    })
            })
            .map(|edge| json!({ "id": edge.id, "version": edge.version }))
            .collect();
        edges.insert(edge_type.clone(), Value::Array(known));
    }
    Ok(Value::Object(edges))
}

pub(super) fn readdress_shown_edges(
    conn: &Connection,
    create: &str,
    local: &str,
    answered: &str,
) -> Result<(), CoreError> {
    let Some(read) = read_of(conn, create)? else {
        return Ok(());
    };
    let mut read: Value = serde_json::from_str(&read)?;
    let mut moved = false;
    let types = read.get_mut("edges").and_then(Value::as_object_mut);
    for edge in types
        .into_iter()
        .flat_map(|types| types.values_mut())
        .filter_map(Value::as_array_mut)
        .flatten()
    {
        if edge["to_id"] == local {
            edge["to_id"] = answered.into();
            moved = true;
        }
    }
    if moved {
        record_read(conn, create, &read)?;
    }
    Ok(())
}
