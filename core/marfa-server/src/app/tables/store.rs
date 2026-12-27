use marfa_rules::fingerprint::{self, Digest};
use rusqlite::types::Value as Bound;
use rusqlite::{OptionalExtension, Row, Transaction, params, params_from_iter};
use serde_json::{Map, Value};

use super::Kept;
use super::search;
use super::sort_key::Sorted;
use crate::app::answers::Page;
use crate::app::clock::{Stamp, Unread};
use crate::app::query::Sql;
use crate::app::refusal::{Refusal, Result};

pub(super) const UNREAD: Unread<'static> = Unread {
    table: "row_batches",
    time: "at",
    scope: "1",
};

pub(super) struct Held {
    pub id: String,
    pub updated_at: String,
    pub values: Map<String, Value>,
    pub refs: Map<String, Value>,
    pub bytes: i64,
    pub version: i64,
    pub fingerprint: Option<Digest>,
}

// The columns `held` reads, in this order.
pub(super) const COLUMNS: &str =
    "r.id, r.updated_at, json(r.body), json(r.refs), r.version, r.fingerprint";
const KEY_AT: usize = 6;

pub(super) fn printed_len(values: &Map<String, Value>) -> i64 {
    marfa_rules::rows::printed_len(values) as i64
}

fn object_of(text: &str) -> Result<Map<String, Value>> {
    match serde_json::from_str(text) {
        Ok(Value::Object(values)) => Ok(values),
        _ => Err(Refusal::internal("a stored row does not read")),
    }
}

type Stored = (String, String, String, Option<String>, i64, Option<Digest>);

fn stored_of(row: &Row<'_>) -> rusqlite::Result<Stored> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
    ))
}

fn held((id, updated_at, body, refs, version, fingerprint): Stored) -> Result<Held> {
    let values = object_of(&body)?;
    Ok(Held {
        version,
        fingerprint,
        bytes: printed_len(&values),
        values,
        refs: refs
            .as_deref()
            .map(object_of)
            .transpose()?
            .unwrap_or_default(),
        id,
        updated_at,
    })
}

pub(super) fn table_seq(tx: &Transaction<'_>, seq: i64, table: &str) -> Result<Option<i64>> {
    Ok(tx
        .prepare_cached("SELECT seq FROM table_summaries WHERE item_seq = ?1 AND table_name = ?2")?
        .query_row(params![seq, table], |row| row.get(0))
        .optional()?)
}

pub(super) fn open(
    tx: &Transaction<'_>,
    seq: i64,
    table: &str,
    kept: &Kept,
    batch: &str,
    at: &str,
) -> Result<i64> {
    tx.prepare_cached(
        "INSERT INTO table_summaries \
         (item_seq, table_name, row_count, bytes, last_batch, changed_at, ordered_by, searched_by) \
         VALUES (?1, ?2, 0, 0, ?3, ?4, ?5, ?6) ON CONFLICT (item_seq, table_name) DO NOTHING",
    )?
    .execute(params![
        seq,
        table,
        batch,
        at,
        kept.order.as_ref().map(Sorted::signature),
        kept.searched.signature()
    ])?;
    table_seq(tx, seq, table)?.ok_or_else(|| Refusal::internal("a table summary did not land"))
}

pub(super) fn host_of_table(
    tx: &Transaction<'_>,
    table: i64,
) -> Result<Option<(String, String, String)>> {
    Ok(tx
        .prepare_cached(
            "SELECT i.type, json(i.properties), s.table_name FROM table_summaries s \
             JOIN items i ON i.seq = s.item_seq WHERE s.seq = ?1",
        )?
        .query_row([table], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .optional()?)
}

// Gives each unfilled row after `after` its fingerprint, and answers the last position it
// walked, or `None` once nothing is left.
pub(crate) fn fill_fingerprints(
    tx: &Transaction<'_>,
    after: (i64, &str),
    limit: i64,
) -> Result<Option<(i64, String)>> {
    let mut last = None;
    let mut filled = Vec::new();
    let mut statement = tx.prepare_cached(
        "SELECT table_seq, id, fingerprint IS NULL, \
         CASE WHEN json_valid(body, 8) THEN json(body) END FROM table_rows \
         WHERE (table_seq, id) > (?1, ?2) ORDER BY table_seq, id LIMIT ?3",
    )?;
    let mut found = statement.query(params![after.0, after.1, limit])?;
    while let Some(row) = found.next()? {
        let at: (i64, String) = (row.get(0)?, row.get(1)?);
        if row.get::<_, bool>(2)? {
            let body: Option<String> = row.get(3)?;
            match body.as_deref().map_or_else(
                || Err(Refusal::internal("a stored row does not read")),
                object_of,
            ) {
                Ok(values) => filled.push((at.clone(), fingerprint::row(&values))),
                Err(refusal) => tracing::warn!(
                    code = refusal.code.wire(),
                    "A stored row does not read, so its fingerprint stays unfilled"
                ),
            }
        }
        last = Some(at);
    }
    let mut update = tx.prepare_cached(
        "UPDATE table_rows SET fingerprint = ?3 WHERE table_seq = ?1 AND id = ?2",
    )?;
    for ((table, id), digest) in filled {
        update.execute(params![table, id, digest.as_slice()])?;
    }
    Ok(last)
}

pub(super) fn ordered_by(tx: &Transaction<'_>, table: i64) -> Result<Option<String>> {
    Ok(tx
        .prepare_cached("SELECT ordered_by FROM table_summaries WHERE seq = ?1")?
        .query_row([table], |row| row.get(0))
        .optional()?
        .flatten())
}

pub(super) fn row(tx: &Transaction<'_>, table: Option<i64>, id: &str) -> Result<Option<Held>> {
    let Some(table) = table else {
        return Ok(None);
    };
    tx.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM table_rows r WHERE r.table_seq = ?1 AND r.id = ?2"
    ))?
    .query_row(params![table, id], stored_of)
    .optional()?
    .map(held)
    .transpose()
}

