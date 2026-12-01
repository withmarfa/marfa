//! Wakes on other writers' commits, clock changes, delivery deadlines and its own retries.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::watch;
use tokio::task::{Id, JoinSet};

use super::deferred::Deferred;
use super::roster::{self, Roster};
use super::schedule::{self, Backlog, Context, Gap, Pass};
use super::{send, store};
use crate::app::App;
use crate::app::attention::faults::Place;
use crate::app::catalog;
use crate::app::connectors::read_only;
use crate::app::faults::HOLD_WEBHOOK_SCHEDULE;
use crate::app::outbound;
use crate::app::refusal::{Code, Result};
use crate::db::Write;
use crate::log;
use crate::telemetry::{Fault, Finished};

/// Attempts in flight at once; each subscription still takes one turn at a time.
const AT_ONCE: usize = 64;
/// Attempts in flight at once for the subscriptions of one maker.
const MAKER_SHARE: usize = 8;
/// Slots kept free of attempts past a maker's share, for a maker whose delivery falls due later.
const HEADROOM: usize = MAKER_SHARE;
const METHOD: &str = "WEBHOOKS";
const PATH: &str = "schedule";
const CUT_BEFORE_END: Duration = Duration::from_secs(1);
/// Prevents a persistent internal fault from causing a busy loop.
const HELD_BACK: Duration = Duration::from_secs(30);
/// The first wait after a failed read or write, which doubles up to `HELD_BACK`.
const FIRST_RETRY: Duration = Duration::from_millis(100);

#[derive(Debug)]
pub struct Webhooks {
    stopping: watch::Sender<bool>,
    cut: watch::Sender<bool>,
    running: watch::Sender<bool>,
    pub(super) roster: Roster,
}

impl Default for Webhooks {
    fn default() -> Webhooks {
        Webhooks {
            stopping: watch::Sender::new(false),
            cut: watch::Sender::new(false),
            running: watch::Sender::new(false),
            roster: Roster::default(),
        }
    }
}

impl Webhooks {
    pub fn stop(&self) {
        self.stopping.send_replace(true);
    }

    /// Cut attempts stay pending for the next start.
    pub async fn settle(&self, budget: Duration) {
        let mut running = self.running.subscribe();
        let patience = budget.saturating_sub(CUT_BEFORE_END);
        let idle = tokio::time::timeout(patience, running.wait_for(|running| !*running));
        if idle.await.is_err() {
            tracing::warn!("A webhook delivery outlived the stop's wait");
            self.cut.send_replace(true);
            let idle = running.wait_for(|running| !*running);
            let _ = tokio::time::timeout(CUT_BEFORE_END / 2, idle).await;
        }
    }
}

struct Running(watch::Sender<bool>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.send_replace(false);
    }
}

pub fn start(app: &Arc<App>) {
    roster::start(app);
    app.webhooks.running.send_replace(true);
    let running = Running(app.webhooks.running.clone());
    let app = app.clone();
    tokio::spawn(async move {
        let _running = running;
        Sender::new(app).run().await;
    });
}

/// A delivery under attempt and the maker whose share it takes.
struct Attempt {
    id: String,
    maker: String,
}

struct Sender {
    app: Arc<App>,
    stopping: watch::Receiver<bool>,
    commits: watch::Receiver<u64>,
    flying: JoinSet<Result<send::Ended>>,
    busy: HashMap<Id, Attempt>,
    held_back: HashMap<String, Instant>,
    deferred: Deferred,
    released: watch::Receiver<u64>,
    /// The count of lookup slots given back that every waiting delivery has been checked against.
    seen_released: u64,
    reported: Option<(Gap, Option<i64>)>,
    /// Retries set since the last good round; a failure while one is pending adds none.
    failures: u32,
    /// When to try again if nothing else wakes the sender first.
    retry: Option<Instant>,
}

/// What a round of scheduling passes came to.
#[derive(Default)]
struct Scheduled {
    /// The commits its own writes added to the count.
    commits: u64,
    failed: bool,
}

