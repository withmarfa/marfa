use std::collections::{HashMap, HashSet};

use super::Cached;
use super::queue::{untaken_create_for_edge, untaken_creates_for_item};
use super::stamps::{Stamp, beneath_edge, beneath_item, stamp};
use super::time::now_millis;
use crate::error::CoreError;
use crate::model::{Edge, Item, ItemState, QueuedWrite, Subject, WriteKind};
use crate::wire::EventPayload;
use rusqlite::{Connection, OptionalExtension, params};

pub(crate) const RECEIPTS_KEPT_MILLIS: i64 = 30 * 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Receipt {
    pub(crate) write_id: String,
    pub(crate) subject: Subject,
    pub(crate) id: String,
    pub(crate) version: Option<i64>,
    pub(crate) updated_at: Option<String>,
    pub(crate) removal: bool,
    pub(crate) answered_at: i64,
    pub(crate) seen: bool,
}

impl Receipt {
    pub(crate) fn stamp(&self) -> Option<Stamp> {
        Some(Stamp {
            version: self.version?,
            updated_at: self.updated_at.clone().unwrap_or_default(),
        })
    }
}

fn subject_name(subject: Subject) -> &'static str {
    match subject {
        Subject::Item => "item",
        Subject::Edge => "edge",
    }
}

fn subject_named(name: &str) -> Result<Subject, CoreError> {
    match name {
        "item" => Ok(Subject::Item),
        "edge" => Ok(Subject::Edge),
        other => Err(CoreError::Store(format!(
            "a receipt names {other:?}, which is no subject"
        ))),
    }
}

fn moved_to(row: &QueuedWrite) -> Option<&str> {
    (row.kind == WriteKind::TransitionItem)
        .then(|| row.body.get("state").and_then(serde_json::Value::as_str))
        .flatten()
}

pub(crate) fn keep_receipt(
    conn: &Connection,
    row: &QueuedWrite,
    answer: Option<&str>,
) -> Result<(), CoreError> {
    let answered = answer.and_then(|body| serde_json::from_str::<serde_json::Value>(body).ok());
    let named = |key: &str| {
        let row = answered.as_ref()?.get(key)?;
        Some((
            row.get("id")?.as_str()?.to_string(),
            row.get("version")?.as_i64()?,
            row.get("updated_at")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string),
        ))
    };
    let binned = moved_to(row) == Some(ItemState::Trashed.as_str());
    let (subject, id, version, updated_at, removal) = match row.kind {
        WriteKind::CreateItem
        | WriteKind::UpdateItem
        | WriteKind::RestoreItem
        | WriteKind::TransitionItem => match named("item") {
            Some((id, version, at)) => (Subject::Item, id, Some(version), at, binned),
            None => return Ok(()),
        },
        WriteKind::CreateEdge | WriteKind::UpdateEdge => match named("edge") {
            Some((id, version, at)) => (Subject::Edge, id, Some(version), at, false),
            None => return Ok(()),
        },
        WriteKind::DeleteItem | WriteKind::TrashNamedItem => match (&row.item_id, row.base_version)
        {
            (Some(id), Some(version)) => (Subject::Item, id.clone(), Some(version), None, true),
            _ => return Ok(()),
        },
        WriteKind::DeleteEdge => match &row.edge_id {
            Some(id) => (Subject::Edge, id.clone(), None, None, true),
            None => return Ok(()),
        },
        _ => return Ok(()),
    };
    let now = now_millis();
    let_go_of_old(conn, now)?;
    if row.kind == WriteKind::RestoreItem || (moved_to(row).is_some() && !binned) {
        conn.prepare_cached(
            "DELETE FROM answer_receipts WHERE subject = ?1 AND id = ?2 AND removal = 1",
        )?
        .execute(params![subject_name(subject), id])?;
    }
    keep(
        conn,
        &row.id,
        subject,
        &id,
        version,
        updated_at.as_deref(),
        removal,
        now,
    )
}

#[allow(clippy::too_many_arguments)]
fn keep(
    conn: &Connection,
    write_id: &str,
    subject: Subject,
    id: &str,
    version: Option<i64>,
    updated_at: Option<&str>,
    removal: bool,
    now: i64,
) -> Result<(), CoreError> {
    conn.prepare_cached(
        "INSERT INTO answer_receipts (write_id, subject, id, version, updated_at, removal, answered_at, seen)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0)
         ON CONFLICT (write_id) DO UPDATE SET
           subject = excluded.subject, id = excluded.id, version = excluded.version,
           updated_at = excluded.updated_at, removal = excluded.removal,
           answered_at = excluded.answered_at, seen = 0",
    )?
    .execute(params![
        write_id,
        subject_name(subject),
        id,
        version,
        updated_at,
        removal,
        now
    ])?;
    Ok(())
}

fn let_go_of_old(conn: &Connection, now: i64) -> Result<(), CoreError> {
    conn.prepare_cached("DELETE FROM answer_receipts WHERE answered_at < ?1")?
        .execute([now.saturating_sub(RECEIPTS_KEPT_MILLIS)])?;
    Ok(())
}

pub(crate) fn keep_missing(
    conn: &Connection,
    subject: Subject,
    id: &str,
) -> Result<bool, CoreError> {
    if !server_gave(conn, subject, id)? {
        return Ok(false);
    }
    let now = now_millis();
    let_go_of_old(conn, now)?;
    let write_id = format!("missing {} {id}", subject_name(subject));
    keep(conn, &write_id, subject, id, None, None, false, now)?;
    Ok(true)
}

pub(crate) fn let_go_of_replaced_edge(conn: &Connection, id: &str) -> Result<(), CoreError> {
    if !server_gave(conn, Subject::Edge, id)? {
        return Ok(());
    }
    super::forget_edge(conn, id)?;
    conn.prepare_cached("DELETE FROM answer_receipts WHERE subject = ?1 AND id = ?2")?
        .execute(params![subject_name(Subject::Edge), id])?;
    Ok(())
}

