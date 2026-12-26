use std::sync::Arc;

use rusqlite::{Transaction, params};
use serde_json::{Value, json};

use super::super::App;
use super::super::access::Caller;
use super::super::catalog::{self, Snapshot};
use super::super::clock::{Unread, readable};
use super::super::edges::write::purge_edge;
use super::super::housekeeping::{DAY_MS, Report, Run, cutoff};
use super::super::refusal::{Refusal, Result};
use super::super::unit::Unit;
use super::plan::{Act, Asked, Gate, plan};
use super::rows::{self, RETAINED_FROM};
use super::write::purge;
use crate::settings::registry::TRASH_RETENTION_DAYS;

const BATCH: i64 = 200;

const NAMED: usize = 5;

type Position = (String, String);

fn binned_after_sql() -> String {
    format!(
        "SELECT {RETAINED_FROM}, id FROM items WHERE state = 'trashed' AND {} \
         AND {RETAINED_FROM} < ?1 AND {RETAINED_FROM} >= ?2 \
         AND ({RETAINED_FROM}, id) > (?2, ?3) \
         ORDER BY {RETAINED_FROM}, id LIMIT ?4",
        readable(RETAINED_FROM)
    )
}

fn binned_after(
    tx: &Transaction<'_>,
    before: &str,
    after: &Position,
    limit: i64,
) -> Result<Vec<Position>> {
    let mut statement = tx.prepare_cached(&binned_after_sql())?;
    Ok(statement
        .query_map(params![before, after.0, after.1, limit], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?
        .collect::<rusqlite::Result<_>>()?)
}

/// One row's failure takes back that row alone; a row that cannot be read or moved stays.
pub(super) fn alone(
    tx: &Transaction<'_>,
    work: impl FnOnce() -> Result<()>,
) -> Result<Option<Refusal>> {
    tx.execute_batch("SAVEPOINT one_row")?;
    match work() {
        Ok(()) => {
            tx.execute_batch("RELEASE one_row")?;
            Ok(None)
        }
        Err(refused) => {
            tx.execute_batch("ROLLBACK TO one_row; RELEASE one_row")?;
            Ok(Some(refused))
        }
    }
}

/// Whether what stopped a row says the store failed, and not that this row
/// cannot go: a constraint holds that row back and leaves every other one free.
fn is_actual_error(stopped: &Refusal) -> bool {
    stopped.code.status() >= 500 && stopped.database_code() != Some("SQLITE_CONSTRAINT")
}

#[derive(Debug, Default)]
struct Stopped {
    count: usize,
    named: Vec<String>,
    first_reason: Option<String>,
}

impl Stopped {
    fn add(&mut self, id: &str, stopped: &Refusal) {
        self.count += 1;
        if self.named.len() < NAMED {
            self.named.push(id.to_string());
        }
        self.first_reason.get_or_insert_with(|| stopped.to_string());
    }

    fn join(&mut self, batch: Stopped) {
        self.count += batch.count;
        self.named.extend(batch.named);
        self.named.truncate(NAMED);
        self.first_reason = self.first_reason.take().or(batch.first_reason);
    }

    fn report(&self) {
        if let Some(error) = &self.first_reason {
            tracing::error!(
                count = self.count,
                items = ?self.named,
                error = %error,
                "Items could not be purged"
            );
        }
    }
}

#[derive(Default)]
struct Batch {
    deleted: usize,
    refused: usize,
    failed: usize,
    first_error: Option<Refusal>,
    stopped: Stopped,
    next: Option<Position>,
}

/// One batch, inside the write that removes it: the retention is read here, so
/// a retention raised or set to zero during a run holds for what has not gone.
fn purge_batch(unit: &Unit<'_, '_>, app: &App, after: &Position) -> Result<Batch> {
    let tx = unit.tx();
    let Some(before) = cutoff(tx, app, TRASH_RETENTION_DAYS, DAY_MS)? else {
        return Ok(Batch::default());
    };
    let catalog = catalog::current(&app.catalog_handle(), tx, Snapshot::Pending)?;
    let gate = Gate {
        tx,
        caller: &unit.caller,
        catalog: &catalog,
        claim: None,
        server_own: false,
    };
    let chosen = binned_after(tx, &before, after, BATCH + 1)?;
    let taken = &chosen[..chosen.len().min(BATCH as usize)];
    let mut batch = Batch {
        next: taken.last().filter(|_| chosen.len() > taken.len()).cloned(),
        ..Batch::default()
    };
    for (_, id) in taken {
        let mut gone = 0;
        let stopped = alone(tx, || {
            // A part goes with its host, so a row chosen here can have gone already.
            if rows::by_id(tx, id)?.is_none() {
                return Ok(());
            }
            let asked = Asked::of(id.clone(), None);
            let purging = plan(&gate, Act::Purge, &[asked])?.purging;
            for row in &purging {
                for (edge, source) in &row.edges {
                    purge_edge(unit, edge, source, &row.item.id)?;
                }
                purge(unit, &row.item)?;
            }
            gone = purging.len();
            Ok(())
        })?;
        match stopped {
            None => batch.deleted += gone,
            Some(stopped) => {
                batch.stopped.add(id, &stopped);
                if is_actual_error(&stopped) {
                    batch.failed += 1;
                    batch.first_error.get_or_insert(stopped);
                } else {
                    batch.refused += 1;
                }
            }
        }
    }
    if batch.deleted > 0 {
        unit.audit_set(
            "item",
            Some(json!({ "deleted": batch.deleted, "before": before })),
        )?;
    }
    Ok(batch)
}

fn result(deleted: usize, passed_over: usize) -> Value {
    let mut result = json!({ "deleted": deleted });
    if passed_over > 0 {
        result["passed_over"] = passed_over.into();
    }
    result
}

const UNREAD: Unread<'static> = Unread {
    table: "items",
    time: RETAINED_FROM,
    scope: "state = 'trashed'",
};

