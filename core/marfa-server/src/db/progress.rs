use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use marfa_rules::server_log::{UpgradeStep, upgrading};
use marfa_rules::update_record::{Folder as UpdateRecord, Upgrade};
use rusqlite::Connection;

// SQLite counts them for each prepared statement, so a run of short ones is heard only while this
// is below what one of them takes.
const OPS_BETWEEN_CALLS: i32 = 10;

#[derive(Clone)]
struct Files {
    database: PathBuf,
    log: PathBuf,
    copy: PathBuf,
}

// A steady clock alone would report a step that hangs, so a line is logged only once SQLite has
// run or a file has been written since the last one.
#[derive(PartialEq, Eq)]
struct Seen {
    calls: u64,
    files: [Option<(u64, SystemTime)>; 3],
}

#[derive(Clone)]
struct Began {
    at: String,
    clock: Instant,
}

impl Began {
    #[allow(
        clippy::disallowed_methods,
        reason = "it names a start in the log, whose lines carry the host's time"
    )]
    fn now() -> Began {
        let ms = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |since| since.as_millis() as i64);
        Began {
            at: marfa_rules::time::written(ms),
            clock: Instant::now(),
        }
    }
}

pub struct Reporter {
    began: Began,
    every: Duration,
    calls: Arc<AtomicU64>,
    files: Files,
    marks: Option<UpdateRecord>,
    reported: Cell<bool>,
}

pub struct Reporting {
    ended: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Reporting {
    fn drop(&mut self) {
        drop(self.ended.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn written(path: &Path) -> Option<(u64, SystemTime)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

struct Step {
    step: UpgradeStep,
    bytes: Option<u64>,
    copy: Option<String>,
    began: Began,
    calls: Arc<AtomicU64>,
    files: Files,
    marks: Option<UpdateRecord>,
}

fn mark(marks: Option<&UpdateRecord>, upgrade: Upgrade) {
    if let Some(record) = marks
        && let Err(error) = record.mark_upgrade(upgrade)
    {
        tracing::warn!(error = %error, "The database upgrade could not be marked for marfa server run");
    }
}

impl Step {
    fn seen(&self) -> Seen {
        Seen {
            calls: self.calls.load(Ordering::Relaxed),
            files: [
                written(&self.files.database),
                written(&self.files.log),
                written(&self.files.copy),
            ],
        }
    }

    fn say(&self) {
        let writes = match self.step {
            UpgradeStep::Copy => &self.files.copy,
            UpgradeStep::Migrate | UpgradeStep::Vacuum => &self.files.log,
        };
        tracing::info!(
            { upgrading::RELEASE } = env!("CARGO_PKG_VERSION"),
            { upgrading::BEGAN } = self.began.at,
            { upgrading::ELAPSED } =
                u64::try_from(self.began.clock.elapsed().as_millis()).unwrap_or(u64::MAX),
            { upgrading::BYTES } = self.bytes,
            { upgrading::WRITTEN } = written(writes).map_or(0, |(bytes, _)| bytes),
            { upgrading::COPY } = self.copy,
            "{}",
            self.step.message()
        );
        mark(self.marks.as_ref(), Upgrade::Began);
    }

    fn report(&self, every: Duration, ended: &mpsc::Receiver<()>) {
        let mut last = self.seen();
        while ended.recv_timeout(every) == Err(RecvTimeoutError::Timeout) {
            let now = self.seen();
            if now != last {
                self.say();
                last = now;
            }
        }
    }
}

impl Reporter {
    pub fn new(
        conn: &mut Connection,
        database: &Path,
        log: PathBuf,
        copy: PathBuf,
        every: Duration,
        marks: Option<UpdateRecord>,
    ) -> rusqlite::Result<Reporter> {
        let calls = Arc::<AtomicU64>::default();
        let counted = calls.clone();
        conn.progress_handler(
            OPS_BETWEEN_CALLS,
            Some(move || {
                counted.fetch_add(1, Ordering::Relaxed);
                false
            }),
        )?;
        Ok(Reporter {
            began: Began::now(),
            every,
            calls,
            files: Files {
                database: database.to_path_buf(),
                log,
                copy,
            },
            marks,
            reported: Cell::new(false),
        })
    }

    // Marks the end of what was reported, if anything was.
    pub fn end(&self) {
        if self.reported.get() {
            mark(self.marks.as_ref(), Upgrade::Ended);
        }
    }

    // Reports `step` until what it returns is dropped.
    #[must_use]
    pub fn step(&self, step: UpgradeStep, bytes: Option<u64>, copy: Option<&Path>) -> Reporting {
        let step = Step {
            step,
            bytes,
            copy: copy.map(|copy| copy.to_string_lossy().into_owned()),
            began: self.began.clone(),
            calls: self.calls.clone(),
            files: self.files.clone(),
            marks: self.marks.clone(),
        };
        self.reported.set(true);
        step.say();
        let (ended, ending) = mpsc::channel();
        let every = self.every;
        let logs_to = tracing::dispatcher::get_default(Clone::clone);
        let thread = std::thread::Builder::new()
            .name("upgrade-report".into())
            .spawn(move || {
                tracing::dispatcher::with_default(&logs_to, || step.report(every, &ending));
            })
            .inspect_err(|error| {
                tracing::warn!(error = %error, "How far the database upgrade is will not be logged");
            })
            .ok();
        Reporting {
            ended: Some(ended),
            thread,
        }
    }
}
