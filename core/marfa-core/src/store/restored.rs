use std::collections::{BTreeSet, HashSet};

use super::Cached;
use super::queue::{untaken_create_for_edge, untaken_creates_for_item};
use super::rows::WAITING;
use super::stamps::{Stamp, beneath_edge, beneath_item, stamp};
use super::time::now_millis;
use super::verdicts::RECEIPT_PENDING;
use crate::error::CoreError;
use crate::model::{
    BlockedReason, Edge, Item, ItemState, QueuedWrite, Subject, Verdict, WriteKind,
};
use crate::wire::EventPayload;
use rusqlite::{Connection, OptionalExtension, params};

/// `device/receipt-shown-kept`.
const SHOWN_KEPT_MILLIS: i64 = 30 * 24 * 60 * 60 * 1000;

/// The earliest `answered_at` a receipt an event or a read has shown is kept from; one none has shown is kept however old (`device/receipt-unshown-kept`).
pub(crate) fn shown_floor(now: i64) -> i64 {
    now.saturating_sub(SHOWN_KEPT_MILLIS)
}

/// Whether a receipt of `table` is kept, against [`shown_floor`] bound at `?{shown}`.
pub(crate) fn kept(table: &str, shown: usize) -> String {
    format!("({table}.seen = 0 OR {table}.answered_at >= ?{shown})")
}

/// What [`kept`] lets go, with the same parameter.
pub(crate) fn not_kept(table: &str, shown: usize) -> String {
    format!("({table}.seen = 1 AND {table}.answered_at < ?{shown})")
}

/// What a write was made from (`device/receipt-keeps-base`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Base {
    Absent,
    Proven { version: i64, fingerprint: String },
    Unproven,
}

impl Base {
    pub(crate) fn proven(&self) -> Option<(i64, &str)> {
        match self {
            Base::Proven {
                version,
                fingerprint,
            } => Some((*version, fingerprint)),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Receipt {
    pub(crate) write_id: String,
    pub(crate) subject: Subject,
    pub(crate) id: String,
    pub(crate) version: Option<i64>,
    pub(crate) updated_at: Option<String>,
    pub(crate) known_at_send: Option<String>,
    pub(crate) removal: bool,
    pub(crate) answered_at: i64,
    pub(crate) seen: bool,
    pub(crate) fingerprint: Option<String>,
    pub(crate) kind: Option<WriteKind>,
    pub(crate) base: Base,
}

impl Receipt {
    pub(crate) fn stamp(&self) -> Option<Stamp> {
        Some(Stamp {
            version: self.version?,
            updated_at: self.changed_at().unwrap_or_default().to_string(),
        })
    }

    /// The server's time of the change, or for a removal it gave none, the latest one known to come before it (`device/receipt-bin-time`).
    pub(crate) fn changed_at(&self) -> Option<&str> {
        self.updated_at.as_deref().or(self.known_at_send.as_deref())
    }

    /// A restore or a transition moves no version, so it keeps the state it set alone.
    pub(crate) fn moves_state(&self) -> bool {
        matches!(
            self.kind,
            Some(WriteKind::RestoreItem | WriteKind::TransitionItem)
        )
    }

    /// The version and fingerprint the answer gave, where it gave both.
    pub(crate) fn answered(&self) -> Option<(i64, &str)> {
        Some((self.version?, self.fingerprint.as_deref()?))
    }

    /// `answered`, for a write that made the version rather than kept it.
    pub(crate) fn content_answered(&self) -> Option<(i64, &str)> {
        if self.moves_state() || self.removal {
            return None;
        }
        self.answered()
    }
}

pub(super) fn subject_name(subject: Subject) -> &'static str {
    match subject {
        Subject::Item => "item",
        Subject::Edge => "edge",
    }
}

pub(super) fn subject_named(name: &str) -> Result<Subject, CoreError> {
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
    if matches!(row.kind, WriteKind::CreateItem | WriteKind::UpdateItem)
        && let Some(item) = answered.as_ref().and_then(|answered| answered.get("item"))
    {
        super::note_fingerprint_answered(
            conn,
            item.get("fingerprint")
                .is_some_and(|print| print.is_string()),
        )?;
    }
    let named = |key: &str| answered_row(answered.as_ref()?.get(key)?, key);
    let binned = moved_to(row) == Some(ItemState::Trashed.as_str());
    let (subject, id, version, updated_at, removal, fingerprint) = match row.kind {
        WriteKind::CreateItem
        | WriteKind::UpdateItem
        | WriteKind::RestoreItem
        | WriteKind::TransitionItem => match named("item") {
            Some((id, version, at, print)) => (Subject::Item, id, Some(version), at, binned, print),
            None => return Ok(()),
        },
        WriteKind::CreateEdge | WriteKind::UpdateEdge => match named("edge") {
            Some((id, version, at, print)) => (Subject::Edge, id, Some(version), at, false, print),
            None => return Ok(()),
        },
        WriteKind::DeleteItem | WriteKind::TrashNamedItem => match (&row.item_id, row.base_version)
        {
            (Some(id), Some(version)) => (
                Subject::Item,
                id.clone(),
                Some(version),
                shown_in_bin(conn, id)?,
                true,
                None,
            ),
            _ => return Ok(()),
        },
        WriteKind::DeleteEdge => match &row.edge_id {
            Some(id) => (Subject::Edge, id.clone(), None, None, true, None),
            None => return Ok(()),
        },
        WriteKind::AddTag | WriteKind::RemoveTag | WriteKind::ReplaceTags => {
            return super::fill_aside::take_tags(conn, row);
        }
        _ => return Ok(()),
    };
    let base = if matches!(row.kind, WriteKind::CreateItem | WriteKind::CreateEdge) {
        Base::Absent
    } else {
        match (
            row.base_version,
            super::queue::base_fingerprint(conn, &row.id)?,
        ) {
            (Some(version), Some(fingerprint)) => Base::Proven {
                version,
                fingerprint,
            },
            _ => Base::Unproven,
        }
    };
    let now = now_millis();
    let_go_of_old(conn, now)?;
    let created_at = answered.as_ref().and_then(|answered| {
        answered
            .get(subject_name(subject))?
            .get("created_at")?
            .as_str()
    });
    let content = matches!(
        row.kind,
        WriteKind::CreateItem
            | WriteKind::UpdateItem
            | WriteKind::CreateEdge
            | WriteKind::UpdateEdge
    );
    let shown = match version {
        Some(version) if !removal => {
            let acknowledged = answered
                .as_ref()
                .and_then(|answered| answered.get("acknowledged"))
                == Some(&serde_json::Value::Bool(true));
            event_taken(
                conn,
                &Taken {
                    subject,
                    id: &id,
                    created_at,
                    version,
                    fingerprint: fingerprint.as_deref().filter(|_| content),
                },
                now,
            )? || (content
                && acknowledged
                && held_as_shown(conn, subject, &id, version, fingerprint.as_deref())?)
        }
        _ => false,
    };
    if row.kind == WriteKind::RestoreItem || (moved_to(row).is_some() && !binned) {
        conn.prepare_cached(
            "DELETE FROM answer_receipts WHERE subject = ?1 AND id = ?2 AND removal = 1",
        )?
        .execute(params![subject_name(subject), id])?;
    }
    keep(
        conn,
        &Kept {
            write_id: &row.id,
            subject,
            id: &id,
            version,
            updated_at: updated_at.as_deref(),
            removal,
            fingerprint: fingerprint.as_deref(),
            kind: Some(row.kind),
            body: Some(&row.body.to_string()),
            base: &base,
            seen: shown,
            conflicted_copy_id: row.conflicted_copy_id.as_deref(),
        },
        now,
    )?;
    super::fill_aside::take_answer(conn, row, subject, &id, removal, answered.as_ref())?;
    let_go_of_events(conn, now, subject, &id)
}

// A held stream can bring the move before its answer.
fn shown_in_bin(conn: &Connection, id: &str) -> Result<Option<String>, CoreError> {
    Ok(conn
        .query_row_cached(
            "SELECT row ->> 'updated_at' FROM beneath
              WHERE subject = 'item' AND id = ?1
                AND CASE WHEN json_valid(row) THEN row ->> 'state' END = 'trashed'",
            [id],
            |row| row.get(0),
        )
        .optional()?
        .flatten())
}

// No event follows an answer that changed nothing (`versions/unchanged-silent`), so the row the copy holds shows it, where the stream brought that row. An edge's earlier write is not read once a later one followed it, so one still unshown keeps this one unshown too.
fn held_as_shown(
    conn: &Connection,
    subject: Subject,
    id: &str,
    version: i64,
    fingerprint: Option<&str>,
) -> Result<bool, CoreError> {
    if fingerprint.is_none()
        || !holds_content(conn, subject, id, version, fingerprint)
        || filling(conn)?
        || super::meta_get(conn, &read_ahead(subject, id))?.is_some()
    {
        return Ok(false);
    }
    Ok(receipts_where(
        conn,
        "WHERE subject = ?1 AND id = ?2 AND seen = 0 LIMIT 1",
        params![subject_name(subject), id],
    )?
    .is_empty())
}

// A damaged row the copy cannot read holds nothing a fingerprint proves, and must not stop the read that repairs it.
fn holds_content(
    conn: &Connection,
    subject: Subject,
    id: &str,
    version: i64,
    fingerprint: Option<&str>,
) -> bool {
    held_print(conn, subject, id, version).is_ok_and(|held| held.as_deref() == fingerprint)
}

const READ_AHEAD: &str = "read_ahead/";

pub(crate) fn read_ahead(subject: Subject, id: &str) -> String {
    format!("{READ_AHEAD}{}/{id}", subject_name(subject))
}

fn filling(conn: &Connection) -> Result<bool, CoreError> {
    Ok(!super::hydration_complete(conn)? || super::refilling(conn)?)
}

// Notes a row that a read or an answer gave and the copy does not hold as it is, until the stream is known to have passed it. A fill notes none: it ends by comparing the copy with the server.
pub(super) fn note_read_ahead(
    conn: &Connection,
    subject: Subject,
    id: &str,
    (version, updated_at): (i64, &str),
    fingerprint: impl FnOnce() -> Option<String>,
) -> Result<(), CoreError> {
    let unmoved = stamp(conn, subject, id)?
        .is_some_and(|held| held.version == version && held.updated_at == updated_at);
    if filling(conn)?
        || (unmoved && holds_content(conn, subject, id, version, fingerprint().as_deref()))
    {
        return Ok(());
    }
    super::meta_set(
        conn,
        &read_ahead(subject, id),
        &format!("{version} {}", now_millis()),
    )
}

pub(crate) fn note_item_read(
    conn: &Connection,
    item: &crate::wire::WireItem,
) -> Result<(), CoreError> {
    let at = (item.version, item.updated_at.as_str());
    note_read_ahead(conn, Subject::Item, &item.id, at, || item.fingerprint())
}

fn read_ahead_at(noted: &str) -> Option<(i64, i64)> {
    let (version, at) = noted.split_once(' ')?;
    Some((version.parse().ok()?, at.parse().ok()?))
}

fn read_ahead_reached(
    conn: &Connection,
    subject: Subject,
    id: &str,
    version: i64,
) -> Result<(), CoreError> {
    let key = read_ahead(subject, id);
    let reached = super::meta_get(conn, &key)?
        .and_then(|noted| read_ahead_at(&noted))
        .is_some_and(|(noted, _)| version >= noted);
    // The events a fill takes can be a restored server's, and the comparison that ends it asks which rows were read ahead.
    if reached && !filling(conn)? {
        super::meta_delete(conn, &key)?;
    }
    Ok(())
}

// Lets go of each row read before a stream that took every event to its head was asked for.
pub(crate) fn read_ahead_passed(conn: &Connection, opened: i64) -> Result<(), CoreError> {
    for (row, noted) in super::meta_under(conn, READ_AHEAD)? {
        if read_ahead_at(&noted).is_none_or(|(_, at)| at < opened) {
            super::meta_delete(conn, &format!("{READ_AHEAD}{row}"))?;
        }
    }
    Ok(())
}

/// A row an event carried or an answer gave; `fingerprint` is `None` for an answer no content event shows.
struct Taken<'a> {
    subject: Subject,
    id: &'a str,
    created_at: Option<&'a str>,
    version: i64,
    fingerprint: Option<&'a str>,
}

/// `device/receipt-event-taken-first`.
fn event_taken(conn: &Connection, answer: &Taken<'_>, now: i64) -> Result<bool, CoreError> {
    Ok(conn
        .prepare_cached(
            "SELECT 1 FROM events_taken
              WHERE subject = ?1 AND id = ?2 AND taken_at >= ?3
                AND created_at = ?4
                AND (version = ?5 AND fingerprint = ?6 OR ?6 IS NULL AND removal = 1 AND version >= ?5)",
        )?
        .query_row(
            params![
                subject_name(answer.subject),
                answer.id,
                shown_floor(now),
                answer.created_at,
                answer.version,
                answer.fingerprint,
            ],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

fn take_event(
    conn: &Connection,
    event: &Taken<'_>,
    source_id: Option<&str>,
    removal: bool,
) -> Result<(), CoreError> {
    let Some(created_at) = event.created_at else {
        return Ok(());
    };
    if !sent_write_waits(conn, event.subject, event.id, source_id)? {
        return Ok(());
    }
    let now = now_millis();
    conn.prepare_cached(
        "INSERT INTO events_taken (subject, id, created_at, version, removal, fingerprint, taken_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
         ON CONFLICT (subject, id, created_at, version, removal) DO UPDATE SET
           fingerprint = excluded.fingerprint, taken_at = excluded.taken_at",
    )?
    .execute(params![
        subject_name(event.subject),
        event.id,
        created_at,
        event.version,
        removal,
        event.fingerprint,
        now
    ])?;
    let_go_of_old_events(conn, now)
}

/// Takes each edge a fill brought as an event of a sent write to it that waits for its answer: the write's own is behind the cursor the fill left, and an edge has no history to show it.
pub(crate) fn take_filled_edges(conn: &Connection) -> Result<(), CoreError> {
    let waiting: Vec<String> = conn
        .prepare_cached(&format!(
            "SELECT DISTINCT edge_id FROM queue WHERE edge_id IS NOT NULL AND sent = 1 AND {WAITING}"
        ))?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    for id in waiting {
        if let Some(edge) = beneath_edge(conn, &id)? {
            take_event(
                conn,
                &Taken {
                    subject: Subject::Edge,
                    id: &id,
                    created_at: Some(&edge.created_at),
                    version: edge.version,
                    fingerprint: Some(&edge.fingerprint()),
                },
                None,
                false,
            )?;
        }
    }
    Ok(())
}

// A create under a natural key can land on an item of another ID, which only the key tells.
const KEYED_CREATES: &str = "SELECT payload ->> 'source_id' FROM queue INDEXED BY queue_sent_seq
  WHERE last_sent_seq > 0 AND sent = 1 AND kind = 'create_item'";

// An edit sent to be kept as a conflicted copy names the item it was made of. Its recovery names the copy, until the answer.
const COPIES_SENT: &str = "SELECT copy_id FROM recoveries CROSS JOIN queue ON queue.id = write_id
  WHERE phase = 'copy' AND sent = 1 AND kind = 'update_item'";

/// Finds a sent write to the row `?1` that waits for its answer, one that makes it, or a create under its `source_id`, `?2`.
pub(super) fn sent_write_waiting(subject: Subject) -> String {
    let column = match subject {
        Subject::Item => "item_id",
        Subject::Edge => "edge_id",
    };
    format!(
        "SELECT 1 FROM queue WHERE {column} = ?1 AND sent = 1 AND {WAITING}
         UNION ALL {KEYED_CREATES} AND {WAITING}
           AND ?2 IS NOT NULL AND payload ->> 'source_id' = ?2
         UNION ALL {COPIES_SENT} AND {WAITING} AND copy_id = ?1
         LIMIT 1"
    )
}

fn sent_write_waits(
    conn: &Connection,
    subject: Subject,
    id: &str,
    source_id: Option<&str>,
) -> Result<bool, CoreError> {
    Ok(conn
        .prepare_cached(&sent_write_waiting(subject))?
        .query_row(params![id, source_id], |_| Ok(()))
        .optional()?
        .is_some())
}

fn let_go_of_old_events(conn: &Connection, now: i64) -> Result<(), CoreError> {
    conn.prepare_cached("DELETE FROM events_taken WHERE taken_at < ?1")?
        .execute([shown_floor(now)])?;
    Ok(())
}

fn let_go_of_events(
    conn: &Connection,
    now: i64,
    subject: Subject,
    id: &str,
) -> Result<(), CoreError> {
    let_go_of_old_events(conn, now)?;
    if !sent_write_waits(conn, subject, id, None)? {
        conn.prepare_cached("DELETE FROM events_taken WHERE subject = ?1 AND id = ?2")?
            .execute(params![subject_name(subject), id])?;
    }
    Ok(())
}

/// The id, version, time and fingerprint an answer gives a row. The fingerprint is
/// computed from the content where the answer carries it whole, as the copy's is.
fn answered_row(
    row: &serde_json::Value,
    key: &str,
) -> Option<(String, i64, Option<String>, Option<String>)> {
    let computed = match key {
        "item" => serde_json::from_value::<crate::wire::WireItem>(row.clone())
            .ok()
            .and_then(|item| item.fingerprint()),
        _ => serde_json::from_value::<crate::wire::WireEdge>(row.clone())
            .ok()
            .map(|edge| edge.fingerprint()),
    };
    Some((
        row.get("id")?.as_str()?.to_string(),
        row.get("version")?.as_i64()?,
        row.get("updated_at")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string),
        computed.or_else(|| {
            row.get("fingerprint")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        }),
    ))
}

struct Kept<'a> {
    write_id: &'a str,
    subject: Subject,
    id: &'a str,
    version: Option<i64>,
    updated_at: Option<&'a str>,
    removal: bool,
    fingerprint: Option<&'a str>,
    kind: Option<WriteKind>,
    body: Option<&'a str>,
    base: &'a Base,
    seen: bool,
    conflicted_copy_id: Option<&'a str>,
}

fn keep(conn: &Connection, kept: &Kept<'_>, now: i64) -> Result<(), CoreError> {
    let (base, base_version, base_fingerprint) = match kept.base {
        Base::Absent => ("absent", None, None),
        Base::Proven {
            version,
            fingerprint,
        } => ("proven", Some(*version), Some(fingerprint.as_str())),
        Base::Unproven => ("unproven", None, None),
    };
    conn.prepare_cached(
        "INSERT INTO answer_receipts (write_id, subject, id, version, updated_at, removal, answered_at, seen,
                                      fingerprint, kind, body, base, base_version, base_fingerprint,
                                      conflicted_copy_id, known_at_send)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?14, ?8, ?9, ?10, ?11, ?12, ?13, ?15,
                 (SELECT known_at_send FROM queue WHERE id = ?1))
         ON CONFLICT (write_id) DO UPDATE SET
           subject = excluded.subject, id = excluded.id, version = excluded.version,
           updated_at = excluded.updated_at, removal = excluded.removal,
           answered_at = excluded.answered_at, seen = excluded.seen, fingerprint = excluded.fingerprint,
           kind = excluded.kind, body = excluded.body, base = excluded.base,
           base_version = excluded.base_version, base_fingerprint = excluded.base_fingerprint,
           conflicted_copy_id = excluded.conflicted_copy_id,
           known_at_send = excluded.known_at_send",
    )?
    .execute(params![
        kept.write_id,
        subject_name(kept.subject),
        kept.id,
        kept.version,
        kept.updated_at,
        kept.removal,
        now,
        kept.fingerprint,
        kept.kind.map(WriteKind::as_str),
        kept.body,
        base,
        base_version,
        base_fingerprint,
        kept.seen,
        kept.conflicted_copy_id,
    ])?;
    Ok(())
}

