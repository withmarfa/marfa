use std::collections::BTreeSet;

use rusqlite::{OptionalExtension, Row, Transaction, params};
use serde_json::{Map, Value};

use crate::app::clock::Stamp;
use crate::app::fingerprint::Fingerprint;
use crate::app::refusal::{Refusal, Result};

pub struct Registration {
    pub id: String,
    pub key_id: String,
    pub source: String,
    pub name: String,
    pub description: Option<String>,
    pub read_only_types: Vec<String>,
    pub registered_at: String,
    pub updated_at: String,
    pub last_heartbeat_at: Option<String>,
}

pub struct Run {
    pub seq: i64,
    pub id: String,
    pub connector_id: String,
    pub outcome: String,
    pub started_at: String,
    pub finished_at: String,
    pub summary: Option<String>,
    pub error: Option<String>,
    pub reported_at: String,
}

pub struct Hold {
    pub process: String,
    pub expires_at: String,
    expires: Stamp,
}

impl Hold {
    pub fn stands_at(&self, at: &str) -> Result<bool> {
        Ok(self.expires > Stamp::read(at)?)
    }
}

pub struct Document {
    pub state: Map<String, Value>,
    pub problems: Map<String, Value>,
    pub updated_at: String,
    pub restored: Option<RestoreEnd>,
}

pub struct RestoreEnd {
    pub at: String,
    pub event_id: i64,
}

pub struct Agreement {
    pub item_id: String,
    pub waiting: bool,
    pub record: Map<String, Value>,
    pub link: Option<String>,
    pub updated_at: String,
}

/// A JSON column that does not read is a fault, never an empty value.
fn stored<T: serde::de::DeserializeOwned>(row: &Row<'_>, column: &str) -> rusqlite::Result<T> {
    let index = row.as_ref().column_index(column)?;
    let text: String = row.get(index)?;
    serde_json::from_str(&text).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    })
}

pub(super) fn moment(row: &Row<'_>, column: &str) -> rusqlite::Result<String> {
    row.get::<_, Stamp>(column).map(Stamp::text)
}

pub(super) fn optional_moment(row: &Row<'_>, column: &str) -> rusqlite::Result<Option<String>> {
    Ok(row.get::<_, Option<Stamp>>(column)?.map(Stamp::text))
}

fn restore_end(row: &Row<'_>) -> rusqlite::Result<Option<RestoreEnd>> {
    optional_moment(row, "restored_at")?
        .map(|at| {
            Ok(RestoreEnd {
                at,
                event_id: row.get("restored_event_id")?,
            })
        })
        .transpose()
}

fn registration(row: &Row<'_>) -> rusqlite::Result<Registration> {
    Ok(Registration {
        id: row.get("id")?,
        key_id: row.get("key_id")?,
        source: row.get("source")?,
        name: row.get("name")?,
        description: row.get("description")?,
        read_only_types: stored(row, "read_only_types")?,
        registered_at: moment(row, "registered_at")?,
        updated_at: moment(row, "updated_at")?,
        last_heartbeat_at: optional_moment(row, "last_heartbeat_at")?,
    })
}

fn run(row: &Row<'_>) -> rusqlite::Result<Run> {
    Ok(Run {
        seq: row.get("seq")?,
        id: row.get("id")?,
        connector_id: row.get("connector_id")?,
        outcome: row.get("outcome")?,
        started_at: moment(row, "started_at")?,
        finished_at: moment(row, "finished_at")?,
        summary: row.get("summary")?,
        error: row.get("error")?,
        reported_at: moment(row, "reported_at")?,
    })
}

fn agreement(row: &Row<'_>) -> rusqlite::Result<Agreement> {
    Ok(Agreement {
        item_id: row.get("item_id")?,
        waiting: row.get::<_, i64>("waiting")? == 1,
        record: stored(row, "record")?,
        link: row.get("link")?,
        updated_at: moment(row, "updated_at")?,
    })
}

