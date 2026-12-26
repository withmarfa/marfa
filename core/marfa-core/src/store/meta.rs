use super::time::iso_at;
use crate::error::CoreError;
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::HashSet;

pub const META_SERVER_ORIGIN: &str = "server_origin";

pub const META_SLICE_TYPES: &str = "slice_types";

pub const META_SLICE_TIER: &str = "slice_tier";

pub const META_SLICE_EDGE_TYPES: &str = "slice_edge_types";

pub const META_SLICE_QUERY: &str = "slice_query";

pub const META_EVENT_CURSOR: &str = "event_cursor";

const META_CURSOR_FINGERPRINT: &str = "event_cursor_fingerprint";

/// Moves the cursor with the event fingerprint of the event at it; `None` where the server gave none.
pub(crate) fn set_cursor(
    conn: &Connection,
    cursor: &str,
    fingerprint: Option<&str>,
) -> Result<(), CoreError> {
    meta_set(conn, META_EVENT_CURSOR, cursor)?;
    match fingerprint.filter(|print| valid_event_fingerprint(print)) {
        Some(print) => meta_set(conn, META_CURSOR_FINGERPRINT, print),
        None => meta_delete(conn, META_CURSOR_FINGERPRINT),
    }
}

pub(crate) fn forget_cursor(conn: &Connection) -> Result<(), CoreError> {
    meta_delete(conn, META_EVENT_CURSOR)?;
    meta_delete(conn, META_CURSOR_FINGERPRINT)
}

pub(crate) fn cursor_fingerprint(conn: &Connection) -> Result<Option<String>, CoreError> {
    meta_get(conn, META_CURSOR_FINGERPRINT)
}

const META_LOG_POSITION: &str = "log_position";

/// The last event a copy took before an expiry dropped its cursor, kept for the next hydration to read the log from (`device/hydrate-log-checked`).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct LogPosition {
    pub(crate) instance: String,
    pub(crate) cursor: String,
    pub(crate) fingerprint: Option<String>,
    pub(crate) anchor: Option<(u64, String)>,
    /// The last event the log read after the expiry took, which the next read starts from and compares.
    pub(crate) progress: Option<LogProgress>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct LogProgress {
    pub(crate) cursor: String,
    pub(crate) fingerprint: Option<String>,
    pub(crate) print: String,
    /// The log holds an event before it that this release could not read.
    #[serde(default)]
    pub(crate) unread: bool,
}

impl LogProgress {
    pub(crate) fn at(cursor: String, kind: &str, payload: &crate::wire::EventPayload) -> Self {
        let fingerprint = payload.event_fingerprint.clone();
        LogProgress {
            cursor,
            fingerprint: fingerprint.filter(|print| valid_event_fingerprint(print)),
            print: super::restored::event_print(kind, payload),
            unread: false,
        }
    }

    /// As for [`LogPosition::reading`].
    pub(crate) fn reading(&self) -> (String, Option<String>, Option<(u64, String)>) {
        (
            self.cursor.clone(),
            self.fingerprint.clone(),
            crate::reach::cursor(&self.cursor).map(|at| (at, self.print.clone())),
        )
    }
}

impl LogPosition {
    /// Whether the log can be read on from here. A cursor before any event has nothing to compare, but the log since it can still show receipts.
    pub(crate) fn reads_on(&self) -> bool {
        self.fingerprint.is_some()
            || self.anchor.is_some()
            || crate::reach::cursor(&self.cursor) == Some(0)
    }

    /// The cursor a read of the log starts from, with the fingerprint and anchor it compares.
    pub(crate) fn reading(&self) -> (String, Option<String>, Option<(u64, String)>) {
        match &self.progress {
            Some(progress) => progress.reading(),
            None => (
                self.cursor.clone(),
                self.fingerprint.clone(),
                self.anchor.clone(),
            ),
        }
    }
}