/// The fingerprint of `version` of a row as the copy holds it, or as the server answered this device's own write at it.
pub(crate) fn fingerprint_at(
    conn: &Connection,
    subject: Subject,
    id: &str,
    version: i64,
) -> Result<Option<String>, CoreError> {
    match held_print(conn, subject, id, version)? {
        Some(held) => Ok(Some(held)),
        None => receipt_fingerprint(conn, subject, id, version),
    }
}

fn held_print(
    conn: &Connection,
    subject: Subject,
    id: &str,
    version: i64,
) -> Result<Option<String>, CoreError> {
    Ok(match subject {
        Subject::Item => match beneath_item(conn, id)? {
            Some(item) => Some(item),
            None => super::reads::items_by_ids(conn, std::slice::from_ref(&id.to_string()))?.pop(),
        }
        .filter(|item| item.version == version)
        .and_then(|item| item.fingerprint()),
        Subject::Edge => match beneath_edge(conn, id)? {
            Some(edge) => Some(edge),
            None => super::reads::edge_by_id(conn, id)?,
        }
        .filter(|edge| edge.version == version)
        .map(|edge| edge.fingerprint()),
    })
}

/// The fingerprint the server answered this device's own write at `version` with.
pub(crate) fn receipt_fingerprint(
    conn: &Connection,
    subject: Subject,
    id: &str,
    version: i64,
) -> Result<Option<String>, CoreError> {
    Ok(conn
        .prepare_cached(
            "SELECT fingerprint FROM answer_receipts
              WHERE subject = ?1 AND id = ?2 AND version = ?3 AND removal = 0
                AND fingerprint IS NOT NULL
              ORDER BY answered_at DESC LIMIT 1",
        )?
        .query_row(params![subject_name(subject), id, version], |row| {
            row.get(0)
        })
        .optional()?)
}

fn let_go_of_old(conn: &Connection, now: i64) -> Result<(), CoreError> {
    conn.prepare_cached(&format!(
        "DELETE FROM answer_receipts WHERE {}",
        not_kept("answer_receipts", 1)
    ))?
    .execute([shown_floor(now)])?;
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
    keep(
        conn,
        &Kept {
            write_id: &write_id,
            subject,
            id,
            version: None,
            updated_at: None,
            removal: false,
            fingerprint: None,
            kind: None,
            body: None,
            base: &Base::Unproven,
            seen: false,
            conflicted_copy_id: None,
        },
        now,
    )?;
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
                          OR later.verdict IN ('accepted', 'merged', 'blocked', 'dead')
                          OR (later.verdict = 'refused' AND later.reason = 'item_not_found'
                              AND later.kind <> 'create_edge')))
                AND NOT EXISTS (
                  SELECT 1 FROM answer_receipts AS answered JOIN items ON items.id = answered.id
                   WHERE answered.write_id = removal.id
                     AND items.restored_at > coalesce(answered.updated_at, answered.known_at_send))
              LIMIT 1"
        ))?
        .query_row(params![id], |_| Ok(()))
        .optional()?
        .is_some();
    if removing
        || super::marks::removal_marked(conn, subject, id)?
        || super::reach::left_by_a_sweep(conn, subject, id)?
    {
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
    let life = life_before(conn, kind, payload)?;
    receipts_seen_in(conn, kind, payload, life.as_deref())
}

pub(crate) fn removes_row(kind: &str) -> bool {
    kind == "item.purged" || kind == "edge.deleted"
}

// Read before the event is applied, which removes the row.
pub(crate) fn life_before(
    conn: &Connection,
    kind: &str,
    payload: &EventPayload,
) -> Result<Option<String>, CoreError> {
    match (&payload.rows, &payload.item, &payload.edge) {
        (None, Some(item), _) => life_of(conn, kind, Subject::Item, &item.id),
        (None, None, Some(edge)) => life_of(conn, kind, Subject::Edge, &edge.id),
        _ => Ok(None),
    }
}

fn life_of(
    conn: &Connection,
    kind: &str,
    subject: Subject,
    id: &str,
) -> Result<Option<String>, CoreError> {
    if !removes_row(kind) {
        return Ok(None);
    }
    match subject {
        Subject::Item => Ok(match held_row::<Item>(conn, Subject::Item, id)? {
            Some(held) => Some(held.created_at),
            None => match beneath_item(conn, id)? {
                Some(beneath) => Some(beneath.created_at),
                None => super::reads::items_by_ids(conn, &[id.to_string()])?
                    .pop()
                    .map(|copy| copy.created_at),
            },
        }),
        Subject::Edge => Ok(match held_row::<Edge>(conn, Subject::Edge, id)? {
            Some(held) => Some(held.created_at),
            None => match beneath_edge(conn, id)? {
                Some(beneath) => Some(beneath.created_at),
                None => super::reads::edge_by_id(conn, id)?.map(|copy| copy.created_at),
            },
        }),
    }
}

pub(crate) fn receipts_seen_in(
    conn: &Connection,
    kind: &str,
    payload: &EventPayload,
    life: Option<&str>,
) -> Result<(), CoreError> {
    if let Some(rows) = &payload.rows {
        return crate::restored_rows::seen_by(conn, rows);
    }
    match CarriedRow::of(kind, payload) {
        Some(row) => row_seen(conn, &row, life, false),
        None => Ok(()),
    }
}

fn row_seen(
    conn: &Connection,
    row: &CarriedRow,
    life: Option<&str>,
    whole_log: bool,
) -> Result<(), CoreError> {
    read_ahead_reached(conn, row.subject, &row.id, row.version)?;
    let gone = removes_row(&row.kind);
    if gone || row.fingerprint.is_some() {
        take_event(
            conn,
            &Taken {
                subject: row.subject,
                id: &row.id,
                created_at: Some(&row.created_at),
                version: row.version,
                fingerprint: row.fingerprint.as_deref(),
            },
            row.source_id.as_deref(),
            gone,
        )?;
    }
    if row.subject == Subject::Item {
        judge_after(conn, &row.id, gone)?;
        if gone {
            copy_purged(conn, &row.id)?;
        }
    }
    for receipt in shown_to(conn, row, life, whole_log)? {
        if receipt.removal {
            conn.prepare_cached(
                "UPDATE answer_receipts SET seen = 1, updated_at = ?2
                  WHERE write_id = ?1 AND seen = 0",
            )?
            .execute(params![receipt.write_id, row.updated_at])?;
        } else {
            mark_seen(conn, &receipt.write_id)?;
        }
    }
    Ok(())
}

/// The row of an item or edge event, without its content: a log can hold any number of events of one row.
pub(crate) struct CarriedRow {
    kind: String,
    subject: Subject,
    id: String,
    version: i64,
    updated_at: String,
    created_at: String,
    fingerprint: Option<String>,
    source_id: Option<String>,
}

impl CarriedRow {
    pub(crate) fn of(kind: &str, payload: &EventPayload) -> Option<Self> {
        let kind = kind.to_string();
        match (&payload.item, &payload.edge) {
            (Some(item), _) => Some(CarriedRow {
                kind,
                subject: Subject::Item,
                id: item.id.clone(),
                version: item.version,
                updated_at: item.updated_at.clone(),
                created_at: item.created_at.clone(),
                fingerprint: item.fingerprint(),
                source_id: item.source_id.clone(),
            }),
            (None, Some(edge)) => Some(CarriedRow {
                kind,
                subject: Subject::Edge,
                id: edge.id.clone(),
                version: edge.version,
                updated_at: edge.updated_at.clone(),
                created_at: edge.created_at.clone(),
                fingerprint: Some(edge.fingerprint()),
                source_id: None,
            }),
            (None, None) => None,
        }
    }
}

/// Records what an event of the log shows, read on from the copy's cursor to the head.
pub(crate) fn logged_seen(conn: &Connection, row: &CarriedRow) -> Result<(), CoreError> {
    let life = life_of(conn, &row.kind, row.subject, &row.id)?;
    // Such a log holds each move this device made at its own time, so a later one at the same version is another client's.
    row_seen(conn, row, life.as_deref(), !in_folder(conn)?)
}

/// The items and edges of each answer no event has shown and of each write that waits for its answer, by ID or by the `source_id` of a create.
pub(crate) fn asked_of_the_log(conn: &Connection) -> Result<HashSet<String>, CoreError> {
    let asked = conn
        .prepare_cached(&format!(
            "SELECT id FROM answer_receipts WHERE seen = 0
             UNION SELECT coalesce(edge_id, item_id) FROM queue
              WHERE sent = 1 AND {WAITING} AND kind NOT IN ('write_rows', 'undo_rows')
             UNION {KEYED_CREATES} AND {WAITING}
             UNION {COPIES_SENT} AND {WAITING}"
        ))?
        .query_map([], |row| row.get(0))?
        .filter_map(Result::transpose)
        .collect::<Result<_, _>>()?;
    Ok(asked)
}

pub(crate) fn names_any(asked: &HashSet<String>, payload: &EventPayload) -> bool {
    match (&payload.item, &payload.edge) {
        (Some(item), _) => {
            asked.contains(&item.id)
                || item
                    .source_id
                    .as_ref()
                    .is_some_and(|key| asked.contains(key))
        }
        (None, Some(edge)) => asked.contains(&edge.id),
        (None, None) => false,
    }
}

/// The unseen receipts of an item or an edge that an event shows the server holds, recording nothing.
pub(crate) fn shown_by(
    conn: &Connection,
    kind: &str,
    payload: &EventPayload,
    life: Option<&str>,
) -> Result<Vec<Receipt>, CoreError> {
    match CarriedRow::of(kind, payload) {
        Some(row) => shown_to(conn, &row, life, false),
        None => Ok(Vec::new()),
    }
}

fn shown_to(
    conn: &Connection,
    row: &CarriedRow,
    life: Option<&str>,
    whole_log: bool,
) -> Result<Vec<Receipt>, CoreError> {
    let event = Stamp {
        version: row.version,
        updated_at: row.updated_at.clone(),
    };
    let gone = removes_row(&row.kind);
    let removed = gone || row.kind == "item.trashed";
    let shows = |receipt: &Receipt| {
        // `device/fingerprint-missing-compared`: a receipt kept with no fingerprint is shown by number and time.
        let at_or_after = receipt
            .stamp()
            .is_none_or(|taken| !taken.later_than(&event));
        if receipt.removal {
            // A move to the bin keeps the version, so another client's at the
            // same version is told from this device's own by its time: the
            // read after the removal, where one found the row in the bin.
            return removed
                && at_or_after
                && receipt.version.is_none_or(|over| row.version >= over);
        }
        // A purge can carry a restored server's row, or that of a life the ID had before.
        if gone && life.is_some_and(|held| held != row.created_at) {
            return false;
        }
        match receipt.answered() {
            Some((at, print)) => {
                at == row.version
                    && row.fingerprint.as_deref() == Some(print)
                    && (!receipt.moves_state()
                        || match whole_log {
                            true => receipt.updated_at.as_ref() == Some(&row.updated_at),
                            false => gone || at_or_after,
                        })
            }
            None if gone => receipt.version.is_none_or(|at| row.version >= at),
            None => at_or_after,
        }
    };
    let mut receipts = receipts_where(
        conn,
        "WHERE subject = ?1 AND id = ?2 AND seen = 0",
        params![subject_name(row.subject), row.id],
    )?;
    receipts.retain(shows);
    Ok(receipts)
}

fn held_row<T: serde::de::DeserializeOwned>(
    conn: &Connection,
    subject: Subject,
    id: &str,
) -> Result<Option<T>, CoreError> {
    let row: Option<String> = conn
        .prepare_cached("SELECT row FROM held_back WHERE subject = ?1 AND id = ?2")?
        .query_row(params![subject_name(subject), id], |row| row.get(0))
        .optional()?;
    Ok(match row {
        Some(row) => Some(serde_json::from_str(&row)?),
        None => None,
    })
}

pub(crate) fn held_item(conn: &Connection, id: &str) -> Result<Option<Item>, CoreError> {
    held_row(conn, Subject::Item, id)
}

