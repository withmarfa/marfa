//! Keeps `item_addresses` true, and finds the items that hold a web page's address.

use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap, HashSet};

use marfa_rules::address;
use marfa_rules::catalog::{AddressField, Catalog as Rules};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Map, Value};
use sha2::{Digest as _, Sha256};

use super::{parsed, rows};
use crate::app::query::{Reach, Sql};
use crate::app::refusal::{Refusal, Result};

const STATES: [&str; 4] = ["active", "archived", "trashed", "revoked"];

pub(super) const REINDEX_PAGE: usize = 1_000;

const RULES_KEY: &str = "address_rules_version";

pub(super) struct Fields<'a> {
    rules: &'a Rules,
    held: HashMap<String, Vec<AddressField>>,
}

impl<'a> Fields<'a> {
    pub(super) fn new(rules: &'a Rules) -> Fields<'a> {
        Fields {
            rules,
            held: HashMap::new(),
        }
    }

    fn of(&mut self, type_id: &str) -> &[AddressField] {
        self.held
            .entry(type_id.to_string())
            .or_insert_with(|| self.rules.address_fields(type_id))
    }
}

fn digest(normalized: &str) -> Vec<u8> {
    Sha256::digest(normalized.as_bytes()).to_vec()
}

fn held<'f>(fields: &'f [AddressField], properties: &Map<String, Value>) -> Vec<(&'f str, String)> {
    let mut found = Vec::new();
    for field in fields {
        let values: Vec<&Value> = match properties.get(&field.name) {
            Some(Value::Array(values)) if field.list => values.iter().collect(),
            Some(value) if !field.list => vec![value],
            _ => continue,
        };
        for normalized in values
            .into_iter()
            .filter_map(Value::as_str)
            .filter_map(address::normalized)
        {
            found.push((field.name.as_str(), normalized));
        }
    }
    found
}

pub(super) fn refresh(
    tx: &Transaction<'_>,
    fields: &mut Fields<'_>,
    seq: i64,
    row: Option<&rows::Indexed>,
) -> Result<()> {
    tx.prepare_cached("DELETE FROM item_addresses WHERE seq = ?1")?
        .execute([seq])?;
    let Some(row) = row else {
        return Ok(());
    };
    let fields = fields.of(&row.type_id);
    if fields.is_empty() {
        return Ok(());
    }
    let properties = parsed(&row.properties)?;
    let mut insert = tx.prepare_cached(
        "INSERT OR IGNORE INTO item_addresses (digest, field, seq) VALUES (?1, ?2, ?3)",
    )?;
    for (field, normalized) in held(fields, &properties) {
        insert.execute(params![digest(&normalized), field, seq])?;
    }
    Ok(())
}

pub(super) fn queue_changed(tx: &Transaction<'_>, before: &Rules, after: &Rules) -> Result<()> {
    let named: HashSet<&str> = before
        .declared()
        .chain(after.declared())
        .map(|(type_id, _)| type_id)
        .collect();
    for type_id in named {
        if before.address_fields(type_id) == after.address_fields(type_id) {
            continue;
        }
        for state in STATES {
            tx.prepare_cached(
                "INSERT INTO item_addresses_stale (type, state, after_seq) VALUES (?1, ?2, 0) \
                 ON CONFLICT (type, state) DO UPDATE SET after_seq = 0",
            )?
            .execute([type_id, state])?;
        }
    }
    Ok(())
}

// Rows written under other rules may key an item by a form these rules no longer give it, so every item is walked again.
pub(super) fn follow_rules(tx: &Transaction<'_>) -> Result<()> {
    let current = address::RULES_VERSION.to_string();
    let held: Option<String> = tx
        .query_row(
            "SELECT value FROM instance WHERE key = ?1",
            [RULES_KEY],
            |row| row.get(0),
        )
        .optional()?;
    if held.as_deref() == Some(current.as_str()) {
        return Ok(());
    }
    tx.execute(
        "INSERT INTO item_addresses_stale (type, state, after_seq) \
         SELECT DISTINCT type, state, 0 FROM items WHERE true \
         ON CONFLICT (type, state) DO UPDATE SET after_seq = 0",
        [],
    )?;
    tx.execute(
        "INSERT INTO instance (key, value) VALUES (?1, ?2) \
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        params![RULES_KEY, current],
    )?;
    Ok(())
}

