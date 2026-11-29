//! Wakes on commits, clock changes and delivery deadlines.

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
        }
    }

    fn stopping(&self) -> bool {
        *self.stopping.borrow()
    }

    async fn run(mut self) {
        let mut moves = self.app.clock.moves();
        while !self.stopping() {
            self.commits.borrow_and_update();
            moves.borrow_and_update();
            tokio::select! {
                biased;
                () = stopped(&mut self.stopping) => break,
                () = self.app.faults.hold(HOLD_WEBHOOK_SCHEDULE, None) => {}
            }
            self.schedule().await;
            if self.stopping() {
                break;
            }
            let next = self.fill().await;
            let rest = self.rest(next);
            tokio::select! {
                () = stopped(&mut self.stopping) => break,
                Some(joined) = self.flying.join_next_with_id(), if !self.flying.is_empty() => {
                    self.landed(joined);
                }
                changed = self.commits.changed() => if changed.is_err() { break },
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
    async fn schedule(&mut self) {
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
                    return;
                }
                Err(refused) => {
                    tracing::warn!(error = %refused, "The webhook sender could not read its place");
                    return;
                }
            }
            // The pass sees every commit counted so far, and its own commit, once written, wakes nothing.
            let before = *self.commits.borrow_and_update();
            let app = self.app.clone();
            // Only a pass that may queue a delivery is synced: a sent delivery keeps its ids.
            let write = if synced {
                Write::own()
            } else {
                Write::own().unsynced()
            };
            let passed = self
                .app
                .db
                .write(write, move |tx| {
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
            if own_commit(before, *self.commits.borrow(), passed.is_ok()) {
                self.commits.borrow_and_update();
            }
            let Some(passed) = passed.transpose() else {
                synced = true;
                continue;
            };
            match passed {
                Ok(Pass::More) => {}
                Ok(Pass::Caught) => {
                    self.reported = None;
                    return;
                }
                Ok(Pass::Stuck { gap, at }) => {
                    if self.reported != Some((gap, at)) {
                        self.reported = Some((gap, at));
                        report(&self.app, gap);
                    }
                    return;
                }
                Err(refused) => {
                    tracing::warn!(error = %refused, "A webhook scheduling pass did not finish");
                    return;
                }
            }
        }
    }

    /// Starts what has fallen due, and answers when the next delivery not under way falls due.
    async fn fill(&mut self) -> Option<i64> {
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
                return None;
            }
        };
        for store::Due { id, maker } in due {
            let spent = self.deferred.spent(&id, now);
            let attempt = send::attempt(self.app.clone(), id.clone(), maker.clone(), spent);
            let handle = self.flying.spawn(attempt);
            self.busy.insert(handle.id(), Attempt { id, maker });
        }
        next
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
        [held, due, limit].into_iter().flatten().min()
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

/// Whether the count of commits moved by exactly the pass's own write, which woke nothing to answer.
fn own_commit(before: u64, now: u64, wrote: bool) -> bool {
    wrote && now == before.wrapping_add(1)
}

async fn stopped(raised: &mut watch::Receiver<bool>) {
    let _ = raised.wait_for(|raised| *raised).await;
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
    use super::super::started;
    use super::*;

    #[test]
    fn a_commit_is_the_senders_own_only_when_its_write_succeeded() {
        assert!(own_commit(4, 5, true));
        assert!(!own_commit(4, 5, false));
        assert!(!own_commit(4, 4, true));
        assert!(!own_commit(4, 6, true));
        assert!(own_commit(u64::MAX, 0, true));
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
