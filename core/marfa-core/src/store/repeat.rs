use super::verdicts::{RECEIPT_PENDING, SELF_CLEARING};
use super::{
    Cached, WRITE_STATE, edge_ends, hold_beneath_edge, hold_beneath_item, lay_edge_create,
    meta_get, meta_set, put_back, queued_write, refuse_removing, removal_sent,
};
use crate::error::CoreError;
use crate::model::{QueuedWrite, Subject, Verdict, WriteKind};
use rusqlite::{Connection, params_from_iter, types::Value};
use std::collections::HashSet;

/// A queued write as another synced folder's queue holds it too: one request under one key, which the server runs once (`items/idempotency-replay`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Repeat {
    id: String,
    columns: Vec<Value>,
    marks: Vec<(String, String)>,
}

// `sent` goes with the body, which the first send fixes.
const COLUMNS: &str = "id, follows, kind, item_id, to_id, edge_id, namespace, tag, blob, \
     base_version, base_fingerprint, idempotency_key, payload, sent, last_sent_seq, \
     read, queued_at, made_for, made_for_origin";

fn repeat(conn: &Connection, id: &str, follows: bool) -> Result<Repeat, CoreError> {
    let mut columns: Vec<Value> = conn.query_row_cached(
        &format!("SELECT {COLUMNS} FROM queue WHERE id = ?1"),
        [id],
        |row| {
            (0..row.as_ref().column_count())
                .map(|at| row.get(at))
                .collect()
        },
    )?;
    if !follows {
        columns[1] = Value::Null;
    }
    let mut marks = Vec::new();
    for prefix in WRITE_STATE {
        let key = format!("{prefix}{id}");
        marks.extend(meta_get(conn, &key)?.map(|value| (key, value)));
    }
    Ok(Repeat {
        id: id.to_string(),
        columns,
        marks,
    })
}

/// The unanswered ones of `rows`, in queue order. `None` where a write to the item cannot go, since the later ones are made on its answer; a write to an edge is left out alone.
pub(crate) fn repeats_of(
    conn: &Connection,
    rows: &[QueuedWrite],
) -> Result<Option<Vec<Repeat>>, CoreError> {
    let landed = |id: &str| -> Result<bool, CoreError> {
        Ok(queued_write(conn, id)?.is_none_or(|ahead| {
            ahead.kind != WriteKind::UploadBlob
                && !matches!(ahead.verdict, None | Some(Verdict::Blocked | Verdict::Dead))
        }) && meta_get(conn, &format!("{RECEIPT_PENDING}{id}"))?.is_none())
    };
    let mut repeats: Vec<Repeat> = Vec::new();
    for row in rows {
        // Any other block waits for the person's release.
        let mut goes = match (row.verdict, row.reason.as_deref()) {
            (None, _) => true,
            (Some(Verdict::Blocked), Some(reason)) => SELF_CLEARING.contains(&reason),
            (Some(Verdict::Blocked), None) => false,
            _ => continue,
        };
        // Laid over an item the copy already holds, it would take that item out.
        goes &= row.kind != WriteKind::CreateItem;
        let follows = repeats
            .iter()
            .any(|ahead| Some(&ahead.id) == row.follows.as_ref());
        for waited in row
            .depends_on
            .iter()
            .chain(row.follows.iter().filter(|_| !follows))
        {
            goes &= landed(waited)?;
        }
        if goes {
            repeats.push(repeat(conn, &row.id, follows)?);
        } else if row.kind.subject() == Some(Subject::Item) {
            return Ok(None);
        }
    }
    Ok(Some(repeats))
}

/// Queues the requests this queue does not hold and lays them over the copy. Answers the ids it holds of them, answered or not.
pub(crate) fn queue_repeats(
    conn: &Connection,
    repeats: &[Repeat],
) -> Result<HashSet<String>, CoreError> {
    let mut held = HashSet::new();
    for repeat in repeats {
        let places: Vec<String> = (1..=repeat.columns.len())
            .map(|at| format!("?{at}"))
            .collect();
        // One made behind a write answered here was not moved onto that answer, so it would go as another body under its key.
        let insert = format!(
            "INSERT INTO queue ({COLUMNS}) SELECT {}
              WHERE ?2 IS NULL OR EXISTS (
                SELECT 1 FROM queue WHERE id = ?2 AND (verdict IS NULL OR verdict = 'blocked'))
             ON CONFLICT (id) DO NOTHING",
            places.join(", ")
        );
        let queued = conn.execute_cached(&insert, params_from_iter(&repeat.columns))? > 0;
        let Some(row) = queued_write(conn, &repeat.id)? else {
            continue;
        };
        held.insert(repeat.id.clone());
        if !queued {
            continue;
        }
        for (key, value) in &repeat.marks {
            meta_set(conn, key, value)?;
        }
        if let Some(item) = &row.item_id {
            refuse_removing(conn, item)?;
        }
        // Before the lay: the row beneath proves the version a file here names.
        match (row.kind, row.kind.subject(), row.subject_id()) {
            (WriteKind::CreateEdge, ..) => {
                lay_edge_create(conn, &row, &[])?;
                continue;
            }
            (_, Some(Subject::Item), Some(id)) => hold_beneath_item(conn, id)?,
            (kind, Some(Subject::Edge), Some(id)) => {
                hold_beneath_edge(conn, id)?;
                if kind == WriteKind::DeleteEdge && edge_ends(conn, id)?.is_some() {
                    removal_sent(conn, Subject::Edge, id)?;
                }
            }
            _ => {}
        }
        put_back(conn, &row)?;
    }
    Ok(held)
}
