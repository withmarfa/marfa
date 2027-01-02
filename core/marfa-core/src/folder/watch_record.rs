//! What a machine's folder watches are doing, in a file beside the folder registry for any program on the machine to read. Each watch process owns one entry, under its process id.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use marfa_rules::folder_access::Program;
use serde::{Deserialize, Serialize};

use super::Folder;
use super::health::{Problem, Snapshot};
use super::landing::land_owned_unflushed_at;
use super::registry::{Registry, open_lock, resolved};
use super::usage::{Schedule, Used};
use super::watch::{Raise, Unpark, WatchEnd, WatchError, WatchEvent, park_unless};
use crate::directory::Directory;
use crate::priority::{inheriting, lowered};
use crate::store;
use crate::telemetry::WatchReport;

/// The record's file name, beside the registry's `folders.json`.
pub const FILE_NAME: &str = "folder-watch.json";

const LOCK_NAME: &str = "folder-watch.lock";

const FORMAT: u32 = 1;

/// How often a running watch writes the record again, so a reader can tell a current record from one whose process has gone.
pub const HEARTBEAT: Duration = Duration::from_secs(5);

const KEPT: Duration = Duration::from_secs(3600);

const GAP: Duration = Duration::from_millis(250);

const POLL: Duration = Duration::from_millis(100);

const LOOK: Duration = Duration::from_secs(1);

const LAST_LOCK: Duration = Duration::from_millis(300);

