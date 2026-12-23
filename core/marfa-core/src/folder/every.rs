use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{Scope, ScopedJoinHandle};
use std::time::{Duration, Instant};

use super::away::{self, Away, Seen};
use super::registry::Registry;
use super::watch::{AddAgain, WatchEnd, WatchError, WatchEvent};
use super::watch_record::{Observed, WatchRecord};
use super::{Folder, STATE_DIR, StorageCause, access, first, handover};
use crate::directory::Directory;
use crate::error::CoreError;
use crate::priority::{inheriting, lowered};
use crate::{Core, store};

const REREAD: Duration = Duration::from_secs(2);

pub(super) const RETRY_UNOPENED: Duration = Duration::from_secs(5);

const RETRY_ENDED: Duration = Duration::from_secs(60);

pub const RETRY_HANDED: Duration = Duration::from_secs(1);
pub(super) const RETRY_MISSING_MOST: Duration = Duration::from_secs(300);

const RECOVERED: Duration = Duration::from_secs(10);

const POLL: Duration = Duration::from_millis(100);

pub const HANDED_OVER: &str = "handed_over";

pub const PAUSED: &str = "paused";

/// A listed folder whose directory cannot be found; not an error code.
pub const MISSING: &str = "missing";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unwatched {
    /// The error code, such as `first_sync_waiting`, `unauthorized` or `instance_changed`,
    /// `watch` where the watch itself failed, [`MACOS_ASKING`](super::MACOS_ASKING) or
    /// [`MACOS_REFUSED`](super::MACOS_REFUSED) where macOS keeps the directory from this program,
    /// or [`MISSING`] where its directory cannot be found.
    pub code: String,
    pub message: String,
}

impl Unwatched {
    pub fn of(error: &CoreError) -> Unwatched {
        Unwatched {
            code: error.code().to_string(),
            message: error.to_string(),
        }
    }

    fn ended<E>(error: WatchError<E>, dir: &Path, folder: &str) -> Result<Unwatched, E> {
        Ok(match error {
            WatchError::CredentialRefused(error) | WatchError::Core(error)
                if error.is_signed_out() =>
            {
                Unwatched {
                    code: error.code().to_string(),
                    message: format!(
                        "{error}; its watch stopped, and its edits wait here until a new sign-in is kept"
                    ),
                }
            }
            WatchError::CredentialRefused(error) => Unwatched {
                code: error.code().to_string(),
                message: format!(
                    "the server refused this folder's credential ({error}), so its watch stopped; its changes not yet sent wait until a working credential is kept"
                ),
            },
            WatchError::AddAgain {
                why: AddAgain::InstanceChanged,
                server,
            } => Unwatched {
                code: crate::http::INSTANCE_CHANGED.into(),
                message: super::watch::instance_changed_said(&server),
            },
            WatchError::AddAgain {
                why: AddAgain::ServerRestored,
                ..
            } => Unwatched::restored(dir, folder),
            WatchError::FollowEnded(error) => Unwatched {
                code: error.code().to_string(),
                message: format!("the server's changes stopped reaching this directory: {error}"),
            },
            WatchError::Unwatchable(message) => Unwatched {
                code: "watch".into(),
                message,
            },
            WatchError::Core(error) => Unwatched::of(&error),
            WatchError::Told(error) => return Err(error),
        })
    }

    pub fn restored(dir: &Path, folder: &str) -> Unwatched {
        Unwatched {
            code: crate::http::SERVER_RESTORED.into(),
            message: super::watch::server_restored_said(dir, folder),
        }
    }

    pub fn handed_over() -> Unwatched {
        Unwatched {
            code: HANDED_OVER.into(),
            message:
                "a command asked for this folder; it is watched again once that command lets it go"
                    .into(),
        }
    }

    pub fn paused() -> Unwatched {
        Unwatched {
            code: PAUSED.into(),
            message:
                "this directory's sync is paused; it is watched once `folders resume` lets it go on"
                    .into(),
        }
    }

    fn fault() -> Unwatched {
        Unwatched::of(&CoreError::Fault(
            "the watch of this folder ended in a fault".into(),
        ))
    }
}

