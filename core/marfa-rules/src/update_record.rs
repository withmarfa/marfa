//! The record of a self-update across the restarts that try the new release.
//!
//! The swap replaces only `marfa-server` and stages the new `marfa` as `.marfa.next`, so the
//! `marfa server run` of the running release supervises the new server's first starts.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::{Mutex, PoisonError, mpsc};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};

use crate::time;

pub const SERVER: &str = "marfa-server";
pub const MARFA: &str = "marfa";

/// Held while a server unpacks and swaps a release into the folder.
pub const LOCK: &str = ".marfa-update.lock";

/// Starts of a new release that ended unasked; the next start puts the old release back.
pub const UNFINISHED_STARTS: u32 = 2;

/// How long a program asked about its release or the database may take to answer.
pub const ASK_LIMIT: Duration = Duration::from_secs(20);

/// The most of a program's output kept from each of its streams.
const SAID_BYTES: u64 = 64 << 10;

const PENDING: &str = "pending.json";
const LAST: &str = "last.json";
const SUPERVISOR: &str = "supervisor.lock";
const UPGRADE: &str = "upgrade.json";
const ENDED: &str = "ended-";
const UNWRITTEN_REASON: &str = "Why the update ended could not be written to its record; the log of the program that ended it says why.";
const PRIVATE_FILE: u32 = 0o600;

static UNMARKING: Mutex<()> = Mutex::new(());

struct Marked {
    newest: Option<Last>,
    read: Vec<(PathBuf, SystemTime)>,
    unread: Vec<String>,
}

fn remove_if_there(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

pub fn previous_of(programs: &Path, name: &str) -> PathBuf {
    programs.join(format!(".{name}.previous"))
}

pub fn next_marfa(programs: &Path) -> PathBuf {
    programs.join(".marfa.next")
}

/// A swap that has not settled. `starts` counts starts of the new release that have not ended
/// in a stop someone asked for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pending {
    pub from: String,
    pub to: String,
    pub schema: Option<u32>,
    pub starts: u32,
    pub programs: PathBuf,
    /// Tells this swap from an earlier one to the same release.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<String>,
    /// Why the time limit last ended a start of the new release, for the reason of a put-back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_ended: Option<String>,
}

/// How far a start of the new release has come with upgrading the database, which the server
/// marks so that `marfa server run` does not time the upgrade as a start that will not settle.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Upgrade {
    Began,
    Ended,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Succeeded,
    Failed,
    RolledBack,
}

impl Outcome {
    pub fn word(self) -> &'static str {
        match self {
            Outcome::Succeeded => "succeeded",
            Outcome::Failed => "failed",
            Outcome::RolledBack => "rolled_back",
        }
    }

    pub fn from_word(word: &str) -> Option<Outcome> {
        [Outcome::Succeeded, Outcome::Failed, Outcome::RolledBack]
            .into_iter()
            .find(|outcome| outcome.word() == word)
    }
}

