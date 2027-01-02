use super::Cached;
use super::meta::{meta_delete, meta_delete_under, meta_get, meta_set, prefix_end};
use super::rows::WAITING;
use crate::error::CoreError;
use crate::model::{Subject, WriteKind};
use crate::wire::WireEdge;
use rusqlite::{Connection, OptionalExtension, params};

pub(crate) const PURGED_PIN: &str = "purged_pin/";

pub(super) fn purged_key(id: &str) -> String {
    format!("{PURGED_PIN}{id}")
}

pub fn purged(conn: &Connection, id: &str) -> Result<bool, CoreError> {
    Ok(meta_get(conn, &purged_key(id))?.is_some())
}

pub fn forget_purged(conn: &Connection, id: &str) -> Result<(), CoreError> {
    meta_delete(conn, &purged_key(id))
}

const REMOVAL: &str = "removal/";

const REMOVAL_SENT: &str = "sent";

const REMOVAL_ACCEPTED: &str = "accepted";

fn removal_key(subject: Subject, id: &str) -> String {
    let subject = match subject {
        Subject::Item => "item",
        Subject::Edge => "edge",
    };
    format!("{REMOVAL}{subject}/{id}")
}

/// Called before the removal can reach the server: the event of it read meanwhile takes the mark away. An `accepted` mark stays, since that removal's event is still ahead.
pub fn removal_sent(conn: &Connection, subject: Subject, id: &str) -> Result<(), CoreError> {
    let key = removal_key(subject, id);
    if meta_get(conn, &key)?.as_deref() != Some(REMOVAL_ACCEPTED) {
        meta_set(conn, &key, REMOVAL_SENT)?;
    }
    Ok(())
}

pub fn removal_accepted(conn: &Connection, subject: Subject, id: &str) -> Result<(), CoreError> {
    let key = removal_key(subject, id);
    if meta_get(conn, &key)?.as_deref() == Some(REMOVAL_SENT) {
        meta_set(conn, &key, REMOVAL_ACCEPTED)?;
    }
    Ok(())
}

pub fn removal_unsent(conn: &Connection, subject: Subject, id: &str) -> Result<(), CoreError> {
    let key = removal_key(subject, id);
    if meta_get(conn, &key)?.as_deref() == Some(REMOVAL_SENT) {
        meta_delete(conn, &key)?;
    }
    Ok(())
}

pub fn removal_read(conn: &Connection, subject: Subject, id: &str) -> Result<(), CoreError> {
    meta_delete(conn, &removal_key(subject, id))
}

pub fn holds_nothing_of(conn: &Connection, id: &str) -> Result<bool, CoreError> {
    Ok(conn
        .prepare_cached(
            "SELECT NOT (EXISTS (SELECT 1 FROM items WHERE id = ?1)
                      OR EXISTS (SELECT 1 FROM pins WHERE item_id = ?1)
                      OR EXISTS (SELECT 1 FROM meta WHERE key IN ('item_listed/' || ?1, ?2)))",
        )?
        .query_row([id, &removal_key(Subject::Item, id)], |row| row.get(0))?)
}

const EDGE_LET_GO: &str = "edge_let_go/";

// `device/late-edge-let-go`: only a version from here on is news in a read that was out when an event let the edge go.
pub(crate) fn note_edge_let_go(
    conn: &Connection,
    edge: &WireEdge,
    deleted: bool,
) -> Result<(), CoreError> {
    let news = edge.version + i64::from(deleted);
    meta_set(
        conn,
        &format!("{EDGE_LET_GO}{}", edge.id),
        &news.to_string(),
    )
}

pub(crate) fn edge_let_go_since(conn: &Connection, edge: &WireEdge) -> Result<bool, CoreError> {
    let key = format!("{EDGE_LET_GO}{}", edge.id);
    let Some(news) = meta_get(conn, &key)? else {
        return Ok(false);
    };
    let news: i64 = (news.parse()).map_err(|_| CoreError::Store(format!("invalid {key}")))?;
    Ok(edge.version < news)
}

pub(crate) fn forget_edges_let_go(conn: &Connection) -> Result<(), CoreError> {
    meta_delete_under(conn, EDGE_LET_GO)
}

