use std::collections::BTreeMap;

use marfa_transfer::Progress;
use marfa_transfer::json::report_of;
use rusqlite::{OptionalExtension, Row, Transaction, params};
use serde_json::Value;

use super::Job;
use crate::app::access::Holder;
use crate::app::clock::{Unread, readable};
use crate::app::oauth::scope::{ScopeSet, common};
use crate::app::refusal::{Refusal, Result};

pub const QUEUED: &str = "queued";
pub const READING: &str = "reading";
pub const PREVIEWED: &str = "previewed";
pub const WRITING: &str = "writing";
pub const COMPLETED: &str = "completed";
pub const FAILED: &str = "failed";
pub const CANCELED: &str = "canceled";
pub const EXPIRED: &str = "expired";

const TYPES_READ: &str = "types_read";
const READ_THROUGH: &str = "read_through";

const OPEN: &str = "('queued', 'reading', 'previewed', 'writing')";

#[derive(Clone, Debug)]
pub struct Transfer {
    pub id: String,
    pub job: Job,
    pub blob_hash: Option<String>,
    pub holder: Holder,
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
    pub types_read: Vec<String>,
    // A type absent here was read whole.
    pub read_through: BTreeMap<String, String>,
}

impl Transfer {
    pub fn is_open(&self) -> bool {
        matches!(self.phase.as_str(), QUEUED | READING | PREVIEWED | WRITING)
    }

    pub fn record_count(&self) -> usize {
        self.records
            .and_then(|records| usize::try_from(records).ok())
            .unwrap_or(0)
    }
}

const TRANSFER: &str = "SELECT t.id, t.request, t.holder_kind, t.holder_id, t.phase, t.confirmed, \
     t.records, COALESCE(p.sent, t.sent), t.preview, COALESCE(p.report, t.report), t.error, \
     t.created_at, COALESCE(p.touched_at, t.touched_at), t.finished_at, t.holder_scopes, t.blob_hash \
     FROM transfers t LEFT JOIN transfer_progress p ON p.transfer_id = t.id";

fn unreadable(column: usize, error: serde_json::Error) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(column, rusqlite::types::Type::Text, error.into())
}

fn json_at(row: &Row<'_>, column: usize) -> rusqlite::Result<Option<Value>> {
    row.get::<_, Option<String>>(column)?
        .map(|text| serde_json::from_str(&text).map_err(|error| unreadable(column, error)))
        .transpose()
}

fn holder_of(kind: &str, id: String, scopes: Option<String>) -> rusqlite::Result<Holder> {
    match (kind, scopes) {
        ("key", None) => Ok(Holder::Key(id)),
        ("chain", Some(scopes)) => Ok(Holder::Chain {
            id,
            scopes: ScopeSet::parse(&scopes),
        }),
        _ => Err(rusqlite::Error::InvalidColumnType(
            2,
            "holder_kind".into(),
            rusqlite::types::Type::Text,
        )),
    }
}

fn transfer_of(row: &Row<'_>) -> rusqlite::Result<Transfer> {
    let mut request: Value =
        serde_json::from_str(&row.get::<_, String>(1)?).map_err(|error| unreadable(1, error))?;
    let types_read = request
        .as_object_mut()
        .and_then(|fields| fields.remove(TYPES_READ))
        .map(serde_json::from_value)
        .transpose()
        .map_err(|error| unreadable(1, error))?
        .unwrap_or_default();
    let read_through = request
        .as_object_mut()
        .and_then(|fields| fields.remove(READ_THROUGH))
        .map(serde_json::from_value)
        .transpose()
        .map_err(|error| unreadable(1, error))?
        .unwrap_or_default();
    let holder = holder_of(&row.get::<_, String>(2)?, row.get(3)?, row.get(14)?)?;
    Ok(Transfer {
        id: row.get(0)?,
        job: serde_json::from_value(request).map_err(|error| unreadable(1, error))?,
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
        blob_hash: row.get(15)?,
        types_read,
        read_through,
    })
}

fn holder_columns(holder: &Holder) -> (&'static str, &str, Option<String>) {
    match holder {
        Holder::Key(id) => ("key", id, None),
        Holder::Chain { id, scopes } => ("chain", id, Some(scopes.to_text())),
    }
}

pub fn insert(
    tx: &Transaction<'_>,
    id: &str,
    job: &Job,
    holder: &Holder,
    blob_hash: Option<&str>,
    file_bytes: i64,
    at: &str,
) -> Result<()> {
    let request = serde_json::to_string(job)
        .map_err(|_| Refusal::internal("a transfer's request did not print"))?;
    let (kind, holder_id, scopes) = holder_columns(holder);
    tx.execute(
        "INSERT INTO transfers (id, holder_kind, holder_id, holder_scopes, phase, request, \
         blob_hash, file_bytes, created_at, touched_at) \
         VALUES (?1, ?2, ?3, ?4, 'queued', ?5, ?6, ?7, ?8, ?8)",
        params![
            id, kind, holder_id, scopes, request, blob_hash, file_bytes, at
        ],
    )?;
    if let Some(hash) = blob_hash {
        crate::app::blobs::references::hold_for_transfer(tx, hash)?;
    }
    Ok(())
}

pub fn note_types_read(
    tx: &Transaction<'_>,
    id: &str,
    types: &[String],
    read_through: &BTreeMap<String, String>,
) -> Result<()> {
    let printed = || Refusal::internal("a transfer's types did not print");
    let types = serde_json::to_string(types).map_err(|_| printed())?;
    let through = serde_json::to_string(read_through).map_err(|_| printed())?;
    tx.execute(
        &format!(
            "UPDATE transfers SET request = json_set(request, '$.{TYPES_READ}', json(?2), \
             '$.{READ_THROUGH}', json(?3)) WHERE id = ?1"
        ),
        params![id, types, through],
    )?;
    Ok(())
}

pub fn by_id(tx: &Transaction<'_>, id: &str) -> Result<Option<Transfer>> {
    let mut statement = tx.prepare_cached(&format!("{TRANSFER} WHERE t.id = ?1"))?;
    Ok(statement.query_row([id], transfer_of).optional()?)
}

