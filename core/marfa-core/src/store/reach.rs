use super::completeness::{
    hydration_complete, is_hidden, let_go_unless_kept, refilling, slice, slice_keeps_held,
    slice_query,
};
use super::marks::item_held;
use super::meta::{META_REFILL, meta_delete, meta_delete_under, meta_get, meta_set};
use super::rows::{WAITING, evict_item, forget_edge, whole_edge_types};
use super::stamps::read_back_owed;
use crate::error::CoreError;
use crate::model::{Subject, Tier};
use rusqlite::Connection;
use std::collections::HashSet;

pub fn clear_slice(conn: &Connection) -> Result<(), CoreError> {
    conn.execute_batch(
        "DELETE FROM tags;
         DELETE FROM edges;
         DELETE FROM items;
         DELETE FROM items_fts;
         DELETE FROM beneath;
         DELETE FROM beneath_reach;
         DELETE FROM table_rows;
         DELETE FROM item_tables;
         DELETE FROM rows_reread;",
    )?;
    forget_marks_of_the_walk(conn)
}

pub(crate) const META_BENEATH_SETTLE: &str = "beneath_settle";

pub(crate) const META_BENEATH_WHOLE: &str = "beneath_settle_whole";

/// Owes the slice's `beneath` a whole settle, or forgets one owed where the slice has no `beneath`. The reach the copy held stays until that settle
/// replaces it, so a row is judged by it while a refill lists.
pub(crate) fn owe_whole_settle(conn: &Connection) -> Result<(), CoreError> {
    if slice_query(conn)?.is_some_and(|query| query.beneath.is_some()) {
        bump_beneath_settle(conn)?;
        meta_set(conn, META_BENEATH_WHOLE, "true")
    } else {
        conn.execute("DELETE FROM beneath_reach", [])?;
        meta_delete(conn, META_BENEATH_SETTLE)?;
        meta_delete(conn, META_BENEATH_WHOLE)
    }
}

pub(crate) fn beneath_reach(conn: &Connection) -> Result<HashSet<String>, CoreError> {
    let mut statement = conn.prepare("SELECT id FROM beneath_reach")?;
    let ids = statement.query_map([], |row| row.get(0))?;
    Ok(ids.collect::<Result<_, _>>()?)
}

pub(crate) fn enter_beneath_reach(conn: &Connection, ids: &[String]) -> Result<(), CoreError> {
    let mut statement =
        conn.prepare_cached("INSERT OR IGNORE INTO beneath_reach (id) VALUES (?1)")?;
    for id in ids {
        statement.execute([id])?;
    }
    Ok(())
}

pub(crate) fn leave_beneath_reach(conn: &Connection, ids: &[String]) -> Result<(), CoreError> {
    let mut statement = conn.prepare_cached("DELETE FROM beneath_reach WHERE id = ?1")?;
    for id in ids {
        statement.execute([id])?;
    }
    Ok(())
}

pub(crate) fn item_ids(conn: &Connection) -> Result<Vec<String>, CoreError> {
    let mut statement = conn.prepare("SELECT id FROM items")?;
    let ids = statement.query_map([], |row| row.get(0))?;
    Ok(ids.collect::<Result<_, _>>()?)
}

fn bump_beneath_settle(conn: &Connection) -> Result<(), CoreError> {
    conn.execute(
        "INSERT INTO meta (key, value) VALUES (?1, '1')
           ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1",
        [META_BENEATH_SETTLE],
    )?;
    Ok(())
}

/// A condition on `edges` that the `parent-of` edges a walk of `beneath`
/// follows meet. While a refill runs, an edge it has not brought may be gone
/// from the server and leaves at its sweep, so only those it brought and
/// those a waiting write of this device's names or carries are followed.
pub(crate) fn beneath_edges(conn: &Connection) -> Result<String, CoreError> {
    Ok(if refilling(conn)? {
        format!("({BROUGHT} OR {})", waiting_edges())
    } else {
        "1".into()
    })
}

const BROUGHT: &str = "EXISTS (SELECT 1 FROM meta WHERE meta.key = 'edge_brought/' || edges.id)";

/// A condition on `edges`: a waiting write names the edge, or a waiting create carries it, which shows it at version 0 from its item.
fn waiting_edges() -> String {
    format!(
        "(edges.id IN (SELECT edge_id FROM queue WHERE edge_id IS NOT NULL AND {WAITING})
          OR edges.version = 0 AND edges.from_id IN (
               SELECT item_id FROM queue WHERE kind = 'create_item' AND {WAITING}))"
    )
}

pub(super) fn edge_brought(id: &str) -> String {
    format!("{EDGE_BROUGHT}{id}")
}

const EDGE_BROUGHT: &str = "edge_brought/";

pub fn refill_brought_edge(conn: &Connection, id: &str) -> Result<bool, CoreError> {
    Ok(meta_get(conn, &edge_brought(id))?.is_some())
}

const REFUSED_OLDER: &str = "refused_older/";

fn refused_older_key(subject: Subject, id: &str) -> String {
    let subject = match subject {
        Subject::Item => "item",
        Subject::Edge => "edge",
    };
    format!("{REFUSED_OLDER}{subject}/{id}")
}

