//! A larger type reindexes a page per write, so the writer serves other callers between pages.

use std::sync::{Arc, Weak};
use std::time::Duration;

use rusqlite::Transaction;
use tokio::sync::Notify;
use tokio::time::Instant;

use super::App;
use super::catalog::{self, Catalog, Snapshot};
use super::items::{self, sort_keys};
use super::refusal::Result;
use crate::db::Write;

const FIRST_RETRY: Duration = Duration::from_secs(1);
const MOST_RETRY: Duration = Duration::from_secs(60);

struct Queue {
    name: &'static str,
    page: fn(&Transaction<'_>, &Catalog) -> Result<bool>,
    queued: fn(&Transaction<'_>, &Catalog) -> Result<bool>,
    failures: u32,
    retry_at: Option<Instant>,
}

fn queues() -> [Queue; 2] {
    let queue = |name, page, queued| Queue {
        name,
        page,
        queued,
        failures: 0,
        retry_at: None,
    };
    [
        queue(
            "search",
            |tx, catalog| items::reindex_page(tx, &catalog.rules),
            |tx, _| items::reindex_queued(tx),
        ),
        queue(
            "sort keys",
            |tx, catalog| {
                sort_keys::drop_undeclared(tx, &catalog.rules)?;
                sort_keys::fill_page(tx)
            },
            |tx, catalog| sort_keys::queued(tx, &catalog.rules),
        ),
    ]
}

fn backoff(failures: u32) -> Duration {
    let doubled = 2u32.saturating_pow(failures.saturating_sub(1));
    FIRST_RETRY.saturating_mul(doubled).min(MOST_RETRY)
}

pub fn start(app: &Arc<App>) {
    let wake = app.reindexing.clone();
    let app = Arc::downgrade(app);
    tokio::spawn(run(app, wake));
}

async fn run(app: Weak<App>, wake: Arc<Notify>) {
    let mut queues = queues();
    loop {
        let Some(held) = app.upgrade() else {
            return;
        };
        let mut more = false;
        for queue in &mut queues {
            // A wake leaves a failed queue to its own time.
            if queue.retry_at.is_none_or(|at| at <= Instant::now()) {
                more |= queue.write_page(&held).await;
            }
        }
        drop(held);
        if more {
            continue;
        }
        match queues.iter().filter_map(|queue| queue.retry_at).min() {
            Some(at) => tokio::select! {
                () = tokio::time::sleep_until(at) => {}
                () = wake.notified() => {}
            },
            None => wake.notified().await,
        }
    }
}

impl Queue {
    async fn write_page(&mut self, app: &App) -> bool {
        let (cache, page) = (app.catalog_handle(), self.page);
        let written = app
            .db
            .write(Write::own(), move |tx| {
                page(tx, &*catalog::current(&cache, tx, Snapshot::Pending)?)
            })
            .await;
        self.retry_at = None;
        let refusal = match written {
            Ok(more) => {
                if std::mem::take(&mut self.failures) > 0 {
                    tracing::info!(queue = self.name, "Reindex pages are written again");
                }
                return more;
            }
            Err(refusal) => refusal,
        };
        if self.failures == 0 {
            tracing::warn!(
                queue = self.name,
                code = refusal.code.wire(),
                "A reindex page failed; it is tried again while anything is queued"
            );
        }
        let (cache, queued) = (app.catalog_handle(), self.queued);
        let owed = app
            .db
            .read(move |tx| queued(tx, &*catalog::current(&cache, tx, Snapshot::Committed)?))
            .await;
        if owed.unwrap_or(true) {
            self.failures = self.failures.saturating_add(1);
            self.retry_at = Some(Instant::now() + backoff(self.failures));
        } else {
            self.failures = 0;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::faults::REFUSE_WRITE;
    use crate::settings::{Environment, Settings};

    async fn started() -> (tempfile::TempDir, Arc<App>) {
        let dir = tempfile::tempdir().unwrap();
        let database = dir.path().join("marfa.db");
        let blobs = dir.path().join("blobs");
        let socket = dir.path().join("s.sock");
        let pairs = [
            ("MARFA_DATABASE_PATH", database.to_str().unwrap()),
            ("MARFA_BLOB_PATH", blobs.to_str().unwrap()),
            ("MARFA_CONTROL_SOCKET", socket.to_str().unwrap()),
            ("MARFA_TEST_HOOKS", "true"),
        ];
        let settings = Settings::read(Environment::from_pairs(&pairs)).unwrap();
        let app = App::start(settings).await.unwrap();
        // Time for the loop to find nothing queued and wait to be woken.
        tokio::time::sleep(Duration::from_millis(200)).await;
        (dir, app)
    }

    async fn queue(app: &App, sql: &'static str) {
        app.db
            .write(Write::own(), move |tx| Ok(tx.execute_batch(sql)?))
            .await
            .unwrap();
    }

    async fn is_queued(app: &App) -> bool {
        let sql = "SELECT EXISTS (SELECT 1 FROM items_fts_stale) \
                   OR EXISTS (SELECT 1 FROM sort_indexes WHERE ready = 0) \
                   OR EXISTS (SELECT 1 FROM sort_indexes_dropping)";
        app.db
            .read(move |tx| Ok(tx.query_row(sql, [], |row| row.get(0))?))
            .await
            .unwrap()
    }

    fn refused(app: &App) -> u32 {
        app.faults
            .list()
            .iter()
            .find(|fault| fault.name == format!("refuse:{}", REFUSE_WRITE.name))
            .map_or(0, |fault| fault.fired)
    }

    async fn until(what: &str, mut done: impl AsyncFnMut() -> bool) {
        let waited = tokio::time::timeout(Duration::from_secs(20), async {
            while !done().await {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });
        waited.await.unwrap_or_else(|_| panic!("{what}"));
    }

    const SEARCH: &str = "INSERT INTO items_fts_stale (type, state, after_seq) \
                          VALUES ('core.note', 'active', 0)";
    const SORT_KEY: &str = "INSERT INTO sort_indexes (type, name) VALUES ('core.note', 'title')";
    const UNDECLARED: &str = "INSERT INTO sort_indexes_dropping (type, name) \
                              VALUES ('core.note', 'gone')";

    #[tokio::test]
    async fn a_page_that_fails_is_tried_again_unasked_until_the_queue_is_empty() {
        for queued in [SEARCH, SORT_KEY, UNDECLARED] {
            let (_dir, app) = started().await;
            queue(&app, queued).await;
            app.faults.set("refuse:write", None).unwrap();
            app.reindexing.notify_one();
            until("no page was tried", async || refused(&app) >= 2).await;
            assert!(is_queued(&app).await, "{queued}");

            app.faults.clear(Some("refuse:write"));
            until("the queue never emptied", async || !is_queued(&app).await).await;
        }
    }

    #[tokio::test]
    async fn wakes_do_not_shorten_the_wait_of_a_failed_page() {
        let (_dir, app) = started().await;
        queue(&app, SEARCH).await;
        queue(&app, SORT_KEY).await;
        let began = Instant::now();
        app.faults.set("refuse:write", None).unwrap();
        for _ in 0..50 {
            app.reindexing.notify_one();
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let tried = refused(&app);
        let most = 2 * (1 + began.elapsed().as_secs());
        assert!((2..=most).contains(&u64::from(tried)), "{tried} tries");
    }

    #[tokio::test]
    async fn a_failed_page_with_nothing_queued_is_not_tried_again() {
        let (_dir, app) = started().await;
        app.faults.set("refuse:write", None).unwrap();
        app.reindexing.notify_one();
        until("no page was tried", async || refused(&app) >= 2).await;
        tokio::time::sleep(FIRST_RETRY * 2).await;
        assert_eq!(refused(&app), 2);
    }

    #[test]
    fn the_wait_doubles_to_its_ceiling() {
        let waits = [1, 2, 3, 7, 8, u32::MAX].map(|failures| backoff(failures).as_secs());
        assert_eq!(waits, [1, 2, 4, 60, 60, 60]);
    }
}
