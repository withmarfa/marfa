use rusqlite::{Connection, OptionalExtension, Transaction, params};

use super::App;
use super::events::fingerprint::well_formed;
use super::query::{SECRET_KEY, Secret};
use super::refusal::{Refusal, Result};
use crate::db::{Db, Write};

const ID: &str = "id";
const NAME: &str = "name";
const CLAIMED_AT: &str = "claimed_at";
const REACH_COUNTER: &str = "reach_counter";
const OWNER_ID: &str = "owner_id";
const HEALTH_PROBE: &str = "health_probe";
const RETIRED_EVENT: &str = "retired_event";
const VACUUM_OWED: &str = "vacuum_owed";
pub const DEFAULT_NAME: &str = "Marfa";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

fn get(tx: &Connection, key: &str) -> Result<Option<String>> {
    Ok(tx
        .query_row("SELECT value FROM instance WHERE key = ?1", [key], |row| {
            row.get(0)
        })
        .optional()?)
}

fn insert(tx: &Transaction<'_>, key: &str, value: &str) -> Result<bool> {
    let added = tx.execute(
        "INSERT INTO instance (key, value) VALUES (?1, ?2) ON CONFLICT (key) DO NOTHING",
        params![key, value],
    )?;
    Ok(added > 0)
}

fn put(tx: &Transaction<'_>, key: &str, value: &str) -> Result<()> {
    tx.execute(
        "INSERT INTO instance (key, value) VALUES (?1, ?2) \
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

pub async fn identity(db: &Db) -> Result<String> {
    if let Some(id) = db.read(|tx| get(tx, ID)).await? {
        return Ok(id);
    }
    db.write(Write::own(), |tx| {
        insert(tx, ID, &uuid::Uuid::now_v7().to_string())?;
        get(tx, ID)?.ok_or_else(|| Refusal::internal("the instance id was not kept"))
    })
    .await
}

pub async fn cursor_secret(db: &Db) -> Result<Secret> {
    let held = db.read(|tx| get(tx, SECRET_KEY)).await?;
    let text = match held {
        Some(text) => text,
        None => {
            let mut bytes = [0u8; 32];
            getrandom::fill(&mut bytes)
                .map_err(|_| Refusal::internal("no randomness was available"))?;
            let made = hex::encode(bytes);
            db.write(Write::own(), move |tx| {
                insert(tx, SECRET_KEY, &made)?;
                get(tx, SECRET_KEY)?
                    .ok_or_else(|| Refusal::internal("the cursor secret was not kept"))
            })
            .await?
        }
    };
    Ok(Secret(text.into_bytes()))
}

pub fn secret(tx: &Connection) -> Result<Secret> {
    get(tx, SECRET_KEY)?
        .map(|text| Secret(text.into_bytes()))
        .ok_or_else(|| Refusal::internal("the cursor secret was not kept"))
}

pub fn reach_counter(tx: &Transaction<'_>) -> Result<i64> {
    match get(tx, REACH_COUNTER)? {
        None => Ok(0),
        Some(text) => text
            .parse()
            .map_err(|_| Refusal::internal("the reach counter does not read")),
    }
}

/// Raised inside the write that changes the reach, so a refused write leaves it as it was.
pub fn raise_reach(tx: &Transaction<'_>) -> Result<()> {
    tx.execute(
        "INSERT INTO instance (key, value) VALUES (?1, '1') \
         ON CONFLICT (key) DO UPDATE SET value = CAST(CAST(value AS INTEGER) + 1 AS TEXT)",
        [REACH_COUNTER],
    )?;
    Ok(())
}

pub fn type_moves(tx: &Transaction<'_>) -> Result<Vec<(String, String, i64)>> {
    let mut statement = tx.prepare_cached("SELECT from_type, to_type, moves FROM type_moves")?;
    let found = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
    Ok(found.collect::<rusqlite::Result<_>>()?)
}

pub fn count_type_move(tx: &Transaction<'_>, from: &str, to: &str) -> Result<()> {
    tx.prepare_cached(
        "INSERT INTO type_moves (from_type, to_type, moves) VALUES (?1, ?2, 1) \
         ON CONFLICT (from_type, to_type) DO UPDATE SET moves = moves + 1",
    )?
    .execute([from, to])?;
    Ok(())
}

/// Kept here because no backup trigger watches this table.
pub fn note_health_probe(tx: &Transaction<'_>, stamp: &str) -> Result<()> {
    put(tx, HEALTH_PROBE, stamp)
}

pub fn retired_event(tx: &Connection) -> Option<(i64, String)> {
    let stored = get(tx, RETIRED_EVENT).transpose()?.ok();
    let read = stored.as_deref().and_then(|stored| {
        let (id, print) = stored.split_once(' ')?;
        Some((id.parse().ok()?, well_formed(print).then(|| print.into())?))
    });
    if read.is_none() {
        tracing::warn!("The record of the newest event retention took does not read");
    }
    read
}

pub fn note_retired_event(tx: &Transaction<'_>, id: i64, print: &str) -> Result<()> {
    put(tx, RETIRED_EVENT, &format!("{id} {print}"))
}

pub fn owe_vacuum(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO instance (key, value) VALUES (?1, '1') ON CONFLICT (key) DO NOTHING",
        [VACUUM_OWED],
    )
    .map(drop)
}

pub fn vacuum_owed(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM instance WHERE key = ?1)",
        [VACUUM_OWED],
        |row| row.get(0),
    )
}

