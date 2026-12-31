mod hold;
pub mod migrate;
mod open;
#[cfg(test)]
mod pinned;
mod progress;
pub mod rank;
mod reader;
mod schema;
#[cfg(test)]
mod shared_names;
#[cfg(test)]
pub(crate) mod tests;
pub mod volume;
mod writer;

use std::cell::RefCell;
use std::fs::File;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use rusqlite::Transaction;
use tokio::sync::watch;

pub use hold::{Holding, Permit};
#[cfg(test)]
pub use open::register_functions;
pub use open::{Inspection, Lock, Options, inspect};
pub use writer::{Pulse, Watcher};

use crate::app::clock::Clock;
use crate::app::faults::{
    FAIL_LOCK, Faults, HOLD_WRITE, REFUSE_READ, REFUSE_WRITE, REFUSE_WRITE_LOCK,
};
use crate::app::provenance;
use crate::app::refusal::{Code, Refusal, Result};
use crate::app::room;
use crate::failure::Failure;

pub fn io_refusal() -> Refusal {
    Refusal::from(rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_IOERR),
        None,
    ))
}

#[derive(Clone, Copy, Debug)]
pub struct Write {
    pub action: Option<&'static str>,
    pub for_caller: bool,
    /// Whether the commit reaches stable storage before it returns.
    pub sync: bool,
}

impl Write {
    pub const fn caller(action: &'static str) -> Write {
        Write {
            action: Some(action),
            for_caller: true,
            sync: true,
        }
    }

    pub const fn server(action: &'static str) -> Write {
        Write {
            action: Some(action),
            for_caller: false,
            sync: true,
        }
    }

    pub const fn own() -> Write {
        Write {
            action: None,
            for_caller: false,
            sync: true,
        }
    }

    /// Only for a commit that confirms nothing: the next synced commit syncs it too.
    pub const fn unsynced(self) -> Write {
        Write {
            sync: false,
            ..self
        }
    }
}

type Then = Box<dyn FnOnce(bool) + Send>;

// What is to happen once a write has ended, on the writer's thread and before the write is answered, so a request that goes away takes none of it along.
#[derive(Default)]
pub struct After(RefCell<Vec<Then>>);

impl After {
    // `then` is told whether the write committed. A commit that failed may have landed all the same. It must be quick: every other write waits for it.
    pub fn then(&self, then: impl FnOnce(bool) + Send + 'static) {
        self.0.borrow_mut().push(Box::new(then));
    }

    fn run(self, committed: bool) {
        for then in self.0.into_inner() {
            if catch_unwind(AssertUnwindSafe(|| then(committed))).is_err() {
                tracing::error!("What follows a write panicked");
            }
        }
    }
}

const BRIEF_WAIT: Duration = Duration::from_millis(100);

pub struct Db {
    readers: reader::Pool,
    writer: writer::Writer,
    faults: Arc<Faults>,
    held: Arc<hold::Hold>,
    budget: Duration,
    /// A statement has met pages SQLite cannot read; nothing clears it but a restart.
    damaged: AtomicBool,
    /// Keeps a second server off the file until `close`, or until the process ends.
    lock: Mutex<Option<File>>,
    clock: OnceLock<Arc<Clock>>,
}

impl Db {
    /// Blocks while it judges and updates the file, so it runs before the server takes requests.
    pub fn open(
        options: &Options,
        lock: Lock,
        faults: Arc<Faults>,
    ) -> std::result::Result<Db, Failure> {
        let opened = open::open(options, lock, &faults)?;
        let writer = writer::Writer::start(opened.writer, faults.clone())
            .map_err(|error| Failure::start(format!("The writer did not start: {error}")))?;
        Ok(Db {
            readers: reader::Pool::new(opened.readers),
            writer,
            faults,
            held: Arc::default(),
            budget: options.write_wait,
            damaged: AtomicBool::new(false),
            lock: Mutex::new(opened.lock),
            clock: OnceLock::new(),
        })
    }

