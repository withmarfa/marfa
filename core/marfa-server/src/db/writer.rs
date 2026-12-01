//! The one thread that writes, first come first served, each job in its own transaction.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use rusqlite::ffi;
use rusqlite::{Connection, ErrorCode, Transaction, TransactionBehavior};
use tokio::sync::{mpsc, oneshot, watch};

use super::Write;
use super::hold::Hold;
use crate::app::faults::{
    FAIL_AUDIT, FAIL_COMMIT, FAIL_COMMIT_ACK, FAIL_COMMIT_FULL, FAIL_COMMIT_LANDED, Faults,
};
use crate::app::refusal::{Code, Refusal, Result};

const QUEUE_DEPTH: usize = 1024;
/// A write always gets this long to reach an idle writer, so a budget of zero
/// refuses only what meets a lock.
const QUEUE_FLOOR: Duration = Duration::from_millis(250);
const CHECKPOINT_WAIT: Duration = Duration::from_secs(1);
/// How long emptying the log waits for readers still on it, holding the writer meanwhile.
const LOG_EMPTY_WAIT: Duration = Duration::from_millis(250);

const QUEUED: u8 = 0;
const RUNNING: u8 = 1;
const ABANDONED: u8 = 2;

type Job = Box<dyn FnOnce(&mut Connection) + Send>;

/// Whether the writer's connection is set to leave its next commit unsynced.
#[derive(Default)]
struct Unsynced(AtomicBool);

impl Unsynced {
    /// Set before every transaction, so a synced write never inherits an unsynced one's setting.
    fn set(&self, conn: &Connection, write: Write) -> rusqlite::Result<()> {
        let unsynced = !write.sync;
        if self.0.load(Ordering::Relaxed) != unsynced {
            let level = if unsynced { "NORMAL" } else { "FULL" };
            conn.pragma_update(None, "synchronous", level)?;
            self.0.store(unsynced, Ordering::Relaxed);
        }
        Ok(())
    }
}

/// Runs on the writer's thread after each job, with the connection between jobs.
pub type Watcher = Box<dyn FnMut(&Connection) + Send>;

enum Message {
    Run(Job),
    Watch(Watcher),
    Stop(oneshot::Sender<()>),
}

/// A write queued behind a long job keeps waiting while it hears from it.
#[derive(Clone)]
pub struct Pulse {
    origin: Instant,
    beat: Arc<AtomicU64>,
    #[cfg(feature = "test-hooks")]
    held: Arc<std::sync::atomic::AtomicUsize>,
}

/// While it lives, the pulse reads as current whatever the holder's thread is doing.
#[cfg(feature = "test-hooks")]
#[must_use]
pub struct Holding(Pulse);