pub fn removal_marked(conn: &Connection, subject: Subject, id: &str) -> Result<bool, CoreError> {
    Ok(meta_get(conn, &removal_key(subject, id))?.is_some())
}

pub fn removed(conn: &Connection, subject: Subject, id: &str) -> Result<bool, CoreError> {
    Ok(meta_get(conn, &removal_key(subject, id))?.as_deref() == Some(REMOVAL_ACCEPTED))
}

pub fn forget_removals(conn: &Connection) -> Result<(), CoreError> {
    conn.execute(
        &format!(
            "DELETE FROM meta
              WHERE key >= ?1 AND key < ?2
                AND NOT (value = ?3 AND key IN (
                  SELECT ?4 || edge_id FROM queue
                   WHERE kind = ?5 AND edge_id IS NOT NULL AND {WAITING}))"
        ),
        params![
            REMOVAL,
            prefix_end(REMOVAL),
            REMOVAL_SENT,
            removal_key(Subject::Edge, ""),
            WriteKind::DeleteEdge.as_str(),
        ],
    )?;
    Ok(())
}

fn trashed_alone_key(id: &str) -> String {
    format!("trashed_alone/{id}")
}

// Kept apart from the queue and the receipts: a server restored from a backup
// can lose this trash long after both are cleared or aged out.
pub fn note_trash_scope(conn: &Connection, id: &str, kind: WriteKind) -> Result<(), CoreError> {
    match kind {
        WriteKind::TrashNamedItem => meta_set(conn, &trashed_alone_key(id), "true"),
        WriteKind::DeleteItem | WriteKind::RestoreItem | WriteKind::TransitionItem => {
            meta_delete(conn, &trashed_alone_key(id))
        }
        _ => Ok(()),
    }
}

/// Whether this device's last trash or restore of the item was a trash that named it alone.
pub fn trashed_alone(conn: &Connection, id: &str) -> Result<bool, CoreError> {
    Ok(meta_get(conn, &trashed_alone_key(id))?.is_some())
}

pub fn pin(conn: &Connection, id: &str) -> Result<bool, CoreError> {
    // A pin asked for again is somebody's own, which the body rule's release
    // must not take.
    conn.execute_cached("DELETE FROM body_pins WHERE item_id = ?1", [id])?;
    let changed =
        conn.execute_cached("INSERT OR IGNORE INTO pins (item_id) VALUES (?1)", [id])? > 0;
    if changed {
        crate::reach::pins_changed(conn)?;
    }
    Ok(changed)
}

pub fn unpin(conn: &Connection, id: &str) -> Result<bool, CoreError> {
    let changed = conn.execute_cached("DELETE FROM pins WHERE item_id = ?1", [id])? > 0;
    if changed {
        crate::reach::pins_changed(conn)?;
    }
    Ok(changed)
}

pub fn pinned(conn: &Connection, id: &str) -> Result<bool, CoreError> {
    Ok(conn
        .query_row_cached("SELECT 1 FROM pins WHERE item_id = ?1", [id], |_| Ok(()))
        .optional()?
        .is_some())
}

pub fn pins(conn: &Connection) -> Result<Vec<String>, CoreError> {
    let mut statement = conn.prepare("SELECT item_id FROM pins ORDER BY item_id")?;
    let rows = statement.query_map([], |row| row.get(0))?;
    Ok(rows.collect::<Result<Vec<String>, _>>()?)
}

pub(crate) fn held_state(conn: &Connection, id: &str) -> Result<Option<String>, CoreError> {
    Ok(conn
        .query_row_cached("SELECT state FROM items WHERE id = ?1", [id], |row| {
            row.get(0)
        })
        .optional()?)
}

pub(crate) fn type_held(conn: &Connection, id: &str) -> Result<Option<String>, CoreError> {
    Ok(conn
        .query_row_cached(
            "SELECT type FROM items WHERE id = ?1 AND state != 'trashed'",
            [id],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn item_held(conn: &Connection, id: &str) -> Result<bool, CoreError> {
    Ok(conn
        .query_row_cached("SELECT 1 FROM items WHERE id = ?1", [id], |_| Ok(()))
        .optional()?
        .is_some())
}