    pub fn faults(&self) -> &Arc<Faults> {
        &self.faults
    }

    pub fn keep_clock(&self, clock: Arc<Clock>) {
        let _ = self.clock.set(clock);
    }

    pub fn hold_writes(&self, refusal: Refusal) -> Result<Holding> {
        self.held.arm(refusal)
    }

    pub fn writes_held(&self) -> Option<Refusal> {
        self.held.armed()
    }

    pub async fn writes_released(&self) {
        self.held.lifted().await;
    }

    pub async fn writes_refusing(&self) -> Refusal {
        self.held.refusing().await
    }

    pub fn damaged(&self) -> bool {
        self.damaged.load(Ordering::Relaxed)
    }

    fn answered(&self, refusal: Refusal, budget: Duration) -> Refusal {
        if refusal.is_damage() {
            self.damaged.store(true, Ordering::Relaxed);
        }
        if refusal.code == Code::WriteContention {
            refusal.with_detail("budget_ms", budget.as_millis() as u64)
        } else {
            refusal
        }
    }

    pub async fn read<T, F>(&self, job: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Transaction<'_>) -> Result<T> + Send + 'static,
    {
        if self.faults.refusing(REFUSE_READ) {
            return Err(io_refusal());
        }
        let body = room::carried();
        let job = move |tx: &Transaction<'_>| {
            let _body = body;
            job(tx)
        };
        self.readers
            .read(job)
            .await
            .map_err(|refusal| self.answered(refusal, self.budget))
    }