fn later_or_same(at: &str, than: &str) -> bool {
    match (time::read(at), time::read(than)) {
        (Ok(at), Ok(than)) => at >= than,
        (_, Err(_)) => true,
        (Err(_), Ok(_)) => false,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Last {
    pub outcome: String,
    pub release: String,
    pub finished_at: String,
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt: Option<String>,
}

impl Last {
    /// Whether this is the outcome of `pending`'s own attempt, not of an earlier one.
    pub fn ends(&self, pending: &Pending) -> bool {
        self.release == pending.to && self.attempt.is_some() && self.attempt == pending.attempt
    }
}

/// How an update's outcome was kept.
#[derive(Debug)]
pub enum Ending {
    Written,
    /// `last.json` could not be written, so the record was marked `ended-<outcome>.json`.
    Marked(io::Error),
    Lost {
        written: io::Error,
        marked: io::Error,
    },
}

/// How each half of [`Folder::close`] went; neither stops the other.
#[derive(Debug)]
pub struct Closed {
    pub kept: Ending,
    pub cleared: io::Result<()>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Folder(PathBuf);

impl Folder {
    pub fn beside(database: &Path) -> Folder {
        let data = database
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        Folder(data.join("update"))
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// Also makes `data` when the server has not yet, so it is made as the server makes it.
    fn make(&self) -> io::Result<()> {
        marfa_acl::make_private_folders(&self.0)
    }

    fn write(&self, name: &str, text: &str) -> io::Result<()> {
        self.make()?;
        let temporary = self.0.join(format!("{name}.partial"));
        match fs::remove_file(&temporary) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let mut file = File::options()
            .write(true)
            .create_new(true)
            .mode(PRIVATE_FILE)
            .open(&temporary)?;
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        fs::rename(&temporary, self.0.join(name))?;
        sync_folder(&self.0)
    }

    fn read<T: for<'a> Deserialize<'a>>(&self, name: &str) -> io::Result<Option<T>> {
        let path = self.0.join(name);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error),
        };
        serde_json::from_slice(&bytes).map(Some).map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{} does not read: {error}", path.display()),
            )
        })
    }

    pub fn pending(&self) -> io::Result<Option<Pending>> {
        self.read(PENDING)
    }

    pub fn keep_pending(&self, pending: &Pending) -> io::Result<()> {
        let text = serde_json::to_string(pending).map_err(io::Error::other)?;
        self.write(PENDING, &text)
    }

    /// Clears the record of a swap, and the mark of an upgrade that belonged to it.
    pub fn clear_pending(&self) -> io::Result<()> {
        match fs::remove_file(self.0.join(PENDING)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => {
                let _ = fs::remove_file(self.0.join(UPGRADE));
                sync_folder(&self.0).or(Ok(()))
            }
        }
    }

    pub fn mark_upgrade(&self, mark: Upgrade) -> io::Result<()> {
        let text = serde_json::to_string(&mark).map_err(io::Error::other)?;
        self.write(UPGRADE, &text)
    }

    pub fn upgrade(&self) -> io::Result<Option<Upgrade>> {
        self.read(UPGRADE)
    }

    /// Clears a mark an earlier start left, so that only this start's upgrade is timed.
    pub fn clear_upgrade(&self) -> io::Result<()> {
        match fs::remove_file(self.0.join(UPGRADE)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            Err(_) => Ok(()),
            Ok(()) => sync_folder(&self.0),
        }
    }

    /// How the last update ended: `last.json`, or a newer `ended-<outcome>.json` that stands in for it.
    /// A marker that does not read is passed over; one that reads stands in for a `last.json` that does not.
    pub fn last(&self) -> io::Result<Option<Last>> {
        let marked = self.newest_marked()?.newest;
        let written = match self.read::<Last>(LAST) {
            Err(_) if marked.is_some() => None,
            read => read?,
        };
        Ok(match (written, marked) {
            (Some(written), Some(marked))
                if !later_or_same(&marked.finished_at, &written.finished_at) =>
            {
                Some(written)
            }
            (written, marked) => marked.or(written),
        })
    }

    /// `at` is the time the update ended, as `time::written` gives it, and `attempt` the [`Pending::attempt`] it ends.
    pub fn end(
        &self,
        at: &str,
        outcome: Outcome,
        release: &str,
        reason: Option<String>,
        attempt: Option<&str>,
    ) -> io::Result<()> {
        let last = Last {
            outcome: outcome.word().to_string(),
            release: release.to_string(),
            finished_at: at.to_string(),
            reason,
            attempt: attempt.map(str::to_string),
        };
        let text = serde_json::to_string(&last).map_err(io::Error::other)?;
        self.write(LAST, &text)
    }

    /// Like [`Folder::close`], but keeps the record and links it as the marker instead.
    pub fn end_keeping(
        &self,
        at: &str,
        outcome: Outcome,
        pending: &Pending,
        reason: Option<String>,
    ) -> Ending {
        self.end_or_mark(at, outcome, pending, reason, |record, marker| {
            remove_if_there(marker)?;
            fs::hard_link(record, marker)
        })
    }

    fn end_or_mark(
        &self,
        at: &str,
        outcome: Outcome,
        pending: &Pending,
        reason: Option<String>,
        mark: impl FnOnce(&Path, &Path) -> io::Result<()>,
    ) -> Ending {
        let attempt = pending.attempt.as_deref();
        let Err(written) = self.end(at, outcome, &pending.to, reason, attempt) else {
            return Ending::Written;
        };
        match self.mark(at, outcome, pending, mark) {
            Ok(()) => Ending::Marked(written),
            Err(marked) => Ending::Lost { written, marked },
        }
    }

    fn mark(
        &self,
        at: &str,
        outcome: Outcome,
        pending: &Pending,
        mark: impl FnOnce(&Path, &Path) -> io::Result<()>,
    ) -> io::Result<()> {
        let record = self.0.join(PENDING);
        match self.pending()? {
            Some(kept) if kept.to == pending.to && kept.attempt == pending.attempt => {}
            _ => {
                return Err(io::Error::other(format!(
                    "{} is not the record of the update to release {}",
                    record.display(),
                    pending.to
                )));
            }
        }
        // The time is set on the file, so an earlier marker linked to it would move too.
        self.unlink_markers_of(&record)?;
        // Set before the marker appears, so it never reads with the record's own time.
        let finished = time::read(at)
            .ok()
            .and_then(|ms| u64::try_from(ms).ok())
            .map(|ms| SystemTime::UNIX_EPOCH + Duration::from_millis(ms));
        if let Some(finished) = finished {
            File::options()
                .write(true)
                .open(&record)?
                .set_modified(finished)?;
        }
        mark(
            &record,
            &self.0.join(format!("{ENDED}{}.json", outcome.word())),
        )?;
        sync_folder(&self.0)
    }

    fn unlink_markers_of(&self, record: &Path) -> io::Result<()> {
        let own = fs::metadata(record)?;
        if own.nlink() < 2 {
            return Ok(());
        }
        for marker in self.markers()? {
            let same = fs::symlink_metadata(&marker)
                .is_ok_and(|other| (other.dev(), other.ino()) == (own.dev(), own.ino()));
            if same {
                remove_if_there(&marker)?;
            }
        }
        Ok(())
    }

    fn markers(&self) -> io::Result<Vec<PathBuf>> {
        let entries = match fs::read_dir(&self.0) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut found = Vec::new();
        for entry in entries {
            let name = entry?.file_name();
            let name = name.to_string_lossy();
            if name.starts_with(ENDED) && name.ends_with(".json") {
                found.push(self.0.join(&*name));
            }
        }
        found.sort();
        Ok(found)
    }

    fn marked_ending(&self, marker: &Path) -> io::Result<(Last, SystemTime)> {
        let unread = |why: String| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{} does not read: {why}", marker.display()),
            )
        };
        let name = marker
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let word = name
            .strip_prefix(ENDED)
            .and_then(|rest| rest.strip_suffix(".json"))
            .unwrap_or_default();
        let outcome = Outcome::from_word(word)
            .ok_or_else(|| unread(format!("'{word}' is not how an update ends")))?;
        let bytes = fs::read(marker).map_err(|error| unread(error.to_string()))?;
        let pending: Pending =
            serde_json::from_slice(&bytes).map_err(|error| unread(error.to_string()))?;
        let modified = fs::metadata(marker)?.modified()?;
        let ms = modified
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |since| {
                i64::try_from(since.as_millis()).unwrap_or(i64::MAX)
            });
        let last = Last {
            outcome: outcome.word().to_string(),
            release: pending.to,
            finished_at: time::written(ms),
            reason: (outcome != Outcome::Succeeded).then(|| UNWRITTEN_REASON.to_string()),
            attempt: pending.attempt,
        };
        Ok((last, modified))
    }

    fn newest_marked(&self) -> io::Result<Marked> {
        let mut marked = Marked {
            newest: None,
            read: Vec::new(),
            unread: Vec::new(),
        };
        for marker in self.markers()? {
            let (last, modified) = match self.marked_ending(&marker) {
                Ok(read) => read,
                Err(error) => {
                    marked.unread.push(error.to_string());
                    continue;
                }
            };
            if marked
                .newest
                .as_ref()
                .is_none_or(|newest| later_or_same(&last.finished_at, &newest.finished_at))
            {
                marked.newest = Some(last);
            }
            marked.read.push((marker, modified));
        }
        Ok(marked)
    }

    /// Whether an `ended-<outcome>.json` is left, read or not.
    pub fn marked(&self) -> io::Result<bool> {
        Ok(!self.markers()?.is_empty())
    }

    pub fn unreadable_markers(&self) -> io::Result<Vec<PathBuf>> {
        Ok(self
            .markers()?
            .into_iter()
            .filter(|marker| self.marked_ending(marker).is_err())
            .collect())
    }

    /// Writes the newest marker to `last.json` unless `last.json` reads and is later, then removes
    /// every marker that read. Errs naming each marker that does not read, which stays.
    pub fn unmark(&self) -> io::Result<()> {
        // Every retry writes through the same partial file.
        let _one = UNMARKING.lock().unwrap_or_else(PoisonError::into_inner);
        let marked = self.newest_marked()?;
        if let Some(newest) = marked.newest {
            let written = self.read::<Last>(LAST).ok().flatten();
            if written
                .as_ref()
                .is_none_or(|written| later_or_same(&newest.finished_at, &written.finished_at))
            {
                let text = serde_json::to_string(&newest).map_err(io::Error::other)?;
                self.write(LAST, &text)?;
            }
            for (marker, modified) in marked.read {
                // A marker made since it was read is a later ending, and stays.
                if fs::metadata(&marker).and_then(|now| now.modified()).ok() == Some(modified) {
                    remove_if_there(&marker)?;
                }
            }
            sync_folder(&self.0)?;
        }
        match marked.unread.is_empty() {
            true => Ok(()),
            false => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                marked.unread.join("; "),
            )),
        }
    }

    /// Keeps how `pending`'s update ended and removes its record, or renames the record to the
    /// `ended-<outcome>.json` marker when the outcome cannot be written: a rename needs no room.
    pub fn close(
        &self,
        at: &str,
        outcome: Outcome,
        pending: &Pending,
        reason: Option<String>,
    ) -> Closed {
        self.close_with(at, outcome, pending, reason, Folder::clear_pending)
    }

    fn close_with(
        &self,
        at: &str,
        outcome: Outcome,
        pending: &Pending,
        reason: Option<String>,
        clear: impl FnOnce(&Folder) -> io::Result<()>,
    ) -> Closed {
        // Never the other way round: between the two, `last` would be an earlier update's.
        let kept = self.end_or_mark(at, outcome, pending, reason, |record, marker| {
            fs::rename(record, marker)
        });
        let cleared = match kept {
            Ending::Marked(_) => self.clear_upgrade().or(Ok(())),
            // Not only when written: a record left with no outcome reads as an update that never settled.
            Ending::Written | Ending::Lost { .. } => clear(self),
        };
        Closed { kept, cleared }
    }

    pub fn supervisor_lock(&self) -> io::Result<File> {
        self.make()?;
        File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(PRIVATE_FILE)
            .open(self.0.join(SUPERVISOR))
    }
}