pub(crate) fn held_edge(conn: &Connection, id: &str) -> Result<Option<Edge>, CoreError> {
    held_row(conn, Subject::Edge, id)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RowAt {
    created_at: String,
    version: i64,
    fingerprint: Option<String>,
}

impl RowAt {
    pub(crate) fn of_item(item: &Item) -> Self {
        Self {
            created_at: item.created_at.clone(),
            version: item.version,
            fingerprint: item.fingerprint(),
        }
    }

    pub(crate) fn of_edge(edge: &Edge) -> Self {
        Self {
            created_at: edge.created_at.clone(),
            version: edge.version,
            fingerprint: Some(edge.fingerprint()),
        }
    }

    pub(crate) fn carried(payload: &EventPayload) -> Option<Self> {
        match (&payload.item, &payload.edge) {
            (Some(item), _) => Some(Self {
                created_at: item.created_at.clone(),
                version: item.version,
                fingerprint: item.fingerprint(),
            }),
            (None, Some(edge)) => Some(Self {
                created_at: edge.created_at.clone(),
                version: edge.version,
                fingerprint: Some(edge.fingerprint()),
            }),
            (None, None) => None,
        }
    }

    // The clock orders nothing here.
    pub(crate) fn same_as(&self, other: &Self) -> bool {
        self.created_at == other.created_at
            && self.version == other.version
            && self.fingerprint.is_some()
            && self.fingerprint == other.fingerprint
    }
}

// A later version counts only where this row was shown at the held version and content first.
fn purged_as_held(held: &RowAt, purged: &RowAt, held_shown: bool) -> bool {
    held.same_as(purged)
        || (held_shown && held.created_at == purged.created_at && purged.version > held.version)
}

fn keeps_version(receipt: &Receipt) -> bool {
    !receipt.seen && (receipt.moves_state() || receipt.removal)
}

// A move of state or to the bin leaves the version and fingerprint as they were, so no frame shows it.
fn keeps_its_version(conn: &Connection, subject: Subject, id: &str) -> Result<bool, CoreError> {
    if version_keeping_held(conn)?.contains(&(subject_name(subject).to_string(), id.to_string())) {
        return Ok(true);
    }
    Ok(receipts_where(
        conn,
        "WHERE subject = ?1 AND id = ?2 AND seen = 0",
        params![subject_name(subject), id],
    )?
    .iter()
    .any(keeps_version))
}

fn version_keeping_held(conn: &Connection) -> Result<HashSet<(String, String)>, CoreError> {
    Ok(match super::meta_get(conn, META_KEEPS_VERSION)? {
        Some(held) => serde_json::from_str(&held)?,
        None => HashSet::new(),
    })
}

// Kept from when the row was set aside: a replayed event, the purge itself included, marks such a receipt seen first.
fn hold_version_keeping(conn: &Connection, receipts: &[Receipt]) -> Result<(), CoreError> {
    let mut held = version_keeping_held(conn)?;
    let before = held.len();
    held.extend(
        receipts
            .iter()
            .filter(|receipt| keeps_version(receipt))
            .map(|receipt| {
                (
                    subject_name(receipt.subject).to_string(),
                    receipt.id.clone(),
                )
            }),
    );
    if held.len() > before {
        super::meta_set(conn, META_KEEPS_VERSION, &serde_json::to_string(&held)?)?;
    }
    Ok(())
}

// `device/restored-purge-read`, `device/restored-purge-replayed`.
pub(crate) fn release_purged(
    conn: &Connection,
    kind: &str,
    payload: &EventPayload,
    held_shown: bool,
) -> Result<bool, CoreError> {
    let (subject, id, held) = match (kind, &payload.item, &payload.edge) {
        ("item.purged", Some(item), _) => (
            Subject::Item,
            &item.id,
            held_item(conn, &item.id)?.map(|held| RowAt::of_item(&held)),
        ),
        ("edge.deleted", _, Some(edge)) => (
            Subject::Edge,
            &edge.id,
            held_edge(conn, &edge.id)?.map(|held| RowAt::of_edge(&held)),
        ),
        _ => return Ok(false),
    };
    let released = match (held, RowAt::carried(payload)) {
        (Some(held), Some(purged)) => {
            purged_as_held(&held, &purged, held_shown) && !keeps_its_version(conn, subject, id)?
        }
        _ => false,
    };
    if released {
        conn.prepare_cached("DELETE FROM held_back WHERE subject = ?1 AND id = ?2")?
            .execute(params![subject_name(subject), id])?;
    }
    Ok(released)
}

pub(crate) fn mark_seen(conn: &Connection, write_id: &str) -> Result<(), CoreError> {
    conn.prepare_cached("UPDATE answer_receipts SET seen = 1 WHERE write_id = ?1")?
        .execute([write_id])?;
    Ok(())
}

/// An edge write a later write of this device was made from is held where that one is, so only the latest is read (`device/lost-edge-write`). In a folder, and where the later one's base is unproven, any later write to the edge tells.
pub(crate) fn edge_write_followed(conn: &Connection, receipt: &Receipt) -> Result<bool, CoreError> {
    if receipt.subject != Subject::Edge {
        return Ok(false);
    }
    Ok(conn
        .prepare_cached(
            "SELECT 1 FROM answer_receipts
              WHERE subject = 'edge' AND id = ?1 AND write_id <> ?2
                AND (answered_at > ?3 OR (answered_at = ?3 AND write_id > ?2))
                AND (?4 OR base IS NOT 'proven'
                     OR (base_version = ?5 AND base_fingerprint = ?6))
              LIMIT 1",
        )?
        .query_row(
            params![
                receipt.id,
                receipt.write_id,
                receipt.answered_at,
                in_folder(conn)?,
                receipt.version,
                receipt.fingerprint
            ],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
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
        "SELECT write_id, subject, id, version, updated_at, removal, answered_at, seen,
                fingerprint, kind, base, base_version, base_fingerprint, known_at_send
           FROM answer_receipts {clause}"
    ))?;
    let rows = statement
        .query_map(bound, |row| {
            Ok((
                (
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<i64>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, bool>(5)?,
                    row.get::<_, i64>(6)?,
                    row.get::<_, bool>(7)?,
                ),
                (
                    row.get::<_, Option<String>>(8)?,
                    row.get::<_, Option<String>>(9)?,
                    row.get::<_, Option<String>>(10)?,
                    row.get::<_, Option<i64>>(11)?,
                    row.get::<_, Option<String>>(12)?,
                    row.get::<_, Option<String>>(13)?,
                ),
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    rows.into_iter()
        .map(
            |(
                (write_id, subject, id, version, updated_at, removal, answered_at, seen),
                (fingerprint, kind, base, base_version, base_fingerprint, known_at_send),
            )| {
                Ok(Receipt {
                    write_id,
                    subject: subject_named(&subject)?,
                    id,
                    version,
                    updated_at,
                    known_at_send,
                    removal,
                    answered_at,
                    seen,
                    fingerprint,
                    kind: kind.and_then(|kind| kind.parse().ok()),
                    base: match (base.as_deref(), base_version, base_fingerprint) {
                        (Some("absent"), _, _) => Base::Absent,
                        (Some("proven"), Some(version), Some(fingerprint)) => Base::Proven {
                            version,
                            fingerprint,
                        },
                        _ => Base::Unproven,
                    },
                })
            },
        )
        .collect()
}

/// A kept answer, with what the write sent and the conflicted copy the server kept it as, if any.
pub(crate) struct Answer {
    pub(crate) receipt: Receipt,
    pub(crate) body: serde_json::Value,
    pub(crate) copy_id: Option<String>,
}

/// This device's kept answers to one row, a removal included, earliest first, each edit cut to what no later write of this device changed, answered or not.
pub(crate) fn answers_to(
    conn: &Connection,
    subject: Subject,
    id: &str,
) -> Result<Vec<Answer>, CoreError> {
    let mut answers = Vec::new();
    for receipt in receipts_where(
        conn,
        "WHERE subject = ?1 AND id = ?2 AND kind IS NOT NULL ORDER BY answered_at, write_id",
        params![subject_name(subject), id],
    )? {
        let (body, copy_id): (Option<String>, Option<String>) = conn.query_row_cached(
            "SELECT body, conflicted_copy_id FROM answer_receipts WHERE write_id = ?1",
            [&receipt.write_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        answers.push(Answer {
            receipt,
            body: serde_json::from_str(body.as_deref().unwrap_or("{}"))?,
            copy_id,
        });
    }
    let waiting = waiting_edits(conn, subject, id)?;
    let mut later = HashSet::new();
    // An edit kept as a conflicted copy changed another item.
    for answer in answers
        .iter_mut()
        .rev()
        .filter(|answer| answer.copy_id.is_none())
    {
        if let Some(
            kind @ (WriteKind::CreateItem | WriteKind::UpdateItem | WriteKind::UpdateEdge),
        ) = answer.receipt.kind
        {
            let named = super::covered::fields_named(kind, &answer.body);
            let mut left: HashSet<_> = named.difference(&later).cloned().collect();
            // Judged for each answer: an offer released since is answered last, though queued before what the person typed.
            for (write, typed) in &waiting {
                left.retain(|field| *write < answer.receipt.write_id || !typed.contains(field));
            }
            super::laying::retain_edit_fields(&mut answer.body, &left);
            later.extend(named);
        }
    }
    Ok(answers)
}

/// The person's own edits of the row that wait, each with what it names, earliest first. A whole edit says nothing of what it changes, and one a comparison queued is no later work of theirs.
fn waiting_edits(
    conn: &Connection,
    subject: Subject,
    id: &str,
) -> Result<Vec<(String, HashSet<super::covered::EditField>)>, CoreError> {
    let rows = match subject {
        Subject::Item => super::queue::waiting_writes_for_item(conn, id)?,
        Subject::Edge => super::queue::waiting_writes_for_edge(conn, id)?,
    };
    let mut edits = Vec::new();
    for row in rows {
        if matches!(row.kind, WriteKind::UpdateItem | WriteKind::UpdateEdge)
            && !super::laying::replaces_properties(&row.body)
            && recovery(conn, &row.id)?.is_none()
        {
            let named = super::covered::fields_named(row.kind, &row.body);
            edits.push((row.id, named));
        }
    }
    Ok(edits)
}

const META_UNSHOWN: &str = "restore_check_unshown";

/// Names each answer to a row a comparison put back: the write it queued holds what they changed, so no later comparison offers it again.
const PUT_BACK: &str = "restore_put_back/";

/// The answers a comparison judges by themselves: those no event has shown, those the copy has yet to take, those that changed a row the copy read ahead of its events, which a restored server can have given it, and, once a restore is found, those at or after the version of the row set aside, which can hold another client's content there.
pub(crate) fn answers_judged(
    conn: &Connection,
    restored: bool,
) -> Result<Vec<(Subject, String, String)>, CoreError> {
    conn.prepare_cached(&format!(
        "SELECT subject, id, write_id FROM answer_receipts
          WHERE removal = 0 AND fingerprint IS NOT NULL AND NOT {WAITING_FOR_ITEM}
            AND NOT EXISTS (SELECT 1 FROM meta WHERE key = '{PUT_BACK}' || write_id)
            AND (seen = 0
                 OR EXISTS (SELECT 1 FROM meta WHERE key = '{RECEIPT_PENDING}' || write_id)
                 OR (conflicted_copy_id IS NULL
                     AND EXISTS (SELECT 1 FROM meta WHERE key = '{READ_AHEAD}' || subject || '/' || id))
                 OR (?1 AND EXISTS (SELECT 1 FROM held_back h
                                     WHERE h.subject = answer_receipts.subject
                                       AND h.id = answer_receipts.id
                                       AND (h.subject = 'edge'
                                            OR h.row ->> 'version' <= answer_receipts.version))))
          ORDER BY subject, id"
    ))?
    .query_map([restored], |row| {
        Ok((row.get::<_, String>(0)?, row.get(1)?, row.get(2)?))
    })?
    .map(|row| {
        let (subject, id, write) = row?;
        Ok((subject_named(&subject)?, id, write))
    })
    .collect()
}

/// Says from when an answer no event has shown is one the log lacks: those given before `asked`, where the log was read whole from a proven position after it. A fill that begins before an earlier one was compared adds to what that one's log showed.
pub(crate) fn log_read(conn: &Connection, asked: Option<i64>) -> Result<(), CoreError> {
    let passed = super::meta_get(conn, META_CHECKING)?.is_some()
        && super::meta_get(conn, META_UNSHOWN)?.is_none();
    match asked.filter(|_| !passed) {
        Some(asked) => super::meta_set(conn, META_UNSHOWN, &asked.to_string()),
        None => super::meta_delete(conn, META_UNSHOWN),
    }
}

/// An unseen answer given before this is one the server's log lacks (`log_read`).
pub(crate) fn unshown_before(conn: &Connection) -> Result<i64, CoreError> {
    millis(conn, META_UNSHOWN)
}

pub(crate) fn note_put_back(conn: &Connection, id: &str) -> Result<(), CoreError> {
    conn.execute_cached(
        "INSERT OR REPLACE INTO meta (key, value)
         SELECT ?1 || write_id, 'true' FROM answer_receipts
          WHERE conflicted_copy_id = ?2
             OR (conflicted_copy_id IS NULL AND id = ?2 AND subject IN ('item', 'edge'))",
        [PUT_BACK, id],
    )?;
    Ok(())
}

/// The next restore can lose it.
pub(crate) fn forget_put_back(conn: &Connection, write_id: &str) -> Result<(), CoreError> {
    super::meta_delete(conn, &format!("{PUT_BACK}{write_id}"))
}

/// A conflicted copy deleted for good is not offered again; the answer that made it still says what an open editor sent.
pub(super) fn copy_purged(conn: &Connection, id: &str) -> Result<(), CoreError> {
    if in_folder(conn)? || !is_answered_copy(conn, id)? {
        return Ok(());
    }
    note_put_back(conn, id)?;
    conn.execute_cached(
        "UPDATE answer_receipts SET seen = 1 WHERE conflicted_copy_id = ?1",
        [id],
    )?;
    Ok(())
}

/// Whether the copy had yet to take the answer to the write, which it then never does.
pub(crate) fn let_go_of_owed(conn: &Connection, write: &str) -> Result<bool, CoreError> {
    let key = format!("{RECEIPT_PENDING}{write}");
    let owed = super::meta_get(conn, &key)?.is_some();
    super::meta_delete(conn, &key)?;
    Ok(owed)
}

/// Gives each item a create of this device made or landed on the ID the server answered, in the copy and in what was set aside. Until the read after the answer, the copy shows it under an ID that no server holds. A create sent again as a conflicted copy names another item, and the copy has taken its answer.
pub(crate) fn take_answered_ids(conn: &Connection) -> Result<(), CoreError> {
    let creates: Vec<(String, String)> = conn
        .prepare_cached(
            "SELECT queue.item_id, answered.id
               FROM queue JOIN answer_receipts answered ON answered.write_id = queue.id
              WHERE queue.kind = 'create_item' AND answered.subject = 'item'
                AND answered.id <> queue.item_id
                AND EXISTS (SELECT 1 FROM meta WHERE key = ?1 || queue.id)
              ORDER BY queue.seq",
        )?
        .query_map([RECEIPT_PENDING], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (local, answered) in creates {
        super::adopt_answered_id(conn, &local, &answered)?;
        conn.prepare_cached("DELETE FROM held_back WHERE subject = 'item' AND id = ?1")?
            .execute([&local])?;
        for edge in held_back(conn)?.1 {
            if edge.from_id == local || edge.to_id == local {
                hold_edge_at(conn, &edge, &local, &answered)?;
            }
        }
    }
    Ok(())
}

fn hold_edge_at(
    conn: &Connection,
    held: &Edge,
    local: &str,
    answered: &str,
) -> Result<(), CoreError> {
    let shown =
        |edge: &Edge| crate::model::projected_edge_id(&edge.from_id, &edge.edge_type, &edge.to_id);
    let mut moved = held.clone();
    for end in [&mut moved.from_id, &mut moved.to_id] {
        if end == local {
            *end = answered.to_string();
        }
    }
    if held.id == shown(held) {
        moved.id = shown(&moved);
    }
    conn.prepare_cached("DELETE FROM held_back WHERE subject = 'edge' AND id = ?1")?
        .execute([&held.id])?;
    // Where the answer named the edge too, it is set aside under the server's ID.
    conn.prepare_cached(
        "INSERT INTO held_back (subject, id, row)
         SELECT 'edge', ?1, ?2
          WHERE NOT EXISTS (SELECT 1 FROM held_back
                             WHERE subject = 'edge' AND row ->> 'from_id' = ?3
                               AND row ->> 'to_id' = ?4 AND row ->> 'edge_type' = ?5)",
    )?
    .execute(params![
        moved.id,
        serde_json::to_string(&moved)?,
        moved.from_id,
        moved.to_id,
        moved.edge_type
    ])?;
    Ok(())
}

/// When the first set-aside before the fill under way was taken; 0 where none was.
pub(crate) fn held_at(conn: &Connection) -> Result<i64, CoreError> {
    millis(conn, META_HELD_AT)
}

fn millis(conn: &Connection, key: &str) -> Result<i64, CoreError> {
    Ok(super::meta_get(conn, key)?
        .and_then(|at| at.parse().ok())
        .unwrap_or_default())
}

/// When the server answered the last write of this device that changed the row's ends, state or type, or else its last write; 0 where it keeps none.
pub(crate) fn placed_at(
    conn: &Connection,
    subject: Subject,
    id: &str,
    removal: bool,
) -> Result<i64, CoreError> {
    Ok(conn.query_row_cached(
        "SELECT coalesce(
                  max(answered_at) FILTER (
                    WHERE kind NOT IN ('update_item', 'update_edge')
                       OR coalesce(body ->> 'from_id', body ->> 'to_id', body ->> 'type')
                          IS NOT NULL),
                  max(answered_at), 0)
           FROM answer_receipts WHERE subject = ?1 AND id = ?2 AND removal = ?3",
        params![subject_name(subject), id, removal],
        |row| row.get(0),
    )?)
}

/// `device/restored-removal-met` and `device/restored-removal-undone`: lets go of the answers a later write of the person takes back, where the server refuses that write because what it asks for already holds.
pub(super) fn forget_undone(conn: &Connection, row: &QueuedWrite) -> Result<(), CoreError> {
    if in_folder(conn)? {
        return Ok(());
    }
    let undone = match (row.kind, row.reason.as_deref()) {
        (_, Some("item_not_found")) if row.trashes() => {
            "subject = 'item' AND id = ?1
             OR subject = 'edge' AND ?1 IN (body ->> 'from_id', body ->> 'to_id')"
        }
        (WriteKind::DeleteEdge, Some("edge_not_found")) => "subject = 'edge' AND id = ?1",
        _ => "",
    };
    if !undone.is_empty() {
        conn.execute_cached(
            &format!("DELETE FROM answer_receipts WHERE {undone}"),
            [row.subject_id()],
        )?;
    }
    if state_met(row).unwrap_or(false) && !kept_otherwise(conn, &row.id)? {
        state_stands(conn, row)?;
    }
    Ok(())
}

fn state_asked(row: &QueuedWrite) -> Option<&str> {
    match row.kind {
        WriteKind::RestoreItem => Some(ItemState::Active.as_str()),
        _ if row.trashes() => Some(ItemState::Trashed.as_str()),
        _ => moved_to(row),
    }
}

/// Whether the change takes back one to the state `to`. A restore takes back a move into the bin alone.
fn takes_back(row: &QueuedWrite, to: Option<&str>) -> bool {
    match row.kind {
        WriteKind::RestoreItem => to == Some(ItemState::Trashed.as_str()),
        _ => to != state_asked(row),
    }
}

/// Whether the refusal of a change of state shows the item in the state it asked for, out of the bin it was to leave, or lost by the server.
fn state_met(row: &QueuedWrite) -> Option<bool> {
    let asked = state_asked(row)?;
    let binned = ItemState::Trashed.as_str();
    Some(match row.reason.as_deref()? {
        "invalid_transition" => row.kind == WriteKind::RestoreItem,
        "state_conflict" => {
            let actual = state_named(row)?;
            let left = row.body.get("from").and_then(serde_json::Value::as_str) == Some(binned);
            actual == asked || left && actual != binned
        }
        "item_not_found" => {
            let trashed = refusal_detail(row, "trashed") == Some(true.into());
            trashed == (asked == binned)
        }
        _ => false,
    })
}

fn refusal_detail(row: &QueuedWrite, name: &str) -> Option<serde_json::Value> {
    let mut answer: serde_json::Value = serde_json::from_str(row.answer.as_deref()?).ok()?;
    let detail = answer.get_mut("error")?.get_mut("details")?.get_mut(name)?;
    Some(detail.take())
}

/// The state a refusal says the item is in.
fn state_named(row: &QueuedWrite) -> Option<String> {
    Some(refusal_detail(row, "actual")?.as_str()?.to_owned())
}

/// Lets go of each change of the item's state that a restore lost and `refused` takes back, judged or not, and has the copy hold the item in the state the refusal names, or else as asked.
fn state_stands(conn: &Connection, refused: &QueuedWrite) -> Result<(), CoreError> {
    let restore = refused.kind == WriteKind::RestoreItem;
    let asked = state_asked(refused);
    let named = state_named(refused);
    let held = named.as_deref().or(asked);
    let forgotten = conn.execute_cached(
        "DELETE FROM answer_receipts
          WHERE subject = 'item' AND id = ?1
            AND iif(?3 OR removal = 1, removal = 1 AND ?2 <> 'trashed',
                    kind IN ('restore_item', 'transition_item')
                    AND coalesce(body ->> 'state', 'active') <> ?2)",
        params![refused.item_id, asked, restore],
    )?;
    // Later than the change taken back, which is what `trash_back` compares, and no later than any the server makes since.
    let moved = conn.execute_cached(
        "UPDATE beneath SET row = json_set(row, '$.state', ?2, '$.updated_at',
                strftime('%Y-%m-%dT%H:%M:%fZ', row ->> 'updated_at', '+0.001 seconds'))
          WHERE subject = 'item' AND id = ?1 AND json_valid(row)
            AND iif(?3, row ->> 'state' = 'trashed', row ->> 'state' <> ?2)",
        params![refused.item_id, held, restore],
    )?;
    let let_go = let_go_of_kept_states(conn, refused, i64::MAX)?;
    // `queue-and-verdicts/refused-read-fails`: another state than the one asked shows once the read-back lands.
    if held != asked || forgotten + moved + let_go == 0 {
        return Ok(());
    }
    super::laying::put_back(conn, refused)
}

/// `device/restored-kept-undone`, once the server took the change of state.
pub(super) fn state_taken(conn: &Connection, row: &QueuedWrite) -> Result<(), CoreError> {
    match state_asked(row) {
        Some(_) => let_go_of_kept_states(conn, row, row.seq).map(|_| ()),
        None => Ok(()),
    }
}

fn let_go_of_kept_states(
    conn: &Connection,
    by: &QueuedWrite,
    before: i64,
) -> Result<usize, CoreError> {
    let mut kept = super::queue::read_writes(
        conn,
        "WHERE seq < ?2 AND EXISTS (SELECT 1 FROM recoveries
                        WHERE write_id = queue.id AND phase <> 'unproven'
                          AND ?1 IN (item_id, queue.item_id))
           AND kind IN ('restore_item', 'transition_item', 'trash_named_item', 'delete_item')
           AND (verdict IS NULL AND sent = 0
                OR verdict = 'blocked' AND reason IN ('server_restored', 'awaiting_dependency'))",
        params![by.item_id, before],
    )?;
    kept.retain(|write| takes_back(by, state_asked(write)));
    for write in &kept {
        forget_recovery(conn, &write.id)?;
        super::verdicts::stop_waiting_on(conn, &write.id)?;
        super::withdraw(conn, write, &[])?;
        if let Some(item) = &write.item_id {
            super::queue::refollow(conn, item, &write.id)?;
        }
    }
    Ok(kept.len())
}

/// The source a create of the item names again: none where the server gave it one, as a create of this device that named none and a conflicted copy are.
pub(crate) fn source_named(conn: &Connection, item: &Item) -> Result<Option<String>, CoreError> {
    let unnamed: bool = conn.query_row_cached(
        "SELECT EXISTS (SELECT 1 FROM answer_receipts
                         WHERE subject = 'item' AND id = ?1 AND kind = 'create_item'
                           AND body ->> 'source' IS NULL
                        UNION ALL SELECT 1 FROM answer_receipts WHERE conflicted_copy_id = ?1)",
        [&item.id],
        |row| row.get(0),
    )?;
    Ok((!unnamed).then(|| item.source.clone()))
}

/// When the server answered the first write of this device that took the link from the ends the server holds it at.
pub(crate) fn first_left(conn: &Connection, edge: &Edge) -> Result<i64, CoreError> {
    Ok(conn.query_row_cached(
        "SELECT coalesce(min(answered_at), 0) FROM answer_receipts
          WHERE subject = 'edge' AND id = ?1
            AND (removal = 1 OR (version > ?2
                                 AND coalesce(body ->> 'from_id', body ->> 'to_id') IS NOT NULL))",
        params![edge.id, edge.version],
        |row| row.get(0),
    )?)
}

/// The kept writes each kept write waits for (`device/restored-kept-waits`).
pub(crate) const KEPT_AFTER: &str = "kept_after/";

pub(crate) fn go_after(conn: &Connection, id: &str, after: &[&String]) -> Result<(), CoreError> {
    super::meta_set(
        conn,
        &format!("{KEPT_AFTER}{id}"),
        &serde_json::to_string(after)?,
    )
}

/// Whether the queue holds a change of the item's state, not a kept one, that the person made after the kept edit at `seq` or that the server did not take.
pub(crate) fn state_changed_since(
    conn: &Connection,
    item: &str,
    seq: i64,
) -> Result<bool, CoreError> {
    Ok(conn.query_row_cached(
        "SELECT EXISTS (
           SELECT 1 FROM queue
            WHERE item_id = ?1 AND (seq > ?2 OR verdict IS NOT 'accepted')
              AND kind IN ('delete_item', 'restore_item', 'transition_item', 'trash_named_item')
              AND id NOT IN (SELECT write_id FROM recoveries))",
        params![item, seq],
        |row| row.get(0),
    )?)
}

/// A change of state the server answered with that state already there: another writer made it.
const STATE_MET: &str = "coalesce(
  payload ->> 'from' = iif(kind = 'trash_named_item', 'trashed', payload ->> 'state'), 0)";

/// Whether a kept write this one goes after still waits, for its answer or for the person.
pub(crate) fn behind_kept(conn: &Connection, id: &str) -> Result<bool, CoreError> {
    Ok(conn.query_row_cached(
        &format!(
            "SELECT EXISTS (
               SELECT 1 FROM meta, json_each(meta.value) AS ahead JOIN queue ON queue.id = ahead.value
                WHERE meta.key = ?1 AND {WAITING} AND NOT {STATE_MET})"
        ),
        [format!("{KEPT_AFTER}{id}")],
        |row| row.get(0),
    )?)
}

/// The kept row writes to these items that still wait.
pub(crate) fn kept_rows_of(conn: &Connection, items: &[String]) -> Result<Vec<String>, CoreError> {
    Ok(conn
        .prepare_cached(&format!(
            "SELECT id FROM queue
              WHERE kind = 'write_rows' AND {WAITING}
                AND id IN (SELECT write_id FROM row_bases)
                AND item_id IN (SELECT value FROM json_each(?1))"
        ))?
        .query_map([serde_json::to_string(items)?], |row| row.get(0))?
        .collect::<Result<_, _>>()?)
}

/// The items that kept restores still have to take out of the bin.
pub(crate) fn kept_restores(conn: &Connection) -> Result<Vec<String>, CoreError> {
    Ok(conn
        .prepare_cached(&format!(
            "SELECT item_id FROM queue
              WHERE kind = 'restore_item' AND {WAITING} AND NOT {STATE_MET}
                AND id IN (SELECT write_id FROM recoveries WHERE phase <> 'unproven')"
        ))?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?)
}

/// `device/restored-kept-waits-withdrawn`: whether the write is a kept one the person released, held behind another and never sent.
pub(crate) fn released_waits(conn: &Connection, row: &QueuedWrite) -> Result<bool, CoreError> {
    Ok(row.verdict == Some(Verdict::Blocked)
        && row.reason.as_deref() == Some(crate::model::AWAITING_DEPENDENCY)
        && kept_otherwise(conn, &row.id)?
        && super::unsent(conn, &row.id)?)
}

/// The item and all it leads to: down the links of the types in `down`, and up those of the types in `up`.
pub(crate) fn led_to(
    conn: &Connection,
    id: &str,
    down: &[&str],
    up: &[&str],
) -> Result<Vec<String>, CoreError> {
    Ok(conn
        .prepare_cached(
            "WITH RECURSIVE led (id) AS (
               SELECT ?1
               UNION SELECT to_id FROM led JOIN edges ON from_id = led.id
                WHERE edge_type IN (SELECT value FROM json_each(?2))
               UNION SELECT from_id FROM led JOIN edges ON to_id = led.id
                WHERE edge_type IN (SELECT value FROM json_each(?3)))
             SELECT id FROM led",
        )?
        .query_map(
            params![id, serde_json::to_string(down)?, serde_json::to_string(up)?],
            |row| row.get(0),
        )?
        .collect::<Result<_, _>>()?)
}

