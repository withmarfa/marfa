//! The jobs the server runs on itself. A run belongs to the server: it runs as `Caller::Server`
//! on a task of its own, so nothing about a request that asked for it can stop it.

mod cleanups;
mod heartbeat;
mod jobs;
mod schedule;
mod scheduler;

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{Notify, watch};
use tokio::time::Instant;

use super::access::{Caller, Permission};
use super::clock::{Clock, Confirmation, Stamp, Standing};
use super::refusal::{Code, Refusal, Result};
use super::{App, audit, config, enrichment, provenance, stored};
use crate::db::{Db, Write};
use crate::settings::registry::Setting;

pub use cleanups::{drain, report_kept};
use jobs::JOBS;

pub fn job_names() -> Vec<&'static str> {
    JOBS.iter()
        .filter(|job| matches!(job.interval, Interval::Fixed(_)))
        .map(|job| job.name)
        .collect()
}

#[cfg(test)]
pub fn every_job_name() -> Vec<&'static str> {
    JOBS.iter().map(|job| job.name).collect()
}

pub const HOUR_MS: i64 = 3_600_000;
pub const DAY_MS: i64 = 86_400_000;

const CUT_BEFORE_END: Duration = Duration::from_secs(1);
const ATTENTION_WAIT: Duration = Duration::from_secs(2);

type Body = fn(Arc<App>, Run) -> Pin<Box<dyn Future<Output = Result<Report>> + Send>>;

#[derive(Clone, Copy)]
enum Interval {
    Stored(Setting<u64>),
    Fixed(u64),
}

impl Interval {
    fn ms(self, name: &str, app: &App) -> u64 {
        match self {
            Interval::Stored(setting) => app.settings.live().get(setting).saturating_mul(1_000),
            Interval::Fixed(ms) => app.settings.start.tuning.interval_ms(name, ms),
        }
    }
}

pub struct Job {
    pub name: &'static str,
    interval: Interval,
    first_run_ms: u64,
    deadline: Duration,
    switch: Option<fn(&App) -> bool>,
    statements: bool,
    /// Whether a run deletes by age, so that a clock far ahead of the trusted time holds it.
    deletes: bool,
    wakes_on_files: bool,
    unclaimed: bool,
    keeps_result: bool,
    // Where it is set, the deadline bounds the time without progress, not the whole run.
    progress: Option<fn(&App) -> &Progress>,
    run: Body,
}

impl Job {
    const fn stored(
        name: &'static str,
        interval: Setting<u64>,
        first_run_ms: u64,
        deadline: Duration,
        run: Body,
    ) -> Job {
        Job::paced(
            name,
            Interval::Stored(interval),
            first_run_ms,
            deadline,
            run,
        )
    }

    const fn new(
        name: &'static str,
        interval_ms: u64,
        first_run_ms: u64,
        deadline: Duration,
        run: Body,
    ) -> Job {
        Job::paced(
            name,
            Interval::Fixed(interval_ms),
            first_run_ms,
            deadline,
            run,
        )
    }

    const fn paced(
        name: &'static str,
        interval: Interval,
        first_run_ms: u64,
        deadline: Duration,
        run: Body,
    ) -> Job {
        Job {
            name,
            interval,
            first_run_ms,
            deadline,
            switch: None,
            statements: true,
            deletes: false,
            wakes_on_files: false,
            unclaimed: false,
            keeps_result: false,
            progress: None,
            run,
        }
    }

    const fn switched_by(mut self, switch: fn(&App) -> bool) -> Job {
        self.switch = Some(switch);
        self
    }

    const fn keeping_result(mut self) -> Job {
        self.keeps_result = true;
        self
    }

    const fn going_on_with(mut self, progress: fn(&App) -> &Progress) -> Job {
        self.progress = Some(progress);
        self
    }

    const fn deleting(mut self) -> Job {
        self.deletes = true;
        self
    }

    const fn waking_on_files(mut self) -> Job {
        self.wakes_on_files = true;
        self
    }

    const fn run_unclaimed_when_writes_fail(mut self) -> Job {
        self.unclaimed = true;
        self
    }

    const fn without_statements(mut self) -> Job {
        self.statements = false;
        self
    }

    fn runs_here(&self, app: &App) -> bool {
        self.switch.is_none_or(|on| on(app))
    }
}

