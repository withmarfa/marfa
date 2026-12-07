use rusqlite::{OptionalExtension, Row, Transaction, params};
use serde_json::Value;

use super::Ask;
use crate::app::access::Maker;
use crate::app::clock::{Unread, readable};
use crate::app::refusal::{Refusal, Result};

pub const QUEUED: &str = "queued";
pub const READING: &str = "reading";
pub const PREVIEWED: &str = "previewed";
pub const WRITING: &str = "writing";
pub const COMPLETED: &str = "completed";
pub const FAILED: &str = "failed";
pub const CANCELED: &str = "canceled";
pub const EXPIRED: &str = "expired";

const OPEN: &str = "('queued', 'reading', 'previewed', 'writing')";

#[derive(Clone, Debug)]
pub struct Transfer {
    pub id: String,
    pub ask: Ask,
    pub holder: Maker,
    pub phase: String,
    pub confirmed: bool,
    pub records: Option<i64>,
    pub sent: i64,
    pub preview: Option<Value>,
    pub report: Option<Value>,
    pub error: Option<Value>,
    pub created_at: String,
    pub touched_at: String,
    pub finished_at: Option<String>,
}

impl Transfer {
    pub fn is_open(&self) -> bool {
        matches!(self.phase.as_str(), QUEUED | READING | PREVIEWED | WRITING)
    }
}

const TRANSFER: &str = "SELECT id, request, key_id, grant_id, phase, confirmed, records, \
     sent, preview, report, error, created_at, touched_at, finished_at FROM transfers";

fn unreadable(column: usize, error: serde_json::Error) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(column, rusqlite::types::Type::Text, error.into())
}

fn json_at(row: &Row<'_>, column: usize) -> rusqlite::Result<Option<Value>> {
    row.get::<_, Option<String>>(column)?
        .map(|text| serde_json::from_str(&text).map_err(|error| unreadable(column, error)))
        .transpose()
}

fn transfer_of(row: &Row<'_>) -> rusqlite::Result<Transfer> {
    let request: String = row.get(1)?;
    let holder = match (
        row.get::<_, Option<String>>(2)?,
        row.get::<_, Option<String>>(3)?,
    ) {
        (Some(id), _) => Maker::Key(id),
        (None, Some(id)) => Maker::Grant(id),
        (None, None) => {
            return Err(rusqlite::Error::InvalidColumnType(
                2,
                "key_id".into(),
                rusqlite::types::Type::Null,
            ));
        }
    };
    Ok(Transfer {
        id: row.get(0)?,
        ask: serde_json::from_str(&request).map_err(|error| unreadable(1, error))?,
        holder,
        phase: row.get(4)?,
        confirmed: row.get(5)?,
        records: row.get(6)?,
        sent: row.get(7)?,
        preview: json_at(row, 8)?,
        report: json_at(row, 9)?,
        error: json_at(row, 10)?,
        created_at: row.get(11)?,
        touched_at: row.get(12)?,
        finished_at: row.get(13)?,
    })
}

fn holder_columns(holder: &Maker) -> (Option<&str>, Option<&str>) {
    match holder {
        Maker::Key(id) => (Some(id), None),
        Maker::Grant(id) => (None, Some(id)),
    }
}

pub fn insert(
    tx: &Transaction<'_>,
    id: &str,
    ask: &Ask,
    holder: &Maker,
    blob_hash: Option<&str>,
    at: &str,
) -> Result<()> {
    let request = serde_json::to_string(ask)
        .map_err(|_| Refusal::internal("a transfer's request did not print"))?;
    let (key_id, grant_id) = holder_columns(holder);
    tx.execute(
        "INSERT INTO transfers (id, key_id, grant_id, phase, request, confirm, blob_hash, \
         created_at, touched_at) VALUES (?1, ?2, ?3, 'queued', ?4, ?5, ?6, ?7, ?7)",
        params![id, key_id, grant_id, request, ask.confirm, blob_hash, at],
    )?;
    if let Some(hash) = blob_hash {
        crate::app::blobs::references::hold_for_transfer(tx, hash)?;
    }
    Ok(())
}

pub fn by_id(tx: &Transaction<'_>, id: &str) -> Result<Option<Transfer>> {
    let mut statement = tx.prepare_cached(&format!("{TRANSFER} WHERE id = ?1"))?;
    Ok(statement.query_row([id], transfer_of).optional()?)
}

/// How many transfers hold memory or wait for it: the cap on them is on this.
pub fn open_count(tx: &Transaction<'_>) -> Result<i64> {
    Ok(tx.query_row(
        &format!("SELECT COUNT(*) FROM transfers WHERE phase IN {OPEN}"),
        [],
        |row| row.get(0),
    )?)
}

/// The oldest transfer waiting for the worker, whether to read its file or to write what was confirmed.
pub fn next_queued(tx: &Transaction<'_>) -> Result<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT id FROM transfers WHERE phase = 'queued' ORDER BY created_at, id LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()?)
}

/// Takes a queued transfer: false when it was canceled or ended since.
pub fn take(tx: &Transaction<'_>, id: &str, phase: &str, at: &str) -> Result<bool> {
    let taken = tx.execute(
        "UPDATE transfers SET phase = ?2, touched_at = ?3 WHERE id = ?1 AND phase = 'queued'",
        params![id, phase, at],
    )?;
    Ok(taken > 0)
}