// Above every version given, and not below the time of the write in milliseconds, so a server
// restored from a backup gives none it gave after the backup.
pub(super) fn next_version(tx: &Transaction<'_>, at_ms: i64) -> Result<i64> {
    Ok(tx
        .prepare_cached(
            "INSERT INTO row_version (only, last) VALUES (1, max(2, ?1)) \
             ON CONFLICT (only) DO UPDATE SET last = max(last + 1, ?1) RETURNING last",
        )?
        .query_row([at_ms], |row| row.get(0))?)
}

pub(super) fn raise_version(tx: &Transaction<'_>, version: i64) -> Result<()> {
    tx.prepare_cached(
        "INSERT INTO row_version (only, last) VALUES (1, ?1) \
         ON CONFLICT (only) DO UPDATE SET last = max(last, ?1)",
    )?
    .execute([version])?;
    Ok(())
}

pub(super) struct Written<'a> {
    pub table: i64,
    pub id: &'a str,
    pub at: &'a str,
    pub batch: i64,
    pub body: &'a str,
    pub refs: Option<&'a str>,
    pub order: Option<&'a Sorted>,
    pub version: i64,
}

impl Written<'_> {
    fn digest(&self) -> Result<Digest> {
        Ok(fingerprint::row(&object_of(self.body)?))
    }
}

pub(super) fn put(tx: &Transaction<'_>, row: &Written<'_>) -> Result<Digest> {
    let digest = row.digest()?;
    tx.prepare_cached(&format!(
        "INSERT INTO table_rows (table_seq, id, updated_at, batch, ord, refs, body, version, \
         fingerprint) VALUES (?1, ?2, ?3, ?4, {}, jsonb(?5), jsonb(?6), ?7, ?8) \
         ON CONFLICT (table_seq, id) DO UPDATE SET updated_at = ?3, batch = ?4, \
         ord = excluded.ord, refs = excluded.refs, body = excluded.body, version = ?7, \
         fingerprint = ?8",
        key_of(row.order, "?6", "?5")
    ))?
    .execute(params![
        row.table,
        row.id,
        row.at,
        row.batch,
        row.refs,
        row.body,
        row.version,
        digest.as_slice()
    ])?;
    Ok(digest)
}

pub(super) fn delete(tx: &Transaction<'_>, table: i64, id: &str) -> Result<Option<i64>> {
    let removed: Option<String> = tx
        .prepare_cached(
            "DELETE FROM table_rows WHERE table_seq = ?1 AND id = ?2 RETURNING json(body)",
        )?
        .query_row(params![table, id], |row| row.get(0))
        .optional()?;
    removed
        .map(|text| Ok(printed_len(&object_of(&text)?)))
        .transpose()
}

pub(super) fn marker(tx: &Transaction<'_>, table: i64, id: &str) -> Result<Option<i64>> {
    Ok(tx
        .prepare_cached("SELECT batch FROM table_rows WHERE table_seq = ?1 AND id = ?2")?
        .query_row(params![table, id], |row| row.get(0))
        .optional()?)
}

pub(super) fn set_marker(tx: &Transaction<'_>, table: i64, id: &str, mark: i64) -> Result<()> {
    tx.prepare_cached("UPDATE table_rows SET batch = ?3 WHERE table_seq = ?1 AND id = ?2")?
        .execute(params![table, id, mark])?;
    Ok(())
}

pub(super) fn open_batch(
    tx: &Transaction<'_>,
    table: i64,
    id: &str,
    at: &str,
    undoes: Option<&str>,
) -> Result<i64> {
    Ok(tx
        .prepare_cached(
            "INSERT INTO row_batches (id, table_seq, at, rows, undoes) VALUES (?1, ?2, ?3, 0, ?4) \
             RETURNING seq",
        )?
        .query_row(params![id, table, at, undoes], |row| row.get(0))?)
}

pub(super) fn close_batch(tx: &Transaction<'_>, batch: i64, rows: i64) -> Result<()> {
    tx.prepare_cached("UPDATE row_batches SET rows = ?2 WHERE seq = ?1")?
        .execute(params![batch, rows])?;
    Ok(())
}

/// Call once per row, before its first change in the batch.
pub(super) fn log_before(
    tx: &Transaction<'_>,
    batch: i64,
    table: i64,
    id: &str,
    held: bool,
    after: i64,
) -> Result<()> {
    if held {
        tx.prepare_cached(
            "INSERT INTO row_changes (batch, id, before_batch, after_batch, refs, body) \
             SELECT ?1, id, batch, ?4, refs, body FROM table_rows \
             WHERE table_seq = ?2 AND id = ?3",
        )?
        .execute(params![batch, table, id, after])?;
    } else {
        tx.prepare_cached(
            "INSERT INTO row_changes (batch, id, before_batch, after_batch, refs, body) \
             VALUES (?1, ?2, NULL, ?3, NULL, NULL)",
        )?
        .execute(params![batch, id, after])?;
    }
    Ok(())
}

pub(super) fn log_removed(tx: &Transaction<'_>, batch: i64, id: &str) -> Result<()> {
    tx.prepare_cached("UPDATE row_changes SET after_batch = NULL WHERE batch = ?1 AND id = ?2")?
        .execute(params![batch, id])?;
    Ok(())
}

pub(super) fn log_after_refs(tx: &Transaction<'_>, batch: i64, id: &str, refs: &str) -> Result<()> {
    tx.prepare_cached(
        "UPDATE row_changes SET after_refs = jsonb(?3) WHERE batch = ?1 AND id = ?2",
    )?
    .execute(params![batch, id, refs])?;
    Ok(())
}

