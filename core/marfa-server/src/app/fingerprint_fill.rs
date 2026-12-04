//! Fills the fingerprints of versions written before the server kept them, a page per write, so
//! the server answers requests while the fill runs.

use std::future::Future;
use std::sync::{Arc, Weak};
use std::time::Duration;

use rusqlite::{OptionalExtension, Transaction, params};

use super::refusal::Result;
use super::{App, backups, edges, items, tables};
use crate::db::Write;

const FIRST_RETRY: Duration = Duration::from_secs(1);
const LONGEST_RETRY: Duration = Duration::from_secs(60);

pub fn start(app: &Arc<App>) {
    tokio::spawn(run(Arc::downgrade(app)));
}

async fn run(app: Weak<App>) {
    let next = move || {
        let app = app.clone();
        async move {
            let held = app.upgrade()?;
            let tuning = &held.settings.start.tuning;
            let (limit, pause) = (
                tuning.fingerprint_fill_batch as i64,
                tuning.fingerprint_fill_pause,
            );
            let more = held.db.write(Write::own(), move |tx| page(tx, limit)).await;
            Some((more, pause))
        }
    };
    drive(next, FIRST_RETRY).await;
}

/// Runs pages until the fill completes or `next` answers `None`, retrying a failed page.
async fn drive<F, Fut>(mut next: F, first_retry: Duration)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Option<(Result<bool>, Duration)>>,
{
    let mut retry = first_retry;
    while let Some((more, pause)) = next().await {
        let wait = match more {
            Ok(true) => {
                retry = first_retry;
                pause
            }
            Ok(false) => return,
            Err(refusal) => {
                tracing::warn!(
                    code = refusal.code.wire(),
                    retry_ms = retry.as_millis() as u64,
                    "A fingerprint fill page failed"
                );
                let wait = retry;
                retry = (retry * 2).min(LONGEST_RETRY);
                wait
            }
        };
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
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

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use rusqlite::Connection;

    use super::*;
    use crate::app::refusal::{Code, Refusal};
    use crate::db::migrate::{MIGRATIONS, make_all};

    const BEFORE_FINGERPRINTS: u32 = 28;
    const MALFORMED_JSONB: &[u8] = &[0xff, 0x00];

    fn upgraded() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        let (before, after): (Vec<_>, Vec<_>) = MIGRATIONS
            .iter()
            .partition(|migration| migration.version <= BEFORE_FINGERPRINTS);
        before
            .iter()
            .for_each(|migration| conn.execute_batch(migration.sql).unwrap());
        conn.execute_batch(
            "INSERT INTO items (seq, id, type, state, tier, source, version, schema_version, \
             occurred_at, created_at, updated_at, last_activity_at, properties) VALUES \
             (1, 'a', 'core.note', 'active', 'library', 's', 3, 0, 't', 't', 't', 't', jsonb('{\"title\":\"A\"}')), \
             (2, 'b', 'core.note', 'active', 'library', 's', 1, 0, 't', 't', 't', 't', jsonb('{\"title\":\"B\"}')), \
             (3, 'c', 'core.note', 'active', 'library', 's', 1, 0, 't', 't', 't', 't', jsonb('{\"title\":\"C\"}'));
             INSERT INTO item_versions (item_seq, version, id, properties, type, tier, occurred_at, \
             created_at) VALUES \
             (1, 1, 'a', jsonb('{\"title\":\"A\"}'), 'core.note', 'library', 't', 't'), \
             (1, 2, 'a', jsonb('{\"title\":\"thinned\"}'), 'core.note', 'library', 't', 't'), \
             (1, 3, 'a', jsonb('{\"title\":\"A2\"}'), 'core.note', 'library', 't', 't');
             DELETE FROM item_versions WHERE item_seq = 1 AND version = 2;
             INSERT INTO edges (seq, id, from_id, to_id, edge_type, properties, version, \
             created_at, updated_at) VALUES \
             (1, 'e1', 'a', 'b', 'core.related', jsonb('{}'), 1, 't', 't'), \
             (2, 'e2', 'b', 'c', 'core.related', jsonb('{}'), 1, 't', 't'), \
             (3, 'e3', 'a', 'c', 'core.related', jsonb('{}'), 1, 't', 't');
             INSERT INTO table_rows (table_seq, id, updated_at, batch, body) VALUES \
             (1, 'r1', 't', 0, jsonb('{\"n\":1}')), (1, 'r2', 't', 0, jsonb('{\"n\":2}'));
             UPDATE backup_state SET changes = 7 WHERE id = 1;",
        )
        .unwrap();
        conn.execute(
            "INSERT INTO item_versions (item_seq, version, id, properties, type, tier, \
             occurred_at, created_at) VALUES (2, 1, 'b', ?1, 'core.note', 'library', 't', 't')",
            [MALFORMED_JSONB],
        )
        .unwrap();
        after
            .iter()
            .for_each(|migration| conn.execute_batch(migration.sql).unwrap());
        conn
    }

    fn next_kind(conn: &Connection) -> Option<String> {
        conn.query_row(
            "SELECT kind FROM fingerprint_fill ORDER BY kind LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()
        .unwrap()
    }

    // Each page commits on its own, as the running server does, so the next page starts from
    // only what the database records.
    fn run_page(conn: &mut Connection, limit: i64) -> bool {
        let tx = conn.transaction().unwrap();
        let more = page(&tx, limit).unwrap();
        tx.commit().unwrap();
        more
    }

    fn fingerprint(conn: &Connection, sql: &str) -> Option<Vec<u8>> {
        conn.query_row(sql, [], |row| row.get(0)).unwrap()
    }

    #[test]
    fn a_fresh_database_has_nothing_to_fill() {
        let mut conn = Connection::open_in_memory().unwrap();
        make_all(&conn).unwrap();
        assert_eq!(next_kind(&conn), None);
        assert!(!run_page(&mut conn, 500));
    }

    #[test]
    fn the_fill_walks_each_table_in_order_and_resumes_where_it_recorded() {
        let mut conn = upgraded();
        let mut walked: Vec<String> = Vec::new();
        assert_eq!(next_kind(&conn).as_deref(), Some("edges"));
        assert!(run_page(&mut conn, 2));
        walked.push("edges".into());
        // Edge 1 was filled by the first page; a fill that resumed from the start would fill it
        // again.
        conn.execute("UPDATE edges SET fingerprint = NULL WHERE seq = 1", [])
            .unwrap();
        while let Some(kind) = next_kind(&conn) {
            if walked.last() != Some(&kind) {
                walked.push(kind);
            }
            run_page(&mut conn, 2);
        }
        assert!(!run_page(&mut conn, 2));
        assert_eq!(walked, ["edges", "item_versions", "items", "table_rows"]);

        assert_eq!(
            fingerprint(&conn, "SELECT fingerprint FROM edges WHERE seq = 1"),
            None
        );
        for sql in [
            "SELECT fingerprint FROM edges WHERE seq = 2",
            "SELECT fingerprint FROM edges WHERE seq = 3",
            "SELECT fingerprint FROM items WHERE seq = 2",
            "SELECT fingerprint FROM items WHERE seq = 3",
            "SELECT fingerprint FROM table_rows WHERE id = 'r1'",
            "SELECT fingerprint FROM table_rows WHERE id = 'r2'",
        ] {
            assert_eq!(
                fingerprint(&conn, sql).map(|bytes| bytes.len()),
                Some(32),
                "{sql}"
            );
        }
        let item = fingerprint(&conn, "SELECT fingerprint FROM items WHERE seq = 1").unwrap();
        let first = "SELECT fingerprint FROM item_versions WHERE item_seq = 1 AND version = 1";
        let third = "SELECT fingerprint FROM item_versions WHERE item_seq = 1 AND version = 3";
        assert_eq!(fingerprint(&conn, first), Some(item.clone()));
        assert_ne!(fingerprint(&conn, third), Some(item));
        let thinned: i64 = conn
            .query_row(
                "SELECT count(*) FROM item_versions WHERE item_seq = 1 AND version = 2",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(thinned, 0);
        let malformed = "SELECT fingerprint FROM item_versions WHERE item_seq = 2";
        assert_eq!(fingerprint(&conn, malformed), None);
    }

    #[test]
    fn the_fill_leaves_the_backup_counter_where_it_was() {
        let mut conn = upgraded();
        let changes = |conn: &Connection| -> i64 {
            conn.query_row("SELECT changes FROM backup_state WHERE id = 1", [], |row| {
                row.get(0)
            })
            .unwrap()
        };
        let before = changes(&conn);
        {
            let tx = conn.transaction().unwrap();
            tx.execute("UPDATE items SET fingerprint = NULL WHERE seq = 1", [])
                .unwrap();
            assert_eq!(changes(&tx), before + 1, "an update moves the counter");
        }
        while run_page(&mut conn, 2) {}
        assert_eq!(changes(&conn), before);
    }

    #[tokio::test]
    async fn a_page_that_fails_is_tried_again_and_the_fill_completes() {
        let conn = Rc::new(RefCell::new(upgraded()));
        let calls = Rc::new(Cell::new(0u32));
        let next = {
            let (conn, calls) = (conn.clone(), calls.clone());
            move || {
                let (conn, calls) = (conn.clone(), calls.clone());
                async move {
                    calls.set(calls.get() + 1);
                    let more = if calls.get() == 2 {
                        Err(Refusal::new(Code::InternalError, "the page failed"))
                    } else {
                        Ok(run_page(&mut conn.borrow_mut(), 2))
                    };
                    Some((more, Duration::ZERO))
                }
            }
        };
        drive(next, Duration::from_millis(1)).await;
        assert_eq!(next_kind(&conn.borrow()), None);
        let filled = "SELECT fingerprint FROM table_rows WHERE id = 'r2'";
        assert_eq!(
            fingerprint(&conn.borrow(), filled).map(|bytes| bytes.len()),
            Some(32)
        );
        assert!(calls.get() > 2);
    }
}