pub fn holder(tx: &Transaction<'_>, id: &str) -> Result<Option<Holder>> {
    Ok(tx
        .query_row(
            "SELECT holder_kind, holder_id, holder_scopes FROM transfers WHERE id = ?1",
            [id],
            |row| holder_of(&row.get::<_, String>(0)?, row.get(1)?, row.get(2)?),
        )
        .optional()?)
}

pub fn narrow_holder(tx: &Transaction<'_>, id: &str, scopes: &ScopeSet) -> Result<()> {
    let Some(Holder::Chain { scopes: held, .. }) = holder(tx, id)? else {
        return Ok(());
    };
    let narrowed = common(&held, scopes);
    if !narrowed.same_literals(&held) {
        tx.execute(
            "UPDATE transfers SET holder_scopes = ?2 WHERE id = ?1",
            params![id, narrowed.to_text()],
        )?;
    }
    Ok(())
}

pub fn narrow_chain(tx: &Transaction<'_>, chain_id: &str, scopes: &ScopeSet) -> Result<()> {
    let held: Vec<String> = tx
        .prepare("SELECT id FROM transfers WHERE holder_kind = 'chain' AND holder_id = ?1")?
        .query_map([chain_id], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for id in held {
        narrow_holder(tx, &id, scopes)?;
    }
    Ok(())
}

pub fn open_count(tx: &Transaction<'_>) -> Result<i64> {
    Ok(tx.query_row(
        &format!("SELECT COUNT(*) FROM transfers WHERE phase IN {OPEN}"),
        [],
        |row| row.get(0),
    )?)
}

pub struct Summary {
    pub id: String,
    pub kind: String,
    pub phase: String,
    pub holder: Holder,
    pub created_at: String,
    pub touched_at: String,
}

impl Summary {
    pub fn of(held: &Transfer) -> Summary {
        Summary {
            id: held.id.clone(),
            kind: match held.job {
                Job::Import(_) => "import",
                Job::Export(_) => "export",
            }
            .to_string(),
            phase: held.phase.clone(),
            holder: held.holder.clone(),
            created_at: held.created_at.clone(),
            touched_at: held.touched_at.clone(),
        }
    }
}

pub fn open_summaries(tx: &Transaction<'_>) -> Result<Vec<Summary>> {
    let mut statement = tx.prepare_cached(&format!(
        "SELECT t.id, json_extract(t.request, '$.kind'), t.phase, t.holder_kind, t.holder_id, \
         t.holder_scopes, t.created_at, COALESCE(p.touched_at, t.touched_at) \
         FROM transfers t LEFT JOIN transfer_progress p ON p.transfer_id = t.id \
         WHERE t.phase IN {OPEN} ORDER BY t.created_at, t.id"
    ))?;
    let found = statement
        .query_map([], |row| {
            Ok(Summary {
                id: row.get(0)?,
                kind: row.get(1)?,
                phase: row.get(2)?,
                holder: holder_of(&row.get::<_, String>(3)?, row.get(4)?, row.get(5)?)?,
                created_at: row.get(6)?,
                touched_at: row.get(7)?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(found)
}

pub fn open_count_held(tx: &Transaction<'_>, holder: &Holder) -> Result<i64> {
    let (kind, id, _) = holder_columns(holder);
    Ok(tx.query_row(
        &format!(
            "SELECT COUNT(*) FROM transfers WHERE phase IN {OPEN} AND holder_kind = ?1 AND holder_id = ?2"
        ),
        params![kind, id],
        |row| row.get(0),
    )?)
}

pub fn open_bytes(tx: &Transaction<'_>) -> Result<i64> {
    Ok(tx.query_row(
        &format!("SELECT COALESCE(SUM(file_bytes), 0) FROM transfers WHERE phase IN {OPEN}"),
        [],
        |row| row.get(0),
    )?)
}

pub fn next_queued(tx: &Transaction<'_>) -> Result<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT id FROM transfers WHERE phase = 'queued' ORDER BY created_at, id LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn take(tx: &Transaction<'_>, id: &str, phase: &str, at: &str) -> Result<bool> {
    let taken = tx.execute(
        "UPDATE transfers SET phase = ?2, touched_at = ?3 WHERE id = ?1 AND phase = 'queued'",
        params![id, phase, at],
    )?;
    Ok(taken > 0)
}

pub fn confirm(tx: &Transaction<'_>, id: &str, at: &str) -> Result<bool> {
    let changed = tx.execute(
        "UPDATE transfers SET phase = 'queued', confirmed = 1, touched_at = ?2 \
         WHERE id = ?1 AND phase = 'previewed'",
        params![id, at],
    )?;
    Ok(changed > 0)
}

pub fn touch(tx: &Transaction<'_>, id: &str, at: &str, not_after: Option<&str>) -> Result<bool> {
    let touched = tx
        .prepare_cached(&format!(
            "UPDATE transfers SET touched_at = ?2 WHERE id = ?1 AND phase = 'previewed' \
             AND (?3 IS NULL OR touched_at < ?3 OR NOT {})",
            readable("touched_at")
        ))?
        .execute(params![id, at, not_after])?;
    Ok(touched > 0)
}

pub fn previewed(
    tx: &Transaction<'_>,
    id: &str,
    records: i64,
    preview: &Value,
    phase: &str,
    at: &str,
) -> Result<bool> {
    let saved = tx.execute(
        "UPDATE transfers SET records = ?2, preview = ?3, phase = ?4, touched_at = ?5 \
         WHERE id = ?1 AND phase = 'reading' AND cancel_asked = 0",
        params![id, records, preview.to_string(), phase, at],
    )?;
    Ok(saved > 0)
}

pub fn read_so_far(tx: &Transaction<'_>, id: &str, records: i64, at: &str) -> Result<()> {
    tx.prepare_cached(
        "UPDATE transfers SET records = ?2, touched_at = ?3 WHERE id = ?1 AND phase = 'reading'",
    )?
    .execute(params![id, records, at])?;
    Ok(())
}

pub fn end_export(
    tx: &Transaction<'_>,
    id: &str,
    hash: Option<&str>,
    records: i64,
    report: &Value,
    at: &str,
) -> Result<bool> {
    let ended = tx.execute(
        "UPDATE transfers SET phase = 'completed', finished_at = ?2, touched_at = ?2, \
         blob_hash = ?3, records = ?4, report = ?5 \
         WHERE id = ?1 AND phase = 'reading' AND cancel_asked = 0",
        params![id, at, hash, records, report.to_string()],
    )?;
    Ok(ended > 0)
}

pub fn ask_cancel(tx: &Transaction<'_>, id: &str) -> Result<bool> {
    let asked = tx.execute(
        "UPDATE transfers SET cancel_asked = 1 WHERE id = ?1 AND phase IN ('reading', 'writing')",
        [id],
    )?;
    Ok(asked > 0)
}

pub fn cancel_asked(tx: &Transaction<'_>, id: &str) -> Result<bool> {
    Ok(tx
        .query_row(
            "SELECT cancel_asked FROM transfers WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(false))
}

pub fn end_unreadable(tx: &Transaction<'_>, id: &str, at: &str, error: &Value) -> Result<bool> {
    let request: Option<String> = tx
        .query_row("SELECT request FROM transfers WHERE id = ?1", [id], |row| {
            row.get(0)
        })
        .optional()?;
    let Some(request) = request else {
        return Ok(false);
    };
    if serde_json::from_str::<Job>(&request).is_ok() {
        return Ok(false);
    }
    end(tx, id, FAILED, at, None, Some(error))?;
    Ok(true)
}

pub fn idle_due(tx: &Transaction<'_>, before: &str) -> Result<bool> {
    Ok(tx
        .prepare_cached(&format!(
            "SELECT EXISTS (SELECT 1 FROM transfers WHERE phase = 'previewed' AND {} AND touched_at < ?1)",
            readable("touched_at")
        ))?
        .query_row([before], |row| row.get(0))?)
}

pub fn oldest_preview(tx: &Transaction<'_>) -> Result<Option<String>> {
    Ok(tx.query_row(
        &format!(
            "SELECT MIN(touched_at) FROM transfers WHERE phase = 'previewed' AND {}",
            readable("touched_at")
        ),
        [],
        |row| row.get(0),
    )?)
}

// Marks a write as in flight, saving what the import has done so far. False when a cancel was recorded, so the write must not be sent.
pub fn mark_in_flight(
    tx: &Transaction<'_>,
    id: &str,
    sent: i64,
    progress: &Progress,
    at: &str,
) -> Result<bool> {
    let marked = tx
        .prepare_cached(
            "INSERT INTO transfer_progress (transfer_id, sent, touched_at, report) \
             SELECT id, ?2, ?3, ?4 FROM transfers WHERE id = ?1 AND cancel_asked = 0 \
             ON CONFLICT (transfer_id) DO UPDATE SET sent = excluded.sent, \
             touched_at = excluded.touched_at, report = excluded.report",
        )?
        .execute(params![id, sent, at, progress.report.to_string()])?;
    if marked == 0 {
        return Ok(false);
    }
    let mut says = tx.prepare_cached(
        "INSERT INTO transfer_records (transfer_id, record, said) VALUES (?1, ?2, ?3) \
         ON CONFLICT (transfer_id, record) DO UPDATE SET said = excluded.said",
    )?;
    let mut says_nothing =
        tx.prepare_cached("DELETE FROM transfer_records WHERE transfer_id = ?1 AND record = ?2")?;
    for (record, said) in &progress.records {
        let record = i64::try_from(*record)
            .map_err(|_| Refusal::internal("a transfer's record is past every number"))?;
        match said {
            Some(said) => says.execute(params![id, record, said.to_string()])?,
            None => says_nothing.execute(params![id, record])?,
        };
    }
    Ok(true)
}

enum Reported {
    // Nothing was saved before a write.
    Nothing,
    Unreadable,
    Whole(Value),
}

// The report as it was at the last save before a write.
fn reported(tx: &Transaction<'_>, id: &str) -> Result<Reported> {
    let report: Option<String> = tx
        .prepare_cached("SELECT report FROM transfer_progress WHERE transfer_id = ?1")?
        .query_row([id], |row| row.get(0))
        .optional()?;
    let Some(report) = report else {
        return Ok(Reported::Nothing);
    };
    let mut statement = tx.prepare_cached(
        "SELECT said FROM transfer_records WHERE transfer_id = ?1 ORDER BY record",
    )?;
    let records = statement
        .query_map([id], |row| row.get(0))?
        .collect::<rusqlite::Result<Vec<String>>>()?;
    let records = records
        .into_iter()
        .map(|said| serde_json::from_str(&said).ok());
    let whole = serde_json::from_str(&report)
        .ok()
        .and_then(|report| report_of(report, records));
    Ok(whole.map_or(Reported::Unreadable, Reported::Whole))
}

pub fn unsent(tx: &Transaction<'_>, id: &str, sent: i64) -> Result<()> {
    tx.execute(
        "UPDATE transfer_progress SET sent = ?2 WHERE transfer_id = ?1",
        params![id, sent],
    )?;
    Ok(())
}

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
         sent = COALESCE((SELECT sent FROM transfer_progress WHERE transfer_id = ?1), sent), \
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
    tx.execute("DELETE FROM transfer_records WHERE transfer_id = ?1", [id])?;
    tx.execute("DELETE FROM transfer_progress WHERE transfer_id = ?1", [id])?;
    Ok(())
}

pub fn stopped_report(saved: Option<Value>, records: usize, reason: &str) -> Value {
    let mut report = saved.unwrap_or_else(|| super::run::unsent_report(None, records, reason));
    if let Some(map) = report.as_object_mut()
        && map.get("stopped").is_none_or(Value::is_null)
    {
        map.insert("stopped".into(), Value::String(reason.into()));
        map.insert("complete".into(), Value::Bool(false));
    }
    report
}

pub fn end_lost(
    tx: &Transaction<'_>,
    id: &str,
    at: &str,
    error: &Value,
    reason: &str,
) -> Result<()> {
    let records: Option<i64> = tx
        .query_row(
            "SELECT COALESCE(records, 0) FROM transfers WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(records) = records else {
        return Ok(());
    };
    let saved = match reported(tx, id)? {
        Reported::Nothing => None,
        Reported::Whole(report) => Some(report),
        Reported::Unreadable => {
            return Err(Refusal::internal("a transfer's report did not read"));
        }
    };
    end(
        tx,
        id,
        FAILED,
        at,
        Some(&stopped_report(
            saved,
            usize::try_from(records).unwrap_or(0),
            reason,
        )),
        Some(error),
    )
}

pub fn recover(tx: &Transaction<'_>, at: &str, stopped: &str) -> Result<Vec<String>> {
    let mut statement = tx.prepare(
        "SELECT id, phase, cancel_asked, COALESCE(json_extract(request, '$.kind') = 'export', 0), \
                COALESCE(records, 0) \
         FROM transfers \
         WHERE phase IN ('writing', 'previewed', 'reading') OR (phase = 'queued' AND confirmed = 1)",
    )?;
    let rows: Vec<(String, String, bool, bool, i64)> = statement
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    drop(statement);
    let mut ended = Vec::new();
    for (id, phase, canceled, export, records) in rows {
        let records = usize::try_from(records).unwrap_or(0);
        match (phase.as_str(), canceled) {
            (READING, true) if export => {
                let report = super::export::unwritten_report(super::export::CANCELED_TEXT);
                end(tx, &id, CANCELED, at, Some(&report), None)?;
            }
            (READING, false) if export => {
                let report = super::export::unwritten_report(super::export::STOPPED_TEXT);
                let error = serde_json::json!({
                    "code": "server_stopped",
                    "message": super::export::STOPPED_TEXT
                });
                end(tx, &id, FAILED, at, Some(&report), Some(&error))?;
            }
            (READING, true) => {
                let report = super::run::unsent_report(None, 0, super::run::CANCELED_UNREAD);
                end(tx, &id, CANCELED, at, Some(&report), None)?;
            }
            (READING, false) => {
                let report = super::run::unsent_report(None, 0, super::run::STOPPED_UNREAD);
                let error = serde_json::json!({
                    "code": "server_stopped",
                    "message": super::run::STOPPED_UNREAD
                });
                end(tx, &id, FAILED, at, Some(&report), Some(&error))?;
            }
            (WRITING, canceled) => {
                let reason = if canceled {
                    super::run::CANCELED_TEXT
                } else {
                    stopped
                };
                let report = match reported(tx, &id)? {
                    Reported::Unreadable => super::run::unread_report(canceled),
                    Reported::Whole(saved) => stopped_report(Some(saved), records, reason),
                    Reported::Nothing => stopped_report(None, records, reason),
                };
                if canceled {
                    end(tx, &id, CANCELED, at, Some(&report), None)?;
                } else {
                    let error = serde_json::json!({"code": "server_stopped", "message": stopped});
                    end(tx, &id, FAILED, at, Some(&report), Some(&error))?;
                }
            }
            (QUEUED, _) => {
                let report =
                    super::run::unsent_report(None, records, super::run::STOPPED_UNWRITTEN);
                let error = serde_json::json!({
                    "code": "server_stopped",
                    "message": super::run::STOPPED_UNWRITTEN
                });
                end(tx, &id, FAILED, at, Some(&report), Some(&error))?;
            }
            _ => end(tx, &id, EXPIRED, at, None, None)?,
        }
        ended.push(id);
    }
    Ok(ended)
}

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

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn database() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(include_str!("../../db/migrations/0035_transfers.sql"))
            .unwrap();
        conn.execute_batch(include_str!("../../db/migrations/0037_transfers_rowid.sql"))
            .unwrap();
        conn.execute_batch(PROGRESS).unwrap();
        conn
    }

    const PROGRESS: &str = include_str!("../../db/migrations/0055_transfer_progress.sql");

    fn progress(report: Value, records: Vec<(usize, Option<Value>)>) -> Progress {
        Progress { report, records }
    }

    // A report as `Progress` carries it: every list there, and none with an entry.
    fn counts(created: usize) -> Value {
        serde_json::json!({
            "created": created, "complete": false, "stopped": null,
            "refused": [], "changed_since_preview": [], "failed": [], "unsettled": [],
            "links_not_written": [], "undo": { "moved_links": [] },
        })
    }

    fn damage(tx: &Transaction<'_>, id: &str) {
        assert!(mark_in_flight(tx, id, 1, &progress(counts(0), vec![]), "t1").unwrap());
        tx.execute(
            "UPDATE transfer_progress SET report = '1e999' WHERE transfer_id = ?1",
            [id],
        )
        .unwrap();
    }

    fn left_over(tx: &Transaction<'_>) -> i64 {
        tx.query_row(
            "SELECT (SELECT COUNT(*) FROM transfer_progress) + (SELECT COUNT(*) FROM transfer_records)",
            [],
            |row| row.get(0),
        )
        .unwrap()
    }

    fn row(conn: &Connection, id: &str, phase: &str, request: &str) {
        conn.execute(
            "INSERT INTO transfers (id, holder_kind, holder_id, phase, request, file_bytes, created_at, touched_at) \
             VALUES (?1, 'key', 'k', ?2, ?3, 0, 't', 't')",
            params![id, phase, request],
        )
        .unwrap();
    }

    #[test]
    fn a_stored_request_that_does_not_read_is_failed_and_does_not_stop_recovery() {
        let mut conn = database();
        row(&conn, "bad", "queued", r#"{"unknown":true}"#);
        row(&conn, "writing", "writing", r#"{"unknown":true}"#);
        let tx = conn.transaction().unwrap();

        let ended = recover(&tx, "later", "stopped").unwrap();
        assert_eq!(ended, vec!["writing".to_string()]);

        let error = serde_json::json!({"code": "transfer_unreadable", "message": "m"});
        assert!(end_unreadable(&tx, "bad", "later", &error).unwrap());
        let failed: (String, String) = tx
            .query_row(
                "SELECT phase, error FROM transfers WHERE id = 'bad'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(failed.0, FAILED);
        assert!(failed.1.contains("transfer_unreadable"));
        assert!(!end_unreadable(&tx, "missing", "later", &error).unwrap());
    }

    fn phase_of(tx: &Transaction<'_>, id: &str) -> (String, Option<String>, Option<String>) {
        tx.query_row(
            "SELECT phase, report, error FROM transfers WHERE id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap()
    }

    const REQUEST: &str = r#"{"kind":"import","file":{"kind":"content","text":"a"},"format":"csv","sheet":null,"encoding":null,"target":{"kind":"new_table","title":"t"},"map":{},"skip":[],"match_key":null,"match_id":null,"kinds":{},"clear":false,"date_formats":{},"time_zone":null,"links":[],"confirm":true}"#;

    #[test]
    fn a_write_is_not_marked_in_flight_once_a_cancel_is_recorded() {
        let mut conn = database();
        row(&conn, "w", "writing", REQUEST);
        let tx = conn.transaction().unwrap();
        assert!(mark_in_flight(&tx, "w", 1, &progress(counts(1), vec![]), "t1").unwrap());
        assert!(ask_cancel(&tx, "w").unwrap());
        assert!(!mark_in_flight(&tx, "w", 2, &progress(counts(2), vec![]), "t2").unwrap());
        let held = by_id(&tx, "w").unwrap().unwrap();
        assert_eq!((held.sent, held.touched_at.as_str()), (1, "t1"));
        assert_eq!(held.report.unwrap()["created"], 1);
    }

    #[test]
    fn a_save_writes_only_the_records_that_changed_and_a_restart_reads_them_all() {
        let mut conn = database();
        row(&conn, "w", "writing", REQUEST);
        row(&conn, "other", "writing", REQUEST);
        let tx = conn.transaction().unwrap();
        let link = |edge: &str| Some(serde_json::json!({ "moved_links": [{ "edge_id": edge }] }));
        let sent = |at: usize| Some(serde_json::json!({ "unsettled": [{ "row": at }] }));
        assert!(
            mark_in_flight(&tx, "w", 1, &progress(counts(0), vec![(2, sent(2))]), "t").unwrap()
        );
        assert!(
            mark_in_flight(
                &tx,
                "other",
                1,
                &progress(counts(0), vec![(2, sent(9))]),
                "t"
            )
            .unwrap()
        );
        for at in 3..200 {
            let before = tx.total_changes();
            let changed = vec![(at - 1, link(&(at - 1).to_string())), (at, sent(at))];
            assert!(
                mark_in_flight(&tx, "w", at as i64, &progress(counts(0), changed), "t").unwrap()
            );
            assert_eq!(tx.total_changes() - before, 3, "at {at}");
        }
        let gone = progress(counts(0), vec![(199, None), (1, link("1"))]);
        assert!(mark_in_flight(&tx, "w", 200, &gone, "t").unwrap());

        recover(&tx, "later", "stopped").unwrap();
        let held = by_id(&tx, "w").unwrap().unwrap();
        assert_eq!((held.sent, held.phase.as_str()), (200, FAILED));
        let report = held.report.unwrap();
        let moved: Vec<Value> = (1..199)
            .map(|at| serde_json::json!({ "edge_id": at.to_string() }))
            .collect();
        assert_eq!(report["undo"]["moved_links"], Value::Array(moved));
        assert_eq!(report["unsettled"], serde_json::json!([]));
        assert_eq!(report["stopped"], "stopped");
        assert_eq!(left_over(&tx), 0);
    }

    #[test]
    fn an_import_an_earlier_release_left_writing_keeps_its_whole_report() {
        let mut conn = database();
        conn.execute_batch("DROP TABLE transfer_records; DROP TABLE transfer_progress;")
            .unwrap();
        row(&conn, "w", "writing", REQUEST);
        let mut whole = counts(2);
        whole["undo"]["moved_links"] = serde_json::json!([{ "edge_id": "a" }]);
        whole["unsettled"] = serde_json::json!([{ "row": 3 }]);
        conn.execute(
            "UPDATE transfers SET report = ?1, sent = 4 WHERE id = 'w'",
            [whole.to_string()],
        )
        .unwrap();
        conn.execute_batch(PROGRESS).unwrap();
        let tx = conn.transaction().unwrap();
        recover(&tx, "later", "stopped").unwrap();
        let held = by_id(&tx, "w").unwrap().unwrap();
        whole["stopped"] = "stopped".into();
        assert_eq!((held.sent, held.report), (4, Some(whole)));
    }

    #[test]
    fn a_preview_is_due_to_expire_only_when_it_was_last_used_before_the_cutoff() {
        let conn = database();
        let stamped = |id: &str, phase: &str, at: &str| {
            row(&conn, id, phase, REQUEST);
            conn.execute(
                "UPDATE transfers SET touched_at = ?2 WHERE id = ?1",
                params![id, at],
            )
            .unwrap();
        };
        let due = |before: &str| {
            let tx = conn.unchecked_transaction().unwrap();
            idle_due(&tx, before).unwrap()
        };
        assert!(!due("2026-01-01T00:30:00.000Z"));
        stamped("fresh", PREVIEWED, "2026-01-01T00:40:00.000Z");
        stamped("queued", QUEUED, "2026-01-01T00:00:00.000Z");
        stamped("garbled", PREVIEWED, "yesterday");
        assert!(!due("2026-01-01T00:30:00.000Z"));
        stamped("stale", PREVIEWED, "2026-01-01T00:10:00.000Z");
        assert!(due("2026-01-01T00:30:00.000Z"));
    }

    #[test]
    fn a_read_is_counted_as_use_at_most_once_in_the_stretch_it_is_given() {
        let conn = database();
        row(&conn, "p", PREVIEWED, REQUEST);
        row(&conn, "q", QUEUED, REQUEST);
        let at = |id: &str| -> String {
            conn.query_row(
                "SELECT touched_at FROM transfers WHERE id = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap()
        };
        let stamp = |id: &str, to: &str| {
            conn.execute(
                "UPDATE transfers SET touched_at = ?2 WHERE id = ?1",
                params![id, to],
            )
            .unwrap();
        };
        let tx = conn.unchecked_transaction().unwrap();
        stamp("p", "2026-01-01T00:10:00.000Z");
        let cutoff = Some("2026-01-01T00:09:00.000Z");
        assert!(!touch(&tx, "p", "2026-01-01T00:10:30.000Z", cutoff).unwrap());
        assert_eq!(at("p"), "2026-01-01T00:10:00.000Z");
        let cutoff = Some("2026-01-01T00:10:01.000Z");
        assert!(touch(&tx, "p", "2026-01-01T00:11:00.000Z", cutoff).unwrap());
        assert_eq!(at("p"), "2026-01-01T00:11:00.000Z");
        assert!(touch(&tx, "p", "2026-01-01T00:11:01.000Z", None).unwrap());
        stamp("p", "garbled");
        assert!(
            touch(
                &tx,
                "p",
                "2026-01-01T00:12:00.000Z",
                Some("2026-01-01T00:00:00.000Z")
            )
            .unwrap()
        );
        assert!(!touch(&tx, "q", "2026-01-01T00:12:00.000Z", None).unwrap());
    }

    #[test]
    fn the_table_made_again_keeps_each_transfer_and_the_indexes_on_it() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(include_str!("../../db/migrations/0035_transfers.sql"))
            .unwrap();
        conn.execute(
            "INSERT INTO transfers (id, holder_kind, holder_id, holder_scopes, phase, request, confirm, \
             confirmed, cancel_asked, blob_hash, file_bytes, records, sent, preview, report, error, \
             created_at, touched_at, finished_at) \
             VALUES ('a', 'chain', 'c', 'core.note:write', 'previewed', ?1, 1, 1, 1, 'sha256:h', 7, 3, 2, \
             '{\"p\":1}', '{\"r\":2}', '{\"e\":3}', 'c0', 't0', 'f0')",
            [REQUEST],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO transfers (id, holder_kind, holder_id, phase, request, confirm, file_bytes, created_at, touched_at) \
             VALUES ('b', 'key', 'k', 'queued', ?1, 0, 0, 't', 't')",
            [REQUEST],
        )
        .unwrap();
        conn.execute_batch(
            "CREATE INDEX transfers_chain ON transfers (holder_id) WHERE holder_kind = 'chain';",
        )
        .unwrap();
        let before = |conn: &Connection| -> Vec<String> {
            conn.prepare(
                "SELECT id || '|' || holder_kind || '|' || holder_id || '|' || COALESCE(holder_scopes, '-') || '|' \
                 || phase || '|' || request || '|' || confirmed || cancel_asked || '|' \
                 || COALESCE(blob_hash, '-') || '|' || file_bytes || '|' || COALESCE(records, '-') || '|' || sent \
                 || '|' || COALESCE(preview, '-') || COALESCE(report, '-') || COALESCE(error, '-') || '|' \
                 || created_at || touched_at || COALESCE(finished_at, '-') FROM transfers ORDER BY id",
            )
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
        };
        let held = before(&conn);
        assert_eq!(held.len(), 2);

        conn.execute_batch(include_str!("../../db/migrations/0037_transfers_rowid.sql"))
            .unwrap();

        assert_eq!(before(&conn), held);
        let made: String = conn
            .query_row(
                "SELECT sql FROM sqlite_schema WHERE name = 'transfers'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(!made.contains("WITHOUT ROWID"));
        let mut indexes: Vec<String> = conn
            .prepare("SELECT name FROM sqlite_schema WHERE type = 'index' AND tbl_name = 'transfers' AND sql IS NOT NULL")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        indexes.sort();
        assert_eq!(
            indexes,
            [
                "transfers_blob",
                "transfers_chain",
                "transfers_finished",
                "transfers_open"
            ]
        );
    }

    #[test]
    fn a_transfer_is_held_by_a_key_or_a_refresh_chain_whose_scopes_only_narrow() {
        let mut conn = database();
        let tx = conn.transaction().unwrap();
        let ask: Job = serde_json::from_str(REQUEST).unwrap();
        let chain = Holder::Chain {
            id: "chain-id".into(),
            scopes: ScopeSet::parse("core.note:write offline_access"),
        };
        insert(&tx, "t", &ask, &chain, None, 1, "t0").unwrap();
        assert_eq!(by_id(&tx, "t").unwrap().unwrap().holder, chain);

        let scopes_of = |id: &str| match holder(&tx, id).unwrap() {
            Some(Holder::Chain { scopes, .. }) => scopes,
            other => panic!("not a chain: {other:?}"),
        };
        let narrow = ScopeSet::parse("core.note:read offline_access");
        narrow_holder(&tx, "t", &narrow).unwrap();
        assert!(scopes_of("t").same_literals(&narrow));
        narrow_holder(&tx, "t", &ScopeSet::parse("core.note:write offline_access")).unwrap();
        assert!(scopes_of("t").same_literals(&narrow));

        let key = Holder::Key("key-id".into());
        insert(&tx, "k", &ask, &key, None, 1, "t0").unwrap();
        narrow_holder(&tx, "k", &ScopeSet::parse("core.note:read")).unwrap();
        assert_eq!(holder(&tx, "k").unwrap(), Some(key));

        // The witness: a chain row with its scopes is taken, and one without them is refused.
        let insert_raw = |id: &str, kind: &str, scopes: Option<&str>| {
            tx.execute(
                "INSERT INTO transfers (id, holder_kind, holder_id, holder_scopes, phase, request, file_bytes, created_at, touched_at) \
                 VALUES (?1, ?2, 'h', ?3, 'queued', '{}', 0, 't', 't')",
                rusqlite::params![id, kind, scopes],
            )
        };
        assert!(insert_raw("c", "chain", Some("core.note:read")).is_ok());
        assert!(insert_raw("c2", "chain", None).is_err());
        assert!(insert_raw("k2", "key", Some("core.note:read")).is_err());
        assert!(insert_raw("g", "grant", None).is_err());
        assert!(insert_raw("t2", "token", None).is_err());
    }

    #[test]
    fn a_write_marked_in_flight_and_not_sent_is_taken_off_the_count() {
        let mut conn = database();
        row(&conn, "w", "writing", REQUEST);
        let tx = conn.transaction().unwrap();
        assert!(mark_in_flight(&tx, "w", 3, &progress(counts(0), vec![]), "t1").unwrap());
        unsent(&tx, "w", 2).unwrap();
        end(&tx, "w", CANCELED, "t2", None, None).unwrap();
        let sent: i64 = tx
            .query_row("SELECT sent FROM transfers WHERE id = 'w'", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(sent, 2);
    }

    #[test]
    fn a_cancel_asked_while_reading_or_writing_survives_a_restart() {
        let mut conn = database();
        row(&conn, "read-canceled", "reading", REQUEST);
        row(&conn, "read-plain", "reading", REQUEST);
        row(&conn, "write-canceled", "writing", REQUEST);
        row(&conn, "write-plain", "writing", REQUEST);
        let tx = conn.transaction().unwrap();
        for id in ["write-canceled", "write-plain"] {
            assert!(mark_in_flight(&tx, id, 1, &progress(counts(3), vec![]), "t1").unwrap());
        }
        ask_cancel(&tx, "read-canceled").unwrap();
        ask_cancel(&tx, "write-canceled").unwrap();

        let mut ended = recover(&tx, "later", "stopped").unwrap();
        ended.sort();
        assert_eq!(
            ended,
            [
                "read-canceled",
                "read-plain",
                "write-canceled",
                "write-plain"
            ]
        );

        let (phase, report, error) = phase_of(&tx, "read-canceled");
        assert_eq!(phase, CANCELED);
        assert!(report.unwrap().contains("Nothing was saved"));
        assert!(error.is_none());
        let (phase, report, error) = phase_of(&tx, "write-canceled");
        assert_eq!(phase, CANCELED);
        assert!(report.unwrap().contains("\"created\":3"));
        assert!(error.is_none());
        let (phase, _, error) = phase_of(&tx, "write-plain");
        assert_eq!(phase, FAILED);
        assert!(error.unwrap().contains("server_stopped"));
    }

    #[test]
    fn an_import_read_when_the_server_stopped_is_failed_and_not_read_again() {
        let mut conn = database();
        row(&conn, "reading", "reading", REQUEST);
        let tx = conn.transaction().unwrap();

        assert_eq!(recover(&tx, "later", "stopped").unwrap(), ["reading"]);

        let (phase, report, error) = phase_of(&tx, "reading");
        assert_eq!(phase, FAILED);
        assert!(error.unwrap().contains("server_stopped"));
        let report: Value = serde_json::from_str(&report.unwrap()).unwrap();
        assert_eq!(report["saved"], false);
        assert_eq!(report["complete"], false);
        assert!(report["stopped"].as_str().unwrap().contains("previewed"));
        assert_eq!(next_queued(&tx).unwrap(), None);
    }

    #[test]
    fn a_confirmed_import_still_queued_is_failed_with_nothing_saved_and_an_unread_one_stays_queued()
    {
        let mut conn = database();
        row(&conn, "confirmed", "queued", REQUEST);
        row(&conn, "unread", "queued", REQUEST);
        let tx = conn.transaction().unwrap();
        tx.execute(
            "UPDATE transfers SET confirmed = 1, records = 30 WHERE id = 'confirmed'",
            [],
        )
        .unwrap();

        assert_eq!(recover(&tx, "later", "stopped").unwrap(), ["confirmed"]);

        let (phase, report, error) = phase_of(&tx, "confirmed");
        assert_eq!(phase, FAILED);
        assert!(error.unwrap().contains("server_stopped"));
        let report: Value = serde_json::from_str(&report.unwrap()).unwrap();
        assert_eq!(report["saved"], false);
        assert_eq!(report["complete"], false);
        assert_eq!(report["not_attempted"], 30);
        assert!(report["stopped"].as_str().unwrap().contains("written"));
        assert_eq!(phase_of(&tx, "unread").0, QUEUED);
        assert_eq!(next_queued(&tx).unwrap().as_deref(), Some("unread"));
    }

    #[test]
    fn a_report_saved_before_the_last_write_is_marked_stopped_with_that_write_unsettled() {
        let saved = serde_json::json!({
            "created": 5000,
            "complete": false,
            "stopped": null,
            "unsettled": [{"row": 5001}]
        });
        let report = stopped_report(Some(saved.clone()), 9, "why");
        assert_eq!(report["stopped"], "why");
        assert_eq!(report["complete"], false);
        assert_eq!(report["created"], 5000);
        assert_eq!(report["unsettled"], saved["unsettled"]);

        let said = serde_json::json!({"stopped": "already", "complete": false});
        assert_eq!(stopped_report(Some(said.clone()), 9, "why"), said);

        let none = stopped_report(None, 9, "why");
        assert_eq!(none["stopped"], "why");
        assert_eq!(none["saved"], false);
        assert_eq!(none["not_attempted"], 9);
    }

    #[test]
    fn a_lost_write_ends_on_its_saved_report_and_stays_open_when_that_report_does_not_read() {
        let mut conn = database();
        row(&conn, "saved", "writing", REQUEST);
        row(&conn, "damaged", "writing", REQUEST);
        row(&conn, "blank", "writing", REQUEST);
        let tx = conn.transaction().unwrap();
        let in_flight = vec![(
            5000,
            Some(serde_json::json!({"unsettled": [{"row": 5001}]})),
        )];
        assert!(mark_in_flight(&tx, "saved", 2, &progress(counts(5000), in_flight), "t1").unwrap());
        damage(&tx, "damaged");
        let error = serde_json::json!({"code": "transfer_stopped", "message": "why"});

        end_lost(&tx, "saved", "later", &error, "why").unwrap();
        let (phase, report, stored) = phase_of(&tx, "saved");
        assert_eq!(phase, FAILED);
        assert!(stored.unwrap().contains("transfer_stopped"));
        let report: Value = serde_json::from_str(&report.unwrap()).unwrap();
        assert_eq!(report["created"], 5000);
        assert_eq!(report["stopped"], "why");
        assert_eq!(report["unsettled"][0]["row"], 5001);

        assert!(end_lost(&tx, "damaged", "later", &error, "why").is_err());
        let (phase, _, stored) = phase_of(&tx, "damaged");
        assert_eq!(phase, WRITING);
        assert!(stored.is_none());
        assert_eq!(left_over(&tx), 1, "what does not read is kept");

        end_lost(&tx, "blank", "later", &error, "why").unwrap();
        let (phase, report, _) = phase_of(&tx, "blank");
        assert_eq!(phase, FAILED);
        let report: Value = serde_json::from_str(&report.unwrap()).unwrap();
        assert_eq!(report["saved"], false);
    }

    #[test]
    fn a_writing_import_whose_saved_report_does_not_read_ends_without_claiming_nothing_was_saved() {
        let mut conn = database();
        row(&conn, "damaged", "writing", REQUEST);
        row(&conn, "canceled", "writing", REQUEST);
        let tx = conn.transaction().unwrap();
        tx.execute("UPDATE transfers SET records = 7", []).unwrap();
        damage(&tx, "damaged");
        assert!(mark_in_flight(&tx, "canceled", 1, &progress(counts(0), vec![]), "t1").unwrap());
        tx.execute(
            "INSERT INTO transfer_records (transfer_id, record, said) VALUES ('canceled', 4, '1e999')",
            [],
        )
        .unwrap();
        ask_cancel(&tx, "canceled").unwrap();

        let mut ended = recover(&tx, "later", "stopped").unwrap();
        ended.sort();
        assert_eq!(ended, ["canceled", "damaged"]);

        for (id, phase, said) in [
            ("damaged", FAILED, "The server stopped while"),
            ("canceled", CANCELED, "Canceled while"),
        ] {
            let (found, report, _) = phase_of(&tx, id);
            assert_eq!(found, phase);
            let report: Value = serde_json::from_str(&report.unwrap()).unwrap();
            let mut fields: Vec<&str> = report
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect();
            fields.sort_unstable();
            assert_eq!(fields, ["complete", "saved", "stopped"]);
            assert_eq!(report["saved"], true);
            assert_eq!(report["complete"], false);
            let text = report["stopped"].as_str().unwrap();
            assert!(text.starts_with(said), "{text}");
            assert!(
                text.ends_with("could not be read, so some records may be saved."),
                "{text}"
            );
        }
        let (_, _, error) = phase_of(&tx, "damaged");
        assert!(error.unwrap().contains("server_stopped"));
    }

    const EXPORT: &str = r#"{"kind":"export","format":"csv","selection":{"kind":"items","type_id":"t","filter":null},"guard_formulas":false}"#;

    #[test]
    fn an_export_that_was_reading_when_the_server_stopped_ends_with_no_file_whatever_the_cancel() {
        let mut conn = database();
        row(&conn, "plain", "reading", EXPORT);
        row(&conn, "canceled", "reading", EXPORT);
        row(&conn, "waiting", "queued", EXPORT);
        let tx = conn.transaction().unwrap();
        ask_cancel(&tx, "canceled").unwrap();

        let mut ended = recover(&tx, "later", "stopped").unwrap();
        ended.sort();
        assert_eq!(ended, ["canceled", "plain"]);

        let (phase, _, error) = phase_of(&tx, "plain");
        assert_eq!(phase, FAILED);
        assert!(error.unwrap().contains("server_stopped"));
        assert_eq!(phase_of(&tx, "canceled").0, CANCELED);
        assert_eq!(phase_of(&tx, "waiting").0, QUEUED);
    }

    #[test]
    fn an_export_is_completed_with_its_file_only_while_it_reads_and_no_cancel_was_asked() {
        let mut conn = database();
        row(&conn, "reading", "reading", EXPORT);
        row(&conn, "canceled", "reading", EXPORT);
        let tx = conn.transaction().unwrap();
        ask_cancel(&tx, "canceled").unwrap();
        let report = serde_json::json!({"complete": true});

        assert!(end_export(&tx, "reading", Some("sha256:h"), 3, &report, "t").unwrap());
        assert!(!end_export(&tx, "canceled", Some("sha256:h"), 3, &report, "t").unwrap());
        assert!(!end_export(&tx, "reading", Some("sha256:h"), 3, &report, "t").unwrap());

        let held: (String, Option<String>) = tx
            .query_row(
                "SELECT phase, blob_hash FROM transfers WHERE id = 'reading'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(held, (COMPLETED.to_string(), Some("sha256:h".to_string())));
        let none: Option<String> = tx
            .query_row(
                "SELECT blob_hash FROM transfers WHERE id = 'canceled'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(none.is_none());
    }

    #[test]
    fn the_types_an_export_read_are_kept_with_its_request_and_read_back() {
        let mut conn = database();
        row(&conn, "e", "reading", EXPORT);
        let tx = conn.transaction().unwrap();
        let stored = by_id(&tx, "e").unwrap().unwrap();
        assert!(stored.types_read.is_empty() && stored.read_through.is_empty());

        let through = BTreeMap::from([("user.b".to_string(), "conn".to_string())]);
        note_types_read(&tx, "e", &["user.a".into(), "user.b".into()], &through).unwrap();
        let held = by_id(&tx, "e").unwrap().unwrap();
        assert_eq!(held.types_read, ["user.a", "user.b"]);
        assert_eq!(held.read_through, through);
        assert!(matches!(held.job, Job::Export(_)));
    }
}