/// What the server answered a write: its receipt, with the body the write sent.
pub(crate) fn answer_of(
    conn: &Connection,
    write_id: &str,
) -> Result<Option<(Receipt, Option<String>)>, CoreError> {
    let Some(receipt) = receipts_where(conn, "WHERE write_id = ?1", [write_id])?.pop() else {
        return Ok(None);
    };
    let body = conn.query_row_cached(
        "SELECT body FROM answer_receipts WHERE write_id = ?1",
        [write_id],
        |row| row.get(0),
    )?;
    Ok(Some((receipt, body)))
}

pub(crate) fn copy_answered(
    conn: &Connection,
    write_id: &str,
) -> Result<Option<String>, CoreError> {
    Ok(conn
        .query_row_cached(
            "SELECT conflicted_copy_id FROM answer_receipts WHERE write_id = ?1",
            [write_id],
            |row| row.get(0),
        )
        .optional()?
        .flatten())
}

/// This device's kept answered writes to an item, earliest first, shown by an event or not.
pub(crate) fn item_receipts(conn: &Connection, id: &str) -> Result<Vec<Receipt>, CoreError> {
    receipts_where(
        conn,
        &format!(
            "WHERE subject = 'item' AND id = ?1 AND removal = 0 AND {}
              ORDER BY answered_at, write_id",
            kept("answer_receipts", 2)
        ),
        params![id, shown_floor(now_millis())],
    )
}

/// The latest kept receipt of this device's creates and updates of an edge.
pub(crate) fn edge_answer(conn: &Connection, id: &str) -> Result<Option<Receipt>, CoreError> {
    Ok(receipts_where(
        conn,
        &format!(
            "WHERE subject = 'edge' AND id = ?1 AND removal = 0 AND {}
              ORDER BY answered_at DESC, write_id DESC LIMIT 1",
            kept("answer_receipts", 2)
        ),
        params![id, shown_floor(now_millis())],
    )?
    .pop())
}

/// Whether a receipt of an item, an edge or a row is still unseen.
pub(crate) fn any_unseen(conn: &Connection) -> Result<bool, CoreError> {
    let rows = conn
        .prepare_cached("SELECT 1 FROM row_receipts WHERE seen = 0 LIMIT 1")?
        .query_row([], |_| Ok(()))
        .optional()?;
    Ok(rows.is_some() || !unseen_receipts(conn, i64::MAX)?.is_empty())
}

const WAITS_FOR_ITEM: &str = "waits_for_item/";

const WAITING_FOR_ITEM: &str = "EXISTS (
  SELECT 1 FROM meta WHERE key = 'waits_for_item/' || answer_receipts.write_id)";

pub(crate) fn waits_for_item(conn: &Connection, receipt: &Receipt) -> Result<bool, CoreError> {
    Ok(super::meta_get(conn, &format!("{WAITS_FOR_ITEM}{}", receipt.write_id))?.is_some())
}

/// `folder-setup/restored-item-not-given`: a server that gives no item proves nothing of an answer to it or of the row set aside.
pub(crate) fn wait_for_item(conn: &Connection, receipt: &Receipt) -> Result<(), CoreError> {
    super::meta_set(
        conn,
        &format!("{WAITS_FOR_ITEM}{}", receipt.write_id),
        "true",
    )?;
    row_judged(conn, &receipt.id)
}

// An item an event carries is one the server gives again, so its answers wait no longer, and a purge ends what a fill found before it.
fn judge_after(conn: &Connection, id: &str, purged: bool) -> Result<(), CoreError> {
    let unshown = "WHERE subject = 'item' AND id = ?1 AND seen = 0";
    for receipt in receipts_where(conn, unshown, [id])? {
        if purged {
            super::meta_delete(conn, &format!("{FILL_JUDGED}write/{}", receipt.write_id))?;
        } else if waits_for_item(conn, &receipt)? {
            super::meta_delete(conn, &format!("{WAITS_FOR_ITEM}{}", receipt.write_id))?;
        }
    }
    if purged {
        super::meta_delete(conn, &format!("{FILL_JUDGED}row/{id}"))?;
        super::meta_delete(conn, &format!("{FILL_JUDGED}unproven/{id}"))?;
    }
    Ok(())
}

// An answer guards the text of the files bound to its item, so none waits without one.
fn stop_waiting_unbound(conn: &Connection) -> Result<(), CoreError> {
    conn.prepare_cached(
        "DELETE FROM meta
          WHERE key >= ?1 AND key < ?2
            AND NOT EXISTS (
              SELECT 1 FROM answer_receipts r
               WHERE r.write_id = substr(meta.key, length(?1) + 1) AND r.seen = 0
                 AND (EXISTS (SELECT 1 FROM folder_files WHERE item_id = r.id)
                      OR EXISTS (SELECT 1 FROM folder_carried WHERE item_id = r.id)))",
    )?
    .execute(params![
        WAITS_FOR_ITEM,
        super::meta::prefix_end(WAITS_FOR_ITEM)
    ])?;
    Ok(())
}

/// Leaves each answer a later answered write of this device was made from to that later one, which the server holds only where it held the earlier.
pub(crate) fn leave_to_later(conn: &Connection) -> Result<(), CoreError> {
    conn.prepare_cached(
        "UPDATE answer_receipts AS earlier SET seen = 1
          WHERE seen = 0 AND removal = 0
            AND EXISTS (
              SELECT 1 FROM answer_receipts later
               WHERE later.subject = earlier.subject AND later.id = earlier.id
                 AND later.kind IN ('update_item', 'update_edge')
                 AND later.version IS NOT NULL AND later.fingerprint IS NOT NULL
                 AND later.base_version = earlier.version
                 AND later.base_fingerprint = earlier.fingerprint
                 AND (later.answered_at, later.write_id) > (earlier.answered_at, earlier.write_id))",
    )?
    .execute([])?;
    Ok(())
}

/// What the answers of the receipts `r` in `which` name (`device/shown-set-aside`).
fn named(
    conn: &Connection,
    which: &str,
    bound: impl rusqlite::Params,
) -> Result<HashSet<(Subject, String)>, CoreError> {
    let mut named = HashSet::new();
    let mut of_copy = conn.prepare("SELECT id FROM edges WHERE from_id = ?1 OR to_id = ?1")?;
    // Version 0 is an edge shown before the server gave it an ID.
    let mut carried = conn.prepare(
        "SELECT id FROM edges
          WHERE from_id = ?1 AND version > 0
            AND EXISTS (SELECT 1 FROM answer_receipts r, json_each(r.body, '$.edges.\"' || edge_type || '\"') target
                         WHERE r.write_id = ?2 AND target.value = to_id)",
    )?;
    let mut receipts = conn.prepare(&format!(
        "SELECT r.subject, r.id, r.kind = 'create_item', r.conflicted_copy_id, r.write_id
           FROM answer_receipts r WHERE {which}"
    ))?;
    let mut rows = receipts.query(bound)?;
    while let Some(row) = rows.next()? {
        let (id, write): (String, String) = (row.get(1)?, row.get(4)?);
        if row.get::<_, Option<bool>>(2)? == Some(true) {
            for edge in carried.query_map([&id, &write], |row| row.get(0))? {
                named.insert((Subject::Edge, edge?));
            }
        }
        if let Some(copy) = row.get::<_, Option<String>>(3)? {
            for edge in of_copy.query_map([&copy], |row| row.get(0))? {
                named.insert((Subject::Edge, edge?));
            }
            named.insert((Subject::Item, copy));
        }
        named.insert((subject_named(&row.get::<_, String>(0)?)?, id));
    }
    Ok(named)
}

pub(super) fn named_kept(conn: &Connection) -> Result<HashSet<(Subject, String)>, CoreError> {
    named(conn, &kept("r", 1), [shown_floor(now_millis())])
}

/// The item types and edge types of the items and edges the kept receipts name, of what is set aside, and of the items whose rows an unseen receipt names.
pub(crate) fn receipt_types(
    conn: &Connection,
) -> Result<(BTreeSet<String>, BTreeSet<String>), CoreError> {
    let (mut types, mut edge_types) = super::fill_aside::types(conn)?;
    types.extend(
        conn.prepare(
            "SELECT DISTINCT items.type FROM row_receipts r
               JOIN items ON items.id = r.item_id WHERE r.seen = 0",
        )?
        .query_map([], |row| row.get(0))?
        .collect::<Result<Vec<String>, _>>()?,
    );
    let mut item = conn.prepare("SELECT type, NULL FROM items WHERE id = ?1")?;
    let mut edge = conn.prepare(
        "SELECT items.type, edges.edge_type FROM edges
           LEFT JOIN items ON items.id = edges.from_id WHERE edges.id = ?1",
    )?;
    for (subject, id) in named_kept(conn)? {
        let of = match subject {
            Subject::Item => &mut item,
            Subject::Edge => &mut edge,
        };
        let held: Option<(Option<String>, Option<String>)> = of
            .query_row([id], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        let (item_type, edge_type) = held.unwrap_or_default();
        types.extend(item_type);
        edge_types.extend(edge_type);
    }
    Ok((types, edge_types))
}

/// The answers a catch-up reads, without those that wait for an item (`folder-setup/restored-item-not-given`).
pub(crate) fn unseen_receipts(conn: &Connection, before: i64) -> Result<Vec<Receipt>, CoreError> {
    receipts_where(
        conn,
        &format!(
            "WHERE seen = 0 AND answered_at < ?1 AND NOT {WAITING_FOR_ITEM} ORDER BY answered_at"
        ),
        [before],
    )
}

/// The answers no event has shown and the fill under way has not judged.
pub(crate) fn unjudged_receipts(conn: &Connection) -> Result<Vec<Receipt>, CoreError> {
    receipts_where(
        conn,
        "WHERE seen = 0 AND NOT EXISTS (
           SELECT 1 FROM meta WHERE key = 'fill_judged/write/' || write_id)
         ORDER BY answered_at",
        [],
    )
}

pub(crate) fn unseen_count(conn: &Connection) -> Result<usize, CoreError> {
    let count: i64 = conn.query_row(
        &format!("SELECT COUNT(*) FROM answer_receipts WHERE seen = 0 AND NOT {WAITING_FOR_ITEM}"),
        [],
        |row| row.get(0),
    )?;
    Ok(usize::try_from(count).unwrap_or_default())
}

