use rusqlite::{OptionalExtension, Row, Transaction, params};
use serde_json::{Value, json};

use super::store::{moment, optional_moment};
use crate::app::fingerprint::Fingerprint;
use crate::app::refusal::Result;

pub struct PurgedLink {
    pub item_id: String,
    pub link: String,
    pub purged_at: String,
    pub restored_at: Option<String>,
}

impl PurgedLink {
    pub fn json(&self) -> Value {
        json!({ "item_id": self.item_id, "link": self.link, "purged_at": self.purged_at })
    }

    pub fn listed(&self) -> Value {
        let mut listed = self.json();
        listed["restored_at"] = self.restored_at.clone().into();
        listed
    }
}

fn purged_link(row: &Row<'_>) -> rusqlite::Result<PurgedLink> {
    Ok(PurgedLink {
        item_id: row.get("item_id")?,
        link: row.get("link")?,
        purged_at: moment(row, "purged_at")?,
        restored_at: optional_moment(row, "restored_at")?,
    })
}

// The agreements go with the item's row, so this runs before the row is deleted. A link the table
// refused would leave the item unpurgeable, so `request::link` admits none.
pub fn keep(tx: &Transaction<'_>, item_id: &str, purged_by: Option<&str>, at: &str) -> Result<()> {
    tx.prepare_cached(
        "INSERT OR REPLACE INTO connector_purged_links (item_id, source, link, purged_at) \
         SELECT item_id, source, link, ?3 FROM connector_agreements \
         WHERE item_id = ?1 AND link IS NOT NULL AND source IS NOT ?2 \
         AND EXISTS (SELECT 1 FROM plugin_connectors p \
         WHERE p.source = connector_agreements.source)",
    )?
    .execute(params![item_id, purged_by, at])?;
    Ok(())
}

pub fn restore(tx: &Transaction<'_>, source: &str, held: &PurgedLink, at: &str) -> Result<bool> {
    Ok(tx
        .prepare_cached(
            "INSERT OR IGNORE INTO connector_purged_links \
             (item_id, source, link, purged_at, restored_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        )?
        .execute(params![held.item_id, source, held.link, held.purged_at, at])?
        > 0)
}

pub fn drop_item(tx: &Transaction<'_>, item_id: &str) -> Result<()> {
    tx.prepare_cached("DELETE FROM connector_purged_links WHERE item_id = ?1")?
        .execute([item_id])?;
    Ok(())
}

pub fn drop_one(tx: &Transaction<'_>, source: &str, item_id: &str) -> Result<usize> {
    Ok(tx
        .prepare_cached("DELETE FROM connector_purged_links WHERE item_id = ?1 AND source = ?2")?
        .execute(params![item_id, source])?)
}

pub fn drop_source(tx: &Transaction<'_>, source: &str) -> Result<usize> {
    Ok(tx
        .prepare_cached("DELETE FROM connector_purged_links WHERE source = ?1")?
        .execute([source])?)
}

pub fn of(tx: &Transaction<'_>, source: &str, item_id: &str) -> Result<Option<PurgedLink>> {
    Ok(tx
        .prepare_cached("SELECT * FROM connector_purged_links WHERE item_id = ?1 AND source = ?2")?
        .query_row(params![item_id, source], purged_link)
        .optional()?)
}

pub fn count(tx: &Transaction<'_>, source: &str) -> Result<i64> {
    Ok(tx
        .prepare_cached("SELECT COUNT(*) FROM connector_purged_links WHERE source = ?1")?
        .query_row([source], |row| row.get(0))?)
}

pub fn page(
    tx: &Transaction<'_>,
    source: &str,
    after: Option<(&str, &str)>,
    limit: i64,
) -> Result<Vec<PurgedLink>> {
    let (purged, item) = after.unwrap_or(("", ""));
    let mut statement = tx.prepare_cached(
        "SELECT * FROM connector_purged_links WHERE source = ?1 \
         AND (purged_at > ?2 OR (purged_at = ?2 AND item_id > ?3)) \
         ORDER BY purged_at, item_id LIMIT ?4",
    )?;
    let rows = statement.query_map(params![source, purged, item, limit], purged_link)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn bind(tx: &Transaction<'_>, source: &str, fingerprint: &mut Fingerprint) -> Result<i64> {
    let mut statement = tx.prepare_cached(
        "SELECT * FROM connector_purged_links WHERE source = ?1 ORDER BY purged_at, item_id",
    )?;
    let mut count = 0;
    for held in statement.query_map([source], purged_link)? {
        let held = held?;
        fingerprint.text(&held.item_id).text(&held.link);
        count += 1;
    }
    fingerprint.number(count);
    Ok(count)
}

pub fn every(tx: &Transaction<'_>) -> Result<Vec<(String, PurgedLink)>> {
    let mut statement =
        tx.prepare_cached("SELECT * FROM connector_purged_links ORDER BY source, item_id")?;
    let rows = statement.query_map([], |row| Ok((row.get("source")?, purged_link(row)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}