const LAST_WRITE: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Serialize, Deserialize)]
struct File {
    version: u32,
    processes: Vec<Process>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Process {
    pid: u32,
    /// The version of the build running the watch; `None` in an entry written before the field.
    #[serde(default)]
    build_version: Option<String>,
    /// Whether macOS lists this process as `marfa`, and not as the app that started it.
    #[serde(default)]
    macos_lists_marfa: bool,
    started_at: String,
    heartbeat_at: String,
    heartbeat_interval_seconds: u64,
    /// When the process stopped its watches on purpose; `None` while it runs or if it was killed.
    ended_at: Option<String>,
    #[serde(default)]
    usage: Option<Usage>,
    folders: Vec<Entry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Usage {
    #[serde(flatten)]
    used: Used,
    files: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Entry {
    dir: String,
    folder: String,
    watching: bool,
    reason: Option<String>,
    #[serde(default)]
    paused: bool,
    last_success_at: Option<String>,
    first_sync_waiting: Option<bool>,
    problems: Option<Vec<Problem>>,
    pending_uploads: Option<u64>,
    pending_downloads: Option<u64>,
    paused_removals: Option<u64>,
}

struct Held {
    folder: String,
    watching: bool,
    reason: Option<String>,
    health: Option<Snapshot>,
    files: Option<u64>,
}

impl Held {
    fn unknown() -> Held {
        Held {
            folder: String::new(),
            watching: false,
            reason: None,
            health: None,
            files: None,
        }
    }

    fn entry(&self, dir: &Path) -> Entry {
        let health = self.health.as_ref();
        Entry {
            dir: dir.to_string_lossy().into_owned(),
            folder: self.folder.clone(),
            watching: self.watching,
            reason: self.reason.clone(),
            paused: self.reason.as_deref() == Some(super::PAUSED),
            last_success_at: health.and_then(|health| health.last_success_at.clone()),
            first_sync_waiting: if self.reason.as_deref() == Some("first_sync_waiting") {
                Some(true)
            } else {
                health.map(|health| health.first_sync_waiting)
            },
            problems: health.map(|health| health.problems.clone()),
            pending_uploads: health.map(|health| health.pending_uploads),
            pending_downloads: health.map(|health| health.pending_downloads),
            paused_removals: health.map(|health| health.paused_removals),
        }
    }
}

struct Inner {
    folders: BTreeMap<PathBuf, Held>,
    ended_at: Option<String>,
    finished: bool,
    generation: u64,
    written: u64,
    last_write: Option<Instant>,
    warned: bool,
    busy_since: Option<Instant>,
    busy_said: bool,
    schedule: Schedule,
    #[cfg(test)]
    turns: u64,
}

impl Inner {
    fn new(began: SystemTime) -> Inner {
        Inner {
            folders: BTreeMap::new(),
            ended_at: None,
            finished: false,
            generation: 0,
            written: 0,
            last_write: None,
            warned: false,
            busy_since: None,
            busy_said: false,
            schedule: Schedule::new(began),
            #[cfg(test)]
            turns: 0,
        }
    }

    fn followed(&self) -> (u64, Option<u64>) {
        let held = self.folders.values().filter(|held| held.watching).count();
        let counted: Vec<u64> = self
            .folders
            .values()
            .filter_map(|held| held.files)
            .collect();
        (
            held as u64,
            (!counted.is_empty()).then(|| counted.iter().sum()),
        )
    }
}

/// A watch process's entry in the machine's record of folder watches.
pub struct WatchRecord {
    path: PathBuf,
    pid: u32,
    started_at: String,
    heartbeat: Duration,
    inner: Mutex<Inner>,
    changed: Condvar,
    /// Held while the file is written, so that the entries built last land
    /// last.
    writing: Arc<Mutex<()>>,
}

pub(super) trait Observed: Sync {
    fn observed(&self) -> Option<Snapshot>;

    fn files(&self) -> Option<u64> {
        None
    }
}

impl Observed for Folder {
    fn observed(&self) -> Option<Snapshot> {
        self.observed_health()
    }

    fn files(&self) -> Option<u64> {
        self.files_followed()
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Landed {
    Written(Instant),
    Busy,
}

impl WatchRecord {
    /// The record beside this machine's folder registry; `None` where there is
    /// none to put it beside.
    pub fn located() -> Option<WatchRecord> {
        Registry::located().map(|registry| WatchRecord::beside(&registry))
    }

    pub fn beside(registry: &Registry) -> WatchRecord {
        WatchRecord::at(
            registry.path().with_file_name(FILE_NAME),
            std::process::id(),
            HEARTBEAT,
        )
    }

    pub(super) fn at(path: PathBuf, pid: u32, heartbeat: Duration) -> WatchRecord {
        WatchRecord {
            path,
            pid,
            started_at: store::now_iso(),
            heartbeat,
            inner: Mutex::new(Inner::new(crate::clock::system_time())),
            changed: Condvar::new(),
            writing: Arc::default(),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn note_change(&self, inner: &mut Inner) {
        inner.generation += 1;
        self.changed.notify_all();
    }

    fn change(&self, dir: &Path, edit: impl FnOnce(&mut Held)) {
        let mut inner = self.inner();
        if inner.finished {
            return;
        }
        edit(
            inner
                .folders
                .entry(dir.to_path_buf())
                .or_insert_with(Held::unknown),
        );
        self.note_change(&mut inner);
    }

    /// A folder the registry lists, not yet watched.
    pub fn listed(&self, dir: &Path, folder: &str) {
        let known = |held: &Held| held.folder == folder;
        // A watch of every folder lists each again at every look at the registry.
        if !self.inner().folders.get(dir).is_some_and(known) {
            self.change(dir, |held| held.folder = folder.to_string());
        }
    }

    pub(super) fn watching(&self, dir: &Path) {
        self.change(dir, |held| {
            held.watching = true;
            held.reason = None;
        });
    }

    /// The folder is not watched, for the error `reason` names, or for none
    /// where its watch is about to start again.
    pub fn unwatched(&self, dir: &Path, reason: Option<&str>) {
        self.change(dir, |held| {
            held.watching = false;
            held.reason = reason.map(str::to_string);
        });
    }

    #[cfg(test)]
    pub(super) fn state_of(&self, dir: &Path) -> Option<(bool, Option<String>)> {
        let inner = self.inner();
        let held = inner.folders.get(dir)?;
        Some((held.watching, held.reason.clone()))
    }

    pub(super) fn left(&self, dir: &Path) {
        let mut inner = self.inner();
        if inner.folders.remove(dir).is_some() {
            self.note_change(&mut inner);
        }
    }

    fn observed(&self, dir: &Path, health: Snapshot, files: Option<u64>) {
        let mut inner = self.inner();
        if inner.finished {
            return;
        }
        let Some(held) = inner.folders.get_mut(dir) else {
            return;
        };
        held.health = Some(health);
        held.files = files.or(held.files);
        self.note_change(&mut inner);
    }

    pub(super) fn beating<O: Observed, R>(
        &self,
        dir: &Path,
        folder: &O,
        run: impl FnOnce() -> R,
    ) -> R {
        let done = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let looker = scope.spawn(inheriting(|| {
                let mut seen: Option<Snapshot> = None;
                while !done.load(Ordering::SeqCst) {
                    if let Some(health) = folder.observed()
                        && seen.as_ref() != Some(&health)
                    {
                        self.observed(dir, health.clone(), folder.files());
                        seen = Some(health);
                    }
                    park_unless(&done, LOOK);
                }
            }));
            let ran = {
                let _woken = Unpark(looker.thread());
                let _ending = Raise(&done);
                run()
            };
            if let Some(health) = folder.observed() {
                self.observed(dir, health, folder.files());
            }
            ran
        })
    }

    /// Keeps the record of one folder's watch, as `folders watch DIR` does: a folder let go to a command is recorded as not watched with the reason `handed_over`, one whose directory went away with `missing`, or with [`super::MACOS_REFUSED`] where macOS refuses it, one whose server now answers as another instance with `instance_changed`, and one whose server was rolled back with `server_restored`.
    pub fn watch_folder<E>(
        &self,
        folder: &Folder,
        stop: &AtomicBool,
        mut tell: impl FnMut(WatchEvent) -> Result<(), E>,
    ) -> Result<WatchEnd, WatchError<E>> {
        let dir = folder.root();
        self.listed(dir, folder.folder_id());
        let watched = self.beating(dir, folder, || {
            folder.watch_handing_over(stop, |event| {
                if matches!(event, WatchEvent::Watching { .. }) {
                    self.watching(dir);
                }
                tell(event)
            })
        });
        match &watched {
            Ok(WatchEnd::HandedOver) => self.unwatched(dir, Some(super::HANDED_OVER)),
            Ok(WatchEnd::Gone) => {
                let withheld = super::access::unwatched(dir);
                let reason = withheld
                    .as_ref()
                    .map_or(super::MISSING, |found| &found.code);
                self.unwatched(dir, Some(reason));
            }
            Err(WatchError::AddAgain { why, .. }) => self.unwatched(dir, Some(why.code())),
            _ => {}
        }
        watched
    }

    /// Writes the record when something changed and as often as the heartbeat asks, until [`WatchRecord::finish`]. `warn` is told once, with the reason, if the record cannot be written; the writing goes on. On Apple platforms the calling thread runs at utility quality of service until it returns.
    pub fn keep(&self, warn: impl Fn(&str)) {
        let _lowered = lowered();
        loop {
            let mut busy = false;
            let due = {
                let inner = self.inner();
                if inner.finished {
                    return;
                }
                let since = inner
                    .last_write
                    .map(|at| crate::clock::now().saturating_duration_since(at));
                let changed = inner.generation != inner.written;
                beat_due(since, changed, self.heartbeat)
                    .then(|| (self.process(&inner), inner.generation))
            };
            if let Some((mine, built)) = due {
                let landed = {
                    let _writing = self.writing_turn();
                    // The end of the watch writes after it is marked, and nothing built before may land over it.
                    if self.inner().finished {
                        return;
                    }
                    publish(&self.path, self.pid, mine, Duration::ZERO)
                };
                let mut inner = self.inner();
                let failed = match landed {
                    Ok(Landed::Written(stamped)) => {
                        // From the stamp, so a wait for the lock or the disk does not stretch the gap to the next beat.
                        inner.last_write = Some(stamped);
                        inner.written = built;
                        inner.busy_since = None;
                        inner.busy_said = false;
                        None
                    }
                    Ok(Landed::Busy) => {
                        busy = true;
                        let now = crate::clock::now();
                        let since = *inner.busy_since.get_or_insert(now);
                        let held_for = now.saturating_duration_since(since);
                        (held_for > self.heartbeat * 3
                            && !std::mem::replace(&mut inner.busy_said, true))
                        .then(|| {
                            format!(
                                "cannot write {}: another process has held its lock for {} seconds",
                                self.path.display(),
                                held_for.as_secs()
                            )
                        })
                    }
                    Err(reason) => {
                        inner.last_write = Some(crate::clock::now());
                        inner.written = built;
                        (!std::mem::replace(&mut inner.warned, true)).then_some(reason)
                    }
                };
                drop(inner);
                if let Some(reason) = failed {
                    warn(&reason);
                }
            }
            self.report_if_due();
            #[cfg(test)]
            {
                self.inner().turns += 1;
            }
            self.rest(busy);
        }
    }

    fn rest(&self, busy: bool) {
        let inner = self.inner();
        let since = inner
            .last_write
            .map(|at| crate::clock::now().saturating_duration_since(at));
        let changed = inner.generation != inner.written;
        let wait = if busy {
            POLL
        } else {
            let beat = next_beat(since, changed, self.heartbeat);
            let first = inner.schedule.first_due_in().unwrap_or(beat);
            crate::clock::sleep_for(beat.min(first), POLL)
        };
        let _ = self.changed.wait_timeout_while(inner, wait, |inner| {
            !inner.finished && (busy || changed || inner.generation == inner.written)
        });
    }

    fn report_if_due(&self) {
        if let Some(report) = self.report_due_at(crate::clock::system_time()) {
            crate::telemetry::watch_report(&report);
        }
    }

    fn report_due_at(&self, now: SystemTime) -> Option<WatchReport> {
        let mut inner = self.inner();
        if inner.finished {
            return None;
        }
        let all_watched =
            !inner.folders.is_empty() && inner.folders.values().all(|held| held.watching);
        let followed = inner.followed();
        inner.schedule.take(now, all_watched, followed)
    }

    /// Marks every folder not watched and writes nothing after. The last write waits briefly for the lock and the disk, and the watch ends without it if they do not answer.
    pub fn finish(&self) {
        let mine = {
            let mut inner = self.inner();
            if inner.finished {
                return;
            }
            inner.finished = true;
            for held in inner.folders.values_mut() {
                held.watching = false;
            }
            inner.ended_at = Some(store::now_iso());
            self.changed.notify_all();
            self.process(&inner)
        };
        let (path, pid, writing) = (self.path.clone(), self.pid, Arc::clone(&self.writing));
        let (done, landed) = mpsc::channel();
        // Detached, so that a disk that does not answer cannot hold the end.
        std::thread::spawn(inheriting(move || {
            let _writing = writing
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let _ = done.send(publish(&path, pid, mine, LAST_LOCK));
        }));
        let _ = landed.recv_timeout(LAST_WRITE);
    }

    #[cfg(test)]
    fn write_now(&self) -> Result<(), String> {
        let mine = self.process(&self.inner());
        let _writing = self.writing_turn();
        publish(&self.path, self.pid, mine, Duration::from_secs(10)).map(|_| ())
    }

    /// Moves the manual clock by `by` and returns once the watch has run a whole turn that read it.
    #[cfg(all(test, debug_assertions))]
    pub(crate) fn advance_and_settle(&self, by: Duration) {
        crate::clock::advance(by);
        // A turn counted after the move may have read the clock before it.
        let target = self.inner().turns + 2;
        while self.inner().turns < target {
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    fn writing_turn(&self) -> MutexGuard<'_, ()> {
        self.writing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn process(&self, inner: &Inner) -> Process {
        Process {
            pid: self.pid,
            build_version: Some(env!("CARGO_PKG_VERSION").to_string()),
            macos_lists_marfa: Program::running() == Program::Marfa,
            started_at: self.started_at.clone(),
            heartbeat_at: String::new(),
            heartbeat_interval_seconds: self.heartbeat.as_secs().max(1),
            ended_at: inner.ended_at.clone(),
            usage: Some(Usage {
                used: Used::now(),
                files: inner.followed().1,
            }),
            folders: inner
                .folders
                .iter()
                .map(|(dir, held)| held.entry(dir))
                .collect(),
        }
    }
}

fn beat_due(since: Option<Duration>, changed: bool, heartbeat: Duration) -> bool {
    next_beat(since, changed, heartbeat).is_zero()
}

/// A beat is due a quarter of the interval early, so a wait the system ends late still beats the interval.
fn next_beat(since: Option<Duration>, changed: bool, heartbeat: Duration) -> Duration {
    let gap = heartbeat - heartbeat / 4;
    let gap = if changed { gap.min(GAP) } else { gap };
    since.map_or(Duration::ZERO, |since| gap.saturating_sub(since))
}

fn publish(path: &Path, pid: u32, mut mine: Process, wait: Duration) -> Result<Landed, String> {
    let failed = |doing: &str, error: &dyn std::fmt::Display| {
        format!("cannot {doing} {}: {error}", path.display())
    };
    let resolved = resolved(path);
    let parent = resolved
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = Path::new(
        resolved
            .file_name()
            .ok_or_else(|| failed("write", &"it needs a file name"))?,
    );
    let directory =
        Directory::create(parent).map_err(|error| failed("make the directory of", &error))?;
    let lock =
        open_lock(&directory, Path::new(LOCK_NAME)).map_err(|error| failed("lock", &error))?;
    let until = Instant::now() + wait;
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock) => {
                if Instant::now() >= until {
                    return Ok(Landed::Busy);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(std::fs::TryLockError::Error(error)) => return Err(failed("lock", &error)),
        }
    }
    let existing = match directory.read(name) {
        Ok(bytes) => serde_json::from_slice::<File>(&bytes)
            .ok()
            .filter(|file| file.version == FORMAT),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(failed("read", &error)),
    };
    let mut processes: Vec<Process> = existing
        .map(|file| file.processes)
        .unwrap_or_default()
        .into_iter()
        .filter(|other| other.pid != pid && recent(other))
        .collect();
    mine.heartbeat_at = store::now_iso();
    let stamped = crate::clock::now();
    processes.push(mine);
    let bytes = serde_json::to_vec_pretty(&File {
        version: FORMAT,
        processes,
    })
    .map_err(|error| failed("write", &error))?;
    land_owned_unflushed_at(&directory, name, |file, _| {
        std::io::Write::write_all(file, &bytes)
    })
    .map_err(|error| failed("write", &error))?;
    Ok(Landed::Written(stamped))
}

fn recent(process: &Process) -> bool {
    let Ok(at) = marfa_rules::time::read(&process.heartbeat_at) else {
        return false;
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    let age = now - at;
    (0..KEPT.as_millis() as i64).contains(&age)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    struct Finishing<'a>(&'a WatchRecord);

    impl Drop for Finishing<'_> {
        fn drop(&mut self) {
            self.0.finish();
        }
    }

    fn read(path: &Path) -> File {
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    }

    fn record(dir: &Path, pid: u32) -> WatchRecord {
        WatchRecord::at(dir.join(FILE_NAME), pid, Duration::from_millis(200))
    }

    fn lock_held(dir: &Path) -> std::fs::File {
        let path = resolved(&dir.join(FILE_NAME));
        let directory = Directory::create(path.parent().unwrap()).unwrap();
        let lock = open_lock(&directory, Path::new(LOCK_NAME)).unwrap();
        lock.lock().unwrap();
        lock
    }

    fn only(file: &File, pid: u32) -> Process {
        file.processes
            .iter()
            .find(|process| process.pid == pid)
            .unwrap_or_else(|| panic!("no entry for process {pid}: {file:?}"))
            .clone()
    }

    #[test]
    fn it_names_each_folder_with_its_state_and_nothing_inside_the_folder() {
        let temp = tempfile::tempdir().unwrap();
        let record = record(temp.path(), 11);
        record.listed(Path::new("/notes"), "folder-1");
        record.listed(Path::new("/failing"), "folder-2");
        record.watching(Path::new("/notes"));
        record.unwatched(Path::new("/failing"), Some("unauthorized"));
        let mut health = Snapshot::succeeded("2026-01-01T00:00:00.000Z");
        health.problems = vec![Problem {
            code: super::super::health::Code::Conflict,
            count: 2,
        }];
        record.observed(Path::new("/notes"), health, Some(12));
        record.write_now().unwrap();
        let raw = std::fs::read_to_string(temp.path().join(FILE_NAME)).unwrap();
        let file = read(&temp.path().join(FILE_NAME));
        let process = only(&file, 11);
        let notes = process.folders.iter().find(|f| f.dir == "/notes").unwrap();
        assert!(notes.watching && notes.reason.is_none());
        assert_eq!(notes.folder, "folder-1");
        assert_eq!(
            notes.last_success_at.as_deref(),
            Some("2026-01-01T00:00:00.000Z")
        );
        assert_eq!(notes.problems.as_ref().map(Vec::len), Some(1));
        let failing = process
            .folders
            .iter()
            .find(|f| f.dir == "/failing")
            .unwrap();
        assert!(!failing.watching);
        assert_eq!(failing.reason.as_deref(), Some("unauthorized"));
        assert!(raw.contains("\"conflict\""), "{raw}");
        assert!(process.ended_at.is_none());
    }

    #[test]
    fn a_late_look_at_a_folder_no_longer_listed_adds_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let record = record(temp.path(), 11);
        let notes = Path::new("/notes");
        record.listed(notes, "folder-1");
        record.watching(notes);
        record.left(notes);
        record.observed(notes, Snapshot::default(), Some(12));
        record.write_now().unwrap();
        let process = only(&read(&temp.path().join(FILE_NAME)), 11);
        assert!(process.folders.is_empty(), "{process:?}");
        assert_eq!(process.usage.unwrap().files, None);
    }

    #[test]
    fn the_first_report_waits_until_every_folder_listed_is_watched_or_the_wait_ends() {
        let temp = tempfile::tempdir().unwrap();
        let wait = |seconds: u64| crate::clock::system_time() + Duration::from_secs(seconds);

        let both = record(temp.path(), 11);
        both.listed(Path::new("/a"), "folder-a");
        both.listed(Path::new("/b"), "folder-b");
        both.watching(Path::new("/a"));
        assert!(both.report_due_at(wait(1)).is_none());
        both.watching(Path::new("/b"));
        let report = both.report_due_at(wait(1)).unwrap();
        assert_eq!(report.folders, 2);

        let one = record(temp.path(), 12);
        one.listed(Path::new("/a"), "folder-a");
        one.listed(Path::new("/b"), "folder-b");
        one.watching(Path::new("/a"));
        assert!(one.report_due_at(wait(4)).is_none());
        let report = one.report_due_at(wait(6)).unwrap();
        assert_eq!((report.folders, report.files), (1, None));
    }

    #[test]
    fn each_entry_names_the_version_of_the_build_that_runs_the_watch() {
        let temp = tempfile::tempdir().unwrap();
        let record = record(temp.path(), 11);
        record.write_now().unwrap();
        let raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(temp.path().join(FILE_NAME)).unwrap()).unwrap();
        assert_eq!(
            raw["processes"][0]["build_version"],
            serde_json::json!(env!("CARGO_PKG_VERSION"))
        );
    }

    #[test]
    fn each_entry_carries_what_the_process_has_used_and_the_files_its_folders_follow() {
        let temp = tempfile::tempdir().unwrap();
        let record = record(temp.path(), 11);
        record.write_now().unwrap();
        let none = only(&read(&temp.path().join(FILE_NAME)), 11).usage.unwrap();
        assert_eq!(none.files, None);
        for (dir, files) in [("/a", 12), ("/b", 30)] {
            record.listed(Path::new(dir), dir);
            record.observed(Path::new(dir), Snapshot::default(), Some(files));
        }
        record.write_now().unwrap();
        let raw: serde_json::Value =
            serde_json::from_slice(&std::fs::read(temp.path().join(FILE_NAME)).unwrap()).unwrap();
        let usage = &raw["processes"][0]["usage"];
        assert_eq!(usage["files"], 42);
        for key in [
            "full_passes",
            "quick_passes",
            "cpu_millis",
            "resident_bytes",
        ] {
            assert!(usage[key].is_u64(), "{key} in {usage}");
        }
        assert!(
            usage["peak_resident_bytes"].as_u64()
                >= usage["resident_bytes"].as_u64().map(|n| n / 2)
        );
        let mut keys: Vec<_> = usage.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "cpu_millis",
                "files",
                "full_passes",
                "peak_resident_bytes",
                "quick_passes",
                "resident_bytes"
            ]
        );
    }

    #[test]
    fn an_entry_a_build_wrote_without_a_version_is_kept() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(FILE_NAME);
        let other = serde_json::json!({
            "version": FORMAT,
            "processes": [{
                "pid": 31,
                "started_at": store::now_iso(),
                "heartbeat_at": store::now_iso(),
                "heartbeat_interval_seconds": 5,
                "ended_at": null,
                "folders": [],
            }],
        });
        std::fs::write(&path, serde_json::to_vec(&other).unwrap()).unwrap();
        let record = record(temp.path(), 11);
        record.write_now().unwrap();
        let file = read(&path);
        let pids: Vec<u32> = file.processes.iter().map(|process| process.pid).collect();
        assert_eq!(pids, vec![31, 11]);
        assert_eq!(only(&file, 31).build_version, None);
    }

