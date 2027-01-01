use super::Cached;
use super::covered::uncovered_fields;
use super::meta::meta_get;
use super::reads::{edge_by_id, item_by_id};
use super::time::now_iso;
use super::verdicts::{RECEIPT_PENDING, payload_of, pending_landing};
use crate::error::CoreError;
use crate::model::{BlockedReason, Item, QueuedWrite, Subject, Verdict, WriteKind};
use rusqlite::{Connection, OptionalExtension, params, params_from_iter};
use serde_json::Value;
use std::collections::HashSet;
use uuid::Uuid;

pub(super) const QUEUE_COLUMNS: &str = "id, kind, item_id, to_id, edge_id, namespace, tag, \
     base_version, idempotency_key, depends_on, verdict, reason, answer, \
     conflicted_copy_id, refusals, queued_at, answered_at, blob, follows, payload, \
     environmental_streak, last_failure, row_table, batched_with, conflicts, queued_seq, \
     answered_after_seq";

pub(super) const QUEUE_SEQ_GIVEN: &str =
    "(SELECT CAST(value AS INTEGER) FROM meta WHERE key = 'queue_seq')";

pub struct NewWrite<'a> {
    pub kind: WriteKind,
    pub item_id: Option<&'a str>,
    pub to_id: Option<&'a str>,
    pub edge_id: Option<&'a str>,
    pub namespace: Option<&'a str>,
    pub tag: Option<&'a str>,
    pub blob: Option<&'a str>,
    pub base_version: Option<i64>,
    pub payload: &'a str,
    pub depends_on: &'a [String],
}