pub(crate) fn note_refused_older(
    conn: &Connection,
    subject: Subject,
    id: &str,
) -> Result<(), CoreError> {
    if hydration_complete(conn)? && !refilling(conn)? {
        return Ok(());
    }
    meta_set(conn, &refused_older_key(subject, id), "true")
}

pub fn refused_older(conn: &Connection, subject: Subject, id: &str) -> Result<bool, CoreError> {
    Ok(meta_get(conn, &refused_older_key(subject, id))?.is_some())
}

pub(crate) fn refused_older_rows(conn: &Connection) -> Result<Vec<(Subject, String)>, CoreError> {
    Ok(super::meta::meta_under(conn, REFUSED_OLDER)?
        .into_iter()
        .filter_map(|(key, _)| match key.split_once('/') {
            Some(("item", id)) => Some((Subject::Item, id.to_string())),
            Some(("edge", id)) => Some((Subject::Edge, id.to_string())),
            _ => None,
        })
        .collect())
}

pub(crate) fn forget_refused_older(conn: &Connection) -> Result<(), CoreError> {
    meta_delete_under(conn, REFUSED_OLDER)
}

// `device/refill-sweep-link-answered`
const SWEEP_KEPT: &str = "sweep_kept/";

fn sweep_kept(subject: Subject, id: &str) -> String {
    let subject = match subject {
        Subject::Item => "item",
        Subject::Edge => "edge",
    };
    format!("{SWEEP_KEPT}{subject}/{id}")
}

/// Whether a refill found that the server no longer lists the row and nothing has brought it since (`device/read-back-missing-kept`).
pub(super) fn left_by_a_sweep(
    conn: &Connection,
    subject: Subject,
    id: &str,
) -> Result<bool, CoreError> {
    Ok(meta_get(conn, &sweep_kept(subject, id))?.is_some()
        && (subject == Subject::Edge || !crate::reach::answered(conn, id)?))
}

pub(super) fn edge_brought_since_sweep(conn: &Connection, id: &str) -> Result<(), CoreError> {
    meta_delete(conn, &sweep_kept(Subject::Edge, id))
}

fn forget_marks_of_the_walk(conn: &Connection) -> Result<(), CoreError> {
    for prefix in [
        SWEEP_KEPT,
        "item_listed/",
        crate::reach::UNLISTED_BEFORE,
        "item_early/",
        EDGE_BROUGHT,
        super::write_state::MADE,
        REFUSED_OLDER,
    ] {
        meta_delete_under(conn, prefix)?;
    }
    Ok(())
}

pub fn start_refill(conn: &Connection) -> Result<(), CoreError> {
    conn.execute_batch("DELETE FROM rows_reread;")?;
    conn.execute(
        "INSERT OR REPLACE INTO meta (key, value)
         SELECT ?2 || substr(key, length(?1) + 1), 'false' FROM meta
          WHERE key >= ?1 AND key < ?3 AND value = 'false'",
        rusqlite::params![
            "item_listed/",
            crate::reach::UNLISTED_BEFORE,
            super::meta::prefix_end("item_listed/")
        ],
    )?;
    meta_delete_under(conn, "item_listed/")?;
    meta_delete_under(conn, "item_early/")?;
    meta_delete_under(conn, EDGE_BROUGHT)?;
    meta_delete_under(conn, SWEEP_KEPT)?;
    forget_refused_older(conn)
}

fn named_by_waiting() -> String {
    format!(
        "SELECT id FROM (
         SELECT item_id AS id FROM queue WHERE {WAITING}
         UNION SELECT to_id FROM queue WHERE {WAITING}
         UNION SELECT json_extract(payload, '$.from_id') FROM queue
                WHERE {WAITING} AND edge_id IS NOT NULL AND json_valid(payload)
         UNION SELECT json_extract(payload, '$.to_id') FROM queue
                WHERE {WAITING} AND edge_id IS NOT NULL AND json_valid(payload)
         UNION SELECT edges.from_id FROM edges JOIN queue ON queue.edge_id = edges.id
                WHERE {WAITING}
         UNION SELECT edges.to_id FROM edges JOIN queue ON queue.edge_id = edges.id
                WHERE {WAITING}
         UNION SELECT edges.to_id FROM edges JOIN queue ON queue.item_id = edges.from_id
                WHERE edges.version = 0 AND queue.kind = 'create_item' AND {WAITING}
         ) WHERE id IS NOT NULL"
    )
}

pub(crate) fn named_by_waiting_writes(conn: &Connection) -> Result<HashSet<String>, CoreError> {
    let mut statement = conn.prepare(&named_by_waiting())?;
    let rows = statement.query_map([], |row| row.get(0))?;
    Ok(rows.collect::<Result<HashSet<String>, _>>()?)
}

pub fn waiting_write_names(conn: &Connection, id: &str) -> Result<bool, CoreError> {
    Ok(conn.query_row(
        &format!(
            "SELECT EXISTS (SELECT 1 FROM ({}) AS named WHERE named.id = ?1)",
            named_by_waiting()
        ),
        [id],
        |row| row.get(0),
    )?)
}

