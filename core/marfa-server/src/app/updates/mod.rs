mod apply;
mod check;
mod feed;
mod install;
mod origin;
mod pending;
mod release;
#[cfg(test)]
mod tests;

use std::future::Future;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rusqlite::Transaction;
use serde_json::{Value, json};
use tokio::sync::{Notify, watch};

pub use check::{JOB as CHECK_JOB, enabled as checking, job as check};

use super::access::{Caller, Permission};
use super::faults::HOLD_UPDATE_START;
use super::refusal::{Code, Refusal, Result};
use super::{App, audit, health, provenance};
use crate::db::{self, Write, migrate::MIGRATIONS};
use crate::failure::Failure;
use crate::settings::DatabasePath;
use feed::Feed;
use install::Install;
use pending::{Folder, Settled};
use release::{Latest, Version};

/// The exit status that asks a service manager to start the server again.
pub const RESTART_STATUS: u8 = 75;

const SETTLE_AFTER: Duration = Duration::from_secs(20);
const SETTLE_LOOKS_AGAIN: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum State {
    #[default]
    Idle,
    Fetching {
        version: String,
        stage: &'static str,
    },
    Restarting {
        version: String,
    },
}

#[derive(Clone, Debug, Default)]
struct Standing {
    state: State,
    // Set with the state's lock held, so a stop comes before a swap begins or after it.
    stopping: bool,
    settling: bool,
}

impl Standing {
    fn begin(&mut self, version: &str) -> bool {
        if self.state != State::Idle {
            return false;
        }
        self.state = State::Fetching {
            version: version.to_string(),
            stage: apply::FETCHING,
        };
        true
    }

    fn reach(&mut self, to: &'static str) -> bool {
        if self.stopping {
            return false;
        }
        if let State::Fetching { stage, .. } = &mut self.state {
            *stage = to;
        }
        true
    }

    fn ends_unswapped(&self) -> bool {
        self.stopping
            && !matches!(self.state, State::Fetching { stage, .. } if stage == apply::SWAPPING)
    }
}

#[derive(Clone)]
pub struct Updates {
    standing: watch::Sender<Standing>,
    restart: Arc<Notify>,
    install: Install,
    record: Option<Folder>,
}

impl std::fmt::Debug for Updates {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.debug_struct("Updates").finish_non_exhaustive()
    }
}

impl Updates {
    pub fn new(database: &DatabasePath) -> Updates {
        Updates {
            standing: watch::Sender::default(),
            restart: Arc::default(),
            install: install::detect(),
            record: pending::record_of(database),
        }
    }

    fn state(&self) -> State {
        self.standing.borrow().state.clone()
    }

    fn set(&self, state: State) {
        self.standing.send_modify(|standing| standing.state = state);
    }

    fn begin(&self, version: &str) -> bool {
        self.standing
            .send_if_modified(|standing| standing.begin(version))
    }

    /// Undoes this call's `begin`. Starts run one at a time, so a state still `Fetching` is this
    /// call's; one that has moved on, such as to `Restarting`, is left as it is.
    fn undo_begin(&self) {
        self.standing.send_modify(|standing| {
            if matches!(standing.state, State::Fetching { .. }) {
                standing.state = State::Idle;
            }
        });
    }

    fn reach(&self, stage: &'static str, version: &str) -> std::result::Result<(), String> {
        self.standing
            .send_if_modified(|standing| standing.reach(stage))
            .then_some(())
            .ok_or_else(|| stopped_before(version))
    }

    pub fn stop(&self) {
        self.standing
            .send_modify(|standing| standing.stopping = true);
    }

    pub async fn settle(&self, budget: Duration) {
        let mut standing = self.standing.subscribe();
        let ended = standing.wait_for(|standing| {
            !standing.settling && !matches!(standing.state, State::Fetching { .. })
        });
        if tokio::time::timeout(budget, ended).await.is_err() {
            tracing::warn!("An update was still swapping its programs when the stop's wait ended");
        }
    }

    async fn apply(&self, feed: Feed, job: apply::Job, now: impl Fn() -> String) {
        let job = Arc::new(job);
        let (updates, work) = (self.clone(), job.clone());
        let applying = tokio::task::spawn_blocking(move || {
            apply::run(&feed, &work, &|stage| updates.reach(stage, &work.version))
        });
        let mut standing = self.standing.subscribe();
        let done = tokio::select! {
            biased;
            done = applying => done
                .unwrap_or_else(|_| Err("The update stopped without an answer.".to_string().into())),
            _ = standing.wait_for(Standing::ends_unswapped) => {
                Err(stopped_before(&job.version).into())
            }
        };
        let version = job.version.clone();
        let Err(stopped) = done else {
            tracing::info!("Release {version} is in place, and the server ends to start it");
            self.set(State::Restarting { version });
            self.restart.notify_one();
            return;
        };
        tracing::warn!(
            "The update to release {version} did not go ahead: {}",
            stopped.reason
        );
        let at = now();
        let _ = tokio::task::spawn_blocking(move || {
            stopped.keep(&job.record, &at, &job.version, &job.attempt);
        })
        .await;
        self.set(State::Idle);
    }