#[cfg(feature = "test-hooks")]
impl Drop for Holding {
    fn drop(&mut self) {
        self.0.tick();
        self.0.held.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Pulse {
    fn new() -> Pulse {
        Pulse {
            origin: Instant::now(),
            beat: Arc::default(),
            #[cfg(feature = "test-hooks")]
            held: Arc::default(),
        }
    }

    /// Marks the pulse current until the guard is dropped, which beats once more.
    #[cfg(feature = "test-hooks")]
    pub fn hold(&self) -> Holding {
        self.held.fetch_add(1, Ordering::SeqCst);
        Holding(self.clone())
    }

    pub fn tick(&self) {
        let beat = self.origin.elapsed().as_millis();
        self.beat
            .store(u64::try_from(beat).unwrap_or(u64::MAX), Ordering::Relaxed);
    }

    fn last(&self) -> Instant {
        #[cfg(feature = "test-hooks")]
        if self.held.load(Ordering::SeqCst) > 0 {
            return Instant::now();
        }
        self.origin + Duration::from_millis(self.beat.load(Ordering::Relaxed))
    }
}

/// Why a submitted job did not answer with its own result.
pub enum Turned {
    /// A hold refused it before it was queued.
    Held(Refusal),
    Failed(Refusal),
}

impl From<Refusal> for Turned {
    fn from(refusal: Refusal) -> Turned {
        Turned::Failed(refusal)
    }
}

pub struct Writer {
    unsynced: Arc<Unsynced>,
    queue: mpsc::Sender<Message>,
    faults: Arc<Faults>,
    pulse: Pulse,
    commits: watch::Sender<u64>,
}

fn contention() -> Refusal {
    Refusal::new(Code::WriteContention, "The database is busy; try again.")
}

fn sqlite_failure(code: std::ffi::c_int) -> rusqlite::Error {
    rusqlite::Error::SqliteFailure(ffi::Error::new(code), None)
}

/// A commit that failed may have landed, so a refusal for a full volume
/// cannot promise that nothing was kept.
fn commit_refused(error: rusqlite::Error) -> Refusal {
    let full = error.sqlite_error_code() == Some(ErrorCode::DiskFull);
    let refusal = Refusal {
        commit_failed: true,
        ..Refusal::from(error)
    };
    if full {
        Refusal {
            message: "The volume the instance writes to ran out of room while this change was \
                      being saved, so it may or may not have been saved. Once there is room, \
                      read what you changed before you send it again."
                .into(),
            ..refusal
        }
        .with_detail("write_outcome", "unknown")
    } else {
        refusal
    }
}

/// Where one write's commit is counted.
struct Count {
    all: watch::Sender<u64>,
    /// Raised where the submitter asks whether its own write was counted.
    own: Option<Arc<AtomicBool>>,
}

/// A failed commit may have landed, so readers must check the log.
fn settle(committed: rusqlite::Result<()>, count: &Count) -> Result<()> {
    if let Some(own) = &count.own {
        own.store(true, Ordering::SeqCst);
    }
    count.all.send_modify(|all| *all += 1);
    committed.map_err(commit_refused)
}

fn finish<T>(
    tx: Transaction<'_>,
    value: T,
    write: Write,
    faults: &Faults,
    count: &Count,
) -> Result<T> {
    let action = write.action;
    if action.is_some() {
        if faults.fail(FAIL_AUDIT, action) {
            return Err(sqlite_failure(ffi::SQLITE_IOERR).into());
        }
        if faults.fail(FAIL_COMMIT, action) {
            return Err(commit_refused(sqlite_failure(ffi::SQLITE_IOERR)));
        }
        if faults.fail(FAIL_COMMIT_FULL, action) {
            return Err(commit_refused(sqlite_failure(ffi::SQLITE_FULL)));
        }
    }
    settle(tx.commit(), count)?;
    if action.is_some() && faults.fail(FAIL_COMMIT_ACK, action) {
        tracing::error!(sqlite_code = "SQLITE_IOERR", "Database operation failed");
    }
    if action.is_some() && faults.fail(FAIL_COMMIT_LANDED, action) {
        return Err(commit_refused(sqlite_failure(ffi::SQLITE_IOERR)));
    }
    Ok(value)
}

fn run_transaction<T>(
    conn: &mut Connection,
    write: Write,
    deadline: Instant,
    faults: &Faults,
    count: &Count,
    unsynced: &Unsynced,
    job: impl FnOnce(&Transaction<'_>) -> Result<T>,
) -> Result<T> {
    conn.busy_timeout(deadline.saturating_duration_since(Instant::now()))?;
    unsynced.set(conn, write)?;
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    match catch_unwind(AssertUnwindSafe(|| job(&tx))) {
        Ok(Ok(value)) => finish(tx, value, write, faults, count),
        Ok(Err(refusal)) => Err(refusal),
        Err(_) => Err(Refusal::panicked("a write job panicked")),
    }
}

/// A transaction that survives its rollback would swallow the next job.
fn ensure_closed(conn: &Connection) {
    if !conn.is_autocommit() && conn.execute_batch("ROLLBACK").is_err() {
        tracing::error!("Database operation failed");
    }
}

fn checkpoint_and_close(conn: Connection) {
    let settled = conn
        .busy_timeout(CHECKPOINT_WAIT)
        .and_then(|()| conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)"));
    if let Err(error) = settled {
        tracing::warn!(error = %error, "The database log was not moved into its file");
    }
    if let Err((_, error)) = conn.close() {
        tracing::error!(error = %error, "The database did not close cleanly");
    }
}

fn run_thread(mut conn: Connection, mut queue: mpsc::Receiver<Message>) {
    let mut watcher: Option<Watcher> = None;
    while let Some(message) = queue.blocking_recv() {
        match message {
            Message::Run(job) => {
                job(&mut conn);
                ensure_closed(&conn);
                if let Some(watch) = watcher.as_mut() {
                    watch(&conn);
                }
            }
            Message::Watch(mut watch) => {
                watch(&conn);
                watcher = Some(watch);
            }
            Message::Stop(done) => {
                checkpoint_and_close(conn);
                let _ = done.send(());
                return;
            }
        }
    }
    checkpoint_and_close(conn);
}

impl Writer {
    pub fn start(conn: Connection, faults: Arc<Faults>) -> std::io::Result<Writer> {
        let (commits, _) = watch::channel(0);
        let (queue, receiver) = mpsc::channel(QUEUE_DEPTH);
        std::thread::Builder::new()
            .name("marfa-writer".into())
            .spawn(move || run_thread(conn, receiver))?;
        Ok(Writer {
            unsynced: Arc::default(),
            queue,
            faults,
            pulse: Pulse::new(),
            commits,
        })
    }

    /// Mark the watch seen before reading to avoid missing a concurrent commit.
    pub fn commits(&self) -> watch::Receiver<u64> {
        self.commits.subscribe()
    }

    pub fn pulse(&self) -> Pulse {
        self.pulse.clone()
    }

    /// Replaces the watcher, which then runs once at once and after every job.
    pub async fn watch(&self, watcher: Watcher) {
        if self.queue.send(Message::Watch(watcher)).await.is_err() {
            tracing::error!("The writer has stopped");
        }
    }

    /// A job withdrawn after `budget` never ran; a started job always finishes. With a `cap`,
    /// the wait to start is that long at most, however long the running job beats the pulse.
    pub async fn submit<T, F>(
        &self,
        write: Write,
        budget: Duration,
        cap: Option<Duration>,
        hold: Option<&Hold>,
        counted: Option<Arc<AtomicBool>>,
        job: F,
    ) -> std::result::Result<T, Turned>
    where
        T: Send + 'static,
        F: FnOnce(&Transaction<'_>) -> Result<T> + Send + 'static,
    {
        let started = Instant::now();
        let deadline = started + budget;
        let mut wait = started + cap.unwrap_or_else(|| budget.max(QUEUE_FLOOR));
        let ticket = Arc::new(AtomicU8::new(QUEUED));
        let (answer, mut answered) = oneshot::channel();
        let faults = self.faults.clone();
        let count = Count {
            all: self.commits.clone(),
            own: counted,
        };
        let unsynced = self.unsynced.clone();
        let claim = ticket.clone();
        let reserve = self.queue.reserve();
        tokio::pin!(reserve);
        let slot = loop {
            match tokio::time::timeout_at(wait.into(), &mut reserve).await {
                Ok(Ok(slot)) => break slot,
                Ok(Err(_)) => return Err(Refusal::internal("the writer has stopped").into()),
                Err(_) => match self.waiting_on(budget, cap) {
                    Some(later) => wait = later,
                    None => return Err(contention().into()),
                },
            }
        };
        let enqueue = move || {
            let queued = faults.queue_write(write.action);
            let run: Job = Box::new(move |conn| {
                queued.started();
                if claim
                    .compare_exchange(QUEUED, RUNNING, Ordering::SeqCst, Ordering::SeqCst)
                    .is_ok()
                {
                    let _ = answer.send(run_transaction(
                        conn, write, deadline, &faults, &count, &unsynced, job,
                    ));
                }
            });
            slot.send(Message::Run(run));
        };
        match hold {
            Some(hold) => hold.admit(enqueue).map_err(Turned::Held)?,
            None => enqueue(),
        }
        let lost = |_| Refusal::internal("the writer has stopped");
        loop {
            match tokio::time::timeout_at(wait.into(), &mut answered).await {
                Ok(result) => return Ok(result.map_err(lost)??),
                Err(_) => {
                    if let Some(later) = self.waiting_on(budget, cap) {
                        wait = later;
                        continue;
                    }
                    let withdrawn = ticket
                        .compare_exchange(QUEUED, ABANDONED, Ordering::SeqCst, Ordering::SeqCst)
                        .is_ok();
                    return if withdrawn {
                        Err(contention().into())
                    } else {
                        Ok(answered.await.map_err(lost)??)
                    };
                }
            }
        }
    }

    fn waiting_on(&self, budget: Duration, cap: Option<Duration>) -> Option<Instant> {
        if cap.is_some() {
            return None;
        }
        let until = self.pulse.last() + budget.max(QUEUE_FLOOR);
        (until > Instant::now()).then_some(until)
    }

    /// Moves the log into the database file and truncates it, in the writer's turn. A reader
    /// still on the log leaves it as it is, for the next time.
    pub async fn empty_log(&self) {
        let (done, emptied) = oneshot::channel();
        let job: Job = Box::new(move |conn| {
            let checked = conn.busy_timeout(LOG_EMPTY_WAIT).and_then(|()| {
                conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
                    row.get::<_, i64>(0)
                })
            });
            let _ = done.send(checked);
        });
        if self.queue.send(Message::Run(job)).await.is_err() {
            return;
        }
        match emptied.await {
            Ok(Ok(0)) | Err(_) => {}
            Ok(Ok(_)) => tracing::debug!("The database log was left for a reader still on it"),
            Ok(Err(error)) => {
                tracing::warn!(error = %error, "The database log was not moved into its file");
            }
        }
    }

    pub async fn stop(&self) {
        let (done, stopped) = oneshot::channel();
        if self.queue.send(Message::Stop(done)).await.is_ok() {
            let _ = stopped.await;
        }
    }
}
