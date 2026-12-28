//! What the copy showed under a create's natural key when it was queued, kept as what the create read. `queue-and-verdicts/keyed-create-keeps-edges` and `queue-and-verdicts/keyed-create-edit-shown` judge by it.

use super::Cached;
use super::queue::read_writes;
use super::reads::edge_ends;
use super::rows::WAITING;
use super::stamps::beneath_edge;
use super::verdicts::{payload_of, read_of, record_read};
use crate::error::CoreError;
use crate::folder::placement::is_duplicate;
use crate::model::{Draft, Edge, QueuedWrite, Verdict, WriteKind};
use crate::wire::WireEdge;
use marfa_rules::catalog::End;
use marfa_rules::conflict::same;
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

pub(crate) struct UnderKey {
    id: String,
    // `None` for one shown under a stand-in.
    source: Option<String>,
}

// With no `source` known, those of every source. `stand_in` is the source the copy shows a create naming none under until its answer.
pub(crate) fn items_under_key(
    conn: &Connection,
    source: Option<&str>,
    source_id: &str,
    stand_in: Option<&str>,
) -> Result<Vec<UnderKey>, CoreError> {
    let read = |sql: &str, source: Option<&str>| -> Result<Vec<UnderKey>, CoreError> {
        let mut statement = conn.prepare_cached(sql)?;
        let rows = statement
            .query_map(params![source_id, source], |row| {
                let (id, held, version): (String, String, i64) =
                    (row.get(0)?, row.get(1)?, row.get(2)?);
                let unsourced = version == 0 && stand_in == Some(held.as_str());
                Ok(UnderKey {
                    id,
                    source: (!unsourced).then_some(held),
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    };
    let of_source = "SELECT id, source, version FROM items WHERE source = ?2 AND source_id = ?1";
    let Some(source) = source else {
        return read(
            "SELECT id, source, version FROM items WHERE source_id = ?1 AND ?2 IS NULL",
            None,
        );
    };
    let mut held = read(of_source, Some(source))?;
    if let Some(stand_in) = stand_in.filter(|stand_in| *stand_in != source) {
        held.extend(
            read(of_source, Some(stand_in))?
                .into_iter()
                .filter(|item| item.source.is_none()),
        );
    }
    Ok(held)
}

// Read before the create `named` is laid over an item it names by ID. What it names itself is left out, since every edit behind it read that.
pub(crate) fn shown_of(
    conn: &Connection,
    named: &Draft,
    items: &[UnderKey],
) -> Result<Vec<Value>, CoreError> {
    let mut held = Vec::new();
    for item in items {
        let laid: Option<String> = conn
            .prepare_cached("SELECT properties FROM items WHERE id = ?1")?
            .query_row([&item.id], |row| row.get(0))?;
        // Properties that do not read were not shown.
        let shown = laid.and_then(|laid| serde_json::from_str::<Map<String, Value>>(&laid).ok());
        let mut shown = shown.unwrap_or_default();
        shown.retain(|key, _| !named.properties.contains_key(key));
        held.push(json!({
            "source": item.source,
            "properties": shown,
            "edges": edges_shown(conn, &item.id, named)?,
        }));
    }
    Ok(held)
}

pub(crate) fn record_shown(
    conn: &Connection,
    create: &str,
    held: Vec<Value>,
) -> Result<(), CoreError> {
    let mut read = read_value(conn, create)?;
    read["held"] = held.into();
    record_read(conn, create, &read)
}

pub(super) fn record_shown_now(conn: &Connection, create: &QueuedWrite) -> Result<(), CoreError> {
    let named = Draft::from_payload(&payload_of(conn, &create.id)?)?;
    let items: Vec<UnderKey> = create
        .item_id
        .iter()
        .map(|id| UnderKey {
            id: id.clone(),
            source: None,
        })
        .collect();
    record_shown(conn, &create.id, shown_of(conn, &named, &items)?)
}

fn edges_shown(
    conn: &Connection,
    item: &str,
    named: &Draft,
) -> Result<BTreeMap<String, Vec<Value>>, CoreError> {
    let mut shown: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    if named.edges.is_empty() {
        return Ok(shown);
    }
    let mut statement = conn.prepare_cached(
        "SELECT edge_type, to_id, properties, iif(version > 0, id, NULL) FROM edges WHERE from_id = ?1
         UNION ALL
         SELECT json_extract(row, '$.edge_type'), json_extract(row, '$.to_id'),
                json_extract(row, '$.properties'),
                iif(json_extract(row, '$.version') > 0, json_extract(row, '$.id'), NULL)
           FROM beneath
          WHERE subject = 'edge' AND json_valid(row)
            AND json_extract(row, '$.from_id') = ?1",
    )?;
    let mut rows = statement.query([item])?;
    while let Some(row) = rows.next()? {
        let edge_type: String = row.get(0)?;
        if let Ok(properties) = serde_json::from_str::<Value>(&row.get::<_, String>(2)?)
            && named.edges.contains_key(&edge_type)
        {
            let id: Option<String> = row.get(3)?;
            shown.entry(edge_type).or_default().push(json!({
                // `None` until the server has answered: it can hold the same edge under an ID another writer made.
                "id": id,
                "to_id": row.get::<_, String>(1)?,
                "properties": properties,
            }));
        }
    }
    Ok(shown)
}

fn read_value(conn: &Connection, create: &str) -> Result<Value, CoreError> {
    Ok(match read_of(conn, create)? {
        Some(read) => serde_json::from_str(&read)?,
        None => json!({}),
    })
}

fn listed(value: Option<&Value>) -> impl Iterator<Item = &Value> {
    value.and_then(Value::as_array).into_iter().flatten()
}

fn held_of<'a>(read: &'a Value, source: Option<&'a str>) -> impl Iterator<Item = &'a Value> {
    listed(read.get("held")).filter(move |held| {
        let of = held["source"].as_str();
        of.is_none() || of == source
    })
}

pub(crate) fn properties_shown(
    conn: &Connection,
    create: &str,
    source: &str,
) -> Result<Vec<Map<String, Value>>, CoreError> {
    let read = read_value(conn, create)?;
    Ok(held_of(&read, Some(source))
        .filter_map(|held| held["properties"].as_object())
        .cloned()
        .collect())
}

#[derive(Debug, PartialEq)]
pub(crate) struct EdgesDecided {
    pub(crate) edges: Value,
    pub(crate) read_edges: Value,
    // The to items of edges the copy never showed, which `edges` lists so that they stay.
    kept: Value,
}

impl EdgesDecided {
    pub(crate) fn sent_in(&self, body: &Value) -> bool {
        body.get("edges") == Some(&self.edges) && body.get("read_edges") == Some(&self.read_edges)
    }

    pub(crate) fn record(&self, conn: &Connection, create: &str) -> Result<(), CoreError> {
        let mut read = read_value(conn, create)?;
        if read.get("kept").unwrap_or(&json!({})) == &self.kept {
            return Ok(());
        }
        read["kept"] = self.kept.clone();
        record_read(conn, create, &read)
    }
}

pub(crate) fn decide_edges(
    conn: &Connection,
    create: &str,
    body: &Value,
    source: Option<&str>,
    served: &[WireEdge],
) -> Result<Option<EdgesDecided>, CoreError> {
    let Some(named) = body.get("edges").and_then(Value::as_object) else {
        return Ok(None);
    };
    let read = read_value(conn, create)?;
    let (mut edges, mut read_edges, mut kept) = (Map::new(), Map::new(), Map::new());
    for (edge_type, targets) in named {
        let before: Vec<&Value> = listed(read["kept"].get(edge_type)).collect();
        let mut targets: Vec<Value> = listed(Some(targets))
            .filter(|to| !before.contains(to))
            .cloned()
            .collect();
        let shown: Vec<&Value> = held_of(&read, source)
            .flat_map(|held| listed(held["edges"].get(edge_type)))
            .collect();
        let (mut known, mut unseen): (Vec<&WireEdge>, Vec<&WireEdge>) = (Vec::new(), Vec::new());
        for edge in served.iter().filter(|edge| edge.edge_type == *edge_type) {
            if targets.iter().any(|to| *to == *edge.to_id)
                || was_shown(conn, create, &shown, edge)?
                    && (!written_behind(conn, create, &edge.id)? || one_from_each(conn, edge_type)?)
            {
                known.push(edge);
            } else {
                unseen.push(edge);
            }
        }
        // An item holds one edge of such a type, so the person's and the unseen one cannot both stand, and the server is left to refuse the create.
        if !unseen.is_empty() && !one_from_each(conn, edge_type)? {
            let stay: Vec<Value> = unseen
                .iter()
                .map(|edge| edge.to_id.clone().into())
                .collect();
            targets.extend(stay.iter().cloned());
            kept.insert(edge_type.clone(), stay.into());
            known.extend(unseen);
        }
        read_edges.insert(
            edge_type.clone(),
            known
                .iter()
                .map(|edge| json!({ "id": edge.id, "version": edge.version }))
                .collect(),
        );
        edges.insert(edge_type.clone(), targets.into());
    }
    Ok((!edges.is_empty()).then(|| EdgesDecided {
        edges: edges.into(),
        read_edges: read_edges.into(),
        kept: kept.into(),
    }))
}

// An edge that an edit queued before `write` left as the server holds it was shown so too: the edit named the version it read.
fn left_by_own_edit(conn: &Connection, write: &str, edge: &WireEdge) -> Result<bool, CoreError> {
    Ok(conn.query_row_cached(
        "SELECT EXISTS (SELECT 1 FROM queue
          WHERE edge_id = ?2 AND kind = 'update_edge' AND verdict = 'accepted'
            AND seq < (SELECT seq FROM queue WHERE id = ?1)
            AND answer ->> '$.edge.version' = ?3)",
        params![write, edge.id, edge.version],
        |row| row.get(0),
    )?)
}

// An edge under another ID is another edge, though it joins the same items. The queue can have let an edge's create go, so it is asked only about one shown with no ID.
fn was_shown(
    conn: &Connection,
    create: &str,
    shown: &[&Value],
    edge: &WireEdge,
) -> Result<bool, CoreError> {
    let properties = Value::Object(edge.properties.clone());
    let alike: Vec<&Value> = shown
        .iter()
        .filter(|shown| shown["to_id"] == *edge.to_id && same(&shown["properties"], &properties))
        .map(|shown| &shown["id"])
        .collect();
    Ok(alike.iter().any(|id| **id == *edge.id)
        || alike.iter().any(|id| id.is_null()) && !made_behind(conn, create, edge)?
        || left_by_own_edit(conn, create, edge)?
        || edge.properties.is_empty() && removal_settled(conn, create, edge)?)
}

// `queue-and-verdicts/removal-beside-edit` leaves the server an edge the person had removed before `write`.
fn removal_settled(conn: &Connection, write: &str, edge: &WireEdge) -> Result<bool, CoreError> {
    let drawn = crate::model::projected_edge_id(&edge.from_id, &edge.edge_type, &edge.to_id);
    Ok(conn.query_row_cached(
        "SELECT EXISTS (SELECT 1 FROM queue
          WHERE edge_id IN (?2, ?3) AND kind = 'delete_edge' AND verdict = 'accepted' AND sent = 0
            AND seq < (SELECT seq FROM queue WHERE id = ?1))",
        [write, &edge.id, &drawn],
        |row| row.get(0),
    )?)
}

// Whether a create queued after `write` made `edge`, or may have met it and still stands: refused as its duplicate or unanswered, and neither deleted nor moved since.
pub(super) fn made_behind(
    conn: &Connection,
    write: &str,
    edge: &WireEdge,
) -> Result<bool, CoreError> {
    let later = read_writes(
        conn,
        "WHERE kind = 'create_edge' AND seq > (SELECT seq FROM queue WHERE id = ?1)
           AND (edge_id = ?2 OR (item_id = ?3 AND to_id = ?4 AND sent = 1 AND verdict IS NOT 'accepted'
             AND NOT EXISTS (SELECT 1 FROM queue AS taken
                              WHERE taken.seq > queue.seq AND taken.item_id = ?3 AND taken.to_id = ?4
                                AND (taken.kind = 'delete_edge'
                                       AND taken.payload ->> '$.edge_type' = queue.payload ->> '$.edge_type'
                                  OR taken.kind = 'update_edge' AND taken.edge_id IN (?2, queue.edge_id)
                                       AND coalesce(taken.payload ->> '$.from_id', taken.payload ->> '$.to_id')
                                           IS NOT NULL
                                       AND NOT EXISTS (SELECT 1 FROM queue AS back
                                                        WHERE back.seq > taken.seq AND back.edge_id = taken.edge_id
                                                          AND back.kind = 'update_edge'
                                                          AND coalesce(back.payload ->> '$.from_id', back.item_id) = ?3
                                                          AND coalesce(back.payload ->> '$.to_id', back.to_id) = ?4)))))",
        [write, &edge.id, &edge.from_id, &edge.to_id],
    )?;
    Ok(later.iter().any(|later| {
        later.edge_id.as_deref() == Some(&edge.id)
            || later.body["edge_type"] == *edge.edge_type
                && (later.verdict != Some(Verdict::Refused)
                    || later.answer.as_deref().is_some_and(is_duplicate))
    }))
}

fn written_behind(conn: &Connection, create: &str, edge: &str) -> Result<bool, CoreError> {
    Ok(conn.query_row_cached(
        "SELECT EXISTS (SELECT 1 FROM queue
          WHERE edge_id = ?2 AND kind IN ('update_edge', 'delete_edge')
            AND verdict IS NOT 'refused'
            AND seq > (SELECT seq FROM queue WHERE id = ?1))",
        [create, edge],
        |row| row.get(0),
    )?)
}

// The answered creates by natural key that named the edge `served`, each with the edges of its type the copy showed when it was queued.
fn creates_naming(
    conn: &Connection,
    served: &WireEdge,
) -> Result<Vec<(QueuedWrite, Vec<Value>)>, CoreError> {
    let mut creates = read_writes(
        conn,
        "WHERE item_id = ?1 AND kind = 'create_item'
           AND verdict IN ('accepted', 'merged', 'conflicted')",
        [&served.from_id],
    )?;
    creates.retain(|create| {
        create.body.get("read_edges").is_some()
            && of_type(create, "edges", served).any(|to| *to == *served.to_id)
    });
    let shown = |create: QueuedWrite| {
        let read = read_value(conn, &create.id)?;
        let shown = listed(read.get("held"))
            .flat_map(|held| listed(held["edges"].get(&served.edge_type)))
            .cloned()
            .collect();
        Ok((create, shown))
    };
    creates.into_iter().map(shown).collect()
}

fn of_type<'a>(
    create: &'a QueuedWrite,
    key: &str,
    served: &WireEdge,
) -> impl Iterator<Item = &'a Value> {
    listed(create.body[key].get(&served.edge_type))
}

