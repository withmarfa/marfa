//! Which undos the server answered from the row as this device left it.

use std::collections::HashMap;

use rusqlite::{Connection, params};
use serde_json::Value;

use crate::Result;
use crate::model::{QueuedWrite, WriteKind};
use crate::store::Cached;

/// A row as a batch left it.
#[derive(Clone)]
struct Left {
    batch: String,
    removal: bool,
    fingerprint: Option<String>,
}

impl Left {
    /// `tables/undo-conflict`: a removed row stands as any batch that removed it left it.
    fn stands_as(&self, other: &Left) -> bool {
        self.batch == other.batch || (self.removal && other.removal)
    }

    fn holds_same(&self, other: &Left) -> bool {
        self.removal == other.removal
            && (self.removal
                || (self.fingerprint.is_some() && self.fingerprint == other.fingerprint))
    }
}

struct Answered {
    left: Left,
    undoes: Option<String>,
}

pub(super) fn undone_batch(write: &QueuedWrite) -> Option<&str> {
    (write.kind == WriteKind::UndoRows)
        .then(|| write.body.get("batch").and_then(Value::as_str))
        .flatten()
}

/// Whether the row stands as the batch `undo` names left it, as far as the kept answers show. The server refuses an undo of any other batch (`tables/undo-conflict`), but one restored to before this device's last write can take it and answer with an older row.
pub(super) fn stands(
    conn: &Connection,
    undo: &QueuedWrite,
    item: &str,
    table: &str,
    id: &str,
) -> Result<bool> {
    let Some(undone) = undone_batch(undo) else {
        return Ok(false);
    };
    let mut now: Option<Left> = None;
    // Each batch that can be undone: the row before it, where an answer shows it, and after it.
    let mut known: HashMap<String, (Option<Left>, Left)> = HashMap::new();
    for Answered { left, undoes } in answers(conn, &undo.id, item, table, id)? {
        let batch = left.batch.clone();
        now = Some(match undoes {
            Some(undone) if undone == batch => continue,
            None => {
                // Writes sent together share a batch.
                let before = known.remove(&batch).map_or(now, |(before, _)| before);
                known.insert(batch, (before, left.clone()));
                left
            }
            Some(undone) => match (known.get_mut(&undone), now) {
                (Some((before, after)), Some(now)) if after.stands_as(&now) => {
                    // Another writer's change can lie between the two.
                    let back = match &*before {
                        Some(before) if before.holds_same(&left) => before.clone(),
                        _ => left,
                    };
                    *before = Some(back.clone());
                    known.insert(batch, (Some(now), back.clone()));
                    back
                }
                (_, Some(now)) if now.holds_same(&left) => now,
                _ => left,
            },
        });
    }
    Ok(match (known.get(undone), now) {
        (Some((_, after)), Some(now)) => after.stands_as(&now),
        _ => false,
    })
}

/// In the order the server gave them.
fn answers(
    conn: &Connection,
    except: &str,
    item: &str,
    table: &str,
    id: &str,
) -> Result<Vec<Answered>> {
    Ok(conn
        .prepare_cached(
            "SELECT batch, removal, fingerprint, undoes, ord, answered_at FROM row_receipts
              WHERE item_id = ?1 AND name = ?2 AND id = ?3 AND write_id <> ?4
             UNION ALL
             SELECT batch, removal, fingerprint, undoes, ord, answered_at FROM row_receipts_past
              WHERE item_id = ?1 AND name = ?2 AND id = ?3
              ORDER BY ord, answered_at",
        )?
        .query_map(params![item, table, id, except], |row| {
            Ok(Answered {
                left: Left {
                    batch: row.get(0)?,
                    removal: row.get(1)?,
                    fingerprint: row.get(2)?,
                },
                undoes: row.get(3)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

/// `tables/undo-outcomes`: an undo of a batch that left a row as it found it changes nothing, yet the row then stands as before that batch.
pub(super) fn found_unchanged(
    conn: &Connection,
    undo: &QueuedWrite,
    item: &str,
    table: &str,
    results: &[Value],
) -> Result<()> {
    let Some(undone) = undone_batch(undo) else {
        return Ok(());
    };
    for result in results {
        if result.get("outcome").and_then(Value::as_str) != Some("unchanged") {
            continue;
        }
        let Some(id) = result.get("id").and_then(Value::as_str) else {
            continue;
        };
        if stands(conn, undo, item, table, id)? {
            for from in ["row_receipts", "row_receipts_past"] {
                conn.execute_cached(
                    &format!(
                        "UPDATE {from} SET undoes = batch
                          WHERE item_id = ?1 AND name = ?2 AND id = ?3 AND batch = ?4"
                    ),
                    params![item, table, id, undone],
                )?;
            }
        }
    }
    Ok(())
}
