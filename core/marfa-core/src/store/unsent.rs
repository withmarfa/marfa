use super::forget::forget_answered_inner;
use super::open::held_shape;
use crate::error::CoreError;
use crate::model::{Verdict, WriteKind};
use rusqlite::Connection;
use std::collections::HashSet;

pub(super) fn unsendable(conn: &Connection) -> String {
    let held = (|| -> rusqlite::Result<Vec<(String, i64)>> {
        let mut query = conn.prepare(
            "SELECT kind, COUNT(*) FROM queue
              WHERE verdict IS NULL OR verdict NOT IN (?1, ?2, ?3)
              GROUP BY kind ORDER BY kind",
        )?;
        let rows = query.query_map(
            [
                Verdict::Accepted.as_str(),
                Verdict::Merged.as_str(),
                Verdict::Conflicted.as_str(),
            ],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        rows.collect()
    })()
    .unwrap_or_default();
    let named: Vec<String> = held
        .into_iter()
        .filter(|(kind, _)| kind.parse::<WriteKind>().is_err())
        .map(|(kind, count)| {
            format!(
                "{count} {} of kind {kind}",
                if count == 1 { "write" } else { "writes" }
            )
        })
        .collect();
    if named.is_empty() {
        return String::new();
    }
    format!(
        ", and its queue holds {}, which this build cannot send",
        named.join(" and ")
    )
}

pub fn queued_ids(conn: &Connection) -> Result<HashSet<String>, CoreError> {
    let mut statement = conn.prepare("SELECT id FROM queue")?;
    let ids = statement
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(ids)
}

/// Counted by clearing a copy of the queue in the connection's own temporary space, so the count is what `forget_answered` keeps and a reading connection can take it.
pub(crate) fn untaken_count(conn: &Connection) -> Option<u64> {
    untaken(conn).map(|writes| writes.len() as u64)
}

/// Raw strings preserve kinds and verdicts this build does not recognize.
pub(crate) fn untaken(conn: &Connection) -> Option<Vec<crate::UnsentWrite>> {
    let read = (|| -> Result<Vec<crate::UnsentWrite>, CoreError> {
        conn.execute_batch("CREATE TEMP TABLE queue AS SELECT * FROM main.queue")?;
        forget_answered_inner(conn, None, None, false)?;
        let mut query = conn.prepare(
            "SELECT id, kind, item_id, payload, verdict FROM temp.queue
              WHERE verdict IS NULL OR verdict NOT IN (?1, ?2, ?3)
              ORDER BY seq",
        )?;
        let rows = query.query_map(
            [
                Verdict::Accepted.as_str(),
                Verdict::Merged.as_str(),
                Verdict::Conflicted.as_str(),
            ],
            |row| {
                Ok(crate::UnsentWrite {
                    id: row.get(0)?,
                    kind: row.get(1)?,
                    item_id: row.get(2)?,
                    body: row.get(3)?,
                    verdict: row.get(4)?,
                })
            },
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    })();
    let _ = conn.execute_batch("DROP TABLE IF EXISTS temp.queue");
    read.ok()
}

/// SHA-256 over every field of every write, in queue order, each field
/// length-prefixed so no two lists encode alike.
pub(crate) fn confirmation(writes: &[crate::UnsentWrite]) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(b"marfa unsent writes\0");
    hash.update((writes.len() as u64).to_be_bytes());
    let mut field = |value: Option<&str>| match value {
        None => hash.update([0]),
        Some(value) => {
            hash.update([1]);
            hash.update((value.len() as u64).to_be_bytes());
            hash.update(value.as_bytes());
        }
    };
    for write in writes {
        field(Some(&write.id));
        field(Some(&write.kind));
        field(write.item_id.as_deref());
        field(Some(&write.body));
        field(write.verdict.as_deref());
    }
    hex::encode(hash.finalize())
}

#[cfg(unix)]
pub(super) fn folder_unsent(conn: &Connection) -> Option<u64> {
    let counted = (|| -> Result<usize, CoreError> {
        let mut unsent =
            conn.prepare("SELECT id FROM main.queue WHERE verdict IS NULL OR verdict = ?1")?;
        let mut held: HashSet<String> = unsent
            .query_map([Verdict::Blocked.as_str()], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        held.extend(unrecorded_answers(conn)?);
        held.extend(awaited_by_files(conn)?);
        Ok(held.len())
    })();
    counted.ok().and_then(|count| u64::try_from(count).ok())
}

/// A dead write may yet have landed, and only its own build can release it.
#[cfg(unix)]
fn unrecorded_answers(conn: &Connection) -> Result<HashSet<String>, CoreError> {
    let recorded_against_files = [
        WriteKind::UpdateItem,
        WriteKind::AddTag,
        WriteKind::RemoveTag,
        WriteKind::TransitionItem,
        WriteKind::CreateEdge,
        WriteKind::DeleteEdge,
        WriteKind::UpdateEdge,
    ]
    .map(WriteKind::as_str);
    let bound: HashSet<String> = if held_shape(conn)?.contains_key("folder_files") {
        let mut statement = conn.prepare(match crate::folder::state::keeps_carried(conn)? {
            true => {
                "SELECT item_id FROM main.folder_files
                 UNION ALL SELECT item_id FROM main.folder_carried"
            }
            false => "SELECT item_id FROM main.folder_files",
        })?;
        statement
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?
    } else {
        HashSet::new()
    };
    let is_bound = |item: &Option<String>| item.as_ref().is_some_and(|item| bound.contains(item));
    // A queue of another shape may not hold an edge's to end under this
    // build's name: its refusals are then judged by the from end alone.
    let to_end = if queue_holds(conn, "to_id")? {
        "to_id"
    } else {
        "NULL"
    };
    let mut statement = conn.prepare(&format!(
        "SELECT id, kind, item_id, {to_end}, verdict, reason
           FROM main.queue WHERE verdict IN (?1, ?2)"
    ))?;
    let mut unrecorded = HashSet::new();
    let mut rows = statement.query([Verdict::Refused.as_str(), Verdict::Dead.as_str()])?;
    while let Some(row) = rows.next()? {
        let kind: String = row.get(1)?;
        let (item, to): (Option<String>, Option<String>) = (row.get(2)?, row.get(3)?);
        let refused = row.get::<_, String>(4)? == Verdict::Refused.as_str();
        let done = kind == WriteKind::DeleteEdge.as_str()
            && row.get::<_, Option<String>>(5)?.as_deref() == Some("edge_not_found");
        let handled =
            recorded_against_files.contains(&kind.as_str()) && (is_bound(&item) || is_bound(&to));
        if !(refused && (done || handled)) {
            unrecorded.insert(row.get(0)?);
        }
    }
    Ok(unrecorded)
}

#[cfg(unix)]
fn queue_holds(conn: &Connection, column: &str) -> Result<bool, CoreError> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM pragma_table_info('queue', 'main') WHERE name = ?1)",
        [column],
        |row| row.get(0),
    )?)
}