// `device/create-edge-edit-base`. An edge has no history to merge over, so one with properties the copy never showed is refused by a base that shows none.
pub(super) fn drawn_base(
    conn: &Connection,
    write: &str,
    served: &WireEdge,
) -> Result<(i64, String), CoreError> {
    let properties = Value::Object(served.properties.clone());
    let mut read = served.properties.is_empty() || left_by_own_edit(conn, write, served)?;
    for (_, shown) in creates_naming(conn, served)? {
        read |= shown.iter().any(|edge| {
            same(&edge["properties"], &properties)
                && (edge["id"] == *served.id
                    || edge["id"].is_null() && edge["to_id"] == *served.to_id)
        });
    }
    Ok(if read {
        (served.version, served.fingerprint())
    } else {
        let bare = crate::fingerprints::of_edge(
            &served.edge_type,
            &served.from_id,
            &served.to_id,
            &Map::new(),
        );
        (1, bare)
    })
}

pub(super) struct Beside {
    pub(super) id: String,
    pub(super) properties: Map<String, Value>,
    // The unsent ones queued behind the create.
    pub(super) writes: Vec<QueuedWrite>,
}

// The edges the copy showed beside the one a create by natural key drew that are now the edge `served`, or gone for it where an item holds one of the type.
pub(super) fn shown_beside(conn: &Connection, served: &WireEdge) -> Result<Vec<Beside>, CoreError> {
    let mut beside: Vec<Beside> = Vec::new();
    // The copy can take it from its event before the answer.
    let itself = json!({ "id": served.id });
    for (create, shown) in creates_naming(conn, served)? {
        let one = one_from_each(conn, &served.edge_type)?;
        let read = of_type(&create, "read_edges", served);
        for edge in shown.iter().chain(read).chain([&itself]) {
            let Some(id) = edge["id"].as_str() else {
                continue;
            };
            if !(one || id == served.id) || beside.iter().any(|edge| edge.id == id) {
                continue;
            }
            let held = match beneath_edge(conn, id)? {
                Some(edge) => Some(edge),
                None => edge_ends(conn, id)?,
            };
            let writes = read_writes(
                conn,
                &format!(
                    "WHERE edge_id = ?1 AND kind IN ('update_edge', 'delete_edge')
                       AND sent = 0 AND {WAITING}
                       AND seq > (SELECT seq FROM queue WHERE id = ?2)
                       AND id NOT IN (SELECT write_id FROM recoveries)"
                ),
                [id, &create.id],
            )?;
            // Moved to another item, by another writer or by the person, it is not this item's.
            let elsewhere = (held.as_ref()).is_some_and(|edge| edge.from_id != served.from_id)
                || writes.iter().any(|row| row.body.get("from_id").is_some());
            if elsewhere && id != served.id {
                continue;
            }
            let shown = edge["properties"].as_object().cloned();
            beside.push(Beside {
                id: id.to_string(),
                properties: shown
                    .or(held.map(|edge| edge.properties))
                    .unwrap_or_default(),
                writes,
            });
        }
    }
    Ok(beside)
}