pub fn sync_folder(folder: &Path) -> io::Result<()> {
    File::open(folder)?.sync_all()
}

/// Some file systems and Linux's `protected_hardlinks` refuse the link, so a copy stands in.
pub fn keep_aside(
    live: &Path,
    kept: &Path,
    link: impl Fn(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    match fs::remove_file(kept) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    if link(live, kept).is_ok() {
        return Ok(());
    }
    fs::copy(live, kept)?;
    fs::set_permissions(kept, fs::Permissions::from_mode(0o755))?;
    File::open(kept)?.sync_all()
}

/// Puts `.marfa.next` in place as `marfa`, keeping the old `marfa` beside it.
/// Nothing to do when it is already in place.
pub fn finish_swap(programs: &Path) -> io::Result<()> {
    let next = next_marfa(programs);
    if !next.exists() {
        return Ok(());
    }
    let live = programs.join(MARFA);
    keep_aside(&live, &previous_of(programs, MARFA), |from, to| {
        fs::hard_link(from, to)
    })?;
    fs::rename(&next, &live)?;
    sync_folder(programs)
}

/// Puts the old `marfa-server` back, and the old `marfa` too where `marfa` was replaced, and
/// drops a `.marfa.next` that waited.
pub fn put_back(programs: &Path, marfa_replaced: bool) -> io::Result<()> {
    let names: &[&str] = if marfa_replaced {
        &[SERVER, MARFA]
    } else {
        &[SERVER]
    };
    if let Some(missing) = names
        .iter()
        .map(|name| previous_of(programs, name))
        .find(|kept| !kept.is_file())
    {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{} is missing", missing.display()),
        ));
    }
    for name in names {
        fs::rename(previous_of(programs, name), programs.join(name))?;
    }
    match fs::remove_file(next_marfa(programs)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    sync_folder(programs)
}

#[derive(Debug)]
pub struct Ran {
    pub status: ExitStatus,
    pub stdout: String,
    pub stderr: String,
}