/// A type the credential reads: of an item the fill brought, or else one the slice names.
pub(crate) fn readable_type(conn: &Connection) -> Result<String, CoreError> {
    let brought = conn
        .query_row_cached(
            "SELECT type FROM items
              WHERE EXISTS (SELECT 1 FROM meta
                             WHERE key = 'item_listed/' || items.id AND value = 'true')
              LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    if let Some(brought) = brought {
        return Ok(brought);
    }
    let slice: Vec<String> = match super::meta_get(conn, super::META_SLICE_TYPES)? {
        Some(types) => serde_json::from_str(&types)?,
        None => Vec::new(),
    };
    let named = slice.into_iter().find(|name| !name.contains('*'));
    Ok(named.unwrap_or_else(|| "core.note".into()))
}

pub(crate) fn removal_receipts(conn: &Connection) -> Result<Vec<Receipt>, CoreError> {
    let mut named: HashSet<(Subject, String)> = HashSet::new();
    Ok(receipts_where(
        conn,
        &format!(
            "WHERE removal = 1 AND {} ORDER BY answered_at DESC",
            kept("answer_receipts", 1)
        ),
        [shown_floor(now_millis())],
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
    mark_seen(conn, &receipt.write_id)?;
    let_go_shown_of(conn, receipt.subject, &receipt.id)
}

// What the fill under way found of the writes no event has shown and of the rows set aside. It holds only while that fill goes on: a server put back since can hold them no more.
const FILL_JUDGED: &str = "fill_judged/";

/// Records that the fill found the server to hold the write, and the item set aside where it is the write's outcome or the writes made from it lead there.
pub(crate) fn receipt_judged(conn: &Connection, receipt: &Receipt) -> Result<(), CoreError> {
    super::meta_set(
        conn,
        &format!("{FILL_JUDGED}write/{}", receipt.write_id),
        "true",
    )?;
    let row = (receipt.subject, receipt.id.as_str());
    if let Some((version, print)) = receipt.content_answered()
        && row.0 == Subject::Item
        && let Some(held) = held_item(conn, row.1)?.map(|item| RowAt::of_item(&item))
        && let answered = (version, Some(print))
        && (answered == (held.version, held.fingerprint.as_deref())
            || made_from(conn, row, answered, &held)?)
    {
        row_judged(conn, row.1)?;
    }
    Ok(())
}

/// Records that the fill needs no comparison of the item set aside.
pub(crate) fn row_judged(conn: &Connection, id: &str) -> Result<(), CoreError> {
    super::meta_set(conn, &format!("{FILL_JUDGED}row/{id}"), "true")
}

/// Records that the fill found nothing to say whether the server kept this device's text of the item.
pub(crate) fn item_unproven(conn: &Connection, id: &str) -> Result<(), CoreError> {
    super::meta_set(conn, &format!("{FILL_JUDGED}unproven/{id}"), "true")
}

pub(crate) fn unproven_items(conn: &Connection) -> Result<Vec<String>, CoreError> {
    let items = super::meta_under(conn, &format!("{FILL_JUDGED}unproven/"))?;
    Ok(items.into_iter().map(|(id, _)| id).collect())
}

pub(crate) fn judged_count(conn: &Connection) -> Result<usize, CoreError> {
    Ok(super::meta_under(conn, FILL_JUDGED)?.len())
}

pub(crate) fn forget_judged(conn: &Connection) -> Result<(), CoreError> {
    super::meta_delete_under(conn, FILL_JUDGED)
}

pub(crate) fn let_go_of_edges(conn: &Connection) -> Result<(), CoreError> {
    conn.execute("DELETE FROM held_back WHERE subject = 'edge'", [])?;
    Ok(())
}

/// `device/set-aside-let-go`: whether a write of this device that no event has shown gave the row content.
const UNSHOWN: &str = "EXISTS (SELECT 1 FROM answer_receipts r
  WHERE r.subject = held_back.subject AND r.id = held_back.id AND r.seen = 0 AND r.removal = 0)";

pub(crate) fn let_go_shown(conn: &Connection) -> Result<(), CoreError> {
    conn.prepare_cached(&format!("DELETE FROM held_back WHERE NOT {UNSHOWN}"))?
        .execute([])?;
    Ok(())
}

pub(crate) fn let_go_shown_by(conn: &Connection, payload: &EventPayload) -> Result<(), CoreError> {
    let (subject, id) = match (&payload.item, &payload.edge) {
        (Some(item), _) => (Subject::Item, &item.id),
        (None, Some(edge)) => (Subject::Edge, &edge.id),
        (None, None) => return Ok(()),
    };
    let_go_shown_of(conn, subject, id)
}

fn let_go_shown_of(conn: &Connection, subject: Subject, id: &str) -> Result<(), CoreError> {
    conn.prepare_cached(&format!(
        "DELETE FROM held_back WHERE subject = ?1 AND id = ?2 AND NOT {UNSHOWN}"
    ))?
    .execute(params![subject_name(subject), id])?;
    Ok(())
}

/// Sets aside the row an event is about to replace where the copy holds what the server answered this device's unconfirmed write with and the event does not, so the check at the stream's head compares the person's write, not the event's.
pub(crate) fn hold_before_taking(
    conn: &Connection,
    payload: &EventPayload,
) -> Result<(), CoreError> {
    let (subject, id, version, print) = match (&payload.item, &payload.edge) {
        (Some(item), _) => (Subject::Item, &item.id, item.version, item.fingerprint()),
        (None, Some(edge)) => (
            Subject::Edge,
            &edge.id,
            edge.version,
            Some(edge.fingerprint()),
        ),
        (None, None) => return Ok(()),
    };
    let unconfirmed = receipts_where(
        conn,
        "WHERE subject = ?1 AND id = ?2 AND seen = 0 AND removal = 0",
        params![subject_name(subject), id],
    )?;
    if unconfirmed.is_empty() {
        return Ok(());
    }
    // A row whose stored properties do not read holds nothing a fingerprint proves.
    let held = match subject {
        Subject::Item => match beneath_item(conn, id)? {
            Some(item) => Some(item),
            None => super::reads::items_by_ids_with(
                conn,
                std::slice::from_ref(id),
                &mut super::reads::Unreadable::Keep(Default::default()),
            )?
            .pop(),
        }
        .and_then(|item| Some((item.version, item.fingerprint()?))),
        Subject::Edge => match beneath_edge(conn, id)? {
            Some(edge) => Some(edge),
            None => super::reads::edge_by_id(conn, id)?,
        }
        .map(|edge| (edge.version, edge.fingerprint())),
    };
    let Some(held) = held else {
        return Ok(());
    };
    if held.0 == version && Some(&held.1) == print.as_ref() {
        return Ok(());
    }
    if unconfirmed
        .iter()
        .any(|receipt| receipt.answered() == Some((held.0, held.1.as_str())))
    {
        hold_named(conn, &[(subject, id.clone())])?;
    }
    Ok(())
}

pub(crate) fn forget_receipts(conn: &Connection) -> Result<(), CoreError> {
    conn.execute("DELETE FROM answer_receipts", [])?;
    super::meta_delete_under(conn, WAITS_FOR_ITEM)?;
    forget_events_taken(conn)?;
    crate::restored_rows::forget(conn)
}

pub(crate) fn forget_change_receipts(conn: &Connection) -> Result<(), CoreError> {
    stop_waiting_unbound(conn)?;
    conn.execute(
        &format!("UPDATE answer_receipts SET seen = 1 WHERE seen = 0 AND NOT {WAITING_FOR_ITEM}"),
        [],
    )?;
    conn.execute(
        "DELETE FROM meta
          WHERE key >= ?1 AND key < ?2
            AND substr(key, length(?1) + 1) NOT IN (SELECT write_id FROM answer_receipts)",
        params![PUT_BACK, super::meta::prefix_end(PUT_BACK)],
    )?;
    super::meta_delete_under(conn, READ_AHEAD)?;
    crate::restored_rows::passed(conn)
}

pub(crate) fn event_print(kind: &str, payload: &EventPayload) -> String {
    if let Some(rows) = &payload.rows {
        return format!(
            "{kind} {} {} {} {}",
            rows.item.id, rows.table, rows.batch, rows.last_activity_at
        );
    }
    let print = |id: &str, version: i64, at: &str, fingerprint: Option<String>| match fingerprint {
        Some(fingerprint) => format!("{kind} {id} {version} {at} {fingerprint}"),
        None => format!("{kind} {id} {version} {at}"),
    };
    if let Some(item) = &payload.item {
        return print(&item.id, item.version, &item.updated_at, item.fingerprint());
    }
    match &payload.edge {
        Some(edge) => print(
            &edge.id,
            edge.version,
            &edge.updated_at,
            Some(edge.fingerprint()),
        ),
        None => kind.to_string(),
    }
}

/// Whether the print of the last event the copy took names the event printed now; a print kept with no fingerprint is compared without one (`device/fingerprint-missing-compared`).
pub(crate) fn same_print(kept: &str, now: &str) -> bool {
    kept == now
        || now
            .strip_prefix(kept)
            .and_then(|rest| rest.strip_prefix(' '))
            .is_some_and(|print| print.starts_with("1:") && !print.contains(' '))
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

/// Keeps the events taken before their answers, so only where the copy's place in the log is proven, or kept to be proven.
pub(crate) fn forget_anchor_alone(conn: &Connection) -> Result<(), CoreError> {
    conn.execute_cached("DELETE FROM event_anchor", [])?;
    Ok(())
}

pub(crate) fn forget_anchor(conn: &Connection) -> Result<(), CoreError> {
    forget_anchor_alone(conn)?;
    forget_events_taken(conn)
}

// `device/receipt-event-taken-first`: an event shows an answer only while the log is proven to be the one it came from.
fn forget_events_taken(conn: &Connection) -> Result<(), CoreError> {
    conn.execute_cached("DELETE FROM events_taken", [])?;
    Ok(())
}

const META_CHECKING: &str = "restore_check";

const META_RESTORE_FOUND: &str = "restore_found";

const META_HELD_AT: &str = "held_states_at";

const META_LOG_CHECK: &str = "restore_check_log";

const META_KEEPS_VERSION: &str = "restore_check_keeps_version";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct LogCheck {
    pub(crate) cursor: u64,
    pub(crate) anchor: u64,
    pub(crate) print: String,
}

pub(crate) fn log_check(conn: &Connection) -> Result<Option<LogCheck>, CoreError> {
    Ok(match super::meta_get(conn, META_LOG_CHECK)? {
        Some(held) => Some(serde_json::from_str(&held)?),
        None => None,
    })
}

// `device/restored-held-states`. The first set-aside wins: a later one may hold what a fill brought.
fn hold_states(conn: &Connection) -> Result<(), CoreError> {
    if super::meta_get(conn, META_HELD_AT)?.is_some() {
        return Ok(());
    }
    // Left by a catch-up. What a fill sets aside waits for its comparison, whatever its replay shows.
    let_go_shown(conn)?;
    crate::restored_rows::let_go_shown(conn, None)?;
    super::meta_set(conn, META_HELD_AT, &now_millis().to_string())?;
    let trashed = conn
        .prepare_cached(&format!(
            "SELECT 1 FROM answer_receipts
              WHERE subject = 'item' AND removal = 1 AND {} LIMIT 1",
            kept("answer_receipts", 1)
        ))?
        .query_row([shown_floor(now_millis())], |_| Ok(()))
        .optional()?;
    if trashed.is_none() {
        return Ok(());
    }
    conn.execute(
        "INSERT OR IGNORE INTO held_states (id, state, updated_at)
           SELECT id, state, updated_at FROM items",
        [],
    )?;
    // The removal itself is laid over what the server held after it.
    conn.execute(
        "UPDATE held_states SET state = coalesce(
                  CASE WHEN json_valid(beneath.row) THEN beneath.row ->> 'state' END, state)
           FROM beneath
          WHERE beneath.subject = 'item' AND beneath.id = held_states.id
            AND held_states.id IN (SELECT id FROM answer_receipts
                                    WHERE subject = 'item' AND removal = 1 AND seen = 0)",
        [],
    )?;
    conn.execute(
        &format!(
            "INSERT OR IGNORE INTO held_reaches (from_id, to_id, part)
               SELECT edges.from_id, edges.to_id, 0 FROM edges {CASCADES}
               UNION ALL
               SELECT edges.to_id, edges.from_id, 1 FROM edges {PARTS}"
        ),
        [],
    )?;
    Ok(())
}

const CASCADES: &str = "JOIN edge_types ON edge_types.id = edges.edge_type
  WHERE CASE WHEN json_valid(edge_types.json)
        THEN json_extract(edge_types.json, '$.cascade_on_delete') END = 'cascade'";

const PARTS: &str = "JOIN edge_types ON edge_types.id = edges.edge_type
  WHERE CASE WHEN json_valid(edge_types.json)
        THEN json_extract(edge_types.json, '$.cascade_on_delete') END = 'with-hosts'";

pub(crate) fn release_held_states(conn: &Connection) -> Result<(), CoreError> {
    // The copy filled from a restored server holds nothing of what undid the removal, so the next comparison would put it back.
    if !in_folder(conn)? {
        conn.execute(
            "DELETE FROM answer_receipts
              WHERE subject = 'item' AND removal = 1
                AND answered_at <= (SELECT CAST(value AS INTEGER) FROM meta WHERE key = ?1)
                AND EXISTS (
                  SELECT 1 FROM held_states AS held
                   WHERE held.id = answer_receipts.id AND held.state <> 'trashed'
                     AND held.updated_at > coalesce(answer_receipts.updated_at, known_at_send))",
            [META_HELD_AT],
        )?;
    }
    conn.execute_batch("DELETE FROM held_states; DELETE FROM held_reaches;")?;
    super::meta_delete(conn, META_HELD_AT)
}

/// Whether the record of `device/restored-held-states` has an item in the bin that changed after `since`; `None` where nothing changed it.
fn binned_after(
    conn: &Connection,
    id: &str,
    since: Option<&str>,
) -> Result<Option<bool>, CoreError> {
    // A restored server's row, which the copy takes as it reads a write back, can lack the `restored_at` the copy held, so this errs toward an item that left the bin.
    Ok(conn
        .query_row_cached(
            "SELECT state = 'trashed' FROM held_states WHERE id = ?1 AND updated_at > ?2",
            params![id, since],
            |row| row.get(0),
        )
        .optional()?)
}

/// How this device's own trash of an item that a restored server lost goes back.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum TrashBack {
    /// `device/restored-trash-kept-out`.
    Nothing,
    /// `device/restored-trash-named` and `device/restored-trash-retrashed`.
    Alone,
    /// `device/restored-trash-reaches-kept`: a trash naming the item and each of these.
    Named(Vec<String>),
    /// `device/restored-delete-transition`.
    Whole,
}

/// `leaving` names the links this comparison takes from where the restored server holds them.
pub(crate) fn trash_back(
    conn: &Connection,
    id: &str,
    leaving: &HashSet<String>,
) -> Result<TrashBack, CoreError> {
    let alone = super::trashed_alone(conn, id)?;
    // A comparison that set nothing aside judges by the copy as it stands.
    hold_states(conn)?;
    let taken_at = super::meta_get(conn, META_HELD_AT)?
        .and_then(|at| at.parse::<i64>().ok())
        .unwrap_or(i64::MAX);
    let receipt = receipts_where(
        conn,
        &format!(
            "WHERE subject = 'item' AND id = ?1 AND removal = 1 AND {}
              ORDER BY answered_at DESC, write_id DESC LIMIT 1",
            kept("answer_receipts", 2)
        ),
        params![id, shown_floor(now_millis())],
    )?
    .pop();
    let whole = if alone {
        TrashBack::Alone
    } else {
        TrashBack::Whole
    };
    let Some(receipt) = receipt.filter(|receipt| receipt.answered_at <= taken_at) else {
        return Ok(whole);
    };
    let binned = binned_after(conn, id, receipt.changed_at())?;
    if binned == Some(false) || leaving_bin(conn, id)? {
        return Ok(TrashBack::Nothing);
    }
    if binned == Some(true) || alone {
        return Ok(TrashBack::Alone);
    }
    // What the trash took can have left the bin before it, and after the time known at the send.
    let trashed_at = receipt.updated_at.as_deref();
    let since = receipt.changed_at();
    // `device/restored-trash-moved-out`. With no time of the removal, no link reads as one that came back.
    let came_back = |from: &str, to: &str, part: u8| {
        format!(
            "coalesce(edges.updated_at <= ?2, 0)
             AND (edges.{from}, edges.{to}, {part}) NOT IN held_reaches
             AND NOT EXISTS (SELECT 1 FROM held_states
                              WHERE id = edges.{to} AND state = 'trashed')"
        )
    };
    let (child, part) = (
        came_back("from_id", "to_id", 0),
        came_back("to_id", "from_id", 1),
    );
    let mut children = conn.prepare(&format!(
        "SELECT to_id FROM held_reaches WHERE from_id = ?1 AND part = 0
         UNION SELECT edges.to_id FROM edges {CASCADES} AND edges.from_id = ?1 AND NOT ({child})"
    ))?;
    let mut parts = conn.prepare(&format!(
        "SELECT to_id FROM held_reaches WHERE from_id = ?1 AND part = 1
         UNION SELECT edges.from_id FROM edges {PARTS} AND edges.to_id = ?1 AND NOT ({part})"
    ))?;
    let mut hosts = conn.prepare(&format!(
        "SELECT from_id FROM held_reaches WHERE to_id = ?1 AND part = 1
         UNION SELECT edges.to_id FROM edges {PARTS} AND edges.from_id = ?1 AND NOT ({part})"
    ))?;
    let mut back = conn.prepare(&format!(
        "SELECT edges.id, edges.to_id FROM edges {CASCADES} AND edges.from_id = ?1 AND {child}
         UNION SELECT edges.id, edges.from_id FROM edges {PARTS} AND edges.to_id = ?1 AND {part}"
    ))?;
    let ids =
        |statement: &mut rusqlite::Statement<'_>, id: &str| -> Result<Vec<String>, CoreError> {
            Ok(statement
                .query_map(params![id, since], |row| row.get(0))?
                .collect::<Result<_, _>>()?)
        };
    let mut judged: HashSet<String> = HashSet::from([id.to_string()]);
    let mut going: HashSet<String> = HashSet::from([id.to_string()]);
    let mut taken = Vec::new();
    let mut waiting: Vec<String> = Vec::new();
    let mut next = vec![id.to_string()];
    let mut kept = false;
    loop {
        while let Some(at) = next.pop() {
            for child in ids(&mut children, &at)? {
                waiting.retain(|part| *part != child);
                if !judged.insert(child.clone()) {
                    continue;
                }
                if binned_after(conn, &child, trashed_at)? == Some(false)
                    || leaving_bin(conn, &child)?
                {
                    kept = true;
                    continue;
                }
                going.insert(child.clone());
                taken.push(child.clone());
                next.push(child);
            }
            for part in ids(&mut parts, &at)? {
                if !judged.contains(&part) && !waiting.contains(&part) {
                    waiting.push(part);
                }
            }
        }
        // A part goes only with every host (`edges/parts-trash`).
        let mut ready = Vec::new();
        for part in &waiting {
            let mut all = true;
            for host in ids(&mut hosts, part)? {
                if !going.contains(&host) && !binned_there(conn, &host)? {
                    all = false;
                    break;
                }
            }
            if all {
                ready.push(part.clone());
            }
        }
        if ready.is_empty() {
            break;
        }
        waiting.retain(|part| !ready.contains(part));
        for part in ready {
            judged.insert(part.clone());
            if binned_after(conn, &part, trashed_at)? == Some(false) || leaving_bin(conn, &part)? {
                kept = true;
                continue;
            }
            going.insert(part.clone());
            taken.push(part.clone());
            next.push(part);
        }
    }
    // A trash of the whole would take what such a link leads to, unless the link leaves before it.
    for at in &going {
        for link in back.query_map(params![at, since], |row| Ok((row.get(0)?, row.get(1)?)))? {
            let (link, to): (String, String) = link?;
            kept |= !leaving.contains(&link) && !going.contains(&to) && !binned_there(conn, &to)?;
        }
    }
    Ok(if kept { TrashBack::Named(taken) } else { whole })
}

fn binned_there(conn: &Connection, id: &str) -> Result<bool, CoreError> {
    let state: Option<String> = conn
        .prepare_cached("SELECT state FROM items WHERE id = ?1")?
        .query_row([id], |row| row.get(0))
        .optional()?;
    Ok(state.as_deref() == Some(ItemState::Trashed.as_str()))
}

pub(crate) fn leaving_bin(conn: &Connection, id: &str) -> Result<bool, CoreError> {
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

/// Sets aside what the copy holds as the server last answered it, before the copy is cleared.
pub(crate) fn hold_copy(conn: &Connection) -> Result<(), CoreError> {
    hold_states(conn)?;
    // Before the copy's own rows, which a restored server's page can have brought (`device/shown-set-aside`).
    super::fill_aside::promote(conn)?;
    let mut ids = Vec::new();
    for row in conn
        .prepare(
            "SELECT id, read_only OR read_only_marked FROM items WHERE type NOT LIKE 'system.%'",
        )?
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?))
        })?
    {
        let (id, read_only) = row?;
        if !read_only || written_here(conn, &id)? {
            ids.push(id);
        }
    }
    hold_items(conn, &ids)?;
    // An edge shown before the server gave it an ID is the one its create's answer set aside.
    let edges: Vec<(String, String, String)> = conn
        .prepare(
            "SELECT id, from_id, to_id FROM edges
              WHERE version > 0 OR (from_id, to_id, edge_type) NOT IN
                (SELECT row ->> 'from_id', row ->> 'to_id', row ->> 'edge_type'
                   FROM held_back WHERE subject = 'edge')",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
        .collect::<Result<_, _>>()?;
    hold_edges(conn, edges)?;
    crate::restored_rows::hold_copy(conn)?;
    super::meta_delete(conn, META_CHECKING)?;
    forget_events_taken(conn)?;
    super::forget_own_text(conn)?;
    super::meta_set(conn, META_RESTORE_FOUND, "true")
}

/// Whether this device answered or waits on a write to the item's content, tags, state or extensions: of a read-only item, only these are kept (`device/restored-kept`).
pub(crate) fn written_here(conn: &Connection, id: &str) -> Result<bool, CoreError> {
    Ok(conn
        .prepare_cached(&format!(
            "SELECT EXISTS (SELECT 1 FROM answer_receipts
                             WHERE subject = 'item' AND id = ?1 AND {})
                 OR EXISTS (SELECT 1 FROM queue
                             WHERE item_id = ?1 AND (verdict IS NULL OR verdict IN ('blocked', 'dead'))
                               AND kind NOT IN ('create_edge', 'update_edge', 'delete_edge',
                                                'write_rows', 'undo_rows'))",
            kept("answer_receipts", 2)
        ))?
        .query_row(params![id, shown_floor(now_millis())], |row| row.get(0))?)
}

/// Sets aside the rows the receipts no event has shown name, before a hydration clears or fills the copy again, so the comparison after it finds what the server lost.
///
/// Under `other_reach`, only what that reach still reads is set aside: the log withholds the events of the rest.
pub(crate) fn hold_unseen(
    conn: &Connection,
    other_reach: Option<&crate::reach::Readable>,
) -> Result<(), CoreError> {
    if restore_held(conn)? {
        return hold_states(conn);
    }
    before_fill(conn)?;
    let mut readable = Vec::new();
    for (subject, id) in named(conn, "r.seen = 0", [])? {
        if match other_reach {
            Some(reach) => still_read(conn, reach, subject, &id)?,
            None => true,
        } {
            readable.push((subject, id));
        } else if !in_folder(conn)? {
            // A row this reach does not read answers as one the server lost.
            conn.execute_cached(
                "UPDATE answer_receipts SET seen = 1 WHERE subject = ?1 AND id = ?2",
                params![subject_name(subject), id],
            )?;
        }
    }
    hold_named(conn, &readable)?;
    crate::restored_rows::hold_unseen(conn, other_reach)?;
    super::meta_set(conn, META_CHECKING, "true")
}

// What judges the rows set aside, taken before the fill replaces it.
pub(super) fn before_fill(conn: &Connection) -> Result<(), CoreError> {
    hold_states(conn)?;
    hold_version_keeping(conn, &unseen_receipts(conn, i64::MAX)?)?;
    // The first set-aside wins: a later fill's cursor is past events the copy never took, and its anchor is gone.
    if log_check(conn)?.is_none() {
        // An expiry dropped the cursor and anchor and kept them as the log position.
        let (cursor, anchor) = match super::meta_get(conn, super::META_EVENT_CURSOR)? {
            Some(cursor) => (Some(cursor), anchor(conn)?),
            None => match super::refill(conn)? {
                Some(refill) => (Some(refill.cursor), anchor(conn)?),
                None => super::log_position(conn)?.map_or((None, None), |position| {
                    (Some(position.cursor), position.anchor)
                }),
            },
        };
        if let (Some(cursor), Some((anchor, print))) =
            (cursor.as_deref().and_then(crate::reach::cursor), anchor)
            && (1..=cursor).contains(&anchor)
        {
            super::meta_set(
                conn,
                META_LOG_CHECK,
                &serde_json::to_string(&LogCheck {
                    cursor,
                    anchor,
                    print,
                })?,
            )?;
        }
    }
    Ok(())
}

/// `device/restored-aged-cursor-checked`: sets aside each item the copy holds at the version and fingerprint the server answered for this device's last kept write to it, before a fill in place replaces it.
pub(crate) fn hold_answered(conn: &Connection) -> Result<(), CoreError> {
    hold_states(conn)?;
    let last: Vec<(String, i64, String)> = conn
        .prepare_cached(&format!(
            "SELECT id, version, fingerprint FROM (
               SELECT id, version, fingerprint,
                      row_number() OVER (PARTITION BY id ORDER BY answered_at DESC, write_id DESC) AS n
                 FROM answer_receipts
                WHERE subject = 'item' AND removal = 0 AND {}
                  AND version IS NOT NULL AND fingerprint IS NOT NULL)
              WHERE n = 1",
            kept("answer_receipts", 1)
        ))?
        .query_map([shown_floor(now_millis())], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?
        .collect::<Result<_, _>>()?;
    let mut ids = Vec::new();
    for (id, version, print) in last {
        let Some(item) = super::reads::items_by_ids(conn, std::slice::from_ref(&id))?.pop() else {
            continue;
        };
        let held = beneath_item(conn, &id)?.unwrap_or(item);
        if held.version == version && held.fingerprint().as_deref() == Some(print.as_str()) {
            ids.push((Subject::Item, id));
        }
    }
    hold_named(conn, &ids)
}