    pub async fn read_background<T, F>(&self, job: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Transaction<'_>) -> Result<T> + Send + 'static,
    {
        if self.faults.refusing(REFUSE_READ) {
            return Err(io_refusal());
        }
        self.readers
            .read_background(job)
            .await
            .map_err(|refusal| self.answered(refusal, self.budget))
    }

    pub async fn empty_log(&self) {
        self.writer.empty_log().await;
    }

    /// Commits on `Ok` and rolls back on `Err` or a panic.
    pub async fn write<T, F>(&self, write: Write, job: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Transaction<'_>) -> Result<T> + Send + 'static,
    {
        self.write_then(write, |tx, _| job(tx)).await
    }

    pub async fn write_then<T, F>(&self, write: Write, job: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Transaction<'_>, &After) -> Result<T> + Send + 'static,
    {
        self.write_within(self.budget, None, write, None, job).await
    }

    /// As `write`, answering too whether it moved [`Db::commits`], as a commit that fails also does.
    pub async fn write_counted<T, F>(&self, write: Write, job: F) -> (Result<T>, bool)
    where
        T: Send + 'static,
        F: FnOnce(&Transaction<'_>) -> Result<T> + Send + 'static,
    {
        let counted = Arc::new(AtomicBool::new(false));
        let answer = self
            .write_within(self.budget, None, write, Some(counted.clone()), |tx, _| {
                job(tx)
            })
            .await;
        (answer, counted.load(Ordering::SeqCst))
    }

    /// As `write`, for bookkeeping no request should wait on: a busy writer costs the write.
    pub async fn write_briefly<T, F>(&self, write: Write, job: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Transaction<'_>) -> Result<T> + Send + 'static,
    {
        let budget = self.budget.min(BRIEF_WAIT);
        self.write_within(budget, Some(BRIEF_WAIT), write, None, |tx, _| job(tx))
            .await
    }

    async fn write_within<T, F>(
        &self,
        budget: Duration,
        cap: Option<Duration>,
        write: Write,
        counted: Option<Arc<AtomicBool>>,
        job: F,
    ) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Transaction<'_>, &After) -> Result<T> + Send + 'static,
    {
        // A hold must not interrupt background bookkeeping between its claim and completion.
        let held = (write.for_caller || provenance::in_request()).then_some(&*self.held);
        if let Some(refusal) = held.and_then(|hold| hold.refusal()) {
            return Err(refusal);
        }
        if write.action.is_some() {
            self.faults.hold(HOLD_WRITE, write.action).await;
        }
        if self.faults.refusing(REFUSE_WRITE) {
            return Err(io_refusal());
        }
        if !self.wait_out_lock(budget).await {
            return Err(self.answered(
                Refusal::new(Code::WriteContention, "The database is busy; try again."),
                budget,
            ));
        }
        if write.for_caller && self.faults.fail(FAIL_LOCK, None) {
            return Err(self.answered(
                Refusal::new(Code::WriteContention, "The database is busy; try again."),
                budget,
            ));
        }
        let clock = self.clock.get().cloned();
        let body = room::carried();
        let job = move |tx: &Transaction<'_>, after: &After| {
            // Named so that it outlasts what `job` owns.
            let _body = body;
            let before = tx.total_changes();
            let done = job(tx, after)?;
            // The trusted time is kept with what a write stamped: on its own it would cost a job that wrote nothing a flush.
            if let Some(clock) = &clock
                && tx.total_changes() != before
            {
                clock.keep(tx)?;
            }
            Ok(done)
        };
        self.writer
            .submit(write, budget, cap, held, counted, job)
            .await
            .map_err(|turned| match turned {
                writer::Turned::Held(refusal) => refusal,
                writer::Turned::Failed(refusal) => self.answered(refusal, budget),
            })
    }

    async fn wait_out_lock(&self, budget: Duration) -> bool {
        if !self.faults.refusing(REFUSE_WRITE_LOCK) {
            return true;
        }
        let deadline = tokio::time::Instant::now() + budget;
        loop {
            if !self.faults.is_refusing(REFUSE_WRITE_LOCK) {
                return true;
            }
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    #[cfg(feature = "test-hooks")]
    pub async fn connection_settings(&self) -> Result<serde_json::Value> {
        const NAMES: [&str; 5] = [
            "journal_mode",
            "synchronous",
            "fullfsync",
            "checkpoint_fullfsync",
            "foreign_keys",
        ];
        fn look(conn: &rusqlite::Connection) -> serde_json::Value {
            let found: serde_json::Map<String, serde_json::Value> = NAMES
                .iter()
                .map(|name| {
                    let value = conn
                        .pragma_query_value(None, name, |row| {
                            row.get::<_, rusqlite::types::Value>(0)
                        })
                        .ok()
                        .map_or(serde_json::Value::Null, |value| match value {
                            rusqlite::types::Value::Integer(number) => number.into(),
                            rusqlite::types::Value::Text(text) => text.into(),
                            _ => serde_json::Value::Null,
                        });
                    (name.to_string(), value)
                })
                .collect();
            found.into()
        }
        let writer = self.write(Write::own(), |tx| Ok(look(tx))).await?;
        let readers = self.readers.each(look).await?;
        Ok(serde_json::json!({ "writer": writer, "readers": readers }))
    }

    #[cfg(test)]
    pub async fn each_reader<T>(
        &self,
        look: impl Fn(&rusqlite::Connection) -> T,
    ) -> Result<Vec<T>> {
        self.readers.each(look).await
    }

    /// Runs `watcher` on the writer's thread, with the connection, once now and after every write
    /// job, whether or not it committed. It must be quick and must not panic.
    pub async fn watch_writes(&self, watcher: Watcher) {
        self.writer.watch(watcher).await;
    }

    pub fn commits(&self) -> watch::Receiver<u64> {
        self.writer.commits()
    }

    /// Beaten by a job that writes longer than the write wait, so writes queued behind it wait.
    pub fn pulse(&self) -> Pulse {
        self.writer.pulse()
    }

    pub async fn close(&self) {
        self.readers.close().await;
        self.writer.stop().await;
        self.lock
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }
}