/// Runs `command` for at most `limit`, killing it after that with a `TimedOut` error. A
/// program that leaves its output open to a process of its own still answers in time.
pub fn run_within(mut command: Command, limit: Duration) -> io::Result<Ran> {
    let began = Instant::now();
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let read = |from: Option<Box<dyn Read + Send>>| {
        let (said, heard) = mpsc::channel();
        if let Some(from) = from {
            std::thread::spawn(move || {
                let mut kept = Vec::new();
                let mut from = from;
                let _ = (&mut from).take(SAID_BYTES).read_to_end(&mut kept);
                let _ = io::copy(&mut from, &mut io::sink());
                let _ = said.send(String::from_utf8_lossy(&kept).into_owned());
            });
        }
        heard
    };
    let stdout = read(
        child
            .stdout
            .take()
            .map(|out| Box::new(out) as Box<dyn Read + Send>),
    );
    let stderr = read(
        child
            .stderr
            .take()
            .map(|err| Box::new(err) as Box<dyn Read + Send>),
    );
    let timed_out = || io::Error::new(io::ErrorKind::TimedOut, "it did not answer in time");
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if began.elapsed() >= limit {
            let _ = child.kill();
            let _ = child.wait();
            return Err(timed_out());
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let heard = |from: mpsc::Receiver<String>| {
        from.recv_timeout(limit.saturating_sub(began.elapsed()))
            .unwrap_or_default()
    };
    Ok(Ran {
        status,
        stdout: heard(stdout),
        stderr: heard(stderr),
    })
}

/// The release a program reports with `--version`: the last word it prints.
pub fn release_of(program: &Path, limit: Duration) -> Result<String, String> {
    let mut command = Command::new(program);
    command.arg("--version");
    let ran = run_within(command, limit).map_err(|error| {
        format!(
            "{} could not be asked its release: {error}",
            program.display()
        )
    })?;
    ran.stdout
        .split_whitespace()
        .last()
        .filter(|_| ran.status.success())
        .map(str::to_string)
        .ok_or_else(|| format!("{} did not say which release it is", program.display()))
}

/// Why release `pending.from` cannot run again, or `None` when it can: its server, kept aside,
/// must open `database` as it stands now at the schema it had before the swap. `environment`
/// adds to this process's own, as the server is started with it.
pub fn cannot_put_back(
    pending: &Pending,
    database: &Path,
    environment: &[(String, String)],
) -> Option<String> {
    let old = previous_of(&pending.programs, SERVER);
    if !old.is_file() {
        return Some(format!("{} is missing", old.display()));
    }
    let mut command = Command::new(&old);
    command
        .arg("--can-open")
        .arg(database)
        .envs(environment.iter().map(|(name, value)| (name, value)));
    let from = &pending.from;
    let ran = match run_within(command, ASK_LIMIT) {
        Ok(ran) => ran,
        Err(error) if error.kind() == io::ErrorKind::TimedOut => {
            return Some(format!(
                "release {from} did not say within {} seconds whether it opens the database",
                ASK_LIMIT.as_secs()
            ));
        }
        Err(error) => return Some(format!("release {from} could not be asked: {error}")),
    };
    if !ran.status.success() {
        let said = ran.stderr.trim();
        return Some(match said.is_empty() {
            true => format!("release {from} will not open the database"),
            false => format!("release {from} will not open the database: {said}"),
        });
    }
    #[derive(Deserialize)]
    struct Said {
        schema: Option<u32>,
    }
    let text = |schema: Option<u32>| schema.map_or_else(|| "none".to_string(), |s| s.to_string());
    match serde_json::from_str::<Said>(ran.stdout.trim()) {
        Ok(said) if said.schema == pending.schema => None,
        Ok(said) => Some(format!(
            "release {} has changed the database's schema from {} to {}",
            pending.to,
            text(pending.schema),
            text(said.schema)
        )),
        Err(_) => Some(format!(
            "release {from} answered about the database in words that do not read"
        )),
    }
}

pub fn release_record(database: &Path) -> PathBuf {
    let mut path = database.as_os_str().to_owned();
    path.push(".release");
    PathBuf::from(path)
}

/// The release [`release_record`] names, or `None` when no server that keeps it has served on `database`.
pub fn served_release(database: &Path) -> io::Result<Option<String>> {
    let path = release_record(database);
    let mut text = String::new();
    match File::open(&path) {
        Ok(file) => file.take(RELEASE_BYTES + 1).read_to_string(&mut text)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let release = text.trim_end_matches('\n');
    if text.len() as u64 > RELEASE_BYTES || !names_a_release(release) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} does not name a release", path.display()),
        ));
    }
    Ok(Some(release.to_string()))
}

const RELEASE_BYTES: u64 = 64;

/// Whether `text` reads as a release: short, and safe to put in a command an owner is told to run.
pub fn names_a_release(text: &str) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '+');
    !text.is_empty() && text.len() as u64 <= RELEASE_BYTES && text.chars().all(plain)
}

/// Names `release` in [`release_record`], whole or not at all.
pub fn keep_served_release(database: &Path, release: &str) -> io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    let path = release_record(database);
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".partial");
    let temporary = PathBuf::from(temporary);
    match fs::remove_file(&temporary) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)?;
    file.write_all(format!("{release}\n").as_bytes())?;
    file.sync_all()?;
    fs::rename(&temporary, &path)?;
    sync_folder(
        path.parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new(".")),
    )
}