pub(crate) fn awaited_by_files(conn: &Connection) -> Result<HashSet<String>, CoreError> {
    let mut named = named_by_writes(conn, "folder_files")?;
    if crate::folder::state::keeps_carried(conn)? {
        named.extend(named_by_writes(conn, "folder_carried")?);
    }
    let mut held = HashSet::new();
    for id in named {
        if queued_in_main(conn, &id)? {
            held.insert(id);
        }
    }
    Ok(held)
}

fn named_by_writes(conn: &Connection, table: &str) -> Result<HashSet<String>, CoreError> {
    let mut statement = match conn.prepare(&format!(
        "SELECT writes FROM main.{table}
          WHERE NOT json_valid(writes)
             OR json_array_length(writes, '$.queued') > 0
             OR json_array_length(writes, '$.landing.before.writes.queued') > 0"
    )) {
        Ok(statement) => statement,
        Err(error) => {
            let recorded = conn
                .query_row(
                    &format!("SELECT EXISTS (SELECT 1 FROM main.{table})"),
                    [],
                    |row| row.get::<_, bool>(0),
                )
                .unwrap_or(false);
            return if recorded {
                Err(error.into())
            } else {
                Ok(HashSet::new())
            };
        }
    };
    let mut named = HashSet::new();
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let writes: serde_json::Value = serde_json::from_str(&row.get::<_, String>(0)?)?;
        let landing = &writes["landing"]["before"]["writes"]["queued"];
        for queued in [&writes["queued"], landing] {
            let Some(queued) = queued.as_array() else {
                continue;
            };
            for entry in queued {
                let Some(id) = entry["id"].as_str() else {
                    return Err(CoreError::Store(format!(
                        "a file's waiting write names no id: {entry}"
                    )));
                };
                named.insert(id.to_string());
            }
        }
    }
    Ok(named)
}

fn queued_in_main(conn: &Connection, id: &str) -> Result<bool, CoreError> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM main.queue WHERE id = ?1)",
        [id],
        |row| row.get(0),
    )?)
}