pub(crate) fn server_gave(
    conn: &Connection,
    subject: Subject,
    id: &str,
) -> Result<bool, CoreError> {
    let (removal, back, column) = match subject {
        Subject::Item => (
            "removal.kind IN ('delete_item', 'trash_named_item')
             OR (removal.kind = 'transition_item' AND json_valid(removal.payload)
                 AND json_extract(removal.payload, '$.state') = 'trashed')",
            "later.kind = 'restore_item'
             OR (later.kind = 'transition_item' AND json_valid(later.payload)
                 AND json_extract(later.payload, '$.state') <> 'trashed')",
            "item_id",
        ),
        Subject::Edge => (
            "removal.kind = 'delete_edge'",
            "later.kind = 'create_edge'",
            "edge_id",
        ),
    };
    let removing = conn
        .prepare_cached(&format!(
            "SELECT 1 FROM queue AS removal
              WHERE ({removal}) AND removal.{column} = ?1
                AND (removal.verdict IS NULL
                     OR removal.verdict IN ('accepted', 'merged', 'blocked', 'dead')
                     OR (removal.verdict = 'refused'
                         AND removal.reason IN ('item_not_found', 'edge_not_found')))
                AND NOT EXISTS (
                  SELECT 1 FROM queue AS later
                   WHERE ({back}) AND later.{column} = ?1 AND later.seq > removal.seq
                     AND (later.verdict IS NULL
                          OR later.verdict IN ('accepted', 'merged', 'blocked', 'dead')))
              LIMIT 1"
        ))?
        .query_row(params![id], |_| Ok(()))
        .optional()?
        .is_some();
    if removing || super::marks::removal_marked(conn, subject, id)? {
        return Ok(false);
    }
    let beneath = match subject {
        Subject::Item => {
            if !untaken_creates_for_item(conn, id)?.is_empty() {
                return Ok(false);
            }
            beneath_item(conn, id)?.map(|item| item.version)
        }
        Subject::Edge => {
            if !untaken_create_for_edge(conn, id)?.is_empty() {
                return Ok(false);
            }
            beneath_edge(conn, id)?.map(|edge| edge.version)
        }
    };
    let version = match beneath {
        Some(version) => Some(version),
        None => stamp(conn, subject, id)?.map(|held| held.version),
    };
    Ok(version.is_some_and(|version| version > 0))
}

pub(crate) fn receipts_seen(
    conn: &Connection,
    kind: &str,
    payload: &EventPayload,
) -> Result<(), CoreError> {
    if let Some(rows) = &payload.rows {
        return crate::restored_rows::seen_by(conn, rows);
    }
    let (subject, carried) = match (&payload.item, &payload.edge) {
        (Some(item), _) => (
            Subject::Item,
            (item.id.as_str(), item.version, item.updated_at.as_str()),
        ),
        (None, Some(edge)) => (
            Subject::Edge,
            (edge.id.as_str(), edge.version, edge.updated_at.as_str()),
        ),
        (None, None) => return Ok(()),
    };
    let (id, version, updated_at) = carried;
    let event = Stamp {
        version,
        updated_at: updated_at.to_string(),
    };
    let gone = kind == "item.purged" || kind == "edge.deleted";
    let removed = gone || kind == "item.trashed";
    for receipt in receipts_where(
        conn,
        "WHERE subject = ?1 AND id = ?2",
        params![subject_name(subject), id],
    )? {
        if receipt.removal {
            // A move to the bin keeps the version, so another client's at the
            // same version is told from this device's own by its time: the
            // read after the removal, where one found the row in the bin.
            let own = receipt.version.is_none_or(|over| version >= over)
                && receipt
                    .stamp()
                    .is_none_or(|removed| !removed.later_than(&event));
            if removed && own {
                conn.prepare_cached(
                    "UPDATE answer_receipts SET seen = 1, updated_at = ?2
                      WHERE write_id = ?1 AND seen = 0",
                )?
                .execute(params![receipt.write_id, updated_at])?;
            }
        } else if gone
            || receipt
                .stamp()
                .is_none_or(|taken| !taken.later_than(&event))
        {
            conn.prepare_cached("DELETE FROM answer_receipts WHERE write_id = ?1")?
                .execute([&receipt.write_id])?;
        }
    }
    Ok(())
}

pub(crate) fn removal_read(
    conn: &Connection,
    row: &QueuedWrite,
    item: &crate::wire::WireItem,
) -> Result<(), CoreError> {
    if !row.kind.deletes_item() || item.state != ItemState::Trashed.as_str() {
        return Ok(());
    }
    conn.prepare_cached(
        "UPDATE answer_receipts SET updated_at = ?2
          WHERE write_id = ?1 AND removal = 1 AND seen = 0
            AND (version IS NULL OR version <= ?3)",
    )?
    .execute(params![row.id, item.updated_at, item.version])?;
    Ok(())
}

fn receipts_where(
    conn: &Connection,
    clause: &str,
    bound: impl rusqlite::Params,
) -> Result<Vec<Receipt>, CoreError> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT write_id, subject, id, version, updated_at, removal, answered_at, seen
           FROM answer_receipts {clause}"
    ))?;
    let rows = statement
        .query_map(bound, |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<i64>>(3)?,
                row.get::<_, Option<String>>(4)?,
                row.get::<_, bool>(5)?,
                row.get::<_, i64>(6)?,
                row.get::<_, bool>(7)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    rows.into_iter()
        .map(
            |(write_id, subject, id, version, updated_at, removal, answered_at, seen)| {
                Ok(Receipt {
                    write_id,
                    subject: subject_named(&subject)?,
                    id,
                    version,
                    updated_at,
                    removal,
                    answered_at,
                    seen,
                })
            },
        )
        .collect()
}

pub(crate) fn unseen_receipts(conn: &Connection, before: i64) -> Result<Vec<Receipt>, CoreError> {
    receipts_where(
        conn,
        "WHERE seen = 0 AND answered_at >= ?1 AND answered_at < ?2 ORDER BY answered_at",
        [now_millis().saturating_sub(RECEIPTS_KEPT_MILLIS), before],
    )
}

pub(crate) fn removal_receipts(conn: &Connection) -> Result<Vec<Receipt>, CoreError> {
    let floor = now_millis().saturating_sub(RECEIPTS_KEPT_MILLIS);
    let mut named: HashSet<(Subject, String)> = HashSet::new();
    Ok(receipts_where(
        conn,
        "WHERE removal = 1 AND answered_at >= ?1 ORDER BY answered_at DESC",
        [floor],
    )?
    .into_iter()
    .filter(|receipt| named.insert((receipt.subject, receipt.id.clone())))
    .collect())
}

pub(crate) fn set_aside(conn: &Connection, subject: Subject, id: &str) -> Result<(), CoreError> {
    conn.prepare_cached("DELETE FROM answer_receipts WHERE subject = ?1 AND id = ?2")?
        .execute(params![subject_name(subject), id])?;
    Ok(())
}