    #[test]
    fn a_folder_waiting_for_its_first_sync_says_so_though_no_pass_has_run() {
        let temp = tempfile::tempdir().unwrap();
        let record = record(temp.path(), 11);
        record.listed(Path::new("/new"), "folder-1");
        record.unwatched(Path::new("/new"), Some("first_sync_waiting"));
        record.write_now().unwrap();
        let file = read(&temp.path().join(FILE_NAME));
        assert_eq!(only(&file, 11).folders[0].first_sync_waiting, Some(true));
    }

    #[test]
    fn two_processes_keep_each_others_entries() {
        let temp = tempfile::tempdir().unwrap();
        let (first, second) = (record(temp.path(), 11), record(temp.path(), 12));
        first.listed(Path::new("/a"), "folder-a");
        second.listed(Path::new("/b"), "folder-b");
        first.write_now().unwrap();
        second.write_now().unwrap();
        first.watching(Path::new("/a"));
        first.write_now().unwrap();
        let file = read(&temp.path().join(FILE_NAME));
        assert_eq!(file.processes.len(), 2, "{file:?}");
        assert!(only(&file, 11).folders[0].watching);
        assert_eq!(only(&file, 12).folders[0].dir, "/b");
    }

    #[test]
    fn processes_writing_at_once_never_lose_one_another() {
        let temp = tempfile::tempdir().unwrap();
        let records: Vec<_> = (20..26)
            .map(|pid| {
                let record = record(temp.path(), pid);
                record.listed(Path::new(&format!("/folder-{pid}")), "folder");
                Arc::new(record)
            })
            .collect();
        std::thread::scope(|scope| {
            for record in &records {
                scope.spawn(|| {
                    for _ in 0..40 {
                        record.write_now().unwrap();
                    }
                });
            }
        });
        let file = read(&temp.path().join(FILE_NAME));
        for pid in 20..26 {
            assert_eq!(only(&file, pid).folders.len(), 1);
        }
    }