async fn report_kept(app: &Arc<App>, run: &Run) -> Result<()> {
    let (live, job) = (app.clone(), run.job);
    let kept = app
        .db
        .read(
            move |tx| match cutoff(tx, &live, TRASH_RETENTION_DAYS, DAY_MS)? {
                Some(_) => UNREAD.report(tx, job, []),
                None => Ok(0),
            },
        )
        .await?;
    run.kept_unread(kept);
    Ok(())
}

pub async fn trash_purge(app: Arc<App>, run: Run) -> Result<Report> {
    let live = app.clone();
    let due = app
        .db
        .read(
            move |tx| match cutoff(tx, &live, TRASH_RETENTION_DAYS, DAY_MS)? {
                Some(before) => Ok(!binned_after(tx, &before, &Position::default(), 1)?.is_empty()),
                None => Ok(false),
            },
        )
        .await?;
    if !due {
        report_kept(&app, &run).await?;
        return Ok(Report::done(result(0, 0)));
    }
    let mut stopped = Stopped::default();
    let ended = purge_due(&app, &run, &mut stopped).await;
    stopped.report();
    if ended.as_ref().is_ok_and(|report| !report.again) {
        report_kept(&app, &run).await?;
    }
    ended
}

async fn purge_due(app: &Arc<App>, run: &Run, stopped: &mut Stopped) -> Result<Report> {
    let (mut refused, mut failed, mut first_error) = (0, 0, None);
    let mut after = Position::default();
    loop {
        let live = app.clone();
        let batch = app
            .write(&Caller::Server, "items.trash_purged", move |unit| {
                purge_batch(unit, &live, &after)
            })
            .await?;
        refused += batch.refused;
        failed += batch.failed;
        first_error = first_error.or(batch.first_error);
        stopped.join(batch.stopped);
        match batch.next {
            Some(next) if batch.deleted == 0 && run.go_on().await => after = next,
            next => {
                if let (0, 0, Some(error)) = (batch.deleted, refused, first_error) {
                    return Err(error);
                }
                let passed_over = refused + failed;
                return Ok(Report {
                    result: result(batch.deleted, passed_over),
                    again: batch.deleted > 0 && (next.is_some() || passed_over > 0),
                    next_at: None,
                    failure: None,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::*;

    #[test]
    fn the_purge_reads_the_items_past_their_retention_by_their_index() {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&conn).unwrap();
        let tx = conn.transaction().unwrap();
        let plan: Vec<String> = tx
            .prepare(&format!("EXPLAIN QUERY PLAN {}", binned_after_sql()))
            .unwrap()
            .query_map(params!["2026", "", "", 1], |row| row.get(3))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(plan.len(), 1, "{plan:?}");
        assert!(
            plan[0].contains("INDEX items_bin_age (<expr>>? AND <expr><?)"),
            "{plan:?}"
        );
    }

    #[test]
    fn a_run_counts_every_row_it_could_not_take_and_names_the_first_few() {
        let reason = |word: &str| Refusal::validation(word.to_string());
        let (mut run, mut batch) = (Stopped::default(), Stopped::default());
        for n in 0..NAMED + 1 {
            run.add(&format!("first {n}"), &reason("first"));
            batch.add(&format!("second {n}"), &reason("second"));
        }
        run.join(batch);

        assert_eq!(run.count, 2 * (NAMED + 1));
        assert_eq!(run.named.len(), NAMED);
        assert_eq!(run.named[0], "first 0");
        assert!(run.first_reason.unwrap().contains("first"));
    }
}