pub(super) struct Logged {
    pub seq: i64,
    pub id: String,
    pub at: String,
    pub rows: i64,
    pub undoes: Option<String>,
}

fn logged_of(row: &Row<'_>) -> rusqlite::Result<Logged> {
    Ok(Logged {
        seq: row.get(0)?,
        id: row.get(1)?,
        at: row.get(2)?,
        rows: row.get(3)?,
        undoes: row.get(4)?,
    })
}

pub(super) fn batch(tx: &Transaction<'_>, table: i64, id: &str) -> Result<Option<Logged>> {
    Ok(tx
        .prepare_cached(
            "SELECT seq, id, at, rows, undoes FROM row_batches WHERE id = ?1 AND table_seq = ?2",
        )?
        .query_row(params![id, table], logged_of)
        .optional()?)
}

pub(super) fn batches(
    tx: &Transaction<'_>,
    table: i64,
    before: Option<i64>,
    limit: i64,
) -> Result<Vec<Logged>> {
    let mut statement = tx.prepare_cached(
        "SELECT seq, id, at, rows, undoes FROM row_batches \
         WHERE table_seq = ?1 AND seq < ?2 ORDER BY seq DESC LIMIT ?3",
    )?;
    let found =
        statement.query_map(params![table, before.unwrap_or(i64::MAX), limit], logged_of)?;
    Ok(found.collect::<rusqlite::Result<_>>()?)
}

pub(super) struct Before {
    pub batch: i64,
    pub values: Map<String, Value>,
    pub refs: Map<String, Value>,
}

pub(super) struct Change {
    pub id: String,
    pub before: Option<Before>,
    pub after: Option<i64>,
    pub after_refs: Map<String, Value>,
}

fn refs_of(refs: Option<&str>) -> Result<Map<String, Value>> {
    Ok(refs.map(object_of).transpose()?.unwrap_or_default())
}

pub(super) fn changes(tx: &Transaction<'_>, batch: i64) -> Result<Vec<Change>> {
    let mut statement = tx.prepare_cached(
        "SELECT id, before_batch, after_batch, json(body), json(refs), json(after_refs) \
         FROM row_changes WHERE batch = ?1 ORDER BY id",
    )?;
    let found = statement.query_map([batch], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<i64>>(1)?,
            row.get::<_, Option<i64>>(2)?,
            row.get::<_, Option<String>>(3)?,
            row.get::<_, Option<String>>(4)?,
            row.get::<_, Option<String>>(5)?,
        ))
    })?;
    found
        .map(|row| {
            let (id, before_batch, after, body, refs, after_refs) = row?;
            let before = match (before_batch, body) {
                (Some(batch), Some(body)) => Some(Before {
                    batch,
                    values: object_of(&body)?,
                    refs: refs_of(refs.as_deref())?,
                }),
                (None, None) => None,
                _ => return Err(Refusal::internal("a logged row change does not read")),
            };
            Ok(Change {
                id,
                before,
                after,
                after_refs: refs_of(after_refs.as_deref())?,
            })
        })
        .collect()
}

pub(super) fn summarize(
    tx: &Transaction<'_>,
    table: i64,
    count: i64,
    bytes: i64,
    batch: &str,
    at: &str,
) -> Result<()> {
    tx.prepare_cached(
        "UPDATE table_summaries SET row_count = row_count + ?2, bytes = bytes + ?3, \
         last_batch = ?4, changed_at = ?5 WHERE seq = ?1",
    )?
    .execute(params![table, count, bytes, batch, at])?;
    Ok(())
}

pub(super) struct Summary {
    pub table: String,
    pub row_count: i64,
    pub bytes: i64,
    pub last_batch: String,
    pub changed_at: String,
}

pub(crate) struct Hosted {
    pub key: i64,
    pub name: String,
    pub rows: i64,
    pub last_batch: String,
}