pub fn vacuumed(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM instance WHERE key = ?1", [VACUUM_OWED])
        .map(drop)
}

pub async fn name(app: &App) -> Result<String> {
    let name = app.db.read(|tx| get(tx, NAME)).await?;
    Ok(name.unwrap_or_else(|| DEFAULT_NAME.to_string()))
}

pub fn stored_name(tx: &Transaction<'_>) -> Result<Option<String>> {
    get(tx, NAME)
}

pub fn set_name(tx: &Transaction<'_>, name: Option<&str>) -> Result<()> {
    match name {
        Some(name) => put(tx, NAME, name),
        None => {
            tx.execute("DELETE FROM instance WHERE key = ?1", [NAME])?;
            Ok(())
        }
    }
}

pub fn is_claimed(tx: &Transaction<'_>) -> Result<bool> {
    Ok(get(tx, CLAIMED_AT)?.is_some())
}

pub fn owner_id(tx: &Transaction<'_>) -> Result<Option<String>> {
    get(tx, OWNER_ID)
}

/// Marks the instance as claimed by `owner_id`, once. The mark outlasts the
/// owner's own rows, so losing them never reopens a claim.
pub fn mark_claimed(tx: &Transaction<'_>, at: &str, owner_id: &str) -> Result<bool> {
    if !insert(tx, CLAIMED_AT, at)? {
        return Ok(false);
    }
    insert(tx, OWNER_ID, owner_id)
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::*;

    fn changes(db: &Connection) -> i64 {
        db.query_row(
            "SELECT coalesce((SELECT changes FROM backup_state), 0)",
            [],
            |row| row.get(0),
        )
        .unwrap()
    }

    #[test]
    fn a_health_probe_write_is_no_change_to_back_up() {
        let mut db = Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&db).unwrap();
        let tx = db.transaction().unwrap();
        tx.execute("INSERT INTO settings (key, value) VALUES ('a', 'b')", [])
            .unwrap();
        assert_eq!(changes(&tx), 1, "a settings write counts as a change");
        for stamp in ["2026-01-01T00:00:00.000Z", "2026-01-01T00:00:10.000Z"] {
            note_health_probe(&tx, stamp).unwrap();
        }
        assert_eq!(changes(&tx), 1);
        assert_eq!(
            get(&tx, HEALTH_PROBE).unwrap().as_deref(),
            Some("2026-01-01T00:00:10.000Z")
        );
    }
}