/// Where the copy stands in the log: at the cursor it holds, or the one it owes a refill from.
pub(crate) fn place_in_log(conn: &Connection) -> Result<Option<LogPosition>, CoreError> {
    let instance = meta_get(conn, META_INSTANCE_ID)?.filter(|instance| !instance.is_empty());
    let held = match meta_get(conn, META_EVENT_CURSOR)? {
        Some(cursor) => Some((cursor, cursor_fingerprint(conn)?)),
        None => super::refill(conn)?.map(|refill| (refill.cursor, refill.fingerprint)),
    };
    let (Some(instance), Some((cursor, fingerprint))) = (instance, held) else {
        return Ok(None);
    };
    Ok(Some(LogPosition {
        instance,
        cursor,
        fingerprint,
        anchor: super::restored::anchor(conn)?,
        progress: None,
    }))
}

/// Keeps the cursor about to be dropped; a copy with none keeps the position an earlier expiry kept.
pub(crate) fn keep_log_position(conn: &Connection) -> Result<(), CoreError> {
    match place_in_log(conn)? {
        Some(place) if !place.reads_on() => forget_log_position(conn),
        Some(place) => meta_set(conn, META_LOG_POSITION, &serde_json::to_string(&place)?),
        None => Ok(()),
    }
}

pub(crate) fn log_position(conn: &Connection) -> Result<Option<LogPosition>, CoreError> {
    Ok(meta_get(conn, META_LOG_POSITION)?.and_then(|held| serde_json::from_str(&held).ok()))
}

/// Records the last event a log read took, with the receipts it marked seen in the same transaction.
pub(crate) fn log_progressed(conn: &Connection, progress: LogProgress) -> Result<(), CoreError> {
    let Some(mut position) = log_position(conn)? else {
        return Ok(());
    };
    position.progress = Some(progress);
    meta_set(conn, META_LOG_POSITION, &serde_json::to_string(&position)?)
}

pub(crate) fn forget_log_position(conn: &Connection) -> Result<(), CoreError> {
    meta_delete(conn, META_LOG_POSITION)
}