/// Refuses a body the server would refuse for its nesting (`items/json-depth`), in one pass with no tree.
fn refuse_too_deep(payload: &str) -> Result<(), CoreError> {
    let (mut depth, mut in_string, mut escaped) = (0usize, false, false);
    for byte in payload.bytes() {
        if in_string {
            match (escaped, byte) {
                (true, _) => escaped = false,
                (false, b'\\') => escaped = true,
                (false, b'"') => in_string = false,
                _ => {}
            }
            continue;
        }
        match byte {
            b'"' => in_string = true,
            b'[' | b'{' => {
                depth += 1;
                if depth > crate::MAX_JSON_DEPTH {
                    return Err(CoreError::Invalid(format!(
                        "a write nests its JSON deeper than {} levels, counting the write's own",
                        crate::MAX_JSON_DEPTH
                    )));
                }
            }
            b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    Ok(())
}

/// The idempotency key is minted here, not at send: a key minted per send
/// would let a retry of a write whose answer was lost write it twice.
pub fn enqueue(conn: &Connection, write: &NewWrite<'_>) -> Result<QueuedWrite, CoreError> {
    if let Some(item) = write.item_id {
        super::removing::refuse_removing(conn, item)?;
    }
    insert(conn, write, write_ahead(conn, write)?)
}

/// As `enqueue`, ahead of every write queued to the row.
pub(crate) fn enqueue_first(
    conn: &Connection,
    write: &NewWrite<'_>,
) -> Result<QueuedWrite, CoreError> {
    if let Some(item) = write.item_id {
        super::removing::refuse_removing(conn, item)?;
    }
    insert(conn, write, None)
}

pub fn enqueue_fresh(conn: &Connection, write: &NewWrite<'_>) -> Result<QueuedWrite, CoreError> {
    insert(conn, write, write_ahead(conn, write)?)
}

fn insert(
    conn: &Connection,
    write: &NewWrite<'_>,
    follows: Option<String>,
) -> Result<QueuedWrite, CoreError> {
    refuse_too_deep(write.payload)?;
    let id = Uuid::now_v7().to_string();
    let key = Uuid::now_v7().to_string();
    let depends_on = if write.depends_on.is_empty() {
        None
    } else {
        Some(serde_json::to_string(write.depends_on)?)
    };
    let base_fingerprint = match (write.base_version, write.kind.subject()) {
        (Some(version), Some(Subject::Item)) => match write.item_id {
            Some(item) => super::restored::fingerprint_at(conn, Subject::Item, item, version)?,
            None => None,
        },
        (Some(version), Some(Subject::Edge)) => match write.edge_id {
            Some(edge) => super::restored::fingerprint_at(conn, Subject::Edge, edge, version)?,
            None => None,
        },
        _ => None,
    };
    conn.execute_cached(
        "INSERT INTO queue (
             id, kind, item_id, to_id, edge_id, namespace, tag, blob,
             base_version, idempotency_key, payload, depends_on, queued_at,
             follows, made_for, made_for_origin, base_fingerprint
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14,
             (SELECT value FROM meta WHERE key = 'instance_id' AND value <> ''),
             (SELECT value FROM meta WHERE key = 'writer_origin'), ?15)",
        params![
            id,
            write.kind.as_str(),
            write.item_id,
            write.to_id,
            write.edge_id,
            write.namespace,
            write.tag,
            write.blob,
            write.base_version,
            key,
            write.payload,
            depends_on,
            now_iso(),
            follows,
            base_fingerprint,
        ],
    )?;
    queued_write(conn, &id)?.ok_or_else(|| CoreError::Store("the queued write vanished".into()))
}

pub(crate) fn queue_seq(conn: &Connection) -> Result<i64, CoreError> {
    let given = conn.query_row(&format!("SELECT ifnull({QUEUE_SEQ_GIVEN}, 0)"), [], |row| {
        row.get(0)
    })?;
    Ok(given)
}

pub(crate) fn raise_queue_seq(conn: &Connection, given: Option<i64>) -> Result<(), CoreError> {
    conn.execute(
        &format!(
            "INSERT INTO meta (key, value)
             SELECT 'queue_seq', top FROM (
               SELECT max(ifnull(?1, 0), ifnull({QUEUE_SEQ_GIVEN}, 0),
                          ifnull((SELECT max(answered_after_seq) FROM queue), 0)) AS top
             ) WHERE top > 0
             ON CONFLICT (key) DO UPDATE SET value = excluded.value"
        ),
        [given],
    )?;
    Ok(())
}

fn write_ahead(conn: &Connection, write: &NewWrite<'_>) -> Result<Option<String>, CoreError> {
    let Some(subject) = write.kind.subject() else {
        return Ok(None);
    };
    let named = match subject {
        Subject::Item => write.item_id,
        Subject::Edge => write.edge_id,
    };
    let Some(named) = named else {
        return Ok(None);
    };
    let direct = last_write_to(conn, subject, named)?;
    if subject != Subject::Item {
        return Ok(direct);
    }
    let keyed: Option<(String, i64)> = conn
        .query_row_cached(
            "SELECT queue.id, queue.seq FROM queue, items
              WHERE items.id = ?1 AND items.source_id IS NOT NULL
                AND queue.kind = ?2 AND queue.item_id != ?1
                AND json_extract(queue.payload, '$.source') = items.source
                AND json_extract(queue.payload, '$.source_id') = items.source_id
                AND (queue.verdict IS NULL OR queue.verdict NOT IN (?3, ?4, ?5))
              ORDER BY queue.seq DESC LIMIT 1",
            params![
                named,
                WriteKind::CreateItem.as_str(),
                Verdict::Accepted.as_str(),
                Verdict::Merged.as_str(),
                Verdict::Conflicted.as_str()
            ],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((keyed, keyed_seq)) = keyed else {
        return Ok(direct);
    };
    let direct_seq: Option<i64> = match &direct {
        Some(id) => conn
            .query_row_cached("SELECT seq FROM queue WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .optional()?,
        None => None,
    };
    Ok(if direct_seq.is_some_and(|seq| seq > keyed_seq) {
        direct
    } else {
        Some(keyed)
    })
}

pub fn last_write_to(
    conn: &Connection,
    subject: Subject,
    named: &str,
) -> Result<Option<String>, CoreError> {
    let kinds = subject.kinds();
    let places = vec!["?"; kinds.len()].join(", ");
    Ok(conn
        .query_row(
            &format!(
                "SELECT id FROM queue
                  WHERE {column} = ? AND kind IN ({places})
                    AND (verdict IS NULL OR verdict NOT IN (?, ?, ?))
                  ORDER BY seq DESC LIMIT 1",
                column = subject.column()
            ),
            params_from_iter(
                std::iter::once(named)
                    .chain(kinds.iter().map(|kind| kind.as_str()))
                    .chain([
                        Verdict::Accepted.as_str(),
                        Verdict::Merged.as_str(),
                        Verdict::Conflicted.as_str(),
                    ]),
            ),
            |row| row.get(0),
        )
        .optional()?)
}

pub fn item_under_key(
    conn: &Connection,
    source: &str,
    source_id: &str,
) -> Result<Option<Item>, CoreError> {
    let id: Option<String> = conn.query_row_cached(
        "SELECT id FROM items WHERE source = ?1 AND source_id = ?2 ORDER BY version DESC, id LIMIT 1",
        params![source, source_id], |row| row.get(0),
    ).optional()?;
    id.map(|id| item_by_id(conn, &id))
        .transpose()
        .map(Option::flatten)
}

pub fn follow_row_under_key(
    conn: &Connection,
    create: &QueuedWrite,
    source: &str,
    source_id: &str,
) -> Result<(), CoreError> {
    let held: Option<String> = conn
        .query_row_cached(
            "SELECT id FROM items WHERE source = ?1 AND source_id = ?2 AND id != ?3",
            params![source, source_id, create.item_id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(held) = held else {
        return Ok(());
    };
    if let Some(ahead) = last_write_to(conn, Subject::Item, &held)? {
        conn.execute_cached(
            "UPDATE queue SET follows = ?2 WHERE id = ?1",
            params![create.id, ahead],
        )?;
    }
    Ok(())
}

/// A create goes first, wherever it stands in the queue: a restore can queue one behind the writes that wait for it.
pub fn refollow(conn: &Connection, item_id: &str, answered: &str) -> Result<(), CoreError> {
    let kinds = Subject::Item.kinds();
    let places = vec!["?"; kinds.len()].join(", ");
    let mut statement = conn.prepare(&format!(
        "SELECT id FROM queue
          WHERE item_id = ? AND id != ? AND kind IN ({places})
            AND (verdict IS NULL OR verdict NOT IN (?, ?, ?))
          ORDER BY kind <> 'create_item', seq"
    ))?;
    let ids: Vec<String> = statement
        .query_map(
            params_from_iter(
                [item_id, answered]
                    .into_iter()
                    .chain(kinds.iter().map(|kind| kind.as_str()))
                    .chain([
                        Verdict::Accepted.as_str(),
                        Verdict::Merged.as_str(),
                        Verdict::Conflicted.as_str(),
                    ]),
            ),
            |row| row.get(0),
        )?
        .collect::<Result<_, _>>()?;
    let mut ahead: Option<String> = None;
    for id in ids {
        conn.execute_cached(
            "UPDATE queue SET follows = ?2 WHERE id = ?1",
            params![id, ahead],
        )?;
        ahead = Some(id);
    }
    Ok(())
}

pub fn queued_write(conn: &Connection, id: &str) -> Result<Option<QueuedWrite>, CoreError> {
    Ok(read_writes(conn, "WHERE id = ?1", [id])?.pop())
}

pub fn untaken_creates_for_item(
    conn: &Connection,
    item_id: &str,
) -> Result<Vec<String>, CoreError> {
    let mut waiting = Vec::new();
    for row in read_writes(
        conn,
        "WHERE item_id = ?1 AND kind = ?2",
        [item_id, WriteKind::CreateItem.as_str()],
    )? {
        if matches!(row.verdict, None | Some(Verdict::Blocked | Verdict::Dead))
            || pending_landing(conn, &row.id)?.is_some()
        {
            waiting.push(row.id);
        }
    }
    Ok(waiting)
}

pub fn own_create_untaken(conn: &Connection, item_id: &str) -> Result<bool, CoreError> {
    for row in read_writes(
        conn,
        "WHERE item_id = ?1 AND kind = ?2",
        [item_id, WriteKind::CreateItem.as_str()],
    )? {
        if row.base_version.is_some_and(|base| base != 0) {
            continue;
        }
        match row.verdict {
            None | Some(Verdict::Blocked | Verdict::Dead) => return Ok(true),
            Some(Verdict::Accepted | Verdict::Merged)
                if meta_get(conn, &format!("{RECEIPT_PENDING}{}", row.id))?.is_some() =>
            {
                return Ok(true);
            }
            _ => {}
        }
    }
    Ok(false)
}

pub fn queued_writes(conn: &Connection) -> Result<Vec<QueuedWrite>, CoreError> {
    read_writes(conn, "", [])
}

pub fn queued_writes_named(
    conn: &Connection,
    ids: &[String],
) -> Result<Vec<QueuedWrite>, CoreError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let named = serde_json::to_string(ids)
        .map_err(|error| CoreError::Invalid(format!("the ids cannot be named: {error}")))?;
    read_writes(
        conn,
        "WHERE id IN (SELECT value FROM json_each(?1))",
        [named],
    )
}

#[cfg(test)]
thread_local! {
    pub(crate) static ROWS_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The current attempt's effects, which reports and projections use; queue bodies and captured reads stay immutable.
pub fn current_waiting_writes(
    conn: &Connection,
    queue: &[QueuedWrite],
) -> Result<Vec<QueuedWrite>, CoreError> {
    let mut waiting = Vec::new();
    for row in queue {
        if row.verdict.is_none()
            || matches!(row.verdict, Some(Verdict::Blocked | Verdict::Dead))
                && uncovered_fields(conn, row)?.is_none_or(|fields| !fields.is_empty())
        {
            waiting.push(row.clone());
        }
    }
    Ok(waiting)
}

pub(super) fn current_item_writes(
    conn: &Connection,
    id: &str,
) -> Result<Vec<QueuedWrite>, CoreError> {
    current_waiting_writes(conn, &waiting_writes_for_item(conn, id)?)
}

pub(super) fn current_edge_writes(
    conn: &Connection,
    id: &str,
) -> Result<Vec<QueuedWrite>, CoreError> {
    current_waiting_writes(conn, &waiting_writes_for_edge(conn, id)?)
}

/// Raw unanswered and releasable work, even where its content effects are covered: lifecycle and recovery guards must still protect it.
pub fn waiting_writes(conn: &Connection) -> Result<Vec<QueuedWrite>, CoreError> {
    read_writes(
        conn,
        "WHERE verdict IS NULL OR verdict IN (?1, ?2)",
        [Verdict::Blocked.as_str(), Verdict::Dead.as_str()],
    )
}

pub fn has_unanswered_writes(conn: &Connection) -> Result<bool, CoreError> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM queue WHERE verdict IS NULL)",
        [],
        |row| row.get(0),
    )?)
}

pub fn items_awaiting_their_write(conn: &Connection) -> Result<HashSet<String>, CoreError> {
    let mut statement = conn.prepare(
        "SELECT DISTINCT item_id FROM queue
          WHERE kind IN (?1, ?2) AND item_id IS NOT NULL
            AND (verdict IS NULL OR verdict = ?3)",
    )?;
    let items = statement
        .query_map(
            [
                WriteKind::CreateItem.as_str(),
                WriteKind::UpdateItem.as_str(),
                Verdict::Blocked.as_str(),
            ],
            |row| row.get::<_, String>(0),
        )?
        .collect::<Result<HashSet<_>, _>>()?;
    Ok(items)
}

/// The edits of items held blocked for a conflict, less each whose fields later writes took, oldest first.
pub fn edits_in_conflict(conn: &Connection) -> Result<Vec<QueuedWrite>, CoreError> {
    let held = read_writes(
        conn,
        "WHERE kind = ?1 AND verdict = ?2 AND reason = ?3",
        [
            WriteKind::UpdateItem.as_str(),
            Verdict::Blocked.as_str(),
            crate::model::BlockedReason::ConflictUnresolved.as_str(),
        ],
    )?;
    current_waiting_writes(conn, &held)
}

pub fn unanswered_keyed_create(conn: &Connection, item: &Item) -> Result<bool, CoreError> {
    if item.version != 0 {
        return Ok(false);
    }
    Ok(waiting_writes_for_item(conn, &item.id)?
        .iter()
        .any(|write| {
            write.kind == WriteKind::CreateItem
                && write
                    .body
                    .get("source_id")
                    .and_then(Value::as_str)
                    .is_some()
        }))
}

pub(super) fn row_writes_wait(conn: &Connection, id: &str) -> Result<bool, CoreError> {
    Ok(waiting_writes_for_item(conn, id)?
        .iter()
        .any(|row| row.kind.subject() == Some(Subject::Item)))
}

pub fn item_waits(conn: &Connection, id: &str) -> Result<bool, CoreError> {
    Ok(!waiting_writes_for_item(conn, id)?.is_empty())
}

/// Raw waiting work, covered Dead rows included, which remain releasable.
pub fn waiting_writes_for_item(conn: &Connection, id: &str) -> Result<Vec<QueuedWrite>, CoreError> {
    read_writes(
        conn,
        "WHERE item_id = ?1 AND (verdict IS NULL OR verdict IN (?2, ?3))",
        [id, Verdict::Blocked.as_str(), Verdict::Dead.as_str()],
    )
}

/// The waiting edits of the item, and of `copy`, queued after the edit `id`, sent ones included.
pub(crate) fn waiting_edits_after(
    conn: &Connection,
    id: &str,
    item: &str,
    copy: Option<&str>,
) -> Result<Vec<QueuedWrite>, CoreError> {
    read_writes(
        conn,
        "WHERE item_id IN (?1, ?2) AND kind = ?3 AND (verdict IS NULL OR verdict IN (?4, ?5))
           AND seq > (SELECT seq FROM queue WHERE id = ?6)",
        params![
            item,
            copy,
            WriteKind::UpdateItem.as_str(),
            Verdict::Blocked.as_str(),
            Verdict::Dead.as_str(),
            id
        ],
    )
}

pub fn edge_write_waits(conn: &Connection, id: &str) -> Result<bool, CoreError> {
    Ok(!waiting_writes_for_edge(conn, id)?.is_empty())
}

pub(super) fn waiting_writes_for_edge(
    conn: &Connection,
    id: &str,
) -> Result<Vec<QueuedWrite>, CoreError> {
    read_writes(
        conn,
        "WHERE edge_id = ?1 AND (verdict IS NULL OR verdict IN (?2, ?3))",
        [id, Verdict::Blocked.as_str(), Verdict::Dead.as_str()],
    )
}

pub fn waiting_writes_reaching_item(
    conn: &Connection,
    id: &str,
) -> Result<Vec<QueuedWrite>, CoreError> {
    read_writes(
        conn,
        "WHERE item_id != ?1 AND (verdict IS NULL OR verdict IN (?4, ?5))
           AND ((kind = ?2 AND EXISTS (SELECT 1 FROM items
                   WHERE items.id = ?1 AND items.source_id IS NOT NULL
                     AND json_extract(queue.payload, '$.source_id') = items.source_id
                     AND coalesce(json_extract(queue.payload, '$.source') = items.source, 1)))
             OR (kind = ?3 AND json_extract(queue.payload, '$.from_id') = ?1))",
        params![
            id,
            WriteKind::CreateItem.as_str(),
            WriteKind::UpdateEdge.as_str(),
            Verdict::Blocked.as_str(),
            Verdict::Dead.as_str()
        ],
    )
}

pub(crate) fn rows_reached_by(
    conn: &Connection,
    write: &QueuedWrite,
) -> Result<Vec<String>, CoreError> {
    match write.kind {
        WriteKind::CreateItem => {
            let Some(source_id) = write.body.get("source_id").and_then(Value::as_str) else {
                return Ok(Vec::new());
            };
            let source = write.body.get("source").and_then(Value::as_str);
            rows_under_key(conn, source_id, source, write.item_id.as_deref())
        }
        WriteKind::UpdateEdge => Ok(write
            .body
            .get("from_id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .into_iter()
            .collect()),
        _ => Ok(Vec::new()),
    }
}

pub(crate) fn rows_under_key(
    conn: &Connection,
    source_id: &str,
    source: Option<&str>,
    except: Option<&str>,
) -> Result<Vec<String>, CoreError> {
    let mut statement = conn.prepare_cached(
        "SELECT id FROM items
          WHERE source_id = ?1 AND id IS NOT ?2 AND coalesce(source = ?3, 1)",
    )?;
    let rows = statement
        .query_map(params![source_id, except, source], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    Ok(rows)
}

pub(crate) fn read_writes(
    conn: &Connection,
    filter: &str,
    values: impl rusqlite::Params,
) -> Result<Vec<QueuedWrite>, CoreError> {
    let mut statement = conn.prepare_cached(&format!(
        "SELECT {QUEUE_COLUMNS} FROM queue {filter} ORDER BY seq ASC"
    ))?;
    // Positional, in `QUEUE_COLUMNS` order: two columns of the same type
    // swapped here would read as valid data.
    //
    // Unreadable dependencies are a refusal, not none: none would tell a
    // drain that nothing holds the write.
    let rows = statement.query_map(values, |row| {
        Ok(RawWrite {
            id: row.get(0)?,
            kind: row.get(1)?,
            item_id: row.get(2)?,
            to_id: row.get(3)?,
            edge_id: row.get(4)?,
            namespace: row.get(5)?,
            tag: row.get(6)?,
            base_version: row.get(7)?,
            idempotency_key: row.get(8)?,
            depends_on: row.get(9)?,
            verdict: row.get(10)?,
            reason: row.get(11)?,
            answer: row.get(12)?,
            conflicted_copy_id: row.get(13)?,
            refusals: row.get(14)?,
            queued_at: row.get(15)?,
            answered_at: row.get(16)?,
            blob: row.get(17)?,
            follows: row.get(18)?,
            payload: row.get(19)?,
            environmental_streak: row.get(20)?,
            last_failure: row.get(21)?,
            row_table: row.get(22)?,
            batched_with: row.get(23)?,
            conflicts: row.get(24)?,
            seq: row.get(25)?,
            answered_after_seq: row.get(26)?,
        })
    })?;

    let mut writes = Vec::new();
    for row in rows {
        let raw = row?;
        #[cfg(test)]
        ROWS_READ.with(|read| read.set(read.get() + 1));
        let depends_on = match raw.depends_on {
            Some(json) => serde_json::from_str(&json).map_err(|error| {
                CoreError::Store(format!(
                    "queued write {} holds dependencies this build cannot read ({error}); \
                     the store was written by another build and has no upgrade path",
                    raw.id
                ))
            })?,
            None => Vec::new(),
        };
        let verdict = raw
            .verdict
            .as_deref()
            .map(str::parse::<Verdict>)
            .transpose()?;
        if verdict == Some(Verdict::Blocked)
            && raw.reason.as_deref() != Some(crate::model::AWAITING_DEPENDENCY)
        {
            raw.reason
                .as_deref()
                .unwrap_or_default()
                .parse::<BlockedReason>()
                .map_err(|_| {
                    CoreError::Store(format!(
                        "queued write {} is blocked for a reason outside those a caller can name: {:?}",
                        raw.id, raw.reason
                    ))
                })?;
        }
        let body = serde_json::from_str(&raw.payload).map_err(|error| {
            CoreError::Store(format!(
                "queued write {} carries a body this build cannot read ({error})",
                raw.id
            ))
        })?;
        let refusal =
            crate::model::Refusal::for_write(verdict, raw.reason.as_deref(), raw.answer.as_deref());
        let last_failure = raw
            .last_failure
            .as_deref()
            .map(|json| {
                serde_json::from_str(json).map_err(|error| {
                    CoreError::Store(format!(
                        "queued write {} holds a last failure this build cannot read ({error})",
                        raw.id
                    ))
                })
            })
            .transpose()?;
        let conflicts = match raw.conflicts.as_deref() {
            Some(json) => serde_json::from_str(json).map_err(|error| {
                CoreError::Store(format!(
                    "queued write {} holds conflicts this build cannot read ({error})",
                    raw.id
                ))
            })?,
            None => Vec::new(),
        };
        writes.push(QueuedWrite {
            kind: raw.kind.parse()?,
            id: raw.id,
            item_id: raw.item_id,
            to_id: raw.to_id,
            edge_id: raw.edge_id,
            namespace: raw.namespace,
            tag: raw.tag,
            blob: raw.blob,
            base_version: raw.base_version,
            idempotency_key: raw.idempotency_key,
            depends_on,
            follows: raw.follows,
            verdict,
            reason: raw.reason,
            answer: raw.answer,
            environmental_streak: raw.environmental_streak,
            last_failure,
            refusal,
            body,
            conflicted_copy_id: raw.conflicted_copy_id,
            refusals: raw.refusals,
            table: raw.row_table,
            batched_with: raw.batched_with,
            conflicts,
            seq: raw.seq,
            queued_at: raw.queued_at,
            answered_at: raw.answered_at,
            answered_after_seq: raw.answered_after_seq,
        });
    }
    Ok(writes)
}

struct RawWrite {
    id: String,
    kind: String,
    item_id: Option<String>,
    to_id: Option<String>,
    edge_id: Option<String>,
    namespace: Option<String>,
    tag: Option<String>,
    blob: Option<String>,
    base_version: Option<i64>,
    idempotency_key: String,
    depends_on: Option<String>,
    verdict: Option<String>,
    reason: Option<String>,
    answer: Option<String>,
    conflicted_copy_id: Option<String>,
    refusals: i64,
    queued_at: String,
    answered_at: Option<String>,
    follows: Option<String>,
    payload: String,
    environmental_streak: i64,
    last_failure: Option<String>,
    row_table: Option<String>,
    batched_with: Option<String>,
    conflicts: Option<String>,
    seq: i64,
    answered_after_seq: Option<i64>,
}

pub fn untaken_create_for_edge(conn: &Connection, edge_id: &str) -> Result<Vec<String>, CoreError> {
    let mut creates: Vec<String> = waiting_writes_for_edge(conn, edge_id)?
        .into_iter()
        .filter(|row| row.kind == WriteKind::CreateEdge)
        .map(|row| row.id)
        .collect();
    if let Some(edge) = edge_by_id(conn, edge_id)? {
        for create in untaken_creates_for_item(conn, &edge.from_id)? {
            let draft = crate::model::Draft::from_payload(&payload_of(conn, &create)?)?;
            if draft.edge_pairs().iter().any(|(edge_type, target)| {
                crate::model::projected_edge_id(&edge.from_id, edge_type, target) == edge_id
            }) {
                creates.push(create);
            }
        }
    }
    Ok(creates)
}

pub(crate) fn base_fingerprint(conn: &Connection, id: &str) -> Result<Option<String>, CoreError> {
    Ok(conn
        .query_row_cached(
            "SELECT base_fingerprint FROM queue WHERE id = ?1",
            [id],
            |row| row.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten())
}

/// Sets the fingerprint a write names beside its base version, where the caller holds the base itself.
pub(crate) fn set_base_fingerprint(
    conn: &Connection,
    id: &str,
    fingerprint: Option<&str>,
) -> Result<(), CoreError> {
    conn.execute_cached(
        "UPDATE queue SET base_fingerprint = ?2 WHERE id = ?1",
        params![id, fingerprint],
    )?;
    Ok(())
}

/// Sets the base a blocked write names on its next release, which sends it under a fresh key.
pub(crate) fn set_base(
    conn: &Connection,
    id: &str,
    version: i64,
    fingerprint: Option<&str>,
) -> Result<(), CoreError> {
    conn.execute_cached(
        "UPDATE queue SET base_version = ?2, base_fingerprint = ?3 WHERE id = ?1",
        params![id, version, fingerprint],
    )?;
    Ok(())
}

/// Sets the body a blocked write sends on its next release, under a fresh key.
pub(crate) fn set_payload(conn: &Connection, id: &str, payload: &str) -> Result<(), CoreError> {
    conn.execute_cached(
        "UPDATE queue SET payload = ?2 WHERE id = ?1",
        params![id, payload],
    )?;
    Ok(())
}