pub(super) fn hosted(tx: &Transaction<'_>, seq: i64) -> Result<Vec<Hosted>> {
    Ok(tx
        .prepare_cached(
            "SELECT seq, table_name, row_count, last_batch FROM table_summaries \
             WHERE item_seq = ?1 ORDER BY seq",
        )?
        .query_map([seq], |row| {
            Ok(Hosted {
                key: row.get(0)?,
                name: row.get(1)?,
                rows: row.get(2)?,
                last_batch: row.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

pub(super) fn summaries(tx: &Transaction<'_>, seq: i64) -> Result<Vec<Summary>> {
    let mut statement = tx.prepare_cached(
        "SELECT table_name, row_count, bytes, last_batch, changed_at FROM table_summaries \
         WHERE item_seq = ?1",
    )?;
    let found = statement.query_map([seq], |row| {
        Ok(Summary {
            table: row.get(0)?,
            row_count: row.get(1)?,
            bytes: row.get(2)?,
            last_batch: row.get(3)?,
            changed_at: row.get(4)?,
        })
    })?;
    Ok(found.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn page(tx: &Transaction<'_>, sql: &Sql, page: &mut Page<(Held, Bound)>) -> Result<()> {
    let mut statement = tx.prepare(&sql.text)?;
    let mut found = statement.query(params_from_iter(sql.values.iter()))?;
    while let Some(row) = found.next()? {
        if page.is_full() {
            break;
        }
        let stored = stored_of(row)?;
        let bytes = stored.2.len() + stored.3.as_ref().map_or(0, String::len);
        page.push((held(stored)?, row.get::<_, Bound>(KEY_AT)?), bytes);
    }
    Ok(())
}

pub(super) fn single(tx: &Transaction<'_>, sql: &Sql) -> Result<Vec<Bound>> {
    let mut statement = tx.prepare(&sql.text)?;
    let width = statement.column_count();
    let found = statement
        .query_row(params_from_iter(sql.values.iter()), |row| {
            (0..width).map(|at| row.get::<_, Bound>(at)).collect()
        })
        .optional()?;
    Ok(found.unwrap_or_default())
}

pub(super) fn every_row(tx: &Transaction<'_>, sql: &Sql) -> Result<Vec<Vec<Bound>>> {
    let mut statement = tx.prepare(&sql.text)?;
    let width = statement.column_count();
    let found = statement.query_map(params_from_iter(sql.values.iter()), |row| {
        (0..width).map(|at| row.get::<_, Bound>(at)).collect()
    })?;
    Ok(found.collect::<rusqlite::Result<_>>()?)
}

pub(super) struct Carried {
    pub table_seq: i64,
    pub item_seq: i64,
    pub item_id: String,
    pub type_id: String,
    pub source: String,
    pub properties: String,
    pub table: String,
    pub last_batch: String,
    pub bytes: i64,
}

pub(super) fn carried_tables(
    tx: &Transaction<'_>,
    mut each: impl FnMut(Carried) -> Result<()>,
) -> Result<()> {
    let mut statement = tx.prepare(
        "SELECT s.seq, i.seq, i.id, i.type, i.source, json(i.properties), s.table_name, s.last_batch, s.bytes \
         FROM items i JOIN table_summaries s ON s.item_seq = i.seq WHERE s.row_count > 0 \
         ORDER BY i.id, s.table_name",
    )?;
    let mut found = statement.query([])?;
    while let Some(row) = found.next()? {
        each(Carried {
            table_seq: row.get(0)?,
            item_seq: row.get(1)?,
            item_id: row.get(2)?,
            type_id: row.get(3)?,
            source: row.get(4)?,
            properties: row.get(5)?,
            table: row.get(6)?,
            last_batch: row.get(7)?,
            bytes: row.get(8)?,
        })?;
    }
    Ok(())
}

pub(super) fn rows_after(
    tx: &Transaction<'_>,
    table: i64,
    after: &str,
    limit: i64,
) -> Result<Vec<Held>> {
    let mut statement = tx.prepare_cached(&format!(
        "SELECT {COLUMNS} FROM table_rows r WHERE r.table_seq = ?1 AND r.id > ?2 \
         ORDER BY r.id LIMIT ?3"
    ))?;
    let found = statement.query_map(params![table, after, limit], stored_of)?;
    found.map(|row| held(row?)).collect()
}

/// The mark of a row no logged batch left: `row_batches` numbers its batches from 1.
pub(super) const UNLOGGED: i64 = 0;

pub(super) fn insert(tx: &Transaction<'_>, row: &Written<'_>) -> Result<Digest> {
    let digest = row.digest()?;
    tx.prepare_cached(&format!(
        "INSERT INTO table_rows (table_seq, id, updated_at, batch, ord, refs, body, version, \
         fingerprint) VALUES (?1, ?2, ?3, ?4, {}, jsonb(?5), jsonb(?6), ?7, ?8)",
        key_of(row.order, "?6", "?5")
    ))?
    .execute(params![
        row.table,
        row.id,
        row.at,
        row.batch,
        row.refs,
        row.body,
        row.version,
        digest.as_slice()
    ])?;
    Ok(digest)
}

pub(super) fn held_tables(tx: &Transaction<'_>, seq: i64) -> Result<Vec<String>> {
    let mut statement = tx.prepare_cached(
        "SELECT table_name FROM table_summaries WHERE item_seq = ?1 AND row_count > 0 \
         ORDER BY table_name",
    )?;
    let found = statement.query_map([seq], |row| row.get(0))?;
    Ok(found.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn held_tables_of_type(tx: &Transaction<'_>, type_id: &str) -> Result<Vec<String>> {
    let mut statement = tx.prepare_cached(
        "SELECT DISTINCT s.table_name FROM table_summaries s JOIN items i ON i.seq = s.item_seq \
         WHERE i.type = ?1 AND s.row_count > 0 ORDER BY s.table_name",
    )?;
    let found = statement.query_map([type_id], |row| row.get(0))?;
    Ok(found.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn column_held(
    tx: &Transaction<'_>,
    type_id: &str,
    table: &str,
    column: &str,
) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM items i \
         JOIN table_summaries s ON s.item_seq = i.seq AND s.table_name = ?2 \
         JOIN table_rows r ON r.table_seq = s.seq \
         WHERE i.type = ?1 AND json_type(r.body, ?3) IS NOT NULL \
         AND json_type(r.body, ?3) <> 'null')",
        params![type_id, table, format!("$.{column}")],
        |row| row.get(0),
    )?)
}

pub(super) fn item_column_held(
    tx: &Transaction<'_>,
    seq: i64,
    table: &str,
    column: &str,
) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM table_summaries s \
         JOIN table_rows r ON r.table_seq = s.seq \
         WHERE s.item_seq = ?1 AND s.table_name = ?2 AND json_type(r.body, ?3) IS NOT NULL \
         AND json_type(r.body, ?3) <> 'null')",
        params![seq, table, format!("$.{column}")],
        |row| row.get(0),
    )?)
}

pub(super) fn holders_of_type(tx: &Transaction<'_>, type_id: &str) -> Result<Vec<(i64, String)>> {
    let mut statement = tx.prepare_cached(
        "SELECT i.seq, json(i.properties) FROM items i WHERE i.type = ?1 AND EXISTS \
         (SELECT 1 FROM table_summaries s WHERE s.item_seq = i.seq AND s.row_count > 0) \
         ORDER BY i.seq",
    )?;
    let found = statement.query_map([type_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(found.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn naming_own_table(
    tx: &Transaction<'_>,
    type_id: &str,
) -> Result<Vec<(String, String)>> {
    let mut statement = tx.prepare_cached(
        "SELECT id, json(properties) FROM items \
         WHERE type = ?1 AND (json_type(properties, '$.columns') IS NOT NULL \
         OR json_type(properties, '$.order') IS NOT NULL) ORDER BY seq",
    )?;
    let found = statement.query_map([type_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(found.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn own_columns_naming(
    tx: &Transaction<'_>,
    types: &[&str],
    type_id: &str,
) -> Result<Vec<(String, String, String)>> {
    if types.is_empty() {
        return Ok(Vec::new());
    }
    let marks = vec!["?"; types.len()].join(", ");
    let sql = format!(
        "SELECT i.id, i.type, c.key FROM items i, json_each(i.properties, '$.columns') c, \
         json_each(c.value, '$.type_constraints') t \
         WHERE i.type IN ({marks}) AND t.value = ?"
    );
    let mut statement = tx.prepare(&sql)?;
    let bound = types.iter().copied().chain([type_id]);
    let found = statement.query_map(rusqlite::params_from_iter(bound), |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?))
    })?;
    Ok(found.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn doom(tx: &Transaction<'_>, seq: i64) -> Result<bool> {
    super::keys::forget_tables_of(tx, seq)?;
    for queue in [
        "table_rows_reordering",
        "table_rows_reindexing",
        "table_rows_recording",
    ] {
        tx.prepare_cached(&format!(
            "DELETE FROM {queue} WHERE table_seq IN \
             (SELECT seq FROM table_summaries WHERE item_seq = ?1)"
        ))?
        .execute([seq])?;
    }
    let held = tx
        .prepare_cached(
            "INSERT OR IGNORE INTO table_rows_purging (table_seq) \
             SELECT s.seq FROM table_summaries s WHERE s.item_seq = ?1 \
             AND (EXISTS (SELECT 1 FROM table_rows r WHERE r.table_seq = s.seq) \
             OR EXISTS (SELECT 1 FROM row_batches b WHERE b.table_seq = s.seq) \
             OR EXISTS (SELECT 1 FROM table_row_keys k WHERE k.table_seq = s.seq))",
        )?
        .execute([seq])?
        > 0;
    tx.prepare_cached("DELETE FROM table_summaries WHERE item_seq = ?1")?
        .execute([seq])?;
    Ok(held)
}

#[derive(Default)]
pub(super) struct Removed {
    pub keys: i64,
    pub rows: i64,
    pub batches: i64,
    pub changes: i64,
}

pub(super) fn remove_page(tx: &Transaction<'_>, limit: i64) -> Result<Option<Removed>> {
    let Some(table) = tx
        .prepare_cached("SELECT table_seq FROM table_rows_purging ORDER BY table_seq LIMIT 1")?
        .query_row([], |row| row.get::<_, i64>(0))
        .optional()?
    else {
        return Ok(None);
    };
    let keys = super::keys::remove_keys(tx, table, limit)?;
    if keys > 0 {
        return Ok(Some(Removed {
            keys,
            ..Removed::default()
        }));
    }
    let mut statement = tx.prepare_cached(
        "SELECT seq, rows FROM row_batches WHERE table_seq = ?1 ORDER BY seq LIMIT ?2",
    )?;
    let oldest = statement
        .query_map(params![table, limit], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut through = None;
    let mut taken = 0;
    for (seq, rows) in oldest {
        if through.is_some() && taken + rows > limit {
            break;
        }
        through = Some(seq);
        taken += rows;
    }
    if let Some(through) = through {
        // A batch goes only once its last change has, so no page leaves a change without it.
        let changes = tx
            .prepare_cached(
                "DELETE FROM row_changes WHERE (batch, id) IN (SELECT c.batch, c.id \
                 FROM row_batches b JOIN row_changes c ON c.batch = b.seq \
                 WHERE b.table_seq = ?1 AND b.seq <= ?2 LIMIT ?3)",
            )?
            .execute(params![table, through, limit])? as i64;
        if changes == limit {
            return Ok(Some(Removed {
                changes,
                ..Removed::default()
            }));
        }
        let batches = tx
            .prepare_cached("DELETE FROM row_batches WHERE table_seq = ?1 AND seq <= ?2")?
            .execute(params![table, through])? as i64;
        return Ok(Some(Removed {
            batches,
            changes,
            ..Removed::default()
        }));
    }
    let ids: Vec<String> = tx
        .prepare_cached("SELECT id FROM table_rows WHERE table_seq = ?1 ORDER BY id LIMIT ?2")?
        .query_map(params![table, limit], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for id in &ids {
        search::forget(tx, table, id)?;
    }
    let rows = match ids.last() {
        Some(last) => tx
            .prepare_cached("DELETE FROM table_rows WHERE table_seq = ?1 AND id <= ?2")?
            .execute(params![table, last])? as i64,
        None => 0,
    };
    if rows < limit {
        tx.prepare_cached("DELETE FROM table_rows_purging WHERE table_seq = ?1")?
            .execute([table])?;
    }
    Ok(Some(Removed {
        rows,
        ..Removed::default()
    }))
}

pub(super) fn orphan_page(tx: &Transaction<'_>, limit: i64) -> Result<Option<Removed>> {
    let changes = tx
        .prepare_cached(
            "DELETE FROM row_changes WHERE (batch, id) IN (SELECT batch, id FROM row_changes \
             WHERE batch < coalesce((SELECT min(seq) FROM row_batches), 9223372036854775807) \
             ORDER BY batch, id LIMIT ?1)",
        )?
        .execute([limit])? as i64;
    Ok((changes > 0).then_some(Removed {
        changes,
        ..Removed::default()
    }))
}

/// A batch whose time does not read stops the page, so it and every later batch stay.
pub(super) fn expire_page(
    tx: &Transaction<'_>,
    cutoff: &str,
    limit: i64,
) -> Result<Option<Removed>> {
    let mut statement =
        tx.prepare_cached("SELECT seq, at, rows FROM row_batches ORDER BY seq LIMIT ?1")?;
    let oldest = statement
        .query_map([limit], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut through = None;
    let mut taken = 0;
    for (seq, at, rows) in oldest {
        // A time that reads is in the one stored form, so it compares as text.
        if Stamp::parsed(&at).is_none() || at.as_str() >= cutoff {
            break;
        }
        if through.is_some() && taken + rows > limit {
            break;
        }
        through = Some(seq);
        taken += rows;
    }
    let Some(through) = through else {
        return Ok(None);
    };
    let changes = tx
        .prepare_cached("DELETE FROM row_changes WHERE batch <= ?1")?
        .execute([through])? as i64;
    let batches = tx
        .prepare_cached("DELETE FROM row_batches WHERE seq <= ?1")?
        .execute([through])? as i64;
    Ok(Some(Removed {
        batches,
        changes,
        ..Removed::default()
    }))
}

pub(super) struct Ordering {
    pub table_seq: i64,
    pub table: String,
    pub row_count: i64,
    pub ordered_by: Option<String>,
    pub rebuilding: Option<Option<String>>,
}

fn orderings(
    tx: &Transaction<'_>,
    filter: &str,
    key: &dyn rusqlite::ToSql,
) -> Result<Vec<Ordering>> {
    let mut statement = tx.prepare_cached(&format!(
        "SELECT s.seq, s.table_name, s.row_count, s.ordered_by, q.table_seq IS NOT NULL, q.target \
         FROM table_summaries s LEFT JOIN table_rows_reordering q ON q.table_seq = s.seq \
         WHERE {filter}"
    ))?;
    let found = statement.query_map([key], |row| {
        Ok(Ordering {
            table_seq: row.get(0)?,
            table: row.get(1)?,
            row_count: row.get(2)?,
            ordered_by: row.get(3)?,
            rebuilding: match row.get::<_, bool>(4)? {
                true => Some(row.get(5)?),
                false => None,
            },
        })
    })?;
    Ok(found.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn orderings_of_item(tx: &Transaction<'_>, seq: i64) -> Result<Vec<Ordering>> {
    orderings(tx, "s.item_seq = ?1", &seq)
}

pub(super) fn orderings_of_type(tx: &Transaction<'_>, type_id: &str) -> Result<Vec<Ordering>> {
    orderings(
        tx,
        "s.item_seq IN (SELECT seq FROM items WHERE type = ?1)",
        &type_id,
    )
}

fn key_of(order: Option<&Sorted>, body: &str, refs: &str) -> String {
    order.map_or_else(
        || "NULL".to_string(),
        |order| order.stored_key_sql(body, refs),
    )
}

pub(super) fn reorder_whole(
    tx: &Transaction<'_>,
    table: i64,
    order: Option<&Sorted>,
) -> Result<()> {
    tx.execute(
        &format!(
            "UPDATE table_rows SET ord = {} WHERE table_seq = ?1",
            key_of(order, "body", "refs")
        ),
        [table],
    )?;
    tx.prepare_cached("DELETE FROM table_rows_reordering WHERE table_seq = ?1")?
        .execute([table])?;
    tx.prepare_cached("UPDATE table_summaries SET ordered_by = ?2 WHERE seq = ?1")?
        .execute(params![table, order.map(Sorted::signature)])?;
    Ok(())
}

pub(super) fn reorder_later(
    tx: &Transaction<'_>,
    table: i64,
    order: Option<&Sorted>,
) -> Result<()> {
    tx.prepare_cached(
        "INSERT INTO table_rows_reordering (table_seq, target, after_id) VALUES (?1, ?2, NULL) \
         ON CONFLICT (table_seq) DO UPDATE SET target = ?2, after_id = NULL",
    )?
    .execute(params![table, order.map(Sorted::signature)])?;
    tx.prepare_cached("UPDATE table_summaries SET ordered_by = NULL WHERE seq = ?1")?
        .execute([table])?;
    Ok(())
}

pub(super) fn reorder_page(tx: &Transaction<'_>, limit: i64) -> Result<Option<i64>> {
    let Some((table, target, after)) = tx
        .prepare_cached(
            "SELECT table_seq, target, after_id FROM table_rows_reordering ORDER BY table_seq LIMIT 1",
        )?
        .query_row([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?, row.get::<_, Option<String>>(2)?))
        })
        .optional()?
    else {
        return Ok(None);
    };
    let order = target.as_deref().and_then(Sorted::from_signature);
    let mut statement = tx.prepare(&format!(
        "UPDATE table_rows SET ord = {} WHERE table_seq = ?1 AND id IN \
         (SELECT id FROM table_rows WHERE table_seq = ?1 AND id > ?2 ORDER BY id LIMIT ?3) \
         RETURNING id",
        key_of(order.as_ref(), "body", "refs")
    ))?;
    let ids = statement
        .query_map(params![table, after.unwrap_or_default(), limit], |row| {
            row.get::<_, String>(0)
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let taken = ids.len() as i64;
    match ids.into_iter().max() {
        Some(last) if taken == limit => {
            tx.prepare_cached(
                "UPDATE table_rows_reordering SET after_id = ?2 WHERE table_seq = ?1",
            )?
            .execute(params![table, last])?;
        }
        _ => {
            tx.prepare_cached("DELETE FROM table_rows_reordering WHERE table_seq = ?1")?
                .execute([table])?;
            tx.prepare_cached("UPDATE table_summaries SET ordered_by = ?2 WHERE seq = ?1")?
                .execute(params![table, target])?;
        }
    }
    Ok(Some(taken))
}

pub(super) fn record_later<'a>(
    tx: &Transaction<'_>,
    table: i64,
    columns: impl IntoIterator<Item = &'a String>,
) -> Result<()> {
    let mut statement = tx.prepare_cached(
        "INSERT INTO table_rows_recording (table_seq, name, after_id) VALUES (?1, ?2, NULL) \
         ON CONFLICT (table_seq, name) DO UPDATE SET after_id = NULL",
    )?;
    for column in columns {
        statement.execute(params![table, column])?;
    }
    Ok(())
}

pub(super) fn record_never<'a>(
    tx: &Transaction<'_>,
    table: i64,
    columns: impl IntoIterator<Item = &'a String>,
) -> Result<()> {
    let mut statement =
        tx.prepare_cached("DELETE FROM table_rows_recording WHERE table_seq = ?1 AND name = ?2")?;
    for column in columns {
        statement.execute(params![table, column])?;
    }
    Ok(())
}

pub(super) fn record_page(tx: &Transaction<'_>, limit: i64) -> Result<Option<i64>> {
    let Some((table, column, after)) = tx
        .prepare_cached(
            "SELECT table_seq, name, after_id FROM table_rows_recording \
             ORDER BY table_seq, name LIMIT 1",
        )?
        .query_row([], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })
        .optional()?
    else {
        return Ok(None);
    };
    let after = after.unwrap_or_default();
    let (taken, last): (i64, Option<String>) = tx
        .prepare_cached(
            "SELECT count(*), max(id) FROM (SELECT id FROM table_rows \
             WHERE table_seq = ?1 AND id > ?2 ORDER BY id LIMIT ?3)",
        )?
        .query_row(params![table, after, limit], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?;
    let mut recorded = 0;
    if let Some(through) = &last {
        let path = format!("$.{column}");
        recorded = tx
            .prepare_cached(
                "UPDATE table_rows SET refs = jsonb_set(coalesce(refs, jsonb('{}')), ?4, json_extract(body, ?4)) \
                 WHERE table_seq = ?1 AND id > ?2 AND id <= ?3 \
                 AND json_type(body, ?4) = 'text' \
                 AND (refs IS NULL OR json_extract(refs, ?4) IS NULL) \
                 AND EXISTS (SELECT 1 FROM items x WHERE x.id = json_extract(body, ?4))",
            )?
            .execute(params![table, after, through, path])? as i64;
    }
    match last {
        Some(through) if taken == limit => {
            tx.prepare_cached(
                "UPDATE table_rows_recording SET after_id = ?3 WHERE table_seq = ?1 AND name = ?2",
            )?
            .execute(params![table, column, through])?;
        }
        _ => {
            tx.prepare_cached(
                "DELETE FROM table_rows_recording WHERE table_seq = ?1 AND name = ?2",
            )?
            .execute(params![table, column])?;
        }
    }
    Ok(Some(recorded))
}

#[cfg(test)]
mod tests {
    use super::*;

    const OLD: &str = "2000-01-01T00:00:00.000Z";
    const CUTOFF: &str = "2001-01-01T00:00:00.000Z";

    fn orphans(tx: &Transaction<'_>) -> i64 {
        tx.query_row(
            "SELECT count(*) FROM row_changes c \
             WHERE NOT EXISTS (SELECT 1 FROM row_batches b WHERE b.seq = c.batch)",
            [],
            |row| row.get(0),
        )
        .unwrap()
    }

    fn logged(batches: &[(i64, i64, i64)]) -> rusqlite::Connection {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&db).unwrap();
        for &(table, batch, rows) in batches {
            db.execute(
                "INSERT INTO row_batches (seq, id, table_seq, at, rows) VALUES (?1, ?1, ?2, ?3, ?4)",
                params![batch, table, OLD, rows],
            )
            .unwrap();
            for row in 0..rows {
                db.execute(
                    "INSERT INTO row_changes (batch, id, after_batch) VALUES (?1, ?2, ?1)",
                    params![batch, format!("{row}")],
                )
                .unwrap();
            }
        }
        db
    }

    fn count(tx: &Transaction<'_>, sql: &str) -> i64 {
        tx.query_row(sql, [], |row| row.get(0)).unwrap()
    }

    #[test]
    fn every_page_of_expiry_takes_a_batch_with_all_its_changes() {
        let mut db = logged(&[
            (1, 1, 600),
            (1, 2, 600),
            (1, 3, 900),
            (1, 4, 50),
            (1, 5, 50),
        ]);
        let tx = db.transaction().unwrap();
        // A kill lands between pages, so each page must leave no change without its batch.
        let mut pages = Vec::new();
        while let Some(page) = expire_page(&tx, CUTOFF, 1_000).unwrap() {
            assert_eq!(orphans(&tx), 0);
            pages.push((page.batches, page.changes));
        }
        assert_eq!(pages, [(1, 600), (1, 600), (3, 1_000)]);
        assert_eq!(
            orphan_page(&tx, 1_000).unwrap().map(|page| page.changes),
            None
        );
    }

    #[test]
    fn every_page_of_a_purge_leaves_each_change_its_batch_and_ends_with_the_whole_log() {
        let mut db = logged(&[
            (1, 1, 600),
            (1, 2, 2_500),
            (2, 3, 10),
            (1, 4, 50),
            (1, 5, 50),
        ]);
        let tx = db.transaction().unwrap();
        tx.execute("INSERT INTO table_rows_purging (table_seq) VALUES (1)", [])
            .unwrap();
        let mut pages = Vec::new();
        while let Some(page) = remove_page(&tx, 1_000).unwrap() {
            assert_eq!(orphans(&tx), 0);
            pages.push((page.batches, page.changes));
        }
        assert_eq!(
            pages,
            [(1, 600), (0, 1_000), (0, 1_000), (1, 500), (2, 100), (0, 0)]
        );
        assert_eq!(
            count(&tx, "SELECT count(*) FROM row_batches WHERE table_seq = 1"),
            0
        );
        assert_eq!(
            count(&tx, "SELECT count(*) FROM row_changes WHERE batch = 3"),
            10
        );
        assert_eq!(count(&tx, "SELECT count(*) FROM row_changes"), 10);
    }

    #[test]
    fn a_purge_removes_the_sort_keys_of_its_table_in_pages_and_no_others() {
        let mut db = logged(&[]);
        let tx = db.transaction().unwrap();
        for (table, keys) in [(1, 2_500), (2, 10)] {
            for n in 0..keys {
                tx.execute(
                    "INSERT INTO table_row_keys (table_seq, name, key, id) VALUES (?1, 'a', ?2, ?2)",
                    params![table, format!("{n:05}")],
                )
                .unwrap();
            }
        }
        tx.execute("INSERT INTO table_rows_purging (table_seq) VALUES (1)", [])
            .unwrap();
        let mut pages = 0;
        while remove_page(&tx, 1_000).unwrap().is_some() {
            pages += 1;
        }
        assert_eq!(pages, 4);
        assert_eq!(
            count(
                &tx,
                "SELECT count(*) FROM table_row_keys WHERE table_seq = 1"
            ),
            0
        );
        assert_eq!(
            count(
                &tx,
                "SELECT count(*) FROM table_row_keys WHERE table_seq = 2"
            ),
            10
        );
    }
    fn recording(rows: i64) -> rusqlite::Connection {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&db).unwrap();
        db.execute(
            "INSERT INTO items (id, type, state, tier, source, version, schema_version, \
             occurred_at, created_at, updated_at, last_activity_at, properties) \
             VALUES ('named', 'user.note', 'active', 'library', 's', 1, 0, 't', 't', 't', 't', jsonb('{}'))",
            [],
        )
        .unwrap();
        db.execute(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?1) \
             INSERT INTO table_rows (table_seq, id, updated_at, batch, refs, body) \
             SELECT 1, printf('%05d', i), 't', 0, NULL, jsonb('{\"a\":\"named\",\"b\":\"named\"}') FROM n",
            [rows],
        )
        .unwrap();
        db.execute(
            "UPDATE table_rows SET body = jsonb('{\"a\":\"unknown\",\"b\":\"named\"}') WHERE id = '00002'",
            [],
        )
        .unwrap();
        db.execute(
            "UPDATE table_rows SET refs = jsonb('{\"a\":\"kept\"}') WHERE id = '00003'",
            [],
        )
        .unwrap();
        db
    }

    fn refs_of(tx: &Transaction<'_>, id: &str) -> Option<String> {
        tx.query_row(
            "SELECT json(refs) FROM table_rows WHERE table_seq = 1 AND id = ?1",
            [id],
            |row| row.get(0),
        )
        .unwrap()
    }

    #[test]
    fn recording_references_takes_a_page_of_rows_and_resumes_after_it() {
        let mut db = recording(2_500);
        let tx = db.transaction().unwrap();
        record_later(&tx, 1, &["a".to_string()]).unwrap();
        let mut pages = Vec::new();
        while let Some(recorded) = record_page(&tx, 1_000).unwrap() {
            pages.push(recorded);
        }
        assert_eq!(pages, [998, 1_000, 500]);
        assert_eq!(refs_of(&tx, "00001").as_deref(), Some("{\"a\":\"named\"}"));
        assert_eq!(refs_of(&tx, "02500").as_deref(), Some("{\"a\":\"named\"}"));
        assert_eq!(count(&tx, "SELECT count(*) FROM table_rows_recording"), 0);
    }

    #[test]
    fn recording_references_leaves_a_text_naming_no_item_and_a_reference_already_held() {
        let mut db = recording(10);
        let tx = db.transaction().unwrap();
        record_later(&tx, 1, &["a".to_string()]).unwrap();
        while record_page(&tx, 1_000).unwrap().is_some() {}
        assert_eq!(refs_of(&tx, "00002"), None);
        assert_eq!(refs_of(&tx, "00003").as_deref(), Some("{\"a\":\"kept\"}"));
        assert_eq!(
            count(
                &tx,
                "SELECT count(*) FROM table_rows WHERE json_extract(refs, '$.b') IS NOT NULL"
            ),
            0
        );
    }

    #[test]
    fn recording_references_stops_for_a_column_that_stops_being_an_item() {
        let mut db = recording(2_500);
        let tx = db.transaction().unwrap();
        let columns = ["a".to_string(), "b".to_string()];
        record_later(&tx, 1, &columns).unwrap();
        assert_eq!(record_page(&tx, 1_000).unwrap(), Some(998));
        record_never(&tx, 1, &columns[..1]).unwrap();
        let mut recorded = 0;
        while let Some(page) = record_page(&tx, 1_000).unwrap() {
            recorded += page;
        }
        assert_eq!(recorded, 2_500);
        assert_eq!(
            count(
                &tx,
                "SELECT count(*) FROM table_rows WHERE json_extract(refs, '$.a') IS NOT NULL"
            ),
            998 + 1
        );
    }

    #[test]
    fn a_purge_forgets_the_columns_it_was_recording() {
        let mut db = recording(5);
        let tx = db.transaction().unwrap();
        tx.execute(
            "INSERT INTO table_summaries (seq, item_seq, table_name, row_count, bytes, last_batch, changed_at) \
             VALUES (1, 7, 't', 5, 0, 'b', 't')",
            [],
        )
        .unwrap();
        record_later(&tx, 1, &["a".to_string()]).unwrap();
        doom(&tx, 7).unwrap();
        assert_eq!(count(&tx, "SELECT count(*) FROM table_rows_recording"), 0);
    }
}