// An item of a type the copy does not hold, or an edge whose from item it does not hold, is set aside: the comparison asks the server.
fn still_read(
    conn: &Connection,
    reach: &crate::reach::Readable,
    subject: Subject,
    id: &str,
) -> Result<bool, CoreError> {
    let item_type = |id: &str| -> Result<Option<String>, CoreError> {
        Ok(conn
            .prepare_cached("SELECT type FROM items WHERE id = ?1")?
            .query_row([id], |row| row.get(0))
            .optional()?)
    };
    Ok(match subject {
        Subject::Item => item_type(id)?.is_none_or(|held| reach.reads_type(&held)),
        Subject::Edge => match super::reads::edge_by_id(conn, id)? {
            Some(edge) => {
                reach.reads_edge_type(&edge.edge_type)
                    && item_type(&edge.from_id)?.is_none_or(|held| reach.reads_type(&held))
            }
            None => true,
        },
    })
}

pub(crate) fn restore_held(conn: &Connection) -> Result<bool, CoreError> {
    Ok(super::meta_get(conn, META_RESTORE_FOUND)?.is_some())
}

/// Whether a fill with no restore found compares the answers no event has shown.
pub(crate) fn checking(conn: &Connection) -> Result<bool, CoreError> {
    Ok(super::meta_get(conn, META_CHECKING)?.is_some())
}

pub(crate) fn comparing(conn: &Connection) -> Result<bool, CoreError> {
    Ok(restore_held(conn)?
        || holds_back(conn)?
        || checking(conn)?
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
                          WHERE id = ?1 AND type NOT LIKE 'system.%'",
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
    beneath_items(conn, ids, &mut super::reads::Unreadable::Refuse, |item| {
        hold(conn, (Subject::Item, &item.id), &item, RowAt::of_item)
    })
}

fn hold_edges(conn: &Connection, edges: Vec<(String, String, String)>) -> Result<(), CoreError> {
    beneath_edges(conn, edges, |edge| {
        hold(conn, (Subject::Edge, &edge.id), &edge, RowAt::of_edge)
    })
}

pub(super) fn beneath_items(
    conn: &Connection,
    ids: &[String],
    unreadable: &mut super::reads::Unreadable,
    mut take: impl FnMut(Item) -> Result<(), CoreError>,
) -> Result<(), CoreError> {
    for batch in ids.chunks(500) {
        for item in super::reads::items_by_ids_with(conn, batch, unreadable)? {
            if unreadable.why(&item.id).is_some()
                || !untaken_creates_for_item(conn, &item.id)?.is_empty()
            {
                continue;
            }
            take(beneath_item(conn, &item.id)?.unwrap_or(item))?;
        }
    }
    Ok(())
}

pub(super) fn beneath_edges(
    conn: &Connection,
    edges: Vec<(String, String, String)>,
    mut take: impl FnMut(Edge) -> Result<(), CoreError>,
) -> Result<(), CoreError> {
    for (id, from_id, to_id) in edges {
        if !untaken_create_for_edge(conn, &id)?.is_empty()
            || !untaken_creates_for_item(conn, &from_id)?.is_empty()
            || !untaken_creates_for_item(conn, &to_id)?.is_empty()
        {
            continue;
        }
        let held = match beneath_edge(conn, &id)? {
            Some(edge) => Some(edge),
            None => super::reads::edge_by_id(conn, &id)?,
        };
        if let Some(edge) = held {
            take(edge)?;
        }
    }
    Ok(())
}

pub(crate) fn held_bytes(conn: &Connection) -> Result<Vec<String>, CoreError> {
    Ok(conn
        .prepare_cached(
            "SELECT DISTINCT json_extract(row, '$.properties.blob_ref')
               FROM (SELECT subject, row FROM held_back UNION ALL SELECT subject, row FROM fill_aside)
              WHERE subject = 'item' AND json_valid(row)
                AND json_type(row, '$.properties.blob_ref') = 'text'",
        )?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?)
}

// The first set-aside wins, except over what this device's later writes made of it.
fn hold<T: serde::Serialize + serde::de::DeserializeOwned>(
    conn: &Connection,
    (subject, id): (Subject, &str),
    row: &T,
    at: impl Fn(&T) -> RowAt,
) -> Result<(), CoreError> {
    let text = serde_json::to_string(row)?;
    let added = conn
        .prepare_cached("INSERT OR IGNORE INTO held_back (subject, id, row) VALUES (?1, ?2, ?3)")?
        .execute(params![subject_name(subject), id, text])?;
    if added == 0
        && let Some(held) = held_row::<T>(conn, subject, id)?
        && let now = at(row)
        && made_from(
            conn,
            (subject, id),
            (now.version, now.fingerprint.as_deref()),
            &at(&held),
        )?
    {
        conn.prepare_cached("UPDATE held_back SET row = ?3 WHERE subject = ?1 AND id = ?2")?
            .execute(params![subject_name(subject), id, text])?;
    }
    Ok(())
}

/// Whether this device's answered writes lead from `held` to `now`, each made from the outcome of the one before (`device/receipt-keeps-base`).
fn made_from(
    conn: &Connection,
    (subject, id): (Subject, &str),
    now: (i64, Option<&str>),
    held: &RowAt,
) -> Result<bool, CoreError> {
    if now.0 <= held.version {
        return Ok(false);
    }
    let receipts = receipts_where(
        conn,
        "WHERE subject = ?1 AND id = ?2 AND removal = 0",
        params![subject_name(subject), id],
    )?;
    let mut reached = now;
    while reached.0 > held.version {
        let base = receipts
            .iter()
            .find(|receipt| {
                receipt
                    .content_answered()
                    .is_some_and(|(version, print)| reached == (version, Some(print)))
            })
            .map(|receipt| &receipt.base);
        reached = match base {
            Some(Base::Proven {
                version,
                fingerprint,
            }) if *version < reached.0 => (*version, Some(fingerprint)),
            _ => return Ok(false),
        };
    }
    Ok(reached == (held.version, held.fingerprint.as_deref()))
}

fn holds_back(conn: &Connection) -> Result<bool, CoreError> {
    Ok(conn
        .prepare_cached("SELECT 1 FROM held_back LIMIT 1")?
        .query_row([], |_| Ok(()))
        .optional()?
        .is_some())
}

/// The rows set aside that the fill under way has not judged.
pub(crate) fn held_back(conn: &Connection) -> Result<(Vec<Item>, Vec<Edge>), CoreError> {
    let mut statement = conn.prepare(
        "SELECT subject, row FROM held_back
          WHERE NOT EXISTS (SELECT 1 FROM meta WHERE key = 'fill_judged/row/' || id)
          ORDER BY subject, id",
    )?;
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

pub(crate) fn release_compared(conn: &Connection) -> Result<(), CoreError> {
    conn.execute("DELETE FROM held_back", [])?;
    super::meta_delete(conn, META_CHECKING)
}

pub(crate) fn release_held_back(conn: &Connection) -> Result<(), CoreError> {
    release_compared(conn)?;
    forget_judged(conn)?;
    conn.execute("DELETE FROM fill_aside", [])?;
    release_held_states(conn)?;
    super::meta_delete(conn, META_LOG_CHECK)?;
    super::meta_delete(conn, META_KEEPS_VERSION)?;
    super::meta_delete(conn, META_UNSHOWN)?;
    super::meta_delete(conn, META_RESTORE_FOUND)
}

/// This device's last move of the item into the bin, where no event has shown it.
pub(crate) fn binned_unshown(conn: &Connection, id: &str) -> Result<Option<Receipt>, CoreError> {
    Ok(receipts_where(
        conn,
        "WHERE subject = 'item' AND id = ?1 AND removal = 1 AND seen = 0
          ORDER BY answered_at DESC, write_id DESC LIMIT 1",
        [id],
    )?
    .pop())
}

/// The state this device's last kept restore or transition out of the bin gave an item, and when the server answered it; `None` where it binned the item again since.
pub(crate) fn own_state_change(
    conn: &Connection,
    id: &str,
) -> Result<Option<(ItemState, String)>, CoreError> {
    let found: Option<(String, Option<String>, Option<String>)> = conn
        .prepare_cached(&format!(
            "SELECT kind, body, updated_at FROM answer_receipts
              WHERE subject = 'item' AND id = ?1 AND removal = 0 AND {}
                AND kind IN ('restore_item', 'transition_item')
                AND NOT EXISTS (SELECT 1 FROM answer_receipts
                                 WHERE subject = 'item' AND id = ?1 AND removal = 1)
              ORDER BY answered_at DESC, write_id DESC LIMIT 1",
            kept("answer_receipts", 2)
        ))?
        .query_row(params![id, shown_floor(now_millis())], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .optional()?;
    let Some((kind, body, Some(at))) = found else {
        return Ok(None);
    };
    let state = if kind == "restore_item" {
        ItemState::Active
    } else {
        let body: serde_json::Value = serde_json::from_str(body.as_deref().unwrap_or("{}"))?;
        match body.get("state").and_then(serde_json::Value::as_str) {
            Some(state) => state.parse()?,
            None => return Ok(None),
        }
    };
    Ok(Some((state, at)))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    Kept,
    Exact,
    Merge,
    Copy,
    Create,
    Refused,
    Gone,
    Occupied,
    /// Released with a base the server has not proven: decided from a fresh read.
    Unproven,
}

impl Phase {
    fn as_str(self) -> &'static str {
        match self {
            Phase::Kept => "kept",
            Phase::Exact => "exact",
            Phase::Merge => "merge",
            Phase::Copy => "copy",
            Phase::Create => "create",
            Phase::Refused => "refused",
            Phase::Gone => "gone",
            Phase::Occupied => "occupied",
            Phase::Unproven => "unproven",
        }
    }

    fn named(name: &str) -> Result<Phase, CoreError> {
        Ok(match name {
            "kept" => Phase::Kept,
            "exact" => Phase::Exact,
            "merge" => Phase::Merge,
            "copy" => Phase::Copy,
            "create" => Phase::Create,
            "refused" => Phase::Refused,
            "gone" => Phase::Gone,
            "occupied" => Phase::Occupied,
            "unproven" => Phase::Unproven,
            other => {
                return Err(CoreError::Store(format!(
                    "a recovery names {other:?}, which is no phase"
                )));
            }
        })
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Recovery {
    pub(crate) copy: Option<Item>,
    pub(crate) copy_id: String,
    /// `device/restored-original-found`: the item `details.existing_id` named.
    pub(crate) found_id: Option<String>,
    pub(crate) phase: Phase,
}

/// Records a write recovery queued, with the item as the copy held it for a content write.
pub(crate) fn keep_recovery(
    conn: &Connection,
    write_id: &str,
    item_id: &str,
    held: Option<&Item>,
) -> Result<(), CoreError> {
    conn.prepare_cached(
        "INSERT INTO recoveries (write_id, item_id, copy, copy_id, phase)
         VALUES (?1, ?2, ?3, ?4, 'kept')
         ON CONFLICT (write_id) DO UPDATE
           SET copy = excluded.copy, found_id = NULL, phase = 'kept', rebased = 0",
    )?
    .execute(params![
        write_id,
        item_id,
        held.map(serde_json::to_string).transpose()?,
        uuid::Uuid::now_v7().to_string()
    ])?;
    Ok(())
}

/// An update that named a fingerprint and was refused its base as unproven is decided from a fresh read once released (`device/unproven-edit-released`).
pub(crate) fn copy_unproven_edit(conn: &Connection, write_id: &str) -> Result<(), CoreError> {
    if in_folder(conn)? {
        return Ok(());
    }
    let Some(row) = super::queue::queued_write(conn, write_id)? else {
        return Ok(());
    };
    if row.body.get("fingerprint").is_none() {
        return Ok(());
    }
    keep_unproven(conn, &row)?;
    // The edit goes under the fresh key the release gives, as a copy with a body of its own or as queued.
    super::verdicts::mark_unsent(conn, write_id)
}

/// Keeps `row` for a release decided from a fresh read of what it names: an update with the item as the copy holds it with the edit laid on, so a copy keeps the edit whole.
pub(crate) fn keep_unproven(conn: &Connection, row: &QueuedWrite) -> Result<(), CoreError> {
    let Some(subject) = row.subject_id() else {
        return Ok(());
    };
    let held = match (row.kind, row.item_id.as_deref()) {
        (WriteKind::UpdateItem, Some(item_id)) => {
            match super::reads::items_by_ids(conn, &[item_id.to_string()])?.pop() {
                Some(mut held) => {
                    // A later edit the server took may cover what the copy shows of it.
                    let read: Option<serde_json::Value> = super::verdicts::read_of(conn, &row.id)?
                        .map(|read| serde_json::from_str(&read))
                        .transpose()?;
                    let mut tags = held.tags.clone();
                    super::laying::lay_write(conn, &mut held, &mut tags, row, read.as_ref())?;
                    Some(held)
                }
                None => None,
            }
        }
        _ => None,
    };
    keep_recovery(conn, &row.id, subject, held.as_ref())?;
    set_phase(conn, &row.id, Phase::Unproven)
}

type StoredRecovery = (Option<String>, String, Option<String>, String);

fn parse_recovery((copy, copy_id, found_id, phase): StoredRecovery) -> Result<Recovery, CoreError> {
    Ok(Recovery {
        copy: copy.as_deref().map(serde_json::from_str).transpose()?,
        copy_id,
        found_id,
        phase: Phase::named(&phase)?,
    })
}

pub(crate) fn recovery(conn: &Connection, write_id: &str) -> Result<Option<Recovery>, CoreError> {
    conn.prepare_cached(
        "SELECT copy, copy_id, found_id, phase FROM recoveries WHERE write_id = ?1",
    )?
    .query_row([write_id], |row| {
        Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
    })
    .optional()?
    .map(parse_recovery)
    .transpose()
}

/// Lets go of a record that does not parse, which would fail every send of its write; answers whether it did. An error SQLite gives is no proof about the record.
pub(crate) fn let_go_unread(conn: &Connection, write_id: &str) -> Result<bool, CoreError> {
    let stored = conn
        .prepare_cached(
            "SELECT copy, copy_id, found_id, phase, next_base FROM recoveries WHERE write_id = ?1",
        )?
        .query_row([write_id], |row| {
            let stored: StoredRecovery = (row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?);
            Ok((stored, row.get::<_, Option<String>>(4)?))
        })
        .optional();
    let reads = match stored {
        Ok(None) => true,
        Ok(Some((stored, next))) => {
            parse_recovery(stored).is_ok() && next.is_none_or(|next| parse_next_base(&next).is_ok())
        }
        Err(error) if error.sqlite_error_code().is_some() => return Err(error.into()),
        Err(_) => false,
    };
    if reads {
        return Ok(false);
    }
    forget_recovery(conn, write_id)?;
    Ok(true)
}

/// Whether a write blocked `server_restored` lacks the record it was kept with. A refused create of a conflicted copy never has one.
pub(crate) fn record_lost(conn: &Connection, write: &QueuedWrite) -> Result<bool, CoreError> {
    Ok(
        write.blocked_reason() == Some(BlockedReason::ServerRestored)
            && write.body.get("conflicted_copy_of").is_none()
            && recovery(conn, &write.id)?.is_none(),
    )
}

/// The edits of the item that wait to become conflicted copies, or for the server to prove what they name: the copy shows each over the server's item.
pub(crate) fn waiting_copies(conn: &Connection, item: &str) -> Result<Vec<QueuedWrite>, CoreError> {
    if in_folder(conn)? {
        return Ok(Vec::new());
    }
    super::queue::read_writes(
        conn,
        &format!("WHERE item_id = ?1 AND {WAITS_AS_COPY}"),
        [item],
    )
}

/// Whether a restore or a release keeps the write in a way of its own.
pub(crate) fn kept_otherwise(conn: &Connection, write_id: &str) -> Result<bool, CoreError> {
    Ok(conn.query_row_cached(
        "SELECT EXISTS (SELECT 1 FROM recoveries WHERE write_id = ?1 AND phase <> 'unproven')",
        [write_id],
        |row| row.get(0),
    )?)
}

pub(crate) fn names_unshown(conn: &Connection, write_id: &str) -> Result<bool, CoreError> {
    Ok(super::write_state::exact_unshown(conn, write_id)?
        || conn.query_row_cached(
            "SELECT EXISTS (SELECT 1 FROM recoveries WHERE write_id = ?1 AND copy IS NOT NULL
                                                       AND phase IN ('unproven', 'copy'))",
            [write_id],
            |row| row.get(0),
        )?)
}

pub(crate) fn waits_as_copy(conn: &Connection, write_id: &str) -> Result<bool, CoreError> {
    Ok(conn.query_row_cached(
        &format!("SELECT EXISTS (SELECT 1 FROM queue WHERE id = ?1 AND {WAITS_AS_COPY})"),
        [write_id],
        |row| row.get(0),
    )?)
}

/// The version an item is shown at: minus the server's while an edit of it waits to become a conflicted copy, since that version does not hold the text the copy shows. A save made on that text names it, and is refused once the copy is made or the server's item moves.
pub(crate) fn at_version_shown(conn: &Connection, items: &mut [Item]) -> Result<(), CoreError> {
    let any: bool = conn.query_row_cached(
        "SELECT EXISTS (SELECT 1 FROM recoveries)
                 OR EXISTS (SELECT 1 FROM meta
                             WHERE key >= 'refused_when_moved/' AND key < 'refused_when_moved0')",
        [],
        |row| row.get(0),
    )?;
    if !any || in_folder(conn)? {
        return Ok(());
    }
    let waiting: HashSet<String> = conn
        .prepare_cached(&format!("SELECT item_id FROM queue WHERE {WAITS_AS_COPY}"))?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    for item in items {
        if waiting.contains(&item.id) && !super::is_system(&item.r#type) {
            item.version = -item.version;
        }
    }
    Ok(())
}

// An exact edit made over such text waits to be refused.
const WAITS_AS_COPY: &str = "kind = 'update_item'
    AND (verdict IS NULL OR verdict IN ('blocked', 'dead'))
    AND (EXISTS (SELECT 1 FROM recoveries
                  WHERE recoveries.write_id = queue.id AND recoveries.copy IS NOT NULL
                    AND recoveries.phase IN ('unproven', 'copy'))
         OR EXISTS (SELECT 1 FROM meta
                     WHERE meta.key = 'refused_when_moved/' || queue.id AND meta.value = 'unshown'))";

/// Whether an edit made over text that waits to become a conflicted copy must wait with it: the server refused that copy.
pub(crate) fn behind_refused_copy(conn: &Connection, row: &QueuedWrite) -> Result<bool, CoreError> {
    Ok(conn.query_row_cached(
        "SELECT EXISTS (
           SELECT 1 FROM queue AS behind
             JOIN recoveries AS own ON own.write_id = behind.id AND own.phase = 'unproven'
             JOIN queue AS ahead ON ahead.item_id = behind.item_id AND ahead.seq < behind.seq
                                AND ahead.kind = 'update_item' AND ahead.verdict IN ('blocked', 'dead')
             JOIN recoveries AS asked ON asked.write_id = ahead.id AND asked.phase = 'copy'
            WHERE behind.id = ?1 AND behind.kind = 'update_item')",
        [&row.id],
        |row| row.get(0),
    )?)
}

pub(crate) fn set_phase(conn: &Connection, write_id: &str, phase: Phase) -> Result<(), CoreError> {
    if phase == Phase::Copy
        && !waits_as_copy(conn, write_id)?
        && let Some(write) = super::queue::queued_write(conn, write_id)?
    {
        super::own_text::note_own_text(conn, &write, None)?;
    }
    conn.prepare_cached("UPDATE recoveries SET phase = ?2 WHERE write_id = ?1")?
        .execute(params![write_id, phase.as_str()])?;
    Ok(())
}

/// `device/restored-original-occupied`: kept blocked, with the item the refusal named, if any.
pub(crate) fn set_occupied(
    conn: &Connection,
    write_id: &str,
    found_id: Option<&str>,
) -> Result<(), CoreError> {
    conn.prepare_cached(
        "UPDATE recoveries SET phase = 'occupied', found_id = ?2 WHERE write_id = ?1",
    )?
    .execute(params![write_id, found_id])?;
    Ok(())
}

/// `device/conflicted-copy-id-reused`: a fresh ID, recorded before the copy is asked for again.
pub(crate) fn fresh_copy_id(conn: &Connection, write_id: &str) -> Result<String, CoreError> {
    let id = uuid::Uuid::now_v7().to_string();
    conn.prepare_cached("UPDATE recoveries SET copy_id = ?2 WHERE write_id = ?1")?
        .execute(params![write_id, id])?;
    Ok(id)
}

pub(crate) fn in_folder(conn: &Connection) -> Result<bool, CoreError> {
    Ok(super::meta_get(conn, crate::folder::settings_file::META_FOLDER)?.is_some())
}

const META_ROLLED_BACK: &str = "folder_server_restored";

const META_STREAM_UNCHECKED: &str = "folder_stream_unchecked";

/// `folder-setup/restored-checked-before-send`: in a folder's store, marks that the copy takes events from a stream whose restore checks have not passed.
pub(crate) fn taking_unchecked(conn: &Connection) -> Result<(), CoreError> {
    if in_folder(conn)? && super::meta_get(conn, META_STREAM_UNCHECKED)?.is_none() {
        super::meta_set(conn, META_STREAM_UNCHECKED, "1")?;
    }
    Ok(())
}

pub(crate) fn stream_checked(conn: &Connection) -> Result<(), CoreError> {
    super::meta_delete(conn, META_STREAM_UNCHECKED)
}

/// `folder-setup/restored-checked-before-send`: the reason a pull gives for refusing a copy that took events from a stream whose restore checks have not passed.
pub(crate) const CHECKS_PENDING: &str = "restore_checks_pending";

/// Whether the copy holds events of a stream whose restore checks have not passed, which no pull writes into the directory.
pub(crate) fn stream_unchecked(conn: &Connection) -> Result<bool, CoreError> {
    Ok(super::meta_get(conn, META_STREAM_UNCHECKED)?.is_some())
}

/// On the store's clock, when the last stream whose events were all taken to the head was asked for.
const META_CAUGHT_UP: &str = "caught_up_at";

pub(crate) fn caught_up(conn: &Connection, opened: i64) -> Result<(), CoreError> {
    if in_folder(conn)? {
        super::meta_set(conn, META_CAUGHT_UP, &opened.to_string())?;
    }
    Ok(())
}

/// `folder-setup/own-write-unread`: whether the copy holds an item behind the server's answer to this device's own write of it, with the read after that answer still owed and no catch-up completed since.
pub(crate) fn behind_own_write(conn: &Connection) -> Result<bool, CoreError> {
    let caught_up: i64 = super::meta_get(conn, META_CAUGHT_UP)?
        .and_then(|opened| opened.parse().ok())
        .unwrap_or(i64::MIN);
    Ok(conn.query_row_cached(
        "SELECT EXISTS (
           SELECT 1 FROM read_backs AS owed
             CROSS JOIN items ON items.id = owed.id
             CROSS JOIN answer_receipts AS answer
               ON answer.subject = 'item' AND answer.id = owed.id
              AND answer.version > items.version AND answer.answered_at > ?1
            WHERE owed.subject = 'item')",
        [caught_up],
        |row| row.get(0),
    )?)
}

/// Whether the stream has yet to show an answer that named a conflicted copy, `copy` or any. The copy's edges come before the event that shows it (`versions/copy-edges-announced`), and no read of the copy brings them.
pub(crate) fn conflicted_copy_unread(
    conn: &Connection,
    copy: Option<&str>,
) -> Result<bool, CoreError> {
    Ok(conn.query_row_cached(
        "SELECT EXISTS (
           SELECT 1 FROM answer_receipts
            WHERE seen = 0 AND conflicted_copy_id IS NOT NULL
              AND conflicted_copy_id = ifnull(?1, conflicted_copy_id))",
        [copy],
        |row| row.get(0),
    )?)
}