    fn begin_settling(&self) -> bool {
        self.standing.send_if_modified(|standing| {
            standing.settling = !standing.stopping;
            standing.settling
        })
    }

    fn after_settle(&self, settled: Settled) {
        self.standing
            .send_modify(|standing| standing.settling = false);
        if let Settled::PutBack(old) = settled {
            tracing::warn!(
                "The new release's programs were not all in place, and the server ends to start the old ones"
            );
            self.set(State::Restarting { version: old });
            self.restart.notify_one();
        }
    }

    pub async fn restart_wanted(&self) {
        self.restart.notified().await;
    }
}

/// Where this start marks an upgrade of the database: only a server that `marfa server run`
/// started for an update to `release`, this one, that has not settled. It blocks.
pub fn upgrade_marks(database: &DatabasePath, release: &str) -> Option<Folder> {
    if !matches!(install::detect(), Install::Service { .. }) {
        return None;
    }
    let record = pending::record_of(database)?;
    match record.pending() {
        Ok(Some(pending)) if pending.to == release => Some(record),
        _ => None,
    }
}

pub fn inspect(file: &Path) -> std::result::Result<String, Failure> {
    let looked = db::inspect(file, MIGRATIONS)?;
    let standing = match looked.standing {
        db::migrate::Standing::Current => "current",
        db::migrate::Standing::Unfinished => "new",
        db::migrate::Standing::Behind(_) => "behind",
    };
    Ok(json!({ "schema": looked.schema, "standing": standing }).to_string())
}

fn reports(program: &Path) -> Option<String> {
    apply::ask(program, &["--version".as_ref()])
        .ok()
        .filter(|ran| ran.status.success())
        .map(|ran| ran.stdout.trim().to_string())
}

/// Only a server `marfa server run` started settles: one started another way could move the programs while that command supervises them.
pub fn settle_when_up(app: &Arc<App>) {
    let Some(record) = app.updates.record.clone() else {
        return;
    };
    if !matches!(app.updates.install, Install::Service { .. }) {
        return;
    }
    let database = app.settings.start.database.file();
    let app = app.clone();
    tokio::spawn(async move {
        let unsettled = {
            let record = record.clone();
            tokio::task::spawn_blocking(move || record.pending())
                .await
                .is_ok_and(|read| !matches!(read, Ok(None)))
        };
        if !unsettled {
            return;
        }
        let mut stopping = app.stopping();
        let running = app.release().to_string();
        let mut wait = SETTLE_AFTER;
        loop {
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                _ = stopping.wait_for(|stopping| *stopping) => return,
            }
            if health::check(&app).await.overall() != health::Status::Down {
                break;
            }
            wait = SETTLE_LOOKS_AGAIN;
        }
        if !app.updates.begin_settling() {
            return;
        }
        let at = app.clock.stamp();
        let settled = tokio::task::spawn_blocking(move || {
            // The old server gets this server's own environment, as `marfa server run` gave it.
            let cannot = |pending: &pending::Pending| match database.as_deref() {
                Some(file) => pending::cannot_put_back(pending, file, &[]),
                None => Some("this server has no database file".to_string()),
            };
            pending::settle(
                &record,
                database.as_deref(),
                &running,
                &at,
                &cannot,
                &reports,
            )
        })
        .await;
        app.updates
            .after_settle(settled.unwrap_or(Settled::Nothing));
    });
}

fn latest_newer(latest: Option<Latest>, running: Version) -> Option<Latest> {
    latest.filter(|latest| latest.version().is_some_and(|found| found > running))
}

fn named(app: &App) -> Result<Version> {
    Version::parse(app.release())
        .ok_or_else(|| Refusal::internal("the release the server runs does not read"))
}

fn judged(app: &App) -> Result<Version> {
    Ok(named(app)?.max(Version::running()))
}

fn progress_of(state: State) -> Value {
    match state {
        State::Idle => json!({ "state": "idle", "release": null }),
        State::Fetching { version, stage } => json!({ "state": stage, "release": version }),
        State::Restarting { version } => json!({ "state": "restarting", "release": version }),
    }
}

