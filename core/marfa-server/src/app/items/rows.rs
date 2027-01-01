use std::collections::{BTreeSet, HashSet};

use rusqlite::{
    Connection, OptionalExtension, Row, Statement, ToSql, Transaction, params, params_from_iter,
};
use serde::Serialize;

use super::{Item, Keys, Mark, Snapshot, Writer};
use crate::app::blobs::references;
use crate::app::query::{Reach, Sql};
use crate::app::refusal::{Refusal, Result};
use marfa_rules::fingerprint::{self, Digest};

macro_rules! retained_from {
    () => {
        "COALESCE(retained_from, trashed_at)"
    };
}

// The time an item in the bin is kept from. The index `items_bin_age` repeats it.
pub(super) const RETAINED_FROM: &str = retained_from!();

const ITEM: &str = concat!(
    "SELECT seq, id, type, state, tier, source, source_id, json(properties), \
     version, schema_version, occurred_at, created_at, updated_at, trashed_at, \
     capture_latitude, capture_longitude, link, trashed_by_kind, trashed_by_id, \
     trashed_by_name, trashed_with, trashed_with_type, went_with_hosts, last_activity_at, \
     state_writer_kind, state_writer_id, state_writer_name, restored_at, fingerprint, \
     only_source_wrote, read_only_reason, archived_before_trash, ",
    retained_from!(),
    " FROM items"
);

pub(super) struct Indexed {
    pub type_id: String,
    pub state: String,
    pub properties: String,
}

pub(super) fn indexed(tx: &Transaction<'_>, seq: i64) -> Result<Option<Indexed>> {
    let mut statement =
        tx.prepare_cached("SELECT type, state, json(properties) FROM items WHERE seq = ?1")?;
    Ok(statement
        .query_row([seq], |row| {
            Ok(Indexed {
                type_id: row.get(0)?,
                state: row.get(1)?,
                properties: row.get(2)?,
            })
        })
        .optional()?)
}

pub(super) fn seqs_of(
    tx: &Transaction<'_>,
    type_id: &str,
    state: &str,
    after: i64,
    limit: usize,
) -> Result<Vec<i64>> {
    let mut statement = tx.prepare_cached(
        "SELECT seq FROM items WHERE type = ?1 AND state = ?2 AND seq > ?3 ORDER BY seq LIMIT ?4",
    )?;
    let found = statement.query_map(params![type_id, state, after, limit as i64], |row| {
        row.get(0)
    })?;
    Ok(found.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn by_seqs(tx: &Transaction<'_>, seqs: &[i64]) -> Result<Vec<Item>> {
    let mut statement = tx.prepare_cached(&format!("{ITEM} WHERE seq = ?1"))?;
    seqs.iter()
        .map(|seq| Ok(statement.query_row([seq], item_of)?))
        .collect()
}

const SNAPSHOT: &str = "SELECT v.id, i.id, v.version, json(v.properties), v.type, v.tier, \
     v.occurred_at, v.source_id, v.writer_kind, v.writer_id, v.writer_name, v.created_at, \
     v.fingerprint FROM item_versions v JOIN items i ON i.seq = v.item_seq";

fn writer_of(kind: Option<String>, id: Option<String>, name: Option<String>) -> Option<Writer> {
    kind.zip(id)
        .zip(name)
        .map(|((kind, id), name)| Writer { kind, id, name })
}

fn mark_of(with: Option<String>, with_type: Option<String>, hosts: bool) -> Option<Mark> {
    with.zip(with_type).map(|(with, with_type)| Mark {
        with,
        with_type,
        hosts,
    })
}

fn item_of(row: &Row<'_>) -> rusqlite::Result<Item> {
    Ok(Item {
        seq: row.get(0)?,
        id: row.get(1)?,
        type_id: row.get(2)?,
        state: row.get(3)?,
        tier: row.get(4)?,
        source: row.get(5)?,
        source_id: row.get(6)?,
        properties: row.get(7)?,
        version: row.get(8)?,
        schema_version: row.get(9)?,
        occurred_at: row.get(10)?,
        created_at: row.get(11)?,
        updated_at: row.get(12)?,
        trashed_at: row.get(13)?,
        capture_latitude: row.get(14)?,
        capture_longitude: row.get(15)?,
        link: row.get(16)?,
        trashed_by: writer_of(row.get(17)?, row.get(18)?, row.get(19)?),
        mark: mark_of(row.get(20)?, row.get(21)?, row.get(22)?),
        last_activity_at: row.get(23)?,
        state_writer: writer_of(row.get(24)?, row.get(25)?, row.get(26)?),
        restored_at: row.get(27)?,
        fingerprint: row.get(28)?,
        only_source_wrote: row.get(29)?,
        read_only_reason: row.get(30)?,
        archived_before_trash: row.get(31)?,
        retained_from: row.get(32)?,
    })
}

fn snapshot_of(row: &Row<'_>) -> rusqlite::Result<Snapshot> {
    Ok(Snapshot {
        id: row.get(0)?,
        item_id: row.get(1)?,
        version: row.get(2)?,
        properties: row.get(3)?,
        type_id: row.get(4)?,
        tier: row.get(5)?,
        occurred_at: row.get(6)?,
        source_id: row.get(7)?,
        writer: writer_of(row.get(8)?, row.get(9)?, row.get(10)?),
        created_at: row.get(11)?,
        fingerprint: row.get(12)?,
    })
}

// Gives each unfilled item or snapshot after `after` its fingerprint, and answers the last
// position it walked, or `None` once nothing is left.
pub(crate) fn fill_fingerprints(
    tx: &Transaction<'_>,
    snapshots: bool,
    after: i64,
    limit: i64,
) -> Result<Option<i64>> {
    let (select, update) = if snapshots {
        (
            "SELECT rowid, fingerprint IS NULL, type, tier, occurred_at, source_id, \
             CASE WHEN json_valid(properties, 8) THEN json(properties) END \
             FROM item_versions WHERE rowid > ?1 ORDER BY rowid LIMIT ?2",
            "UPDATE item_versions SET fingerprint = ?2 WHERE rowid = ?1",
        )
    } else {
        (
            "SELECT seq, fingerprint IS NULL, type, tier, occurred_at, source_id, \
             CASE WHEN json_valid(properties, 8) THEN json(properties) END \
             FROM items WHERE seq > ?1 ORDER BY seq LIMIT ?2",
            "UPDATE items SET fingerprint = ?2 WHERE seq = ?1",
        )
    };
    let mut last = None;
    let mut filled = Vec::new();
    let mut statement = tx.prepare_cached(select)?;
    let mut found = statement.query(params![after, limit])?;
    while let Some(row) = found.next()? {
        let at: i64 = row.get(0)?;
        last = Some(at);
        if !row.get::<_, bool>(1)? {
            continue;
        }
        let source_id: Option<String> = row.get(5)?;
        let properties: Option<String> = row.get(6)?;
        let digest = properties
            .ok_or_else(|| Refusal::internal("stored properties do not read"))
            .and_then(|properties| {
                content_digest(
                    &row.get::<_, String>(2)?,
                    &row.get::<_, String>(3)?,
                    &row.get::<_, String>(4)?,
                    source_id.as_deref(),
                    &properties,
                )
            });
        match digest {
            Ok(digest) => filled.push((at, digest)),
            Err(refusal) => tracing::warn!(
                code = refusal.code.wire(),
                "A stored version does not read, so its fingerprint stays unfilled"
            ),
        }
    }
    let mut update = tx.prepare_cached(update)?;
    for (at, digest) in filled {
        update.execute(params![at, digest.as_slice()])?;
    }
    Ok(last)
}

pub(super) fn content_digest(
    type_id: &str,
    tier: &str,
    occurred_at: &str,
    source_id: Option<&str>,
    properties: &str,
) -> Result<Digest> {
    let properties = serde_json::from_str(properties)
        .map_err(|_| Refusal::internal("stored properties do not read"))?;
    Ok(fingerprint::item(
        type_id,
        tier,
        Some(occurred_at),
        source_id,
        properties,
    ))
}

fn row_digest(row: &NewRow<'_>) -> Result<Digest> {
    content_digest(
        row.type_id,
        row.tier,
        row.occurred_at,
        row.source_id,
        row.properties,
    )
}

pub(super) fn by_seq(tx: &Transaction<'_>, seq: i64) -> Result<Option<Item>> {
    let mut statement = tx.prepare_cached(&format!("{ITEM} WHERE seq = ?1"))?;
    Ok(statement.query_row([seq], item_of).optional()?)
}

pub(super) fn by_id(tx: &Transaction<'_>, id: &str) -> Result<Option<Item>> {
    let mut statement = tx.prepare_cached(&format!("{ITEM} WHERE id = ?1"))?;
    Ok(statement.query_row([id], item_of).optional()?)
}

pub(super) fn version_of(tx: &Connection, id: &str) -> Result<Option<i64>> {
    Ok(tx
        .query_row("SELECT version FROM items WHERE id = ?1", [id], |row| {
            row.get(0)
        })
        .optional()?)
}

pub(super) fn properties_of(tx: &Connection, id: &str) -> Result<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT json(properties) FROM items WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .optional()?)
}

