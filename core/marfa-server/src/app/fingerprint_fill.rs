//! Fills the fingerprints of versions written before the server kept them, a page per write, so
//! the server answers requests while the fill runs.

use std::sync::{Arc, Weak};

use rusqlite::{OptionalExtension, Transaction, params};

use super::refusal::Result;
use super::{App, backups, edges, items, tables};
use crate::db::Write;

pub fn start(app: &Arc<App>) {
    tokio::spawn(run(Arc::downgrade(app)));
}

async fn run(app: Weak<App>) {
    loop {
        let Some(held) = app.upgrade() else {
            return;
        };
        let tuning = &held.settings.start.tuning;
        let (limit, pause) = (
            tuning.fingerprint_fill_batch as i64,
            tuning.fingerprint_fill_pause,
        );
        let more = held.db.write(Write::own(), move |tx| page(tx, limit)).await;
        drop(held);
        match more {
            Ok(true) => {}
            Ok(false) => return,
            Err(refusal) => {
                tracing::warn!(code = refusal.code.wire(), "A fingerprint fill page failed");
                return;
            }
        }
        if !pause.is_zero() {
            tokio::time::sleep(pause).await;
        }
    }
}

fn page(tx: &Transaction<'_>, limit: i64) -> Result<bool> {
    let Some((kind, after_seq, after_id)) = tx
        .prepare_cached(
            "SELECT kind, after_seq, after_id FROM fingerprint_fill ORDER BY kind LIMIT 1",
        )?
        .query_row([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
            ))
        })
        .optional()?
    else {
        return Ok(false);
    };
    let counted = backups::changes(tx)?;
    let walked = match kind.as_str() {
        "items" => items::fill_fingerprints(tx, false, after_seq, limit)?.map(|seq| (seq, None)),
        "item_versions" => {
            items::fill_fingerprints(tx, true, after_seq, limit)?.map(|seq| (seq, None))
        }
        "edges" => edges::fill_fingerprints(tx, after_seq, limit)?.map(|seq| (seq, None)),
        _ => tables::fill_fingerprints(tx, (after_seq, &after_id), limit)?
            .map(|(seq, id)| (seq, Some(id))),
    };
    match walked {
        Some((seq, id)) => tx
            .prepare_cached(
                "UPDATE fingerprint_fill SET after_seq = ?2, after_id = ?3 WHERE kind = ?1",
            )?
            .execute(params![kind, seq, id.unwrap_or_default()])?,
        None => tx
            .prepare_cached("DELETE FROM fingerprint_fill WHERE kind = ?1")?
            .execute([&kind])?,
    };
    // The fill changes nothing an archive holds, so it puts back the backup counter that the
    // update triggers of items, snapshots and edges move.
    backups::put_back_changes(tx, counted)?;
    Ok(true)
}