pub fn by_id(tx: &Transaction<'_>, id: &str) -> Result<Option<Registration>> {
    Ok(tx
        .prepare_cached("SELECT * FROM connectors WHERE id = ?1")?
        .query_row([id], registration)
        .optional()?)
}

pub fn by_key(tx: &Transaction<'_>, key_id: &str) -> Result<Option<Registration>> {
    Ok(tx
        .prepare_cached("SELECT * FROM connectors WHERE key_id = ?1")?
        .query_row([key_id], registration)
        .optional()?)
}

pub fn ids_newest_first(tx: &Transaction<'_>) -> Result<Vec<String>> {
    let mut statement = tx.prepare_cached("SELECT id FROM connectors ORDER BY seq DESC")?;
    let ids = statement.query_map([], |row| row.get(0))?;
    Ok(ids.collect::<rusqlite::Result<_>>()?)
}

pub fn of_source(tx: &Transaction<'_>, source: &str) -> Result<Option<Registration>> {
    Ok(tx
        .prepare_cached("SELECT * FROM connectors WHERE source = ?1")?
        .query_row([source], registration)
        .optional()?)
}

// The agreements and the purged links are walked source by source, never row by row.
pub fn keeping(tx: &Transaction<'_>) -> Result<BTreeSet<String>> {
    let mut statement = tx.prepare_cached(
        "WITH RECURSIVE agreed(source) AS ( \
             SELECT MIN(source) FROM connector_agreements \
             UNION ALL \
             SELECT (SELECT MIN(source) FROM connector_agreements WHERE source > agreed.source) \
             FROM agreed WHERE agreed.source IS NOT NULL \
         ), \
         purged(source) AS ( \
             SELECT MIN(source) FROM connector_purged_links \
             UNION ALL \
             SELECT (SELECT MIN(source) FROM connector_purged_links WHERE source > purged.source) \
             FROM purged WHERE purged.source IS NOT NULL \
         ) \
         SELECT source FROM agreed WHERE source IS NOT NULL \
         UNION SELECT source FROM purged WHERE source IS NOT NULL \
         UNION SELECT source FROM connector_states",
    )?;
    let rows = statement.query_map([], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn registered(tx: &Transaction<'_>) -> Result<BTreeSet<String>> {
    let mut statement = tx.prepare_cached(
        "SELECT source FROM connectors \
         UNION SELECT s.source FROM connectors c JOIN api_key_sources s ON s.key_id = c.key_id",
    )?;
    let rows = statement.query_map([], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn declared_by_keys(tx: &Transaction<'_>) -> Result<Vec<(String, Vec<String>)>> {
    let mut statement = tx.prepare_cached("SELECT key_id, read_only_types FROM connectors")?;
    let rows = statement.query_map([], |row| {
        Ok((row.get("key_id")?, stored(row, "read_only_types")?))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub struct Declared<'a> {
    pub key_id: &'a str,
    pub name: &'a str,
    pub description: Option<&'a str>,
    pub read_only_types: &'a [String],
    pub at: &'a str,
}

impl Declared<'_> {
    fn types_text(&self) -> Result<String> {
        serde_json::to_string(self.read_only_types)
            .map_err(|_| Refusal::internal("read_only_types did not print"))
    }
}

pub fn insert(tx: &Transaction<'_>, id: &str, source: &str, new: &Declared<'_>) -> Result<()> {
    tx.prepare_cached(
        "INSERT INTO connectors (id, key_id, source, name, description, read_only_types, \
         registered_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
    )?
    .execute(params![
        id,
        new.key_id,
        source,
        new.name,
        new.description,
        new.types_text()?,
        new.at
    ])?;
    Ok(())
}

// It sets `read_only_types` though only the key may be new: the trigger that reloads what each key
// declares runs on that column.
pub fn replace(tx: &Transaction<'_>, id: &str, new: &Declared<'_>) -> Result<()> {
    tx.prepare_cached(
        "UPDATE connectors SET key_id = ?2, name = ?3, description = ?4, read_only_types = ?5, \
         updated_at = ?6 WHERE id = ?1",
    )?
    .execute(params![
        id,
        new.key_id,
        new.name,
        new.description,
        new.types_text()?,
        new.at
    ])?;
    Ok(())
}

pub fn delete(tx: &Transaction<'_>, id: &str) -> Result<bool> {
    Ok(tx
        .prepare_cached("DELETE FROM connectors WHERE id = ?1")?
        .execute([id])?
        > 0)
}

pub fn heartbeat(tx: &Transaction<'_>, id: &str, at: &str) -> Result<()> {
    tx.prepare_cached("UPDATE connectors SET last_heartbeat_at = ?2 WHERE id = ?1")?
        .execute(params![id, at])?;
    Ok(())
}

pub fn last_run(tx: &Transaction<'_>, connector_id: &str) -> Result<Option<Run>> {
    Ok(tx
        .prepare_cached(
            "SELECT * FROM connector_runs WHERE connector_id = ?1 ORDER BY seq DESC LIMIT 1",
        )?
        .query_row([connector_id], run)
        .optional()?)
}

pub fn last_reported_by(
    tx: &Transaction<'_>,
    connector_id: &str,
    latest: Stamp,
) -> Result<Option<String>> {
    Ok(tx
        .prepare_cached(
            "SELECT max(reported_at) FROM connector_runs \
             WHERE connector_id = ?1 AND reported_at <= ?2",
        )?
        .query_row(params![connector_id, latest], |row| row.get(0))?)
}

pub fn insert_run(tx: &Transaction<'_>, kept: usize, report: &Run) -> Result<()> {
    tx.prepare_cached(
        "INSERT INTO connector_runs (id, connector_id, outcome, started_at, finished_at, \
         summary, error, reported_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?
    .execute(params![
        report.id,
        report.connector_id,
        report.outcome,
        report.started_at,
        report.finished_at,
        report.summary,
        report.error,
        report.reported_at,
    ])?;
    tx.prepare_cached(
        "DELETE FROM connector_runs WHERE connector_id = ?1 AND seq NOT IN \
         (SELECT seq FROM connector_runs WHERE connector_id = ?1 ORDER BY seq DESC LIMIT ?2)",
    )?
    .execute(params![report.connector_id, kept as i64])?;
    Ok(())
}

pub fn run_count(tx: &Transaction<'_>, connector_id: &str) -> Result<i64> {
    Ok(tx
        .prepare_cached("SELECT COUNT(*) FROM connector_runs WHERE connector_id = ?1")?
        .query_row([connector_id], |row| row.get(0))?)
}

pub fn runs_page(
    tx: &Transaction<'_>,
    connector_id: &str,
    after: Option<i64>,
    limit: i64,
) -> Result<Vec<Run>> {
    let mut statement = tx.prepare_cached(
        "SELECT * FROM connector_runs WHERE connector_id = ?1 AND seq < ?2 \
         ORDER BY seq DESC LIMIT ?3",
    )?;
    let after = after.unwrap_or(i64::MAX);
    let rows = statement.query_map(params![connector_id, after, limit], run)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn hold(tx: &Transaction<'_>, connector_id: &str) -> Result<Option<Hold>> {
    Ok(tx
        .prepare_cached("SELECT process, expires_at FROM connector_holds WHERE connector_id = ?1")?
        .query_row([connector_id], |row| {
            let expires: Stamp = row.get("expires_at")?;
            Ok(Hold {
                process: row.get("process")?,
                expires_at: expires.text(),
                expires,
            })
        })
        .optional()?)
}

pub fn put_hold(
    tx: &Transaction<'_>,
    connector_id: &str,
    process: &str,
    until: &str,
) -> Result<()> {
    tx.prepare_cached(
        "INSERT INTO connector_holds (connector_id, process, expires_at) VALUES (?1, ?2, ?3) \
         ON CONFLICT (connector_id) DO UPDATE SET process = ?2, expires_at = ?3",
    )?
    .execute(params![connector_id, process, until])?;
    Ok(())
}

pub fn drop_hold(tx: &Transaction<'_>, connector_id: &str, process: &str) -> Result<()> {
    tx.prepare_cached("DELETE FROM connector_holds WHERE connector_id = ?1 AND process = ?2")?
        .execute(params![connector_id, process])?;
    Ok(())
}

pub fn clear_hold(tx: &Transaction<'_>, connector_id: &str) -> Result<()> {
    tx.prepare_cached("DELETE FROM connector_holds WHERE connector_id = ?1")?
        .execute([connector_id])?;
    Ok(())
}

pub fn kept_for(tx: &Transaction<'_>, source: &str) -> Result<bool> {
    Ok(tx
        .prepare_cached(
            "SELECT 1 FROM connectors WHERE source = ?1 \
             UNION ALL SELECT 1 FROM connector_states WHERE source = ?1 \
             UNION ALL SELECT 1 FROM connector_agreements WHERE source = ?1 \
             UNION ALL SELECT 1 FROM connector_purged_links WHERE source = ?1 LIMIT 1",
        )?
        .exists([source])?)
}

pub fn holds_document(tx: &Transaction<'_>, source: &str) -> Result<bool> {
    Ok(tx
        .prepare_cached("SELECT 1 FROM connector_states WHERE source = ?1")?
        .exists([source])?)
}

pub fn document(tx: &Transaction<'_>, source: &str) -> Result<Option<Document>> {
    Ok(tx
        .prepare_cached("SELECT * FROM connector_states WHERE source = ?1")?
        .query_row([source], |row| {
            Ok(Document {
                state: stored(row, "state")?,
                problems: stored(row, "problems")?,
                updated_at: moment(row, "updated_at")?,
                restored: restore_end(row)?,
            })
        })
        .optional()?)
}

pub fn problems(tx: &Transaction<'_>, source: &str) -> Result<Map<String, Value>> {
    Ok(document(tx, source)?
        .map(|held| held.problems)
        .unwrap_or_default())
}

pub fn put_document(
    tx: &Transaction<'_>,
    source: &str,
    state: &str,
    problems: &str,
    at: &str,
) -> Result<Option<RestoreEnd>> {
    Ok(tx
        .prepare_cached(
            "INSERT INTO connector_states (source, state, problems, updated_at) \
             VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT (source) DO UPDATE SET state = ?2, problems = ?3, updated_at = ?4 \
             RETURNING restored_at, restored_event_id",
        )?
        .query_row(params![source, state, problems, at], restore_end)?)
}

pub fn restore_document(
    tx: &Transaction<'_>,
    source: &str,
    state: &str,
    end: &RestoreEnd,
) -> Result<bool> {
    Ok(tx
        .prepare_cached(
            "INSERT INTO connector_states \
             (source, state, problems, updated_at, restored_at, restored_event_id) \
             VALUES (?1, ?2, '{}', ?3, ?3, ?4) ON CONFLICT (source) DO NOTHING",
        )?
        .execute(params![source, state, end.at, end.event_id])?
        > 0)
}

pub fn clear_document(tx: &Transaction<'_>, source: &str) -> Result<bool> {
    Ok(tx
        .prepare_cached("DELETE FROM connector_states WHERE source = ?1")?
        .execute([source])?
        > 0)
}

pub fn put_agreement(
    tx: &Transaction<'_>,
    source: &str,
    item_id: &str,
    waiting: bool,
    record: &str,
    link: Option<&str>,
    at: &str,
) -> Result<()> {
    tx.prepare_cached(
        "INSERT INTO connector_agreements (source, item_id, waiting, record, link, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6) ON CONFLICT (source, item_id) \
         DO UPDATE SET waiting = ?3, record = ?4, link = ?5, updated_at = ?6",
    )?
    .execute(params![
        source,
        item_id,
        i64::from(waiting),
        record,
        link,
        at
    ])?;
    Ok(())
}

pub fn drop_agreement(tx: &Transaction<'_>, source: &str, item_id: &str) -> Result<usize> {
    Ok(tx
        .prepare_cached("DELETE FROM connector_agreements WHERE source = ?1 AND item_id = ?2")?
        .execute(params![source, item_id])?)
}

pub struct Going {
    pub source: String,
    pub waiting: bool,
    pub record: String,
    pub link: Option<String>,
}

pub fn agreements_on(tx: &Transaction<'_>, item_id: &str) -> Result<Vec<Going>> {
    Ok(tx
        .prepare_cached(
            "SELECT source, waiting, record, link FROM connector_agreements \
             WHERE item_id = ?1 ORDER BY source",
        )?
        .query_map([item_id], |row| {
            Ok(Going {
                source: row.get(0)?,
                waiting: row.get(1)?,
                record: row.get(2)?,
                link: row.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

pub fn agreement_counts(tx: &Transaction<'_>, source: &str) -> Result<(i64, i64)> {
    Ok(tx
        .prepare_cached(
            "SELECT COUNT(*), COALESCE(SUM(waiting), 0) FROM connector_agreements WHERE source = ?1",
        )?
        .query_row([source], |row| Ok((row.get(0)?, row.get(1)?)))?)
}

pub fn bind_agreements(
    tx: &Transaction<'_>,
    source: &str,
    fingerprint: &mut Fingerprint,
) -> Result<()> {
    let mut statement = tx.prepare_cached(
        "SELECT item_id, waiting, record, link FROM connector_agreements WHERE source = ?1 \
         ORDER BY item_id",
    )?;
    let mut rows = statement.query([source])?;
    let mut count = 0i64;
    while let Some(row) = rows.next()? {
        let item_id: String = row.get(0)?;
        let waiting: i64 = row.get(1)?;
        let record: String = row.get(2)?;
        let link: Option<String> = row.get(3)?;
        fingerprint
            .text(&item_id)
            .flag(waiting == 1)
            .text(&record)
            .maybe(link.as_deref());
        count += 1;
    }
    fingerprint.number(count);
    Ok(())
}

pub fn clear_agreements(tx: &Transaction<'_>, source: &str) -> Result<usize> {
    Ok(tx
        .prepare_cached("DELETE FROM connector_agreements WHERE source = ?1")?
        .execute([source])?)
}

pub fn agreement_of(
    tx: &Transaction<'_>,
    source: &str,
    item_id: &str,
) -> Result<Option<Agreement>> {
    Ok(tx
        .prepare_cached("SELECT * FROM connector_agreements WHERE source = ?1 AND item_id = ?2")?
        .query_row(params![source, item_id], agreement)
        .optional()?)
}

pub fn agreements_page(
    tx: &Transaction<'_>,
    source: &str,
    waiting: Option<bool>,
    after: Option<(&str, &str)>,
    limit: i64,
) -> Result<Vec<Agreement>> {
    let (updated, item) = after.unwrap_or(("", ""));
    let mut statement = tx.prepare_cached(
        "SELECT * FROM connector_agreements WHERE source = ?1 \
         AND (?2 IS NULL OR waiting = ?2) \
         AND (updated_at > ?3 OR (updated_at = ?3 AND item_id > ?4)) \
         ORDER BY updated_at, item_id LIMIT ?5",
    )?;
    let rows = statement.query_map(
        params![source, waiting.map(i64::from), updated, item, limit],
        agreement,
    )?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn documents(tx: &Transaction<'_>) -> Result<Vec<(String, Map<String, Value>)>> {
    let mut statement =
        tx.prepare_cached("SELECT source, state FROM connector_states ORDER BY source")?;
    let rows = statement.query_map([], |row| Ok((row.get(0)?, stored(row, "state")?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn every_agreement(tx: &Transaction<'_>) -> Result<Vec<(String, Agreement)>> {
    let mut statement =
        tx.prepare_cached("SELECT * FROM connector_agreements ORDER BY source, item_id")?;
    let rows = statement.query_map([], |row| Ok((row.get("source")?, agreement(row)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}