fn stale(tx: &Transaction<'_>) -> Result<Vec<(String, String, i64)>> {
    let mut statement =
        tx.prepare_cached("SELECT type, state, after_seq FROM item_addresses_stale")?;
    let queued = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
    Ok(queued.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn reindex_page(tx: &Transaction<'_>, rules: &Rules, budget: usize) -> Result<bool> {
    let mut fields = Fields::new(rules);
    let mut left = budget;
    while left > 0 {
        let queued: Option<(String, String, i64)> = tx
            .prepare_cached("SELECT type, state, after_seq FROM item_addresses_stale LIMIT 1")?
            .query_row([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .optional()?;
        let Some((type_id, state, after)) = queued else {
            return Ok(false);
        };
        let page = rows::seqs_of(tx, &type_id, &state, after, left)?;
        for seq in &page {
            refresh(tx, &mut fields, *seq, rows::indexed(tx, *seq)?.as_ref())?;
        }
        if page.len() < left {
            tx.prepare_cached("DELETE FROM item_addresses_stale WHERE type = ?1 AND state = ?2")?
                .execute([&type_id, &state])?;
        } else if let Some(last) = page.last() {
            tx.prepare_cached(
                "UPDATE item_addresses_stale SET after_seq = ?3 WHERE type = ?1 AND state = ?2",
            )?
            .execute(params![type_id, state, last])?;
        }
        left -= page.len();
    }
    queued(tx)
}

pub fn queued(tx: &Transaction<'_>) -> Result<bool> {
    Ok(tx
        .prepare_cached("SELECT EXISTS (SELECT 1 FROM item_addresses_stale)")?
        .query_row([], |row| row.get(0))?)
}

pub(super) struct Wanted<'a> {
    pub states: &'a [String],
    pub fields: Option<&'a [String]>,
}

impl Wanted<'_> {
    fn takes(&self, field: &str) -> bool {
        self.fields
            .is_none_or(|fields| fields.iter().any(|named| named == field))
    }
}

pub(super) struct Found {
    pub seq: i64,
    pub id: String,
    pub type_id: String,
    pub state: String,
    pub fields: BTreeSet<String>,
}

pub(super) fn lookup(
    tx: &Transaction<'_>,
    rules: &Rules,
    reach: &Reach,
    wanted: &Wanted<'_>,
    normalized: &[String],
    cap: usize,
) -> Result<HashMap<String, (Vec<Found>, bool)>> {
    let queued = stale(tx)?;
    let exact = queued.is_empty();
    let walked: HashMap<(&str, &str), i64> = queued
        .iter()
        .map(|(type_id, state, after)| ((type_id.as_str(), state.as_str()), *after))
        .collect();
    let sql = indexed_sql(reach, wanted, exact.then_some(cap + 1));
    let mut statement = tx.prepare(&sql.text)?;
    for (at, value) in sql.values.iter().enumerate() {
        statement.raw_bind_parameter(at + 2, value)?;
    }
    let mut fields = Fields::new(rules);
    let mut matched: HashMap<String, HashMap<i64, Found>> = HashMap::new();
    for wanted_address in normalized {
        statement.raw_bind_parameter(1, digest(wanted_address))?;
        let mut rows = statement.raw_query();
        let mut found = HashMap::new();
        while let Some(row) = rows.next()? {
            let named: String = row.get(4)?;
            let held = Found {
                seq: row.get(0)?,
                id: row.get(1)?,
                type_id: row.get(2)?,
                state: row.get(3)?,
                fields: serde_json::from_str(&named)
                    .map_err(|_| Refusal::internal("an address lookup's fields do not read"))?,
            };
            // `unwalked` reads these items under the current rules instead.
            let pending = walked.get(&(held.type_id.as_str(), held.state.as_str()));
            if pending.is_some_and(|after| held.seq > *after) {
                continue;
            }
            found.insert(held.seq, held);
        }
        matched.insert(wanted_address.clone(), found);
    }
    if !exact {
        unwalked(tx, &mut fields, reach, wanted, &queued, &mut matched)?;
    }
    Ok(matched
        .into_iter()
        .map(|(normalized, found)| {
            let mut found: Vec<Found> = found.into_values().collect();
            found.sort_by(|one, other| one.id.cmp(&other.id));
            let more = found.len() > cap;
            found.truncate(cap);
            (normalized, (found, more))
        })
        .collect())
}

// CROSS JOIN keeps SQLite seeking the digest, not walking `items`.
fn indexed_sql(reach: &Reach, wanted: &Wanted<'_>, limit: Option<usize>) -> Sql {
    let mut sql = Sql::new(
        "SELECT a.seq, i.id, i.type, i.state, json_group_array(a.field) \
         FROM item_addresses a CROSS JOIN items i ON i.seq = a.seq WHERE a.digest = ?1",
    );
    if let Some(fields) = wanted.fields {
        sql.push(" AND a.field IN (");
        sql.list(fields);
        sql.push(")");
    }
    sql.push(" AND i.state IN (");
    sql.list(wanted.states);
    sql.push(") AND ");
    reach.clause(&mut sql, "i", true);
    sql.push(" GROUP BY a.seq ORDER BY i.id");
    if let Some(limit) = limit {
        sql.push(" LIMIT ");
        sql.bind(i64::try_from(limit).unwrap_or(i64::MAX));
    }
    sql
}

// The rows a reindex has not walked yet may lack a field that became `url`, so they are read here.
fn unwalked(
    tx: &Transaction<'_>,
    fields: &mut Fields<'_>,
    reach: &Reach,
    wanted: &Wanted<'_>,
    queued: &[(String, String, i64)],
    matched: &mut HashMap<String, HashMap<i64, Found>>,
) -> Result<()> {
    for (type_id, state, after) in queued {
        if !wanted.states.contains(state) {
            continue;
        }
        let read: Vec<AddressField> = fields
            .of(type_id)
            .iter()
            .filter(|field| wanted.takes(&field.name))
            .cloned()
            .collect();
        if read.is_empty() {
            continue;
        }
        let mut sql = Sql::new(
            "SELECT i.seq, i.id, json(i.properties) FROM items i \
             WHERE i.type = ?1 AND i.state = ?2 AND i.seq > ?3 AND ",
        );
        reach.clause(&mut sql, "i", true);
        let mut statement = tx.prepare(&sql.text)?;
        statement.raw_bind_parameter(1, type_id)?;
        statement.raw_bind_parameter(2, state)?;
        statement.raw_bind_parameter(3, after)?;
        for (at, value) in sql.values.iter().enumerate() {
            statement.raw_bind_parameter(at + 4, value)?;
        }
        let mut rows = statement.raw_query();
        while let Some(row) = rows.next()? {
            let seq: i64 = row.get(0)?;
            let properties = parsed(&row.get::<_, String>(2)?)?;
            for (field, normalized) in held(&read, &properties) {
                let Some(found) = matched.get_mut(&normalized) else {
                    continue;
                };
                let entry = match found.entry(seq) {
                    Entry::Occupied(entry) => entry.into_mut(),
                    Entry::Vacant(entry) => entry.insert(Found {
                        seq,
                        id: row.get(1)?,
                        type_id: type_id.clone(),
                        state: state.clone(),
                        fields: BTreeSet::new(),
                    }),
                };
                entry.fields.insert(field.to_string());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::*;

    fn plan(tx: &Transaction<'_>, sql: &Sql) -> String {
        let mut statement = tx
            .prepare(&format!("EXPLAIN QUERY PLAN {}", sql.text))
            .unwrap();
        statement
            .raw_bind_parameter(1, digest("https://example.com/"))
            .unwrap();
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
    fn a_lookup_seeks_the_digest_and_reads_items_by_seq() {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&conn).unwrap();
        let tx = conn.transaction().unwrap();
        let states = ["active".to_string(), "archived".to_string()];
        let url = ["url".to_string()];
        for fields in [None, Some(&url[..])] {
            for reach in [
                Reach::testing(&["core.bookmark", "core.note"], &[], &[]),
                Reach::testing(&[], &["core.bookmark"], &["one-source"]),
                Reach::testing_own(&["core.bookmark"], "connector"),
            ] {
                let wanted = Wanted {
                    states: &states,
                    fields,
                };
                let plan = plan(&tx, &indexed_sql(&reach, &wanted, Some(21)));
                assert!(
                    plan.contains("SEARCH a USING PRIMARY KEY (digest=?"),
                    "{plan}"
                );
                assert!(
                    plan.contains("SEARCH i USING INTEGER PRIMARY KEY"),
                    "{plan}"
                );
                assert!(!plan.contains("SCAN i"), "{plan}");
            }
        }
    }
}