pub(super) fn text_property_of(tx: &Connection, id: &str, name: &str) -> Result<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT CASE WHEN json_type(properties, '$.' || ?2) = 'text' \
             THEN properties ->> ('$.' || ?2) END FROM items WHERE id = ?1",
            [id, name],
            |row| row.get(0),
        )
        .optional()?
        .flatten())
}

pub(super) fn count_outside_bin(tx: &Transaction<'_>, type_id: &str, source: &str) -> Result<i64> {
    let mut statement = tx.prepare_cached(
        "SELECT count(*) FROM items WHERE type = ?1 AND source = ?2 AND state <> 'trashed'",
    )?;
    Ok(statement.query_row([type_id, source], |row| row.get(0))?)
}

pub(super) fn type_and_source_by_id(
    tx: &Transaction<'_>,
    id: &str,
) -> Result<Option<(String, String)>> {
    let mut statement = tx.prepare_cached("SELECT type, source FROM items WHERE id = ?1")?;
    Ok(statement
        .query_row([id], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?)
}

pub(super) fn seq_type_and_source_by_id(
    tx: &Transaction<'_>,
    id: &str,
) -> Result<Option<(i64, String, String)>> {
    let mut statement = tx.prepare_cached("SELECT seq, type, source FROM items WHERE id = ?1")?;
    Ok(statement
        .query_row([id], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .optional()?)
}

pub(super) fn live_type_and_source_by_id(
    tx: &Transaction<'_>,
    id: &str,
) -> Result<Option<(String, String)>> {
    let mut statement =
        tx.prepare_cached("SELECT type, source FROM items WHERE id = ?1 AND state <> 'trashed'")?;
    Ok(statement
        .query_row([id], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?)
}

pub(super) fn newest_of(
    tx: &Transaction<'_>,
    type_id: &str,
    state: &str,
    after: Option<(&str, &str)>,
    limit: i64,
) -> Result<Vec<Item>> {
    let mut statement = tx.prepare_cached(&format!(
        "{ITEM} WHERE type = ?1 AND state = ?2 \
         AND (?3 IS NULL OR (created_at, id) < (?3, ?4)) \
         ORDER BY created_at DESC, id DESC LIMIT ?5"
    ))?;
    let found = statement.query_map(
        params![
            type_id,
            state,
            after.map(|at| at.0),
            after.map(|at| at.1),
            limit
        ],
        item_of,
    )?;
    Ok(found.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn by_natural_key(
    tx: &Transaction<'_>,
    source: &str,
    source_id: &str,
) -> Result<Option<Item>> {
    let mut statement =
        tx.prepare_cached(&format!("{ITEM} WHERE source = ?1 AND source_id = ?2"))?;
    Ok(statement
        .query_row([source, source_id], item_of)
        .optional()?)
}

pub(super) fn by_link(tx: &Transaction<'_>, type_id: &str, link: &str) -> Result<Option<Item>> {
    let mut statement = tx.prepare_cached(&format!("{ITEM} WHERE type = ?1 AND link = ?2"))?;
    Ok(statement.query_row([type_id, link], item_of).optional()?)
}

pub(super) fn link_holder(
    tx: &Transaction<'_>,
    type_id: &str,
    link: &str,
) -> Result<Option<(String, String)>> {
    let mut statement =
        tx.prepare_cached("SELECT id, source FROM items WHERE type = ?1 AND link = ?2")?;
    Ok(statement
        .query_row([type_id, link], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?)
}

pub(super) fn record_asked_copy(tx: &Transaction<'_>, copy: &Item, original: &str) -> Result<()> {
    tx.execute(
        "INSERT INTO asked_copies (item_seq, original_id) VALUES (?1, ?2)",
        params![copy.seq, original],
    )?;
    Ok(())
}

pub(super) fn asked_copy_of(tx: &Transaction<'_>, item: &Item) -> Result<Option<String>> {
    let mut statement =
        tx.prepare_cached("SELECT original_id FROM asked_copies WHERE item_seq = ?1")?;
    Ok(statement
        .query_row([item.seq], |row| row.get(0))
        .optional()?)
}

pub(super) struct NewRow<'a> {
    pub id: &'a str,
    pub type_id: &'a str,
    pub state: &'a str,
    pub tier: &'a str,
    pub source: &'a str,
    pub source_id: Option<&'a str>,
    pub properties: &'a str,
    pub title_key: Option<&'a str>,
    pub schema_version: i64,
    pub occurred_at: &'a str,
    pub at: &'a str,
    pub trashed_at: Option<&'a str>,
    pub trashed_by: Option<&'a Writer>,
    pub link: Option<&'a str>,
    pub capture_latitude: Option<f64>,
    pub capture_longitude: Option<f64>,
    pub writer: Option<&'a Writer>,
    pub by_source: bool,
    pub read_only_reason: Option<&'a str>,
}

pub(super) fn insert(tx: &Transaction<'_>, row: &NewRow<'_>) -> Result<Item> {
    let mut statement = tx.prepare_cached(
        "INSERT INTO items (id, type, state, tier, source, source_id, properties, title_key, \
         version, schema_version, occurred_at, created_at, updated_at, trashed_at, \
         capture_latitude, capture_longitude, writer_kind, writer_id, writer_name, link, \
         trashed_by_kind, trashed_by_id, trashed_by_name, last_activity_at, fingerprint, \
         only_source_wrote, read_only_reason) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, jsonb(?7), ?8, 1, ?9, ?10, ?11, ?11, ?12, ?13, ?14, \
         ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?11, ?22, ?23, ?24)",
    )?;
    let digest = row_digest(row)?;
    statement.execute(params![
        row.id,
        row.type_id,
        row.state,
        row.tier,
        row.source,
        row.source_id,
        row.properties,
        row.title_key,
        row.schema_version,
        row.occurred_at,
        row.at,
        row.trashed_at,
        row.capture_latitude,
        row.capture_longitude,
        row.writer.map(|by| &by.kind),
        row.writer.map(|by| &by.id),
        row.writer.map(|by| &by.name),
        row.link,
        row.trashed_by.map(|by| &by.kind),
        row.trashed_by.map(|by| &by.id),
        row.trashed_by.map(|by| &by.name),
        digest.as_slice(),
        row.by_source,
        row.read_only_reason,
    ])?;
    clear_tombstones(tx, row.type_id, row.link, row.source, row.source_id)?;
    crate::app::connectors::drop_purged_links(tx, row.id)?;
    stored(tx, row.id)
}

fn clear_tombstones(
    tx: &Transaction<'_>,
    type_id: &str,
    link: Option<&str>,
    source: &str,
    source_id: Option<&str>,
) -> Result<()> {
    if let Some(link) = link {
        tx.prepare_cached("DELETE FROM link_tombstones WHERE type = ?1 AND value = ?2")?
            .execute([type_id, link])?;
    }
    if let Some(source_id) = source_id {
        tx.prepare_cached(
            "DELETE FROM natural_key_tombstones WHERE source = ?1 AND source_id = ?2",
        )?
        .execute([source, source_id])?;
    }
    Ok(())
}

fn stored(tx: &Transaction<'_>, id: &str) -> Result<Item> {
    by_id(tx, id)?.ok_or_else(|| crate::app::refusal::Refusal::internal("a written row is gone"))
}

pub(super) struct Landed<'a> {
    pub type_id: &'a str,
    pub tier: &'a str,
    pub source_id: Option<&'a str>,
    pub link: Option<&'a str>,
    pub properties: &'a str,
    pub title_key: Option<&'a str>,
    pub schema_version: i64,
    pub occurred_at: &'a str,
    pub at: &'a str,
    pub writer: Option<&'a Writer>,
    pub by_source: bool,
    pub read_only_reason: Option<&'a str>,
    pub moves_activity: bool,
}

pub(super) fn advance(
    tx: &Transaction<'_>,
    item: &Item,
    snapshot_id: &str,
    next: &Landed<'_>,
) -> Result<Item> {
    references::keep_version(tx, item.seq)?;
    let left = match item.fingerprint {
        Some(digest) => digest,
        None => item.content_digest()?,
    };
    tx.prepare_cached(
        "INSERT INTO item_versions (item_seq, version, id, properties, type, tier, occurred_at, \
         source_id, writer_kind, writer_id, writer_name, created_at, fingerprint) \
         SELECT seq, version, ?2, properties, type, tier, occurred_at, source_id, writer_kind, \
         writer_id, writer_name, ?3, ?4 FROM items WHERE seq = ?1",
    )?
    .execute(params![item.seq, snapshot_id, next.at, left.as_slice()])?;
    let digest = content_digest(
        next.type_id,
        next.tier,
        next.occurred_at,
        next.source_id,
        next.properties,
    )?;
    tx.prepare_cached(
        "UPDATE items SET type = ?2, tier = ?3, source_id = ?4, properties = jsonb(?5), \
         title_key = ?6, version = version + 1, schema_version = ?7, occurred_at = ?8, \
         updated_at = ?9, last_activity_at = CASE WHEN ?17 \
         THEN MAX(last_activity_at, ?9) ELSE last_activity_at END, writer_kind = ?10, \
         writer_id = ?11, writer_name = ?12, link = ?13, fingerprint = ?14, \
         only_source_wrote = only_source_wrote AND ?15, read_only_reason = ?16 WHERE seq = ?1",
    )?
    .execute(params![
        item.seq,
        next.type_id,
        next.tier,
        next.source_id,
        next.properties,
        next.title_key,
        next.schema_version,
        next.occurred_at,
        next.at,
        next.writer.map(|by| &by.kind),
        next.writer.map(|by| &by.id),
        next.writer.map(|by| &by.name),
        next.link,
        digest.as_slice(),
        next.by_source,
        next.read_only_reason,
        next.moves_activity,
    ])?;
    let same_link = next.link == item.link.as_deref() && next.type_id == item.type_id;
    let same_key = next.source_id == item.source_id.as_deref();
    clear_tombstones(
        tx,
        next.type_id,
        next.link.filter(|_| !same_link),
        &item.source,
        next.source_id.filter(|_| !same_key),
    )?;
    stored(tx, &item.id)
}

pub(super) struct Moved<'a> {
    pub state: &'a str,
    pub trashed_at: Option<&'a str>,
    pub trashed_by: Option<&'a Writer>,
    pub moved_by: Option<&'a Writer>,
    pub by_source: bool,
    pub mark: Option<&'a Mark>,
    pub at: &'a str,
}

/// Moves a row to another state. Neither its version nor its history moves.
pub(super) fn move_state(tx: &Transaction<'_>, item: &Item, to: &Moved<'_>) -> Result<Item> {
    tx.prepare_cached(
        "UPDATE items SET state = ?2, trashed_at = ?3, retained_from = NULL, \
         trashed_by_kind = ?4, trashed_by_id = ?5, trashed_by_name = ?6, \
         updated_at = ?7, last_activity_at = MAX(last_activity_at, ?7), \
         trashed_with = ?8, trashed_with_type = ?9, went_with_hosts = ?10, \
         archived_before_trash = (?8 IS NOT NULL AND state = 'archived'), \
         state_writer_kind = ?11, state_writer_id = ?12, state_writer_name = ?13, \
         only_source_wrote = only_source_wrote AND ?14 WHERE seq = ?1",
    )?
    .execute(params![
        item.seq,
        to.state,
        to.trashed_at,
        to.trashed_by.map(|by| &by.kind),
        to.trashed_by.map(|by| &by.id),
        to.trashed_by.map(|by| &by.name),
        to.at,
        to.mark.map(|mark| &mark.with),
        to.mark.map(|mark| &mark.with_type),
        to.mark.is_some_and(|mark| mark.hosts),
        to.moved_by.map(|by| &by.kind),
        to.moved_by.map(|by| &by.id),
        to.moved_by.map(|by| &by.name),
        to.by_source,
    ])?;
    stored(tx, &item.id)
}

pub(super) fn settings(tx: &Transaction<'_>) -> Result<Vec<Item>> {
    let mut statement = tx.prepare_cached(&format!(
        "{ITEM} WHERE type IN ('system.folder', 'system.view') \
         AND state IN ('active', 'archived') ORDER BY type, seq"
    ))?;
    let found = statement.query_map([], item_of)?;
    Ok(found.collect::<rusqlite::Result<_>>()?)
}

const ROW_BYTES: i64 = 256;

pub(super) fn weight(tx: &Transaction<'_>, id: &str, whole: bool) -> Result<i64> {
    let weight: Option<f64> = tx
        .prepare_cached(
            "SELECT ?3 + length(i.properties) \
             + (SELECT total(?3 + length(x.data)) FROM item_extensions x WHERE x.item_seq = i.seq) \
             + CASE WHEN ?2 THEN \
             (SELECT total(?3 + length(v.properties)) FROM item_versions v \
              WHERE v.item_seq = i.seq) \
             + (SELECT total(?3 + length(e.properties)) FROM edges e WHERE e.from_id = i.id) \
             + (SELECT total(?3 + length(e.properties)) FROM edges e WHERE e.to_id = i.id) \
             ELSE 0 END FROM items i WHERE i.id = ?1",
        )?
        .query_row(params![id, whole, ROW_BYTES], |row| row.get(0))
        .optional()?;
    Ok(weight.map_or(0, |bytes| bytes as i64))
}

pub(super) fn selected(tx: &Transaction<'_>, ids: &[String]) -> Result<Vec<super::Selected>> {
    let listed = serde_json::to_string(ids)
        .map_err(|_| crate::app::refusal::Refusal::internal("a list of IDs did not print"))?;
    let mut statement = tx.prepare_cached(
        "SELECT id, version, state FROM items WHERE id IN (SELECT value FROM json_each(?1))",
    )?;
    let mut found: std::collections::HashMap<String, (i64, String)> = statement
        .query_map([listed], |row| {
            Ok((row.get(0)?, (row.get(1)?, row.get(2)?)))
        })?
        .collect::<rusqlite::Result<_>>()?;
    ids.iter()
        .map(|id| {
            let (version, state) = found.remove(id).ok_or_else(|| {
                crate::app::refusal::Refusal::internal("a matched item did not read")
            })?;
            Ok(super::Selected {
                id: id.clone(),
                version,
                state,
            })
        })
        .collect()
}

pub(super) fn takers_first(tx: &Transaction<'_>, ids: Vec<String>) -> Result<Vec<String>> {
    let listed = serde_json::to_string(&ids)
        .map_err(|_| crate::app::refusal::Refusal::internal("a list of IDs did not print"))?;
    let mut statement = tx.prepare_cached(
        "WITH listed (id) AS MATERIALIZED (SELECT value FROM json_each(?1)) \
         SELECT id FROM items WHERE id IN listed AND trashed_with IN listed",
    )?;
    let taken = statement
        .query_map([listed], |row| row.get(0))?
        .collect::<rusqlite::Result<HashSet<String>>>()?;
    let (last, mut ordered): (Vec<String>, Vec<String>) =
        ids.into_iter().partition(|id| taken.contains(id));
    ordered.extend(last);
    Ok(ordered)
}

pub(super) fn types_of(tx: &Transaction<'_>, ids: &[String]) -> Result<Vec<String>> {
    let listed = serde_json::to_string(ids)
        .map_err(|_| crate::app::refusal::Refusal::internal("a list of IDs did not print"))?;
    let mut statement = tx.prepare_cached(
        "SELECT DISTINCT type FROM items WHERE id IN (SELECT value FROM json_each(?1)) ORDER BY type",
    )?;
    let found = statement.query_map([listed], |row| row.get(0))?;
    Ok(found.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn retype_marks(tx: &Transaction<'_>, root: &str, type_id: &str) -> Result<()> {
    tx.prepare_cached("UPDATE items SET trashed_with_type = ?2 WHERE trashed_with = ?1")?
        .execute(params![root, type_id])?;
    Ok(())
}

pub(super) fn marked_with(tx: &Transaction<'_>, root: &str) -> Result<Vec<Item>> {
    let mut statement = tx.prepare_cached(&format!(
        "{ITEM} WHERE trashed_with = ?1 AND state = 'trashed' ORDER BY seq"
    ))?;
    let found = statement.query_map([root], item_of)?;
    Ok(found.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn purge(tx: &Transaction<'_>, item: &Item, at: &str) -> Result<()> {
    if let Some(link) = &item.link {
        tx.prepare_cached(
            "INSERT INTO link_tombstones (type, value, purged_at, settled_at) \
             VALUES (?1, ?2, ?3, ?3) ON CONFLICT (type, value) \
             DO UPDATE SET purged_at = ?3, settled_at = ?3",
        )?
        .execute(params![item.type_id, link, at])?;
    }
    if let Some(source_id) = &item.source_id {
        tx.prepare_cached(
            "INSERT INTO natural_key_tombstones (type, source, source_id, purged_at, settled_at) \
             VALUES (?1, ?2, ?3, ?4, ?4) ON CONFLICT (type, source, source_id) \
             DO UPDATE SET purged_at = ?4, settled_at = ?4",
        )?
        .execute(params![item.type_id, item.source, source_id, at])?;
    }
    references::forget_item(tx, item.seq)?;
    let forget = |sql| -> Result<()> {
        tx.prepare_cached(sql)?.execute([item.seq])?;
        Ok(())
    };
    forget("DELETE FROM item_tags WHERE item_seq = ?1")?;
    forget("DELETE FROM item_extensions WHERE item_seq = ?1")?;
    forget("DELETE FROM item_versions WHERE item_seq = ?1")?;
    crate::app::tables::doom(tx, item.seq, at)?;
    forget("DELETE FROM items WHERE seq = ?1")
}

#[derive(Serialize)]
pub(super) struct Tombstone {
    pub key: String,
    pub purged_at: String,
    pub settled_at: String,
}

fn tombstone_of(row: &Row<'_>) -> rusqlite::Result<Tombstone> {
    Ok(Tombstone {
        key: row.get(0)?,
        purged_at: row.get(1)?,
        settled_at: row.get(2)?,
    })
}

fn link_tombstone(tx: &Transaction<'_>, type_id: &str, value: &str) -> Result<Option<Tombstone>> {
    let mut statement = tx.prepare_cached(
        "SELECT value, purged_at, settled_at FROM link_tombstones WHERE type = ?1 AND value = ?2",
    )?;
    Ok(statement
        .query_row([type_id, value], tombstone_of)
        .optional()?)
}

fn key_tombstone(
    tx: &Transaction<'_>,
    type_id: &str,
    source: &str,
    source_id: &str,
) -> Result<Option<Tombstone>> {
    let mut statement = tx.prepare_cached(
        "SELECT source_id, purged_at, settled_at FROM natural_key_tombstones \
         WHERE type = ?1 AND source = ?2 AND source_id = ?3",
    )?;
    Ok(statement
        .query_row([type_id, source, source_id], tombstone_of)
        .optional()?)
}

/// Both times are canonical, so their text orders as they do.
pub(super) fn settle_link(
    tx: &Transaction<'_>,
    type_id: &str,
    value: &str,
    settled_at: &str,
) -> Result<()> {
    tx.prepare_cached(
        "UPDATE link_tombstones SET settled_at = ?3 \
         WHERE type = ?1 AND value = ?2 AND settled_at < ?3",
    )?
    .execute([type_id, value, settled_at])?;
    Ok(())
}

pub(super) fn settle_key(
    tx: &Transaction<'_>,
    type_id: &str,
    source: &str,
    source_id: &str,
    settled_at: &str,
) -> Result<()> {
    tx.prepare_cached(
        "UPDATE natural_key_tombstones SET settled_at = ?4 \
         WHERE type = ?1 AND source = ?2 AND source_id = ?3 AND settled_at < ?4",
    )?
    .execute([type_id, source, source_id, settled_at])?;
    Ok(())
}

pub(super) fn tombstones(
    tx: &Transaction<'_>,
    type_id: &str,
    keys: &Keys,
) -> Result<Vec<Tombstone>> {
    let mut found = Vec::new();
    match keys {
        Keys::Links(links) => {
            for link in links {
                found.extend(link_tombstone(tx, type_id, link)?);
            }
        }
        Keys::Natural { source, source_ids } => {
            for source_id in source_ids {
                found.extend(key_tombstone(tx, type_id, source, source_id)?);
            }
        }
    }
    Ok(found)
}

pub(super) fn drop_link_tombstones(tx: &Transaction<'_>, type_id: &str) -> Result<()> {
    tx.execute("DELETE FROM link_tombstones WHERE type = ?1", [type_id])?;
    Ok(())
}

pub(super) fn drop_tombstones(tx: &Transaction<'_>, type_id: &str) -> Result<()> {
    drop_link_tombstones(tx, type_id)?;
    tx.execute(
        "DELETE FROM natural_key_tombstones WHERE type = ?1",
        [type_id],
    )?;
    Ok(())
}

pub(super) fn clear_links(tx: &Transaction<'_>, type_id: &str) -> Result<()> {
    tx.execute(
        "UPDATE items SET link = NULL WHERE type = ?1 AND link IS NOT NULL",
        [type_id],
    )?;
    Ok(())
}

pub(super) fn set_link(tx: &Transaction<'_>, seq: i64, link: &str) -> Result<bool> {
    let set = tx.execute(
        "UPDATE items SET link = ?2 WHERE seq = ?1",
        params![seq, link],
    );
    match set {
        Ok(_) => Ok(false),
        Err(error)
            if error.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation) =>
        {
            Ok(true)
        }
        Err(error) => Err(error.into()),
    }
}

pub(super) fn mark_activity(tx: &Transaction<'_>, seq: i64, at: &str) -> Result<()> {
    tx.prepare_cached(
        "UPDATE items SET last_activity_at = MAX(last_activity_at, ?2) WHERE seq = ?1",
    )?
    .execute(params![seq, at])?;
    Ok(())
}

pub(super) fn others_wrote(tx: &Transaction<'_>, seq: i64) -> Result<()> {
    tx.prepare_cached("UPDATE items SET only_source_wrote = 0 WHERE seq = ?1")?
        .execute([seq])?;
    Ok(())
}

pub(super) fn touch(tx: &Transaction<'_>, item: &Item, at: &str) -> Result<Item> {
    tx.execute(
        "UPDATE items SET updated_at = ?2, last_activity_at = MAX(last_activity_at, ?2) \
         WHERE seq = ?1",
        params![item.seq, at],
    )?;
    stored(tx, &item.id)
}

pub(super) fn stamp_updated(tx: &Transaction<'_>, item: &Item, at: &str) -> Result<Item> {
    tx.execute(
        "UPDATE items SET updated_at = ?2 WHERE seq = ?1",
        params![item.seq, at],
    )?;
    stored(tx, &item.id)
}

pub(super) fn binned_counts(tx: &Transaction<'_>) -> Result<Vec<(String, String, i64)>> {
    Ok(tx
        .prepare_cached(
            "SELECT type, source, count(*) FROM items \
             WHERE state = 'trashed' AND type NOT GLOB 'system.*' GROUP BY type, source",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

pub(super) struct Holding {
    pub versions: i64,
    pub tags: Vec<String>,
    pub extensions: Vec<(String, Vec<u8>)>,
}

pub(super) fn holding(tx: &Transaction<'_>, seq: i64) -> Result<Holding> {
    let versions = tx
        .prepare_cached("SELECT count(*) FROM item_versions WHERE item_seq = ?1")?
        .query_row([seq], |row| row.get(0))?;
    let tags = tx
        .prepare_cached("SELECT tag FROM item_tags WHERE item_seq = ?1 ORDER BY position, tag")?
        .query_map([seq], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let extensions = tx
        .prepare_cached(
            "SELECT namespace, data FROM item_extensions WHERE item_seq = ?1 ORDER BY namespace",
        )?
        .query_map([seq], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(Holding {
        versions,
        tags,
        extensions,
    })
}

pub(super) type Position = (String, String);

fn newest_sql(trashed: bool, named: bool, continued: bool) -> String {
    let state = if trashed {
        "state = 'trashed' AND type NOT GLOB 'system.*'"
    } else {
        "state <> 'trashed' AND type NOT GLOB 'system.*' AND type NOT GLOB 'app.*'"
    };
    let bound = if continued {
        "(created_at, id) < (?2, ?3)"
    } else {
        "?2 IS NULL AND ?3 IS NULL"
    };
    let chosen = if named {
        "id IN (SELECT value FROM json_each(?5))"
    } else {
        "?5 IS NULL"
    };
    format!(
        "{ITEM} WHERE {state} AND (?1 IS NULL OR type = ?1) AND {bound} AND {chosen}
         ORDER BY created_at DESC, id DESC LIMIT ?4"
    )
}

/// Hands `each` the items, newest first, until it answers `false`.
pub(super) fn newest(
    tx: &Transaction<'_>,
    trashed: bool,
    type_id: Option<&str>,
    ids: Option<&BTreeSet<String>>,
    after: Option<&Position>,
    limit: i64,
    mut each: impl FnMut(Item) -> Result<bool>,
) -> Result<()> {
    let sql = newest_sql(trashed, ids.is_some(), after.is_some());
    let (at, id) = after.map_or((None, None), |(at, id)| (Some(at), Some(id)));
    let ids = ids.map(|ids| serde_json::json!(ids).to_string());
    let mut statement = tx.prepare_cached(&sql)?;
    for item in statement.query_map(params![type_id, at, id, limit, ids], item_of)? {
        if !each(item?)? {
            break;
        }
    }
    Ok(())
}

pub(super) fn snapshot_at(
    tx: &Transaction<'_>,
    seq: i64,
    version: i64,
) -> Result<Option<Snapshot>> {
    Ok(tx
        .query_row(
            &format!("{SNAPSHOT} WHERE v.item_seq = ?1 AND v.version = ?2"),
            [seq, version],
            snapshot_of,
        )
        .optional()?)
}

/// Hands `each` the snapshots after `after`, oldest first, until it answers `false`.
pub(super) fn snapshots_after(
    tx: &Transaction<'_>,
    seq: i64,
    after: i64,
    mut each: impl FnMut(Snapshot) -> Result<bool>,
) -> Result<()> {
    let mut statement = tx.prepare_cached(&format!(
        "{SNAPSHOT} WHERE v.item_seq = ?1 AND v.version > ?2 ORDER BY v.version"
    ))?;
    for snapshot in statement.query_map([seq, after], snapshot_of)? {
        if !each(snapshot?)? {
            break;
        }
    }
    Ok(())
}

pub(super) fn snapshots_below(
    tx: &Transaction<'_>,
    seq: i64,
    version: i64,
    mut each: impl FnMut(Snapshot) -> Result<()>,
) -> Result<()> {
    let mut statement = tx.prepare_cached(&format!(
        "{SNAPSHOT} WHERE v.item_seq = ?1 AND v.version < ?2 ORDER BY v.version"
    ))?;
    for snapshot in statement.query_map([seq, version], snapshot_of)? {
        each(snapshot?)?;
    }
    Ok(())
}

pub(super) fn current_writer(tx: &Transaction<'_>, seq: i64) -> Result<Option<Writer>> {
    Ok(writer_and_restored(tx, seq)?.0)
}

pub(super) fn writer_and_restored(
    tx: &Transaction<'_>,
    seq: i64,
) -> Result<(Option<Writer>, Option<String>)> {
    let mut statement = tx.prepare_cached(
        "SELECT writer_kind, writer_id, writer_name, restored_at FROM items WHERE seq = ?1",
    )?;
    Ok(statement.query_row([seq], |row| {
        Ok((
            writer_of(row.get(0)?, row.get(1)?, row.get(2)?),
            row.get(3)?,
        ))
    })?)
}

pub(super) fn tags(tx: &Transaction<'_>, seq: i64) -> Result<Vec<String>> {
    let mut statement =
        tx.prepare_cached("SELECT tag FROM item_tags WHERE item_seq = ?1 ORDER BY position")?;
    let found = statement.query_map([seq], |row| row.get(0))?;
    Ok(found.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn add_tags(tx: &Transaction<'_>, seq: i64, tags: &[String]) -> Result<()> {
    let mut statement = tx.prepare_cached(
        "INSERT OR IGNORE INTO item_tags (item_seq, tag, position) VALUES (?1, ?2, \
         (SELECT COALESCE(MAX(position), -1) + 1 FROM item_tags WHERE item_seq = ?1))",
    )?;
    for tag in tags {
        statement.execute(params![seq, tag])?;
    }
    Ok(())
}

pub(super) fn set_tags(tx: &Transaction<'_>, seq: i64, tags: &[String]) -> Result<()> {
    tx.execute("DELETE FROM item_tags WHERE item_seq = ?1", [seq])?;
    add_tags(tx, seq, tags)
}

pub(super) fn remove_tag(tx: &Transaction<'_>, seq: i64, tag: &str) -> Result<()> {
    tx.execute(
        "DELETE FROM item_tags WHERE item_seq = ?1 AND tag = ?2",
        params![seq, tag],
    )?;
    Ok(())
}

pub(super) fn extensions(tx: &Transaction<'_>, seq: i64) -> Result<Vec<(String, String)>> {
    let mut statement = tx.prepare_cached(
        "SELECT namespace, json(data) FROM item_extensions WHERE item_seq = ?1 ORDER BY namespace",
    )?;
    let found = statement.query_map([seq], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(found.collect::<rusqlite::Result<_>>()?)
}

/// What an item's extensions take as JSON, with `each` bytes more for every one.
pub(super) fn extensions_bytes(tx: &Transaction<'_>, seq: i64, each: usize) -> Result<usize> {
    let bytes: i64 = tx
        .prepare_cached(
            "SELECT coalesce(sum(?2 + octet_length(json_quote(namespace)) - 2 \
             + octet_length(json(data))), 0) FROM item_extensions WHERE item_seq = ?1",
        )?
        .query_row(params![seq, each as i64], |row| row.get(0))?;
    Ok(usize::try_from(bytes).unwrap_or_default())
}

pub(super) fn extension(tx: &Transaction<'_>, seq: i64, namespace: &str) -> Result<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT json(data) FROM item_extensions WHERE item_seq = ?1 AND namespace = ?2",
            params![seq, namespace],
            |row| row.get(0),
        )
        .optional()?)
}

pub(super) fn put_extension(
    tx: &Transaction<'_>,
    seq: i64,
    namespace: &str,
    data: &str,
) -> Result<()> {
    tx.execute(
        "INSERT INTO item_extensions (item_seq, namespace, data) VALUES (?1, ?2, jsonb(?3)) \
         ON CONFLICT (item_seq, namespace) DO UPDATE SET data = excluded.data",
        params![seq, namespace, data],
    )?;
    Ok(())
}

pub(super) fn remove_extension(tx: &Transaction<'_>, seq: i64, namespace: &str) -> Result<()> {
    references::forget(tx, references::Row::Extension(seq, namespace))?;
    tx.execute(
        "DELETE FROM item_extensions WHERE item_seq = ?1 AND namespace = ?2",
        params![seq, namespace],
    )?;
    Ok(())
}

/// Gives `take` each tag, type and source of the active items with their count, tag by tag.
pub(super) fn active_tags(
    tx: &Transaction<'_>,
    mut take: impl FnMut(&str, &str, &str, i64) -> Result<()>,
) -> Result<()> {
    let mut statement = tx.prepare_cached(
        "SELECT t.tag, i.type, i.source, COUNT(*) FROM item_tags t \
         JOIN items i ON i.seq = t.item_seq WHERE i.state = 'active' \
         GROUP BY t.tag, i.type, i.source ORDER BY t.tag",
    )?;
    let mut found = statement.query([])?;
    while let Some(row) = found.next()? {
        let text =
            |at| -> Result<&str> { Ok(row.get_ref(at)?.as_str().map_err(rusqlite::Error::from)?) };
        take(text(0)?, text(1)?, text(2)?, row.get(3)?)?;
    }
    Ok(())
}

/// Parameter 1 changes per lookup. The reach and limit stay bound for the request.
struct Lookup<'tx> {
    statement: Statement<'tx>,
}

impl<'tx> Lookup<'tx> {
    fn prepare(tx: &'tx Transaction<'_>, sql: &Sql) -> Result<Lookup<'tx>> {
        let mut statement = tx.prepare(&sql.text)?;
        for (at, value) in sql.values.iter().enumerate() {
            statement.raw_bind_parameter(at + 2, value)?;
        }
        Ok(Lookup { statement })
    }

    fn rows<T>(
        &mut self,
        key: &str,
        read: impl Fn(&Row<'_>) -> rusqlite::Result<T>,
    ) -> Result<Vec<T>> {
        self.statement.raw_bind_parameter(1, key)?;
        let mut rows = self.statement.raw_query();
        let mut found = Vec::new();
        while let Some(row) = rows.next()? {
            found.push(read(row)?);
        }
        Ok(found)
    }
}

pub(super) struct Titled {
    pub id: String,
    pub type_id: String,
    pub properties: String,
    pub has_blob: bool,
}

pub(super) struct Titles<'tx>(Lookup<'tx>);

impl<'tx> Titles<'tx> {
    pub(super) fn new(tx: &'tx Transaction<'_>, reach: &Reach, limit: i64) -> Result<Titles<'tx>> {
        let mut sql = Sql::new(
            "SELECT i.id, i.type, json(i.properties), \
             i.properties ->> '$.blob_ref' IS NOT NULL AND json_type(i.properties, '$.blob_ref') = 'text' \
             FROM items i WHERE i.title_key = ?1 AND i.state IN ('active', 'archived') AND ",
        );
        reach.clause(&mut sql, "i", true);
        sql.push(" ORDER BY i.id LIMIT ");
        sql.bind(limit);
        Ok(Titles(Lookup::prepare(tx, &sql)?))
    }

    pub(super) fn of(&mut self, key: &str) -> Result<Vec<Titled>> {
        self.0.rows(key, |row| {
            Ok(Titled {
                id: row.get(0)?,
                type_id: row.get(1)?,
                properties: row.get(2)?,
                has_blob: row.get(3)?,
            })
        })
    }
}

pub(super) struct Holder {
    pub seq: i64,
    pub id: String,
    pub type_id: String,
}

pub(super) struct Holders<'tx> {
    lookup: Lookup<'tx>,
    properties: Statement<'tx>,
}

impl<'tx> Holders<'tx> {
    pub(super) fn new(tx: &'tx Transaction<'_>, reach: &Reach, limit: i64) -> Result<Holders<'tx>> {
        Ok(Holders {
            lookup: Lookup::prepare(tx, &holders_sql(reach, limit))?,
            properties: tx.prepare("SELECT json(properties) FROM items WHERE seq = ?1")?,
        })
    }

    pub(super) fn of(&mut self, hash: &str) -> Result<Vec<Holder>> {
        self.lookup.rows(hash, |row| {
            Ok(Holder {
                seq: row.get(0)?,
                id: row.get(1)?,
                type_id: row.get(2)?,
            })
        })
    }

    pub(super) fn properties(&mut self, seq: i64) -> Result<String> {
        Ok(self.properties.query_row([seq], |row| row.get(0))?)
    }
}

fn holders_sql(reach: &Reach, limit: i64) -> Sql {
    // CROSS JOIN keeps SQLite from walking `items` in id order instead of seeking the hash.
    // CASE reads properties only after state and reach: AND does not fix that order.
    let types = reach.types().collect::<Vec<_>>();
    let mut sql = Sql::new(
        "SELECT i.seq, i.id, i.type FROM blob_references r \
         CROSS JOIN items i ON i.seq = r.seq \
         WHERE r.hash = ?1 AND r.kind = 'item' AND r.item_type IN (",
    );
    // A longer list is one JSON array, under SQLite's variable limit.
    if types.len() > 4_000 {
        sql.push("SELECT value FROM json_each(");
        sql.bind(serde_json::json!(types).to_string());
        sql.push(")");
    } else {
        sql.list(&types);
    }
    sql.push(") AND CASE WHEN i.state IN ('active', 'archived')");
    reach.source_clause(&mut sql, "i");
    sql.push(" THEN i.properties ->> '$.blob_ref' = ?1 ELSE 0 END ORDER BY i.id LIMIT ");
    sql.bind(limit);
    sql
}

pub(crate) fn any(tx: &Transaction<'_>) -> Result<bool> {
    Ok(tx.query_row("SELECT EXISTS (SELECT 1 FROM items)", [], |row| row.get(0))?)
}

pub(super) fn count_of_type(tx: &Transaction<'_>, type_id: &str) -> Result<i64> {
    Ok(tx.query_row(
        "SELECT COUNT(*) FROM items WHERE type = ?1",
        [type_id],
        |row| row.get(0),
    )?)
}

pub(super) fn counts_of_types(
    tx: &Transaction<'_>,
    types: &[String],
) -> Result<Vec<(String, String, i64)>> {
    let mut statement = tx.prepare_cached(
        "SELECT type, state, COUNT(*) FROM items \
         WHERE type IN (SELECT value FROM json_each(?1)) GROUP BY type, state ORDER BY type, state",
    )?;
    let found = statement.query_map([serde_json::json!(types).to_string()], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?))
    })?;
    Ok(found.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn types_under(tx: &Transaction<'_>, prefix: &str) -> Result<Vec<String>> {
    let mut found = Vec::new();
    probe_types_under(tx, prefix, |type_id| {
        found.push(type_id.to_string());
        false
    })?;
    Ok(found)
}

pub(super) fn holds_type_under(
    tx: &Transaction<'_>,
    prefix: &str,
    wanted: impl Fn(&str) -> bool,
) -> Result<bool> {
    probe_types_under(tx, prefix, wanted)
}

fn probe_types_under(
    tx: &Transaction<'_>,
    prefix: &str,
    mut stop: impl FnMut(&str) -> bool,
) -> Result<bool> {
    let upper = format!("{prefix}/");
    let mut after = format!("{prefix}.");
    let mut statement =
        tx.prepare_cached("SELECT MIN(type) FROM items WHERE type > ?1 AND type < ?2")?;
    while let Some(next) =
        statement.query_row(params![after, upper], |row| row.get::<_, Option<String>>(0))?
    {
        if stop(&next) {
            return Ok(true);
        }
        after = next;
    }
    Ok(false)
}

pub(super) fn of_types(
    tx: &Transaction<'_>,
    types: &[String],
    after: Option<&Position>,
    limit: i64,
) -> Result<Vec<Item>> {
    let bound = if after.is_some() {
        "(created_at, id) > (?2, ?3)"
    } else {
        "?2 IS NULL AND ?3 IS NULL"
    };
    let sql = format!(
        "{ITEM} WHERE type IN (SELECT value FROM json_each(?1)) AND {bound}
         ORDER BY created_at, id LIMIT ?4"
    );
    let (at, id) = after.map_or((None, None), |(at, id)| (Some(at), Some(id)));
    Ok(tx
        .prepare_cached(&sql)?
        .query_map(
            params![serde_json::json!(types).to_string(), at, id, limit],
            item_of,
        )?
        .collect::<rusqlite::Result<_>>()?)
}

pub(super) fn held_names(
    tx: &Transaction<'_>,
    types: &[String],
    names: &[String],
) -> Result<Vec<String>> {
    let marks = vec!["?"; types.len()].join(", ");
    let sql = format!(
        "SELECT EXISTS (SELECT 1 FROM items WHERE type IN ({marks}) \
         AND json_type(properties, ?) IS NOT NULL)"
    );
    let mut statement = tx.prepare(&sql)?;
    let mut held = Vec::new();
    for name in names {
        let path = format!("$.\"{}\"", name.replace('"', "\\\""));
        let mut values: Vec<&dyn ToSql> = types.iter().map(|id| id as &dyn ToSql).collect();
        values.push(&path);
        let found: bool = statement.query_row(params_from_iter(values), |row| row.get(0))?;
        if found {
            held.push(name.clone());
        }
    }
    Ok(held)
}

pub(super) fn of_type(tx: &Transaction<'_>, type_id: &str) -> Result<Vec<(i64, String)>> {
    let mut statement = tx.prepare("SELECT seq, json(properties) FROM items WHERE type = ?1")?;
    let found = statement.query_map([type_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(found.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn set_title_key(tx: &Transaction<'_>, seq: i64, key: Option<&str>) -> Result<()> {
    tx.execute(
        "UPDATE items SET title_key = ?2 WHERE seq = ?1",
        params![seq, key],
    )?;
    Ok(())
}

pub(super) struct Restoring<'a> {
    pub version: i64,
    pub updated_at: &'a str,
    pub last_activity_at: &'a str,
    pub restored_at: Option<&'a str>,
    pub mark: Option<&'a Mark>,
    pub archived_before_trash: bool,
    pub state_writer: Option<&'a Writer>,
    pub retained_from: Option<&'a str>,
}

pub(super) fn insert_restored(
    tx: &Transaction<'_>,
    row: &NewRow<'_>,
    kept: &Restoring<'_>,
) -> Result<Item> {
    let mut statement = tx.prepare_cached(
        "INSERT INTO items (id, type, state, tier, source, source_id, properties, title_key, \
         version, schema_version, occurred_at, created_at, updated_at, trashed_at, \
         capture_latitude, capture_longitude, writer_kind, writer_id, writer_name, link, \
         trashed_by_kind, trashed_by_id, trashed_by_name, restored_at, last_activity_at, \
         trashed_with, trashed_with_type, state_writer_kind, state_writer_id, state_writer_name, \
         fingerprint, only_source_wrote, read_only_reason, retained_from, archived_before_trash) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, jsonb(?7), ?8, ?22, ?9, ?10, ?11, ?23, ?12, ?13, ?14, \
         ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?24, ?25, ?26, ?27, ?28, ?29, ?30, ?31, ?32, ?33, \
         ?34, ?35)",
    )?;
    let digest = row_digest(row)?;
    statement.execute(params![
        row.id,
        row.type_id,
        row.state,
        row.tier,
        row.source,
        row.source_id,
        row.properties,
        row.title_key,
        row.schema_version,
        row.occurred_at,
        row.at,
        row.trashed_at,
        row.capture_latitude,
        row.capture_longitude,
        row.writer.map(|by| &by.kind),
        row.writer.map(|by| &by.id),
        row.writer.map(|by| &by.name),
        row.link,
        row.trashed_by.map(|by| &by.kind),
        row.trashed_by.map(|by| &by.id),
        row.trashed_by.map(|by| &by.name),
        kept.version,
        kept.updated_at,
        kept.restored_at,
        kept.last_activity_at,
        kept.mark.map(|mark| &mark.with),
        kept.mark.map(|mark| &mark.with_type),
        kept.state_writer.map(|by| &by.kind),
        kept.state_writer.map(|by| &by.id),
        kept.state_writer.map(|by| &by.name),
        digest.as_slice(),
        row.by_source,
        row.read_only_reason,
        kept.retained_from,
        kept.archived_before_trash,
    ])?;
    clear_tombstones(tx, row.type_id, row.link, row.source, row.source_id)?;
    crate::app::connectors::drop_purged_links(tx, row.id)?;
    stored(tx, row.id)
}

pub(super) struct NewSnapshot<'a> {
    pub item_seq: i64,
    pub version: i64,
    pub id: &'a str,
    pub properties: &'a str,
    pub type_id: &'a str,
    pub tier: &'a str,
    pub occurred_at: &'a str,
    pub source_id: Option<&'a str>,
    pub writer: Option<&'a Writer>,
    pub created_at: &'a str,
}

pub(super) fn insert_snapshot(tx: &Transaction<'_>, snapshot: &NewSnapshot<'_>) -> Result<()> {
    tx.prepare_cached(
        "INSERT INTO item_versions (item_seq, version, id, properties, type, tier, occurred_at, \
         source_id, writer_kind, writer_id, writer_name, created_at, fingerprint) \
         VALUES (?1, ?2, ?3, jsonb(?4), ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
    )?
    .execute(params![
        snapshot.item_seq,
        snapshot.version,
        snapshot.id,
        snapshot.properties,
        snapshot.type_id,
        snapshot.tier,
        snapshot.occurred_at,
        snapshot.source_id,
        snapshot.writer.map(|by| &by.kind),
        snapshot.writer.map(|by| &by.id),
        snapshot.writer.map(|by| &by.name),
        snapshot.created_at,
        content_digest(
            snapshot.type_id,
            snapshot.tier,
            snapshot.occurred_at,
            snapshot.source_id,
            snapshot.properties,
        )?
        .as_slice(),
    ])?;
    Ok(())
}

const SNAPSHOT_BATCH: usize = 500;

pub(super) fn snapshot_ids(
    tx: &Transaction<'_>,
    ids: impl Iterator<Item = String>,
) -> Result<std::collections::HashSet<String>> {
    let mut held = std::collections::HashSet::new();
    let mut ids = ids.peekable();
    let mut batch = Vec::with_capacity(SNAPSHOT_BATCH);
    while ids.peek().is_some() {
        batch.clear();
        batch.extend(ids.by_ref().take(SNAPSHOT_BATCH));
        let marks = vec!["?"; batch.len()].join(", ");
        let mut statement = tx.prepare_cached(&format!(
            "SELECT id FROM item_versions WHERE id IN ({marks})"
        ))?;
        let mut rows = statement.query(params_from_iter(batch.iter()))?;
        while let Some(row) = rows.next()? {
            held.insert(row.get(0)?);
        }
    }
    Ok(held)
}

#[cfg(test)]
mod tests {
    use rusqlite::{Connection, StatementStatus};

    use super::*;

    #[test]
    fn blob_lookup_uses_the_item_type_index() {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&conn).unwrap();
        conn.pragma_update(None, "foreign_keys", false).unwrap();
        let tx = conn.transaction().unwrap();
        let hash = format!("sha256:{}", "a".repeat(64));
        let properties = format!("{{\"blob_ref\":\"{hash}\",\"mime_type\":\"text/plain\"}}");
        for seq in 1..=5_000i64 {
            tx.execute(
                "INSERT INTO items (seq, id, type, state, tier, source, version, schema_version, \
                 occurred_at, created_at, updated_at, last_activity_at, properties) \
                 VALUES (?1, printf('01a1bdba-8640-72ba-b7d6-%012x', ?1), 'core.file', 'active', \
                 'library', 'test', 1, 0, '', '', '', '', jsonb(?2))",
                params![seq, properties],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO blob_references (hash, kind, seq, lends, item_type, edge_type) \
                 VALUES (?1, 'item', ?2, 1, 'core.file', '')",
                params![hash, seq],
            )
            .unwrap();
        }
        let notes = Reach::testing(&["core.note"], &[], &[]);
        let mut lookup = Holders::new(&tx, &notes, 21).unwrap();
        assert!(lookup.of(&hash).unwrap().is_empty());
        let steps = lookup.lookup.statement.get_status(StatementStatus::VmStep);
        assert!(
            steps < 100,
            "{steps} steps for a hash 5,000 unreachable items hold"
        );

        let files = Reach::testing(&["core.file"], &[], &[]);
        let held = Holders::new(&tx, &files, 21).unwrap().of(&hash).unwrap();
        assert_eq!(held.len(), 21);
        assert!(held.windows(2).all(|pair| pair[0].id < pair[1].id));
        assert!(
            plan(&tx, &files).contains("COVERING INDEX blob_references_holders"),
            "{}",
            plan(&tx, &files)
        );
    }

    #[test]
    fn a_vendor_holds_an_item_of_a_type_whether_or_not_a_type_is_registered() {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&conn).unwrap();
        conn.pragma_update(None, "foreign_keys", false).unwrap();
        let tx = conn.transaction().unwrap();
        for (seq, type_id) in [
            (1, "core.note"),
            (2, "app.kept.widget"),
            (3, "app.near2.widget"),
            (4, "app.deep.a.b"),
        ] {
            tx.execute(
                "INSERT INTO items (seq, id, type, state, tier, source, version, schema_version, \
                 occurred_at, created_at, updated_at, last_activity_at, properties) \
                 VALUES (?1, printf('item-%d', ?1), ?2, 'active', 'library', 'test', 1, 0, '', '', \
                 '', '', jsonb('{}'))",
                params![seq, type_id],
            )
            .unwrap();
        }
        let vendor = |name: &str| {
            holds_type_under(&tx, name, |id| {
                crate::app::vendors::vendor_of(id) == Some(name)
            })
            .unwrap()
        };
        assert!(
            vendor("app.kept"),
            "the witness: an item holds a type there"
        );
        assert!(vendor("app.near2"));
        assert!(!vendor("app.near"), "a longer vendor name is not under it");
        assert!(
            !vendor("app.deep"),
            "a deeper id is not a type of the vendor"
        );
        assert!(!vendor("app.none"));
    }

    #[test]
    fn an_unlistable_holder_does_not_change_the_answer() {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&conn).unwrap();
        conn.pragma_update(None, "foreign_keys", false).unwrap();
        let tx = conn.transaction().unwrap();
        let hash = format!("sha256:{}", "b".repeat(64));
        let valid = format!("{{\"blob_ref\":\"{hash}\",\"mime_type\":\"text/plain\"}}");
        let refused = tx.execute(
            "INSERT INTO items (seq, id, type, state, tier, source, version, schema_version, \
             occurred_at, created_at, updated_at, last_activity_at, properties) \
             VALUES (9, 'damaged', 'core.file', 'active', 'library', 'other', 1, 0, '', '', '', \
             '', ?1)",
            [&b"{bad"[..]],
        );
        assert!(
            refused.is_err(),
            "items_event_start and items_event_always parse properties on write"
        );
        let reference = |seq| {
            tx.execute(
                "INSERT INTO blob_references (hash, kind, seq, lends, item_type, edge_type) \
                 VALUES (?1, 'item', ?2, 1, 'core.file', '')",
                params![hash, seq],
            )
            .unwrap();
        };
        for (seq, id, state, source) in [
            (1, "good", "active", "owner"),
            (2, "foreign", "active", "other"),
            (3, "binned", "trashed", "owner"),
        ] {
            tx.execute(
                "INSERT INTO items (seq, id, type, state, tier, source, version, schema_version, \
                 occurred_at, created_at, updated_at, last_activity_at, properties) \
                 VALUES (?1, ?2, 'core.file', ?3, 'library', ?4, 1, 0, '', '', '', '', jsonb(?5))",
                params![seq, id, state, source, valid],
            )
            .unwrap();
            reference(seq);
        }

        let listed = |reach: Reach| Holders::new(&tx, &reach, 21).unwrap().of(&hash);
        let owned = Reach::testing(&[], &["core.file"], &["owner"]);
        let found = listed(owned.clone()).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "good");
        let connector = Reach::testing_own(&["core.file"], "owner");
        let found = listed(connector.clone()).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "good");
        let ids = |reach: Reach| {
            listed(reach)
                .unwrap()
                .into_iter()
                .map(|row| row.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ids(Reach::testing(&["core.file"], &[], &[])),
            vec!["foreign".to_string(), "good".to_string()]
        );
        assert_eq!(
            ids(Reach::testing_own(&["core.file"], "other")),
            vec!["foreign".to_string()]
        );
        for reach in [
            &owned,
            &connector,
            &Reach::testing(&["core.file"], &[], &[]),
        ] {
            let plan = plan(&tx, reach);
            assert!(
                plan.contains("COVERING INDEX blob_references_holders"),
                "{plan}"
            );
        }
        let text = holders_sql(&owned, 21).text;
        let case_at = text.find("CASE WHEN").expect("case");
        let read_at = text.find("properties ->>").expect("read");
        assert!(case_at < read_at, "{text}");
    }

    #[test]
    fn a_reach_past_half_the_variable_limit_prepares() {
        let types: Vec<String> = (0..20_000).map(|n| format!("type.{n}")).collect();
        let refs: Vec<&str> = types.iter().map(String::as_str).collect();
        let mut conn = Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&conn).unwrap();
        let tx = conn.transaction().unwrap();
        for reach in [
            Reach::testing(&refs, &[], &[]),
            Reach::testing(&[], &refs, &["one-source"]),
            Reach::testing_own(&refs, "connector"),
        ] {
            let sql = holders_sql(&reach, 21);
            assert!(
                sql.values.len() < 16,
                "{} parameters for {} types",
                sql.values.len(),
                types.len()
            );
            Holders::new(&tx, &reach, 21).unwrap();
            let plan = plan(&tx, &reach);
            assert!(
                plan.contains("COVERING INDEX blob_references_holders"),
                "{plan}"
            );
        }
    }

    fn plan(tx: &Transaction<'_>, reach: &Reach) -> String {
        let sql = holders_sql(reach, 21);
        let mut statement = tx
            .prepare(&format!("EXPLAIN QUERY PLAN {}", sql.text))
            .unwrap();
        statement.raw_bind_parameter(1, "sha256:aa").unwrap();
        for (at, value) in sql.values.iter().enumerate() {
            statement.raw_bind_parameter(at + 2, value).unwrap();
        }
        let mut rows = statement.raw_query();
        let mut lines = Vec::new();
        while let Some(row) = rows.next().unwrap() {
            lines.push(row.get::<_, String>(3).unwrap());
        }
        lines.join("\n")
    }

    #[test]
    fn a_bin_of_named_items_costs_the_ids_asked_for_and_not_the_bin_held() {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&conn).unwrap();
        let tx = conn.transaction().unwrap();
        let id = |at: u32| format!("01a1bdba-8640-72ba-b7d6-{at:012x}");
        for at in 1..=5_000u32 {
            tx.execute(
                "INSERT INTO items (seq, id, type, state, tier, source, version, schema_version, \
                 occurred_at, created_at, updated_at, last_activity_at, properties) \
                 VALUES (?1, ?2, 'core.note', 'trashed', 'library', 'test', 1, 0, '', \
                 printf('%04d', ?1), '', '', jsonb('{}'))",
                params![at, id(at)],
            )
            .unwrap();
        }
        let asked = BTreeSet::from([id(7), id(4_000), id(9_999)]);
        for after in [None, Some(("4500".to_string(), id(4_500)))] {
            let mut found: Vec<String> = Vec::new();
            newest(&tx, true, None, Some(&asked), after.as_ref(), 200, |row| {
                found.push(row.id);
                Ok(true)
            })
            .unwrap();
            assert_eq!(found, [id(4_000), id(7)]);
            let statement = tx
                .prepare_cached(&newest_sql(true, true, after.is_some()))
                .unwrap();
            let steps = statement.get_status(StatementStatus::VmStep);
            assert!(
                steps < 500,
                "{steps} steps for three ids in a bin of 5,000 items"
            );
        }
    }

    #[test]
    fn a_snapshot_lookup_costs_the_ids_asked_for_and_not_the_history_held() {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&conn).unwrap();
        conn.pragma_update(None, "foreign_keys", false).unwrap();
        let tx = conn.transaction().unwrap();
        let id = |at: u32| format!("01a1bdba-8640-72ba-b7d6-{at:012x}");
        for at in 0..5_000u32 {
            tx.execute(
                "INSERT INTO item_versions (item_seq, version, id, properties, type, tier, \
                 occurred_at, created_at) VALUES (?1, 1, ?2, X'', 'core.note', 'library', '', '')",
                params![at, id(at)],
            )
            .unwrap();
        }
        let asked = [id(7), id(4_000), id(9_999)];
        let held = snapshot_ids(&tx, asked.iter().cloned()).unwrap();
        assert_eq!(held, [id(7), id(4_000)].into_iter().collect());
        let statement = tx
            .prepare_cached("SELECT id FROM item_versions WHERE id IN (?, ?, ?)")
            .unwrap();
        let steps = statement.get_status(StatementStatus::VmStep);
        assert!(steps < 100, "{steps} steps for three ids among 5,000 held");
    }
}