/// What a watch over every listed folder tells its caller. Each folder's own
/// events, and the start of its watch, are told on that folder's thread.
#[derive(Debug)]
pub enum Every<'a, F = Folder> {
    /// The folder at `dir` is watched. A folder tried again after it could not
    /// be watched is said to be watched once its watch has lasted, or has
    /// something else to tell.
    Watching { dir: &'a Path },
    /// One of a watched folder's own events. Its `Watching` is told as
    /// [`Every::Watching`] instead.
    Folder {
        dir: &'a Path,
        folder: &'a F,
        event: WatchEvent,
    },
    /// The folder at `dir` is watched, and its directory is in cloud-synced or
    /// network storage, for `cause`. Told at every start of its watch, before
    /// anything else of that start, even where the start is held back from
    /// [`Every::Watching`].
    Storage {
        dir: &'a Path,
        cause: &'a StorageCause,
    },
    /// The folder at `dir` is not watched, for `reason`, and is tried again.
    /// Told once for as long as the reason stays the same.
    Unwatched {
        dir: &'a Path,
        reason: &'a Unwatched,
    },
    /// A command asked for the folder at `dir`, and its watch let it go. It
    /// is tried again every second, quietly while the command holds it.
    HandedOver { dir: &'a Path },
    /// The folder at `dir`, let go to a command, is watched again. Told in
    /// place of [`Every::Watching`].
    TakenBack { dir: &'a Path },
    /// The listed folders at `dirs` are not watched because their directories
    /// cannot be found, as a deleted directory or a volume that is away.
    ///
    /// Told once the set has settled, and again only when a folder joins it;
    /// each is tried again, less often the longer it stays away, and is not
    /// told as [`Every::Unwatched`].
    Missing { dirs: &'a [PathBuf] },
    /// The registry no longer lists the folder at `dir`, and its watch ended.
    Left { dir: &'a Path },
    /// The registry lists no folder. Told once each time it comes to.
    NoFolders,
    /// The registry cannot be read, for `Some` reason, and the folders watched
    /// go on as they are; or it reads again, for `None`. Told only when it
    /// changes.
    Registry(Option<&'a str>),
    /// The record of the watches that other programs on the machine read
    /// cannot be written, for `reason`, and the watches go on without it.
    /// Told once.
    Record { path: &'a Path, reason: &'a str },
}

/// What [`watch_every`] asks of its caller.
pub trait EveryFolder: Sync {
    type Error: Send;

    /// Opens the folder at `dir` with the server and credential it follows.
    /// `origin` is the server its copy was hydrated from, where it has been.
    fn open(&self, dir: &Path, origin: Option<&str>) -> Result<Folder, Unwatched>;

    /// An error ends the watch of every folder.
    fn tell(&self, event: Every<'_>) -> Result<(), Self::Error>;

    /// The folder's watch, opened at `dir`, ended for `reason`. Called at
    /// every end, though [`Every::Unwatched`] is told only when the reason
    /// changes, so what decides the next open is kept even when nothing is
    /// said.
    fn ended(&self, dir: &Path, reason: &Unwatched);
}

/// Keeps every folder `registry` lists in step until `stop` is raised, one
/// watch thread each, and records each watch in `record`. On Apple platforms
/// the calling thread and the threads it starts run at utility quality of
/// service until this returns.
pub fn watch_every<W: EveryFolder>(
    registry: &Registry,
    stop: &AtomicBool,
    every: &W,
    record: &WatchRecord,
) -> Result<(), W::Error> {
    supervise(
        || read(registry),
        stop,
        &Machine(every, registry),
        record,
        Timing::default(),
    )
}

pub fn follows(registry: &Registry, origin: &str) -> bool {
    let Ok(Some(listed)) = registry.read() else {
        return false;
    };
    listed.iter().any(|entry| {
        stored_origin(&entry.dir).is_ok_and(|stored| stored.is_none_or(|stored| stored == origin))
    })
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Followed {
    pub origin: Option<String>,
    /// The folder's `system.folder` ID.
    pub folder: Option<String>,
    /// When a watch's pass last left the folder in step.
    pub last_success_at: Option<String>,
}

pub fn followed(dir: &Path) -> Option<Followed> {
    let (root, state_dir) = state_of(dir).ok()?;
    let core = Core::read_directory(&state_dir, &root.join(STATE_DIR).join("core.sqlite")).ok()?;
    let conn = core.conn().ok()?;
    Some(Followed {
        origin: store::meta_get(&conn, store::META_SERVER_ORIGIN).ok()?,
        folder: store::meta_get(&conn, super::settings_file::META_FOLDER).ok()?,
        last_success_at: super::health::last_success_at(&conn),
    })
}

fn read(registry: &Registry) -> Listing {
    match registry.read() {
        Ok(Some(listed)) => Listing::Listed(
            listed
                .into_iter()
                .map(|entry| (entry.dir, entry.folder, entry.root))
                .collect(),
        ),
        Ok(None) => Listing::Absent(format!(
            "the folder registry {} is not there",
            registry.path().display()
        )),
        Err(CoreError::Store(reason)) => Listing::Unread(reason),
        Err(error) => Listing::Unread(error.to_string()),
    }
}

struct Recorded {
    origin: Option<String>,
    first_sync_waiting: bool,
    paused: bool,
    /// The folder's ID, where its server was found rolled back.
    restored: Option<String>,
    asked: bool,
}

fn state_of(dir: &Path) -> crate::Result<(PathBuf, Directory)> {
    let root = super::reached(dir)?;
    let root_dir = Directory::open(&root).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            CoreError::Io(format!(
                "{} cannot be found; it is watched once it is back",
                root.display()
            ))
        } else {
            super::not_a_folder(&root)
        }
    })?;
    super::admitted_root(&root_dir).map_err(super::io_error)?;
    let state_dir = root_dir
        .child(Path::new(STATE_DIR), false)
        .map_err(|_| super::not_a_folder(&root))?;
    state_dir
        .entry_identity(Path::new("core.sqlite"))
        .map_err(|_| super::not_a_folder(&root))?;
    Ok((root, state_dir))
}

fn stored_origin(dir: &Path) -> crate::Result<Option<String>> {
    let (root, state_dir) = state_of(dir)?;
    match Core::read_directory(&state_dir, &root.join(STATE_DIR).join("core.sqlite")) {
        Ok(core) => {
            let conn = core.conn()?;
            store::meta_get(&conn, store::META_SERVER_ORIGIN)
        }
        Err(error) if opened_by_writer(&error) => Ok(super::refused::recorded(&state_dir)?.origin),
        Err(error) => Err(error),
    }
}

fn opened_by_writer(error: &CoreError) -> bool {
    matches!(
        error,
        CoreError::WrongSchema {
            folder: Some(crate::FolderStore::Upgradable),
            ..
        } | CoreError::WrongSchema {
            unsent: Some(0),
            folder: Some(crate::FolderStore::Replaceable),
            ..
        }
    )
}

pub(super) fn paused_unopened(dir: &Path, error: &CoreError) -> bool {
    opened_by_writer(error) && recorded(dir).is_ok_and(|held| held.paused)
}

fn recorded(dir: &Path) -> crate::Result<Recorded> {
    let (root, state_dir) = state_of(dir)?;
    let (origin, first_sync_waiting, paused, restored) =
        match Core::read_directory(&state_dir, &root.join(STATE_DIR).join("core.sqlite")) {
            Ok(core) => {
                let conn = core.conn()?;
                let restored = match store::restored::found_rolled_back(&conn)? {
                    true => store::meta_get(&conn, super::settings_file::META_FOLDER)?,
                    false => None,
                };
                (
                    store::meta_get(&conn, store::META_SERVER_ORIGIN)?,
                    first::waiting(&conn)?,
                    super::paused(&conn)?,
                    restored,
                )
            }
            Err(error) if opened_by_writer(&error) => {
                let held = super::refused::recorded(&state_dir)?;
                (held.origin, held.first_sync_waiting, held.paused, None)
            }
            Err(error) => return Err(error),
        };
    Ok(Recorded {
        origin,
        first_sync_waiting,
        paused,
        restored,
        asked: handover::asked_at(&state_dir),
    })
}

#[derive(Clone)]
enum Listing {
    // Each folder's directory, its ID and the identity of the directory it was admitted at.
    Listed(Vec<(PathBuf, String, Option<String>)>),
    Absent(String),
    Unread(String),
}

#[derive(Clone, Copy)]
struct Timing {
    poll: Duration,
    reread: Duration,
    unopened: Duration,
    ended: Duration,
    handed: Duration,
    held: Duration,
    recovered: Duration,
    missing_most: Duration,
}

impl Default for Timing {
    fn default() -> Timing {
        let timing = Timing {
            poll: POLL,
            reread: REREAD,
            unopened: RETRY_UNOPENED,
            ended: RETRY_ENDED,
            handed: RETRY_HANDED,
            held: handover::HANDOVER_WAIT,
            recovered: RECOVERED,
            missing_most: RETRY_MISSING_MOST,
        };
        #[cfg(debug_assertions)]
        if let Some(retry) = crate::fault::named("watch-retry").and_then(|ms| ms.parse().ok()) {
            let retry = Duration::from_millis(retry);
            return Timing {
                unopened: retry,
                ended: retry,
                ..timing
            };
        }
        timing
    }
}

trait Watched: Observed {
    fn id(&self) -> &str;

    fn away(&self) -> Away;

    fn watch<E>(
        &self,
        stop: &AtomicBool,
        tell: impl FnMut(WatchEvent) -> Result<(), E>,
    ) -> Result<WatchEnd, WatchError<E>>;
}

impl Watched for Folder {
    fn id(&self) -> &str {
        self.folder_id()
    }

    fn away(&self) -> Away {
        Away::of(self)
    }

    fn watch<E>(
        &self,
        stop: &AtomicBool,
        tell: impl FnMut(WatchEvent) -> Result<(), E>,
    ) -> Result<WatchEnd, WatchError<E>> {
        Folder::watch_handing_over(self, stop, tell)
    }
}

trait Supervised: Sync {
    type Folder: Watched;
    type Error: Send;
    fn missing(&self, dir: &Path) -> bool;
    fn withheld(&self, dir: &Path) -> Option<Unwatched>;
    fn back(&self, dir: &Path, away: &Away) -> Option<Seen>;
    fn open(&self, dir: &Path) -> Result<Self::Folder, Unwatched>;
    fn tell(&self, event: Every<'_, Self::Folder>) -> Result<(), Self::Error>;
    fn ended(&self, dir: &Path, reason: &Unwatched);
}

struct Machine<'a, W>(&'a W, &'a Registry);

impl<W: EveryFolder> Supervised for Machine<'_, W> {
    type Folder = Folder;
    type Error = W::Error;

    fn missing(&self, dir: &Path) -> bool {
        std::fs::symlink_metadata(dir)
            .is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound)
    }

    fn withheld(&self, dir: &Path) -> Option<Unwatched> {
        access::unwatched(dir)
    }

    fn back(&self, dir: &Path, away: &Away) -> Option<Seen> {
        away.back(dir, Some(self.1))
    }

    fn open(&self, dir: &Path) -> Result<Folder, Unwatched> {
        let recorded = recorded(dir).map_err(|error| Unwatched::of(&error))?;
        if let Some(folder) = &recorded.restored {
            return Err(Unwatched::restored(dir, folder));
        }
        if recorded.first_sync_waiting {
            return Err(Unwatched::of(&CoreError::FirstSyncWaiting));
        }
        if recorded.paused {
            return Err(Unwatched::paused());
        }
        if recorded.asked {
            return Err(Unwatched::handed_over());
        }
        self.0.open(dir, recorded.origin.as_deref())
    }

    fn tell(&self, event: Every<'_>) -> Result<(), W::Error> {
        self.0.tell(event)
    }

    fn ended(&self, dir: &Path, reason: &Unwatched) {
        self.0.ended(dir, reason);
    }
}

struct Start {
    quiet: bool,
    taken_back: bool,
    said: Said,
}

#[derive(Clone, Copy, PartialEq)]
enum Said {
    NotYet,
    Held(Instant),
    Told,
}

enum Outcome<E> {
    Stopped,
    HandedOver,
    Missing,
    Gone(Away),
    Withheld(Unwatched, Away),
    Unopened(Unwatched),
    Ended(Unwatched),
    Told(E),
}

enum Run<'scope, E> {
    Watching {
        stop: Arc<AtomicBool>,
        start: Arc<Mutex<Start>>,
        handle: ScopedJoinHandle<'scope, Outcome<E>>,
    },
    Waiting {
        until: Instant,
    },
}

struct Entry<'scope, E> {
    run: Run<'scope, E>,
    told: Option<Unwatched>,
    leaving: bool,
    parked: bool,
    asked_at: Option<Instant>,
    missing: Option<Missed>,
    away: Option<Away>,
    admitted: Option<String>,
}

#[derive(Clone, Copy)]
struct Missed {
    wait: Duration,
    told: bool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn supervise<S: Supervised>(
    mut list: impl FnMut() -> Listing,
    stop: &AtomicBool,
    every: &S,
    record: &WatchRecord,
    timing: Timing,
) -> Result<(), S::Error> {
    let _lowered = lowered();
    std::thread::scope(|scope| {
        scope.spawn(inheriting(|| {
            record.keep(|reason| {
                let _ = every.tell(Every::Record {
                    path: record.path(),
                    reason,
                });
            });
        }));
        let mut entries: BTreeMap<PathBuf, Entry<'_, S::Error>> = BTreeMap::new();
        let mut unread: Option<String> = None;
        let mut none_said = false;
        let mut missing = Missing::new();
        let mut next_read = crate::clock::now();
        let watched = loop {
            if stop.load(Ordering::SeqCst) {
                break Ok(());
            }
            if let Err(error) = reap(&mut entries, every, stop, record, timing) {
                break Err(error);
            }
            if parked_due(&entries) {
                next_read = crate::clock::now();
            }
            if let Err(error) = missing.tell(&mut entries, every, timing) {
                break Err(error);
            }
            if crate::clock::now() >= next_read {
                next_read = crate::clock::now() + timing.reread;
                let read = reconcile(
                    list(),
                    &mut entries,
                    every,
                    record,
                    &mut unread,
                    &mut none_said,
                );
                if let Err(error) = read {
                    break Err(error);
                }
            }
            if let Err(error) = start_due(scope, &mut entries, every, record, timing) {
                break Err(error);
            }
            #[cfg(debug_assertions)]
            crate::fault::hold(|| "folders-watch-polled");
            crate::clock::wait(stop, timing.poll, timing.poll);
        };
        for entry in entries.values() {
            if let Run::Watching { stop, .. } = &entry.run {
                stop.store(true, Ordering::SeqCst);
            }
        }
        for (_, entry) in entries {
            if let Run::Watching { handle, .. } = entry.run {
                let _ = handle.join();
            }
        }
        record.finish();
        watched
    })
}

fn parked_due<E>(entries: &BTreeMap<PathBuf, Entry<'_, E>>) -> bool {
    let now = crate::clock::now();
    entries
        .values()
        .any(|entry| entry.parked && matches!(entry.run, Run::Waiting { until } if until <= now))
}

struct Missing {
    seen: (Vec<PathBuf>, Instant),
}

impl Missing {
    fn new() -> Missing {
        Missing {
            seen: (Vec::new(), crate::clock::now()),
        }
    }

    fn tell<S: Supervised>(
        &mut self,
        entries: &mut BTreeMap<PathBuf, Entry<'_, S::Error>>,
        every: &S,
        timing: Timing,
    ) -> Result<(), S::Error> {
        let now: Vec<PathBuf> = entries
            .iter()
            .filter(|(_, entry)| entry.missing.is_some() && !entry.leaving)
            .map(|(dir, _)| dir.clone())
            .collect();
        if now != self.seen.0 {
            self.seen = (now, crate::clock::now());
            return Ok(());
        }
        if crate::clock::now().saturating_duration_since(self.seen.1) >= timing.reread
            && now
                .iter()
                .any(|dir| entries[dir].missing.is_some_and(|missed| !missed.told))
        {
            every.tell(Every::Missing { dirs: &now })?;
            for dir in &now {
                if let Some(missed) = entries
                    .get_mut(dir)
                    .and_then(|entry| entry.missing.as_mut())
                {
                    missed.told = true;
                }
            }
        }
        Ok(())
    }
}

fn reap<S: Supervised>(
    entries: &mut BTreeMap<PathBuf, Entry<'_, S::Error>>,
    every: &S,
    stop: &AtomicBool,
    record: &WatchRecord,
    timing: Timing,
) -> Result<(), S::Error> {
    let finished: Vec<PathBuf> = entries
        .iter()
        .filter(
            |(_, entry)| matches!(&entry.run, Run::Watching { handle, .. } if handle.is_finished()),
        )
        .map(|(dir, _)| dir.clone())
        .collect();
    let now = crate::clock::now();
    for dir in finished {
        let entry = entries.get_mut(&dir).expect("a finished entry");
        let Run::Watching {
            stop: own,
            start,
            handle,
        } = std::mem::replace(&mut entry.run, Run::Waiting { until: now })
        else {
            unreachable!("only a watching entry finishes");
        };
        let said = lock(&start).said == Said::Told;
        if said {
            entry.told = None;
            entry.missing = None;
        }
        let ended = handle
            .join()
            .unwrap_or_else(|_| Outcome::Ended(Unwatched::fault()));
        if let Outcome::Told(error) = ended {
            return Err(error);
        }
        match &ended {
            Outcome::Gone(away) | Outcome::Withheld(_, away) => entry.away = Some(away.clone()),
            Outcome::Missing | Outcome::Unopened(_) => {}
            _ => entry.away = None,
        }
        let ended = match ended {
            Outcome::Withheld(reason, _) => Outcome::Unopened(reason),
            ended => ended,
        };
        if entry.leaving {
            entries.remove(&dir);
            record.left(&dir);
            every.tell(Every::Left { dir: &dir })?;
            continue;
        }
        let asked = match &ended {
            Outcome::HandedOver => true,
            Outcome::Unopened(reason) => reason.code == HANDED_OVER,
            _ => false,
        };
        if asked {
            entry.asked_at = Some(now);
        }
        let handed = asked
            || matches!(&ended, Outcome::Unopened(reason) if entry.parked
                && reason.code == CoreError::ReadingHandle.code()
                && entry.asked_at.is_some_and(|at| now.duration_since(at) < timing.held));
        if handed {
            let first = !entry.parked;
            entry.parked = true;
            record.unwatched(&dir, Some(HANDED_OVER));
            entry.run = Run::Waiting {
                until: now + timing.handed,
            };
            match ended {
                Outcome::HandedOver if first || said => {
                    every.tell(Every::HandedOver { dir: &dir })?;
                }
                Outcome::Unopened(reason) if first && entry.told.as_ref() != Some(&reason) => {
                    every.tell(Every::Unwatched {
                        dir: &dir,
                        reason: &reason,
                    })?;
                    entry.told = Some(reason);
                }
                _ => {}
            }
            continue;
        }
        entry.parked = false;
        if let Outcome::Missing | Outcome::Gone(_) = ended {
            let wait = entry.missing.map_or(timing.unopened, |missed| {
                (missed.wait * 2).min(timing.missing_most)
            });
            entry.missing = Some(Missed {
                wait,
                told: entry.missing.is_some_and(|missed| missed.told),
            });
            entry.run = Run::Waiting { until: now + wait };
            let reason = Unwatched {
                code: MISSING.into(),
                message: format!(
                    "{} cannot be found; it is watched once it is back",
                    dir.display()
                ),
            };
            record.unwatched(&dir, Some(&reason.code));
            entry.told = Some(reason);
            continue;
        }
        entry.missing = None;
        let (reason, wait) = match ended {
            Outcome::Stopped if own.load(Ordering::SeqCst) || stop.load(Ordering::SeqCst) => {
                record.unwatched(&dir, None);
                continue;
            }
            Outcome::Stopped => (
                Unwatched {
                    code: "watch".into(),
                    message: "the watch of this folder ended".into(),
                },
                timing.ended,
            ),
            Outcome::Unopened(reason) => (reason, timing.unopened),
            Outcome::Ended(reason) => {
                every.ended(&dir, &reason);
                // A directory added again can replace a rolled-back one before the registry is read without it.
                let wait = match reason.code == crate::http::SERVER_RESTORED {
                    true => timing.unopened,
                    false => timing.ended,
                };
                (reason, wait)
            }
            Outcome::Told(_) => unreachable!("a failed tell ended the watch above"),
            Outcome::HandedOver => unreachable!("a folder let go is parked above"),
            Outcome::Withheld(..) => unreachable!("a withheld folder is unopened above"),
            Outcome::Missing | Outcome::Gone(_) => {
                unreachable!("a missing directory is taken in above")
            }
        };
        entry.run = Run::Waiting { until: now + wait };
        record.unwatched(&dir, Some(&reason.code));
        if entry.told.as_ref() != Some(&reason) {
            every.tell(Every::Unwatched {
                dir: &dir,
                reason: &reason,
            })?;
            entry.told = Some(reason);
        }
    }
    Ok(())
}

fn reconcile<S: Supervised>(
    listing: Listing,
    entries: &mut BTreeMap<PathBuf, Entry<'_, S::Error>>,
    every: &S,
    record: &WatchRecord,
    unread: &mut Option<String>,
    none_said: &mut bool,
) -> Result<(), S::Error> {
    let listed = match listing {
        Listing::Listed(listed) => listed,
        Listing::Absent(_) if entries.is_empty() => Vec::new(),
        Listing::Absent(reason) | Listing::Unread(reason) => {
            if unread.as_deref() != Some(reason.as_str()) {
                every.tell(Every::Registry(Some(&reason)))?;
                *unread = Some(reason);
            }
            return Ok(());
        }
    };
    if unread.take().is_some() {
        every.tell(Every::Registry(None))?;
    }
    let now = crate::clock::now();
    for (dir, folder, admitted) in &listed {
        record.listed(dir, folder);
        entries
            .entry(dir.clone())
            .and_modify(|entry| {
                entry.leaving = false;
                // Taken only between looks, so one under way does not use it up.
                if entry.admitted != *admitted
                    && let Run::Waiting { until } = &mut entry.run
                {
                    entry.admitted.clone_from(admitted);
                    if entry.missing.is_some() {
                        *until = now;
                    }
                }
            })
            .or_insert(Entry {
                run: Run::Waiting { until: now },
                told: None,
                leaving: false,
                parked: false,
                asked_at: None,
                missing: None,
                away: None,
                admitted: admitted.clone(),
            });
    }
    let unlisted: Vec<PathBuf> = entries
        .keys()
        .filter(|dir| !listed.iter().any(|(listed, _, _)| listed == *dir))
        .cloned()
        .collect();
    for dir in unlisted {
        let entry = entries.get_mut(&dir).expect("an unlisted entry");
        match &entry.run {
            Run::Watching { stop, .. } => {
                stop.store(true, Ordering::SeqCst);
                entry.leaving = true;
            }
            Run::Waiting { .. } => {
                entries.remove(&dir);
                record.left(&dir);
                every.tell(Every::Left { dir: &dir })?;
            }
        }
    }
    if listed.is_empty() {
        if !*none_said {
            every.tell(Every::NoFolders)?;
            *none_said = true;
        }
    } else {
        *none_said = false;
    }
    Ok(())
}

fn start_due<'scope, 'env, S: Supervised>(
    scope: &'scope Scope<'scope, 'env>,
    entries: &mut BTreeMap<PathBuf, Entry<'scope, S::Error>>,
    every: &'env S,
    record: &'env WatchRecord,
    timing: Timing,
) -> Result<(), S::Error> {
    let now = crate::clock::now();
    for (dir, entry) in entries.iter_mut() {
        match &entry.run {
            Run::Waiting { until } if *until <= now && !entry.leaving => {
                let stop = Arc::new(AtomicBool::new(false));
                let start = Arc::new(Mutex::new(Start {
                    quiet: entry.told.is_some() && !entry.parked,
                    taken_back: entry.parked && entry.told.is_none(),
                    said: Said::NotYet,
                }));
                let handle = {
                    let (dir, stop, start) = (dir.clone(), Arc::clone(&stop), Arc::clone(&start));
                    let away = entry.away.clone();
                    scope.spawn(inheriting(move || {
                        run(every, record, &dir, away.as_ref(), &stop, &start)
                    }))
                };
                entry.run = Run::Watching {
                    stop,
                    start,
                    handle,
                };
            }
            Run::Watching { start, handle, .. } => {
                let mut start = lock(start);
                if let Said::Held(at) = start.said
                    && !handle.is_finished()
                    && now.duration_since(at) >= timing.recovered
                {
                    every.tell(Every::Watching { dir })?;
                    start.said = Said::Told;
                    record.watching(dir);
                }
                if start.said == Said::Told {
                    entry.missing = None;
                }
            }
            Run::Waiting { .. } => {}
        }
    }
    Ok(())
}

fn run<S: Supervised>(
    every: &S,
    record: &WatchRecord,
    dir: &Path,
    away: Option<&Away>,
    stop: &AtomicBool,
    start: &Mutex<Start>,
) -> Outcome<S::Error> {
    if every.missing(dir) {
        return Outcome::Missing;
    }
    if let Some(reason) = every.withheld(dir) {
        return Outcome::Unopened(reason);
    }
    let opened = match away {
        Some(away) => match every
            .back(dir, away)
            .and_then(|back| away::expecting(back, || every.open(dir)))
        {
            Some(opened) => opened,
            None => return Outcome::Missing,
        },
        None => every.open(dir),
    };
    let folder = match opened {
        Ok(folder) => folder,
        Err(reason) => return Outcome::Unopened(reason),
    };
    let watched = record.beating(dir, &folder, || {
        folder.watch(stop, |event| {
            {
                let mut start = lock(start);
                if let WatchEvent::Watching { storage, .. } = &event {
                    if let Some(cause) = storage {
                        every.tell(Every::Storage { dir, cause })?;
                    }
                    if start.quiet {
                        start.said = Said::Held(crate::clock::now());
                        return Ok(());
                    }
                    if start.taken_back {
                        every.tell(Every::TakenBack { dir })?;
                    } else {
                        every.tell(Every::Watching { dir })?;
                    }
                    start.said = Said::Told;
                    record.watching(dir);
                    return Ok(());
                }
                if matches!(start.said, Said::Held(_)) {
                    every.tell(Every::Watching { dir })?;
                    start.said = Said::Told;
                    record.watching(dir);
                }
            }
            every.tell(Every::Folder {
                dir,
                folder: &folder,
                event,
            })
        })
    });
    match watched {
        Ok(WatchEnd::Stopped) => Outcome::Stopped,
        Ok(WatchEnd::HandedOver) => Outcome::HandedOver,
        Ok(WatchEnd::Gone) => match every.withheld(dir) {
            Some(withheld) => Outcome::Withheld(withheld, folder.away()),
            None => Outcome::Gone(folder.away()),
        },
        Err(error) => match Unwatched::ended(error, dir, folder.id()) {
            Ok(reason) => match every.withheld(dir) {
                Some(withheld) => Outcome::Unopened(withheld),
                None => Outcome::Ended(reason),
            },
            Err(told) => Outcome::Told(told),
        },
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, VecDeque};

    use super::super::health::Snapshot;
    use super::*;

    #[derive(Clone)]
    enum Goes {
        Lasts,
        Ends(Unwatched),
        EndsSlowly(Unwatched),
        Passes,
        Panics,
        Synced,
        EndsSynced(Unwatched),
        HandsOver,
        HandsOverAtOnce,
        RolledBack,
        Gone,
        // Is told watching by a pass, then goes once the flag is raised.
        GoneWhen(Arc<AtomicBool>),
    }

    struct Fake {
        goes: Goes,
    }

    impl Observed for Fake {
        fn observed(&self) -> Option<Snapshot> {
            matches!(self.goes, Goes::Passes)
                .then(|| Snapshot::succeeded("2026-04-04T00:00:00.000Z"))
        }
    }

    impl Watched for Fake {
        fn id(&self) -> &str {
            "01a00000-0000-7000-8000-000000000001"
        }

        fn away(&self) -> Away {
            Away::default()
        }

        fn watch<E>(
            &self,
            stop: &AtomicBool,
            mut tell: impl FnMut(WatchEvent) -> Result<(), E>,
        ) -> Result<WatchEnd, WatchError<E>> {
            if matches!(self.goes, Goes::HandsOverAtOnce) {
                return Ok(WatchEnd::HandedOver);
            }
            let storage = matches!(self.goes, Goes::Synced | Goes::EndsSynced(_))
                .then_some(StorageCause::CloudService);
            tell(WatchEvent::Watching {
                dir: PathBuf::from("/resolved"),
                storage,
            })
            .map_err(WatchError::Told)?;
            match &self.goes {
                Goes::HandsOver | Goes::HandsOverAtOnce => return Ok(WatchEnd::HandedOver),
                Goes::Gone => return Ok(WatchEnd::Gone),
                Goes::GoneWhen(gone) => {
                    tell(WatchEvent::Reach(None)).map_err(WatchError::Told)?;
                    while !gone.load(Ordering::SeqCst) && !stop.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                    return Ok(WatchEnd::Gone);
                }
                Goes::Ends(reason) | Goes::EndsSynced(reason) => {
                    return Err(WatchError::Unwatchable(reason.message.clone()));
                }
                Goes::EndsSlowly(reason) => {
                    std::thread::sleep(Duration::from_millis(30));
                    return Err(WatchError::Unwatchable(reason.message.clone()));
                }
                Goes::Panics => panic!("a folder's watch panicked"),
                Goes::RolledBack => {
                    return Err(WatchError::AddAgain {
                        server: "https://one.test".into(),
                        why: AddAgain::ServerRestored,
                    });
                }
                Goes::Passes => {
                    tell(WatchEvent::Reach(None)).map_err(WatchError::Told)?;
                }
                Goes::Lasts | Goes::Synced => {}
            }
            while !stop.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(2));
            }
            Ok(WatchEnd::Stopped)
        }
    }

    #[derive(Default)]
    struct OpenGate {
        ready: AtomicBool,
        released: Mutex<bool>,
        changed: std::sync::Condvar,
    }

    impl OpenGate {
        fn wait(&self) {
            let released = lock(&self.released);
            self.ready.store(true, Ordering::SeqCst);
            let (released, _) = self
                .changed
                .wait_timeout_while(released, Duration::from_secs(10), |released| !*released)
                .unwrap();
            assert!(*released, "the held open was not released");
        }

        fn release(&self) {
            *lock(&self.released) = true;
            self.changed.notify_one();
        }
    }

    #[derive(Default)]
    struct Machine {
        opens: Mutex<HashMap<PathBuf, VecDeque<Result<Goes, Unwatched>>>>,
        opened: Mutex<Vec<PathBuf>>,
        #[cfg(target_vendor = "apple")]
        classes: Mutex<Vec<u32>>,
        open_gate: Option<(PathBuf, usize, Arc<OpenGate>)>,
        told: Mutex<Vec<String>>,
        ended: Mutex<Vec<String>>,
        refuse_telling: AtomicBool,
        hung: Mutex<Vec<PathBuf>>,
        hanging: AtomicBool,
        missing: Mutex<Vec<PathBuf>>,
        withheld: Mutex<HashMap<PathBuf, &'static str>>,
        replaced: Mutex<Vec<PathBuf>>,
        swapped: Mutex<Vec<PathBuf>>,
        looked: Mutex<Vec<PathBuf>>,
        looked_at: Mutex<Vec<Instant>>,
        look_held: AtomicBool,
        look_blocked: AtomicBool,
    }

    impl Machine {
        fn opens(&self, dir: &str, opens: Vec<Result<Goes, Unwatched>>) {
            lock(&self.opens).insert(PathBuf::from(dir), opens.into());
        }

        fn told(&self) -> Vec<String> {
            lock(&self.told).clone()
        }

        fn read(&self, listed: &Mutex<Listing>) -> Listing {
            let listing = lock(listed).clone();
            if let Some((dir, _, gate)) = &self.open_gate
                && matches!(&listing, Listing::Listed(dirs) if !dirs.iter().any(|(listed, _, _)| listed == dir))
            {
                gate.release();
            }
            listing
        }

        fn opened(&self, dir: &str) -> usize {
            lock(&self.opened)
                .iter()
                .filter(|opened| *opened == Path::new(dir))
                .count()
        }
    }

    impl Supervised for Machine {
        type Folder = Fake;
        type Error = String;

        fn missing(&self, dir: &Path) -> bool {
            lock(&self.looked).push(dir.to_path_buf());
            lock(&self.looked_at).push(Instant::now());
            lock(&self.missing).iter().any(|missing| missing == dir)
        }

        fn withheld(&self, dir: &Path) -> Option<Unwatched> {
            lock(&self.withheld).get(dir).map(|code| reason(code))
        }

        fn back(&self, dir: &Path, _: &Away) -> Option<Seen> {
            let replaced = lock(&self.replaced).iter().any(|replaced| replaced == dir);
            while self.look_held.load(Ordering::SeqCst) {
                self.look_blocked.store(true, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(2));
            }
            (!replaced).then(|| Seen::fake(1))
        }

        fn open(&self, dir: &Path) -> Result<Fake, Unwatched> {
            lock(&self.opened).push(dir.to_path_buf());
            let swapped = lock(&self.swapped).iter().any(|swapped| swapped == dir);
            if away::refuses(Some(Seen::fake(if swapped { 2 } else { 1 }))) {
                return Err(reason("not a folder"));
            }
            #[cfg(target_vendor = "apple")]
            lock(&self.classes).push(crate::priority::current_class());
            if let Some((gated_dir, at, gate)) = &self.open_gate
                && dir == gated_dir
                && self.opened(&dir.to_string_lossy()) == *at
            {
                gate.wait();
            }
            if lock(&self.hung).iter().any(|hung| hung == dir) {
                while self.hanging.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
            let mut opens = lock(&self.opens);
            let queue = opens.get_mut(dir).expect("a scripted folder");
            let next = if queue.len() > 1 {
                queue.pop_front().unwrap()
            } else {
                queue.front().unwrap().clone()
            };
            next.map(|goes| Fake { goes })
        }

        fn tell(&self, event: Every<'_, Fake>) -> Result<(), String> {
            if self.refuse_telling.load(Ordering::SeqCst) {
                return Err("the output closed".into());
            }
            let said = match event {
                Every::Watching { dir } => format!("watching {}", dir.display()),
                Every::Folder { dir, event, .. } => {
                    format!("{} {}", dir.display(), short(&event))
                }
                Every::Storage { dir, cause } => format!("storage {} {cause:?}", dir.display()),
                Every::Unwatched { dir, reason } => {
                    format!("unwatched {} {}", dir.display(), reason.code)
                }
                Every::Missing { dirs } => format!("missing {}", dirs.len()),
                Every::Left { dir } => format!("left {}", dir.display()),
                Every::HandedOver { dir } => format!("handed {}", dir.display()),
                Every::TakenBack { dir } => format!("taken back {}", dir.display()),
                Every::NoFolders => "no folders".into(),
                Every::Registry(reason) => format!("registry {reason:?}"),
                Every::Record { reason, .. } => format!("record {reason}"),
            };
            lock(&self.told).push(said);
            Ok(())
        }

        fn ended(&self, dir: &Path, reason: &Unwatched) {
            lock(&self.ended).push(format!("{} {}", dir.display(), reason.code));
        }
    }

    fn short(event: &WatchEvent) -> &'static str {
        match event {
            WatchEvent::Reach(_) => "reach",
            _ => "other",
        }
    }

    fn reason(code: &str) -> Unwatched {
        Unwatched {
            code: code.into(),
            message: format!("{code} message"),
        }
    }

    fn quick() -> Timing {
        Timing {
            poll: Duration::from_millis(2),
            reread: Duration::from_millis(10),
            unopened: Duration::from_millis(20),
            ended: Duration::from_millis(40),
            handed: Duration::from_millis(15),
            held: Duration::from_millis(120),
            recovered: Duration::from_millis(150),
            missing_most: Duration::from_millis(160),
        }
    }

    fn never_recovered() -> Timing {
        Timing {
            recovered: Duration::from_secs(3600),
            ..quick()
        }
    }

    fn held_throughout() -> Timing {
        Timing {
            held: Duration::from_secs(3600),
            ..quick()
        }
    }

    fn supervised(
        machine: &Machine,
        listed: &Mutex<Listing>,
        until: impl Fn(&Machine) -> bool,
    ) -> Result<(), String> {
        let temp = tempfile::tempdir().unwrap();
        let record = WatchRecord::at(temp.path().join("record.json"), 1, Duration::from_secs(5));
        supervised_with(machine, listed, &record, until)
    }

    fn supervised_with(
        machine: &Machine,
        listed: &Mutex<Listing>,
        record: &WatchRecord,
        until: impl Fn(&Machine) -> bool,
    ) -> Result<(), String> {
        supervised_timed(machine, listed, record, quick(), until)
    }

    fn supervised_timed(
        machine: &Machine,
        listed: &Mutex<Listing>,
        record: &WatchRecord,
        timing: Timing,
        until: impl Fn(&Machine) -> bool,
    ) -> Result<(), String> {
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let running =
                scope.spawn(|| supervise(|| machine.read(listed), &stop, machine, record, timing));
            let bound = Instant::now() + Duration::from_secs(10);
            while !until(machine) && !running.is_finished() {
                if Instant::now() >= bound {
                    // The supervisor is stopped first: the scope waits for it
                    // before this panic can end the test.
                    stop.store(true, Ordering::SeqCst);
                    panic!("never came to pass: {:?}", machine.told());
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            stop.store(true, Ordering::SeqCst);
            running.join().unwrap()
        })
    }

    fn listing_of(dirs: &[&str]) -> Listing {
        Listing::Listed(
            dirs.iter()
                .map(|dir| (PathBuf::from(dir), format!("id{dir}"), None))
                .collect(),
        )
    }

    fn listed(dirs: &[&str]) -> Mutex<Listing> {
        Mutex::new(listing_of(dirs))
    }

    fn count(machine: &Machine, line: &str) -> usize {
        machine.told().iter().filter(|told| *told == line).count()
    }

    #[cfg(target_vendor = "apple")]
    #[test]
    fn each_folder_is_watched_on_a_thread_at_utility_quality_of_service() {
        let machine = Machine::default();
        machine.opens("/a", vec![Ok(Goes::Lasts)]);
        machine.opens("/b", vec![Ok(Goes::Lasts)]);
        let listing = listed(&["/a", "/b"]);
        supervised(&machine, &listing, |machine| {
            count(machine, "watching /a") == 1 && count(machine, "watching /b") == 1
        })
        .unwrap();
        let classes = lock(&machine.classes).clone();
        assert_eq!(classes.len(), 2);
        // The witness: this thread is not at utility until the supervisor lowers it, so each folder's thread took its class from the supervisor.
        assert_ne!(
            crate::priority::current_class(),
            libc::qos_class_t::QOS_CLASS_UTILITY as u32
        );
        for class in classes {
            assert_eq!(class, libc::qos_class_t::QOS_CLASS_UTILITY as u32);
        }
    }

    #[test]
    fn folders_whose_directories_cannot_be_found_are_told_once_together_and_tried_less_often() {
        let machine = Machine::default();
        machine.opens("/real", vec![Ok(Goes::Lasts)]);
        let mut dirs = vec!["/real".to_string()];
        for n in 0..50 {
            let dir = format!("/gone{n}");
            machine.opens(&dir, vec![Err(reason("io"))]);
            lock(&machine.missing).push(PathBuf::from(&dir));
            dirs.push(dir);
        }
        let listing = listed(&dirs.iter().map(String::as_str).collect::<Vec<_>>());
        let temp = tempfile::tempdir().unwrap();
        let record = WatchRecord::at(temp.path().join("record.json"), 1, Duration::from_secs(5));
        let settled = Timing {
            reread: Duration::from_millis(500),
            ..quick()
        };
        let started = Instant::now();
        supervised_timed(&machine, &listing, &record, settled, |machine| {
            count(machine, "watching /real") == 1
                && count(machine, "missing 50") == 1
                && started.elapsed() >= Duration::from_secs(1)
        })
        .unwrap();
        let told = machine.told();
        assert_eq!(
            told.iter()
                .filter(|told| told.starts_with("missing"))
                .count(),
            1,
            "{told:?}"
        );
        assert!(
            !told.iter().any(|told| told.starts_with("unwatched /gone")),
            "a folder that cannot be found was told on its own: {told:?}"
        );
        assert_eq!(
            machine.opened("/gone0"),
            0,
            "a directory not there was opened"
        );
        let looks = lock(&machine.looked)
            .iter()
            .filter(|looked| *looked == Path::new("/gone0"))
            .count();
        assert!((2..=12).contains(&looks), "looked at {looks} times");
        let entry = std::fs::read_to_string(record.path()).unwrap();
        assert!(entry.contains("\"dir\": \"/gone0\""), "{entry}");
        assert!(entry.contains("\"reason\": \"missing\""), "{entry}");

        // The witness: one that is back is watched, and the rest are told together still.
        lock(&machine.missing).retain(|missing| missing != Path::new("/gone0"));
        machine.opens("/gone0", vec![Ok(Goes::Lasts)]);
        let machine_back = machine;
        lock(&machine_back.told).clear();
        supervised_timed(&machine_back, &listing, &record, settled, |machine| {
            count(machine, "watching /gone0") == 1 && count(machine, "missing 49") == 1
        })
        .unwrap();
    }

    #[test]
    fn a_folder_whose_directory_goes_away_under_its_watch_is_missing_until_it_is_back() {
        let machine = Machine::default();
        machine.opens("/a", vec![Ok(Goes::Gone), Ok(Goes::Lasts)]);
        lock(&machine.replaced).push(PathBuf::from("/a"));
        let listing = listed(&["/a"]);
        let temp = tempfile::tempdir().unwrap();
        let record = WatchRecord::at(temp.path().join("record.json"), 1, Duration::from_secs(5));
        let started = Instant::now();
        let away: Mutex<Option<(usize, usize)>> = Mutex::new(None);
        supervised_with(&machine, &listing, &record, |machine| {
            let mut away = lock(&away);
            if away.is_none()
                && count(machine, "missing 1") == 1
                && started.elapsed() >= Duration::from_secs(1)
            {
                let looks = lock(&machine.looked)
                    .iter()
                    .filter(|looked| *looked == Path::new("/a"))
                    .count();
                *away = Some((machine.opened("/a"), looks));
                lock(&machine.replaced).clear();
            }
            count(machine, "watching /a") == 2
        })
        .unwrap();
        let (opened, looks) = lock(&away).take().unwrap();
        assert_eq!(opened, 1, "a copy at its path was opened");
        // One look at the start, then waits of 20 ms doubling to 160 ms over a second.
        assert!((3..=12).contains(&looks), "looked at {looks} times");
        assert_eq!(machine.opened("/a"), 2);
    }

    #[test]
    fn a_folder_added_again_at_a_missing_folders_path_is_looked_for_at_once() {
        let machine = Machine::default();
        machine.opens("/a", vec![Ok(Goes::Gone), Ok(Goes::Lasts)]);
        lock(&machine.replaced).push(PathBuf::from("/a"));
        let listing = listed(&["/a"]);
        let temp = tempfile::tempdir().unwrap();
        let record = WatchRecord::at(temp.path().join("record.json"), 1, Duration::from_secs(5));
        // Past the supervisor's bound, so only the change in the registry can start the look.
        let long = Timing {
            unopened: Duration::from_secs(60),
            missing_most: Duration::from_secs(60),
            ..quick()
        };
        let added = AtomicBool::new(false);
        supervised_timed(&machine, &listing, &record, long, |machine| {
            if count(machine, "missing 1") == 1 && !added.swap(true, Ordering::SeqCst) {
                lock(&machine.replaced).clear();
                *lock(&listing) =
                    Listing::Listed(vec![("/a".into(), "id/a".into(), Some("1:2:3".into()))]);
            }
            count(machine, "watching /a") == 2
        })
        .unwrap();
        assert_eq!(machine.opened("/a"), 2);
    }

    #[test]
    fn a_folder_that_goes_away_again_after_it_was_watched_is_told_missing_again_and_looked_for_soon()
     {
        let machine = Machine::default();
        let gone = Arc::new(AtomicBool::new(false));
        machine.opens(
            "/a",
            vec![
                Ok(Goes::Gone),
                Ok(Goes::GoneWhen(Arc::clone(&gone))),
                Ok(Goes::Lasts),
            ],
        );
        lock(&machine.replaced).push(PathBuf::from("/a"));
        let listing = listed(&["/a"]);
        let temp = tempfile::tempdir().unwrap();
        let record = WatchRecord::at(temp.path().join("record.json"), 1, Duration::from_secs(5));
        // The first absence lasts long enough for the wait to grow to its most.
        let growing = Timing {
            missing_most: Duration::from_millis(640),
            ..quick()
        };
        let started = Instant::now();
        let again: Mutex<Option<Instant>> = Mutex::new(None);
        supervised_timed(&machine, &listing, &record, growing, |machine| {
            if started.elapsed() >= Duration::from_millis(1500)
                && count(machine, "missing 1") == 1
                && machine.opened("/a") == 1
            {
                lock(&machine.replaced).clear();
            }
            if count(machine, "watching /a") == 2 && lock(&again).is_none() {
                lock(&machine.replaced).push(PathBuf::from("/a"));
                *lock(&again) = Some(Instant::now());
                gone.store(true, Ordering::SeqCst);
            }
            if count(machine, "missing 1") == 2 {
                lock(&machine.replaced).clear();
            }
            count(machine, "watching /a") == 3
        })
        .unwrap();
        let again = lock(&again).unwrap();
        let next = lock(&machine.looked_at)
            .iter()
            .copied()
            .find(|at| *at > again)
            .unwrap();
        assert!(
            next.duration_since(again) < Duration::from_millis(300),
            "the second absence was first looked at after {:?}",
            next.duration_since(again)
        );
    }

    #[test]
    fn a_directory_swapped_in_between_the_look_and_the_open_is_not_watched() {
        let machine = Machine::default();
        machine.opens("/a", vec![Ok(Goes::Gone), Ok(Goes::Lasts)]);
        lock(&machine.swapped).push(PathBuf::from("/a"));
        let listing = listed(&["/a"]);
        supervised(&machine, &listing, |machine| {
            if machine.opened("/a") == 3 && count(machine, "missing 1") == 1 {
                lock(&machine.swapped).clear();
            }
            count(machine, "watching /a") == 2
        })
        .unwrap();
        assert!(
            machine.opened("/a") >= 4,
            "a directory opened in place of the one looked at was watched"
        );
    }

    #[test]
    fn a_folder_added_again_while_a_look_runs_is_looked_for_once_the_look_ends() {
        let machine = Machine::default();
        machine.opens("/a", vec![Ok(Goes::Gone), Ok(Goes::Lasts)]);
        lock(&machine.replaced).push(PathBuf::from("/a"));
        let listing = listed(&["/a"]);
        let temp = tempfile::tempdir().unwrap();
        let record = WatchRecord::at(temp.path().join("record.json"), 1, Duration::from_secs(5));
        // Past the supervisor's bound, so only the change in the registry can start a look.
        let long = Timing {
            unopened: Duration::from_secs(60),
            missing_most: Duration::from_secs(60),
            ..quick()
        };
        let added =
            |root: &str| Listing::Listed(vec![("/a".into(), "id/a".into(), Some(root.into()))]);
        let step = std::sync::atomic::AtomicUsize::new(0);
        let held_since: Mutex<Option<Instant>> = Mutex::new(None);
        supervised_timed(&machine, &listing, &record, long, |machine| {
            match step.load(Ordering::SeqCst) {
                0 if count(machine, "missing 1") == 1 => {
                    machine.look_held.store(true, Ordering::SeqCst);
                    *lock(&listing) = added("1:2:3");
                    step.store(1, Ordering::SeqCst);
                }
                1 if machine.look_blocked.load(Ordering::SeqCst) => {
                    *lock(&listing) = added("1:2:4");
                    *lock(&held_since) = Some(Instant::now());
                    step.store(2, Ordering::SeqCst);
                }
                // Several registry reads pass while the look is held.
                2 if lock(&held_since).unwrap().elapsed() >= Duration::from_millis(60) => {
                    lock(&machine.replaced).clear();
                    machine.look_held.store(false, Ordering::SeqCst);
                    step.store(3, Ordering::SeqCst);
                }
                _ => {}
            }
            count(machine, "watching /a") == 2
        })
        .unwrap();
        assert_eq!(machine.opened("/a"), 2);
    }

    #[test]
    fn every_listed_folder_is_watched_at_once_and_each_watch_ends_with_the_stop() {
        let machine = Machine::default();
        machine.opens("/a", vec![Ok(Goes::Passes)]);
        machine.opens("/b", vec![Ok(Goes::Lasts)]);
        let listing = listed(&["/a", "/b"]);
        supervised(&machine, &listing, |machine| {
            count(machine, "watching /b") == 1 && count(machine, "/a reach") == 1
        })
        .unwrap();
        let told = machine.told();
        let started = told.iter().position(|told| told == "watching /a").unwrap();
        let reached = told.iter().position(|told| told == "/a reach").unwrap();
        assert!(started < reached, "{told:?}");
        assert_eq!(machine.opened("/a"), 1, "a watch was started twice");
    }

    #[test]
    fn a_folder_that_cannot_be_opened_is_told_once_while_the_others_go_on_and_is_tried_again() {
        let machine = Machine::default();
        machine.opens(
            "/held",
            vec![
                Err(reason("reading_handle")),
                Err(reason("reading_handle")),
                Err(reason("reading_handle")),
                Err(reason("first_sync_waiting")),
                Ok(Goes::Lasts),
            ],
        );
        machine.opens("/a", vec![Ok(Goes::Lasts)]);
        let listing = listed(&["/a", "/held"]);
        supervised(&machine, &listing, |machine| {
            count(machine, "watching /held") == 1 && count(machine, "watching /a") == 1
        })
        .unwrap();
        let held: Vec<String> = machine
            .told()
            .into_iter()
            .filter(|told| told.contains("/held"))
            .collect();
        assert_eq!(
            held,
            vec![
                "unwatched /held reading_handle",
                "unwatched /held first_sync_waiting",
                "watching /held",
            ],
            "a reason was told at every try, or a changed one not at all"
        );
        assert_eq!(count(&machine, "watching /a"), 1);
        // The witness that it was tried at every turn, though told once.
        assert_eq!(machine.opened("/held"), 5);
    }

    #[test]
    fn a_folder_macos_holds_or_refuses_is_told_with_its_own_reason_and_watched_once_allowed() {
        let machine = Machine::default();
        machine.opens("/held", vec![Ok(Goes::Lasts)]);
        machine.opens("/a", vec![Ok(Goes::Lasts)]);
        lock(&machine.withheld).insert("/held".into(), access::MACOS_ASKING);
        let listing = listed(&["/a", "/held"]);
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("record.json");
        let record = WatchRecord::at(path.clone(), 1, Duration::from_millis(20));
        let written = |reason: &str| {
            path.exists()
                && folder_of(&kept(&path), "/held").is_some_and(|held| held["reason"] == reason)
        };
        supervised_with(&machine, &listing, &record, |machine| {
            if count(machine, "watching /a") == 1 && written(access::MACOS_ASKING) {
                assert_eq!(
                    machine.opened("/held"),
                    0,
                    "a folder macOS holds was opened"
                );
                lock(&machine.withheld).insert("/held".into(), access::MACOS_REFUSED);
            }
            if written(access::MACOS_REFUSED) {
                lock(&machine.withheld).clear();
            }
            count(machine, "watching /held") == 1
        })
        .unwrap();
        let held: Vec<String> = machine
            .told()
            .into_iter()
            .filter(|told| told.contains("/held"))
            .collect();
        assert_eq!(
            held,
            vec![
                "unwatched /held macos_asking",
                "unwatched /held macos_refused",
                "watching /held",
            ]
        );
        assert_eq!(count(&machine, "watching /a"), 1);
    }

    #[test]
    fn a_folder_macos_refuses_under_its_watch_is_not_told_missing_and_is_watched_once_allowed() {
        let machine = Machine::default();
        let refused = Arc::new(AtomicBool::new(false));
        machine.opens(
            "/a",
            vec![Ok(Goes::GoneWhen(Arc::clone(&refused))), Ok(Goes::Lasts)],
        );
        let listing = listed(&["/a"]);
        supervised(&machine, &listing, |machine| {
            if count(machine, "watching /a") == 1 && !refused.load(Ordering::SeqCst) {
                lock(&machine.withheld).insert("/a".into(), access::MACOS_REFUSED);
                refused.store(true, Ordering::SeqCst);
            }
            if count(machine, "unwatched /a macos_refused") == 1 {
                lock(&machine.withheld).clear();
            }
            count(machine, "watching /a") == 2
        })
        .unwrap();
        assert_eq!(count(&machine, "missing 1"), 0, "{:?}", machine.told());
    }

    #[test]
    fn a_watch_that_ends_because_macos_refuses_its_folder_says_so() {
        let machine = Machine::default();
        machine.opens(
            "/a",
            vec![Ok(Goes::EndsSlowly(reason("watch"))), Ok(Goes::Lasts)],
        );
        let listing = listed(&["/a"]);
        supervised(&machine, &listing, |machine| {
            if count(machine, "watching /a") == 1 {
                lock(&machine.withheld).insert("/a".into(), access::MACOS_REFUSED);
            }
            if count(machine, "unwatched /a macos_refused") == 1 {
                lock(&machine.withheld).clear();
            }
            count(machine, "watching /a") == 2
        })
        .unwrap();
        assert_eq!(count(&machine, "unwatched /a watch"), 0);
    }

    #[test]
    fn a_folder_in_synced_storage_says_so_at_every_start_of_its_watch_and_one_elsewhere_never() {
        let machine = Machine::default();
        machine.opens(
            "/synced",
            vec![
                Ok(Goes::EndsSynced(reason("watch"))),
                Ok(Goes::EndsSynced(reason("watch"))),
                Ok(Goes::Synced),
            ],
        );
        machine.opens("/plain", vec![Ok(Goes::Lasts)]);
        let listing = listed(&["/synced", "/plain"]);
        supervised(&machine, &listing, |machine| {
            count(machine, "watching /plain") == 1
                && count(machine, "storage /synced CloudService") == 3
        })
        .unwrap();
        let synced: Vec<String> = machine
            .told()
            .into_iter()
            .filter(|told| told.contains("/synced") && told.starts_with("storage"))
            .collect();
        assert_eq!(
            synced,
            vec!["storage /synced CloudService"; 3],
            "{:?}",
            machine.told()
        );
        // The witness: the folder elsewhere started, and said nothing of storage.
        assert!(
            !machine
                .told()
                .iter()
                .any(|told| told.contains("/plain") && told.starts_with("storage")),
            "{:?}",
            machine.told()
        );
    }

    #[test]
    fn a_try_that_fails_as_the_last_did_says_nothing_and_one_that_lasts_is_told() {
        let machine = Machine::default();
        machine.opens(
            "/a",
            vec![
                Ok(Goes::Ends(reason("watch"))),
                Ok(Goes::Ends(reason("watch"))),
                Ok(Goes::Passes),
            ],
        );
        let listing = listed(&["/a"]);
        let temp = tempfile::tempdir().unwrap();
        let record = WatchRecord::at(temp.path().join("record.json"), 1, Duration::from_secs(5));
        supervised_timed(&machine, &listing, &record, never_recovered(), |machine| {
            count(machine, "/a reach") == 1
        })
        .unwrap();
        assert_eq!(
            machine.told(),
            vec![
                "watching /a",
                "unwatched /a watch",
                "watching /a",
                "/a reach"
            ],
            "a try that ended as the last one did was said to start"
        );
        assert_eq!(machine.opened("/a"), 3);
    }

    #[test]
    fn a_reason_is_told_again_once_the_folder_was_watched_in_between() {
        let machine = Machine::default();
        machine.opens(
            "/a",
            vec![
                Err(reason("io")),
                Ok(Goes::Passes),
                Err(reason("io")),
                Ok(Goes::Lasts),
            ],
        );
        let listing = listed(&["/a"]);
        let stop_first = AtomicBool::new(false);
        supervised(&machine, &listing, |machine| {
            if count(machine, "/a reach") == 1 && !stop_first.swap(true, Ordering::SeqCst) {
                *lock(&listing) = listing_of(&[]);
            }
            if count(machine, "left /a") == 1 {
                *lock(&listing) = listing_of(&["/a"]);
            }
            count(machine, "unwatched /a io") == 2
        })
        .unwrap();
        let told = machine.told();
        assert_eq!(
            told.iter()
                .filter(|told| told.starts_with("unwatched"))
                .count(),
            2,
            "{told:?}"
        );
    }

    #[test]
    fn a_folder_added_joins_and_one_removed_leaves_while_the_rest_go_on() {
        let machine = Machine::default();
        machine.opens("/a", vec![Ok(Goes::Lasts)]);
        machine.opens("/b", vec![Ok(Goes::Lasts)]);
        machine.opens("/c", vec![Err(reason("io"))]);
        let listing = listed(&["/a", "/c"]);
        supervised(&machine, &listing, |machine| {
            let told = machine.told();
            if told.contains(&"watching /a".to_string())
                && told.contains(&"unwatched /c io".to_string())
            {
                *lock(&listing) = listing_of(&["/b"]);
            }
            count(machine, "watching /b") == 1
                && count(machine, "left /a") == 1
                && count(machine, "left /c") == 1
        })
        .unwrap();
        assert_eq!(
            machine.opened("/a"),
            1,
            "the folder that left was opened again"
        );
        assert_eq!(count(&machine, "no folders"), 0);
    }

    #[test]
    fn a_registry_that_cannot_be_read_keeps_the_folders_watched_and_is_told_once() {
        let machine = Machine::default();
        machine.opens("/a", vec![Ok(Goes::Lasts)]);
        let listing = listed(&["/a"]);
        let reads = std::sync::atomic::AtomicUsize::new(0);
        supervised(&machine, &listing, |machine| {
            let told = machine.told();
            if told == ["watching /a"] {
                *lock(&listing) = Listing::Unread("unreadable".into());
            }
            if told.len() == 2 && reads.fetch_add(1, Ordering::SeqCst) == 20 {
                *lock(&listing) = Listing::Absent("not there".into());
            }
            if told.len() == 3 && reads.fetch_add(1, Ordering::SeqCst) == 40 {
                *lock(&listing) = listing_of(&["/a"]);
            }
            told.len() == 4
        })
        .unwrap();
        assert_eq!(
            machine.told(),
            vec![
                "watching /a",
                "registry Some(\"unreadable\")",
                "registry Some(\"not there\")",
                "registry None",
            ]
        );
        assert_eq!(
            machine.opened("/a"),
            1,
            "an unreadable registry stopped a watch"
        );
    }

    #[test]
    fn no_folders_is_told_once_and_the_watch_waits_for_one() {
        let machine = Machine::default();
        machine.opens("/a", vec![Ok(Goes::Lasts)]);
        let listing = Mutex::new(Listing::Absent("not there".into()));
        let polls = std::sync::atomic::AtomicUsize::new(0);
        supervised(&machine, &listing, |machine| {
            if polls.fetch_add(1, Ordering::SeqCst) == 50 {
                *lock(&listing) = listing_of(&["/a"]);
            }
            count(machine, "watching /a") == 1
        })
        .unwrap();
        assert_eq!(machine.told(), vec!["no folders", "watching /a"]);
    }

    #[test]
    fn a_tell_that_fails_ends_every_folder_s_watch() {
        let machine = Machine::default();
        machine.opens("/a", vec![Ok(Goes::Lasts)]);
        machine.opens("/b", vec![Ok(Goes::Lasts)]);
        let listing = listed(&["/a", "/b"]);
        let stop = AtomicBool::new(false);
        let temp = tempfile::tempdir().unwrap();
        let record = WatchRecord::at(temp.path().join("record.json"), 1, Duration::from_secs(5));
        let ended = std::thread::scope(|scope| {
            let running = scope
                .spawn(|| supervise(|| lock(&listing).clone(), &stop, &machine, &record, quick()));
            while machine.told().len() < 2 {
                std::thread::sleep(Duration::from_millis(2));
            }
            machine.refuse_telling.store(true, Ordering::SeqCst);
            *lock(&listing) = listing_of(&["/a"]);
            running.join().unwrap()
        });
        assert_eq!(ended, Err("the output closed".to_string()));
        assert!(!stop.load(Ordering::SeqCst), "the caller's stop was raised");
    }

    #[test]
    fn a_folder_whose_watch_panics_is_told_and_the_others_go_on() {
        let machine = Machine::default();
        machine.opens("/a", vec![Ok(Goes::Lasts)]);
        machine.opens("/b", vec![Ok(Goes::Panics), Ok(Goes::Lasts)]);
        let listing = listed(&["/a", "/b"]);
        supervised(&machine, &listing, |machine| {
            count(machine, "unwatched /b fault") == 1
                && count(machine, "watching /b") == 2
                && count(machine, "watching /a") == 1
        })
        .unwrap();
        assert_eq!(count(&machine, "watching /a"), 1);
    }

    #[test]
    fn every_end_is_handed_back_though_its_reason_is_told_once() {
        let machine = Machine::default();
        machine.opens(
            "/a",
            vec![
                Ok(Goes::Ends(reason("watch"))),
                Ok(Goes::Ends(reason("watch"))),
                Ok(Goes::Ends(reason("watch"))),
                Ok(Goes::Lasts),
            ],
        );
        let listing = listed(&["/a"]);
        let temp = tempfile::tempdir().unwrap();
        let record = WatchRecord::at(temp.path().join("record.json"), 1, Duration::from_secs(5));
        supervised_timed(&machine, &listing, &record, never_recovered(), |machine| {
            machine.opened("/a") == 4
                && lock(&machine.ended).len() == 3
                && count(machine, "unwatched /a watch") == 1
        })
        .unwrap();
        assert_eq!(
            count(&machine, "unwatched /a watch"),
            1,
            "{:?}",
            machine.told()
        );
        assert_eq!(
            lock(&machine.ended).clone(),
            vec!["/a watch", "/a watch", "/a watch"],
            "an end whose reason was not told again was not handed back"
        );
    }

    #[test]
    fn a_folder_whose_open_hangs_keeps_no_other_from_joining_or_leaving() {
        let machine = Machine::default();
        machine.opens("/hung", vec![Ok(Goes::Lasts)]);
        machine.opens("/a", vec![Ok(Goes::Lasts)]);
        machine.opens("/b", vec![Ok(Goes::Lasts)]);
        lock(&machine.hung).push(PathBuf::from("/hung"));
        machine.hanging.store(true, Ordering::SeqCst);
        let listing = listed(&["/hung", "/a"]);
        let at_release = Mutex::new(Vec::new());
        let result = supervised(&machine, &listing, |machine| {
            if count(machine, "watching /a") == 1 {
                *lock(&listing) = listing_of(&["/hung", "/b"]);
            }
            let done = count(machine, "watching /b") == 1 && count(machine, "left /a") == 1;
            if done {
                *lock(&at_release) = machine.told();
                machine.hanging.store(false, Ordering::SeqCst);
            }
            done
        });
        result.unwrap();
        // The witness that it was hung throughout: it had not started.
        let told = lock(&at_release).clone();
        assert!(!told.is_empty());
        assert!(told.iter().all(|told| !told.contains("/hung")), "{told:?}");
    }

    fn kept(path: &Path) -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    }

    fn folder_of<'a>(kept: &'a serde_json::Value, dir: &str) -> Option<&'a serde_json::Value> {
        kept["processes"][0]["folders"]
            .as_array()?
            .iter()
            .find(|folder| folder["dir"] == dir)
    }

    #[test]
    fn the_record_holds_each_listed_folder_watched_or_not_with_its_reason_and_ends_with_the_stop() {
        let machine = Machine::default();
        machine.opens("/a", vec![Ok(Goes::Lasts)]);
        machine.opens("/b", vec![Err(reason("unauthorized"))]);
        machine.opens("/c", vec![Ok(Goes::Passes)]);
        machine.opens("/d", vec![Ok(Goes::Lasts)]);
        let listing = listed(&["/a", "/b", "/c", "/d"]);
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("record.json");
        let record = WatchRecord::at(path.clone(), 7, Duration::from_millis(100));
        supervised_with(&machine, &listing, &record, |machine| {
            if count(machine, "left /d") == 0 && count(machine, "watching /d") == 1 {
                *lock(&listing) = listing_of(&["/a", "/b", "/c"]);
            }
            let held = path.exists() && {
                let kept = kept(&path);
                folder_of(&kept, "/a").is_some_and(|a| a["watching"] == true)
                    && folder_of(&kept, "/b").is_some_and(|b| b["reason"] == "unauthorized")
                    && folder_of(&kept, "/c").is_some_and(|c| c["last_success_at"].is_string())
                    && folder_of(&kept, "/d").is_none()
            };
            held && count(machine, "left /d") == 1
        })
        .unwrap();
        let kept = kept(&path);
        let process = &kept["processes"][0];
        assert_eq!(process["pid"], 7);
        assert!(process["ended_at"].is_string(), "{kept}");
        // The witness that the folders were watched before the stop.
        assert_eq!(count(&machine, "watching /a"), 1);
        for dir in ["/a", "/c"] {
            assert_eq!(folder_of(&kept, dir).unwrap()["watching"], false, "{kept}");
        }
        let b = folder_of(&kept, "/b").unwrap();
        assert_eq!(
            (b["watching"].clone(), b["folder"].clone()),
            (false.into(), "id/b".into())
        );
        assert_eq!(folder_of(&kept, "/a").unwrap()["folder"], "id/a");
    }

    #[test]
    fn a_record_that_cannot_be_written_is_told_once_and_the_watches_go_on() {
        let machine = Machine::default();
        machine.opens("/a", vec![Ok(Goes::Lasts)]);
        let listing = listed(&["/a"]);
        let temp = tempfile::tempdir().unwrap();
        let blocked = temp.path().join("blocked");
        std::fs::write(&blocked, b"in the way").unwrap();
        let record = WatchRecord::at(blocked.join("record.json"), 7, Duration::from_millis(50));
        supervised_with(&machine, &listing, &record, |machine| {
            std::thread::sleep(Duration::from_millis(300));
            count(machine, "watching /a") == 1
        })
        .unwrap();
        let told = machine.told();
        assert_eq!(
            told.iter()
                .filter(|told| told.starts_with("record "))
                .count(),
            1,
            "{told:?}"
        );
        assert_eq!(count(&machine, "watching /a"), 1);
    }

    #[test]
    fn a_folder_that_fails_the_same_way_at_every_try_keeps_its_reason_in_the_record() {
        let machine = Machine::default();
        machine.opens("/a", vec![Ok(Goes::EndsSlowly(reason("watch")))]);
        machine.opens("/b", vec![Ok(Goes::Lasts)]);
        let listing = listed(&["/a", "/b"]);
        let temp = tempfile::tempdir().unwrap();
        let record = WatchRecord::at(temp.path().join("record.json"), 7, Duration::from_secs(5));
        let (failed, lasting) = (AtomicBool::new(false), AtomicBool::new(false));
        let recovered = Mutex::new(Vec::new());
        supervised_timed(&machine, &listing, &record, never_recovered(), |machine| {
            if record.state_of(Path::new("/b")) == Some((true, None)) {
                lasting.store(true, Ordering::SeqCst);
            }
            let state = record.state_of(Path::new("/a"));
            match state {
                Some((_, Some(_))) => failed.store(true, Ordering::SeqCst),
                Some((_, None)) if failed.load(Ordering::SeqCst) => {
                    lock(&recovered).push(state.clone());
                }
                _ => {}
            }
            machine.opened("/a") >= 5
        })
        .unwrap();
        assert!(failed.load(Ordering::SeqCst), "the folder never failed");
        assert_eq!(
            lock(&recovered).clone(),
            Vec::<Option<(bool, Option<String>)>>::new(),
            "its watch was started again, but it had not recovered"
        );
        // The witness: a folder that lasts is shown as watched.
        assert!(lasting.load(Ordering::SeqCst));
    }

    #[test]
    fn a_retry_that_lasts_is_shown_as_watched_once_it_is_told() {
        let machine = Machine::default();
        machine.opens(
            "/a",
            vec![Ok(Goes::EndsSlowly(reason("watch"))), Ok(Goes::Lasts)],
        );
        let listing = listed(&["/a"]);
        let temp = tempfile::tempdir().unwrap();
        let record = WatchRecord::at(temp.path().join("record.json"), 7, Duration::from_secs(5));
        let failed = AtomicBool::new(false);
        supervised_with(&machine, &listing, &record, |machine| {
            let state = record.state_of(Path::new("/a"));
            if matches!(state, Some((_, Some(_)))) {
                failed.store(true, Ordering::SeqCst);
            }
            // The witness for the test above: with the hold allowed to pass, the same folder is shown as watched, and its reason is gone.
            failed.load(Ordering::SeqCst)
                && state == Some((true, None))
                && count(machine, "watching /a") == 2
        })
        .unwrap();
    }

    #[test]
    fn a_folder_signed_out_is_told_once_however_many_retries_find_the_same_reason() {
        let machine = Machine::default();
        machine.opens(
            "/a",
            vec![
                Ok(Goes::Ends(reason("signed_out"))),
                Err(reason("signed_out")),
            ],
        );
        let listing = listed(&["/a"]);
        let temp = tempfile::tempdir().unwrap();
        let record = WatchRecord::at(temp.path().join("record.json"), 1, Duration::from_secs(5));
        supervised_timed(&machine, &listing, &record, never_recovered(), |machine| {
            machine.opened("/a") >= 4
        })
        .unwrap();
        assert_eq!(
            count(&machine, "unwatched /a signed_out"),
            1,
            "{:?}",
            machine.told()
        );
    }

    #[test]
    fn a_folder_let_go_to_a_command_is_taken_back_once_free_while_the_others_go_on() {
        let machine = Machine::default();
        machine.opens(
            "/asked",
            vec![
                Ok(Goes::HandsOver),
                Err(reason("reading_handle")),
                Err(reason("reading_handle")),
                Err(Unwatched::handed_over()),
                Ok(Goes::HandsOverAtOnce),
                Err(reason("reading_handle")),
                Ok(Goes::Lasts),
            ],
        );
        machine.opens("/a", vec![Ok(Goes::Passes)]);
        let listing = listed(&["/a", "/asked"]);
        let temp = tempfile::tempdir().unwrap();
        let record = WatchRecord::at(temp.path().join("record.json"), 1, Duration::from_secs(5));
        supervised_timed(&machine, &listing, &record, held_throughout(), |machine| {
            count(machine, "taken back /asked") == 1
                && count(machine, "watching /a") == 1
                && count(machine, "/a reach") == 1
        })
        .unwrap();
        let asked: Vec<String> = machine
            .told()
            .into_iter()
            .filter(|told| told.contains("/asked"))
            .collect();
        assert_eq!(
            asked,
            vec!["watching /asked", "handed /asked", "taken back /asked"],
            "a folder held by the command it was let go to was said not to be watched, or let go twice"
        );
        // The witness that it was tried at every turn, though told once.
        assert_eq!(machine.opened("/asked"), 7);
        assert_eq!(count(&machine, "watching /a"), 1);
        assert_eq!(count(&machine, "/a reach"), 1);
        assert!(
            lock(&machine.ended).is_empty(),
            "a handover was taken for an end"
        );
    }

    #[test]
    fn a_folder_another_process_keeps_after_the_command_is_said_to_be_held_once() {
        let machine = Machine::default();
        machine.opens(
            "/asked",
            vec![
                Ok(Goes::HandsOver),
                Err(Unwatched::handed_over()),
                Err(Unwatched::handed_over()),
                Err(reason("reading_handle")),
            ],
        );
        let listing = listed(&["/asked"]);
        let temp = tempfile::tempdir().unwrap();
        let record = WatchRecord::at(temp.path().join("record.json"), 1, Duration::from_secs(5));
        supervised_with(&machine, &listing, &record, |machine| {
            count(machine, "unwatched /asked reading_handle") == 1 && machine.opened("/asked") > 12
        })
        .unwrap();
        assert_eq!(
            machine.told(),
            vec![
                "watching /asked",
                "handed /asked",
                "unwatched /asked reading_handle"
            ],
            "a folder another process keeps was said to be let go to a command for ever"
        );
        assert_eq!(
            record.state_of(Path::new("/asked")),
            Some((false, Some("reading_handle".to_string())))
        );
    }

    #[test]
    fn a_folder_let_go_and_taken_back_is_said_to_be_let_go_again() {
        let machine = Machine::default();
        machine.opens(
            "/asked",
            vec![Ok(Goes::HandsOver), Ok(Goes::HandsOver), Ok(Goes::Lasts)],
        );
        let listing = listed(&["/asked"]);
        supervised(&machine, &listing, |machine| {
            count(machine, "taken back /asked") == 2
        })
        .unwrap();
        assert_eq!(
            machine.told(),
            vec![
                "watching /asked",
                "handed /asked",
                "taken back /asked",
                "handed /asked",
                "taken back /asked",
            ]
        );
    }

    #[test]
    fn a_folder_let_go_that_the_command_took_off_the_registry_leaves_unsaid() {
        let gate = Arc::new(OpenGate::default());
        let machine = Machine {
            open_gate: Some((PathBuf::from("/asked"), 2, Arc::clone(&gate))),
            ..Machine::default()
        };
        machine.opens(
            "/asked",
            vec![
                Ok(Goes::HandsOver),
                Err(reason("reading_handle")),
                Err(reason("invalid")),
            ],
        );
        machine.opens("/a", vec![Ok(Goes::Lasts)]);
        let listing = listed(&["/a", "/asked"]);
        supervised(&machine, &listing, |machine| {
            if gate.ready.load(Ordering::SeqCst) {
                *lock(&listing) = listing_of(&["/a"]);
            }
            count(machine, "left /asked") == 1 && count(machine, "watching /a") == 1
        })
        .unwrap();
        assert_eq!(count(&machine, "handed /asked"), 1);
        assert_eq!(count(&machine, "left /asked"), 1);
        assert_eq!(
            machine.opened("/asked"),
            2,
            "the removed folder was reopened"
        );
        assert_eq!(
            machine.opened("/a"),
            1,
            "the neighboring watch was restarted"
        );
        assert_eq!(count(&machine, "watching /a"), 1);
        assert_eq!(count(&machine, "left /a"), 0);
        assert!(
            machine
                .told()
                .iter()
                .all(|told| !told.starts_with("unwatched")),
            "{:?}",
            machine.told()
        );
    }

    #[test]
    fn a_folder_a_command_asks_for_as_the_watch_begins_is_said_once_and_watched_after() {
        let machine = Machine::default();
        machine.opens(
            "/asked",
            vec![
                Err(Unwatched::handed_over()),
                Err(reason("reading_handle")),
                Ok(Goes::Lasts),
            ],
        );
        let listing = listed(&["/asked"]);
        let temp = tempfile::tempdir().unwrap();
        let record = WatchRecord::at(temp.path().join("record.json"), 1, Duration::from_secs(5));
        supervised_timed(&machine, &listing, &record, held_throughout(), |machine| {
            count(machine, "watching /asked") == 1
        })
        .unwrap();
        assert_eq!(
            machine.told(),
            vec!["unwatched /asked handed_over", "watching /asked"]
        );
    }

    fn stored(registry: &Registry, root: &Path, name: &str, origin: Option<&str>) {
        let dir = root.join(name);
        std::fs::create_dir_all(dir.join(STATE_DIR)).unwrap();
        let core = Core::open(dir.join(STATE_DIR).join(store::FOLDER_STORE), None).unwrap();
        if let Some(origin) = origin {
            store::meta_set(&core.conn().unwrap(), store::META_SERVER_ORIGIN, origin).unwrap();
        }
        drop(core);
        let held = Directory::open(&dir).unwrap();
        registry.add(&dir, &held, name, None).unwrap();
    }

    #[test]
    fn a_kept_credential_reaches_a_listed_folder_of_its_server_or_of_none_yet() {
        let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let registry = Registry::at(temp.path().join("folders.json"));
        assert!(!follows(&registry, "https://one.test"));
        stored(&registry, temp.path(), "one", Some("https://one.test"));
        assert!(follows(&registry, "https://one.test"));
        // The witness: a credential for another server reaches none of them.
        assert!(!follows(&registry, "https://two.test"));
        stored(&registry, temp.path(), "fresh", None);
        assert!(follows(&registry, "https://two.test"));
    }

    #[test]
    fn the_watch_reads_a_folder_at_schema_11_and_a_kept_credential_still_reaches_it() {
        let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let registry = Registry::at(temp.path().join("folders.json"));
        let dir = temp.path().join("older");
        std::fs::create_dir_all(dir.join(STATE_DIR)).unwrap();
        let path = dir.join(STATE_DIR).join(store::FOLDER_STORE);
        let core = Core::open(&path, None).unwrap();
        store::meta_set(
            &core.conn().unwrap(),
            store::META_SERVER_ORIGIN,
            "https://one.test",
        )
        .unwrap();
        super::super::settings_file::bind(&core, "01a00000-0000-7000-8000-0000000036b1").unwrap();
        drop(core);
        registry
            .add(&dir, &Directory::open(&dir).unwrap(), "older", None)
            .unwrap();
        store::testing::as_schema_11(&path);

        let read = recorded(&dir).unwrap();
        assert_eq!(read.origin.as_deref(), Some("https://one.test"));
        assert!(!read.first_sync_waiting && !read.paused);
        assert!(follows(&registry, "https://one.test"));
        assert!(!follows(&registry, "https://two.test"));

        rusqlite::Connection::open(&path)
            .unwrap()
            .execute(
                "INSERT INTO meta (key, value) VALUES (?1, '2026-01-01T00:00:00.000Z')",
                [super::super::paused::META_PAUSED],
            )
            .unwrap();
        assert!(recorded(&dir).unwrap().paused, "a pause was not read");
    }

    #[test]
    fn a_folder_stopped_for_a_rollback_while_watched_is_tried_as_soon_as_one_not_opened() {
        let machine = Machine::default();
        machine.opens("/back", vec![Ok(Goes::RolledBack), Ok(Goes::Lasts)]);
        let temp = tempfile::tempdir().unwrap();
        let record = WatchRecord::at(temp.path().join("record.json"), 1, Duration::from_secs(5));
        // An hour, so only the shorter wait opens it again within the test's bound.
        let timing = Timing {
            ended: Duration::from_secs(3600),
            ..quick()
        };
        supervised_timed(&machine, &listed(&["/back"]), &record, timing, |machine| {
            machine.opened("/back") == 2
        })
        .unwrap();
        assert_eq!(*lock(&machine.ended), ["/back server_restored"]);
    }

    struct NeverOpens;

    impl EveryFolder for NeverOpens {
        type Error = ();

        fn open(&self, dir: &Path, _: Option<&str>) -> Result<Folder, Unwatched> {
            panic!("a stopped folder was opened: {}", dir.display());
        }

        fn tell(&self, _: Every<'_>) -> Result<(), ()> {
            Ok(())
        }

        fn ended(&self, _: &Path, _: &Unwatched) {}
    }

    #[test]
    fn the_watch_says_a_folder_stopped_for_a_rollback_is_server_restored() {
        let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let registry = Registry::at(temp.path().join("folders.json"));
        stored(&registry, temp.path(), "back", None);
        let dir = temp.path().join("back");
        let core = Core::open(dir.join(STATE_DIR).join(store::FOLDER_STORE), None).unwrap();
        let folder = "01a00000-0000-7000-8000-0000000036b2";
        super::super::settings_file::bind(&core, folder).unwrap();
        store::restored::rolled_back(&core.conn().unwrap())
            .unwrap()
            .expect("a folder's store takes the mark");
        drop(core);

        // On a thread of its own: a read that locks the store twice never returns.
        let (send, answered) = std::sync::mpsc::channel();
        let asked = dir.clone();
        std::thread::spawn(move || {
            send.send(
                Machine(&NeverOpens, &Registry::at(asked.join("folders.json")))
                    .open(&asked)
                    .err(),
            )
        });
        let said = answered
            .recv_timeout(Duration::from_secs(30))
            .expect("the open of a stopped folder never returned")
            .expect("a stopped folder opened");
        assert_eq!(said, Unwatched::restored(&dir, folder));
        assert_eq!(said.code, "server_restored");
    }

    #[test]
    fn a_listed_directory_with_no_store_is_said_to_be_no_folder() {
        let temp = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let dir = temp.path().join("notes");
        std::fs::create_dir_all(dir.join(STATE_DIR)).unwrap();
        let Err(error) = recorded(&dir) else {
            panic!("a directory with an empty state directory read as a folder");
        };
        let said = Unwatched::of(&error);
        assert_eq!(said.code, "invalid", "{said:?}");
        assert!(said.message.contains("is not a folder"), "{said:?}");
    }
}
