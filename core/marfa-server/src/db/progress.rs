use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use marfa_rules::server_log::{UpgradeStep, upgrading};
use rusqlite::Connection;

// SQLite counts them for each prepared statement, so a run of short ones is heard only while this
// is below what one of them takes.
const OPS_BETWEEN_CALLS: i32 = 10;

#[derive(Default)]
struct Counted {
    calls: AtomicU64,
    schema: AtomicU32,
}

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

pub struct Reporter {
    began: Instant,
    every: Duration,
    counted: Arc<Counted>,
    files: Files,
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
    began: Instant,
    counted: Arc<Counted>,
    files: Files,
}

impl Step {
    fn seen(&self) -> Seen {
        Seen {
            calls: self.counted.calls.load(Ordering::Relaxed),
            files: [
                written(&self.files.database),
                written(&self.files.log),
                written(&self.files.copy),
            ],
        }
    }

    fn log(&self) {
        let writes = match self.step {
            UpgradeStep::Copy => &self.files.copy,
            UpgradeStep::Migrate | UpgradeStep::Vacuum => &self.files.log,
        };
        let schema = Some(self.counted.schema.load(Ordering::Relaxed))
            .filter(|version| *version > 0 && self.step == UpgradeStep::Migrate);
        tracing::info!(
            { upgrading::ELAPSED } =
                u64::try_from(self.began.elapsed().as_millis()).unwrap_or(u64::MAX),
            { upgrading::BYTES } = self.bytes,
            { upgrading::WRITTEN } = written(writes).map_or(0, |(bytes, _)| bytes),
            { upgrading::SCHEMA } = schema,
            { upgrading::COPY } = self.copy,
            "{}",
            self.step.message()
        );
    }

    fn report(&self, every: Duration, ended: &mpsc::Receiver<()>) {
        let mut last = self.seen();
        while ended.recv_timeout(every) == Err(RecvTimeoutError::Timeout) {
            let now = self.seen();
            if now != last {
                self.log();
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
    ) -> rusqlite::Result<Reporter> {
        let counted = Arc::<Counted>::default();
        let calls = counted.clone();
        conn.progress_handler(
            OPS_BETWEEN_CALLS,
            Some(move || {
                calls.calls.fetch_add(1, Ordering::Relaxed);
                false
            }),
        )?;
        Ok(Reporter {
            began: Instant::now(),
            every,
            counted,
            files: Files {
                database: database.to_path_buf(),
                log,
                copy,
            },
        })
    }

    pub fn applying(&self, version: u32) {
        self.counted.schema.store(version, Ordering::Relaxed);
    }

    // Reports `step` until what it returns is dropped.
    #[must_use]
    pub fn step(&self, step: UpgradeStep, bytes: Option<u64>, copy: Option<&Path>) -> Reporting {
        let step = Step {
            step,
            bytes,
            copy: copy.map(|copy| copy.to_string_lossy().into_owned()),
            began: self.began,
            counted: self.counted.clone(),
            files: self.files.clone(),
        };
        step.log();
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