// A write to an item itself is left out: its answer has the item read again, and that read lets it go.
pub(super) fn kept_by_write(conn: &Connection, id: &str) -> Result<Vec<String>, CoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT queue.item_id, queue.to_id,
                CASE WHEN json_valid(queue.payload) THEN json_extract(queue.payload, '$.from_id') END,
                CASE WHEN json_valid(queue.payload) THEN json_extract(queue.payload, '$.to_id') END,
                edges.from_id, edges.to_id
           FROM queue LEFT JOIN edges ON edges.id = queue.edge_id
          WHERE queue.id = ?1
            AND (queue.edge_id IS NOT NULL OR queue.kind IN ('write_rows', 'undo_rows'))",
    )?;
    let mut ends = Vec::new();
    let mut rows = statement.query([id])?;
    while let Some(row) = rows.next()? {
        for column in 0..6 {
            if let Some(end) = row.get::<_, Option<String>>(column)?
                && !ends.contains(&end)
            {
                ends.push(end);
            }
        }
    }
    let mut carried = conn.prepare_cached(
        "SELECT DISTINCT target.value
           FROM queue,
                json_each(CASE WHEN json_valid(queue.payload) THEN queue.payload ELSE '{}' END,
                          '$.edges') AS drawn,
                json_each(drawn.value) AS target
          WHERE queue.id = ?1 AND queue.kind = 'create_item'",
    )?;
    let targets = carried.query_map([id], |row| row.get(0))?;
    ends.extend(targets.collect::<Result<Vec<String>, _>>()?);
    Ok(ends)
}

// Until a read, an event or a sweep has said whether the server lists the item, only its fill can judge it. While a read of it is owed, the copy can show an edit the server refused, and the read judges it.
pub(super) fn let_go_of_kept(conn: &Connection, items: &[String]) -> Result<(), CoreError> {
    if items.is_empty() || slice(conn)?.is_none() {
        return Ok(());
    }
    for id in items {
        let mark = sweep_kept(Subject::Item, id);
        if (crate::reach::answered(conn, id)? || meta_get(conn, &mark)?.is_some())
            && item_held(conn, id)?
            && !read_back_owed(conn, Subject::Item, id)?
            && let_go_unless_kept(conn, &crate::catalog::load(conn)?, id)?
        {
            meta_delete(conn, &mark)?;
        }
    }
    Ok(())
}

pub(crate) fn held_hidden(
    conn: &Connection,
    catalog: &marfa_rules::catalog::Catalog,
) -> Result<Vec<String>, CoreError> {
    let Some((types, tier)) = slice(conn)? else {
        return Ok(Vec::new());
    };
    let mut statement = conn.prepare(
        "SELECT id, type, tier FROM items
          WHERE NOT EXISTS (SELECT 1 FROM pins WHERE pins.item_id = items.id)
          ORDER BY id",
    )?;
    let rows = statement.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Option<String>>(2)?,
        ))
    })?;
    let mut held = Vec::new();
    for row in rows {
        let (id, row_type, row_tier) = row?;
        if !is_hidden(&row_type) {
            continue;
        }
        let row_tier = Tier::parse_wire(row_tier.as_deref())?;
        if slice_keeps_held(catalog, &types, tier, &row_type, row_tier) {
            held.push(id);
        }
    }
    Ok(held)
}

pub fn sweep_refill(conn: &Connection) -> Result<(u64, u64), CoreError> {
    let unbrought = |sql: &str| -> Result<Vec<String>, CoreError> {
        let mut statement = conn.prepare(sql)?;
        let rows = statement.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<Result<Vec<String>, _>>()?)
    };
    let whole = whole_edge_types(conn)?;
    let named = named_by_waiting_writes(conn)?;
    let mut items = 0;
    for id in unbrought(&format!(
        "SELECT id FROM items
          WHERE NOT EXISTS (SELECT 1 FROM meta WHERE key = 'item_listed/' || items.id)
            AND NOT EXISTS (SELECT 1 FROM queue WHERE queue.item_id = items.id
                             AND queue.kind = 'create_item' AND {WAITING})
          ORDER BY id"
    ))? {
        if named.contains(&id) {
            meta_set(conn, &sweep_kept(Subject::Item, &id), "1")?;
        } else if evict_item(conn, &id, &whole)? {
            items += 1;
        }
    }
    let mut edges = 0;
    for id in unbrought(&format!(
        "SELECT id FROM edges WHERE NOT {BROUGHT} AND NOT {} ORDER BY id",
        waiting_edges()
    ))? {
        if forget_edge(conn, &id)? {
            edges += 1;
        }
    }
    for id in unbrought(&format!("SELECT id FROM edges WHERE NOT {BROUGHT}"))? {
        meta_set(conn, &sweep_kept(Subject::Edge, &id), "1")?;
    }
    meta_delete_under(conn, EDGE_BROUGHT)?;
    meta_delete(conn, META_REFILL)?;
    Ok((items, edges))
}