impl Sender {
    fn new(app: Arc<App>) -> Sender {
        Sender {
            stopping: app.webhooks.stopping.subscribe(),
            commits: app.db.commits(),
            app,
            flying: JoinSet::new(),
            busy: HashMap::new(),
            held_back: HashMap::new(),
            deferred: Deferred::default(),
            released: outbound::deliveries_released(),
            seen_released: 0,
            reported: None,
            failures: 0,
            retry: None,
        }
    }

    fn stopping(&self) -> bool {
        *self.stopping.borrow()
    }

    async fn run(mut self) {
        let mut moves = self.app.clock.moves();
        while !self.stopping() {
            moves.borrow_and_update();
            tokio::select! {
                biased;
                () = stopped(&mut self.stopping) => break,
                () = self.app.faults.hold(HOLD_WEBHOOK_SCHEDULE, None) => {}
            }
            // What is counted by now, the reads below see.
            let seen = *self.commits.borrow_and_update();
            let scheduled = self.schedule().await;
            if self.stopping() {
                break;
            }
            let filled = self.fill().await;
            self.pace(scheduled.failed || filled.is_err());
            let rest = self.rest(filled.unwrap_or_default());
            // A count past this holds a commit that is not the sender's own.
            let own = seen.saturating_add(scheduled.commits);
            tokio::select! {
                () = stopped(&mut self.stopping) => break,
                Some(joined) = self.flying.join_next_with_id(), if !self.flying.is_empty() => {
                    self.landed(joined);
                }
                open = counted_past(&mut self.commits, own) => if !open { break },
                changed = moves.changed() => if changed.is_err() { break },
                () = given_back(&mut self.released, self.seen_released), if self.deferred.any_waiting() => {
                    self.seen_released = *self.released.borrow();
                    self.deferred.release(outbound::delivery_share_is_free);
                }
                () = sleep(rest) => {}
            }
        }
        self.finish().await;
    }

    /// Queues what the log holds past the sender's place, a page a write.
    async fn schedule(&mut self) -> Scheduled {
        let mut scheduled = Scheduled::default();
        let mut synced = false;
        while !self.stopping() {
            let faults = self.app.faults.clone();
            match self
                .app
                .db
                .read(move |tx| schedule::behind(tx, &faults))
                .await
            {
                Ok(true) => {}
                Ok(false) => {
                    self.reported = None;
                    return scheduled;
                }
                Err(refused) => {
                    tracing::warn!(error = %refused, "The webhook sender could not read its place");
                    scheduled.failed = true;
                    return scheduled;
                }
            }
            let app = self.app.clone();
            // Only a pass that may queue a delivery is synced: a sent delivery keeps its ids.
            let write = if synced {
                Write::own()
            } else {
                Write::own().unsynced()
            };
            let (passed, counted) = self
                .app
                .db
                .write_counted(write, move |tx| {
                    if !write.sync && store::any_active(tx)? {
                        return Ok(None);
                    }
                    let catalog =
                        catalog::current(&app.catalog_handle(), tx, catalog::Snapshot::Committed)?;
                    let pulse = app.db.pulse();
                    let at = app.clock.stamp();
                    let read_only = read_only::current(
                        &app.read_only_handle(),
                        tx,
                        &at,
                        catalog::Snapshot::Pending,
                    )?;
                    let links = app.item_links();
                    schedule::pass(
                        tx,
                        &Context {
                            catalog: &catalog,
                            read_only: &read_only,
                            links: &links,
                            faults: &app.faults,
                            pulse: &pulse,
                            at: &at,
                            now_ms: app.clock.now_ms(),
                            backlog: Backlog::read(tx, &app.settings.seeds())?,
                        },
                    )
                    .map(Some)
                })
                .await;
            scheduled.commits += u64::from(counted);
            let Some(passed) = passed.transpose() else {
                synced = true;
                continue;
            };
            match passed {
                Ok(Pass::More) => {}
                Ok(Pass::Caught) => {
                    self.reported = None;
                    return scheduled;
                }
                Ok(Pass::Stuck { gap, at }) => {
                    if self.reported != Some((gap, at)) {
                        self.reported = Some((gap, at));
                        report(&self.app, gap);
                    }
                    return scheduled;
                }
                Err(refused) => {
                    tracing::warn!(error = %refused, "A webhook scheduling pass did not finish");
                    scheduled.failed = true;
                    return scheduled;
                }
            }
        }
        scheduled
    }