#[derive(Debug)]
pub struct Report {
    pub result: Value,
    pub again: bool,
    pub next_at: Option<Stamp>,
    pub failure: Option<String>,
}

impl Report {
    pub fn done(result: Value) -> Report {
        Report {
            result,
            again: false,
            next_at: None,
            failure: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Progress(Arc<Mutex<Instant>>);

impl Default for Progress {
    fn default() -> Progress {
        Progress(Arc::new(Mutex::new(Instant::now())))
    }
}

impl Progress {
    pub fn tick(&self) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Instant::now();
    }

    fn last(&self) -> Instant {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub struct Run {
    pub job: &'static str,
    pub interval_ms: i64,
    deadline: Duration,
    given_up: Arc<AtomicBool>,
    stopping: watch::Receiver<bool>,
    unfinished: Arc<AtomicBool>,
    kept_unread: Arc<AtomicI64>,
}

impl Run {
    pub fn kept_unread(&self, count: i64) {
        self.kept_unread.fetch_add(count, Ordering::Relaxed);
    }

    /// Asked between two batches. Answers false once the run should end with what it has done:
    /// the server is stopping, or the run has outlived its deadline.
    pub async fn go_on(&self) -> bool {
        tokio::task::yield_now().await;
        !self.given_up.load(Ordering::Acquire) && !*self.stopping.borrow()
    }

    pub fn stands_still(&self, progress: &Progress) -> bool {
        progress.last().elapsed() >= self.deadline
    }

    pub async fn stopped(&self) {
        let _ = self.stopping.clone().wait_for(|stopping| *stopping).await;
    }

    // Ends the run with no record of it, so the next start clears its claim and finds `next_run_at` as it was.
    pub fn leave_unfinished(&self) {
        self.unfinished.store(true, Ordering::Release);
    }
}

struct Active(watch::Sender<usize>);

impl Drop for Active {
    fn drop(&mut self) {
        self.0.send_modify(|running| *running -= 1);
    }
}

#[derive(Debug)]
pub struct Housekeeping {
    wake: Arc<Notify>,
    stopping: watch::Sender<bool>,
    cut: watch::Sender<bool>,
    running: watch::Sender<usize>,
    unclaimed: Arc<Unclaimed>,
}

#[derive(Debug, Default)]
struct Unclaimed(Mutex<HashMap<&'static str, UnclaimedState>>);

#[derive(Debug, Default)]
struct UnclaimedState {
    running: bool,
    next_ms: i64,
}

struct UnclaimedRun {
    held: Arc<Unclaimed>,
    name: &'static str,
}

impl Unclaimed {
    fn states(&self) -> MutexGuard<'_, HashMap<&'static str, UnclaimedState>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn begin(self: &Arc<Self>, name: &'static str, now_ms: i64) -> Option<UnclaimedRun> {
        let mut states = self.states();
        let state = states.entry(name).or_default();
        if state.running || now_ms < state.next_ms {
            return None;
        }
        state.running = true;
        Some(UnclaimedRun {
            held: self.clone(),
            name,
        })
    }
}

impl Unclaimed {
    fn not_before(&self, name: &'static str, next_ms: i64) {
        let mut states = self.states();
        let state = states.entry(name).or_default();
        state.next_ms = state.next_ms.max(next_ms);
    }
}

impl UnclaimedRun {
    fn next_not_before(&self, next_ms: i64) {
        if let Some(state) = self.held.states().get_mut(self.name) {
            state.next_ms = next_ms;
        }
    }
}

impl Drop for UnclaimedRun {
    fn drop(&mut self) {
        if let Some(state) = self.held.states().get_mut(self.name) {
            state.running = false;
        }
    }
}

impl Default for Housekeeping {
    fn default() -> Housekeeping {
        Housekeeping {
            wake: Arc::new(Notify::new()),
            stopping: watch::Sender::new(false),
            cut: watch::Sender::new(false),
            running: watch::Sender::new(0),
            unclaimed: Arc::default(),
        }
    }
}

impl Housekeeping {
    fn active(&self) -> Active {
        self.running.send_modify(|running| *running += 1);
        Active(self.running.clone())
    }

    pub fn stop(&self) {
        self.stopping.send_replace(true);
    }

    /// A run that has not ended by a moment before `budget` is left where it stands, so that a request
    /// waiting on it can answer inside the stop's wait. Its schedule is untouched, so one that was due runs again at the next start.
    pub async fn settle(&self, budget: Duration) {
        let mut running = self.running.subscribe();
        let patience = budget.saturating_sub(CUT_BEFORE_END);
        let idle = tokio::time::timeout(patience, running.wait_for(|count| *count == 0));
        if idle.await.is_err() {
            tracing::warn!("A housekeeping run outlived the stop's wait");
            self.cut.send_replace(true);
            let idle = running.wait_for(|count| *count == 0);
            let _ = tokio::time::timeout(CUT_BEFORE_END / 2, idle).await;
        }
    }
}

pub fn bring_forward(tx: &rusqlite::Transaction<'_>, name: &str, at: &str) -> Result<()> {
    schedule::bring_forward(tx, name, at)
}

pub fn bring_forward_idle(tx: &rusqlite::Transaction<'_>, name: &str, at: &str) -> Result<()> {
    schedule::bring_forward_idle(tx, name, at)
}

pub fn forget_failure(tx: &rusqlite::Transaction<'_>, name: &str) -> Result<()> {
    schedule::forget_failure(tx, name)
}

/// Looks again now for a change no write to the job table shows: a published setting.
pub fn wake(app: &App) {
    app.housekeeping.wake.notify_one();
}

pub fn is_job(name: &str) -> bool {
    JOBS.iter().any(|job| job.name == name)
}

pub fn runs_statements(name: &str) -> bool {
    JOBS.iter().any(|job| job.name == name && job.statements)
}

/// The instant a retention keeps records from, or `None`, keeping everything, while it is zero or clean-up holds.
/// Read from `tx`, since the live settings lag a change the writer has committed.
pub fn cutoff(
    tx: &rusqlite::Transaction<'_>,
    app: &App,
    retention: Setting<u64>,
    unit_ms: i64,
) -> Result<Option<String>> {
    let kept = stored::deciding(tx, &app.settings.seeds(), retention)?;
    if kept == 0 {
        return Ok(None);
    }
    Ok(ago(app, i64::try_from(kept).unwrap_or(i64::MAX), unit_ms))
}

pub fn ago(app: &App, amount: i64, unit_ms: i64) -> Option<String> {
    app.clock
        .judging()?
        .earlier_by(amount.saturating_mul(unit_ms))
        .map(Stamp::text)
}

/// It moves no `next_run_at` later.
pub async fn prepare(app: &Arc<App>) -> Result<()> {
    let wanted = scheduler::wanted(app);
    let clock = app.clock.clone();
    let cleared = app
        .db
        .write(Write::own(), move |tx| {
            let cleared = schedule::clear_unfinished(tx)?;
            enrichment::release(tx)?;
            let rows = schedule::rows(tx)?;
            let steps = schedule::plan(&rows, &wanted, clock.now_ms());
            schedule::apply(tx, &steps, None)?;
            Ok(cleared)
        })
        .await?;
    if cleared > 0 {
        tracing::warn!(
            cleared,
            "Housekeeping runs the last process left unfinished"
        );
    }
    Ok(())
}

pub fn start(app: &Arc<App>) {
    scheduler::start(app.clone());
}

fn listed(app: &App, job: &Job, row: &schedule::Row) -> Value {
    json!({
        "name": job.name,
        "interval_seconds": job.interval.ms(job.name, app).div_ceil(1000),
        "next_run_at": schedule::readable(&row.next_run_at).then_some(&row.next_run_at),
        "running_since": row.running_since,
        "last_started_at": row.last_started_at,
        "last_finished_at": row.last_finished_at,
        "last_outcome": row.last_outcome,
        "last_error": row.last_error,
        "last_result": row.last_result.as_deref().and_then(|text| {
            serde_json::from_str::<Value>(text).ok()
        }),
    })
}

pub async fn list(app: &App) -> Result<Vec<Value>> {
    let rows = app.db.read(schedule::rows).await?;
    Ok(JOBS
        .iter()
        .filter(|job| job.runs_here(app))
        .filter_map(|job| {
            let row = rows.iter().find(|row| row.name == job.name)?;
            Some(listed(app, job, row))
        })
        .collect())
}

#[derive(Debug)]
pub struct Ended {
    pub name: &'static str,
    pub started_at: String,
    pub finished_at: String,
    pub outcome: &'static str,
    pub result: Option<Value>,
    pub error: Option<String>,
    pub kept_unread: i64,
}

impl Ended {
    pub fn to_json(&self) -> Value {
        json!({
            "name": self.name,
            "started_at": self.started_at,
            "finished_at": self.finished_at,
            "outcome": self.outcome,
            "result": self.result,
            "error": self.error,
        })
    }
}

/// The claim and the run are one task, so a caller who goes away leaves neither half done.
/// `instance.maintain` is decided in the claim's write; once claimed, the run is the server's.
pub async fn run_now(app: &Arc<App>, caller: &Caller, name: &str) -> Result<Ended> {
    let job = JOBS
        .iter()
        .find(|job| job.name == name && job.runs_here(app))
        .ok_or_else(|| {
            Refusal::new(
                Code::HousekeepingJobNotFound,
                format!("This instance runs no housekeeping job named {name}"),
            )
        })?;
    let app = app.clone();
    let claiming = {
        let (app, caller) = (app.clone(), caller.clone());
        provenance::carried(async move {
            app.write(&caller, "housekeeping.claim", move |unit| {
                unit.caller.require(Permission::InstanceMaintain)?;
                let at = unit.at.clone();
                Ok(schedule::claim(unit.tx(), job.name, None, &at)?.then_some(at))
            })
            .await
        })
    };
    tokio::spawn(async move {
        let active = app.housekeeping.active();
        let claimed = claiming.await?;
        let started_at = claimed.ok_or_else(|| {
            Refusal::new(
                Code::HousekeepingJobRunning,
                format!("{} is in the middle of a run", job.name),
            )
        })?;
        scheduler::supervise(app, job, started_at, active).await
    })
    .await
    .map_err(|_| Refusal::internal("a housekeeping run's task ended early"))?
}

fn failed_in(app: &App, rows: Vec<schedule::Row>) -> Vec<schedule::Row> {
    rows.into_iter()
        .filter(|row| row.last_outcome.as_deref() == Some("failed"))
        .filter(|row| {
            JOBS.iter()
                .any(|job| job.name == row.name && job.runs_here(app))
        })
        .collect()
}

pub struct LastRun {
    pub failure: Option<String>,
    pub result: Option<Value>,
}

pub fn last_run(tx: &rusqlite::Transaction<'_>, name: &str) -> Result<Option<LastRun>> {
    Ok(schedule::rows(tx)?
        .into_iter()
        .find(|row| row.name == name && row.last_outcome.is_some())
        .map(|row| LastRun {
            failure: (row.last_outcome.as_deref() == Some("failed"))
                .then(|| row.last_error.unwrap_or_default()),
            result: row
                .last_result
                .and_then(|text| serde_json::from_str::<Value>(&text).ok()),
        }))
}

pub fn last_result(tx: &rusqlite::Transaction<'_>, name: &str) -> Result<Option<String>> {
    Ok(schedule::rows(tx)?
        .into_iter()
        .find(|row| row.name == name)
        .and_then(|row| row.last_result))
}

pub fn next_run_at(tx: &rusqlite::Transaction<'_>, name: &str) -> Result<Option<String>> {
    Ok(schedule::rows(tx)?
        .into_iter()
        .find(|row| row.name == name)
        .map(|row| row.next_run_at)
        .filter(|at| schedule::readable(at)))
}

pub async fn failed(app: &App) -> Result<Vec<(String, Option<String>)>> {
    let rows = app.db.read(schedule::rows).await?;
    Ok(failed_in(app, rows)
        .into_iter()
        .map(|row| (row.name, row.last_error))
        .collect())
}

pub async fn attention(app: &App) -> Value {
    let read = app
        .db
        .read(|tx| Ok((schedule::rows(tx)?, config::levers_unreadable(tx)?)));
    let (rows, levers_unreadable) = tokio::time::timeout(ATTENTION_WAIT, read)
        .await
        .ok()
        .and_then(std::result::Result::ok)
        .unzip();
    let failed = rows.map(|rows| {
        failed_in(app, rows)
            .into_iter()
            .map(|row| {
                json!({
                    "name": row.name,
                    "at": row.last_finished_at,
                    "error": row.last_error,
                })
            })
            .collect::<Vec<Value>>()
    });
    let mut unreadable = app.settings.live().unreadable().to_vec();
    if levers_unreadable == Some(true) {
        unreadable.push(config::ENFORCEMENT_ROW);
    }
    json!({
        "failed": failed,
        "unreadable_settings": unreadable,
        "held": held(app.clock.standing()),
    })
}

pub fn held(standing: Standing) -> Value {
    match standing {
        Standing::Ahead {
            trusted,
            wall,
            ends,
        } => json!({
            "reason": "clock_ahead",
            "clock_at": wall,
            "trusted_at": trusted,
            "ends_at": ends,
        }),
        Standing::Agrees | Standing::Behind { .. } => Value::Null,
    }
}

pub const CLOCK_CONFIRMED: &str = "instance.clock.confirmed";

pub enum ClockConfirmed<T> {
    Done(Stamp),
    Stopped(T),
}

pub fn held_jobs(app: &App) -> Vec<&'static str> {
    JOBS.iter()
        .filter(|job| job.deletes && job.runs_here(app))
        .map(|job| job.name)
        .collect()
}

pub async fn confirm_clock(app: &App, caller: &Caller) -> Result<Stamp> {
    match confirm_clock_if(app, caller, |_, _| Ok(None::<()>)).await? {
        ClockConfirmed::Done(at) => Ok(at),
        ClockConfirmed::Stopped(()) => Err(Refusal::internal("an open gate stopped the clock")),
    }
}

/// Confirms the clock unless `gate`, judged in the confirming write on the hold as it stands,
/// stops it; anything the gate writes commits with the confirmation.
pub async fn confirm_clock_if<T, G>(
    app: &App,
    caller: &Caller,
    gate: G,
) -> Result<ClockConfirmed<T>>
where
    T: Send + 'static,
    G: FnOnce(&rusqlite::Transaction<'_>, Option<(Standing, Stamp)>) -> Result<Option<T>>
        + Send
        + 'static,
{
    let origin = provenance::current();
    let confirmed = confirm_on(&app.db, &app.clock, caller.clone(), origin, gate).await?;
    if let ClockConfirmed::Done(at) = &confirmed {
        tracing::info!(at = %at, "The owner confirmed the server's clock");
    }
    Ok(confirmed)
}

/// A deleting job reads the guard inside its own write, so the confirmation reaches the guard only
/// once its write has committed.
async fn confirm_on<T, G>(
    db: &Db,
    clock: &Arc<Clock>,
    caller: Caller,
    origin: provenance::Origin,
    gate: G,
) -> Result<ClockConfirmed<T>>
where
    T: Send + 'static,
    G: FnOnce(&rusqlite::Transaction<'_>, Option<(Standing, Stamp)>) -> Result<Option<T>>
        + Send
        + 'static,
{
    let inside = clock.clone();
    let written = db
        .write_then(Write::caller(CLOCK_CONFIRMED), move |tx, after| {
            let at = inside.stamp();
            let caller = caller.current(tx, &at)?;
            caller.require(Permission::InstanceMaintain)?;
            let hold = inside.hold();
            if let Some(stopped) = gate(tx, hold)? {
                return Ok(Err(stopped));
            }
            let settling = inside.clone();
            let confirmation = confirming(tx, &inside)?;
            after.then(move |committed| {
                if committed {
                    settling.confirmed(confirmation);
                } else {
                    settling.unstage();
                }
            });
            audit::record_from(
                tx,
                &at,
                Some(&caller),
                origin.client_ip.as_deref(),
                audit::Entry {
                    action: CLOCK_CONFIRMED,
                    resource_type: "instance",
                    resource_id: None,
                    details: origin.mark(Some(json!({
                        "confirmed_at": confirmation.at(),
                        "held": hold.is_some(),
                    }))),
                },
            )?;
            Ok(Ok(confirmation))
        })
        .await?;
    Ok(match written {
        Ok(confirmation) => ClockConfirmed::Done(confirmation.at()),
        Err(stopped) => ClockConfirmed::Stopped(stopped),
    })
}

fn confirming(tx: &rusqlite::Transaction<'_>, clock: &Clock) -> Result<Confirmation> {
    let confirmation = clock.confirmation();
    for job in JOBS.iter().filter(|job| job.deletes) {
        schedule::bring_forward_held(tx, job.name, &confirmation.at().text())?;
    }
    clock.stage(confirmation);
    Ok(confirmation)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn open(_: &rusqlite::Transaction<'_>, _: Option<(Standing, Stamp)>) -> Result<Option<()>> {
        Ok(None)
    }
    use crate::db::Options;
    use crate::db::migrate::Migration;
    use crate::settings::DatabasePath;

    /// No `clock_trust` table, so every write fails as it commits.
    const NO_CLOCK_TABLE: &[Migration] = &[Migration {
        version: 1,
        sql: "CREATE TABLE housekeeping_jobs (name TEXT PRIMARY KEY, next_run_at TEXT, last_outcome TEXT) STRICT;",
        done: None,
        fill: None,
        vacuum: false,
    }];

    #[tokio::test]
    async fn a_confirmation_whose_write_fails_leaves_the_clock_as_it_was() {
        let options = Options {
            path: DatabasePath::Memory,
            write_wait: Duration::from_secs(5),
            readers: 1,
            migrations: NO_CLOCK_TABLE,
            reserve: 0,
            upgrade_marks: None,
            upgrade_report: Duration::from_secs(10),
            sealer: std::sync::Arc::new(crate::settings::sealed::Sealer::for_tests()),
        };
        let lock = crate::db::Lock::take(&options.path)
            .map_err(|failure| failure.message)
            .unwrap();
        let db = Db::open(&options, lock, Arc::default())
            .map_err(|failure| failure.message)
            .unwrap();
        let clock = Arc::new(Clock::new(0));
        clock.pause(true);
        let now = clock.instant().ms();
        clock.resume_from(Some(crate::app::clock::Kept {
            trusted_at: Stamp::from_ms(now - 180 * DAY_MS).unwrap(),
            held_ms: None,
        }));
        assert_eq!(
            clock.judging(),
            None,
            "the witness: a clock this far ahead holds"
        );
        db.keep_clock(clock.clone());

        assert!(
            confirm_on(&db, &clock, Caller::Server, Default::default(), open)
                .await
                .is_err()
        );
        assert_eq!(clock.judging(), None);
        assert!(matches!(clock.standing(), Standing::Ahead { .. }));
    }

    fn held() -> (Db, Arc<Clock>) {
        let options = Options {
            path: DatabasePath::Memory,
            write_wait: Duration::from_secs(5),
            readers: 1,
            migrations: crate::db::migrate::MIGRATIONS,
            reserve: 0,
            upgrade_marks: None,
            upgrade_report: Duration::from_secs(10),
            sealer: std::sync::Arc::new(crate::settings::sealed::Sealer::for_tests()),
        };
        let lock = crate::db::Lock::take(&options.path)
            .map_err(|failure| failure.message)
            .unwrap();
        let db = Db::open(&options, lock, Arc::default())
            .map_err(|failure| failure.message)
            .unwrap();
        let clock = Arc::new(Clock::new(0));
        clock.pause(true);
        clock.now_ms();
        clock.jump(180 * DAY_MS).unwrap();
        db.keep_clock(clock.clone());
        assert_eq!(clock.judging(), None, "the witness: the clock holds");
        (db, clock)
    }

    #[tokio::test]
    async fn a_confirmation_changes_nothing_a_clean_up_reads_until_its_write_commits() {
        let (db, clock) = held();
        let inside = clock.clone();
        let seen = db
            .write(Write::own(), move |tx| {
                confirming(tx, &inside)?;
                Ok(inside.judging())
            })
            .await
            .unwrap();
        assert_eq!(seen, None, "read inside the confirming write");

        let ClockConfirmed::Done(confirmed) =
            confirm_on(&db, &clock, Caller::Server, Default::default(), open)
                .await
                .unwrap()
        else {
            panic!("an open gate stopped the confirmation");
        };
        assert_eq!(clock.judging(), Some(confirmed));
        let kept = db.read(crate::app::clock::kept).await.unwrap().unwrap();
        assert_eq!(kept.trusted_at, confirmed);
    }

    #[tokio::test]
    async fn a_confirmation_whose_request_is_dropped_during_the_write_still_counts() {
        let (db, clock) = held();
        let db = Arc::new(db);
        let request = confirm_on(&db, &clock, Caller::Server, Default::default(), open);
        crate::db::tests::dropped_while_queued(&db, CLOCK_CONFIRMED, request).await;
        let kept = db.read(crate::app::clock::kept).await.unwrap().unwrap();
        assert_eq!(clock.judging(), Some(kept.trusted_at));
    }
}