pub(super) fn is_answered_copy(conn: &Connection, id: &str) -> Result<bool, CoreError> {
    Ok(conn.query_row_cached(
        "SELECT EXISTS (SELECT 1 FROM answer_receipts WHERE conflicted_copy_id = ?1)",
        [id],
        |row| row.get(0),
    )?)
}

/// The reason a folder gives for writing no file while [`behind_own_write`].
pub(crate) const OWN_WRITE_UNREAD: &str = "own_write_unread";

/// `folder-setup/restored-stops`: in a folder's store, keeps the mark that stops the folder until `folders remove`, and answers the expiry that ends the operation. Elsewhere `None`, and device recovery runs.
pub(crate) fn rolled_back(conn: &Connection) -> Result<Option<CoreError>, CoreError> {
    if !in_folder(conn)? {
        return Ok(None);
    }
    if super::meta_get(conn, META_ROLLED_BACK)?.is_none() {
        super::meta_set(conn, META_ROLLED_BACK, &super::now_iso())?;
    }
    Ok(Some(server_restored()))
}

pub(crate) fn server_restored() -> CoreError {
    CoreError::expired(crate::http::SERVER_RESTORED)
}

/// Whether the folder stopped for a rollback: the mark, or in a folder's store the copy a release before the mark set aside on proof that the log ended behind its cursor.
pub(crate) fn found_rolled_back(conn: &Connection) -> Result<bool, CoreError> {
    if super::meta_get(conn, META_ROLLED_BACK)?.is_some() {
        return Ok(true);
    }
    Ok(in_folder(conn)? && restore_held(conn)?)
}

/// `folder-setup/restored-upgrade-stops` and `folder-setup/restored-upgrade-discards`: in a folder's store, marks a proof a release before the mark left, and discards the writes its recovery blocked to put back, which a false alarm also queued. An edit blocked as unproven stays.
pub(crate) fn mark_part_way(conn: &Connection) -> Result<(), CoreError> {
    if !in_folder(conn)? {
        return Ok(());
    }
    if super::meta_get(conn, META_ROLLED_BACK)?.is_none() && restore_held(conn)? {
        super::meta_set(conn, META_ROLLED_BACK, &super::now_iso())?;
    }
    let recovering: Vec<String> = conn
        .prepare_cached(
            "SELECT queue.id FROM queue
               JOIN recoveries ON recoveries.write_id = queue.id
              WHERE queue.verdict = 'blocked' AND queue.reason = 'server_restored'
                AND recoveries.phase <> 'unproven'",
        )?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    for id in &recovering {
        let Some(write) = super::queued_write(conn, id)? else {
            continue;
        };
        // The copy takes back the row beneath the write and reads it from the server again, and the file is read again and sent where it differs.
        if let Some(owed) = super::owed_of(conn, &write)? {
            super::owe_read_back(conn, &owed)?;
        }
        if write.kind.carries_content()
            && let Some(item) = write.item_id.as_deref()
        {
            crate::folder::state::untake(conn, item)?;
        }
        super::verdicts::stop_waiting_on(conn, id)?;
        super::withdraw(conn, &write, &[])?;
        conn.prepare_cached("DELETE FROM recoveries WHERE write_id = ?1")?
            .execute([id])?;
    }
    Ok(())
}

/// The base and body an answer gave a recovery write, taken by `take_next_base` in the step that blocks it. A `kind` turns the write into one of that kind, which no longer holds what waited on it.
pub(crate) fn set_next_base(
    conn: &Connection,
    write_id: &str,
    version: i64,
    fingerprint: Option<&str>,
    body: &serde_json::Value,
    kind: Option<WriteKind>,
) -> Result<(), CoreError> {
    let next = serde_json::json!({
        "version": version,
        "fingerprint": fingerprint,
        "body": body,
        "kind": kind.map(WriteKind::as_str),
    });
    conn.prepare_cached("UPDATE recoveries SET next_base = ?2 WHERE write_id = ?1")?
        .execute(params![write_id, next.to_string()])?;
    Ok(())
}

fn parse_next_base(next: &str) -> Result<(i64, serde_json::Value), CoreError> {
    let next: serde_json::Value = serde_json::from_str(next)?;
    let version = next["version"]
        .as_i64()
        .ok_or_else(|| CoreError::Store("a recovery's next base names no version".into()))?;
    Ok((version, next))
}

/// `device/restored-lifecycle-changed-base` and `device/restored-edge-changed-base`.
pub(crate) fn take_next_base(conn: &Connection, write_id: &str) -> Result<(), CoreError> {
    let next: Option<Option<String>> = conn
        .prepare_cached("SELECT next_base FROM recoveries WHERE write_id = ?1")?
        .query_row([write_id], |row| row.get(0))
        .optional()?;
    let Some(Some(next)) = next else {
        return Ok(());
    };
    let (version, next) = parse_next_base(&next)?;
    super::queue::set_base(conn, write_id, version, next["fingerprint"].as_str())?;
    super::queue::set_payload(conn, write_id, &next["body"].to_string())?;
    if let Some(kind) = next["kind"].as_str() {
        conn.execute_cached(
            "UPDATE queue SET kind = ?2 WHERE id = ?1",
            params![write_id, kind],
        )?;
        super::stop_waiting_on(conn, write_id)?;
    }
    conn.prepare_cached("UPDATE recoveries SET rebased = 1, next_base = NULL WHERE write_id = ?1")?
        .execute([write_id])?;
    Ok(())
}

/// `device/restored-rebased-release-one`.
pub(crate) fn rebased(conn: &Connection, write_id: &str) -> Result<bool, CoreError> {
    Ok(conn
        .prepare_cached("SELECT 1 FROM recoveries WHERE write_id = ?1 AND rebased = 1")?
        .query_row([write_id], |_| Ok(()))
        .optional()?
        .is_some()
        || crate::kept_rows::rebased(conn, write_id)?)
}

/// Whether an archive `device/restored-archive-from-bin` queued waits on this restore.
pub(crate) fn archive_behind(conn: &Connection, write_id: &str) -> Result<bool, CoreError> {
    Ok(super::queue::read_writes(
        conn,
        "WHERE EXISTS (SELECT 1 FROM json_each(queue.depends_on) AS named WHERE named.value = ?1)",
        [write_id],
    )?
    .iter()
    .any(|row| moved_to(row) == Some(ItemState::Archived.as_str())))
}

