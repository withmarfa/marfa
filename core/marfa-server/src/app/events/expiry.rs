use rusqlite::{Transaction, params};

use super::super::clock::{Unread, readable};
use super::super::instance;
use super::super::refusal::Result;
use super::fingerprint;

pub const UNREAD: Unread<'static> = Unread {
    table: "event_log",
    time: "at",
    scope: "1",
};

/// Retain an unbroken suffix from the first event that is recent or whose time does not read,
/// including every event not yet scheduled for webhooks.
pub fn expire(
    tx: &Transaction<'_>,
    before: &str,
    limit: i64,
    scheduled: Option<i64>,
) -> Result<i64> {
    let Some(scheduled) = scheduled else {
        return Ok(0);
    };
    let newest: Option<i64> = tx.query_row(
        &format!(
            "WITH head AS (SELECT id, at FROM event_log ORDER BY id LIMIT ?2) \
             SELECT MAX(id) FROM event_log \
             WHERE id <= (SELECT MAX(id) FROM head) \
             AND id <= ?3 \
             AND id < COALESCE((SELECT MIN(id) FROM head WHERE at >= ?1 OR NOT {}), \
                               (SELECT MAX(id) FROM event_log))",
            readable("at")
        ),
        params![before, limit, scheduled],
        |row| row.get(0),
    )?;
    let Some(newest) = newest else {
        return Ok(0);
    };
    match fingerprint::at(tx, &instance::secret(tx)?, newest) {
        Ok(Some(print)) => instance::note_retired_event(tx, newest, &print)?,
        Ok(None) => {}
        Err(refusal) => tracing::warn!(
            error = %refusal,
            "The newest event a clean-up took did not read, so no resume is compared with it"
        ),
    }
    let removed = tx.execute("DELETE FROM event_log WHERE id <= ?1", [newest])?;
    Ok(removed as i64)
}