/// Asks for a previewed transfer to be written; false when it is no longer previewed.
pub fn confirm(tx: &Transaction<'_>, id: &str, at: &str) -> Result<bool> {
    let changed = tx.execute(
        "UPDATE transfers SET phase = 'queued', confirmed = 1, touched_at = ?2 \
         WHERE id = ?1 AND phase = 'previewed'",
        params![id, at],
    )?;
    Ok(changed > 0)
}

pub fn touch(tx: &Transaction<'_>, id: &str, at: &str) -> Result<()> {
    tx.execute(
        "UPDATE transfers SET touched_at = ?2 WHERE id = ?1 AND phase = 'previewed'",
        params![id, at],
    )?;
    Ok(())
}

pub fn phase(tx: &Transaction<'_>, id: &str, phase: &str, at: &str) -> Result<()> {
    tx.execute(
        "UPDATE transfers SET phase = ?2, touched_at = ?3 WHERE id = ?1",
        params![id, phase, at],
    )?;
    Ok(())
}

/// The file is read: what it holds, and the preview built of it.
pub fn previewed(
    tx: &Transaction<'_>,
    id: &str,
    records: i64,
    preview: &Value,
    phase: &str,
    at: &str,
) -> Result<()> {
    tx.execute(
        "UPDATE transfers SET records = ?2, preview = ?3, phase = ?4, touched_at = ?5 WHERE id = ?1",
        params![id, records, preview.to_string(), phase, at],
    )?;
    Ok(())
}

/// What the import has done so far, saved before a write is sent and after it is answered.
pub fn progress(tx: &Transaction<'_>, id: &str, sent: i64, report: &Value, at: &str) -> Result<()> {
    tx.prepare_cached(
        "UPDATE transfers SET sent = ?2, report = ?3, touched_at = ?4 WHERE id = ?1",
    )?
    .execute(params![id, sent, report.to_string(), at])?;
    Ok(())
}

/// Ends a transfer, frees its file for the usual clean-up and drops the text it carried.
pub fn end(
    tx: &Transaction<'_>,
    id: &str,
    phase: &str,
    at: &str,
    report: Option<&Value>,
    error: Option<&Value>,
) -> Result<()> {
    tx.execute(
        "UPDATE transfers SET phase = ?2, finished_at = ?3, touched_at = ?3, blob_hash = NULL, \
         report = COALESCE(?4, report), error = ?5, \
         request = CASE WHEN json_extract(request, '$.file.kind') = 'content' \
         THEN json_set(request, '$.file.text', '') ELSE request END WHERE id = ?1",
        params![
            id,
            phase,
            at,
            report.map(Value::to_string),
            error.map(Value::to_string)
        ],
    )?;
    Ok(())
}

/// A server that stopped leaves what it was doing marked, and none of it runs again: a transfer
/// that was writing failed with its in-flight records unsettled, a previewed one is expired, and
/// one that had not yet saved anything goes back to the queue. Returns each id it ended.
pub fn recover(tx: &Transaction<'_>, at: &str, stopped: &str) -> Result<Vec<String>> {
    let mut ended = Vec::new();
    let mut statement = tx.prepare(
        "SELECT id, report FROM transfers WHERE phase = 'writing' \
         OR (phase = 'queued' AND confirmed = 1) OR phase = 'previewed'",
    )?;
    let rows: Vec<(String, Option<String>)> = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    drop(statement);
    for (id, report) in rows {
        let held = by_id(tx, &id)?;
        let Some(held) = held else { continue };
        if held.phase == WRITING {
            let mut report: Value = report
                .and_then(|text| serde_json::from_str(&text).ok())
                .unwrap_or_else(|| super::run::unsent_report(None, stopped));
            if let Some(map) = report.as_object_mut()
                && map.get("stopped").is_none_or(Value::is_null)
            {
                map.insert("stopped".into(), Value::String(stopped.into()));
                map.insert("complete".into(), Value::Bool(false));
            }
            let error = serde_json::json!({"code": "server_stopped", "message": stopped});
            end(tx, &id, FAILED, at, Some(&report), Some(&error))?;
        } else {
            end(tx, &id, EXPIRED, at, None, None)?;
        }
        ended.push(id);
    }
    tx.execute(
        "UPDATE transfers SET phase = 'queued' WHERE phase = 'reading'",
        [],
    )?;
    Ok(ended)
}

/// Previews nobody touched since `before` are expired, which frees what they hold.
pub fn expire_idle(tx: &Transaction<'_>, before: &str, at: &str) -> Result<Vec<String>> {
    let mut statement = tx.prepare(&format!(
        "SELECT id FROM transfers WHERE phase = 'previewed' AND {} AND touched_at < ?1",
        readable("touched_at")
    ))?;
    let ids: Vec<String> = statement
        .query_map([before], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    drop(statement);
    for id in &ids {
        end(tx, id, EXPIRED, at, None, None)?;
    }
    Ok(ids)
}

pub const UNREAD_ENDED: Unread<'static> = Unread {
    table: "transfers",
    time: "finished_at",
    scope: "1",
};

pub fn remove_ended(tx: &Transaction<'_>, before: &str, limit: i64) -> Result<i64> {
    let removed = tx.execute(
        &format!(
            "DELETE FROM transfers WHERE id IN (SELECT id FROM transfers \
             WHERE {} AND finished_at < ?1 LIMIT ?2)",
            readable("finished_at")
        ),
        params![before, limit],
    )?;
    Ok(removed as i64)
}