pub(crate) fn receipt_confirmed(conn: &Connection, receipt: &Receipt) -> Result<(), CoreError> {
    if receipt.removal {
        conn.prepare_cached("UPDATE answer_receipts SET seen = 1 WHERE write_id = ?1")?
            .execute([&receipt.write_id])?;
    } else {
        conn.prepare_cached("DELETE FROM answer_receipts WHERE write_id = ?1")?
            .execute([&receipt.write_id])?;
    }
    Ok(())
}

pub(crate) fn forget_receipts(conn: &Connection) -> Result<(), CoreError> {
    conn.execute("DELETE FROM answer_receipts", [])?;
    crate::restored_rows::forget(conn)
}

pub(crate) fn forget_change_receipts(conn: &Connection) -> Result<(), CoreError> {
    conn.execute("DELETE FROM answer_receipts WHERE removal = 0", [])?;
    conn.execute("UPDATE answer_receipts SET seen = 1 WHERE seen = 0", [])?;
    crate::restored_rows::forget_changes(conn)
}

pub(crate) fn event_print(kind: &str, payload: &EventPayload) -> String {
    if let Some(rows) = &payload.rows {
        return format!(
            "{kind} {} {} {} {}",
            rows.item.id, rows.table, rows.batch, rows.last_activity_at
        );
    }
    if let Some(item) = &payload.item {
        return format!("{kind} {} {} {}", item.id, item.version, item.updated_at);
    }
    match &payload.edge {
        Some(edge) => format!("{kind} {} {} {}", edge.id, edge.version, edge.updated_at),
        None => kind.to_string(),
    }
}

pub(crate) fn set_anchor(conn: &Connection, id: &str, print: &str) -> Result<(), CoreError> {
    let Some(id) = crate::reach::cursor(id).and_then(|id| i64::try_from(id).ok()) else {
        return forget_anchor(conn);
    };
    conn.execute_cached(
        "INSERT INTO event_anchor (only, id, print) VALUES (1, ?1, ?2)
           ON CONFLICT (only) DO UPDATE SET id = excluded.id, print = excluded.print",
        params![id, print],
    )?;
    Ok(())
}