pub(crate) fn forget_recovery(conn: &Connection, write_id: &str) -> Result<(), CoreError> {
    conn.prepare_cached("DELETE FROM recoveries WHERE write_id = ?1")?
        .execute([write_id])?;
    Ok(())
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

    fn purge_of(id: &str, version: i64, created_at: &str, updated_at: &str) -> EventPayload {
        let mut payload = event_at(id, version, "2026-11-19T10:00:00.000Z");
        payload.event_type = "item.purged".into();
        if let Some(item) = payload.item.as_mut() {
            item.created_at = created_at.into();
            item.updated_at = updated_at.into();
            item.tier = Some("library".into());
        }
        payload
    }

    #[test]
    fn a_purge_shows_the_receipts_of_the_life_it_ended_and_none_of_a_later_one() {
        let conn = testing::conn();
        let create = queued(&conn, WriteKind::CreateItem, "a", None);
        keep_receipt(
            &conn,
            &create,
            Some(r#"{"item":{"id":"a","version":1,"updated_at":"2026-11-19T11:00:00.000Z"}}"#),
        )
        .unwrap();
        let mut made_again = testing::note("a", "t", "b", "2026-11-19T11:00:00.000Z");
        made_again.created_at = "2026-11-19T11:00:00.000Z".into();
        store::upsert_item(&conn, &made_again, None, &Default::default()).unwrap();

        let earlier_life = purge_of(
            "a",
            5,
            "2026-11-19T09:00:00.000Z",
            "2026-11-19T12:00:00.000Z",
        );
        receipts_seen(&conn, "item.purged", &earlier_life).unwrap();
        assert_eq!(unseen(&conn), vec![("a".into(), Some(1), false)]);

        // The witness: a purge of the copy's own life shows it, though stamped before the write.
        let same_life = purge_of(
            "a",
            1,
            "2026-11-19T11:00:00.000Z",
            "2026-11-19T10:00:00.000Z",
        );
        receipts_seen(&conn, "item.purged", &same_life).unwrap();
        assert_eq!(unseen(&conn), vec![]);
    }

    const LIFE: &str = "2026-11-19T09:00:00.000Z";

    fn answered_at(version: i64, created_at: &str) -> String {
        serde_json::json!({ "item": {
            "id": "a", "version": version, "created_at": created_at,
            "updated_at": "2026-11-19T11:00:00.000Z",
        }})
        .to_string()
    }

    fn answer(conn: &Connection, write: &QueuedWrite, body: &str) {
        conn.execute(
            "UPDATE queue SET verdict = 'accepted' WHERE id = ?1",
            [&write.id],
        )
        .unwrap();
        keep_receipt(conn, write, Some(body)).unwrap();
    }

    fn sent(conn: &Connection, kind: WriteKind, id: &str) -> QueuedWrite {
        let write = queued(conn, kind, id, Some(1));
        super::super::verdicts::mark_sent(conn, &write.id).unwrap();
        write
    }

    fn events_taken(conn: &Connection) -> i64 {
        conn.query_row("SELECT count(*) FROM events_taken", [], |row| row.get(0))
            .unwrap()
    }

    #[test]
    fn an_answer_recorded_after_the_stream_took_a_purge_of_its_life_at_its_version_or_later_is_shown()
     {
        let purged =
            |version: i64, life: &str| purge_of("a", version, life, "2026-11-19T12:00:00.000Z");
        for (taken, shown) in [
            (purged(2, LIFE), true),
            (purged(3, LIFE), true),
            (purged(1, LIFE), false),
            (purged(3, "2026-11-19T08:00:00.000Z"), false),
        ] {
            let conn = testing::conn();
            let update = sent(&conn, WriteKind::UpdateItem, "a");
            receipts_seen(&conn, "item.purged", &taken).unwrap();
            assert_eq!(events_taken(&conn), 1);

            answer(&conn, &update, &answered_at(2, LIFE));

            let left = if shown {
                vec![]
            } else {
                vec![("a".into(), Some(2), false)]
            };
            assert_eq!(unseen(&conn), left, "{taken:?}");
            assert_eq!(events_taken(&conn), 0, "kept once no write to it waits");
        }
    }

    #[test]
    fn an_event_is_kept_only_while_a_sent_write_to_its_row_waits() {
        for (row, sent_, verdict, kept) in [
            ("a", true, None, 1),
            ("a", true, Some("blocked"), 1),
            ("a", true, Some("dead"), 1),
            ("a", false, None, 0),
            ("a", false, Some("blocked"), 0),
            ("a", true, Some("accepted"), 0),
            ("b", true, None, 0),
        ] {
            let conn = testing::conn();
            let write = if sent_ {
                sent(&conn, WriteKind::UpdateItem, row)
            } else {
                queued(&conn, WriteKind::UpdateItem, row, Some(1))
            };
            conn.execute(
                "UPDATE queue SET verdict = ?2 WHERE id = ?1",
                params![write.id, verdict],
            )
            .unwrap();
            receipts_seen(&conn, "item.purged", &purge_of("a", 2, LIFE, LIFE)).unwrap();
            assert_eq!(events_taken(&conn), kept, "{row} sent {sent_} {verdict:?}");
        }
    }

    #[test]
    fn an_answer_recorded_after_the_stream_took_its_own_event_and_a_later_one_is_shown_by_it() {
        let titled = |title: &str, version: i64, life: &str| {
            let mut item = testing::note("a", title, "b", LIFE);
            item.version = version;
            item.created_at = life.into();
            item
        };
        let earlier = "2026-11-19T08:00:00.000Z";
        for (kind, answered, life, shown) in [
            (WriteKind::UpdateItem, "mine", LIFE, true),
            (WriteKind::UpdateItem, "other", LIFE, false),
            (WriteKind::UpdateItem, "mine", earlier, false),
            (WriteKind::TransitionItem, "mine", LIFE, false),
        ] {
            let conn = testing::conn();
            let write = sent(&conn, kind, "a");
            for item in [titled("mine", 2, life), titled("later", 3, life)] {
                let event = EventPayload {
                    event_type: "item.updated".into(),
                    item: Some(item),
                    ..EventPayload::default()
                };
                receipts_seen(&conn, "item.updated", &event).unwrap();
            }
            assert_eq!(events_taken(&conn), 2);

            let print = titled(answered, 2, LIFE).fingerprint();
            answer(
                &conn,
                &write,
                &serde_json::json!({ "item": {
                    "id": "a", "version": 2, "created_at": LIFE,
                    "updated_at": "2026-11-19T11:00:00.000Z", "fingerprint": print,
                }})
                .to_string(),
            );

            let left = if shown {
                vec![]
            } else {
                vec![("a".into(), Some(2), false)]
            };
            assert_eq!(
                unseen(&conn),
                left,
                "{kind:?} answered {answered} after {life}"
            );
        }
    }

    #[test]
    fn a_purge_taken_while_the_write_is_dead_shows_the_answer_its_release_records() {
        let conn = testing::conn();
        let update = sent(&conn, WriteKind::UpdateItem, "a");
        receipts_seen(&conn, "item.purged", &purge_of("a", 2, LIFE, LIFE)).unwrap();
        conn.execute(
            "UPDATE queue SET verdict = 'dead' WHERE id = ?1",
            [&update.id],
        )
        .unwrap();
        receipts_seen(&conn, "item.purged", &purge_of("a", 3, LIFE, LIFE)).unwrap();
        assert_eq!(events_taken(&conn), 2);
        assert!(super::super::verdicts::release(&conn, &update.id).unwrap());
        super::super::verdicts::mark_sent(&conn, &update.id).unwrap();
        receipts_seen(&conn, "item.purged", &purge_of("a", 4, LIFE, LIFE)).unwrap();
        assert_eq!(events_taken(&conn), 3);

        answer(&conn, &update, &answered_at(3, LIFE));

        assert_eq!(unseen(&conn), vec![]);
    }

    #[test]
    fn an_event_taken_under_a_log_anchor_the_device_since_let_go_of_shows_no_answer() {
        type LetGo = fn(&Connection) -> Result<(), CoreError>;
        let restore_found: LetGo = hold_copy;
        let anchor_forgotten: LetGo = forget_anchor;
        for (let_go, shown) in [
            (None, true),
            (Some(restore_found), false),
            (Some(anchor_forgotten), false),
        ] {
            let conn = testing::conn();
            let update = sent(&conn, WriteKind::UpdateItem, "a");
            let mut item = testing::note("a", "mine", "b", LIFE);
            item.version = 2;
            item.created_at = LIFE.into();
            let print = item.fingerprint();
            let own = EventPayload {
                event_type: "item.updated".into(),
                item: Some(item),
                ..EventPayload::default()
            };
            receipts_seen(&conn, "item.updated", &own).unwrap();
            assert_eq!(events_taken(&conn), 1);
            if let Some(let_go) = let_go {
                let_go(&conn).unwrap();
                send_afresh(&conn, &update.id).unwrap();
                super::super::verdicts::mark_sent(&conn, &update.id).unwrap();
            }

            answer(
                &conn,
                &update,
                &serde_json::json!({ "item": {
                    "id": "a", "version": 2, "created_at": LIFE,
                    "updated_at": "2026-11-19T11:00:00.000Z", "fingerprint": print,
                }})
                .to_string(),
            );

            let left = if shown {
                vec![]
            } else {
                vec![("a".into(), Some(2), false)]
            };
            assert_eq!(unseen(&conn), left, "let go {}", let_go.is_some());
        }
    }

    #[test]
    fn a_purge_taken_before_the_answer_shows_it_after_the_store_is_opened_again() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite");
        let opened = || {
            let conn = store::open(&path).unwrap();
            store::Removals::serve(&std::sync::Arc::default(), &conn).unwrap();
            conn
        };
        let update = {
            let conn = opened();
            let update = sent(&conn, WriteKind::UpdateItem, "a");
            receipts_seen(&conn, "item.purged", &purge_of("a", 2, LIFE, LIFE)).unwrap();
            update
        };
        let conn = opened();
        answer(&conn, &update, &answered_at(2, LIFE));
        assert_eq!(unseen(&conn), vec![]);
    }

    #[test]
    fn a_purge_taken_longer_ago_than_a_shown_receipt_is_kept_shows_no_answer() {
        let conn = testing::conn();
        let update = sent(&conn, WriteKind::UpdateItem, "a");
        receipts_seen(&conn, "item.purged", &purge_of("a", 2, LIFE, LIFE)).unwrap();
        conn.execute(
            "UPDATE events_taken SET taken_at = ?1",
            [shown_floor(now_millis()) - 1],
        )
        .unwrap();

        answer(&conn, &update, &answered_at(2, LIFE));

        assert_eq!(unseen(&conn), vec![("a".into(), Some(2), false)]);
        assert_eq!(events_taken(&conn), 0);
    }

    #[test]
    fn a_purge_shows_a_receipt_kept_with_no_fingerprint_of_an_id_the_copy_holds_no_row_of() {
        let conn = testing::conn();
        let create = queued(&conn, WriteKind::CreateItem, "a", None);
        keep_receipt(
            &conn,
            &create,
            Some(r#"{"item":{"id":"a","version":1,"updated_at":"2026-11-19T11:00:00.000Z"}}"#),
        )
        .unwrap();
        assert_eq!(unseen(&conn), vec![("a".into(), Some(1), false)]);

        let purge = purge_of(
            "a",
            1,
            "2026-11-19T09:00:00.000Z",
            "2026-11-19T11:00:00.000Z",
        );
        receipts_seen(&conn, "item.purged", &purge).unwrap();

        assert_eq!(unseen(&conn), vec![]);
    }

    fn titled(title: &str, version: i64) -> EventPayload {
        let mut item = testing::note("a", title, "b", "2026-11-19T11:00:00.000Z");
        item.version = version;
        item.created_at = LIFE.into();
        EventPayload {
            event_type: "item.purged".into(),
            item: Some(item),
            ..EventPayload::default()
        }
    }

    fn answered_as(title: &str, version: i64) -> String {
        let print = titled(title, version).item.unwrap().fingerprint();
        serde_json::json!({ "item": {
            "id": "a", "version": version, "created_at": LIFE,
            "updated_at": "2026-11-19T11:00:00.000Z", "fingerprint": print,
        }})
        .to_string()
    }

    fn read(conn: &Connection, title: &str, version: i64) {
        let row = titled(title, version).item.unwrap();
        store::put_server_item(conn, &row, None, &marfa_rules::catalog::Catalog::empty()).unwrap();
    }

    fn streamed(conn: &Connection, title: &str, version: i64) {
        read(conn, title, version);
        receipts_seen(conn, "item.updated", &titled(title, version)).unwrap();
    }

    fn unchanged(title: &str, version: i64) -> String {
        let mut answer: serde_json::Value =
            serde_json::from_str(&answered_as(title, version)).unwrap();
        answer["acknowledged"] = true.into();
        answer.to_string()
    }

    #[test]
    fn an_answer_that_changed_nothing_is_shown_only_by_a_row_the_stream_brought() {
        type Before = fn(&Connection);
        let cases: [(&str, Before, String, bool); 12] = [
            (
                "streamed",
                |c| streamed(c, "held", 2),
                unchanged("held", 2),
                true,
            ),
            (
                "a write that changed the item",
                |c| streamed(c, "held", 2),
                answered_as("held", 2),
                false,
            ),
            (
                "another version",
                |c| streamed(c, "held", 2),
                unchanged("held", 3),
                false,
            ),
            (
                "other content",
                |c| streamed(c, "held", 2),
                unchanged("other", 2),
                false,
            ),
            (
                "read ahead of the stream",
                |c| {
                    streamed(c, "first", 1);
                    read(c, "held", 2);
                },
                unchanged("held", 2),
                false,
            ),
            (
                "read ahead of the stream after a change of its tags",
                |c| {
                    streamed(c, "held", 2);
                    let mut row = titled("held", 2).item.unwrap();
                    row.updated_at = "2026-11-19T12:00:00.000Z".into();
                    let catalog = marfa_rules::catalog::Catalog::empty();
                    store::put_server_item(c, &row, None, &catalog).unwrap();
                },
                unchanged("held", 2),
                false,
            ),
            (
                "read, and an earlier event taken since",
                |c| {
                    read(c, "held", 2);
                    receipts_seen(c, "item.updated", &titled("first", 1)).unwrap();
                },
                unchanged("held", 2),
                false,
            ),
            (
                "read before its event",
                |c| {
                    read(c, "held", 2);
                    streamed(c, "held", 2);
                },
                unchanged("held", 2),
                true,
            ),
            (
                "read again after its event",
                |c| {
                    streamed(c, "held", 2);
                    read(c, "held", 2);
                },
                unchanged("held", 2),
                true,
            ),
            (
                "read before a stream that reached its head",
                |c| {
                    read(c, "held", 2);
                    read_ahead_passed(c, now_millis() + 1).unwrap();
                },
                unchanged("held", 2),
                true,
            ),
            (
                "read before a hydration that ended",
                |c| {
                    read(c, "held", 2);
                    forget_change_receipts(c).unwrap();
                },
                unchanged("held", 2),
                true,
            ),
            (
                "read after the stream was asked for",
                |c| {
                    let opened = now_millis();
                    read(c, "held", 2);
                    read_ahead_passed(c, opened).unwrap();
                },
                unchanged("held", 2),
                false,
            ),
        ];
        for (case, before, body, shown) in cases {
            let conn = testing::conn();
            before(&conn);
            let update = queued(&conn, WriteKind::UpdateItem, "a", Some(2));
            answer(&conn, &update, &body);
            assert_eq!(unseen(&conn).is_empty(), shown, "{case}");
        }
    }

    #[test]
    fn a_move_of_state_is_not_shown_by_the_version_and_content_it_kept() {
        let conn = testing::conn();
        streamed(&conn, "held", 2);
        let restore = queued(&conn, WriteKind::RestoreItem, "a", Some(2));
        answer(&conn, &restore, &unchanged("held", 2));
        assert_eq!(unseen(&conn).len(), 1);
    }

    #[test]
    fn a_damaged_row_shows_no_answer_that_changed_nothing_and_does_not_stop_it() {
        let conn = testing::conn();
        streamed(&conn, "held", 2);
        let update = queued(&conn, WriteKind::UpdateItem, "a", Some(2));
        conn.execute("UPDATE items SET properties = '{' WHERE id = 'a'", [])
            .unwrap();
        answer(&conn, &update, &unchanged("held", 2));
        assert_eq!(unseen(&conn).len(), 1);
    }

    #[test]
    fn a_row_read_while_a_fill_runs_shows_no_answer_that_changed_nothing() {
        let conn = testing::conn();
        store::meta_set(&conn, store::META_HYDRATE_STATE, store::HYDRATE_IN_PROGRESS).unwrap();
        read(&conn, "held", 2);
        let update = queued(&conn, WriteKind::UpdateItem, "a", Some(2));
        answer(&conn, &update, &unchanged("held", 2));
        assert_eq!(unseen(&conn).len(), 1);
    }

    #[test]
    fn an_answer_that_changed_nothing_stays_unshown_with_the_write_that_made_its_version() {
        let conn = testing::conn();
        streamed(&conn, "first", 1);
        for body in [answered_as("mine", 2), unchanged("mine", 2)] {
            let update = queued(&conn, WriteKind::UpdateItem, "a", Some(1));
            answer(&conn, &update, &body);
            read(&conn, "mine", 2);
            // Whatever is known of the read, the earlier write alone keeps the later one unshown.
            store::meta_delete_under(&conn, READ_AHEAD).unwrap();
        }
        assert_eq!(unseen(&conn).len(), 2);

        receipts_seen(&conn, "item.updated", &titled("mine", 2)).unwrap();
        assert_eq!(unseen(&conn), vec![]);
    }

    #[test]
    fn an_edge_write_no_event_showed_is_still_read_after_an_answer_that_changed_nothing() {
        let edge = crate::wire::WireEdge {
            id: "e".into(),
            from_id: "a".into(),
            to_id: "b".into(),
            edge_type: "references".into(),
            version: 2,
            created_at: LIFE.into(),
            updated_at: LIFE.into(),
            properties: Default::default(),
        };
        let repeated = serde_json::json!({ "edge": edge, "acknowledged": true }).to_string();
        let conn = testing::conn();
        store::put_server_edge(&conn, &edge).unwrap();
        let ahead = queued(&conn, WriteKind::CreateEdge, "a", None);
        answer(&conn, &ahead, &repeated);
        assert_eq!(unseen(&conn).len(), 1, "read ahead of the stream");

        let conn = testing::conn();
        store::put_server_edge(&conn, &edge).unwrap();
        store::meta_delete_under(&conn, READ_AHEAD).unwrap();
        for (kind, acknowledged) in [
            (WriteKind::UpdateEdge, false),
            (WriteKind::CreateEdge, true),
        ] {
            let write = queued(&conn, kind, "a", Some(1));
            let body = serde_json::json!({ "edge": edge, "acknowledged": acknowledged });
            answer(&conn, &write, &body.to_string());
        }
        let read: Vec<_> = unseen_receipts(&conn, i64::MAX)
            .unwrap()
            .into_iter()
            .filter(|receipt| !edge_write_followed(&conn, receipt).unwrap())
            .map(|receipt| receipt.kind)
            .collect();
        assert_eq!(read.len(), 1, "{read:?}");
    }

    #[test]
    fn a_purge_shows_only_the_write_whose_version_and_fingerprint_it_carries() {
        let (first, newest) = (("a".into(), Some(2), false), ("a".into(), Some(3), false));
        for (purge, left) in [
            (titled("backed up", 1), vec![first.clone(), newest.clone()]),
            (titled("first", 2), vec![newest.clone()]),
            (titled("newest", 3), vec![first.clone()]),
            (titled("theirs", 3), vec![first.clone(), newest.clone()]),
            (titled("newest", 4), vec![first, newest]),
        ] {
            // An ID the copy holds no row of proves no more.
            for held in [true, false] {
                let conn = testing::conn();
                for (title, version) in [("first", 2), ("newest", 3)] {
                    let update = queued(&conn, WriteKind::UpdateItem, "a", Some(version - 1));
                    answer(&conn, &update, &answered_as(title, version));
                }
                if held {
                    let row = titled("newest", 3).item.unwrap();
                    store::upsert_item(&conn, &row, None, &Default::default()).unwrap();
                }
                receipts_seen(&conn, "item.purged", &purge).unwrap();
                let mut unseen = unseen(&conn);
                unseen.sort();
                assert_eq!(unseen, left, "{purge:?}, a row held: {held}");
            }
        }
    }

    #[test]
    fn a_purge_taken_before_an_answer_with_a_fingerprint_shows_it_only_where_it_carries_both() {
        for (purge, shown) in [
            (titled("mine", 2), true),
            (titled("theirs", 2), false),
            (titled("mine", 3), false),
        ] {
            let conn = testing::conn();
            let update = sent(&conn, WriteKind::UpdateItem, "a");
            receipts_seen(&conn, "item.purged", &purge).unwrap();
            assert_eq!(events_taken(&conn), 1);
            answer(&conn, &update, &answered_as("mine", 2));
            assert_eq!(unseen(&conn).is_empty(), shown, "{purge:?}");
        }
    }

    #[test]
    fn a_read_that_shows_one_write_keeps_the_row_set_aside_for_another() {
        let conn = testing::conn();
        for (title, version) in [("first", 2), ("newest", 3)] {
            let update = queued(&conn, WriteKind::UpdateItem, "a", Some(version - 1));
            answer(&conn, &update, &answered_as(title, version));
        }
        let row = Item::from_wire(titled("newest", 3).item.unwrap(), Vec::new()).unwrap();
        hold(&conn, (Subject::Item, "a"), &row, RowAt::of_item).unwrap();
        let receipts = unseen_receipts(&conn, i64::MAX).unwrap();
        for (receipt, left) in receipts.iter().zip([1, 0]) {
            receipt_confirmed(&conn, receipt).unwrap();
            assert_eq!(held_ids(&conn).len(), left);
        }
    }

    fn held_ids(conn: &Connection) -> Vec<(String, String)> {
        conn.prepare("SELECT subject, id FROM held_back ORDER BY subject, id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    #[test]
    fn a_purge_lets_go_only_of_the_life_and_content_set_aside_or_a_later_version_over_it_whatever_its_time()
     {
        let conn = testing::conn();
        let life = "2026-11-19T08:00:00.000Z";
        let mut item = testing::note("a", "t", "b", "2026-11-19T10:00:00.000Z");
        item.version = 3;
        item.created_at = life.into();
        item.tier = Some("library".into());
        let item = Item::from_wire(item, Vec::new()).unwrap();
        hold(&conn, (Subject::Item, "a"), &item, RowAt::of_item).unwrap();
        let wire = testing::wire_edge("e", "a", "b", "parent-of");
        let edge = Edge {
            id: wire.id.clone(),
            from_id: wire.from_id.clone(),
            to_id: wire.to_id.clone(),
            edge_type: wire.edge_type.clone(),
            properties: wire.properties.clone(),
            version: 2,
            created_at: wire.created_at.clone(),
            updated_at: wire.updated_at.clone(),
        };
        hold(&conn, (Subject::Edge, "e"), &edge, RowAt::of_edge).unwrap();
        let edge_deleted = |version: i64, created_at: &str| EventPayload {
            event_type: "edge.deleted".into(),
            edge: Some(crate::wire::WireEdge {
                version,
                created_at: created_at.into(),
                updated_at: "2026-11-20T00:00:00.000Z".into(),
                ..testing::wire_edge("e", "a", "b", "parent-of")
            }),
            ..EventPayload::default()
        };
        let later = "2026-11-20T00:00:00.000Z";
        let mut other_content = purge_of("a", 3, life, later);
        if let Some(purged) = other_content.item.as_mut() {
            purged.properties.insert("title".into(), "another".into());
        }

        for (kind, kept) in [
            ("item.purged", purge_of("a", 2, life, later)),
            (
                "item.purged",
                purge_of("a", 9, "2026-11-19T09:00:00.000Z", later),
            ),
            ("item.purged", other_content),
            ("item.updated", purge_of("a", 3, life, later)),
            ("edge.deleted", edge_deleted(1, &wire.created_at)),
            ("edge.deleted", edge_deleted(5, "2026-02-01T00:00:00Z")),
        ] {
            assert!(!release_purged(&conn, kind, &kept, true).unwrap());
        }
        assert_eq!(
            held_ids(&conn),
            vec![("edge".into(), "e".into()), ("item".into(), "a".into())]
        );

        // Stamped before the row set aside, as a server's clock that stepped back stamps it.
        assert!(
            release_purged(
                &conn,
                "item.purged",
                &purge_of("a", 3, life, "2026-11-19T00:00:00.000Z"),
                false,
            )
            .unwrap()
        );
        assert!(
            release_purged(
                &conn,
                "edge.deleted",
                &edge_deleted(2, &wire.created_at),
                false
            )
            .unwrap()
        );
        assert_eq!(held_ids(&conn), Vec::<(String, String)>::new());

        hold(&conn, (Subject::Item, "a"), &item, RowAt::of_item).unwrap();
        let later_version = purge_of("a", 4, life, later);
        assert!(!release_purged(&conn, "item.purged", &later_version, false).unwrap());
        assert_eq!(held_ids(&conn), vec![("item".into(), "a".into())]);
        assert!(release_purged(&conn, "item.purged", &later_version, true).unwrap());
        assert_eq!(held_ids(&conn), Vec::<(String, String)>::new());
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

    const DAY_MILLIS: i64 = 24 * 60 * 60 * 1000;

    fn kept_count(conn: &Connection) -> i64 {
        conn.query_row("SELECT count(*) FROM answer_receipts", [], |row| row.get(0))
            .unwrap()
    }

    /// Keeps an update of `a` and a delete of `b`, both answered `age` ago and shown or not.
    fn aged_pair(conn: &Connection, age: i64, seen: bool) {
        let update = queued(conn, WriteKind::UpdateItem, "a", Some(1));
        keep_receipt(conn, &update, Some(r#"{"item":{"id":"a","version":2}}"#)).unwrap();
        let delete = queued(conn, WriteKind::DeleteItem, "b", Some(4));
        keep_receipt(conn, &delete, None).unwrap();
        conn.execute(
            "UPDATE answer_receipts SET answered_at = ?1, seen = ?2",
            params![now_millis() - age, seen],
        )
        .unwrap();
    }

    fn keep_next(conn: &Connection) {
        let next = queued(conn, WriteKind::UpdateItem, "c", Some(1));
        keep_receipt(conn, &next, Some(r#"{"item":{"id":"c","version":2}}"#)).unwrap();
    }

    #[test]
    fn a_shown_receipt_older_than_thirty_days_is_neither_read_nor_kept() {
        let conn = testing::conn();
        aged_pair(&conn, 30 * DAY_MILLIS + 60_000, true);
        assert!(item_receipts(&conn, "a").unwrap().is_empty());
        assert!(removal_receipts(&conn).unwrap().is_empty());
        keep_next(&conn);
        assert_eq!(
            kept_count(&conn),
            1,
            "the next receipt kept did not let the old ones go"
        );
    }

    #[test]
    fn an_unshown_receipt_is_kept_and_read_however_old() {
        let conn = testing::conn();
        aged_pair(&conn, 3_650 * DAY_MILLIS, false);
        keep_next(&conn);
        let mut unseen = unseen(&conn);
        unseen.sort();
        assert_eq!(
            unseen,
            vec![
                ("a".into(), Some(2), false),
                ("b".into(), Some(4), true),
                ("c".into(), Some(2), false),
            ]
        );
        assert_eq!(item_receipts(&conn, "a").unwrap().len(), 1);
        assert_eq!(removal_receipts(&conn).unwrap().len(), 1);
        assert_eq!(kept_count(&conn), 3);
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
        let started = std::time::Instant::now();
        let unseen = unseen_receipts(&conn, i64::MAX).unwrap().len();
        let checked = started.elapsed();
        println!(
            "{rows} receipts: keep one {kept:?}, settle one {settled:?}, read the removals {read:?}, read the {unseen} unseen {checked:?}"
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
}