pub fn drop_next(programs: &Path) -> io::Result<()> {
    match fs::remove_file(next_marfa(programs)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: &str = "2030-01-02T03:04:05.678Z";

    fn scratch(name: &str) -> (PathBuf, Folder) {
        let dir = std::env::temp_dir().join(format!("marfa-record-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("bin")).unwrap();
        let folder = Folder::beside(&dir.join("data/marfa.db"));
        (dir, folder)
    }

    fn pending(bin: &Path) -> Pending {
        Pending {
            from: "0.0.74".into(),
            to: "0.0.75".into(),
            schema: Some(1),
            starts: 0,
            programs: bin.to_path_buf(),
            attempt: Some("second".into()),
            limit_ended: None,
        }
    }

    #[test]
    fn the_record_reads_what_was_kept_and_a_missing_one_reads_as_none() {
        let (dir, record) = scratch("kept");
        assert_eq!(record.path(), dir.join("data/update"));
        assert_eq!(record.pending().unwrap(), None);
        assert_eq!(record.last().unwrap(), None);
        let kept = pending(&dir.join("bin"));
        record.keep_pending(&kept).unwrap();
        assert_eq!(record.pending().unwrap(), Some(kept.clone()));
        record.clear_pending().unwrap();
        record.clear_pending().unwrap();
        assert_eq!(record.pending().unwrap(), None);
        record
            .end(
                AT,
                Outcome::RolledBack,
                "0.0.75",
                Some("why".into()),
                kept.attempt.as_deref(),
            )
            .unwrap();
        let last = record.last().unwrap().unwrap();
        assert_eq!(
            (
                last.outcome.as_str(),
                last.release.as_str(),
                last.finished_at.as_str()
            ),
            ("rolled_back", "0.0.75", AT)
        );
        assert!(last.ends(&kept));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_record_its_folders_and_its_lock_are_private_to_this_account() {
        let (dir, record) = scratch("private");
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let _lock = record.supervisor_lock().unwrap();
        record.keep_pending(&pending(&dir.join("bin"))).unwrap();
        record.mark_upgrade(Upgrade::Began).unwrap();
        record
            .end(AT, Outcome::Succeeded, "0.0.75", None, None)
            .unwrap();
        let data = dir.join("data");
        assert_eq!((mode(&data), mode(record.path())), (0o700, 0o700));
        for file in [SUPERVISOR, PENDING, UPGRADE, LAST] {
            assert_eq!(mode(&record.path().join(file)), 0o600, "{file}");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn closing_an_update_keeps_its_outcome_before_its_record_goes() {
        let (dir, record) = scratch("close-order");
        record.keep_pending(&pending(&dir.join("bin"))).unwrap();
        let mut at_removal = None;
        let closed = record.close_with(
            AT,
            Outcome::Succeeded,
            &pending(&dir.join("bin")),
            None,
            |record| {
                at_removal = record.last().unwrap();
                record.clear_pending()
            },
        );
        assert!(matches!(closed.kept, Ending::Written), "{:?}", closed.kept);
        closed.cleared.unwrap();
        assert_eq!(at_removal.expect("no outcome yet").outcome, "succeeded");
        assert_eq!(record.pending().unwrap(), None);
        let _ = fs::remove_dir_all(&dir);
    }

    fn unwritable(record: &Folder, name: &str) {
        fs::create_dir_all(record.path().join(format!("{name}.partial"))).unwrap();
    }

    fn writable(record: &Folder, name: &str) {
        fs::remove_dir(record.path().join(format!("{name}.partial"))).unwrap();
    }

    fn marker(record: &Folder, outcome: &str) -> PathBuf {
        record.path().join(format!("ended-{outcome}.json"))
    }

    #[test]
    fn an_outcome_that_cannot_be_written_marks_the_record_as_ended_and_reads_as_the_last() {
        let (dir, record) = scratch("close-marked");
        let kept = pending(&dir.join("bin"));
        record.keep_pending(&kept).unwrap();
        record.mark_upgrade(Upgrade::Ended).unwrap();
        unwritable(&record, LAST);
        // Stands in for a full disk: nothing more can be written to the folder.
        unwritable(&record, PENDING);
        let closed = record.close(AT, Outcome::RolledBack, &kept, Some("why".into()));
        assert!(
            matches!(closed.kept, Ending::Marked(_)),
            "{:?}",
            closed.kept
        );
        closed.cleared.unwrap();
        assert_eq!(record.pending().unwrap(), None);
        assert_eq!(record.upgrade().unwrap(), None);
        assert!(marker(&record, "rolled_back").is_file());
        assert!(!record.path().join(LAST).exists(), "the witness");
        let last = record.last().unwrap().unwrap();
        assert_eq!(
            (
                last.outcome.as_str(),
                last.release.as_str(),
                last.finished_at.as_str()
            ),
            ("rolled_back", "0.0.75", AT)
        );
        assert!(last.ends(&kept));
        assert!(record.marked().unwrap());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_kept_record_whose_outcome_cannot_be_written_stays_and_is_marked_as_ended() {
        let (dir, record) = scratch("end-marked");
        let kept = pending(&dir.join("bin"));
        record.keep_pending(&kept).unwrap();
        unwritable(&record, LAST);
        let ending = record.end_keeping(AT, Outcome::Failed, &kept, Some("why".into()));
        assert!(matches!(ending, Ending::Marked(_)), "{ending:?}");
        assert_eq!(record.pending().unwrap(), Some(kept.clone()));
        let last = record.last().unwrap().unwrap();
        assert_eq!(
            (last.outcome.as_str(), last.finished_at.as_str()),
            ("failed", AT)
        );
        assert!(last.ends(&kept));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_marked_outcome_is_written_once_it_can_be_and_only_then_its_marker_goes() {
        let (dir, record) = scratch("unmark");
        let kept = pending(&dir.join("bin"));
        record.keep_pending(&kept).unwrap();
        unwritable(&record, LAST);
        record.close(AT, Outcome::Succeeded, &kept, None);
        assert!(record.unmark().is_err());
        assert!(marker(&record, "succeeded").is_file());
        writable(&record, LAST);
        record.unmark().unwrap();
        assert!(!record.marked().unwrap());
        let written: Last = record.read(LAST).unwrap().unwrap();
        assert_eq!(
            (written.outcome.as_str(), written.finished_at.as_str()),
            ("succeeded", AT)
        );
        assert_eq!(written.attempt.as_deref(), Some("second"));
        record.unmark().unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_outcome_written_after_a_marker_is_not_replaced_by_it() {
        let (dir, record) = scratch("marker-older");
        let kept = pending(&dir.join("bin"));
        record.keep_pending(&kept).unwrap();
        unwritable(&record, LAST);
        record.end_keeping(AT, Outcome::Failed, &kept, None);
        writable(&record, LAST);
        let later = "2030-01-02T04:00:00.000Z";
        let closed = record.close(later, Outcome::Succeeded, &kept, None);
        assert!(matches!(closed.kept, Ending::Written), "{:?}", closed.kept);
        assert!(marker(&record, "failed").is_file(), "the witness");
        assert_eq!(record.last().unwrap().unwrap().outcome, "succeeded");
        record.unmark().unwrap();
        assert!(!record.marked().unwrap());
        let last = record.last().unwrap().unwrap();
        assert_eq!(
            (last.outcome.as_str(), last.finished_at.as_str()),
            ("succeeded", later)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_newest_of_two_markers_is_the_last_outcome_and_both_go_once_it_is_written() {
        let (dir, record) = scratch("two-markers");
        let kept = pending(&dir.join("bin"));
        record
            .end(AT, Outcome::Succeeded, "0.0.70", None, None)
            .unwrap();
        unwritable(&record, LAST);
        record.keep_pending(&kept).unwrap();
        record.end_keeping(AT, Outcome::Failed, &kept, None);
        // A record written since has a file of its own, apart from the marker.
        record.keep_pending(&kept).unwrap();
        let later = "2030-01-02T04:00:00.000Z";
        record.close(later, Outcome::RolledBack, &kept, None);
        assert!(marker(&record, "failed").is_file() && marker(&record, "rolled_back").is_file());
        let last = record.last().unwrap().unwrap();
        assert_eq!(
            (last.outcome.as_str(), last.finished_at.as_str()),
            ("rolled_back", later)
        );
        writable(&record, LAST);
        record.unmark().unwrap();
        assert!(!marker(&record, "failed").exists() && !marker(&record, "rolled_back").exists());
        assert_eq!(record.last().unwrap().unwrap().outcome, "rolled_back");
        let _ = fs::remove_dir_all(&dir);
    }

    fn marked_at(record: &Folder, outcome: &str, kept: &Pending, at: &str) -> PathBuf {
        let path = marker(record, outcome);
        fs::write(&path, serde_json::to_string(kept).unwrap()).unwrap();
        let ms = u64::try_from(time::read(at).unwrap()).unwrap();
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(SystemTime::UNIX_EPOCH + Duration::from_millis(ms))
            .unwrap();
        path
    }

    fn modified_at(path: &Path) -> String {
        let since = fs::metadata(path)
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap();
        time::written(i64::try_from(since.as_millis()).unwrap())
    }

    #[test]
    fn a_marker_that_names_no_outcome_or_does_not_read_is_skipped_and_named_by_the_retry() {
        let (dir, record) = scratch("marker-unread");
        let kept = pending(&dir.join("bin"));
        let earlier = "2030-01-01T00:00:00.000Z";
        record
            .end(earlier, Outcome::Succeeded, "0.0.74", None, None)
            .unwrap();
        let unknown = marker(&record, "cancelled");
        fs::write(&unknown, serde_json::to_string(&kept).unwrap()).unwrap();
        let broken = marker(&record, "succeeded");
        fs::write(&broken, "{\"from\":").unwrap();
        let last = record.last().unwrap().unwrap();
        assert_eq!(
            (last.release.as_str(), last.finished_at.as_str()),
            ("0.0.74", earlier)
        );
        assert_eq!(
            record.unreadable_markers().unwrap(),
            vec![unknown.clone(), broken.clone()]
        );

        marked_at(&record, "failed", &kept, AT);
        let last = record.last().unwrap().unwrap();
        assert_eq!(
            (last.outcome.as_str(), last.finished_at.as_str()),
            ("failed", AT)
        );
        let error = record.unmark().unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        let said = error.to_string();
        assert!(
            said.contains("ended-cancelled.json") && said.contains("ended-succeeded.json"),
            "{said}"
        );
        let written: Last = record.read(LAST).unwrap().unwrap();
        assert_eq!(
            (written.outcome.as_str(), written.finished_at.as_str()),
            ("failed", AT)
        );
        assert!(!marker(&record, "failed").exists());
        assert!(
            unknown.exists() && broken.exists(),
            "a marker that does not read is never removed"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_last_outcome_that_does_not_read_gives_way_to_a_marker() {
        let (dir, record) = scratch("last-unread");
        let kept = pending(&dir.join("bin"));
        fs::create_dir_all(record.path()).unwrap();
        fs::write(record.path().join(LAST), "not a record").unwrap();
        assert!(record.last().is_err(), "the witness");
        marked_at(&record, "succeeded", &kept, AT);
        let last = record.last().unwrap().unwrap();
        assert_eq!(
            (last.outcome.as_str(), last.finished_at.as_str()),
            ("succeeded", AT)
        );
        record.unmark().unwrap();
        assert!(!record.marked().unwrap());
        let written: Last = record.read(LAST).unwrap().unwrap();
        assert_eq!(
            (written.outcome.as_str(), written.finished_at.as_str()),
            ("succeeded", AT)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_kept_record_closed_with_the_outcome_it_was_marked_with_goes() {
        let (dir, record) = scratch("close-same-marker");
        let kept = pending(&dir.join("bin"));
        record.keep_pending(&kept).unwrap();
        unwritable(&record, LAST);
        record.end_keeping(AT, Outcome::Failed, &kept, None);
        let later = "2030-01-02T04:00:00.000Z";
        let closed = record.close(later, Outcome::Failed, &kept, None);
        assert!(
            matches!(closed.kept, Ending::Marked(_)),
            "{:?}",
            closed.kept
        );
        closed.cleared.unwrap();
        assert_eq!(record.pending().unwrap(), None);
        assert_eq!(record.last().unwrap().unwrap().finished_at, later);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_later_ending_never_moves_the_time_of_an_earlier_marker() {
        let (dir, record) = scratch("marker-time");
        let kept = pending(&dir.join("bin"));
        record.keep_pending(&kept).unwrap();
        unwritable(&record, LAST);
        record.end_keeping(AT, Outcome::Failed, &kept, None);
        assert_eq!(modified_at(&marker(&record, "failed")), AT, "the witness");
        let later = "2030-01-02T04:00:00.000Z";
        record.close(later, Outcome::RolledBack, &kept, None);
        let earlier = marker(&record, "failed");
        assert!(
            !earlier.exists() || modified_at(&earlier) == AT,
            "the earlier marker reads {}",
            modified_at(&earlier)
        );
        let last = record.last().unwrap().unwrap();
        assert_eq!(
            (last.outcome.as_str(), last.finished_at.as_str()),
            ("rolled_back", later)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn markers_retried_at_once_from_many_threads_are_written_once_without_an_error() {
        let (dir, record) = scratch("unmark-race");
        let kept = pending(&dir.join("bin"));
        fs::create_dir_all(record.path()).unwrap();
        for round in 0..100 {
            marked_at(&record, "succeeded", &kept, AT);
            let gate = std::sync::Barrier::new(8);
            let failed = std::thread::scope(|scope| {
                let tries: Vec<_> = (0..8)
                    .map(|_| {
                        scope.spawn(|| {
                            gate.wait();
                            record.unmark()
                        })
                    })
                    .collect();
                tries
                    .into_iter()
                    .filter_map(|tried| tried.join().unwrap().err())
                    .map(|error| error.to_string())
                    .collect::<Vec<_>>()
            });
            assert!(failed.is_empty(), "round {round}: {failed:?}");
            assert!(!record.marked().unwrap());
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_record_that_cannot_be_marked_either_is_still_removed() {
        let (dir, record) = scratch("close-lost");
        let kept = pending(&dir.join("bin"));
        record.keep_pending(&kept).unwrap();
        unwritable(&record, LAST);
        fs::create_dir_all(marker(&record, "succeeded").join("in-the-way")).unwrap();
        let closed = record.close(AT, Outcome::Succeeded, &kept, None);
        assert!(
            matches!(closed.kept, Ending::Lost { .. }),
            "{:?}",
            closed.kept
        );
        closed.cleared.unwrap();
        assert_eq!(record.pending().unwrap(), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_record_of_another_update_is_never_marked_as_this_one_ending() {
        let (dir, record) = scratch("mark-other");
        let kept = pending(&dir.join("bin"));
        record.keep_pending(&kept).unwrap();
        unwritable(&record, LAST);
        let other = Pending {
            attempt: Some("third".into()),
            ..kept.clone()
        };
        let ending = record.end_keeping(AT, Outcome::Failed, &other, None);
        assert!(matches!(ending, Ending::Lost { .. }), "{ending:?}");
        assert!(!record.marked().unwrap());
        assert_eq!(record.pending().unwrap(), Some(kept));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_partial_write_left_behind_is_replaced_and_never_followed() {
        let (dir, record) = scratch("partial");
        fs::create_dir_all(record.path()).unwrap();
        let elsewhere = dir.join("elsewhere");
        fs::write(&elsewhere, "not the record's").unwrap();
        std::os::unix::fs::symlink(&elsewhere, record.path().join("last.json.partial")).unwrap();
        record
            .end(AT, Outcome::Failed, "0.0.75", None, None)
            .unwrap();
        assert_eq!(fs::read_to_string(&elsewhere).unwrap(), "not the record's");
        assert_eq!(record.last().unwrap().unwrap().outcome, "failed");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_outcome_ends_only_its_own_attempt() {
        let bin = PathBuf::from("/bin");
        let this = pending(&bin);
        let last = |attempt: Option<&str>, release: &str| Last {
            outcome: "rolled_back".into(),
            release: release.into(),
            finished_at: AT.into(),
            reason: None,
            attempt: attempt.map(str::to_string),
        };
        assert!(last(Some("second"), "0.0.75").ends(&this), "the witness");
        assert!(!last(Some("first"), "0.0.75").ends(&this));
        assert!(!last(None, "0.0.75").ends(&this));
        assert!(!last(Some("second"), "0.0.76").ends(&this));
        let unnamed = Pending {
            attempt: None,
            ..this
        };
        assert!(!last(None, "0.0.75").ends(&unnamed));
    }

    #[test]
    fn a_record_kept_without_an_attempt_reads_as_none() {
        let (dir, record) = scratch("no-attempt");
        fs::create_dir_all(record.path()).unwrap();
        fs::write(
            record.path().join(PENDING),
            r#"{"from":"0.0.74","to":"0.0.75","schema":1,"starts":1,"programs":"/bin"}"#,
        )
        .unwrap();
        assert_eq!(record.pending().unwrap().unwrap().attempt, None);
        let _ = fs::remove_dir_all(&dir);
    }

    fn shell(script: &str) -> Command {
        let mut command = Command::new("/bin/sh");
        command.arg("-c").arg(script);
        command
    }

    #[test]
    fn a_program_run_within_a_limit_gives_its_status_and_what_it_said() {
        let ran = run_within(shell("echo out; echo err >&2; exit 3"), ASK_LIMIT).unwrap();
        assert_eq!(ran.status.code(), Some(3));
        assert_eq!(
            (ran.stdout.as_str(), ran.stderr.as_str()),
            ("out\n", "err\n")
        );
    }

    #[test]
    fn a_program_that_does_not_answer_in_time_is_ended() {
        let began = Instant::now();
        let error = run_within(shell("exec sleep 30"), Duration::from_millis(300)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(began.elapsed() < Duration::from_secs(5));

        let began = Instant::now();
        let ran = run_within(shell("sleep 3 & exit 0"), Duration::from_millis(500)).unwrap();
        assert!(ran.status.success());
        assert!(
            began.elapsed() < Duration::from_secs(2),
            "a process left holding its output does not hold up the answer"
        );
    }

    #[test]
    fn the_release_is_the_last_word_a_program_prints_and_only_when_it_succeeds() {
        let dir = std::env::temp_dir().join(format!("marfa-record-{}-release", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let program = |name: &str, body: &str| {
            let path = dir.join(name);
            fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        let limit = Duration::from_millis(500);
        assert_eq!(
            release_of(&program("says", "echo marfa-server 0.0.70"), limit).unwrap(),
            "0.0.70"
        );
        assert!(release_of(&program("silent", "exit 0"), limit).is_err());
        assert!(release_of(&program("fails", "echo marfa-server 0.0.70; exit 1"), limit).is_err());
        let hangs = release_of(&program("hangs", "exec sleep 30"), limit).unwrap_err();
        assert!(hangs.contains("in time"), "{hangs}");
        assert!(release_of(&dir.join("absent"), limit).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_old_release_comes_back_only_when_its_server_opens_the_database_at_the_old_schema() {
        let (dir, _) = scratch("can-open");
        let bin = dir.join("bin");
        let pending = pending(&bin);
        let database = dir.join("data/marfa.db");
        let environment = [("MARFA_ASKED".to_string(), "yes".to_string())];
        let old = |body: &str| {
            let path = previous_of(&bin, SERVER);
            fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        };
        let asked = || cannot_put_back(&pending, &database, &environment);
        let missing = asked().unwrap();
        assert!(missing.contains("is missing"), "{missing}");
        let opens = |schema: &str| {
            format!(
                r#"[ "$1" = --can-open ] && [ "$2" = "{}" ] && [ "$MARFA_ASKED" = yes ] || exit 9
echo '{{"schema":{schema},"standing":"current"}}'"#,
                database.display()
            )
        };
        old(&opens("1"));
        assert_eq!(asked(), None, "the witness");
        old(&opens("2"));
        let moved = asked().unwrap();
        assert!(moved.contains("schema from 1 to 2"), "{moved}");
        old("echo 'the database is newer' >&2; exit 78");
        let refused = asked().unwrap();
        assert!(
            refused.contains("0.0.74 will not open the database: the database is newer"),
            "{refused}"
        );
        old("echo something else");
        assert!(asked().unwrap().contains("do not read"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_upgrade_mark_reads_as_kept_and_goes_with_the_record() {
        let (dir, record) = scratch("upgrade");
        assert_eq!(record.upgrade().unwrap(), None);
        record.clear_upgrade().unwrap();
        record.mark_upgrade(Upgrade::Began).unwrap();
        assert_eq!(record.upgrade().unwrap(), Some(Upgrade::Began));
        record.mark_upgrade(Upgrade::Ended).unwrap();
        assert_eq!(record.upgrade().unwrap(), Some(Upgrade::Ended));
        record.clear_upgrade().unwrap();
        assert_eq!(record.upgrade().unwrap(), None);
        record.mark_upgrade(Upgrade::Began).unwrap();
        record.keep_pending(&pending(&dir.join("bin"))).unwrap();
        record.clear_pending().unwrap();
        assert_eq!(record.upgrade().unwrap(), None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_record_that_does_not_read_is_an_error_and_not_nothing() {
        let (dir, record) = scratch("unreadable");
        fs::create_dir_all(record.path()).unwrap();
        fs::write(record.path().join(PENDING), "{\"from\":").unwrap();
        let error = record.pending().unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("pending.json"), "{error}");
        let _ = fs::remove_dir_all(&dir);
    }

    fn programs(dir: &Path) -> PathBuf {
        let bin = dir.join("bin");
        for (name, text) in [
            (SERVER, "new server"),
            (MARFA, "old marfa"),
            (".marfa-server.previous", "old server"),
            (".marfa.next", "new marfa"),
        ] {
            fs::write(bin.join(name), text).unwrap();
        }
        bin
    }

    fn text(path: PathBuf) -> String {
        fs::read_to_string(path).unwrap()
    }

    #[test]
    fn finishing_the_swap_puts_the_new_marfa_in_place_and_keeps_the_old_one() {
        let (dir, _) = scratch("finish");
        let bin = programs(&dir);
        fs::write(previous_of(&bin, MARFA), "a copy from an earlier update").unwrap();
        finish_swap(&bin).unwrap();
        assert_eq!(text(bin.join(MARFA)), "new marfa");
        assert_eq!(text(previous_of(&bin, MARFA)), "old marfa");
        assert!(!next_marfa(&bin).exists());
        finish_swap(&bin).unwrap();
        assert_eq!(
            text(previous_of(&bin, MARFA)),
            "old marfa",
            "a second finish changes nothing"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn putting_back_restores_the_server_and_drops_the_waiting_marfa() {
        let (dir, _) = scratch("back");
        let bin = programs(&dir);
        fs::write(previous_of(&bin, MARFA), "a copy from an earlier update").unwrap();
        put_back(&bin, false).unwrap();
        assert_eq!(text(bin.join(SERVER)), "old server");
        assert_eq!(
            text(bin.join(MARFA)),
            "old marfa",
            "a marfa that was never replaced is left alone"
        );
        assert!(!next_marfa(&bin).exists());
        assert!(!previous_of(&bin, SERVER).exists());

        let bin = programs(&dir);
        finish_swap(&bin).unwrap();
        put_back(&bin, true).unwrap();
        assert_eq!(text(bin.join(SERVER)), "old server");
        assert_eq!(text(bin.join(MARFA)), "old marfa");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn putting_back_with_no_old_server_kept_says_so() {
        let (dir, _) = scratch("nothing-kept");
        let bin = programs(&dir);
        fs::remove_file(previous_of(&bin, SERVER)).unwrap();
        let error = put_back(&bin, false).unwrap_err();
        assert!(
            error.to_string().contains(".marfa-server.previous"),
            "{error}"
        );
        assert_eq!(text(bin.join(SERVER)), "new server");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_release_served_is_kept_whole_beside_the_database_and_read_back() {
        let (dir, _) = scratch("served");
        let database = dir.join("data/marfa.db");
        fs::create_dir_all(dir.join("data")).unwrap();
        assert_eq!(release_record(&database), dir.join("data/marfa.db.release"));
        assert_eq!(served_release(&database).unwrap(), None);
        keep_served_release(&database, "0.0.85").unwrap();
        keep_served_release(&database, "0.0.86").unwrap();
        assert_eq!(
            served_release(&database).unwrap().as_deref(),
            Some("0.0.86")
        );
        assert_eq!(text(release_record(&database)), "0.0.86\n");
        assert!(!dir.join("data/marfa.db.release.partial").exists());
        // A partial file a crash left is replaced, not appended to.
        fs::write(dir.join("data/marfa.db.release.partial"), "0.0.8").unwrap();
        keep_served_release(&database, "0.0.87").unwrap();
        assert_eq!(
            served_release(&database).unwrap().as_deref(),
            Some("0.0.87")
        );
        for unreadable in ["", "\n", "0.0.86\n0.0.87\n", "0.0.86 or so\n"] {
            fs::write(release_record(&database), unreadable).unwrap();
            let error = served_release(&database).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData, "{unreadable:?}");
        }
        fs::write(release_record(&database), "9".repeat(100)).unwrap();
        assert!(served_release(&database).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
