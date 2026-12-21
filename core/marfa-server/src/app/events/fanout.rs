use rusqlite::{Row, Transaction, params};

use super::fingerprint::{self, COLUMNS};
use super::frame::Head;
use crate::app::query::Secret;
use crate::app::refusal::Result;

pub struct Logged<'a, 'r> {
    pub id: i64,
    pub event_type: String,
    pub type_id: String,
    pub source: String,
    pub fanout: bool,
    row: &'a Row<'r>,
}

impl Logged<'_, '_> {
    pub fn head(&self) -> Head<'_> {
        Head {
            id: self.id,
            event_type: &self.event_type,
            type_id: &self.type_id,
            source: &self.source,
        }
    }

    pub fn payload(&self) -> Result<String> {
        Ok(self.row.get(4)?)
    }

    pub fn fingerprint(&self, secret: &Secret) -> Result<String> {
        fingerprint::stored(&fingerprint::scope(secret)?, self.row)
    }
}

pub fn newest(tx: &Transaction<'_>) -> Result<i64> {
    Ok(
        tx.query_row("SELECT COALESCE(MAX(id), 0) FROM event_log", [], |row| {
            row.get(0)
        })?,
    )
}

pub fn held_between(tx: &Transaction<'_>, after: i64, through: i64) -> Result<i64> {
    Ok(tx.query_row(
        "SELECT COUNT(*) FROM event_log WHERE id > ?1 AND id <= ?2",
        params![after, through],
        |row| row.get(0),
    )?)
}

pub fn walk(
    tx: &Transaction<'_>,
    after: i64,
    limit: usize,
    mut each: impl FnMut(&Logged<'_, '_>) -> Result<bool>,
) -> Result<()> {
    let mut statement = tx.prepare_cached(&format!(
        "SELECT {COLUMNS}, fanout FROM event_log WHERE id > ?1 ORDER BY id LIMIT ?2"
    ))?;
    let mut rows = statement.query(params![after, limit as i64])?;
    while let Some(row) = rows.next()? {
        let logged = Logged {
            id: row.get(0)?,
            event_type: row.get(1)?,
            type_id: row.get(2)?,
            source: row.get(3)?,
            fanout: row.get(7)?,
            row,
        };
        if !each(&logged)? {
            break;
        }
    }
    Ok(())
}