    /// A failure owes a retry. One still pending stands, because a failure before it is due
    /// comes from a round something else started early; one that has passed doubles the wait.
    fn pace(&mut self, failed: bool) {
        if !failed {
            self.failures = 0;
            self.retry = None;
            return;
        }
        let now = Instant::now();
        if self.retry.is_some_and(|at| at > now) {
            return;
        }
        let doubled = 2_u32.saturating_pow(self.failures);
        let wait = FIRST_RETRY.saturating_mul(doubled).min(HELD_BACK);
        self.failures = self.failures.saturating_add(1);
        self.retry = Some(now + wait);
    }

    /// Starts what has fallen due, and answers when the next delivery not under way falls due,
    /// unless what is due could not be read.
    async fn fill(&mut self) -> Result<Option<i64>> {
        let now = Instant::now();
        self.held_back.retain(|_, until| *until > now);
        self.deferred.expire(now);
        let free = AT_ONCE.saturating_sub(self.busy.len());
        let beyond_share = (AT_ONCE - HEADROOM).saturating_sub(self.busy.len());
        let mut excluded: Vec<String> = self
            .busy
            .values()
            .map(|attempt| attempt.id.clone())
            .chain(self.held_back.keys().cloned())
            .chain(self.deferred.waiting().map(str::to_string))
            .collect();
        let holding: Vec<String> = self
            .busy
            .values()
            .map(|attempt| attempt.maker.clone())
            .collect();
        let now_ms = self.app.clock.now_ms();
        let read = self
            .app
            .db
            .read(move |tx| {
                let due = if free > 0 {
                    store::due(
                        tx,
                        now_ms,
                        &excluded,
                        &holding,
                        MAKER_SHARE,
                        free,
                        beyond_share,
                    )?
                } else {
                    Vec::new()
                };
                excluded.extend(due.iter().map(|due| due.id.clone()));
                Ok((due, store::next_due(tx, now_ms, &excluded)?))
            })
            .await;
        let (due, next) = match read {
            Ok(read) => read,
            Err(refused) => {
                tracing::warn!(error = %refused, "The webhook sender could not read what is due");
                return Err(refused);
            }
        };
        for store::Due { id, maker } in due {
            let spent = self.deferred.spent(&id, now);
            let attempt = send::attempt(self.app.clone(), id.clone(), maker.clone(), spent);
            let handle = self.flying.spawn(attempt);
            self.busy.insert(handle.id(), Attempt { id, maker });
        }
        Ok(next)
    }

    fn landed(
        &mut self,
        joined: std::result::Result<(Id, Result<send::Ended>), tokio::task::JoinError>,
    ) {
        let (id, outcome) = match joined {
            Ok((id, outcome)) => (id, outcome.map_err(|refused| refused.to_string())),
            Err(error) => (error.id(), Err(error.to_string())),
        };
        let Some(Attempt {
            id: delivery,
            maker,
        }) = self.busy.remove(&id)
        else {
            return;
        };
        match outcome {
            Ok(send::Ended::Settled) => self.deferred.settle(&delivery),
            Ok(send::Ended::Changed) => {}
            Ok(send::Ended::Deferred) => {
                // The count is read before the room is checked, so a slot given back between them is seen.
                let counted = *self.released.borrow();
                let waiting = !outbound::delivery_share_is_free(&maker);
                if waiting && !self.deferred.any_waiting() {
                    self.seen_released = counted;
                }
                self.deferred
                    .defer(&delivery, &maker, Instant::now(), waiting);
            }
            Err(error) => {
                self.deferred.settle(&delivery);
                tracing::warn!(%error, delivery, "A webhook delivery's attempt did not finish");
                self.held_back.insert(delivery, Instant::now() + HELD_BACK);
            }
        }
    }