pub async fn status(app: &App) -> Result<Value> {
    let enabled = check::enabled(app);
    let (kept, next_check_at) = if enabled {
        check::kept_and_next(app).await?
    } else {
        Default::default()
    };
    let newer = latest_newer(kept.latest(), judged(app)?);
    let (method, step) = match &newer {
        Some(newer) => {
            let capable = matches!(app.updates.install, Install::Service { .. })
                && newer.archive.is_some()
                && newer.checksums.is_some();
            if capable {
                ("server", None)
            } else {
                let how = match &app.updates.install {
                    Install::Container => &Install::Container,
                    _ => &Install::Other,
                };
                ("manual", install::step(how, &newer.version))
            }
        }
        None => (
            if matches!(app.updates.install, Install::Service { .. }) {
                "server"
            } else {
                "manual"
            },
            None,
        ),
    };
    let progress = progress_of(app.updates.state());
    let record = app.updates.record.clone();
    let (settling, last) = tokio::task::spawn_blocking(move || {
        fn read<T>(name: &str, read: std::io::Result<Option<T>>) -> Option<T> {
            read.unwrap_or_else(|error| {
                tracing::warn!("The update's {name} could not be read: {error}");
                None
            })
        }
        record.map_or((None, None), |record| {
            (
                read("record", record.pending()),
                read("outcome", record.last()),
            )
        })
    })
    .await
    .map_err(|_| Refusal::internal("the update's record did not read"))?;
    let ended = |pending: &pending::Pending| last.as_ref().is_some_and(|last| last.ends(pending));
    let progress = match settling {
        Some(pending) if progress["state"] == "idle" && !ended(&pending) => {
            json!({ "state": "settling", "release": pending.to })
        }
        _ => progress,
    };
    Ok(json!({
        "release": named(app)?.to_string(),
        "check_enabled": enabled,
        "checked_at": kept.checked_at,
        "check_error": kept.error.as_deref().map(|reason| json!({
            "at": kept.failed_at,
            "message": check::message(reason, next_check_at.as_deref()),
        })),
        "next_check_at": next_check_at,
        "latest": kept.latest().map(|latest| json!({
            "release": latest.version,
            "published_at": latest.published_at,
        })),
        "available": newer.is_some(),
        "method": method,
        "step": step,
        "progress": progress,
        "last": last.map(|last| json!({
            "outcome": last.outcome,
            "release": last.release,
            "finished_at": last.finished_at,
            "reason": last.reason,
        })),
    }))
}

pub const UPDATE_STARTED: &str = "instance.update.started";

pub enum Started<T> {
    Running(Value),
    Stopped(T),
}

pub async fn start(app: &Arc<App>, caller: &Caller) -> Result<Value> {
    match start_if(app, caller, |_, _| Ok(None::<()>)).await? {
        Started::Running(status) => Ok(status),
        Started::Stopped(()) => Err(Refusal::internal("an open gate stopped the update")),
    }
}