    #[test]
    fn a_reader_during_writes_always_reads_one_whole_record() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(FILE_NAME);
        let record = record(temp.path(), 11);
        for n in 0..300 {
            record.listed(Path::new(&format!("/folder-{n}")), "folder");
        }
        record.write_now().unwrap();
        let stop = AtomicBool::new(false);
        let (mut reads, mut versions) = (0_u32, std::collections::HashSet::new());
        std::thread::scope(|scope| {
            scope.spawn(|| {
                for n in 0..200 {
                    record.watching(Path::new(&format!("/folder-{}", n % 300)));
                    record.write_now().unwrap();
                }
                stop.store(true, Ordering::SeqCst);
            });
            while !stop.load(Ordering::SeqCst) {
                let bytes = std::fs::read(&path).unwrap();
                let file: File = serde_json::from_slice(&bytes).unwrap_or_else(|error| {
                    panic!("a torn record ({error}) of {} bytes", bytes.len())
                });
                assert_eq!(only(&file, 11).folders.len(), 300);
                versions.insert(
                    only(&file, 11)
                        .folders
                        .iter()
                        .filter(|folder| folder.watching)
                        .count(),
                );
                reads += 1;
            }
        });
        // The witness: the reader saw the record change under it.
        assert!(
            reads > 20 && versions.len() > 3,
            "{reads} reads, {versions:?}"
        );
    }

    #[test]
    fn a_clean_stop_marks_every_folder_not_watched_and_says_when() {
        let temp = tempfile::tempdir().unwrap();
        let record = record(temp.path(), 11);
        record.listed(Path::new("/a"), "folder-a");
        record.watching(Path::new("/a"));
        record.write_now().unwrap();
        assert!(only(&read(&temp.path().join(FILE_NAME)), 11).folders[0].watching);
        record.finish();
        let process = only(&read(&temp.path().join(FILE_NAME)), 11);
        assert!(!process.folders[0].watching);
        assert!(process.ended_at.is_some());
        record.watching(Path::new("/a"));
        record.finish();
        assert!(!only(&read(&temp.path().join(FILE_NAME)), 11).folders[0].watching);
    }

    #[test]
    fn the_heartbeat_moves_while_nothing_changes() {
        let temp = tempfile::tempdir().unwrap();
        let record = record(temp.path(), 11);
        record.listed(Path::new("/a"), "folder-a");
        let beats = Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            scope.spawn(|| record.keep(|_| {}));
            let _end = Finishing(&record);
            let deadline = Instant::now() + Duration::from_secs(10);
            while beats.lock().unwrap().len() < 4 && Instant::now() < deadline {
                if let Ok(bytes) = std::fs::read(temp.path().join(FILE_NAME))
                    && let Ok(file) = serde_json::from_slice::<File>(&bytes)
                {
                    let beat = only(&file, 11).heartbeat_at;
                    let mut beats = beats.lock().unwrap();
                    if beats.last() != Some(&beat) {
                        beats.push(beat);
                    }
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            record.finish();
        });
        assert!(
            beats.lock().unwrap().len() >= 4,
            "{:?}",
            beats.lock().unwrap()
        );
    }

    #[test]
    fn a_record_nothing_has_written_to_for_long_is_dropped_by_the_next_writer() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(FILE_NAME);
        let old = File {
            version: FORMAT,
            processes: vec![
                Process {
                    pid: 30,
                    build_version: None,
                    macos_lists_marfa: false,
                    started_at: "2020-01-01T00:00:00.000Z".into(),
                    heartbeat_at: "2020-01-01T00:00:00.000Z".into(),
                    heartbeat_interval_seconds: 5,
                    ended_at: None,
                    usage: None,
                    folders: Vec::new(),
                },
                Process {
                    pid: 31,
                    build_version: None,
                    macos_lists_marfa: false,
                    started_at: store::now_iso(),
                    heartbeat_at: store::now_iso(),
                    heartbeat_interval_seconds: 5,
                    ended_at: None,
                    usage: None,
                    folders: Vec::new(),
                },
                Process {
                    pid: 32,
                    build_version: None,
                    macos_lists_marfa: false,
                    started_at: store::now_iso(),
                    heartbeat_at: "2999-01-01T00:00:00.000Z".into(),
                    heartbeat_interval_seconds: 5,
                    ended_at: None,
                    usage: None,
                    folders: Vec::new(),
                },
                Process {
                    pid: 11,
                    build_version: None,
                    macos_lists_marfa: false,
                    started_at: "2020-01-01T00:00:00.000Z".into(),
                    heartbeat_at: store::now_iso(),
                    heartbeat_interval_seconds: 5,
                    ended_at: None,
                    usage: None,
                    folders: Vec::new(),
                },
            ],
        };
        std::fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
        let record = record(temp.path(), 11);
        record.write_now().unwrap();
        let file = read(&path);
        let pids: Vec<u32> = file.processes.iter().map(|process| process.pid).collect();
        assert_eq!(pids, vec![31, 11]);
        assert_ne!(only(&file, 11).started_at, "2020-01-01T00:00:00.000Z");
    }

    #[test]
    fn a_file_that_is_not_a_record_is_written_afresh() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(FILE_NAME);
        std::fs::write(&path, b"{ not json").unwrap();
        let record = record(temp.path(), 11);
        record.write_now().unwrap();
        assert_eq!(read(&path).processes.len(), 1);
    }

    #[test]
    fn a_record_is_written_over_an_empty_one_and_flushes_nothing() {
        use super::super::landing::COUNTS;
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(FILE_NAME);
        std::fs::write(&path, b"").unwrap();
        let record = record(temp.path(), 11);
        COUNTS.with(|counts| counts.set((0, 0)));
        for _ in 0..3 {
            record.write_now().unwrap();
        }
        assert_eq!(read(&path).processes.len(), 1);
        assert_eq!(COUNTS.with(std::cell::Cell::get), (0, 0));
        // The witness: the registry, landed beside it, flushes its file and its directory.
        let notes = Directory::open(&temp.path().canonicalize().unwrap()).unwrap();
        Registry::at(temp.path().join("folders.json"))
            .add(temp.path(), &notes, "folder-1", None)
            .unwrap();
        assert_eq!(COUNTS.with(std::cell::Cell::get), (0, 2));
    }

    #[test]
    fn a_directory_that_cannot_be_written_warns_once_and_the_record_appears_once_it_can() {
        let temp = tempfile::tempdir().unwrap();
        let blocked = temp.path().join("status");
        std::fs::write(&blocked, b"in the way").unwrap();
        let record = WatchRecord::at(blocked.join(FILE_NAME), 11, Duration::from_millis(100));
        record.listed(Path::new("/a"), "folder-a");
        let warnings = Mutex::new(Vec::new());
        std::thread::scope(|scope| {
            scope.spawn(|| record.keep(|reason| warnings.lock().unwrap().push(reason.to_string())));
            let _end = Finishing(&record);
            std::thread::sleep(Duration::from_millis(800));
            let now = warnings.lock().unwrap().clone();
            assert_eq!(now.len(), 1, "{now:?}");
            std::fs::remove_file(&blocked).unwrap();
            let until = Instant::now() + Duration::from_secs(5);
            while !blocked.join(FILE_NAME).exists() {
                assert!(Instant::now() < until, "the record never appeared");
                std::thread::sleep(Duration::from_millis(20));
            }
            record.finish();
        });
        assert_eq!(warnings.lock().unwrap().len(), 1);
        assert!(warnings.lock().unwrap()[0].contains("cannot"));
    }

    #[test]
    fn a_folder_the_registry_stops_listing_leaves_the_record() {
        let temp = tempfile::tempdir().unwrap();
        let record = record(temp.path(), 11);
        record.listed(Path::new("/a"), "folder-a");
        record.listed(Path::new("/b"), "folder-b");
        record.left(Path::new("/a"));
        record.write_now().unwrap();
        let process = only(&read(&temp.path().join(FILE_NAME)), 11);
        assert_eq!(process.folders.len(), 1);
        assert_eq!(process.folders[0].dir, "/b");
    }

    #[test]
    fn what_no_report_has_told_is_null_and_what_one_has_told_is_whole() {
        let temp = tempfile::tempdir().unwrap();
        let record = record(temp.path(), 11);
        let dir = Path::new("/a");
        record.listed(dir, "folder-a");
        record.write_now().unwrap();
        let before = only(&read(&temp.path().join(FILE_NAME)), 11).folders[0].clone();
        assert_eq!(before.first_sync_waiting, None);
        assert!(before.problems.is_none() && before.last_success_at.is_none());
        assert!(before.pending_uploads.is_none() && before.pending_downloads.is_none());
        assert!(before.paused_removals.is_none());
        let mut health = Snapshot::succeeded("2026-01-01T00:00:00.000Z");
        health.pending_uploads = 3;
        health.pending_downloads = 2;
        health.paused_removals = 1;
        record.observed(dir, health, None);
        record.write_now().unwrap();
        let after = only(&read(&temp.path().join(FILE_NAME)), 11).folders[0].clone();
        assert_eq!(after.first_sync_waiting, Some(false));
        assert_eq!(after.problems.as_deref().map(<[_]>::len), Some(0));
        assert_eq!(
            (
                after.pending_uploads,
                after.pending_downloads,
                after.paused_removals
            ),
            (Some(3), Some(2), Some(1))
        );
    }

    #[test]
    fn a_beat_is_due_a_quarter_of_the_interval_before_the_interval_is_up() {
        let interval = Duration::from_secs(5);
        let at = |millis: u64| Some(Duration::from_millis(millis));
        assert!(beat_due(None, false, interval));
        assert!(!beat_due(at(3749), false, interval));
        assert!(beat_due(at(3750), false, interval));
        assert!(!beat_due(at(249), true, interval));
        assert!(beat_due(at(250), true, interval));
        assert!(!beat_due(at(250), false, interval));
    }

    #[test]
    fn a_lock_another_process_holds_keeps_nothing_in_the_watch_waiting() {
        let temp = tempfile::tempdir().unwrap();
        let record = record(temp.path(), 11);
        let path = temp.path().join(FILE_NAME);
        let other = lock_held(temp.path());
        let quick = |what: &str, took: Duration| {
            assert!(took < Duration::from_millis(100), "{what} took {took:?}");
        };
        std::thread::scope(|scope| {
            scope.spawn(|| record.keep(|_| {}));
            let _end = Finishing(&record);
            std::thread::sleep(Duration::from_millis(500));
            for n in 0..20 {
                let at = Instant::now();
                record.listed(Path::new(&format!("/a{n}")), "folder");
                record.watching(Path::new(&format!("/a{n}")));
                record.unwatched(Path::new(&format!("/a{n}")), Some("io"));
                record.left(Path::new(&format!("/a{n}")));
                quick("a change", at.elapsed());
                std::thread::sleep(Duration::from_millis(50));
            }
            assert!(!path.exists(), "the record was written under a held lock");
            record.listed(Path::new("/kept"), "folder-kept");
            let at = Instant::now();
            record.finish();
            let took = at.elapsed();
            assert!(took < Duration::from_secs(2), "the end took {took:?}");
        });
        assert!(!path.exists());
        drop(other);
        // The witness: with the lock free the same record is written.
        let free = WatchRecord::at(path.clone(), 12, Duration::from_millis(200));
        free.listed(Path::new("/kept"), "folder-kept");
        std::thread::scope(|scope| {
            scope.spawn(|| free.keep(|_| {}));
            let _end = Finishing(&free);
            let until = Instant::now() + Duration::from_secs(5);
            while !path.exists() {
                assert!(Instant::now() < until, "never written");
                std::thread::sleep(Duration::from_millis(20));
            }
            free.finish();
        });
    }

    #[cfg(debug_assertions)]
    #[test]
    fn a_lock_held_past_three_intervals_is_said_once_and_again_only_after_a_write() {
        let _manual = crate::clock::ManualClock::set(crate::clock::alone());
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(FILE_NAME);
        let record = WatchRecord::at(path.clone(), 11, Duration::from_secs(1));
        record.listed(Path::new("/a"), "folder-a");
        let said = Mutex::new(Vec::new());
        let said_so_far = || said.lock().unwrap().clone();
        let moved = |by: Duration| record.advance_and_settle(by);
        let held = lock_held(temp.path());
        std::thread::scope(|scope| {
            scope.spawn(|| record.keep(|reason| said.lock().unwrap().push(reason.to_string())));
            let _end = Finishing(&record);
            moved(Duration::ZERO);
            moved(Duration::from_millis(2500));
            assert!(said_so_far().is_empty(), "{:?}", said_so_far());
            moved(Duration::from_millis(2000));
            assert_eq!(said_so_far().len(), 1, "{:?}", said_so_far());
            assert!(said_so_far()[0].contains("lock"));
            moved(Duration::from_millis(1200));
            assert_eq!(said_so_far().len(), 1, "said again unchanged");
            drop(held);
            moved(Duration::ZERO);
            assert!(path.exists(), "never written once the lock was free");
            let held = lock_held(temp.path());
            moved(Duration::from_secs(1));
            moved(Duration::from_millis(2500));
            assert_eq!(said_so_far().len(), 1, "{:?}", said_so_far());
            moved(Duration::from_millis(1000));
            assert_eq!(said_so_far().len(), 2, "{:?}", said_so_far());
            drop(held);
            record.finish();
        });
    }

    #[test]
    fn a_beat_that_met_a_held_lock_is_written_once_the_lock_is_free() {
        let temp = tempfile::tempdir().unwrap();
        let record = record(temp.path(), 11);
        let path = temp.path().join(FILE_NAME);
        record.listed(Path::new("/a"), "folder-a");
        let other = lock_held(temp.path());
        std::thread::scope(|scope| {
            scope.spawn(|| record.keep(|_| {}));
            let _end = Finishing(&record);
            std::thread::sleep(Duration::from_millis(600));
            assert!(!path.exists());
            drop(other);
            let until = Instant::now() + Duration::from_secs(5);
            while !path.exists() {
                assert!(Instant::now() < until, "never written after the lock freed");
                std::thread::sleep(Duration::from_millis(20));
            }
            record.finish();
        });
        // `finish` waits at most `LAST_WRITE` for its last write, which can land after it returns under load.
        let until = Instant::now() + Duration::from_secs(5);
        while only(&read(&path), 11).ended_at.is_none() {
            assert!(Instant::now() < until, "the last write never set ended_at");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    struct Scripted(Mutex<Option<Snapshot>>);

    impl Observed for Scripted {
        fn observed(&self) -> Option<Snapshot> {
            self.0.lock().unwrap().clone()
        }
    }

    #[test]
    fn a_folders_saved_health_reaches_the_record_while_it_is_watched_and_once_more_at_the_end() {
        let temp = tempfile::tempdir().unwrap();
        let record = record(temp.path(), 11);
        let dir = Path::new("/a");
        record.listed(dir, "folder-a");
        let scripted = Scripted(Mutex::new(None));
        let seen = |record: &WatchRecord| {
            record
                .inner()
                .folders
                .get(dir)
                .and_then(|held| held.health.clone())
                .and_then(|health| health.last_success_at)
        };
        record.beating(dir, &scripted, || {
            assert_eq!(seen(&record), None);
            *scripted.0.lock().unwrap() = Some(Snapshot::succeeded("2026-02-02T00:00:00.000Z"));
            let until = Instant::now() + Duration::from_secs(5);
            while seen(&record).is_none() {
                assert!(
                    Instant::now() < until,
                    "the health never reached the record"
                );
                std::thread::sleep(Duration::from_millis(20));
            }
            *scripted.0.lock().unwrap() = Some(Snapshot::succeeded("2026-03-03T00:00:00.000Z"));
        });
        assert_eq!(seen(&record).as_deref(), Some("2026-03-03T00:00:00.000Z"));
    }

    #[test]
    fn a_folders_look_ends_as_soon_as_its_watch_does() {
        let temp = tempfile::tempdir().unwrap();
        let record = record(temp.path(), 11);
        let scripted = Scripted(Mutex::new(None));
        let started = Instant::now();
        for _ in 0..5 {
            record.beating(Path::new("/a"), &scripted, || {
                std::thread::sleep(Duration::from_millis(50));
            });
        }
        // Each look left asleep would take a second.
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "{:?}",
            started.elapsed()
        );
    }

    #[test]
    fn the_writer_sleeps_until_something_changes_or_the_watch_ends() {
        let _alone = crate::clock::alone();
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join(FILE_NAME);
        let record = WatchRecord::at(path.clone(), 11, Duration::from_secs(120));
        let dir = Path::new("/a");
        record.listed(dir, "folder-a");
        let started = Instant::now();
        let written = |what: &str, done: &dyn Fn(&File) -> bool| {
            while !(path.exists() && done(&read(&path))) {
                assert!(started.elapsed() < Duration::from_secs(30), "{what}");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        std::thread::scope(|scope| {
            scope.spawn(|| record.keep(|_| {}));
            let _end = Finishing(&record);
            written("never written", &|_| true);
            std::thread::sleep(Duration::from_millis(200));
            let turns = record.inner().turns;
            for _ in 0..20 {
                record.listed(dir, "folder-a");
                std::thread::sleep(Duration::from_millis(20));
            }
            assert_eq!(record.inner().turns, turns, "woken with nothing to write");
            record.watching(dir);
            written("a change was never written", &|file| {
                only(file, 11).folders[0].watching
            });
        });
        assert!(started.elapsed() < Duration::from_secs(30));
    }
}