pub(crate) fn anchor(conn: &Connection) -> Result<Option<(u64, String)>, CoreError> {
    let held: Option<(i64, String)> = conn
        .query_row_cached("SELECT id, print FROM event_anchor", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .optional()?;
    Ok(held.and_then(|(id, print)| Some((u64::try_from(id).ok()?, print))))
}

pub(crate) fn forget_anchor(conn: &Connection) -> Result<(), CoreError> {
    conn.execute_cached("DELETE FROM event_anchor", [])?;
    Ok(())
}

const META_CHECKING: &str = "restore_check";

const META_RESTORE_FOUND: &str = "restore_found";

/// Sets aside what the copy holds as the server last answered it, before the copy is cleared.
pub(crate) fn hold_copy(conn: &Connection) -> Result<(), CoreError> {
    let ids: Vec<String> = conn
        .prepare("SELECT id FROM items WHERE read_only = 0 AND type NOT LIKE 'system.%'")?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    hold_items(conn, &ids)?;
    let edges: Vec<(String, String, String)> = conn
        .prepare("SELECT id, from_id, to_id FROM edges")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<Result<_, _>>()?;
    hold_edges(conn, edges)?;
    crate::restored_rows::hold_copy(conn)?;
    super::meta_delete(conn, META_CHECKING)?;
    super::meta_set(conn, META_RESTORE_FOUND, "true")
}

/// Sets aside the rows the receipts no event has shown name, before a hydration clears or fills the copy again, so the comparison after it finds what the server lost.
pub(crate) fn hold_unseen(conn: &Connection) -> Result<(), CoreError> {
    if restore_held(conn)? {
        return Ok(());
    }
    let named: Vec<(Subject, String)> = unseen_receipts(conn, i64::MAX)?
        .into_iter()
        .map(|receipt| (receipt.subject, receipt.id))
        .collect();
    hold_named(conn, &named)?;
    crate::restored_rows::hold_unseen(conn)?;
    super::meta_set(conn, META_CHECKING, "true")
}

pub(crate) fn restore_held(conn: &Connection) -> Result<bool, CoreError> {
    Ok(super::meta_get(conn, META_RESTORE_FOUND)?.is_some())
}

pub(crate) fn comparing(conn: &Connection) -> Result<bool, CoreError> {
    Ok(restore_held(conn)?
        || holds_back(conn)?
        || super::meta_get(conn, META_CHECKING)?.is_some()
        || !super::reach::refused_older_rows(conn)?.is_empty())
}

fn hold_named(conn: &Connection, named: &[(Subject, String)]) -> Result<(), CoreError> {
    let mut ids = Vec::new();
    let mut edges = Vec::new();
    for (subject, id) in named {
        match subject {
            Subject::Item => {
                let held = conn
                    .prepare_cached(
                        "SELECT 1 FROM items
                          WHERE id = ?1 AND read_only = 0 AND type NOT LIKE 'system.%'",
                    )?
                    .query_row([id], |_| Ok(()))
                    .optional()?;
                if held.is_some() {
                    ids.push(id.clone());
                }
            }
            Subject::Edge => {
                if let Some(edge) = super::reads::edge_by_id(conn, id)? {
                    edges.push((edge.id, edge.from_id, edge.to_id));
                }
            }
        }
    }
    hold_items(conn, &ids)?;
    hold_edges(conn, edges)
}

fn hold_items(conn: &Connection, ids: &[String]) -> Result<(), CoreError> {
    for batch in ids.chunks(500) {
        for item in super::reads::items_by_ids(conn, batch)? {
            if !untaken_creates_for_item(conn, &item.id)?.is_empty() {
                continue;
            }
            let held = beneath_item(conn, &item.id)?.unwrap_or(item);
            hold(
                conn,
                Subject::Item,
                &held.id,
                &serde_json::to_string(&held)?,
            )?;
        }
    }
    Ok(())
}

fn hold_edges(conn: &Connection, edges: Vec<(String, String, String)>) -> Result<(), CoreError> {
    for (id, from_id, to_id) in edges {
        if !untaken_create_for_edge(conn, &id)?.is_empty()
            || !untaken_creates_for_item(conn, &from_id)?.is_empty()
            || !untaken_creates_for_item(conn, &to_id)?.is_empty()
        {
            continue;
        }
        let held = match beneath_edge(conn, &id)? {
            Some(edge) => edge,
            None => match super::reads::edge_by_id(conn, &id)? {
                Some(edge) => edge,
                None => continue,
            },
        };
        hold(conn, Subject::Edge, &id, &serde_json::to_string(&held)?)?;
    }
    Ok(())
}

pub(crate) fn held_bytes(conn: &Connection) -> Result<Vec<String>, CoreError> {
    Ok(conn
        .prepare_cached(
            "SELECT DISTINCT json_extract(row, '$.properties.blob_ref') FROM held_back
              WHERE subject = 'item' AND json_valid(row)
                AND json_type(row, '$.properties.blob_ref') = 'text'",
        )?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?)
}

fn hold(conn: &Connection, subject: Subject, id: &str, row: &str) -> Result<(), CoreError> {
    conn.prepare_cached("INSERT OR IGNORE INTO held_back (subject, id, row) VALUES (?1, ?2, ?3)")?
        .execute(params![subject_name(subject), id, row])?;
    Ok(())
}

fn holds_back(conn: &Connection) -> Result<bool, CoreError> {
    Ok(conn
        .prepare_cached("SELECT 1 FROM held_back LIMIT 1")?
        .query_row([], |_| Ok(()))
        .optional()?
        .is_some())
}

pub(crate) fn held_back(conn: &Connection) -> Result<(Vec<Item>, Vec<Edge>), CoreError> {
    let mut statement = conn.prepare("SELECT subject, row FROM held_back ORDER BY subject, id")?;
    let rows = statement
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let (mut items, mut edges) = (Vec::new(), Vec::new());
    for (subject, row) in rows {
        match subject_named(&subject)? {
            Subject::Item => items.push(serde_json::from_str(&row)?),
            Subject::Edge => edges.push(serde_json::from_str(&row)?),
        }
    }
    Ok((items, edges))
}

// The filled copy's edges count too: the rows set aside may hold none of the item's edges.
pub(crate) fn reaching_out_of_bin(
    conn: &Connection,
    ids: &[&str],
) -> Result<HashSet<String>, CoreError> {
    let mut reaching = HashSet::new();
    if ids.is_empty() {
        return Ok(reaching);
    }
    let (items, edges) = held_back(conn)?;
    let held: HashMap<&str, &Item> = items.iter().map(|item| (item.id.as_str(), item)).collect();
    let modes: HashMap<String, String> = conn
        .prepare(
            "SELECT id, json_extract(json, '$.cascade_on_delete') FROM edge_types
              WHERE CASE WHEN json_valid(json)
                    THEN json_extract(json, '$.cascade_on_delete') END IN ('cascade', 'with-hosts')",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let mut set_aside: HashMap<&str, Vec<&str>> = HashMap::new();
    for edge in &edges {
        match modes.get(&edge.edge_type).map(String::as_str) {
            Some("cascade") => set_aside
                .entry(&edge.from_id)
                .or_default()
                .push(&edge.to_id),
            Some("with-hosts") => set_aside
                .entry(&edge.to_id)
                .or_default()
                .push(&edge.from_id),
            _ => {}
        }
    }
    let mut filled = conn.prepare(
        "SELECT e.to_id FROM edges e JOIN edge_types t ON t.id = e.edge_type
          WHERE e.from_id = ?1 AND CASE WHEN json_valid(t.json)
                THEN json_extract(t.json, '$.cascade_on_delete') END = 'cascade'
         UNION ALL
         SELECT e.from_id FROM edges e JOIN edge_types t ON t.id = e.edge_type
          WHERE e.to_id = ?1 AND CASE WHEN json_valid(t.json)
                THEN json_extract(t.json, '$.cascade_on_delete') END = 'with-hosts'",
    )?;
    let binned = |id: &str| -> Result<bool, CoreError> {
        let state = match held.get(id) {
            Some(item) => Some(item.state),
            None => row_state(conn, id)?,
        };
        Ok(state == Some(ItemState::Trashed) && !leaving_bin(conn, id)?)
    };
    let whole_copy = restore_held(conn)?;
    let taken_by_own_delete = |id: &str, deleted_at: Option<i64>| -> Result<bool, CoreError> {
        if leaving_bin(conn, id)? {
            return Ok(false);
        }
        Ok(match held.get(id) {
            Some(item) => item.state == ItemState::Trashed || !changed_after(item, deleted_at),
            // Only a whole copy set aside shows that the copy did not hold an item.
            None if whole_copy => true,
            None => row_state(conn, id)? == Some(ItemState::Trashed),
        })
    };
    for &root in ids {
        let own_delete = own_ordinary_delete(conn, root)?.filter(|&deleted_at| {
            held.get(root)
                .is_none_or(|item| !changed_after(item, deleted_at))
        });
        let mut seen: HashSet<String> = HashSet::from([root.to_string()]);
        let mut next = vec![root.to_string()];
        'walk: while let Some(at) = next.pop() {
            let mut reached: Vec<String> = filled
                .query_map([&at], |row| row.get(0))?
                .collect::<Result<_, _>>()?;
            reached.extend(
                set_aside
                    .get(at.as_str())
                    .into_iter()
                    .flatten()
                    .map(|id| id.to_string()),
            );
            for id in reached {
                if !seen.insert(id.clone()) {
                    continue;
                }
                let in_bin = match own_delete {
                    Some(deleted_at) => taken_by_own_delete(&id, deleted_at)?,
                    None => binned(&id)?,
                };
                if !in_bin {
                    reaching.insert(root.to_string());
                    break 'walk;
                }
                next.push(id);
            }
        }
    }
    Ok(reaching)
}

// No time means no event showed the delete, so by event order the copy saw nothing after it.
fn own_ordinary_delete(conn: &Connection, id: &str) -> Result<Option<Option<i64>>, CoreError> {
    if super::trashed_alone(conn, id)? {
        return Ok(None);
    }
    Ok(receipts_where(
        conn,
        "WHERE subject = 'item' AND id = ?1 AND removal = 1 AND answered_at >= ?2
          ORDER BY answered_at DESC LIMIT 1",
        params![id, now_millis().saturating_sub(RECEIPTS_KEPT_MILLIS)],
    )?
    .into_iter()
    .next()
    .map(|receipt| {
        receipt
            .updated_at
            .and_then(|at| marfa_rules::time::read(&at).ok())
    }))
}

fn changed_after(item: &Item, deleted_at: Option<i64>) -> bool {
    deleted_at.is_some_and(|deleted_at| {
        marfa_rules::time::read(&item.updated_at).is_ok_and(|changed| changed > deleted_at)
    })
}

fn row_state(conn: &Connection, id: &str) -> Result<Option<ItemState>, CoreError> {
    conn.prepare_cached("SELECT state FROM items WHERE id = ?1")?
        .query_row([id], |row| row.get::<_, String>(0))
        .optional()?
        .map(|state| state.parse())
        .transpose()
}

// A waiting move out of the bin shows the item out of it, though what was set aside does not.
fn leaving_bin(conn: &Connection, id: &str) -> Result<bool, CoreError> {
    Ok(super::queue::waiting_writes_for_item(conn, id)?
        .iter()
        .rev()
        .find_map(|row| match row.kind {
            WriteKind::RestoreItem => Some(true),
            WriteKind::DeleteItem | WriteKind::TrashNamedItem => Some(false),
            _ => moved_to(row).map(|state| state != ItemState::Trashed.as_str()),
        })
        .unwrap_or(false))
}

pub(crate) fn wait_on(conn: &Connection, id: &str, depends_on: &[String]) -> Result<(), CoreError> {
    conn.prepare_cached("UPDATE queue SET depends_on = ?2 WHERE id = ?1")?
        .execute(params![id, serde_json::to_string(depends_on)?])?;
    Ok(())
}

pub(crate) fn send_afresh(conn: &Connection, id: &str) -> Result<(), CoreError> {
    let sent: bool =
        conn.query_row_cached("SELECT sent FROM queue WHERE id = ?1", [id], |row| {
            row.get(0)
        })?;
    if sent {
        crate::row_writes::spend_key(conn, id)?;
        super::verdicts::mark_unsent(conn, id)?;
    }
    Ok(())
}

pub(crate) fn follow_nothing(conn: &Connection, id: &str) -> Result<(), CoreError> {
    conn.prepare_cached("UPDATE queue SET follows = NULL WHERE id = ?1")?
        .execute([id])?;
    Ok(())
}

pub(crate) fn release_held_back(conn: &Connection) -> Result<(), CoreError> {
    conn.execute("DELETE FROM held_back", [])?;
    super::meta_delete(conn, META_CHECKING)?;
    super::meta_delete(conn, META_RESTORE_FOUND)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{self, testing};

    fn queued(conn: &Connection, kind: WriteKind, id: &str, base: Option<i64>) -> QueuedWrite {
        queued_with(conn, kind, id, base, "{}")
    }

    fn queued_with(
        conn: &Connection,
        kind: WriteKind,
        id: &str,
        base: Option<i64>,
        payload: &str,
    ) -> QueuedWrite {
        store::enqueue(
            conn,
            &store::NewWrite {
                kind,
                item_id: Some(id),
                to_id: None,
                edge_id: None,
                namespace: None,
                tag: None,
                blob: None,
                base_version: base,
                payload,
                depends_on: &[],
            },
        )
        .unwrap()
    }

    fn event(id: &str, version: i64) -> EventPayload {
        event_at(id, version, "2026-11-19T10:00:00.000Z")
    }

    fn event_at(id: &str, version: i64, at: &str) -> EventPayload {
        let mut item = testing::note(id, "t", "b", at);
        item.version = version;
        EventPayload {
            event_type: "item.updated".into(),
            item: Some(item),
            ..EventPayload::default()
        }
    }

    fn unseen(conn: &Connection) -> Vec<(String, Option<i64>, bool)> {
        unseen_receipts(conn, i64::MAX)
            .unwrap()
            .into_iter()
            .map(|receipt| (receipt.id, receipt.version, receipt.removal))
            .collect()
    }

    #[test]
    fn a_receipt_is_kept_until_the_stream_shows_the_server_holds_it() {
        let conn = testing::conn();
        let update = queued(&conn, WriteKind::UpdateItem, "a", Some(1));
        keep_receipt(&conn, &update, Some(r#"{"item":{"id":"a","version":2}}"#)).unwrap();
        let delete = queued(&conn, WriteKind::DeleteItem, "b", Some(4));
        keep_receipt(&conn, &delete, None).unwrap();
        let tags = queued(&conn, WriteKind::ReplaceTags, "a", None);
        keep_receipt(&conn, &tags, Some(r#"{"tags":["x"]}"#)).unwrap();
        assert_eq!(
            unseen(&conn),
            vec![("a".into(), Some(2), false), ("b".into(), Some(4), true)]
        );

        receipts_seen(&conn, "item.updated", &event("a", 1)).unwrap();
        receipts_seen(&conn, "item.updated", &event("b", 5)).unwrap();
        assert_eq!(unseen(&conn).len(), 2);

        receipts_seen(&conn, "item.updated", &event("a", 2)).unwrap();
        receipts_seen(
            &conn,
            "item.trashed",
            &event_at("b", 4, "2026-11-19T11:00:00.000Z"),
        )
        .unwrap();
        assert_eq!(unseen(&conn), vec![]);
        let removals = removal_receipts(&conn).unwrap();
        assert_eq!(
            removals
                .iter()
                .map(|r| (r.id.as_str(), r.updated_at.as_deref()))
                .collect::<Vec<_>>(),
            [("b", Some("2026-11-19T11:00:00.000Z"))]
        );
    }

    #[test]
    fn a_change_at_the_same_version_is_seen_only_at_its_time_or_later() {
        let conn = testing::conn();
        let moved = queued(&conn, WriteKind::TransitionItem, "a", None);
        keep_receipt(
            &conn,
            &moved,
            Some(r#"{"item":{"id":"a","version":3,"updated_at":"2026-11-19T10:05:00.000Z"}}"#),
        )
        .unwrap();
        receipts_seen(
            &conn,
            "item.updated",
            &event_at("a", 3, "2026-11-19T10:00:00.000Z"),
        )
        .unwrap();
        assert_eq!(
            unseen(&conn).len(),
            1,
            "an earlier event at the version saw it"
        );
        receipts_seen(
            &conn,
            "item.transitioned",
            &event_at("a", 3, "2026-11-19T10:05:00.000Z"),
        )
        .unwrap();
        assert_eq!(unseen(&conn), vec![]);
    }

    #[test]
    fn a_move_out_of_the_bin_lets_go_of_the_removal_before_it() {
        let conn = testing::conn();
        let delete = queued(&conn, WriteKind::DeleteItem, "a", Some(2));
        keep_receipt(&conn, &delete, None).unwrap();
        // The witness: the removal is kept.
        assert_eq!(removal_receipts(&conn).unwrap().len(), 1);
        let restore = queued(&conn, WriteKind::RestoreItem, "a", None);
        keep_receipt(
            &conn,
            &restore,
            Some(r#"{"item":{"id":"a","version":2,"updated_at":"2026-11-19T10:05:00.000Z"}}"#),
        )
        .unwrap();
        assert!(removal_receipts(&conn).unwrap().is_empty());
        assert_eq!(unseen(&conn), vec![("a".into(), Some(2), false)]);
    }

    #[test]
    fn a_transition_out_of_the_bin_lets_go_of_the_removal_before_it() {
        let conn = testing::conn();
        let delete = queued(&conn, WriteKind::DeleteItem, "a", Some(2));
        keep_receipt(&conn, &delete, None).unwrap();
        // The witness: a transition into the bin keeps the removal.
        let binned = queued_with(
            &conn,
            WriteKind::TransitionItem,
            "a",
            None,
            r#"{"state":"trashed"}"#,
        );
        keep_receipt(
            &conn,
            &binned,
            Some(r#"{"item":{"id":"a","version":2,"updated_at":"2026-11-19T10:01:00.000Z"}}"#),
        )
        .unwrap();
        assert!(!removal_receipts(&conn).unwrap().is_empty());
        let active = queued_with(
            &conn,
            WriteKind::TransitionItem,
            "a",
            None,
            r#"{"state":"active"}"#,
        );
        keep_receipt(
            &conn,
            &active,
            Some(r#"{"item":{"id":"a","version":2,"updated_at":"2026-11-19T10:05:00.000Z"}}"#),
        )
        .unwrap();
        assert!(removal_receipts(&conn).unwrap().is_empty());
    }

    fn deleting(conn: &Connection) -> QueuedWrite {
        let mut given = testing::note("a", "t", "b", "2026-11-19T10:00:00.000Z");
        given.version = 3;
        store::upsert_item(conn, &given, None, &Default::default()).unwrap();
        queued(conn, WriteKind::DeleteItem, "a", Some(3))
    }

    fn answered(conn: &Connection, row: &QueuedWrite, verdict: &str, reason: Option<&str>) {
        conn.execute(
            "UPDATE queue SET verdict = ?2, reason = ?3 WHERE id = ?1",
            params![row.id, verdict, reason],
        )
        .unwrap();
    }

    #[test]
    fn a_row_moved_out_of_the_bin_after_its_delete_is_one_the_server_gave() {
        let conn = testing::conn();
        let delete = deleting(&conn);
        answered(&conn, &delete, "accepted", None);
        // The witness: a delete answers for the row's absence.
        assert!(!server_gave(&conn, Subject::Item, "a").unwrap());
        let active = queued_with(
            &conn,
            WriteKind::TransitionItem,
            "a",
            None,
            r#"{"state":"active"}"#,
        );
        answered(&conn, &active, "accepted", None);
        assert!(server_gave(&conn, Subject::Item, "a").unwrap());
        queued_with(
            &conn,
            WriteKind::TransitionItem,
            "a",
            None,
            r#"{"state":"trashed"}"#,
        );
        assert!(!server_gave(&conn, Subject::Item, "a").unwrap());
    }

    #[test]
    fn a_delete_refused_for_another_reason_than_the_row_being_gone_removes_nothing() {
        for (verdict, reason, removing) in [
            ("refused", Some("version_conflict"), false),
            ("conflicted", None, false),
            ("refused", Some("item_not_found"), true),
            ("accepted", None, true),
            ("blocked", Some("server_restored"), true),
        ] {
            let conn = testing::conn();
            let delete = deleting(&conn);
            answered(&conn, &delete, verdict, reason);
            assert_eq!(
                server_gave(&conn, Subject::Item, "a").unwrap(),
                !removing,
                "{verdict} {reason:?}"
            );
        }
    }

    #[test]
    fn a_removal_is_seen_only_by_a_move_to_the_bin_at_or_after_its_own() {
        let conn = testing::conn();
        let delete = queued(&conn, WriteKind::DeleteItem, "b", Some(4));
        keep_receipt(&conn, &delete, None).unwrap();
        conn.execute(
            "UPDATE answer_receipts SET updated_at = '2026-11-19T11:00:00.000Z'",
            [],
        )
        .unwrap();
        receipts_seen(
            &conn,
            "item.trashed",
            &event_at("b", 4, "2026-11-19T10:00:00.000Z"),
        )
        .unwrap();
        assert_eq!(unseen(&conn), vec![("b".into(), Some(4), true)]);
        receipts_seen(
            &conn,
            "item.trashed",
            &event_at("b", 4, "2026-11-19T11:00:00.000Z"),
        )
        .unwrap();
        assert_eq!(unseen(&conn), vec![]);
        assert_eq!(
            removal_receipts(&conn).unwrap()[0].updated_at.as_deref(),
            Some("2026-11-19T11:00:00.000Z")
        );
    }

    #[test]
    fn a_row_found_missing_is_kept_only_where_the_server_gave_it() {
        let conn = testing::conn();
        let mut given = testing::note("given", "t", "b", "2026-11-19T10:00:00.000Z");
        given.version = 3;
        store::upsert_item(&conn, &given, None, &Default::default()).unwrap();
        let mut made = testing::note("made", "t", "b", "2026-11-19T10:00:00.000Z");
        made.version = 0;
        store::upsert_item(&conn, &made, None, &Default::default()).unwrap();

        assert!(keep_missing(&conn, Subject::Item, "given").unwrap());
        assert!(!keep_missing(&conn, Subject::Item, "made").unwrap());
        assert!(!keep_missing(&conn, Subject::Item, "absent").unwrap());
        assert_eq!(unseen(&conn), vec![("given".into(), None, false)]);

        receipts_seen(&conn, "item.updated", &event("given", 1)).unwrap();
        assert_eq!(unseen(&conn), vec![]);
        keep_missing(&conn, Subject::Item, "given").unwrap();
        receipts_seen(&conn, "item.purged", &event("given", 3)).unwrap();
        assert_eq!(unseen(&conn), vec![]);
    }

    #[test]
    fn an_edge_kept_missing_is_let_go_with_its_receipts_once_a_line_replaces_it() {
        let conn = testing::conn();
        let given = testing::wire_edge("given", "p", "c", "parent-of");
        store::upsert_edge(&conn, &given).unwrap();
        let mut made = testing::wire_edge("made", "p", "d", "parent-of");
        made.version = 0;
        store::upsert_edge(&conn, &made).unwrap();
        assert!(keep_missing(&conn, Subject::Edge, "given").unwrap());
        // The witness: the edge and its receipt are kept.
        assert!(store::edge_by_id(&conn, "given").unwrap().is_some());
        assert_eq!(unseen(&conn), vec![("given".into(), None, false)]);

        let_go_of_replaced_edge(&conn, "given").unwrap();
        let_go_of_replaced_edge(&conn, "made").unwrap();
        assert!(store::edge_by_id(&conn, "given").unwrap().is_none());
        assert_eq!(unseen(&conn), vec![]);
        assert!(store::edge_by_id(&conn, "made").unwrap().is_some());
    }

    #[test]
    fn a_receipt_older_than_thirty_days_is_neither_read_nor_kept() {
        let conn = testing::conn();
        let update = queued(&conn, WriteKind::UpdateItem, "a", Some(1));
        keep_receipt(&conn, &update, Some(r#"{"item":{"id":"a","version":2}}"#)).unwrap();
        let delete = queued(&conn, WriteKind::DeleteItem, "b", Some(4));
        keep_receipt(&conn, &delete, None).unwrap();
        let old = now_millis() - RECEIPTS_KEPT_MILLIS - 1;
        conn.execute("UPDATE answer_receipts SET answered_at = ?1", [old])
            .unwrap();
        assert_eq!(unseen(&conn), vec![]);
        assert!(removal_receipts(&conn).unwrap().is_empty());

        let next = queued(&conn, WriteKind::UpdateItem, "c", Some(1));
        keep_receipt(&conn, &next, Some(r#"{"item":{"id":"c","version":2}}"#)).unwrap();
        let held: i64 = conn
            .query_row("SELECT count(*) FROM answer_receipts", [], |row| row.get(0))
            .unwrap();
        assert_eq!(held, 1, "the next receipt kept did not let the old ones go");
    }

    #[test]
    fn a_stream_opened_before_an_answer_does_not_read_its_receipt() {
        let conn = testing::conn();
        let opened = now_millis();
        let update = queued(&conn, WriteKind::UpdateItem, "a", Some(1));
        keep_receipt(&conn, &update, Some(r#"{"item":{"id":"a","version":2}}"#)).unwrap();
        conn.execute("UPDATE answer_receipts SET answered_at = ?1", [opened])
            .unwrap();
        assert!(unseen_receipts(&conn, opened).unwrap().is_empty());
        assert_eq!(unseen_receipts(&conn, opened + 1).unwrap().len(), 1);
    }

    /// With `MARFA_TEST_RECEIPT_BENCH_ROWS` set, keeps that many receipts, half of
    /// them removals, and prints what keeping one more, settling one from
    /// the stream and reading the removals cost. Run it in a release build:
    ///
    /// ```sh
    /// MARFA_TEST_RECEIPT_BENCH_ROWS=50000 cargo nextest run --release -p marfa-core --lib receipt_bench --no-capture
    /// ```
    #[test]
    fn receipt_bench_times_keeping_and_settling() {
        let rows: usize = std::env::var("MARFA_TEST_RECEIPT_BENCH_ROWS")
            .ok()
            .and_then(|rows| rows.parse().ok())
            .unwrap_or(500);
        let conn = testing::conn();
        let now = now_millis();
        {
            let mut insert = conn
                .prepare(
                    "INSERT INTO answer_receipts (write_id, subject, id, version, removal, answered_at, seen)
                     VALUES (?1, 'item', ?2, 2, ?3, ?4, 0)",
                )
                .unwrap();
            for index in 0..rows {
                insert
                    .execute(params![
                        format!("w{index}"),
                        format!("i{index}"),
                        index % 2 == 0,
                        now - i64::try_from(index).unwrap(),
                    ])
                    .unwrap();
            }
        }
        let calls = 200;
        let started = std::time::Instant::now();
        for index in 0..calls {
            let update = queued(&conn, WriteKind::UpdateItem, &format!("n{index}"), Some(1));
            keep_receipt(
                &conn,
                &update,
                Some(&format!(r#"{{"item":{{"id":"n{index}","version":2}}}}"#)),
            )
            .unwrap();
        }
        let kept = started.elapsed() / calls;
        let started = std::time::Instant::now();
        for index in 0..calls {
            receipts_seen(&conn, "item.updated", &event(&format!("i{index}"), 3)).unwrap();
        }
        let settled = started.elapsed() / calls;
        let started = std::time::Instant::now();
        let removals = removal_receipts(&conn).unwrap();
        let read = started.elapsed();
        assert_eq!(removals.len(), rows.div_ceil(2));
        println!(
            "{rows} receipts: keep one {kept:?}, settle one {settled:?}, read the removals {read:?}"
        );
    }

    #[test]
    fn an_anchor_keeps_the_print_of_the_event_it_names() {
        let conn = testing::conn();
        assert_eq!(anchor(&conn).unwrap(), None);
        let print = event_print("item.updated", &event("a", 2));
        set_anchor(&conn, "17", &print).unwrap();
        assert_eq!(anchor(&conn).unwrap(), Some((17, print.clone())));
        assert_ne!(print, event_print("item.updated", &event("a", 3)));
        assert_ne!(print, event_print("item.trashed", &event("a", 2)));
        forget_anchor(&conn).unwrap();
        assert_eq!(anchor(&conn).unwrap(), None);
    }

    fn row(conn: &Connection, id: &str, state: &str) {
        row_at(conn, id, state, "2026-01-01T00:00:00Z");
    }

    fn row_at(conn: &Connection, id: &str, state: &str, updated_at: &str) {
        let item = testing::wire_item(id, "core.note", state, updated_at, serde_json::json!({}));
        store::upsert_item(conn, &item, None, &Default::default()).unwrap();
    }

    fn removal(conn: &Connection, id: &str, updated_at: Option<&str>) {
        let write_id = format!("delete {id}");
        keep(
            conn,
            &write_id,
            Subject::Item,
            id,
            Some(1),
            updated_at,
            true,
            now_millis(),
        )
        .unwrap();
    }

    fn reach_catalog(conn: &Connection) {
        let edge_type = |id: &str, mode: &str| {
            serde_json::json!({ "id": id, "label": id, "reverse_label": id,
                "cardinality": "many-to-many", "from_type_constraints": ["*"],
                "to_type_constraints": ["*"], "cascade_on_delete": mode,
                "property_schema": {}, "written_from": "from" })
        };
        let catalog = marfa_rules::wire::WireCatalog {
            types: Vec::new(),
            edge_types: vec![
                edge_type("holds", "cascade"),
                edge_type("part-of", "with-hosts"),
                edge_type("cites", "orphan"),
            ],
        };
        store::replace_catalog(conn, &catalog).unwrap();
    }

    fn link(conn: &Connection, from: &str, edge_type: &str, to: &str) {
        let id = format!("{from} {edge_type} {to}");
        store::upsert_edge(conn, &testing::wire_edge(&id, from, to, edge_type)).unwrap();
    }

    #[test]
    fn a_trash_reaches_out_of_the_bin_through_cascades_and_parts_at_any_depth() {
        let conn = testing::conn();
        reach_catalog(&conn);
        for (id, state) in [
            ("deep", "trashed"),
            ("deep-child", "trashed"),
            ("deep-grandchild", "active"),
            ("taken", "trashed"),
            ("taken-child", "trashed"),
            ("taken-part", "trashed"),
            ("host", "trashed"),
            ("part", "archived"),
            ("citing", "trashed"),
            ("cited", "active"),
            ("unheld", "trashed"),
            ("asked-back", "trashed"),
            ("asked-back-child", "trashed"),
            ("unlinked", "trashed"),
            ("unlinked-child", "active"),
            ("looped", "trashed"),
            ("looped-child", "trashed"),
        ] {
            row(&conn, id, state);
        }
        for (from, edge_type, to) in [
            ("deep", "holds", "deep-child"),
            ("deep-child", "holds", "deep-grandchild"),
            ("taken", "holds", "taken-child"),
            ("taken-part", "part-of", "taken"),
            ("part", "part-of", "host"),
            ("citing", "cites", "cited"),
            ("unheld", "holds", "not-held"),
            ("asked-back", "holds", "asked-back-child"),
            ("looped", "holds", "looped-child"),
            ("looped-child", "holds", "looped"),
        ] {
            link(&conn, from, edge_type, to);
        }
        hold_copy(&conn).unwrap();
        // The fill of a server restored to before every trash, with an edge nothing set aside.
        for item in held_back(&conn).unwrap().0 {
            row(&conn, &item.id, "active");
        }
        link(&conn, "unlinked", "holds", "unlinked-child");
        queued(&conn, WriteKind::RestoreItem, "asked-back-child", None);

        let roots = [
            "deep",
            "taken",
            "host",
            "citing",
            "unheld",
            "asked-back",
            "unlinked",
            "looped",
        ];
        let mut reaching: Vec<String> = reaching_out_of_bin(&conn, &roots)
            .unwrap()
            .into_iter()
            .collect();
        reaching.sort();
        assert_eq!(
            reaching,
            ["asked-back", "deep", "host", "unheld", "unlinked"]
        );
    }

    #[test]
    fn this_devices_own_delete_took_what_the_copy_never_saw_come_back() {
        let conn = testing::conn();
        reach_catalog(&conn);
        let before = "2026-01-01T00:00:00Z";
        let after = "2026-03-01T00:00:00Z";
        for (id, state, at) in [
            ("own", "trashed", before),
            ("own-child", "active", before),
            ("own-part", "archived", before),
            ("own-binned", "trashed", after),
            ("back", "trashed", before),
            ("back-child", "active", after),
            ("untimed", "trashed", before),
            ("untimed-child", "active", after),
            ("asked", "trashed", before),
            ("asked-child", "trashed", before),
            ("named", "trashed", before),
            ("other", "trashed", before),
        ] {
            row_at(&conn, id, state, at);
        }
        for (from, edge_type, to) in [
            ("own", "holds", "own-child"),
            ("own-part", "part-of", "own"),
            ("own", "holds", "own-binned"),
            ("own", "holds", "own-unheld"),
            ("back", "holds", "back-child"),
            ("untimed", "holds", "untimed-child"),
            ("asked", "holds", "asked-child"),
            ("named", "holds", "named-unheld"),
            ("other", "holds", "other-unheld"),
        ] {
            link(&conn, from, edge_type, to);
        }
        let deleted = "2026-02-01T00:00:00Z";
        for id in ["own", "back", "asked", "named"] {
            removal(&conn, id, Some(deleted));
        }
        removal(&conn, "untimed", None);
        store::note_trash_scope(&conn, "named", WriteKind::TrashNamedItem).unwrap();
        hold_copy(&conn).unwrap();
        for item in held_back(&conn).unwrap().0 {
            row(&conn, &item.id, "active");
        }
        queued(&conn, WriteKind::RestoreItem, "asked-child", None);

        let roots = ["own", "back", "untimed", "asked", "named", "other"];
        let mut reaching: Vec<String> = reaching_out_of_bin(&conn, &roots)
            .unwrap()
            .into_iter()
            .collect();
        reaching.sort();
        assert_eq!(reaching, ["asked", "back", "named", "other"]);
    }

    #[test]
    fn a_copy_set_aside_in_part_judges_what_it_did_not_set_aside_by_the_filled_row() {
        let conn = testing::conn();
        reach_catalog(&conn);
        let deleted = "2026-02-01T00:00:00Z";
        for (id, state, at) in [
            ("own", "trashed", deleted),
            ("own-back", "active", "2026-03-01T00:00:00Z"),
            ("taken", "trashed", deleted),
            ("taken-child", "trashed", deleted),
            ("edited", "active", "2026-03-02T00:00:00Z"),
        ] {
            row_at(&conn, id, state, at);
        }
        link(&conn, "own", "holds", "own-back");
        link(&conn, "taken", "holds", "taken-child");
        removal(&conn, "own", Some(deleted));
        removal(&conn, "taken", Some(deleted));
        conn.execute("UPDATE answer_receipts SET seen = 1", [])
            .unwrap();
        keep(
            &conn,
            "edit edited",
            Subject::Item,
            "edited",
            Some(2),
            None,
            false,
            now_millis(),
        )
        .unwrap();
        hold_unseen(&conn).unwrap();
        let set_aside: Vec<String> = held_back(&conn)
            .unwrap()
            .0
            .into_iter()
            .map(|item| item.id)
            .collect();
        assert_eq!(set_aside, ["edited"]);

        let reaching: Vec<String> = reaching_out_of_bin(&conn, &["own", "taken"])
            .unwrap()
            .into_iter()
            .collect();
        assert_eq!(reaching, ["own"]);
    }

    #[test]
    fn a_trash_another_client_made_after_this_devices_delete_is_judged_as_any_other() {
        let conn = testing::conn();
        reach_catalog(&conn);
        let deleted = "2026-02-01T00:00:00Z";
        row_at(&conn, "again", "trashed", "2026-03-01T00:00:00Z");
        row_at(&conn, "own", "trashed", deleted);
        link(&conn, "again", "holds", "again-unheld");
        link(&conn, "own", "holds", "own-unheld");
        removal(&conn, "again", Some(deleted));
        removal(&conn, "own", Some(deleted));
        hold_copy(&conn).unwrap();
        for item in held_back(&conn).unwrap().0 {
            row(&conn, &item.id, "active");
        }

        let reaching: Vec<String> = reaching_out_of_bin(&conn, &["again", "own"])
            .unwrap()
            .into_iter()
            .collect();
        assert_eq!(reaching, ["again"]);
    }
}