/// Decided as the writer admits it, so no change to the caller's access commits between the decision and the start.
pub async fn start_if<T, G>(app: &Arc<App>, caller: &Caller, gate: G) -> Result<Started<T>>
where
    T: Send + 'static,
    G: FnOnce(&Transaction<'_>, &str) -> Result<Option<T>> + Send + 'static,
{
    app.faults.hold(HOLD_UPDATE_START, None).await;
    let (deciding, caller, origin) = (app.clone(), caller.clone(), provenance::current());
    let decided = begin_on_writer(
        app.clone(),
        |app: &App| &app.db,
        |app: &App| app.updates.undo_begin(),
        move |tx, begun: &Begun| {
            let at = deciding.clock.stamp();
            let caller = caller.current(tx, &at)?;
            caller.require(Permission::InstanceMaintain)?;
            let kept = if check::enabled(&deciding) {
                check::kept_in(tx)?
            } else {
                check::Kept::default()
            };
            let latest = newest(&deciding, kept)?;
            if let Some(stopped) = gate(tx, &latest.version)? {
                return Ok(Err(stopped));
            }
            let job = decide(&deciding, latest)?;
            // An update under way is joined: its own swap keeps a record before it ends.
            let began = begin_over(&deciding.updates, &job.version, || {
                pending::unmark(&job.record);
                refuse_over(pending::kept(
                    &job.record,
                    &job.programs,
                    &named(&deciding)?.to_string(),
                ))
            })?;
            if !began {
                return Ok(Ok(None));
            }
            begun.mark();
            audit::record_from(
                tx,
                &at,
                Some(&caller),
                origin.client_ip.as_deref(),
                audit::Entry {
                    action: UPDATE_STARTED,
                    resource_type: "instance",
                    resource_id: None,
                    details: origin.mark(Some(json!({ "from": job.from, "to": job.version }))),
                },
            )?;
            Ok(Ok(Some(run(deciding.clone(), job))))
        },
    )
    .await?;
    match decided {
        Ok(()) => Ok(Started::Running(status(app).await?)),
        Err(stopped) => Ok(Started::Stopped(stopped)),
    }
}

fn begin_over(
    updates: &Updates,
    version: &str,
    refuse: impl FnOnce() -> Result<()>,
) -> Result<bool> {
    if !updates.begin(version) {
        return Ok(false);
    }
    refuse().inspect_err(|_| updates.undo_begin())?;
    Ok(true)
}

/// If the write fails after marking this, the update must return to idle.
struct Begun(Arc<AtomicBool>);

impl Begun {
    fn mark(&self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// Runs on the writer from a task of its own, and starts what it begins once the write has committed.
async fn begin_on_writer<O, W, T>(
    owner: Arc<O>,
    db: fn(&O) -> &db::Db,
    undo_begin: fn(&O),
    decide: impl FnOnce(&Transaction<'_>, &Begun) -> Result<std::result::Result<Option<W>, T>>
    + Send
    + 'static,
) -> Result<std::result::Result<(), T>>
where
    O: Send + Sync + 'static,
    W: Future<Output = ()> + Send + 'static,
    T: Send + 'static,
{
    let begun = Arc::new(AtomicBool::new(false));
    let marked = Begun(begun.clone());
    let task = tokio::spawn(provenance::carried(async move {
        let decided = db(&owner)
            .write(Write::caller(UPDATE_STARTED), move |tx| decide(tx, &marked))
            .await;
        match decided {
            Ok(Ok(Some(work))) => {
                tokio::spawn(work);
                Ok(Ok(()))
            }
            Ok(Ok(None)) => Ok(Ok(())),
            Ok(Err(stopped)) => Ok(Err(stopped)),
            Err(failed) => {
                if begun.load(Ordering::SeqCst) {
                    undo_begin(&owner);
                }
                Err(failed)
            }
        }
    }));
    task.await
        .map_err(|_| Refusal::internal("the update's start stopped without an answer"))?
}

fn newest(app: &App, kept: check::Kept) -> Result<Latest> {
    latest_newer(kept.latest(), judged(app)?).ok_or_else(|| {
        Refusal::new(
            Code::UpdateNotReady,
            "No release newer than the running one has been found.",
        )
    })
}

pub fn running(app: &App) -> Result<String> {
    Ok(named(app)?.to_string())
}

pub async fn offer(app: &App) -> Result<String> {
    let kept = if check::enabled(app) {
        check::kept(app).await?
    } else {
        check::Kept::default()
    };
    let job = decide(app, newest(app, kept)?)?;
    if app.updates.state() == State::Idle {
        let (record, programs, running) = (job.record, job.programs, named(app)?.to_string());
        let kept = tokio::task::spawn_blocking(move || {
            pending::unmark(&record);
            pending::kept(&record, &programs, &running)
        })
        .await
        .map_err(|_| Refusal::internal("the update's record did not read"))?;
        refuse_over(kept)?;
    }
    Ok(job.version)
}

/// A start over a kept record would replace how its update ended, which says how to recover.
fn refuse_over(kept: Option<pending::Kept>) -> Result<()> {
    let Some(kept) = kept else {
        return Ok(());
    };
    let refusal = Refusal::new(Code::UpdateUnavailable, kept.words());
    let refusal = refusal.with_detail("step", kept.step);
    Err(match kept.release {
        Some(release) => refusal.with_detail("release", release),
        None => refusal,
    })
}

fn decide(app: &App, latest: Latest) -> Result<apply::Job> {
    let (Install::Service { programs, dir }, Some(archive), Some(checksums), Some(platform)) = (
        &app.updates.install,
        latest.archive.clone(),
        latest.checksums.clone(),
        release::platform(),
    ) else {
        let how = match &app.updates.install {
            Install::Container => Install::Container,
            _ => Install::Other,
        };
        let step = install::step(&how, &latest.version).unwrap_or_default();
        return Err(Refusal::new(
            Code::UpdateUnavailable,
            format!("This server cannot update itself. {step}"),
        )
        .with_detail("step", step));
    };
    let Some(file) = app.settings.start.database.file() else {
        return Err(Refusal::internal(
            "an installed service has no database file",
        ));
    };
    let Some(record) = app.updates.record.clone() else {
        return Err(Refusal::internal(
            "an installed service has no record folder",
        ));
    };
    Ok(apply::Job {
        from: Version::running().to_string(),
        archive_name: release::archive_name(&latest.version, platform),
        version: latest.version,
        archive,
        checksums,
        programs: programs.clone(),
        dir: dir.clone(),
        database: file,
        record,
        attempt: uuid::Uuid::now_v7().to_string(),
    })
}

async fn run(app: Arc<App>, job: apply::Job) {
    let feed = Feed::new(app.faults.clone());
    app.updates.apply(feed, job, || app.clock.stamp()).await;
}

fn stopped_before(version: &str) -> String {
    format!(
        "The server was stopped before release {version} was put in place, so nothing was changed. Start the update again."
    )
}