// `queue-and-verdicts/replacing-create-first`. `all` is the queue in order.
pub(crate) fn behind_replacing(
    conn: &Connection,
    row: &QueuedWrite,
    all: &[QueuedWrite],
) -> Result<bool, CoreError> {
    let (WriteKind::UpdateEdge, Some(item), Some(edge)) = (row.kind, &row.item_id, &row.edge_id)
    else {
        return Ok(false);
    };
    let key: Option<(String, Option<String>)> = conn
        .query_row_cached(
            "SELECT source, source_id FROM items WHERE id = ?1",
            [item],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((source, Some(source_id))) = key else {
        return Ok(false);
    };
    // One the person then removed changes nothing the create leaves.
    if (all.iter()).any(|write| write.kind == WriteKind::DeleteEdge && write.edge_id == row.edge_id)
    {
        return Ok(false);
    }
    let Some(Edge { edge_type, .. }) = edge_ends(conn, edge)? else {
        return Ok(false);
    };
    let ahead = all.iter().take_while(|write| write.id != row.id);
    for create in ahead.filter(|write| write.kind == WriteKind::CreateItem) {
        let named = |key: &str| create.body.get(key);
        if named("source_id").is_some_and(|named| *named == *source_id)
            && named("source").is_none_or(|named| *named == *source)
            && named("edges").is_some_and(|edges| edges.get(&edge_type).is_some())
            && conn.query_row_cached(
                &format!("SELECT EXISTS (SELECT 1 FROM queue WHERE id = ?1 AND {WAITING})"),
                [&create.id],
                |row| row.get(0),
            )?
        {
            return one_from_each(conn, &edge_type);
        }
    }
    Ok(false)
}

// The answered writes that settling a create by natural key still asks of. One queued ahead of an edge write can be sent after it, over an edge to the same item the server had not answered for (`made_behind`). An edit of the item's edge, or a removal settled unsent, says what this device left there (`left_by_own_edit`, `written_behind`, `removal_settled`), and an answered create whose edges are still to be read says which they replace (`creates_naming`).
pub(super) fn writes_judged_by(conn: &Connection) -> Result<Vec<String>, CoreError> {
    let mut statement = conn.prepare_cached(&format!(
        "WITH shown AS MATERIALIZED (
           SELECT removal.to_id, removal.seq
             FROM queue AS removal, json_each(removal.depends_on) AS named, queue AS create_item
            WHERE removal.kind = 'delete_edge' AND removal.sent = 0
              AND removal.verdict IS NOT 'accepted'
              AND create_item.id = named.value AND create_item.kind = 'create_item'
              AND NOT (removal.verdict IS 'refused' AND create_item.verdict IS 'refused' AND create_item.sent = 1)
           UNION
           SELECT edge.value ->> '$.to_id', create_item.seq
             FROM (SELECT seq, read FROM queue WHERE kind = 'create_item'
                     AND ({WAITING} OR (verdict = 'refused' AND sent = 0))) AS create_item,
                  json_each(create_item.read, '$.held') AS held,
                  json_each(held.value, '$.edges') AS types, json_each(types.value) AS edge
            WHERE edge.value ->> '$.id' IS NULL
         ),
         owing AS MATERIALIZED (
           SELECT id FROM queue WHERE kind = 'create_item'
             AND EXISTS (SELECT 1 FROM meta WHERE key = 'create_edges/' || queue.item_id)
         ),
         keys AS MATERIALIZED (
           SELECT payload ->> '$.source_id' AS source_id FROM queue
            WHERE kind = 'create_item' AND payload -> '$.edges' IS NOT NULL
              AND ({WAITING} OR (verdict = 'refused' AND sent = 0) OR id IN (SELECT id FROM owing))
         )
         SELECT id FROM queue
          WHERE id IN (SELECT id FROM owing)
             OR (kind = 'create_edge' AND verdict = 'accepted' OR kind IN ('update_edge', 'delete_edge'))
            AND EXISTS (SELECT 1 FROM shown WHERE shown.to_id = queue.to_id AND shown.seq < queue.seq)
             OR (kind = 'update_edge' OR kind = 'delete_edge' AND sent = 0) AND verdict = 'accepted'
            AND EXISTS (SELECT 1 FROM items WHERE items.id = queue.item_id
                          AND items.source_id IN (SELECT source_id FROM keys))"
    ))?;
    let writes = statement
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    Ok(writes)
}

fn one_from_each(conn: &Connection, edge_type: &str) -> Result<bool, CoreError> {
    Ok(crate::catalog::edge_types(conn)?
        .iter()
        .any(|held| held.id == edge_type && held.one_at(End::From)))
}

pub(super) fn readdress_shown(
    conn: &Connection,
    create: &str,
    local: &str,
    answered: &str,
) -> Result<(), CoreError> {
    if read_of(conn, create)?.is_none() {
        return Ok(());
    }
    let mut read = read_value(conn, create)?;
    let mut moved = false;
    for edge in read
        .get_mut("held")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
        .filter_map(|held| held["edges"].as_object_mut())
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