    /// A paused test clock wakes the sender directly instead of using a timer.
    fn rest(&self, next: Option<i64>) -> Option<Duration> {
        let held = self
            .held_back
            .values()
            .min()
            .map(|until| until.saturating_duration_since(Instant::now()));
        let due = next
            .filter(|_| self.busy.len() < AT_ONCE && !self.app.clock.is_paused())
            .map(|due| {
                let wait = due.saturating_sub(self.app.clock.now_ms()).max(0);
                Duration::from_millis(u64::try_from(wait).unwrap_or(u64::MAX))
            });
        let limit = self
            .deferred
            .next_limit()
            .map(|limit| limit.saturating_duration_since(Instant::now()));
        let retry = self
            .retry
            .map(|at| at.saturating_duration_since(Instant::now()));
        [held, due, limit, retry].into_iter().flatten().min()
    }

    /// Lets the attempts under way record what they met, unless the stop's wait runs out first.
    async fn finish(mut self) {
        let mut cut = self.app.webhooks.cut.subscribe();
        loop {
            tokio::select! {
                joined = self.flying.join_next_with_id() => match joined {
                    Some(joined) => self.landed(joined),
                    None => return,
                },
                () = stopped(&mut cut) => {
                    self.flying.abort_all();
                    while self.flying.join_next().await.is_some() {}
                    return;
                }
            }
        }
    }
}

async fn stopped(raised: &mut watch::Receiver<bool>) {
    let _ = raised.wait_for(|raised| *raised).await;
}

/// Answers once more than `past` commits are counted, and `false` if no more ever will be.
async fn counted_past(commits: &mut watch::Receiver<u64>, past: u64) -> bool {
    commits.wait_for(|count| *count > past).await.is_ok()
}

async fn given_back(released: &mut watch::Receiver<u64>, seen: u64) {
    if released.wait_for(|count| *count != seen).await.is_err() {
        std::future::pending::<()>().await;
    }
}

async fn sleep(rest: Option<Duration>) {
    match rest {
        Some(rest) => tokio::time::sleep(rest).await,
        None => std::future::pending().await,
    }
}