fn valid_event_fingerprint(print: &str) -> bool {
    print.len() == 32
        && print
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub const META_INSTANCE_ID: &str = "instance_id";

pub const META_WRITER_ORIGIN: &str = "writer_origin";

pub const META_ANOTHER_INSTANCE: &str = "another_instance_answered";

/// Set while the item the server last answered this store with carried a `null` fingerprint (`versions/fingerprint-disclosure`).
const META_FINGERPRINTS_WITHHELD: &str = "fingerprints_withheld";

pub fn fingerprints_withheld(conn: &Connection) -> Result<bool, CoreError> {
    Ok(meta_get(conn, META_FINGERPRINTS_WITHHELD)?.is_some())
}

pub(crate) fn note_fingerprint_answered(conn: &Connection, given: bool) -> Result<(), CoreError> {
    if fingerprints_withheld(conn)? == !given {
        return Ok(());
    }
    if given {
        meta_delete(conn, META_FINGERPRINTS_WITHHELD)
    } else {
        meta_set(conn, META_FINGERPRINTS_WITHHELD, "1")
    }
}

pub fn another_instance_answered(conn: &Connection) -> Result<bool, CoreError> {
    Ok(meta_get(conn, META_ANOTHER_INSTANCE)?.is_some())
}

const META_REQUEST_LIMIT: &str = "request_limit";
const META_TYPES_STAMP: &str = "types_stamp";

const META_LIMIT_HOLDS: &str = "limit_holds";

const LIMIT_REFUSED: &str = "refused";

const LIMIT_HELD: &str = "held";

pub const META_HYDRATE_STATE: &str = "hydrate_state";

pub const META_ITEMS_EXPECTED: &str = "items_expected";

pub const META_ITEMS_LISTED: &str = "items_listed";

pub const META_HYDRATE_RESUME: &str = "hydrate_resume";

/// Set where an upgrade left the pages already read without a field, so the hydration they belong to cannot resume.
pub const META_HYDRATE_FROM_START: &str = "hydrate_from_start";

pub const META_REFILL: &str = "refill";

/// Absent until a catalog is first held, which is how a copy that has never held one is told from an instance with no types.
pub const META_CATALOG_VERSION: &str = "catalog_version";

pub const META_LOCAL_CATALOG: &str = "local_catalog";

pub const META_DRAIN_OWED: &str = "drain_owed";

/// Moved by the triggers in `schema.sql` when the copy changes, so a reader can detect changes made by its own connection. Removing an answered queue row does not move it: that row is no longer laid over the copy.
pub const META_COPY_REVISION: &str = "copy_revision";

pub const META_STORE_ID: &str = "store_id";

/// The highest `seq` the store has given a queued write, kept by the trigger `queue_seq_given` in `schema.sql`.
pub const META_QUEUE_SEQ: &str = "queue_seq";

pub const META_RELEASE: &str = "release";

pub const RELEASE: &str = env!("CARGO_PKG_VERSION");

pub const DEVELOPMENT_RELEASE: &str = "0.0.0";

/// Whether `text` is three numbers joined by dots, as `scripts/release/stamp-version.sh` stamps a release.
pub fn is_release(text: &str) -> bool {
    let mut parts = text.split('.');
    let number = |part: Option<&str>| {
        part.is_some_and(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
    };
    number(parts.next()) && number(parts.next()) && number(parts.next()) && parts.next().is_none()
}

pub const META_EDGE_CHANGES_FLOOR: &str = "edge_changes_floor";

pub const META_SYNCED_AT: &str = "synced_at";

pub const META_READ_ONLY_READ: &str = "read_only_read_at";

pub const EDGE_CHANGES_KEPT: usize = 10_000;

pub fn meta_get(conn: &Connection, key: &str) -> Result<Option<String>, CoreError> {
    Ok(conn
        .prepare_cached("SELECT value FROM meta WHERE key = ?1")?
        .query_row([key], |row| row.get(0))
        .optional()?)
}

pub fn meta_set(conn: &Connection, key: &str, value: &str) -> Result<(), CoreError> {
    conn.prepare_cached(
        "INSERT INTO meta (key, value) VALUES (?1, ?2)
         ON CONFLICT (key) DO UPDATE SET value = excluded.value",
    )?
    .execute(params![key, value])?;
    Ok(())
}

pub fn drain_owed(conn: &Connection) -> Result<bool, CoreError> {
    Ok(meta_get(conn, META_DRAIN_OWED)?.is_some())
}

pub fn set_drain_owed(conn: &Connection, owed: bool) -> Result<(), CoreError> {
    match (owed, drain_owed(conn)?) {
        (true, false) => meta_set(conn, META_DRAIN_OWED, "1"),
        (false, true) => meta_delete(conn, META_DRAIN_OWED),
        _ => Ok(()),
    }
}

/// SQLite sorts UTF-8 text bytewise and blobs after all text.
pub(crate) fn prefix_end(prefix: &str) -> rusqlite::types::Value {
    let mut end = prefix.to_string();
    while let Some(last) = end.pop() {
        if let Some(next) = (u32::from(last) + 1..=u32::from(char::MAX)).find_map(char::from_u32) {
            end.push(next);
            return end.into();
        }
    }
    rusqlite::types::Value::Blob(Vec::new())
}

pub fn meta_keys(conn: &Connection, prefix: &str) -> Result<Vec<String>, CoreError> {
    let mut keys =
        conn.prepare_cached("SELECT key FROM meta WHERE key >= ?1 AND key < ?2 ORDER BY key")?;
    let found = keys
        .query_map(params![prefix, prefix_end(prefix)], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    Ok(found)
}

pub fn meta_under(conn: &Connection, prefix: &str) -> Result<Vec<(String, String)>, CoreError> {
    let mut rows = conn.prepare_cached(
        "SELECT substr(key, length(?1) + 1), value FROM meta
          WHERE key >= ?1 AND key < ?2 ORDER BY key",
    )?;
    let found = rows
        .query_map(params![prefix, prefix_end(prefix)], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?
        .collect::<Result<_, _>>()?;
    Ok(found)
}

pub fn meta_delete_under(conn: &Connection, prefix: &str) -> Result<(), CoreError> {
    conn.prepare_cached("DELETE FROM meta WHERE key >= ?1 AND key < ?2")?
        .execute(params![prefix, prefix_end(prefix)])?;
    Ok(())
}

/// A value no other state of the types has held: triggers on `types` set it in the transaction that changes them.
pub fn types_stamp(conn: &Connection) -> Result<Option<String>, CoreError> {
    meta_get(conn, META_TYPES_STAMP)
}

/// What the root last said this server takes in one request. Fresh in a drain once it has confirmed the instance, which reads the root.
pub fn request_limit(conn: &Connection) -> Result<Option<usize>, CoreError> {
    Ok(meta_get(conn, META_REQUEST_LIMIT)?.and_then(|limit| limit.parse().ok()))
}

pub(crate) fn note_request_limit(conn: &Connection, limit: Option<usize>) -> Result<(), CoreError> {
    if limit_refused(conn)? {
        meta_delete(conn, META_LIMIT_HOLDS)?;
    }
    if request_limit(conn)? == limit {
        return Ok(());
    }
    match limit {
        Some(limit) => meta_set(conn, META_REQUEST_LIMIT, &limit.to_string()),
        None => meta_delete(conn, META_REQUEST_LIMIT),
    }
}

/// A folder's hold outranks a refusal: its scan reads the root anyway.
pub(crate) fn note_limit_refused(conn: &Connection) -> Result<(), CoreError> {
    if meta_get(conn, META_LIMIT_HOLDS)?.is_none() {
        meta_set(conn, META_LIMIT_HOLDS, LIMIT_REFUSED)?;
    }
    Ok(())
}

pub(crate) fn limit_refused(conn: &Connection) -> Result<bool, CoreError> {
    Ok(meta_get(conn, META_LIMIT_HOLDS)?.as_deref() == Some(LIMIT_REFUSED))
}

pub(crate) fn limit_marked(conn: &Connection) -> Result<bool, CoreError> {
    Ok(meta_get(conn, META_LIMIT_HOLDS)?.is_some())
}

pub(crate) fn note_limit_held(conn: &Connection, held: bool) -> Result<(), CoreError> {
    let now = meta_get(conn, META_LIMIT_HOLDS)?;
    if held && now.as_deref() != Some(LIMIT_HELD) {
        meta_set(conn, META_LIMIT_HOLDS, LIMIT_HELD)?;
    } else if !held && now.as_deref() == Some(LIMIT_HELD) {
        meta_delete(conn, META_LIMIT_HOLDS)?;
    }
    Ok(())
}

pub fn meta_delete(conn: &Connection, key: &str) -> Result<(), CoreError> {
    conn.prepare_cached("DELETE FROM meta WHERE key = ?1")?
        .execute([key])?;
    Ok(())
}

/// Zero for a store whose copy has never changed.
pub fn copy_revision(conn: &Connection) -> Result<u64, CoreError> {
    match meta_get(conn, META_COPY_REVISION)? {
        Some(value) => value
            .parse()
            .map_err(|_| CoreError::Store(format!("the copy's revision {value:?} is no number"))),
        None => Ok(0),
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum Changes {
    Items,
    Edges,
}

impl Changes {
    fn table(self) -> (&'static str, &'static str) {
        match self {
            Changes::Items => ("copy_changes", "item_id"),
            Changes::Edges => ("edge_changes", "edge_id"),
        }
    }
}

pub(crate) fn last_change(conn: &Connection, of: Changes) -> Result<i64, CoreError> {
    let (table, _) = of.table();
    Ok(conn
        .prepare_cached(&format!("SELECT coalesce(max(seq), 0) FROM {table}"))?
        .query_row([], |row| row.get(0))?)
}

pub(crate) fn changed_since(
    conn: &Connection,
    of: Changes,
    since: i64,
    most: usize,
) -> Result<Option<HashSet<String>>, CoreError> {
    let (table, column) = of.table();
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {column} FROM {table} WHERE seq > ?1 LIMIT ?2"
    ))?;
    let ids = statement
        .query_map(
            params![since, i64::try_from(most).unwrap_or(i64::MAX - 1) + 1],
            |row| row.get::<_, String>(0),
        )?
        .collect::<rusqlite::Result<HashSet<String>>>()?;
    Ok((ids.len() <= most && !ids.contains("")).then_some(ids))
}

pub(crate) fn last_table_change(conn: &Connection) -> Result<i64, CoreError> {
    Ok(conn
        .prepare_cached("SELECT coalesce(max(seq), 0) FROM table_changes")?
        .query_row([], |row| row.get(0))?)
}

pub(crate) fn tables_changed_since(
    conn: &Connection,
    since: i64,
    most: usize,
) -> Result<Option<Vec<(String, String)>>, CoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT item_id, name FROM table_changes WHERE seq > ?1 ORDER BY item_id, name LIMIT ?2",
    )?;
    let tables = statement
        .query_map(
            params![since, i64::try_from(most).unwrap_or(i64::MAX - 1) + 1],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok((tables.len() <= most).then_some(tables))
}

pub(crate) fn edge_changes_floor(conn: &Connection) -> Result<i64, CoreError> {
    match meta_get(conn, META_EDGE_CHANGES_FLOOR)? {
        Some(value) => value.parse().map_err(|_| {
            CoreError::Store(format!("the edge changes' floor {value:?} is no number"))
        }),
        None => Ok(0),
    }
}

/// Prunes only past twice `keep`, so it runs about once in `keep` removals: each run reads every held edge's row. The latest row always stays, since the triggers number the next change from it. Only the writer calls this: it writes, and a reading handle never does.
pub(crate) fn prune_edge_changes(conn: &Connection, keep: usize) -> Result<(), CoreError> {
    let keep = i64::try_from(keep.max(1)).unwrap_or(i64::MAX / 2);
    let removed = |conn: &Connection| -> rusqlite::Result<i64> {
        conn.query_row(
            "SELECT (SELECT count(*) FROM edge_changes) - (SELECT count(*) FROM edges)",
            [],
            |row| row.get(0),
        )
    };
    if removed(conn)? <= keep * 2 {
        return Ok(());
    }
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    if removed(&tx)? <= keep * 2 {
        return Ok(());
    }
    let Some(oldest_kept) = tx
        .query_row(
            "SELECT seq FROM edge_changes ORDER BY seq DESC LIMIT 1 OFFSET ?1",
            [keep],
            |row| row.get::<_, i64>(0),
        )
        .optional()?
    else {
        return Ok(());
    };
    let gone =
        "seq <= ?1 AND NOT EXISTS (SELECT 1 FROM edges WHERE edges.id = edge_changes.edge_id)";
    let floor: Option<i64> = tx.query_row(
        &format!("SELECT max(seq) FROM edge_changes WHERE {gone}"),
        [oldest_kept],
        |row| row.get(0),
    )?;
    if let Some(floor) = floor {
        tx.execute(&format!("DELETE FROM edge_changes WHERE {gone}"), [floor])?;
        meta_set(&tx, META_EDGE_CHANGES_FLOOR, &floor.to_string())?;
    }
    tx.commit()?;
    Ok(())
}

/// Records the clock's time even where it is earlier than the one it replaces: a clock set back is still the clock.
pub(crate) fn mark_synced(conn: &Connection) -> Result<(), CoreError> {
    meta_set(conn, META_SYNCED_AT, &iso_at(crate::clock::system_time()))
}

#[cfg(test)]
mod cursor_tests {
    use super::*;

    #[test]
    fn the_cursor_moves_with_its_fingerprint_and_never_keeps_one_from_another_event() {
        let conn = crate::store::testing::conn();
        let print = "0123456789abcdef0123456789abcdef";
        set_cursor(&conn, "7", Some(print)).unwrap();
        assert_eq!(cursor_fingerprint(&conn).unwrap().as_deref(), Some(print));
        set_cursor(&conn, "8", None).unwrap();
        assert_eq!(
            meta_get(&conn, META_EVENT_CURSOR).unwrap().as_deref(),
            Some("8")
        );
        assert_eq!(cursor_fingerprint(&conn).unwrap(), None);
        // The witness: an uppercase fingerprint is not one the server writes.
        set_cursor(&conn, "9", Some(print)).unwrap();
        set_cursor(&conn, "9", Some(&print.to_uppercase())).unwrap();
        assert_eq!(cursor_fingerprint(&conn).unwrap(), None);
        set_cursor(&conn, "9", Some(print)).unwrap();
        forget_cursor(&conn).unwrap();
        assert_eq!(meta_get(&conn, META_EVENT_CURSOR).unwrap(), None);
        assert_eq!(cursor_fingerprint(&conn).unwrap(), None);
    }
}