/// A gap is reported as an unhandled fault is: its log line, attention and error tracking.
fn report(app: &Arc<App>, gap: Gap) {
    let request_id = uuid::Uuid::now_v7().to_string();
    log::unhandled(&request_id, METHOD, PATH, None, gap.describe());
    let timestamp = app.clock.stamp();
    let live = app.settings.live();
    app.report_fault(
        Place::WebhookSchedule,
        None,
        &Finished {
            request_id: &request_id,
            method: METHOD,
            path: PATH,
            route: None,
            transport: "internal",
            status: 500,
            error_code: Some(Code::InternalError.wire()),
            fault: Some(&Arc::new(Fault::internal(gap.describe()))),
            settings: &live,
            timestamp: &timestamp,
        },
    );
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::super::deferred::LIMIT;
    use super::super::send::tests::{STANDING, seeded, stored};
    use super::super::started;
    use super::*;
    use crate::app::refusal::Refusal;

    /// How long a wake that is not held back may take.
    const PROMPT: Duration = Duration::from_secs(2);
    /// Long enough for a first retry and several after it, and for a spin to show.
    const WINDOW: Duration = Duration::from_millis(1_500);

    /// A logged event no webhook is sent, so a pass has only the sender's place to move.
    const LOG_AN_EVENT: &str = "INSERT INTO event_log (event_type, item_id, type, source, at, \
         payload, fanout) VALUES ('item.created', 'i', 'core.note', 'test', \
         '2026-01-01T00:00:00.000Z', '{}', 0)";

    /// SQLite takes the statements and then rejects the commit, which no fault of ours does.
    const FAIL_THE_COMMIT: &str = "CREATE TABLE commit_parent (id INTEGER PRIMARY KEY);
         CREATE TABLE commit_child (
             parent INTEGER REFERENCES commit_parent (id) DEFERRABLE INITIALLY DEFERRED);
         CREATE TRIGGER commit_fails AFTER UPDATE ON webhook_position
             BEGIN INSERT INTO commit_child VALUES (1); END;";

    /// Fails the write that would move the sender to the first event, and no later one.
    const FAIL_THE_FIRST_MOVE: &str = "CREATE TRIGGER move_fails BEFORE UPDATE ON \
         webhook_position WHEN new.event_id = 1 BEGIN SELECT RAISE(ABORT, 'refused'); END";

    async fn run_sql(app: &App, sql: &'static str) {
        app.db
            .write(Write::own(), move |tx| Ok(tx.execute_batch(sql)?))
            .await
            .unwrap();
    }

    /// The commit count, once nothing the start left running still moves it.
    async fn quiet(app: &App) -> u64 {
        let commits = app.db.commits();
        loop {
            let before = *commits.borrow();
            tokio::time::sleep(Duration::from_millis(200)).await;
            if *commits.borrow() == before {
                return before;
            }
        }
    }

    async fn reaches(app: &App, event: i64) {
        tokio::time::timeout(PROMPT, async {
            while app.db.read(store::position).await.unwrap() != Some(event) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the sender was woken");
    }

    /// Holds the writer until `release` is sent, then gives it up without a commit.
    async fn held_writer(app: &Arc<App>) -> std::sync::mpsc::Sender<()> {
        let (release, gate) = std::sync::mpsc::channel::<()>();
        let (started, holding) = tokio::sync::oneshot::channel();
        let app = app.clone();
        tokio::spawn(async move {
            app.db
                .write(Write::own(), move |_| {
                    let _ = started.send(());
                    let _ = gate.recv();
                    Err::<(), _>(Refusal::internal("held"))
                })
                .await
        });
        holding.await.unwrap();
        release
    }

    /// Queues another writer's event behind the sender's own write, then lets both run.
    async fn log_behind_the_senders_pass(app: &Arc<App>, mut sender: Sender) {
        run_sql(app, LOG_AN_EVENT).await;
        quiet(app).await;
        let release = held_writer(app).await;
        sender.commits.borrow_and_update();
        tokio::spawn(sender.run());
        tokio::time::sleep(Duration::from_millis(200)).await;
        let other = app.clone();
        let other = tokio::spawn(async move { run_sql(&other, LOG_AN_EVENT).await });
        tokio::time::sleep(Duration::from_millis(100)).await;
        release.send(()).unwrap();
        // The runtime has one thread, so the sender sees nothing until both writes are done.
        std::thread::sleep(Duration::from_millis(200));
        other.await.unwrap();
    }

    #[tokio::test]
    async fn a_pass_whose_commit_fails_is_retried_without_spinning() {
        let (_dir, app) = started().await;
        run_sql(&app, FAIL_THE_COMMIT).await;
        run_sql(&app, LOG_AN_EVENT).await;
        let before = quiet(&app).await;
        tokio::spawn(Sender::new(app.clone()).run());
        tokio::time::sleep(WINDOW).await;
        // Only the sender writes meanwhile, and a rejected commit is counted too.
        let passes = *app.db.commits().borrow() - before;
        assert!((3..=8).contains(&passes), "{passes} passes");
        assert_eq!(app.db.read(store::position).await.unwrap(), Some(0));
        run_sql(&app, "DROP TRIGGER commit_fails").await;
        reaches(&app, 1).await;
        app.webhooks.stop();
    }

    #[tokio::test]
    async fn a_failure_while_a_retry_is_pending_leaves_it_and_its_doubling_alone() {
        let (_dir, app) = started().await;
        let mut sender = Sender::new(app);
        sender.pace(true);
        let first = sender.retry.unwrap();
        assert_eq!(sender.failures, 1);
        // Rounds a commit or a finished attempt started early fail before the retry is due.
        for _ in 0..10 {
            sender.pace(true);
        }
        assert_eq!(sender.retry, Some(first));
        assert_eq!(sender.failures, 1);
        // The witness: a round that fails once the retry has passed doubles the wait.
        sender.retry = Some(Instant::now() - Duration::from_millis(1));
        sender.pace(true);
        assert_eq!(sender.failures, 2);
        assert!(sender.retry.unwrap() > Instant::now() + FIRST_RETRY);
        sender.pace(false);
        assert_eq!((sender.failures, sender.retry), (0, None));
    }

    #[tokio::test]
    async fn a_sender_woken_by_commits_while_reads_fail_catches_up_soon_after_they_recover() {
        let (_dir, app) = started().await;
        run_sql(&app, LOG_AN_EVENT).await;
        quiet(&app).await;
        app.faults.set("refuse:read", None).unwrap();
        tokio::spawn(Sender::new(app.clone()).run());
        tokio::time::sleep(Duration::from_millis(50)).await;
        for _ in 0..9 {
            run_sql(&app, LOG_AN_EVENT).await;
            tokio::time::sleep(Duration::from_millis(60)).await;
        }
        let refused = app.faults.list()[0].fired;
        assert!(refused >= 3, "{refused} reads were refused");
        app.faults.clear(None);
        tokio::time::timeout(Duration::from_secs(10), async {
            while app.db.read(store::position).await.unwrap() != Some(10) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the retry was not pushed out by the commits that woke the sender");
        app.webhooks.stop();
    }

    #[tokio::test]
    async fn a_read_that_fails_once_the_wait_is_over_waits_again() {
        let (_dir, app) = started().await;
        run_sql(&app, FAIL_THE_COMMIT).await;
        run_sql(&app, LOG_AN_EVENT).await;
        let before = quiet(&app).await;
        let mut commits = app.db.commits();
        tokio::spawn(Sender::new(app.clone()).run());
        commits.wait_for(|count| *count > before).await.unwrap();
        app.faults.set("refuse:read", None).unwrap();
        tokio::time::sleep(WINDOW).await;
        let refused = app.faults.list()[0].fired;
        assert!((3..=16).contains(&refused), "{refused} reads");
        app.faults.clear(None);
        run_sql(&app, "DROP TRIGGER commit_fails").await;
        reaches(&app, 1).await;
        app.webhooks.stop();
    }

    #[tokio::test]
    async fn another_writers_commit_wakes_a_sender_whose_own_write_failed() {
        let (_dir, app) = started().await;
        run_sql(&app, FAIL_THE_FIRST_MOVE).await;
        let mut sender = Sender::new(app.clone());
        // Its retry is now the longest there is, so only the other commit can wake it in time.
        sender.failures = 20;
        log_behind_the_senders_pass(&app, sender).await;
        reaches(&app, 2).await;
        app.webhooks.stop();
    }

    #[tokio::test]
    async fn a_delivery_another_writer_makes_due_is_not_held_back_by_a_retry() {
        let (_dir, app) = started().await;
        seeded(&app, STANDING, true).await;
        run_sql(
            &app,
            "UPDATE webhook_deliveries SET due_at = '2099-01-01T00:00:00.000Z'",
        )
        .await;
        run_sql(&app, FAIL_THE_FIRST_MOVE).await;
        run_sql(&app, LOG_AN_EVENT).await;
        let before = quiet(&app).await;
        let mut commits = app.db.commits();
        let mut sender = Sender::new(app.clone());
        sender.failures = 20;
        tokio::spawn(sender.run());
        commits.wait_for(|count| *count > before).await.unwrap();
        assert_eq!(quiet(&app).await, before + 1, "the pass has failed");
        assert_eq!(stored(&app, "d1").await.status, store::Status::Pending);
        run_sql(
            &app,
            "UPDATE webhook_deliveries SET due_at = '2026-01-01T00:00:00.000Z' WHERE id = 'd1'",
        )
        .await;
        tokio::time::timeout(PROMPT, async {
            // The receiver's address is not public, so an attempt settles it without connecting.
            while stored(&app, "d1").await.status != store::Status::Failed {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the due delivery was attempted");
        app.webhooks.stop();
    }

    #[tokio::test]
    async fn another_writers_commit_wakes_a_sender_whose_own_write_succeeded() {
        let (_dir, app) = started().await;
        log_behind_the_senders_pass(&app, Sender::new(app.clone())).await;
        reaches(&app, 2).await;
        app.webhooks.stop();
    }

    #[tokio::test]
    async fn a_delivery_that_changed_after_connecting_starts_no_wait_for_a_slot() {
        let (_dir, app) = started().await;
        let mut sender = Sender::new(app);
        let handle = sender.flying.spawn(async { Ok(send::Ended::Changed) });
        sender.busy.insert(
            handle.id(),
            Attempt {
                id: "d1".into(),
                maker: "key:maker".into(),
            },
        );
        let joined = sender.flying.join_next_with_id().await.unwrap();
        sender.landed(joined);
        let later = Instant::now() + LIMIT * 2;
        assert!(!sender.deferred.spent("d1", later));
        assert!(!sender.deferred.any_waiting());
        assert_eq!(sender.deferred.next_limit(), None);
    }
}
