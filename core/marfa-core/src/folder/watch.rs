use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, mpsc};
use std::thread::Thread;
use std::time::{Duration, Instant};

use super::handover::{self, Requests};
use super::lists::Lists;
use super::scoped::{Reading, Touched};
use super::selective::Selection;
use super::watched::{Directories, Listening, Reach, settings_file};
use super::{
    Barred, Drained, Flagged, Folder, PullReport, ScanReport, SettingsFileReport, StorageCause,
    Uncarried, Unsure, judge::Judging, landing,
};
use crate::error::CoreError;
use crate::priority::{inheriting, lowered};

/// An editor saves a file in several steps; a scan between two would push a half-written file.
const SETTLE: Duration = Duration::from_millis(250);

const TICK: Duration = Duration::from_secs(1);

const FULL_PASS: Duration = Duration::from_secs(600);

const HELD_MOST: Duration = Duration::from_secs(5);

const WRITER_LOOK_FIRST: Duration = Duration::from_secs(2);
const WRITER_LOOK_MOST: Duration = Duration::from_secs(60);
const UNWATCHED_EVERY: Duration = Duration::from_secs(30);

/// A read, which Linux reports and macOS does not, says nothing.
fn wrote(kind: &notify::EventKind) -> bool {
    use notify::event::{AccessKind, AccessMode};
    match kind {
        notify::EventKind::Access(AccessKind::Close(AccessMode::Write)) => true,
        notify::EventKind::Access(_) => false,
        _ => true,
    }
}

const RETRY_FIRST: Duration = Duration::from_secs(1);

/// The longest wait before a failed hydration is tried again, unless the server names longer.
pub const RETRY_MOST: Duration = Duration::from_secs(30);

const PASS_RETRY_MOST: Duration = Duration::from_secs(300);

/// What a watch tells its caller, each when it happens.
#[derive(Debug, Clone)]
pub enum WatchEvent {
    /// The directory is watched, as its resolved path; `storage` says why it is in cloud-synced or network storage, where it is.
    Watching {
        dir: PathBuf,
        storage: Option<StorageCause>,
    },
    /// The filesystem reported an error; the watch goes on.
    WatcherFailed(String),
    /// A recoverable failure; the watch will retry after `wait`.
    Retrying { error: CoreError, wait: Duration },
    /// A changed query waits for a failed fetch, retried after `wait`.
    QueryWaits { error: CoreError, wait: Duration },
    /// The server cannot be reached, for `Some` reason, or answers again,
    /// for `None`. Told only when it changes.
    Reach(Option<String>),
    /// The server limited requests; the watch waits the `wait` it named, or its own backoff. Not a loss of reach.
    Limited { wait: Option<Duration> },
    /// The folder's directory is gone or replaced, and the watch ends with [`WatchEnd::Gone`].
    Waiting {
        settings: SettingsFileReport,
        scan: Box<ScanReport>,
    },
    /// A pass that did something, or whose standing conditions differ from the pass before.
    Passed(Box<WatchPass>),
    /// More than one pass a second on average within a minute; `passes` started in it. Told to a log only.
    Busy { passes: usize },
    /// The hourly render rewrote the file at `path`, which the watch's choice of files a change reaches would have left. Told to a log only.
    Missed { path: String },
    /// The copy's file was mostly free pages and was rewritten: its size in bytes before and after. Told to a log only.
    Reclaimed { from: u64, to: u64 },
    /// The rewrite failed and left the copy as it was; retried after a wait. Told to a log only.
    ReclaimFailed(String),
}

/// One pass of a watch: the settings edit sent, the scan, the drain and the
/// pull.
#[derive(Debug, Clone)]
pub struct WatchPass {
    pub settings: SettingsFileReport,
    pub scan: ScanReport,
    pub drain: Drained,
    pub pull: PullReport,
    /// The files the scan and the pull held, each once.
    pub flagged: Vec<Flagged>,
    /// The embeds the pass found, including those a quick pass carries from the pass before.
    pub embeds: Vec<Flagged>,
    /// Whether the count of refused placements differs from the pass before.
    pub unplaced_changed: bool,
    /// Whether why the drain stopped differs from the pass before.
    pub stopped_changed: bool,
    /// Whether anything a pass says on a line of its own while it stands differs from the pass before.
    pub notices_changed: bool,
    /// Whether the refusal of the folder's title lookups differs from the pass before.
    pub lookup_changed: bool,
}

/// How a watch ended where nothing went wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchEnd {
    /// Its stop was raised.
    Stopped,
    /// A command asked for the folder and the watch stopped at the end of a step; the caller drops the folder, then opens it again.
    HandedOver,
    /// A pass found the folder's directory gone or replaced, and told [`WatchEvent::Waiting`]; the caller drops the folder and opens it again once a folder is at its path.
    Gone,
}

/// Why a watch ended other than by its stop.
#[derive(Debug)]
pub enum WatchError<E> {
    /// The server refused the credential, so nothing the watch sends can land until a working one replaces it.
    CredentialRefused(CoreError),
    /// The server's changes stopped reaching the directory.
    FollowEnded(CoreError),
    /// No retry can reach the folder: it must be removed and added again.
    AddAgain { server: String, why: AddAgain },
    /// The directory could not be watched.
    Unwatchable(String),
    /// A pass failed, or a thread of the watch panicked (`CoreError::Fault`).
    Core(CoreError),
    /// The caller's `tell` failed.
    Told(E),
}

fn faulted<E>(said: &str) -> WatchError<E> {
    WatchError::Core(CoreError::Fault(said.into()))
}

impl<E> From<CoreError> for WatchError<E> {
    fn from(error: CoreError) -> Self {
        WatchError::Core(error)
    }
}

/// What a watch says when the server refuses its credential.
pub fn credential_refused_said(server: &str, said: &CoreError) -> String {
    format!(
        "the server at {server} refused this watch's credential ({said}), so the watch stopped; \
         changes not yet sent wait until a working credential is kept"
    )
}

/// What a watch says when another instance answers at its folder's server.
pub fn instance_changed_said(server: &str) -> String {
    format!(
        "the server at {server} now answers as another Marfa instance, which does not hold \
         this folder or its key, so the watch stopped this folder; to follow the folder there, \
         run `marfa folders remove` on the directory, which keeps its files, then move the \
         directory aside, add it again with `marfa folders add` and `--folder` with the \
         folder's ID and a key for that instance, and push it; then redo there the changes \
         `marfa folders remove` names, deleting and moving again the files it names as \
         deleted or moved and copying the others back in from the moved directory, check any \
         other file that differs from the moved directory, and push again until `marfa \
         folders status` shows nothing waiting"
    )
}

/// Why a folder must be removed and added again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddAgain {
    /// Another Marfa instance answers at the folder's server.
    InstanceChanged,
    /// The folder's own server was rolled back to an earlier point.
    ServerRestored,
}

impl AddAgain {
    /// The reason `CopyExpired` carries, which a watch record and the command line name it by.
    pub fn code(self) -> &'static str {
        match self {
            AddAgain::InstanceChanged => crate::http::INSTANCE_CHANGED,
            AddAgain::ServerRestored => crate::http::SERVER_RESTORED,
        }
    }

    pub fn of(error: &CoreError) -> Option<AddAgain> {
        match error {
            CoreError::CopyExpired { reason, .. } if reason == crate::http::INSTANCE_CHANGED => {
                Some(AddAgain::InstanceChanged)
            }
            CoreError::CopyExpired { reason, .. } if reason == crate::http::SERVER_RESTORED => {
                Some(AddAgain::ServerRestored)
            }
            _ => None,
        }
    }
}

/// What the command line and a watch say when the folder's own server was rolled back to an earlier point, with the commands that add `dir` again.
pub fn server_restored_said(dir: &std::path::Path, folder: &str) -> String {
    let shown = dir.display().to_string();
    let word = shell_word(&shown);
    let aside = shell_word(&format!("{shown}.before-restore"));
    format!(
        "Marfa stopped syncing {shown} because it can't find changes on the server that this \
         folder sent or received, as happens when a server is restored from a backup. Nothing \
         more is sent from this folder or written to it. To keep your edits, add the folder \
         again:\n\
         \x20 1. Quit apps that are editing files in {shown}.\n\
         \x20 2. Run `marfa folders remove {word}`, and keep the list of files it prints.\n\
         \x20 3. Run `mv {word} {aside}`, `mkdir {word}`, `cp -Rp {aside}/. {word}/` and \
         `rm -r {word}/.marfa`.\n\
         \x20 4. Run `marfa folders add {word} --folder {folder}`.\n\
         \x20 5. Run `marfa folders push {word}` until `marfa folders status {word}` shows \
         nothing waiting."
    )
}

/// The path as one word a shell reads back unchanged.
pub(super) fn shell_word(path: &str) -> String {
    if !path.is_empty()
        && path
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c))
    {
        return path.into();
    }
    format!("'{}'", path.replace('\'', "'\\''"))
}

/// Whether `error` says the folder must be removed and added again: another instance answers where the copy's did, or the folder's server was rolled back.
pub fn needs_adding_again(error: &CoreError) -> bool {
    AddAgain::of(error).is_some()
}

impl Folder {
    /// Whether the server answers, at its root, as the instance the copy names, read with one request.
    /// A copy that names no instance has nothing to compare.
    pub fn answers_as_its_instance(&self) -> Result<bool, CoreError> {
        let held = crate::store::meta_get(&*self.core.conn()?, crate::store::META_INSTANCE_ID)?
            .filter(|held| !held.is_empty());
        let Some(held) = held else {
            return Ok(true);
        };
        Ok(self.core.http()?.served()?.instance_id == held)
    }
}

#[derive(Default)]
struct FollowHealth {
    generation: u64,
    consumed: u64,
    live: bool,
    /// `folder-setup/restored-checked-before-send`: the stream open now passed its restore checks.
    checked: bool,
    /// A pass found the stream unchecked and sent nothing.
    held_back: bool,
    /// folder-sync/health-hydrating
    hydration_failing: bool,
}

impl FollowHealth {
    /// Answers whether the stream passed its checks just now, after a pass that it held back.
    fn observe(&mut self, stream: crate::catch_up::Stream) -> bool {
        use crate::catch_up::Stream;
        let was = self.checked;
        match stream {
            Stream::Closed => self.checked = false,
            Stream::Behind => {}
            Stream::Checked { .. } => self.checked = true,
        }
        self.live = stream.live();
        if self.live {
            self.generation = self.generation.saturating_add(1);
        }
        self.checked && !was && std::mem::take(&mut self.held_back)
    }

    fn begin_attempt(&mut self) -> bool {
        std::mem::replace(&mut self.hydration_failing, false)
    }

    fn attempt_failed(&mut self, error: &CoreError) {
        if error.is_unreachable() {
            self.hydration_failing = true;
        }
    }

    fn available(&self) -> bool {
        self.live && self.generation > self.consumed
    }
}

enum Wake {
    File(notify::Result<notify::Event>, Instant),
    Server(Instant, Option<String>),
    Retrying(CoreError, Duration),
    QueryWaits(CoreError, Duration),
    Reach(Option<String>),
    Limited(Option<Duration>),
    Ended(CoreError),
    Asked,
    HoldEnded,
    Checked,
}

impl Folder {
    /// Keeps the folder in step until `stop` is raised or a pass finds its directory gone; a pass under way finishes first. On Apple platforms the calling thread and the watch's threads run at utility quality of service until it returns.
    pub fn watch<E>(
        &self,
        stop: &AtomicBool,
        tell: impl FnMut(WatchEvent) -> Result<(), E>,
    ) -> Result<(), WatchError<E>> {
        self.watching(stop, None, tell).map(|_| ())
    }

    /// As `watch`, but a command asking for the folder ends it with `WatchEnd::HandedOver` once the step under way ends.
    pub fn watch_handing_over<E>(
        &self,
        stop: &AtomicBool,
        tell: impl FnMut(WatchEvent) -> Result<(), E>,
    ) -> Result<WatchEnd, WatchError<E>> {
        let mut requests = Requests::of(&self.state_dir);
        if requests.asked() {
            return Ok(WatchEnd::HandedOver);
        }
        self.watching(stop, Some(requests), tell)
    }

    fn watching<E>(
        &self,
        stop: &AtomicBool,
        requests: Option<Requests>,
        mut tell: impl FnMut(WatchEvent) -> Result<(), E>,
    ) -> Result<WatchEnd, WatchError<E>> {
        let _lowered = lowered();
        if self.is_restored()? {
            return Err(self.add_again(AddAgain::ServerRestored));
        }
        self.refuse_while_stopped()?;
        self.refuse_while_waiting()?;
        let ended = AtomicBool::new(false);
        let refill = AtomicBool::new(false);
        let asked = AtomicBool::new(false);
        let (sender, wakes) = mpsc::channel::<Wake>();
        let _holds = self.core.on_removal_ended({
            let wakes = sender.clone();
            move || {
                let _ = wakes.send(Wake::HoldEnded);
            }
        });
        let health = Mutex::new(FollowHealth::default());
        std::thread::scope(|scope| {
            let server_wakes = sender.clone();
            let follower = scope.spawn(inheriting(|| {
                follow(self, (&ended, &refill), server_wakes, &health)
            }));
            let reporter = scope.spawn(inheriting(|| self.health_follow(&ended)));
            let looker = requests.map(|requests| {
                let (wakes, ended, asked) = (sender.clone(), &ended, &asked);
                scope.spawn(inheriting(move || look(requests, ended, asked, wakes)))
            });
            let watched = {
                // Reverse drop order ends the watch before interrupting the follow, even on panic.
                let _cut = Raise(&refill);
                let _woken = Unpark(reporter.thread());
                let _ending = Raise(&ended);
                self.watch_files(stop, &asked, &refill, sender, &wakes, &mut tell, &health)
            };
            if let Some(looker) = looker {
                looker.join().map_err(|_| {
                    faulted("looking for a command asking for the folder ended in a fault")
                })?;
            }
            reporter
                .join()
                .map_err(|_| faulted("folder health reporting ended in a fault"))?;
            let followed = follower
                .join()
                .map_err(|_| faulted("the follow of the server's changes ended in a fault"))?;
            let ended = watched.and_then(|end| followed.map(|()| end).map_err(WatchError::Core));
            // The reporter has ended, and what ended the watch can be what the report has to say.
            if ended.is_err() {
                self.health_send();
            }
            ended
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn watch_files<E>(
        &self,
        stop: &AtomicBool,
        asked: &AtomicBool,
        refill: &AtomicBool,
        sender: mpsc::Sender<Wake>,
        events: &mpsc::Receiver<Wake>,
        tell: &mut impl FnMut(WatchEvent) -> Result<(), E>,
        health: &Mutex<FollowHealth>,
    ) -> Result<WatchEnd, WatchError<E>> {
        // FSEvents names paths as stored on disk, whatever letter case the folder was added in.
        let absolute = std::fs::canonicalize(&self.root)
            .or_else(|_| std::path::absolute(&self.root))
            .map_err(|error| WatchError::Unwatchable(error.to_string()))?;
        let dir = &absolute;
        let watcher = notify::recommended_watcher(move |event| {
            let _ = sender.send(Wake::File(event, crate::clock::now()));
        })
        .map_err(|error| WatchError::Unwatchable(format!("cannot watch: {error}")))?;
        let (lists, mut full_every) = self.watch_settings(FULL_PASS);
        // Before the first pass, so a file arriving during it is not missed.
        let (mut listening, unwatched) = Listening::start(watcher, dir, Reach::new(lists))
            .map_err(|error| {
                WatchError::Unwatchable(format!("cannot watch {}: {error}", dir.display()))
            })?;
        let storage = self.storage_cause();
        listening.stored(storage.as_ref());
        tell(WatchEvent::Watching {
            dir: dir.clone(),
            storage,
        })
        .map_err(WatchError::Told)?;
        if let Some(said) = unwatchable(&unwatched) {
            tell(WatchEvent::WatcherFailed(said)).map_err(WatchError::Told)?;
        }

        let mut gate = Gate::new(crate::clock::now());
        let mut telling = Telling::default();
        let _unwatched = Uncounted(self);
        self.count_unwatched(&listening, &mut telling);
        let mut last_full: Option<Instant> = None;
        let mut send_again_at = self.kept_wait();
        let mut changed = true;
        let mut stale = false;
        let mut rate = PassRate::default();
        let mut backoff = Backoff::default();
        // Apart from `backoff`, which ends once the follow has filled the copy again.
        let mut refusals = Backoff::default();
        self.forget_inventory();
        let mut touched = Touched::untrusted();
        let mut unread: Option<Wake> = None;
        loop {
            if stop.load(Ordering::SeqCst) {
                break;
            }
            if asked.load(Ordering::SeqCst) {
                return Ok(WatchEnd::HandedOver);
            }
            #[cfg(debug_assertions)]
            crate::fault::hold(|| "folder-watch-turn");
            let heard = match unread.take() {
                Some(wake) => Ok(wake),
                None => {
                    let now = crate::clock::now();
                    // One write arrives as several events, so queued events are read before a due pass.
                    let due = changed
                        && send_again_at.is_none_or(|at| now >= at)
                        && !backoff.waiting(now)
                        && !refusals.waiting(now)
                        && gate.due(now);
                    let wait = if due {
                        Duration::ZERO
                    } else {
                        gate.listen_for(now)
                    };
                    crate::clock::recv_timeout(events, stop, wait)
                }
            };
            match heard {
                Ok(Wake::File(Ok(event), delivered)) => {
                    #[cfg(all(test, debug_assertions))]
                    super::probe::heard(&event.paths);
                    if stale {
                        if self.reload(&mut listening, &mut full_every, tell)? {
                            changed = true;
                            gate.changed(delivered);
                        }
                        stale = false;
                    }
                    stale |= event.paths.iter().any(|path| settings_file(dir, path));
                    if let Some(said) = unwatchable(&listening.follow(&event)) {
                        tell(WatchEvent::WatcherFailed(said)).map_err(WatchError::Told)?;
                    }
                    self.count_unwatched(&listening, &mut telling);
                    if !listening.reach.passes_over(&event, dir, |path| {
                        path.strip_prefix(dir)
                            .is_ok_and(|inner| self.stands_as_read(&self.root.join(inner)))
                    }) {
                        touched.hear(dir, &event);
                        changed = true;
                        backoff.reset();
                        refusals.reset();
                        gate.changed(delivered);
                        #[cfg(debug_assertions)]
                        crate::fault::hold(|| "folder-file-changed");
                        #[cfg(all(test, debug_assertions))]
                        super::probe::change_taken(&event.paths);
                        telling.health_changed = true;
                    } else if event.paths.iter().any(|path| landing::is_reserved(path))
                        && wrote(&event.kind)
                        && self.retains()?
                    {
                        changed = true;
                        backoff.reset();
                        gate.changed(delivered);
                        #[cfg(all(test, debug_assertions))]
                        super::probe::change_taken(&event.paths);
                    } else if !gate.passed_over_is_due(crate::clock::now()) {
                        continue;
                    }
                }
                Ok(Wake::File(Err(error), delivered)) => {
                    touched.distrust();
                    changed = true;
                    gate.changed(delivered);
                    tell(WatchEvent::WatcherFailed(error.to_string())).map_err(WatchError::Told)?;
                }
                Ok(Wake::Server(applied, item)) => {
                    stale = true;
                    if self.unseen_by_pass(&telling, applied, item.as_deref()) {
                        changed = true;
                        backoff.reset();
                        telling.health_changed = true;
                    }
                }
                Ok(Wake::Retrying(error, wait)) => {
                    changed = true;
                    telling.health_changed = true;
                    tell(WatchEvent::Retrying { error, wait }).map_err(WatchError::Told)?;
                }
                Ok(Wake::QueryWaits(error, wait)) => {
                    changed = true;
                    telling.health_changed = true;
                    tell(WatchEvent::QueryWaits { error, wait }).map_err(WatchError::Told)?;
                }
                Ok(Wake::Reach(lost)) => {
                    changed = true;
                    if lost.is_none() {
                        backoff.reset();
                    }
                    if let Some(event) = telling.reach(lost) {
                        tell(event).map_err(WatchError::Told)?;
                    }
                }
                Ok(Wake::Limited(wait)) => {
                    changed = true;
                    if let Some(wait) = wait {
                        let until = crate::clock::now() + wait;
                        send_again_at = Some(send_again_at.map_or(until, |held| held.max(until)));
                    }
                    tell(WatchEvent::Limited { wait }).map_err(WatchError::Told)?;
                }
                Ok(Wake::Ended(error)) => return Err(self.follow_ended(error)),
                Ok(Wake::Asked) => continue,
                Ok(Wake::Checked) => {
                    changed = true;
                    backoff.reset();
                }
                Ok(Wake::HoldEnded) => {
                    let waits = self.waiting_on_removals()?;
                    if waits.is_empty() {
                        continue;
                    }
                    touched.name(dir, waits.iter().map(|path| dir.join(path)));
                    changed = true;
                    backoff.reset();
                    gate.changed(crate::clock::now());
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
            // What arrived while a pass ran is read, in order, before the gate is asked: a change heard first is older than one still waiting.
            unread = events.try_recv().ok();
            if unread.is_some() && gate.reads_first(crate::clock::now()) {
                continue;
            }
            // No pass runs while the rate limit lasts: a write sent before it ends is refused again.
            if send_again_at.is_some_and(|at| crate::clock::now() < at)
                || backoff.waiting(crate::clock::now())
                || refusals.waiting(crate::clock::now())
                || !gate.due(crate::clock::now())
            {
                continue;
            }
            if stale {
                if self.reload(&mut listening, &mut full_every, tell)? {
                    changed = true;
                }
                stale = false;
            }
            let full = full_due(last_full, crate::clock::now(), full_every);
            if telling.rests(full, changed) {
                continue;
            }
            changed = false;
            if full {
                last_full = Some(crate::clock::now());
            }
            #[cfg(debug_assertions)]
            crate::fault::hold(|| "folder-pass-start");
            #[cfg(all(test, debug_assertions))]
            super::probe::pass_started();
            if let Some(passes) = rate.started(crate::clock::now()) {
                tell(WatchEvent::Busy { passes }).map_err(WatchError::Told)?;
            }
            let uncovered = listening.unwatched();
            if let Some(unwatched) = listening.ready(full, &mut touched)
                && let Some(said) = unwatchable(&unwatched)
            {
                tell(WatchEvent::WatcherFailed(said)).map_err(WatchError::Told)?;
            }
            self.count_unwatched(&listening, &mut telling);
            self.look_at_unwatched(
                &listening,
                dir,
                &uncovered,
                (&mut telling, full_every),
                full,
                &mut touched,
            );
            let scope = touched.scope();
            super::usage::passed(full);
            let passed = self.pass(
                full,
                Touched::reading(&scope),
                (asked, refill),
                &mut telling,
                tell,
                health,
            );
            if telling.gone {
                return Ok(WatchEnd::Gone);
            }
            if passed.is_ok() {
                touched.taken();
            }
            if let Err(WatchError::Core(error) | WatchError::CredentialRefused(error)) = &passed {
                self.health_observe(false, full, None, Some(error), false);
            }
            let failed = match passed {
                Err(WatchError::Core(error)) if AddAgain::of(&error).is_some() => {
                    return Err(self.follow_ended(error));
                }
                Err(WatchError::Core(error)) if hydrated_by_the_follow(&error) => {
                    // The follow hears nothing of a copy that this pass's own request expired.
                    refill.store(true, Ordering::SeqCst);
                    if matches!(error, CoreError::CopyExpired { .. }) {
                        telling.expired += 1;
                        let wait = refusals.next;
                        refusals.passed(true, crate::clock::now());
                        if telling.expired == 2 {
                            tell(WatchEvent::Retrying { error, wait }).map_err(WatchError::Told)?;
                        }
                    }
                    true
                }
                Err(WatchError::Core(error))
                    if super::copy_changed(&error)
                        || super::pull::unchecked_copy(&error)
                        || matches!(error, CoreError::StoreBusy(_)) =>
                {
                    if let Some(event) = telling.unsettled(&error) {
                        tell(event).map_err(WatchError::Told)?;
                    }
                    continue;
                }
                other => {
                    send_again_at = other?.map(|wait| crate::clock::now() + wait);
                    telling.failing
                }
            };
            backoff.passed(failed, crate::clock::now());
            if telling.expired == 0 {
                refusals.reset();
            }
            telling.settled();
            gate.passed(crate::clock::now());
            self.core.release_cache();
            if let Some(event) = self.reclaim_space(&[stop, asked]) {
                tell(event).map_err(WatchError::Told)?;
            }
            #[cfg(debug_assertions)]
            crate::fault::hold(|| "folder-pass-ended");
            if self.reload(&mut listening, &mut full_every, tell)? {
                changed = true;
            }
            stale = false;
        }
        Ok(WatchEnd::Stopped)
    }

    pub(super) fn count_unwatched<W: Directories>(
        &self,
        listening: &Listening<W>,
        telling: &mut Telling,
    ) {
        let now = listening.unwatched().len();
        if self.unwatched.swap(now, Ordering::SeqCst) != now {
            telling.health_changed = true;
            telling.unwatched_due = None;
        }
    }

    pub(super) fn look_at_unwatched<W: Directories>(
        &self,
        listening: &Listening<W>,
        root: &Path,
        uncovered: &[PathBuf],
        (telling, full_every): (&mut Telling, Duration),
        full: bool,
        touched: &mut Touched,
    ) {
        let now = crate::clock::now();
        let due = telling.unwatched_due.is_none_or(|due| now >= due);
        let looking = full || (!uncovered.is_empty() && due);
        if looking && !full {
            self.name_unwatched(listening, root, uncovered, touched);
        }
        telling.unwatched_due = if listening.unwatched().is_empty() {
            None
        } else if looking {
            Some(now + unwatched_every(full_every))
        } else {
            telling.unwatched_due
        };
    }

    fn name_unwatched<W: Directories>(
        &self,
        listening: &Listening<W>,
        root: &Path,
        uncovered: &[PathBuf],
        touched: &mut Touched,
    ) {
        let kept = self.kept_beneath(root, uncovered).unwrap_or_default();
        touched.name(
            root,
            listening
                .files_beneath(root, uncovered)
                .into_iter()
                .chain(kept.into_iter().map(|key| root.join(key))),
        );
    }

    fn let_go<E>(
        &self,
        full: bool,
        settings: SettingsFileReport,
        scan: ScanReport,
        telling: &mut Telling,
        tell: &mut impl FnMut(WatchEvent) -> Result<(), E>,
    ) -> Result<(), WatchError<E>> {
        self.health_observe(false, full, None, None, false);
        // The reporter ends with the watch, before its next send.
        self.health_send();
        tell(WatchEvent::Waiting {
            settings,
            scan: Box::new(scan),
        })
        .map_err(WatchError::Told)?;
        telling.gone = true;
        Ok(())
    }

    fn reload<E>(
        &self,
        listening: &mut Listening<notify::RecommendedWatcher>,
        full_every: &mut Duration,
        tell: &mut impl FnMut(WatchEvent) -> Result<(), E>,
    ) -> Result<bool, WatchError<E>> {
        let (lists, every) = self.watch_settings(*full_every);
        *full_every = every;
        let (changed, unwatched) = listening.reload(lists);
        if let Some(said) = unwatchable(&unwatched) {
            tell(WatchEvent::WatcherFailed(said)).map_err(WatchError::Told)?;
        }
        Ok(changed)
    }

    fn pass<E>(
        &self,
        full: bool,
        reading: Reading<'_>,
        flags: (&AtomicBool, &AtomicBool),
        telling: &mut Telling,
        tell: &mut impl FnMut(WatchEvent) -> Result<(), E>,
        health: &Mutex<FollowHealth>,
    ) -> Result<Option<Duration>, WatchError<E>> {
        let passed = self.pass_within(full, reading, flags, telling, tell, health);
        // SQLite cannot open a file in a state directory unlinked after the scan.
        if matches!(passed, Err(WatchError::Core(_)))
            && !telling.gone
            && let Some(gone) = self.root_gone()
        {
            let scan = ScanReport {
                root_gone: Some(gone),
                ..ScanReport::default()
            };
            self.let_go(full, SettingsFileReport::default(), scan, telling, tell)?;
            return Ok(None);
        }
        passed
    }

    // The scan is left for the pass after the read, which walks: the names this one was given are let go.
    fn wait_to_read<E>(
        &self,
        full: bool,
        drained: bool,
        telling: &mut Telling,
        tell: &mut impl FnMut(WatchEvent) -> Result<(), E>,
    ) -> Result<Option<Duration>, WatchError<E>> {
        self.forget_inventory();
        telling.failing = true;
        self.health_observe(false, full, None, None, false);
        let Some(drain) = telling.unread.as_ref().filter(|_| drained) else {
            return Ok(None);
        };
        if let Some(refused) = credential_refused(drain) {
            return Err(WatchError::CredentialRefused(refused));
        }
        let wait = rate_limit_wait(&drain.report);
        if drain.report.limited {
            tell(WatchEvent::Limited { wait }).map_err(WatchError::Told)?;
        }
        Ok(wait)
    }

    fn pass_within<E>(
        &self,
        full: bool,
        reading: Reading<'_>,
        (asked, refill): (&AtomicBool, &AtomicBool),
        telling: &mut Telling,
        tell: &mut impl FnMut(WatchEvent) -> Result<(), E>,
        health: &Mutex<FollowHealth>,
    ) -> Result<Option<Duration>, WatchError<E>> {
        let asking = || asked.load(Ordering::SeqCst);
        telling.at_rest = false;
        telling.failing = false;
        let settings = match sends(health) {
            true => self.send_settings_edit()?,
            false => SettingsFileReport::default(),
        };
        if asking() {
            return Ok(None);
        }
        #[cfg(debug_assertions)]
        crate::fault::hold(|| {
            if full {
                "folder-full-scan"
            } else {
                "folder-quick-scan"
            }
        });
        if self.behind_own_write()? {
            let drained = sends(health);
            if drained {
                let mut drain = self.drain_in(true)?;
                if let Some(earlier) = telling.unread.take() {
                    drain.follow(earlier);
                }
                telling.unread = Some(drain);
            }
            if self.behind_own_write()? {
                return self.wait_to_read(full, drained, telling, tell);
            }
        }
        telling.scan_began = Some(crate::clock::now());
        // Earlier than the sweep's own clock, so a grace ending after the sweep passed its file over keeps the ticks running.
        let before_sweep = crate::clock::system_time();
        let mut scan = self.scan_watching_within(full, SETTLE, reading)?;
        if scan.root_gone.is_some() {
            self.let_go(full, settings, scan, telling, tell)?;
            return Ok(None);
        }
        if asking() {
            return Ok(None);
        }
        // Read again here: the stream can end while the scan runs.
        if !sends(health) {
            // The follow refills for changed settings whether or not a pass sends.
            if self.refill_due()? {
                refill.store(true, Ordering::SeqCst);
            }
            // Out of reach with writes waiting, it backs off as a pass whose drain failed; otherwise it rests until a file event or the follow's `Wake::Checked`. The checked path sets these looks again.
            telling.failing = telling.unreachable && self.has_unanswered_writes();
            telling.at_rest = !telling.failing;
            telling.key_due = None;
            telling.kept_look = None;
            telling.writer_look = None;
            telling.writer_wait = Duration::ZERO;
            self.health_observe(false, full, None, None, false);
            if telling.unreachable {
                let mut drain = Drained {
                    report: crate::DrainReport::empty(),
                    gave_way: 0,
                    withdrawn: Default::default(),
                    flagged: Vec::new(),
                    judging: Judging::default(),
                };
                drain.report.undelivered = self
                    .core
                    .queue()?
                    .iter()
                    .filter(|write| write.verdict.is_none())
                    .count();
                if let Some(event) =
                    telling.passed(full, settings, scan, drain, PullReport::default())
                {
                    tell(event).map_err(WatchError::Told)?;
                }
            }
            return Ok(None);
        }
        let generation = health.lock().expect("follow health lock").generation;
        #[cfg(debug_assertions)]
        crate::fault::hold(|| "folder-pass-drain");
        let mut drain = self.drain_in(true)?;
        if let Some(earlier) = telling.unread.take() {
            drain.follow(earlier);
        }
        if drain.gave_way > 0 {
            self.forget_inventory();
        }
        scan.untrash(&mut drain);
        let reached = match &drain.report.unavailable {
            Some(_) if drain.report.limited || !self.server_fails() => None,
            Some(why) => telling.reach(Some(why.clone())),
            None if drain.report.answered > 0 => telling.reach(None),
            None => None,
        };
        if let Some(event) = reached {
            tell(event).map_err(WatchError::Told)?;
        }
        if asking() {
            return Ok(None);
        }
        // The path of the file the folder narrows beneath becomes its item's id once the drain has sent the file.
        self.resolve_beneath()?;
        if self.refill_due()? {
            refill.store(true, Ordering::SeqCst);
        }
        telling.pull_began = Some(crate::clock::now());
        let mark = self.mark()?;
        let pulls = sends(health) && !self.behind_own_write()?;
        let pull = match telling.pulled.take().filter(|last| {
            pulls
                && last.from == mark
                && quiet(&settings, &scan, &drain)
                && !telling.unreachable
                && !telling.selection.full_render_due()
                && !self.has_unanswered_writes()
                && self
                    .unread_give_ways
                    .lock()
                    .expect("give-way lock")
                    .is_empty()
                && self.still_barred(&last.barred)
        }) {
            Some(last) => {
                let pull = PullReport {
                    settings: self.write_settings_if_moved()?,
                    ..last.report.clone()
                };
                telling.pulled = Some(last);
                pull
            }
            None if !pulls => PullReport::default(),
            None => {
                #[cfg(test)]
                {
                    telling.pulls += 1;
                }
                #[cfg(debug_assertions)]
                crate::fault::hold(|| "folder-pass-pull");
                let (pull, barred) =
                    self.pull_noting(|| self.pull_selecting(&mut telling.selection));
                let pull = pull?;
                for path in telling.selection.take_missed() {
                    tell(WatchEvent::Missed { path }).map_err(WatchError::Told)?;
                }
                if self.left_nothing(&pull) {
                    telling.pulled = Some(Pulled {
                        from: mark,
                        barred,
                        report: pull.clone(),
                    });
                }
                pull
            }
        };
        telling.expired = 0;
        let refused = credential_refused(&drain);
        let mut progress = health.lock().expect("follow health lock");
        let failing = drain.report.unavailable.is_some()
            || refused.is_some()
            || telling.unreachable
            || progress.hydration_failing;
        let judging_cut = drain.judging.cut;
        telling.failing = failing
            || judging_cut
            || pull.unasked
            || pull
                .limited
                .is_some_and(|limited| limited.retry_after_seconds.is_none());
        let judge_again = telling.rejudge(self.held_again(&drain.judging)?);
        let complete = full
            && pulls
            && progress.available()
            && progress.generation == generation
            && !failing
            && pull.limited.is_none()
            && drain.report.stopped.is_none()
            && drain.report.undelivered == 0
            && drain.report.unsent == 0
            && drain.report.held == 0
            && drain.report.unmade == 0
            && !scan
                .directories
                .iter()
                .any(|entry| matches!(entry.flag, "unreadable" | "gone"));
        let event = telling.passed(
            full,
            settings.clone(),
            scan.clone(),
            drain.clone(),
            pull.clone(),
        );
        if full || event.is_some() || telling.health_changed {
            self.health_observe_reusing(
                complete,
                full,
                Some(&pull),
                refused.as_ref(),
                settings.flagged.is_some()
                    || settings.unwritten.is_some()
                    || pull.settings.flagged.is_some()
                    || pull.settings.unwritten.is_some(),
            );
            telling.health_changed = false;
        }
        if complete {
            progress.consumed = generation;
        }
        drop(progress);
        // The pull came last, so its wait is the one still running.
        let wait = pull
            .limited
            .and_then(|limited| limited.retry_after_seconds)
            .map(Duration::from_secs)
            .or_else(|| rate_limit_wait(&drain.report));
        // Only what time alone moves on keeps the ticks running: a pass a second would only find a missing file again.
        telling.at_rest = wait.is_none()
            && pull.limited.is_none()
            && refused.is_none()
            && !stirred(&settings, &scan, &drain, &pull)
            && scan.settling.is_empty()
            && !self.grace_running(before_sweep)?
            && drain.report.unavailable.is_none()
            && drain.report.stopped.is_none()
            && drain.report.undelivered == 0
            && drain.report.unsent == 0
            && drain.report.held == 0
            && drain.report.unmade == 0
            && !judging_cut
            && !judge_again
            && !pull.marked
            && !pull.unasked
            && !self.has_unanswered_writes()
            && self
                .unread_give_ways
                .lock()
                .expect("give-way lock")
                .is_empty();
        telling.key_due = if telling.at_rest {
            self.key_read_due()?
        } else {
            None
        };
        telling.kept_look = if telling.at_rest {
            self.kept_look_at()?
        } else {
            None
        };
        // folder-files/arrival-looked-again
        let waits = pull.busy > 0 || scan.unread > 0 || self.writer_wait.load(Ordering::Relaxed);
        telling.writer_look = if telling.at_rest && waits {
            telling.writer_wait =
                (telling.writer_wait * 2).clamp(WRITER_LOOK_FIRST, WRITER_LOOK_MOST);
            Some(crate::clock::now() + telling.writer_wait)
        } else {
            telling.writer_wait = Duration::ZERO;
            None
        };
        if drain.report.limited || pull.limited.is_some() {
            tell(WatchEvent::Limited { wait }).map_err(WatchError::Told)?;
        }
        if let Some(event) = event {
            tell(event).map_err(WatchError::Told)?;
        }
        refused.map_or(Ok(wait), |error| Err(WatchError::CredentialRefused(error)))
    }
}

#[cfg(test)]
pub(super) struct Passes {
    telling: Telling,
    health: std::sync::Arc<Mutex<FollowHealth>>,
    pub(super) missed: Vec<String>,
    pub(super) reclaimed: Vec<WatchEvent>,
    ticks: u64,
    every: Option<Duration>,
    touched: Option<Touched>,
    stale: bool,
}

// No follow runs beside these passes, so its stream stands as checked.
#[cfg(test)]
impl Default for Passes {
    fn default() -> Self {
        Passes {
            telling: Telling::default(),
            health: std::sync::Arc::new(Mutex::new(FollowHealth {
                checked: true,
                ..FollowHealth::default()
            })),
            missed: Vec::new(),
            reclaimed: Vec::new(),
            ticks: 0,
            every: None,
            touched: None,
            stale: false,
        }
    }
}

#[cfg(test)]
impl Passes {
    #[cfg(debug_assertions)]
    fn health(&self) -> std::sync::Arc<Mutex<FollowHealth>> {
        std::sync::Arc::clone(&self.health)
    }

    pub(super) fn run(&mut self, folder: &Folder, full: bool) -> Result<(), CoreError> {
        let asked = AtomicBool::new(false);
        let missed = &mut self.missed;
        let mut told = |event: WatchEvent| {
            if let WatchEvent::Missed { path } = event {
                missed.push(path);
            }
            Ok::<(), ()>(())
        };
        let refill = AtomicBool::new(false);
        let passed = match folder.pass(
            full,
            Touched::reading(&self.touched.as_ref().and_then(Touched::scope)),
            (&asked, &refill),
            &mut self.telling,
            &mut told,
            &self.health,
        ) {
            Ok(_) => Ok(()),
            Err(WatchError::Core(error)) => Err(error),
            Err(other) => panic!("the pass ended the watch: {other:?}"),
        };
        self.every = Some(folder.watch_settings(self.every()).1);
        self.stale = false;
        if passed.is_ok() {
            self.reclaimed.extend(folder.reclaim_space(&[&asked]));
        }
        passed
    }

    pub(super) fn touching(&mut self, folder: &Folder, paths: &[&Path]) -> Result<(), CoreError> {
        let events: Vec<notify::Event> = paths
            .iter()
            .map(|path| {
                notify::Event::new(notify::EventKind::Modify(notify::event::ModifyKind::Data(
                    notify::event::DataChange::Any,
                )))
                .add_path(path.to_path_buf())
            })
            .collect();
        self.hearing(folder, &events)
    }

    pub(super) fn hearing(
        &mut self,
        folder: &Folder,
        events: &[notify::Event],
    ) -> Result<(), CoreError> {
        self.hearing_ready(folder, events, |_| ())
    }

    pub(super) fn hearing_ready(
        &mut self,
        folder: &Folder,
        events: &[notify::Event],
        ready: impl FnOnce(&mut Touched),
    ) -> Result<(), CoreError> {
        let mut touched = self.touched.take().unwrap_or_default();
        for event in events {
            touched.hear(&folder.root, event);
        }
        ready(&mut touched);
        self.touched = Some(touched);
        let ran = self.run(folder, false);
        if ran.is_ok()
            && let Some(touched) = &mut self.touched
        {
            touched.taken();
        }
        ran
    }

    fn every(&self) -> Duration {
        self.every.unwrap_or(FULL_PASS)
    }

    pub(super) fn settings_may_have_changed(&mut self) {
        self.stale = true;
    }

    pub(super) fn tick(&mut self, folder: &Folder) -> Result<bool, CoreError> {
        self.ticks += 1;
        if self.every.is_none() || self.stale {
            self.every = Some(folder.watch_settings(self.every()).1);
            self.stale = false;
        }
        #[cfg(debug_assertions)]
        {
            folder.age_kept_look(TICK);
            self.telling.kept_look = self.telling.kept_look.and_then(|at| at.checked_sub(TICK));
        }
        let full = self.ticks >= self.every().as_secs() / TICK.as_secs();
        if self.telling.rests(full, false) {
            return Ok(false);
        }
        if full {
            self.ticks = 0;
        }
        self.run(folder, full).map(|()| true)
    }

    pub(super) fn reach(
        &mut self,
        folder: &Folder,
        lost: Option<String>,
    ) -> Result<bool, CoreError> {
        self.telling.reach(lost);
        if self.telling.rests(false, true) {
            return Ok(false);
        }
        self.run(folder, false).map(|()| true)
    }

    #[cfg(debug_assertions)]
    pub(super) fn elapse_key(&mut self, folder: &Folder, by: Duration) {
        folder.age_key_read(by);
        self.telling.key_due = self.telling.key_due.and_then(|due| due.checked_sub(by));
    }

    pub(super) fn failing(&self) -> bool {
        self.telling.failing
    }

    pub(super) fn pulls(&mut self) -> usize {
        std::mem::take(&mut self.telling.pulls)
    }

    #[cfg(debug_assertions)]
    pub(super) fn render_all_next(&mut self) {
        self.telling.selection.render_all_next();
    }
}

/// A pass sends and writes only once the follow's stream passed its restore checks.
fn sends(health: &Mutex<FollowHealth>) -> bool {
    let mut health = health.lock().expect("follow health lock");
    health.held_back |= !health.checked;
    health.checked
}

fn unwatchable(failures: &[notify::Error]) -> Option<String> {
    let first = failures.first()?;
    Some(match failures.len() {
        1 => first.to_string(),
        more => format!("{first}, and {} more directories", more - 1),
    })
}

impl Folder {
    fn follow_ended<E>(&self, error: CoreError) -> WatchError<E> {
        match AddAgain::of(&error) {
            Some(why) => self.add_again(why),
            None => follow_ended(error),
        }
    }

    pub(super) fn add_again<E>(&self, why: AddAgain) -> WatchError<E> {
        let server = self.core.http().map_or_else(
            |_| "this folder's address".into(),
            crate::http::Http::origin,
        );
        WatchError::AddAgain { server, why }
    }
}

fn follow_ended<E>(error: CoreError) -> WatchError<E> {
    match error {
        CoreError::Unauthorized { .. } => WatchError::CredentialRefused(error),
        error if error.is_signed_out() => WatchError::CredentialRefused(error),
        CoreError::Fault(_) => WatchError::Core(error),
        error => WatchError::FollowEnded(error),
    }
}

fn credential_refused(drain: &Drained) -> Option<CoreError> {
    let credential = drain
        .report
        .verdicts
        .last()
        .is_some_and(|verdict| verdict.reason.as_deref() == Some("credential_refused"));
    drain
        .report
        .stopped
        .as_ref()
        .filter(|_| credential)
        .map(|stopped| CoreError::Unauthorized {
            server: drain.report.refused_by.clone(),
            code: "unauthorized".into(),
            message: stopped.clone(),
        })
}

pub(super) struct Raise<'a>(pub(super) &'a AtomicBool);

impl Drop for Raise<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

// Declared before the `Raise` its thread waits on, so that the flag is set when the thread wakes.
pub(super) struct Unpark<'a>(pub(super) &'a Thread);

impl Drop for Unpark<'_> {
    fn drop(&mut self) {
        self.0.unpark();
    }
}

pub(super) fn park_unless(ended: &AtomicBool, wait: Duration) {
    let until = Instant::now() + wait;
    while !ended.load(Ordering::SeqCst) {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return;
        }
        std::thread::park_timeout(left);
    }
}

fn follow(
    folder: &Folder,
    (ended, refill): (&AtomicBool, &AtomicBool),
    wakes: mpsc::Sender<Wake>,
    health: &Mutex<FollowHealth>,
) -> Result<(), CoreError> {
    let mut retry = RETRY_FIRST;
    let mut said: Option<bool> = None;
    // Carried into the next follow, which otherwise says nothing of a server it reaches at once.
    let mut unreachable = false;
    while !ended.load(Ordering::SeqCst) {
        let was_failing = health.lock().expect("follow health lock").begin_attempt();
        let refilling = folder.refill_due().unwrap_or(false);
        let resumed = folder.resume_until(ended);
        if let Err(error) = &resumed {
            health
                .lock()
                .expect("follow health lock")
                .attempt_failed(error);
            // A held pass sends nothing, so no drain learns the server is out of reach.
            if error.is_unreachable() && !std::mem::replace(&mut unreachable, true) {
                let _ = wakes.send(Wake::Reach(Some(error.to_string())));
            }
        }
        let mut recovered = matches!(resumed, Ok(Some(_)));
        let resumed_ok = resumed.is_ok();
        let followed = resumed
            .and_then(|hydrated| {
                if hydrated.is_some() || was_failing {
                    let _ = wakes.send(Wake::Server(crate::clock::now(), None));
                }
                folder.core().follow_observed(
                    refill,
                    unreachable,
                    |change| {
                        let _ = wakes.send(match &change.event {
                            crate::ChangeEvent::ServerUnreachable(error) => {
                                let server_fails = folder.heard_failing(error);
                                unreachable |= server_fails;
                                if !server_fails {
                                    Wake::Retrying(error.clone(), retry)
                                } else if error.is_rate_limited() {
                                    Wake::Limited(error.retry_after())
                                } else {
                                    Wake::Reach(Some(error.to_string()))
                                }
                            }
                            crate::ChangeEvent::ServerReachable => {
                                unreachable = false;
                                Wake::Reach(None)
                            }
                            _ => Wake::Server(crate::clock::now(), change.item_id.clone()),
                        });
                    },
                    |stream| {
                        recovered |= stream.live();
                        if matches!(stream, crate::catch_up::Stream::Checked { .. }) {
                            folder.heard_well();
                        }
                        if health.lock().expect("follow health lock").observe(stream) {
                            let _ = wakes.send(Wake::Checked);
                        }
                    },
                )
            })
            .map_err(|error| folder.stopped_if_rolled_back(error))
            .inspect_err(|error| {
                folder.heard_failing(error);
            });
        if recovered {
            retry = RETRY_FIRST;
            said = None;
        }
        if !ended.load(Ordering::SeqCst) && refill.swap(false, Ordering::SeqCst) && resumed_ok {
            continue;
        }
        match followed {
            Ok(_) => break,
            Err(CoreError::Canceled) if ended.load(Ordering::SeqCst) => break,
            Err(error @ CoreError::CopyExpired { .. })
                if !needs_adding_again(&error) && (resumed_ok || !super::unproven(&error)) => {}
            // A pass's request expired the copy as the stream sent an event.
            Err(error) if super::copy_changed(&error) => {}
            Err(error)
                if error.is_environmental()
                    || super::unproven(&error)
                    || matches!(error, CoreError::StoreBusy(_)) =>
            {
                let (wait, next) = retry_schedule(retry, &error);
                if said.is_none() || (said == Some(false) && refilling) {
                    let _ = wakes.send(if refilling {
                        Wake::QueryWaits(error, wait)
                    } else {
                        Wake::Retrying(error, wait)
                    });
                    said = Some(refilling);
                }
                wait_unless_stopped(ended, wait);
                retry = next;
            }
            Err(error) => {
                let _ = wakes.send(Wake::Ended(error.clone()));
                return Err(error);
            }
        }
    }
    Ok(())
}

fn look(mut requests: Requests, ended: &AtomicBool, asked: &AtomicBool, wakes: mpsc::Sender<Wake>) {
    while !ended.load(Ordering::SeqCst) {
        if requests.asked() {
            asked.store(true, Ordering::SeqCst);
            let _ = wakes.send(Wake::Asked);
            return;
        }
        wait_unless_stopped(ended, handover::LOOK);
    }
}

/// Milliseconds since the Unix epoch on the engine's wall clock before which the server asked for no write. Kept in the store so a restarted watch waits it out.
pub(super) const SEND_AGAIN_AT: &str = "folder_send_again_at";

impl Folder {
    /// A different file with the same size, time and bytes is not that file: a later rename of it would move no item.
    pub(super) fn stands_as_read(&self, path: &Path) -> bool {
        self.file_stands_as_read(path).unwrap_or(false)
    }

    fn file_stands_as_read(&self, path: &Path) -> Result<bool, CoreError> {
        let key = super::identity::relative(&self.root, path)?;
        let Ok(metadata) = self.metadata(path) else {
            return Ok(false);
        };
        let Some(stat) = metadata
            .is_file()
            .then(|| super::stat_metadata(&metadata))
            .flatten()
        else {
            return Ok(false);
        };
        let Some(identity) = super::identity::of(&metadata).map(|found| found.key()) else {
            return Ok(false);
        };
        let bound = {
            let conn = self.core.conn()?;
            if super::state::stat_of(&conn, &key)?.as_deref() != Some(stat.as_str()) {
                return Ok(false);
            }
            let Some(bound) = super::state::bound_at(&conn, &key)? else {
                return Ok(false);
            };
            // The last pass found it missing, so its return is news.
            if super::state::journaled_at(&conn, &key, &bound.item_id)?.is_some() {
                return Ok(false);
            }
            bound
        };
        Ok(bound.identity.as_deref() == Some(identity.as_str())
            && bound.held.is_none()
            && !bound.holds_refusal()
            && !bound.untaken()
            && self
                .read(path)
                .is_ok_and(|bytes| super::state::hash(&bytes) == bound.content_hash))
    }

    /// Bound items are excluded to avoid another pass for the echo of an edit this pass sent.
    fn unseen_by_pass(&self, telling: &Telling, applied: Instant, item: Option<&str>) -> bool {
        telling.unseen_by_pull(applied)
            || (telling.scan_began.is_none_or(|began| applied >= began)
                && self.core.conn().is_ok_and(|conn| {
                    super::state::any_held_or_refused(&conn).unwrap_or(true)
                        && item.is_none_or(|item| {
                            super::state::bound_to_item(&conn, item)
                                .map_or(true, |bound| bound.is_none())
                        })
                }))
    }

    fn mark(&self) -> Result<Mark, CoreError> {
        let conn = self.core.conn()?;
        let read = conn.unchecked_transaction()?;
        let mark = Mark {
            revision: crate::store::copy_revision(&read)?,
            generation: crate::reach::generation(&read)?,
            record: super::state::record_digest(&read)?,
        };
        read.commit()?;
        Ok(mark)
    }

    fn left_nothing(&self, pull: &PullReport) -> bool {
        pull.written
            + pull.rewritten
            + pull.moved
            + pull.revived
            + pull.placed
            + pull.ended
            + pull.removed
            + pull.relinked
            + pull.unrelinked
            + pull.unwritten
            + pull.busy
            + pull.absent
            + pull.unplaced
            + pull.unmatched
            + pull.kept
            + pull.paused
            + pull.elsewhere
            == 0
            && !pull.settings.sent
            && !pull.settings.written
            && pull.settings.flagged.is_none()
            && pull.settings.unwritten.is_none()
            && pull.root_gone.is_none()
            && pull.limited.is_none()
    }

    /// folder-sync/watch-rate-limit-handover
    pub(super) fn keep_wait(&self, drain: &crate::DrainReport) -> Result<(), CoreError> {
        let conn = self.core.conn()?;
        if let Some(wait) = rate_limit_wait(drain) {
            let until = crate::clock::system_time() + wait;
            let millis = until
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.as_millis());
            crate::store::meta_set(&conn, SEND_AGAIN_AT, &millis.to_string())
        } else if drain.retry_after_seconds.is_none()
            && (drain.answered > 0 || drain.undelivered > 0)
        {
            crate::store::meta_delete(&conn, SEND_AGAIN_AT)
        } else {
            Ok(())
        }
    }

    /// Never further off than the longest wait a drain keeps, so a wall clock set back cannot hold the watch.
    fn kept_wait(&self) -> Option<Instant> {
        let conn = self.core.conn().ok()?;
        let millis: u64 = crate::store::meta_get(&conn, SEND_AGAIN_AT)
            .ok()??
            .parse()
            .ok()?;
        let until = std::time::UNIX_EPOCH + Duration::from_millis(millis);
        let left = until.duration_since(crate::clock::system_time()).ok()?;
        Some(crate::clock::now() + left.min(crate::error::RETRY_AFTER_MOST))
    }
}

fn rate_limit_wait(drain: &crate::DrainReport) -> Option<Duration> {
    if drain.stopped.is_some() || drain.undelivered == 0 {
        return None;
    }
    drain.retry_after_seconds.map(Duration::from_secs)
}

fn retry_schedule(backoff: Duration, error: &CoreError) -> (Duration, Duration) {
    let wait = error
        .retry_after()
        .map_or(backoff, |named| backoff.max(named));
    (wait, doubled(backoff, RETRY_MOST))
}

fn doubled(wait: Duration, most: Duration) -> Duration {
    (wait * 2).min(most)
}

struct Backoff {
    next: Duration,
    until: Option<Instant>,
}

impl Default for Backoff {
    fn default() -> Backoff {
        Backoff {
            next: RETRY_FIRST,
            until: None,
        }
    }
}

impl Backoff {
    fn waiting(&self, now: Instant) -> bool {
        self.until.is_some_and(|until| now < until)
    }

    fn passed(&mut self, failed: bool, now: Instant) {
        if failed {
            self.until = Some(now + self.next);
            self.next = doubled(self.next, PASS_RETRY_MOST);
        } else {
            self.reset();
        }
    }

    fn reset(&mut self) {
        *self = Backoff::default();
    }
}

fn wait_unless_stopped(stop: &AtomicBool, wait: Duration) {
    crate::clock::wait(stop, wait, Duration::from_millis(250));
}

fn unwatched_every(full_every: Duration) -> Duration {
    #[cfg(debug_assertions)]
    if let Some(millis) = crate::fault::named("unwatched-every").and_then(|ms| ms.parse().ok()) {
        return Duration::from_millis(millis);
    }
    UNWATCHED_EVERY.min(full_every)
}

pub(super) struct Uncounted<'a>(pub(super) &'a Folder);

impl Drop for Uncounted<'_> {
    fn drop(&mut self) {
        if self.0.unwatched.swap(0, Ordering::SeqCst) > 0 {
            self.0.health_observe(false, true, None, None, false);
            self.0.health_send();
        }
    }
}

fn full_due(last: Option<Instant>, now: Instant, every: Duration) -> bool {
    last.is_none_or(|last| now.duration_since(last) >= every)
}

impl Folder {
    pub(super) fn watch_settings(&self, kept: Duration) -> (Option<Lists>, Duration) {
        match self.settings() {
            Ok(settings) => (settings.lists().ok(), settings.full_pass_interval()),
            Err(_) => (None, kept),
        }
    }
}

struct Gate {
    last_change: Instant,
    last_pass: Instant,
}

impl Gate {
    fn new(now: Instant) -> Gate {
        Gate {
            last_change: now,
            last_pass: now,
        }
    }

    /// Never moves the last change back: the loop reads what arrived during a pass in order, after the pass.
    fn changed(&mut self, at: Instant) {
        self.last_change = self.last_change.max(at);
    }

    /// Call at a pass's end: its own reads are events passed over, and from its start a pass longer than a tick would set off the next one.
    fn passed(&mut self, now: Instant) {
        self.last_pass = now;
    }

    /// inotify reports every open, so a reader faster than the tick would otherwise keep the receive from ever timing out.
    fn passed_over_is_due(&self, now: Instant) -> bool {
        now.duration_since(self.last_pass) >= TICK && now.duration_since(self.last_change) >= TICK
    }

    fn due(&self, now: Instant) -> bool {
        now.duration_since(self.last_change) >= SETTLE
            || now.duration_since(self.last_pass) >= HELD_MOST
    }

    fn reads_first(&self, now: Instant) -> bool {
        now.duration_since(self.last_pass) < HELD_MOST
    }

    fn listen_for(&self, now: Instant) -> Duration {
        let settles = (self.last_change + SETTLE).saturating_duration_since(now);
        let held = (self.last_pass + HELD_MOST).saturating_duration_since(now);
        match settles.min(held) {
            left if left.is_zero() => TICK,
            left => left.min(TICK),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Mark {
    revision: u64,
    generation: u64,
    record: [u8; 32],
}

#[derive(Debug, Clone)]
struct Pulled {
    from: Mark,
    barred: Barred,
    report: PullReport,
}

fn quiet(settings: &SettingsFileReport, scan: &ScanReport, drain: &Drained) -> bool {
    !settings.sent
        && !settings.written
        && settings.flagged.is_none()
        && settings.unwritten.is_none()
        && scan.created
            + scan.updated
            + scan.renamed
            + scan.deleted
            + scan.moved_away
            + scan.requeued
            + scan.waiting
            == 0
        && scan.trashed.is_empty()
        && scan.settling.is_empty()
        && drain.report.answered
            + drain.report.held
            + drain.report.undelivered
            + drain.report.unsent
            + drain.report.unmade
            + drain.gave_way
            == 0
        && drain.report.unavailable.is_none()
        && drain.report.stopped.is_none()
        && drain.report.unclaimed_sources.is_empty()
}

fn happened(
    settings: &SettingsFileReport,
    scan: &ScanReport,
    drain: &Drained,
    pull: &PullReport,
) -> bool {
    stirred(settings, scan, drain, pull) || scan.updated + drain.report.answered > 0
}

fn stirred(
    settings: &SettingsFileReport,
    scan: &ScanReport,
    drain: &Drained,
    pull: &PullReport,
) -> bool {
    scan.created
        + scan.renamed
        + scan.deleted
        + scan.moved_away
        + scan.requeued
        + drain.gave_way
        + pull.moved
        + pull.removed
        + pull.revived
        + usize::from(settings.sent)
        > 0
}

#[derive(Debug, Default)]
pub(super) struct Telling {
    standing: Option<Standing>,
    unreachable: bool,
    unsettled: Option<&'static str>,
    /// What the drains of passes that waited on `folder-setup/own-write-unread` did, told by the next pass that reads the folder.
    unread: Option<Drained>,
    failing: bool,
    /// Passes in a row that an answer ended by expiring the copy, with none completed between them.
    expired: usize,
    gone: bool,
    rejudged: HashSet<String>,
    health_changed: bool,
    at_rest: bool,
    key_due: Option<Instant>,
    kept_look: Option<Instant>,
    writer_look: Option<Instant>,
    writer_wait: Duration,
    pub(super) unwatched_due: Option<Instant>,
    scan_began: Option<Instant>,
    pull_began: Option<Instant>,
    pulled: Option<Pulled>,
    selection: Selection,
    #[cfg(test)]
    pulls: usize,
}

impl Telling {
    // Whether files held again after judging call for a pass, which they do once for each file until a pass finds none held again.
    fn rejudge(&mut self, held_again: HashSet<String>) -> bool {
        let new = !held_again.is_subset(&self.rejudged);
        self.rejudged = held_again;
        new
    }

    fn rests(&self, full: bool, changed: bool) -> bool {
        !full
            && !changed
            && self.at_rest
            && self.key_due.is_none_or(|due| crate::clock::now() < due)
            && self.kept_look.is_none_or(|due| crate::clock::now() < due)
            && self.writer_look.is_none_or(|due| crate::clock::now() < due)
            && self
                .unwatched_due
                .is_none_or(|due| crate::clock::now() < due)
    }

    /// The follow applies a change before it tells it, so a change told before the pull began was in the copy the pull read.
    fn unseen_by_pull(&self, applied: Instant) -> bool {
        self.pull_began.is_none_or(|began| applied >= began)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Standing {
    undelivered: usize,
    stopped: Option<String>,
    lost: usize,
    unreached: usize,
    carried: usize,
    directories: Vec<(String, String)>,
    secrets: Vec<String>,
    settling: Vec<String>,
    warnings: Vec<Flagged>,
    unwritten: usize,
    busy: usize,
    outside: usize,
    unsuited: usize,
    unplaced: usize,
    absent: usize,
    kept: usize,
    unmatched: usize,
    settings: Option<String>,
    flagged: Vec<Flagged>,
    uncarried: Vec<Uncarried>,
    embeds: Vec<Flagged>,
    registry: Option<String>,
    unsure: Vec<Unsure>,
    paused: (usize, usize, usize, usize),
    lookup_refused: Option<String>,
}

impl Standing {
    fn same_notices(&self, other: &Standing) -> bool {
        self.registry == other.registry
            && self.unsure == other.unsure
            && self.paused == other.paused
            && self.uncarried == other.uncarried
            && self.directories == other.directories
            && self.secrets == other.secrets
            && self.settling == other.settling
            && self.warnings == other.warnings
            && self.flagged == other.flagged
            && self.embeds == other.embeds
            && self.settings == other.settings
    }
}

impl Telling {
    fn unsettled(&mut self, error: &CoreError) -> Option<WatchEvent> {
        (self.unsettled.replace(error.code()) != Some(error.code())).then(|| WatchEvent::Retrying {
            error: error.clone(),
            wait: TICK,
        })
    }

    fn settled(&mut self) {
        self.unsettled = None;
    }

    fn reach(&mut self, lost: Option<String>) -> Option<WatchEvent> {
        match lost {
            Some(reason) if !self.unreachable => {
                self.unreachable = true;
                self.health_changed = true;
                Some(WatchEvent::Reach(Some(reason)))
            }
            None if self.unreachable => {
                self.unreachable = false;
                self.health_changed = true;
                Some(WatchEvent::Reach(None))
            }
            _ => None,
        }
    }

    fn passed(
        &mut self,
        full: bool,
        settings: SettingsFileReport,
        scan: ScanReport,
        drain: Drained,
        pull: PullReport,
    ) -> Option<WatchEvent> {
        let mut scan = scan;
        if scan.lookup_refused.is_none()
            && !scan.lookup_answered
            && let Some(before) = &self.standing
        {
            scan.lookup_refused = before.lookup_refused.clone();
        }
        let happened = happened(&settings, &scan, &drain, &pull);
        let judged: Vec<Flagged> = drain.flagged.iter().chain(&scan.flagged).cloned().collect();
        let flagged = super::merged_flagged(&judged, &pull.flagged);
        let mut embeds: Vec<Flagged> = Vec::new();
        for embed in scan.embeds.iter().chain(&pull.embeds) {
            if !embeds.iter().any(|said| same_line(said, embed)) {
                embeds.push(embed.clone());
            }
        }
        if !full && let Some(before) = &self.standing {
            for embed in &before.embeds {
                if !embeds.iter().any(|said| same_line(said, embed)) {
                    embeds.push(embed.clone());
                }
            }
        }
        let now = Standing {
            undelivered: drain.report.undelivered,
            stopped: drain.report.stopped.clone(),
            paused: (
                scan.paused,
                pull.paused,
                scan.paused_additions,
                scan.held_outside,
            ),
            lost: scan.lost,
            unreached: scan.unreached,
            carried: scan.carried,
            directories: scan
                .directories
                .iter()
                .map(|dir| (dir.path.clone(), dir.reason.clone()))
                .collect(),
            secrets: scan.secrets.clone(),
            settling: scan.settling.clone(),
            warnings: scan.warnings.clone(),
            unwritten: pull.unwritten,
            busy: pull.busy,
            outside: pull.outside,
            unsuited: pull.unsuited,
            unplaced: pull.unplaced,
            absent: pull.absent,
            kept: pull.kept,
            unmatched: pull.unmatched,
            settings: settings
                .flagged
                .clone()
                .or(pull.settings.flagged.clone())
                .or(settings.unwritten.clone())
                .or(pull.settings.unwritten.clone()),
            flagged: flagged.clone(),
            uncarried: pull.uncarried.clone(),
            embeds: embeds.clone(),
            registry: scan.registry.clone(),
            unsure: scan.unsure.clone(),
            lookup_refused: scan.lookup_refused.clone(),
        };
        let before = self.standing.replace(now.clone());
        let changed = before.as_ref() != Some(&now);
        let unplaced_changed = before
            .as_ref()
            .is_none_or(|before| before.unplaced != now.unplaced);
        let stopped_changed = before
            .as_ref()
            .is_none_or(|before| before.stopped != now.stopped);
        let notices_changed = before
            .as_ref()
            .is_none_or(|before| !before.same_notices(&now));
        let lookup_changed = before
            .as_ref()
            .map_or(now.lookup_refused.is_some(), |before| {
                before.lookup_refused != now.lookup_refused
            });
        (happened || changed).then(|| {
            WatchEvent::Passed(Box::new(WatchPass {
                settings,
                scan,
                drain,
                pull,
                flagged,
                embeds,
                unplaced_changed,
                stopped_changed,
                notices_changed,
                lookup_changed,
            }))
        })
    }
}

fn same_line(one: &Flagged, other: &Flagged) -> bool {
    one.path == other.path && one.reason == other.reason
}

#[derive(Debug, Default)]
struct PassRate {
    recent: std::collections::VecDeque<Instant>,
}

impl PassRate {
    const WINDOW: Duration = Duration::from_secs(60);

    fn started(&mut self, now: Instant) -> Option<usize> {
        while self
            .recent
            .front()
            .is_some_and(|at| now.saturating_duration_since(*at) >= Self::WINDOW)
        {
            self.recent.pop_front();
        }
        self.recent.push_back(now);
        if self.recent.len() as u64 <= Self::WINDOW.as_secs() {
            return None;
        }
        let count = self.recent.len();
        self.recent.clear();
        Some(count)
    }
}

fn hydrated_by_the_follow(error: &CoreError) -> bool {
    matches!(
        error,
        CoreError::HydrationIncomplete | CoreError::CopyExpired { .. }
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_refused_credential_is_said_with_the_server_and_what_waits() {
        let said = super::credential_refused_said(
            "https://one.test",
            &crate::CoreError::SignedOut {
                origin: "https://one.test".into(),
            },
        );
        assert!(
            said.starts_with("the server at https://one.test refused this watch's credential (")
        );
        assert!(said.ends_with("changes not yet sent wait until a working credential is kept"));
    }

    #[test]
    fn a_follow_that_ends_signed_out_is_the_credentials_and_one_that_ends_otherwise_is_not() {
        use super::{WatchError, follow_ended};
        use crate::CoreError;
        let out = || CoreError::SignedOut {
            origin: "http://localhost:8600".into(),
        };
        for error in [
            out(),
            CoreError::RenewalFailed(Box::new(out())),
            CoreError::Unauthorized {
                server: Some(crate::error::ServerAnswer::status_only(401)),
                code: "unauthorized".into(),
                message: "refused".into(),
            },
        ] {
            assert!(
                matches!(follow_ended::<()>(error), WatchError::CredentialRefused(_)),
                "a credential that ended is the credential's"
            );
        }
        // The witness: the follow's other endings stay as they were.
        assert!(matches!(
            follow_ended::<()>(CoreError::NoServer),
            WatchError::FollowEnded(_)
        ));
        assert!(matches!(
            follow_ended::<()>(CoreError::Fault("panic".into())),
            WatchError::Core(_)
        ));
    }

    #[test]
    fn a_failed_hydration_is_told_to_the_next_attempt_and_a_local_fault_is_not() {
        let mut health = super::FollowHealth::default();
        health.attempt_failed(&crate::CoreError::Network("down".into()));
        assert!(health.begin_attempt(), "the failure is told to the next");
        assert!(!health.hydration_failing, "the retry filling");
        health.attempt_failed(&crate::CoreError::StorageFull("full".into()));
        health.attempt_failed(&crate::CoreError::Io("read".into()));
        assert!(!health.begin_attempt(), "a local fault");
    }

    #[test]
    fn health_markers_are_consumed_once_and_invalidated_by_lost_or_incomplete_follow() {
        let mut health = super::FollowHealth::default();
        assert!(!health.available());
        health.observe(crate::catch_up::Stream::Checked { live: true });
        assert!(health.available());
        health.consumed = health.generation;
        assert!(
            !health.available(),
            "quiet refresh cannot claim another success"
        );
        health.observe(crate::catch_up::Stream::Checked { live: true });
        assert!(health.available());
        health.observe(crate::catch_up::Stream::Behind);
        assert!(
            !health.available(),
            "a lost or incomplete follow cannot authorise success"
        );
    }

    #[test]
    fn a_pass_sends_only_once_the_stream_open_now_passed_its_restore_checks() {
        use crate::catch_up::Stream;
        let mut health = super::FollowHealth::default();
        assert!(!health.checked, "before any stream");
        assert!(
            !health.observe(Stream::Behind),
            "an event before the checks"
        );
        assert!(!health.checked);
        assert!(
            !health.observe(Stream::Checked { live: false }),
            "no pass was held back"
        );
        assert!(!health.observe(Stream::Closed));
        health.held_back = true;
        assert!(health.observe(Stream::Checked { live: false }), "told once");
        assert!(health.checked);
        assert!(
            !health.observe(Stream::Checked { live: true }),
            "not told again"
        );
        assert!(!health.observe(Stream::Behind));
        assert!(health.checked, "an event after the checks keeps them");
        assert!(!health.observe(Stream::Closed));
        assert!(!health.checked, "a new stream is checked again");
        health.held_back = true;
        assert!(health.observe(Stream::Checked { live: true }));
    }

    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn an_event_passed_over_runs_a_pass_only_a_tick_after_both_the_last_pass_and_change() {
        let under = Duration::from_millis(900);
        let due = |since_pass: Duration, since_change: Duration| {
            let now = Instant::now() + 10 * SECOND;
            Gate {
                last_change: now - since_change,
                last_pass: now - since_pass,
            }
            .passed_over_is_due(now)
        };
        assert!(due(SECOND, 5 * SECOND));
        assert!(!due(under, 5 * SECOND));
        assert!(!due(5 * SECOND, under));
        assert!(!due(under, under));
    }

    #[test]
    fn steady_changes_hold_a_pass_off_for_a_bounded_time() {
        let every = Duration::from_millis(500);
        let start = Instant::now();
        let mut gate = Gate::new(start);
        let mut passes = Vec::new();
        let mut at = start;
        while at < start + 30 * SECOND {
            at += every;
            gate.changed(at);
            if gate.due(at) {
                passes.push(at);
                gate.passed(at);
            }
        }
        assert!(
            !passes.is_empty(),
            "no pass ran in thirty seconds of a file changing twice a second, \
             so nothing from the server reached the folder and no other file \
             reached the server"
        );
        let waits: Vec<Duration> = std::iter::once(start)
            .chain(passes.iter().copied())
            .zip(passes.iter().copied())
            .map(|(before, after)| after - before)
            .collect();
        let longest = waits.iter().max().copied().unwrap_or_default();
        assert!(
            longest <= HELD_MOST + every,
            "a pass was held off for {longest:?} by changes that never settled"
        );

        let quiet = at + SETTLE;
        assert!(gate.due(quiet));
        assert!(!Gate::new(at).due(at + SETTLE / 2));
    }

    #[test]
    fn the_watch_listens_only_for_the_settle_time_that_is_left() {
        let now = Instant::now() + 10 * SECOND;
        let gate = |since_change: Duration, since_pass: Duration| Gate {
            last_change: now - since_change,
            last_pass: now - since_pass,
        };
        let ms = Duration::from_millis;
        assert_eq!(gate(ms(0), SECOND).listen_for(now), SETTLE);
        assert_eq!(gate(ms(100), SECOND).listen_for(now), ms(150));
        assert_eq!(gate(ms(10), HELD_MOST - ms(40)).listen_for(now), ms(40));
        // Witness: with nothing to settle it waits out a tick.
        assert!(gate(SETTLE, SECOND).due(now));
        assert_eq!(gate(SETTLE, SECOND).listen_for(now), TICK);
        assert_eq!(gate(5 * SECOND, SECOND).listen_for(now), TICK);
    }

    #[test]
    fn a_change_that_arrived_during_a_pass_settles_from_when_it_arrived() {
        let start = Instant::now();
        let mut gate = Gate::new(start);
        let delivered = start + SECOND;
        let ended = start + 3 * SECOND;
        gate.changed(delivered);
        gate.passed(ended);
        assert!(
            gate.due(ended),
            "a file written two seconds before the pass ended is read at once"
        );
        // Witness: a change that arrives as the pass ends still settles first.
        gate.changed(ended);
        assert!(!gate.due(ended));
        assert!(gate.due(ended + SETTLE));
    }

    #[test]
    fn a_change_heard_late_does_not_move_the_last_change_back() {
        let start = Instant::now();
        let mut gate = Gate::new(start);
        gate.changed(start + 3 * SECOND);
        gate.changed(start + SECOND);
        gate.passed(start + 3 * SECOND);
        assert!(!gate.due(start + 3 * SECOND));
        assert!(gate.due(start + 3 * SECOND + SETTLE));
    }

    #[test]
    fn events_waiting_are_read_before_a_pass_unless_the_ceiling_is_reached() {
        let now = Instant::now() + 10 * SECOND;
        let gate = |since_pass: Duration| Gate {
            last_change: now - 10 * SECOND,
            last_pass: now - since_pass,
        };
        assert!(gate(SECOND).reads_first(now));
        assert!(gate(HELD_MOST - Duration::from_millis(1)).reads_first(now));
        // Witness: past the ceiling the gate is asked whatever waits.
        assert!(!gate(HELD_MOST).reads_first(now));
    }

    #[test]
    fn a_tick_leaves_a_folder_at_rest_be_until_the_look_at_what_cannot_be_watched_is_due() {
        let at_rest = |unwatched_due: Option<Instant>| Telling {
            at_rest: true,
            unwatched_due,
            ..Telling::default()
        };
        assert!(at_rest(None).rests(false, false));
        let now = crate::clock::now();
        assert!(at_rest(Some(now + Duration::from_secs(60))).rests(false, false));
        // The witness: a look that is due ends the rest.
        assert!(!at_rest(Some(now)).rests(false, false));
        assert_eq!(
            unwatched_every(Duration::from_secs(600)),
            UNWATCHED_EVERY,
            "a look comes well inside the default full pass"
        );
        assert_eq!(
            unwatched_every(Duration::from_secs(10)),
            Duration::from_secs(10),
            "and never later than a shorter full pass"
        );
    }

    #[test]
    fn a_server_change_told_before_the_last_pull_began_starts_no_pass() {
        let began = Instant::now() + SECOND;
        let telling = Telling {
            pull_began: Some(began),
            ..Telling::default()
        };
        // The witness: one applied as the pull began, or later, is not in it.
        assert!(telling.unseen_by_pull(began));
        assert!(telling.unseen_by_pull(began + SECOND));
        assert!(!telling.unseen_by_pull(began - Duration::from_millis(1)));
        assert!(Telling::default().unseen_by_pull(began));
    }

    #[test]
    fn a_server_change_applied_between_the_scan_and_the_pull_starts_a_pass_where_a_file_is_held() {
        let (_dir, folder, _server, _passes, bound_item) =
            super::super::quiet_watch_tests::held_note();
        let scan_began = Instant::now();
        let telling = Telling {
            scan_began: Some(scan_began),
            pull_began: Some(scan_began + 2 * SECOND),
            ..Telling::default()
        };
        let between = scan_began + SECOND;
        assert!(
            folder.unseen_by_pass(&telling, between, Some("an-item-no-file-is-bound-to")),
            "a new item the scan did not see, with a file held, started no pass"
        );
        assert!(
            folder.unseen_by_pass(&telling, between, None),
            "a change naming no item, with a file held, started no pass"
        );
        assert!(!folder.unseen_by_pass(&telling, between, Some(&bound_item)));
        assert!(!folder.unseen_by_pass(
            &telling,
            scan_began - Duration::from_millis(1),
            Some("an-item-no-file-is-bound-to")
        ));
        assert!(folder.unseen_by_pass(&telling, scan_began + 2 * SECOND, Some(&bound_item)));
        let (_dir, quiet, _server, _passes) = crate::folder::test_support::watched_notes(&["a.md"]);
        assert!(
            !quiet.unseen_by_pass(&telling, between, Some("an-item-no-file-is-bound-to")),
            "the pull read it and nothing is held, yet a pass would run"
        );
    }

    #[test]
    fn an_edit_a_pass_sent_and_wrote_back_leaves_no_work_for_a_tick() {
        let settings = SettingsFileReport::default();
        let mut scan = heard_nothing();
        scan.updated = 1;
        let mut drain = drained();
        drain.report.answered = 1;
        let mut pull = PullReport {
            rewritten: 1,
            written: 1,
            ..PullReport::default()
        };
        assert!(!stirred(&settings, &scan, &drain, &pull));
        assert!(happened(&settings, &scan, &drain, &pull));
        // The witness: a file the pass has yet to see made, or moved, is work.
        scan.created = 1;
        assert!(stirred(&settings, &scan, &drain, &pull));
        scan.created = 0;
        pull.moved = 1;
        assert!(stirred(&settings, &scan, &drain, &pull));
    }

    #[test]
    fn a_failed_hydration_is_tried_again_after_a_wait_that_doubles_to_thirty_seconds() {
        let failing = CoreError::Network("refused".into());
        let mut backoff = RETRY_FIRST;
        let mut waits = Vec::new();
        for _ in 0..7 {
            let (wait, next) = retry_schedule(backoff, &failing);
            waits.push(wait.as_secs());
            backoff = next;
        }
        assert_eq!(waits, [1, 2, 4, 8, 16, 30, 30]);
    }

    #[test]
    fn a_pass_that_left_writes_under_a_rate_limit_is_followed_when_it_ends() {
        let mut limited = drained().report;
        limited.undelivered = 4;
        limited.unavailable = Some("the server asked to be left alone".into());
        limited.retry_after_seconds = Some(3);
        assert_eq!(rate_limit_wait(&limited), Some(Duration::from_secs(3)));
        let mut sent = limited.clone();
        sent.undelivered = 0;
        assert_eq!(rate_limit_wait(&sent), None, "nothing is left to send");
        let mut unnamed = limited.clone();
        unnamed.retry_after_seconds = None;
        assert_eq!(rate_limit_wait(&unnamed), None, "the server named no wait");
        let mut refused = limited;
        refused.stopped = Some("the server refused the credential".into());
        assert_eq!(rate_limit_wait(&refused), None);
    }

    #[test]
    fn a_rate_limit_is_waited_out_as_long_as_it_names() {
        let limited = |seconds| CoreError::RateLimited {
            code: "rate_limited".into(),
            message: String::new(),
            retry_after_seconds: Some(seconds),
            details: None,
            request_id: None,
        };
        assert_eq!(
            retry_schedule(SECOND, &limited(45)),
            (45 * SECOND, 2 * SECOND)
        );
        assert_eq!(retry_schedule(4 * SECOND, &limited(1)).0, 4 * SECOND);
    }

    #[test]
    fn passes_are_reported_only_when_a_minute_of_them_exceeds_one_a_second() {
        let start = Instant::now();
        let at = |seconds: f64| start + Duration::from_secs_f64(seconds);
        let mut rate = PassRate::default();
        for step in 0..60 {
            assert_eq!(rate.started(at(step as f64 * 0.5)), None);
        }
        assert_eq!(rate.started(at(30.0)), Some(61));
        for second in 31..300 {
            assert_eq!(rate.started(at(second as f64)), None);
        }
        for step in 0..60 {
            assert_eq!(rate.started(at(400.0 + step as f64 * 0.01)), None);
        }
        assert_eq!(rate.started(at(401.0)), Some(61));
    }

    #[test]
    fn passes_that_stop_and_start_again_are_not_counted_over_more_than_a_minute() {
        let start = Instant::now();
        let at = |seconds: f64| start + Duration::from_secs_f64(seconds);
        let mut rate = PassRate::default();
        for step in 0..40 {
            assert_eq!(rate.started(at(step as f64 * 0.1)), None);
        }
        for step in 0..30 {
            assert_eq!(rate.started(at(600.0 + step as f64 * 0.1)), None);
        }
        // The witness: thirty-one more within the same minute are told.
        for step in 30..60 {
            rate.started(at(600.0 + step as f64 * 0.1));
        }
        assert_eq!(rate.started(at(606.0)), Some(61));
    }

    #[test]
    fn the_first_pass_reads_every_file_and_then_one_each_interval() {
        let now = Instant::now();
        assert!(full_due(None, now, FULL_PASS));
        assert!(!full_due(Some(now), now + FULL_PASS - SECOND, FULL_PASS));
        assert!(full_due(Some(now), now + FULL_PASS, FULL_PASS));
        let hour = Duration::from_secs(3600);
        assert!(!full_due(Some(now), now + FULL_PASS, hour));
        assert!(full_due(Some(now), now + hour, hour));
        assert_eq!(FULL_PASS, Duration::from_secs(600));
    }

    #[test]
    fn a_later_drain_that_leaves_writes_undelivered_with_no_wait_ends_the_kept_wait() {
        let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let db = dir.path().join(super::super::STATE_DIR).join("core.sqlite");
        std::fs::create_dir_all(db.parent().unwrap()).unwrap();
        let core = super::super::working(crate::Core::open(&db, None).unwrap()).unwrap();
        super::super::settings_file::bind(&core, "folder").unwrap();
        drop(core);
        let folder = Folder::open(
            dir.path(),
            Some(crate::Server {
                url: "http://127.0.0.1:9".into(),
                key: "fixture".into(),
            }),
        )
        .unwrap();
        let limited = || {
            let mut report = drained().report;
            report.undelivered = 2;
            report.retry_after_seconds = Some(30);
            report
        };
        folder.keep_wait(&limited()).unwrap();
        assert!(
            folder.kept_wait().is_some(),
            "a rate limit's wait was not kept"
        );
        folder.keep_wait(&drained().report).unwrap();
        assert!(folder.kept_wait().is_some());

        let mut unavailable = drained().report;
        unavailable.undelivered = 1;
        unavailable.unavailable = Some("the server could not be reached".into());
        folder.keep_wait(&unavailable).unwrap();
        assert!(
            folder.kept_wait().is_none(),
            "a later drain left writes undelivered with no wait, and the older wait was kept"
        );

        folder.keep_wait(&limited()).unwrap();
        let mut answered = drained().report;
        answered.answered = 1;
        folder.keep_wait(&answered).unwrap();
        assert!(folder.kept_wait().is_none());
    }

    fn drained() -> Drained {
        Drained {
            report: crate::DrainReport {
                answered: 0,
                held: 0,
                undelivered: 0,
                unsent: 0,
                unmade: 0,
                unavailable: None,
                limited: false,
                verdicts: Vec::new(),
                stopped: None,
                refused_by: None,
                unclaimed_sources: Vec::new(),
                retry_after_seconds: None,
            },
            gave_way: 0,
            withdrawn: std::collections::HashSet::new(),
            flagged: Vec::new(),
            judging: Judging::default(),
        }
    }

    fn told(telling: &mut Telling, full: bool, scan: ScanReport, pull: PullReport) -> bool {
        telling
            .passed(full, SettingsFileReport::default(), scan, drained(), pull)
            .is_some()
    }

    fn embed(path: &str) -> Flagged {
        Flagged {
            path: path.into(),
            flag: "embed",
            reason: "embeds a file the folder does not hold".into(),
            item: None,
            over_limit: false,
        }
    }

    #[test]
    fn a_pass_is_told_when_it_does_something_and_a_standing_condition_once() {
        let mut telling = Telling::default();
        assert!(
            told(
                &mut telling,
                true,
                ScanReport::default(),
                PullReport::default()
            ),
            "the first pass is told, so the caller hears the folder's state"
        );
        assert!(!told(
            &mut telling,
            false,
            ScanReport::default(),
            PullReport::default()
        ));
        let created = ScanReport {
            created: 1,
            ..ScanReport::default()
        };
        assert!(told(&mut telling, false, created, PullReport::default()));
        let held = ScanReport {
            secrets: vec![".env".into()],
            ..ScanReport::default()
        };
        assert!(told(
            &mut telling,
            false,
            held.clone(),
            PullReport::default()
        ));
        assert!(!told(&mut telling, false, held, PullReport::default()));
        assert!(
            told(
                &mut telling,
                false,
                ScanReport::default(),
                PullReport::default()
            ),
            "a condition that clears is told"
        );
    }

    fn pass_of(telling: &mut Telling, scan: ScanReport) -> Option<WatchPass> {
        match telling.passed(
            false,
            SettingsFileReport::default(),
            scan,
            drained(),
            PullReport::default(),
        ) {
            Some(WatchEvent::Passed(pass)) => Some(*pass),
            _ => None,
        }
    }

    #[test]
    fn a_pass_waiting_out_a_delete_s_grace_is_not_told() {
        let mut telling = Telling::default();
        assert!(told(
            &mut telling,
            true,
            ScanReport::default(),
            PullReport::default()
        ));
        let waiting = ScanReport {
            missing: 1,
            secrets: vec![".env".into()],
            ..ScanReport::default()
        };
        assert!(told(
            &mut telling,
            false,
            waiting.clone(),
            PullReport::default()
        ));
        for _ in 0..3 {
            assert!(!told(
                &mut telling,
                false,
                waiting.clone(),
                PullReport::default()
            ));
        }
        let deleted = ScanReport {
            deleted: 1,
            ..waiting
        };
        assert!(
            told(&mut telling, false, deleted, PullReport::default()),
            "the pass that sends the delete is told"
        );
    }

    #[test]
    fn a_standing_notice_is_told_again_only_where_it_changes() {
        let mut telling = Telling::default();
        let held = |secrets: &[&str], created| ScanReport {
            created,
            secrets: secrets.iter().map(|name| name.to_string()).collect(),
            ..ScanReport::default()
        };
        let first = pass_of(&mut telling, held(&[".env"], 0)).unwrap();
        assert!(first.notices_changed, "the first pass says what stands");
        let eventful = pass_of(&mut telling, held(&[".env"], 1)).unwrap();
        assert!(
            !eventful.notices_changed,
            "a pass that created a file said the standing secret again"
        );
        let more = pass_of(&mut telling, held(&[".env", "id_rsa"], 1)).unwrap();
        assert!(more.notices_changed, "a second secret is news");
        let cleared = pass_of(&mut telling, held(&[], 0)).unwrap();
        assert!(cleared.notices_changed, "a notice that clears is told");
    }

    fn refused() -> ScanReport {
        ScanReport {
            lookup_refused: Some("links by name wait".into()),
            ..ScanReport::default()
        }
    }

    fn answered() -> ScanReport {
        ScanReport {
            lookup_answered: true,
            ..ScanReport::default()
        }
    }

    fn heard_nothing() -> ScanReport {
        ScanReport::default()
    }

    fn passed_with(telling: &mut Telling, full: bool, scan: ScanReport) -> Option<WatchPass> {
        match telling.passed(
            full,
            SettingsFileReport::default(),
            scan,
            drained(),
            PullReport::default(),
        ) {
            Some(WatchEvent::Passed(pass)) => Some(*pass),
            _ => None,
        }
    }

    #[test]
    fn a_refused_title_lookup_is_told_once_while_it_stands_and_again_when_it_clears() {
        let mut telling = Telling::default();
        let first = passed_with(&mut telling, true, refused()).unwrap();
        assert!(first.lookup_changed, "the refusal was not told");
        assert_eq!(
            first.scan.lookup_refused.as_deref(),
            Some("links by name wait")
        );
        assert!(
            passed_with(&mut telling, true, refused()).is_none(),
            "a full pass told the standing refusal again"
        );
        let cleared = passed_with(&mut telling, true, answered()).unwrap();
        assert!(cleared.lookup_changed, "a cleared refusal was not told");
        assert_eq!(cleared.scan.lookup_refused, None);
        assert!(
            passed_with(&mut telling, true, heard_nothing()).is_none(),
            "a cleared refusal came back"
        );
    }

    #[test]
    fn a_refusal_stands_through_a_pass_that_heard_nothing_of_the_server() {
        for full in [true, false] {
            let mut telling = Telling::default();
            passed_with(&mut telling, true, refused()).unwrap();
            assert!(
                passed_with(&mut telling, full, heard_nothing()).is_none(),
                "a pass that asked the server nothing lifted the refusal (full: {full})"
            );
            // The witness: the same pass lifts it where the server answered.
            let lifted = passed_with(&mut telling, full, answered()).unwrap();
            assert!(lifted.lookup_changed, "full: {full}");
            assert_eq!(lifted.scan.lookup_refused, None, "full: {full}");
        }
    }

    #[test]
    fn a_quick_pass_that_hears_the_server_answer_lifts_the_refusal_and_it_stays_lifted() {
        let mut telling = Telling::default();
        passed_with(&mut telling, true, refused()).unwrap();
        let lifted = passed_with(&mut telling, false, answered()).unwrap();
        assert!(lifted.lookup_changed);
        assert_eq!(lifted.scan.lookup_refused, None);
        for full in [false, true] {
            assert!(
                passed_with(&mut telling, full, heard_nothing()).is_none(),
                "the old refusal was put back by a pass that heard nothing (full: {full})"
            );
        }
    }

    #[test]
    fn a_quick_pass_that_hears_a_refusal_sets_it() {
        let mut telling = Telling::default();
        passed_with(&mut telling, true, answered()).unwrap();
        let set = passed_with(&mut telling, false, refused()).unwrap();
        assert!(set.lookup_changed);
        assert_eq!(
            set.scan.lookup_refused.as_deref(),
            Some("links by name wait")
        );
    }

    #[test]
    fn a_refusal_heard_beside_an_answered_call_stands() {
        let mut telling = Telling::default();
        let both = ScanReport {
            lookup_answered: true,
            ..refused()
        };
        let first = passed_with(&mut telling, true, both).unwrap();
        assert_eq!(
            first.scan.lookup_refused.as_deref(),
            Some("links by name wait")
        );
    }

    #[test]
    fn a_new_notice_does_not_say_the_standing_lookup_refusal_again() {
        let mut telling = Telling::default();
        passed_with(&mut telling, true, refused()).unwrap();
        let more = passed_with(
            &mut telling,
            true,
            ScanReport {
                secrets: vec![".env".into()],
                ..heard_nothing()
            },
        )
        .unwrap();
        assert!(more.notices_changed, "the witness: the secret is news");
        assert!(
            !more.lookup_changed,
            "an unchanged refusal was told again beside a new notice"
        );
    }

    #[test]
    fn a_paused_removal_is_not_a_change_at_every_pass() {
        let mut telling = Telling::default();
        let paused = ScanReport {
            missing: 40,
            paused: 40,
            ..ScanReport::default()
        };
        assert!(told(
            &mut telling,
            true,
            paused.clone(),
            PullReport::default()
        ));
        assert!(!told(&mut telling, false, paused, PullReport::default()));
    }

    #[test]
    fn two_items_not_written_at_one_path_are_each_told() {
        let not_written = |item: &str| Flagged {
            path: "id_rsa".into(),
            flag: "outside",
            reason: "the folder's lists do not take the path".into(),
            item: Some(item.into()),
            over_limit: false,
        };
        let mut telling = Telling::default();
        let Some(WatchEvent::Passed(pass)) = telling.passed(
            true,
            SettingsFileReport::default(),
            ScanReport::default(),
            drained(),
            PullReport {
                outside: 2,
                flagged: vec![not_written("one"), not_written("two")],
                ..PullReport::default()
            },
        ) else {
            panic!("a first pass holding two items back was not told");
        };
        let items: Vec<Option<&str>> = pass
            .flagged
            .iter()
            .map(|file| file.item.as_deref())
            .collect();
        assert_eq!(items, [Some("one"), Some("two")]);
    }

    #[test]
    fn a_quick_pass_carries_the_embeds_the_pass_before_found() {
        let mut telling = Telling::default();
        let found = ScanReport {
            embeds: vec![embed("a.md")],
            ..ScanReport::default()
        };
        telling.passed(
            true,
            SettingsFileReport::default(),
            found,
            drained(),
            PullReport::default(),
        );
        let Some(WatchEvent::Passed(pass)) = telling.passed(
            false,
            SettingsFileReport::default(),
            ScanReport {
                created: 1,
                ..ScanReport::default()
            },
            drained(),
            PullReport {
                embeds: vec![embed("b.md"), embed("b.md")],
                ..PullReport::default()
            },
        ) else {
            panic!("a pass that created a file was not told");
        };
        let paths: Vec<&str> = pass
            .embeds
            .iter()
            .map(|embed| embed.path.as_str())
            .collect();
        assert_eq!(paths, ["b.md", "a.md"]);
        assert!(told(
            &mut telling,
            true,
            ScanReport::default(),
            PullReport::default()
        ));
        assert!(
            telling.standing.as_ref().unwrap().embeds.is_empty(),
            "a full pass finds every embed itself, so carries none"
        );
    }

    #[test]
    fn a_copy_changing_under_the_pull_is_told_once_for_each_run() {
        let mut telling = Telling::default();
        let changed = crate::reach::Context::changed();
        assert!(matches!(
            telling.unsettled(&changed),
            Some(WatchEvent::Retrying { .. })
        ));
        assert!(telling.unsettled(&changed).is_none());
        telling.settled();
        assert!(telling.unsettled(&changed).is_some(), "a new run is told");
    }

    #[test]
    fn a_store_kept_busy_is_told_once_for_each_run_and_apart_from_a_changing_copy() {
        let mut telling = Telling::default();
        let busy = CoreError::StoreBusy("database is locked".into());
        let changed = crate::reach::Context::changed();
        assert!(matches!(
            telling.unsettled(&busy),
            Some(WatchEvent::Retrying { error: CoreError::StoreBusy(_), wait }) if wait == TICK
        ));
        assert!(telling.unsettled(&busy).is_none());
        assert!(
            telling.unsettled(&changed).is_some(),
            "another failure is told"
        );
        assert!(
            telling.unsettled(&busy).is_some(),
            "and busy again after it"
        );
        telling.settled();
        assert!(telling.unsettled(&busy).is_some(), "a new run is told");
    }

    #[test]
    fn the_server_s_reach_is_told_only_when_it_changes() {
        let mut telling = Telling::default();
        assert!(telling.reach(None).is_none(), "reachable from the start");
        assert!(matches!(
            telling.reach(Some("refused".into())),
            Some(WatchEvent::Reach(Some(_)))
        ));
        assert!(telling.reach(Some("refused again".into())).is_none());
        assert!(matches!(telling.reach(None), Some(WatchEvent::Reach(None))));
        assert!(telling.reach(None).is_none());
    }

    #[test]
    fn only_a_drain_stopped_by_a_refused_credential_ends_the_watch() {
        let mut stopped = drained();
        stopped.report.stopped = Some("the server refused the credential".into());
        assert_eq!(credential_refused(&stopped), None, "no verdict says why");
        stopped.report.verdicts.push(crate::DrainVerdict {
            id: "w".into(),
            kind: crate::WriteKind::CreateItem,
            item_id: None,
            edge_id: None,
            verdict: None,
            reason: Some("credential_refused".into()),
            refusal: None,
            conflicted_copy_id: None,
            refusals: 0,
            replayed: false,
            merged_fields: Vec::new(),
            conflicts: Vec::new(),
        });
        assert!(matches!(
            credential_refused(&stopped),
            Some(CoreError::Unauthorized { message, server: None, .. }) if message == "the server refused the credential"
        ));
        assert_eq!(credential_refused(&drained()), None);
    }

    #[test]
    fn a_credential_a_drain_was_refused_with_names_the_answer_the_server_gave() {
        let answer = crate::error::ServerAnswer {
            status: 401,
            code: Some("unauthorized".into()),
            details: Some(serde_json::json!({ "ended": "revoked" })),
            request_id: None,
        };
        let mut stopped = drained();
        stopped.report.stopped = Some("the server refused the credential".into());
        stopped.report.refused_by = Some(Box::new(answer.clone()));
        stopped.report.verdicts.push(crate::DrainVerdict {
            id: "w".into(),
            kind: crate::WriteKind::CreateItem,
            item_id: None,
            edge_id: None,
            verdict: None,
            reason: Some("credential_refused".into()),
            refusal: None,
            conflicted_copy_id: None,
            refusals: 0,
            replayed: false,
            merged_fields: Vec::new(),
            conflicts: Vec::new(),
        });
        let ended = credential_refused(&stopped).expect("a refused credential ends the watch");
        assert_eq!(ended.answer(), Some(answer));
    }

    #[test]
    fn a_pass_waits_out_the_hydration_the_follow_runs() {
        assert!(hydrated_by_the_follow(&CoreError::HydrationIncomplete));
        assert!(hydrated_by_the_follow(&CoreError::CopyExpired {
            reason: "catchup_too_old".into(),
            server: None,
        }));
        assert!(!hydrated_by_the_follow(&CoreError::NoCursor));
        assert!(!hydrated_by_the_follow(&CoreError::Unauthorized {
            server: Some(crate::error::ServerAnswer::status_only(401)),
            code: "unauthorized".into(),
            message: "ended".into()
        }));
    }

    #[test]
    fn a_wait_ends_when_the_watch_stops() {
        let stop = AtomicBool::new(false);
        let started = Instant::now();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(50));
                stop.store(true, Ordering::SeqCst);
            });
            wait_unless_stopped(&stop, RETRY_MOST);
        });
        assert!(started.elapsed() < 5 * SECOND, "{:?}", started.elapsed());
    }
    #[cfg(target_vendor = "apple")]
    #[test]
    fn a_direct_call_to_watch_runs_at_utility_and_puts_the_callers_class_back() {
        use crate::priority::current_class;
        const UTILITY: u32 = libc::qos_class_t::QOS_CLASS_UTILITY as u32;
        let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let state = dir.path().join(crate::folder::STATE_DIR);
        std::fs::create_dir_all(&state).unwrap();
        let core = crate::Core::open(state.join("core.sqlite"), None).unwrap();
        crate::folder::settings_file::bind(&core, "01a00000-0000-7000-8000-000000000001").unwrap();
        drop(core);
        let folder = Folder::open(dir.path(), None).unwrap();
        let (before, during, after) = std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    let stop = AtomicBool::new(false);
                    let before = current_class();
                    let mut during = None;
                    let _ = folder.watch(&stop, |event| {
                        if let WatchEvent::Watching { .. } = event {
                            during = Some(current_class());
                            stop.store(true, Ordering::SeqCst);
                        }
                        Ok::<(), ()>(())
                    });
                    (before, during, current_class())
                })
                .join()
                .unwrap()
        });
        // The witness: the thread that calls is not at utility until it watches.
        assert_ne!(before, UTILITY);
        assert_eq!(during, Some(UTILITY));
        assert_eq!(after, before);
    }
}

#[cfg(test)]
mod wrote_tests {
    use notify::EventKind;
    use notify::event::{AccessKind, AccessMode, CreateKind, DataChange, ModifyKind};

    #[test]
    fn a_read_of_a_set_aside_file_is_not_a_write_and_a_closed_write_is() {
        assert!(!super::wrote(&EventKind::Access(AccessKind::Open(
            AccessMode::Read
        ))));
        assert!(!super::wrote(&EventKind::Access(AccessKind::Close(
            AccessMode::Read
        ))));
        assert!(!super::wrote(&EventKind::Access(AccessKind::Any)));
        // The witness: a program's write still counts.
        assert!(super::wrote(&EventKind::Access(AccessKind::Close(
            AccessMode::Write
        ))));
        assert!(super::wrote(&EventKind::Modify(ModifyKind::Data(
            DataChange::Any
        ))));
        assert!(super::wrote(&EventKind::Create(CreateKind::File)));
    }
}

#[cfg(all(test, debug_assertions))]
mod backoff_tests {
    use super::*;
    use crate::folder::WatchRecord;
    use crate::folder::held_links_tests::{nothing_found, online_folder};
    use crate::folder::probe::Probe;
    use crate::scripted::root;
    use std::ffi::OsStr;
    use std::sync::Arc;

    const OTHER_INSTANCE: &str = "11111111-1111-7111-8111-111111111111";

    fn ten_minutes(probe: &Probe, ended: &AtomicBool, mut each: impl FnMut(usize)) {
        for second in 0..600 {
            // The callback runs once the watch is blocked, then the second is
            // stepped only while it is still blocked, so a pass is never crossed.
            if !until("the watch never waited on the clock", ended, || {
                probe.waits_on_the_clock()
            }) {
                return;
            }
            each(second);
            if !step_while_waiting(probe, ended) {
                return;
            }
        }
    }

    fn step_while_waiting(probe: &Probe, ended: &AtomicBool) -> bool {
        let gave_up = Instant::now() + Duration::from_secs(60);
        let Some(thread) = probe.watched_thread() else {
            return false;
        };
        while !crate::clock::advance_if_waiting(thread, SECOND) {
            if ended.load(Ordering::SeqCst) {
                return false;
            }
            assert!(
                Instant::now() < gave_up,
                "the watch never waited on the clock"
            );
            std::thread::sleep(Duration::from_millis(1));
        }
        true
    }

    fn until(what: &str, ended: &AtomicBool, signal: impl Fn() -> bool) -> bool {
        let gave_up = Instant::now() + Duration::from_secs(60);
        while !signal() {
            if ended.load(Ordering::SeqCst) {
                return false;
            }
            assert!(Instant::now() < gave_up, "{what}");
            std::thread::sleep(Duration::from_millis(1));
        }
        true
    }

    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn a_folder_whose_server_answers_as_another_instance_stops_and_sends_almost_nothing() {
        let alone = crate::clock::alone();
        let (dir, folder, server) = online_folder(nothing_found());
        server.on("/", vec![root(OTHER_INSTANCE)]);
        let record = WatchRecord::at(dir.path().join("record.json"), 1, Duration::from_secs(5));
        let _clock = crate::clock::ManualClock::set(alone);
        let probe = Arc::new(Probe::default());
        let (stop, ended) = (AtomicBool::new(false), AtomicBool::new(false));
        let watched = std::thread::scope(|scope| {
            let watching = scope.spawn(|| {
                let _heard = probe.install();
                let watched = record.watch_folder(&folder, &stop, |_| Ok::<(), ()>(()));
                ended.store(true, Ordering::SeqCst);
                watched
            });
            let _stop = Raise(&stop);
            ten_minutes(&probe, &ended, |_| {});
            stop.store(true, Ordering::SeqCst);
            watching.join().unwrap()
        });
        let roots = server.seen("/").len();
        match watched {
            Err(WatchError::AddAgain {
                server: said,
                why: AddAgain::InstanceChanged,
            }) => {
                assert_eq!(said, server.url());
            }
            other => panic!("the watch did not stop for the other instance: {other:?}"),
        }
        assert!(roots <= 3, "{roots} reads of the root");
        assert!(probe.passes() <= 2, "{} passes", probe.passes());
        assert_eq!(
            record.state_of(folder.root()),
            Some((false, Some(crate::http::INSTANCE_CHANGED.into())))
        );
        let said = instance_changed_said(&server.url());
        assert!(said.contains(&server.url()) && said.contains("marfa folders add"));
    }

    #[test]
    fn a_folder_watch_shut_down_while_its_follow_waits_for_a_fill_ends_at_once() {
        use crate::table_fill_waits_tests::{CLAIMED, LEDGER, LONG, STEPS, WAITING, hold_n1};
        let _alone = crate::clock::alone();
        let (_dir, folder, server) = online_folder(nothing_found());
        hold_n1(
            &server,
            folder.core(),
            marfa_rules::builtin::catalog().unwrap(),
        );
        crate::folder::test_support::settled_under(&folder, serde_json::json!({ "query": {} }));
        {
            let conn = folder.core().conn().unwrap();
            crate::store::meta_set(&conn, crate::reach::FENCE, crate::scripted::FENCE).unwrap();
            crate::store::meta_set(
                &conn,
                crate::store::META_INSTANCE_ID,
                crate::scripted::INSTANCE,
            )
            .unwrap();
            crate::store::mark_read_only_read(&conn).unwrap();
        }
        server.on(
            "/keys/current",
            vec![crate::scripted::certified(crate::scripted::json(
                200,
                r#"{"type_permissions":{"core.note":"write","system.folder":"write","app.acme.ledger":"read"}}"#,
            ))],
        );
        crate::fault::observe(true);
        crate::fault::arm(CLAIMED);
        let (stop, ended) = (AtomicBool::new(false), AtomicBool::new(false));
        std::thread::scope(|scope| {
            let held = scope.spawn(|| folder.core().hold_table(LEDGER, STEPS));
            crate::table_fill_waits_tests::held_at(CLAIMED);
            let watching = scope.spawn(|| {
                let watched = folder.watch(&stop, |_| Ok::<(), ()>(()));
                ended.store(true, Ordering::SeqCst);
                watched
            });
            let until = Instant::now() + LONG;
            while crate::fault::reached(WAITING) == 0 && !ended.load(Ordering::SeqCst) {
                assert!(
                    Instant::now() < until,
                    "the folder's follow never came to wait"
                );
                std::thread::sleep(Duration::from_millis(5));
            }
            let waited = !ended.load(Ordering::SeqCst);
            let shut = Instant::now();
            stop.store(true, Ordering::SeqCst);
            let watched = watching.join().unwrap();
            let took = shut.elapsed();
            crate::fault::release(CLAIMED);
            let hold = held.join().unwrap().unwrap();
            assert!(
                waited,
                "the watch ended before it was shut down: {watched:?}"
            );
            assert!(took < Duration::from_secs(1), "{took:?}");
            assert_eq!(hold.fill.map(|fill| fill.whole), Some(1));
        });
        assert_eq!(
            crate::tables::state(&folder.core().conn().unwrap(), "n1", STEPS)
                .unwrap()
                .as_deref(),
            Some("whole")
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_folder_named_in_another_letter_case_rests_while_a_path_it_leaves_out_changes() {
        let alone = crate::clock::alone();
        let (dir, folder, server) = online_folder(nothing_found());
        std::fs::write(
            folder.root().join("Waiting.md"),
            "a write the server never takes\n",
        )
        .unwrap();
        let url = server.url();
        drop((folder, server));
        let name = dir.path().file_name().unwrap().to_string_lossy();
        let swapped: String = name
            .chars()
            .map(|c| match c.is_ascii_uppercase() {
                true => c.to_ascii_lowercase(),
                false => c.to_ascii_uppercase(),
            })
            .collect();
        let spelled = dir.path().with_file_name(swapped);
        assert_ne!(spelled, dir.path());
        let server = crate::Server {
            url,
            key: "fixture".into(),
        };
        let folder = Folder::open_without_listing(spelled, Some(server), None).unwrap();
        let _clock = crate::clock::ManualClock::set(alone);
        let probe = Arc::new(Probe::default());
        let (stop, ended, watching) = (
            AtomicBool::new(false),
            AtomicBool::new(false),
            AtomicBool::new(false),
        );
        let mut rested = None;
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let _heard = probe.install();
                let _ = folder.watch(&stop, |event| {
                    if matches!(event, WatchEvent::Watching { .. }) {
                        watching.store(true, Ordering::SeqCst);
                    }
                    Ok::<(), ()>(())
                });
                ended.store(true, Ordering::SeqCst);
            });
            let _stop = Raise(&stop);
            let beat = folder.root().join(".beat");
            until("the watch never heard its folder", &ended, || {
                if watching.load(Ordering::SeqCst) {
                    std::fs::write(&beat, "").unwrap();
                }
                probe.heard(OsStr::new(".beat"))
            });
            let before = probe.passes();
            ten_minutes(&probe, &ended, |_| std::fs::write(&beat, "").unwrap());
            rested = (!ended.load(Ordering::SeqCst)).then(|| probe.passes() - before);
            stop.store(true, Ordering::SeqCst);
        });
        let passes = rested.expect("the watch ended before it was stopped");
        // The witness: the beat was heard, yet none of its events was taken as a change.
        assert!(probe.heard(OsStr::new(".beat")));
        assert_eq!(probe.changes_to(OsStr::new(".beat")), 0);
        // Failing passes back off, so only a change heard as the folder's restarts them each second.
        // FSEvents can late-deliver the folder's own making as a change to its root, which restarts the back-off once.
        if probe.changes() == 0 {
            assert!(passes <= 12, "{passes} passes in ten minutes");
        }
    }

    #[test]
    fn a_stopped_folder_reads_the_root_once_to_learn_whether_its_instance_is_back() {
        let (_dir, folder, server) = online_folder(nothing_found());
        server.on("/", vec![root(OTHER_INSTANCE)]);
        assert!(!folder.answers_as_its_instance().unwrap());
        // The witness: the instance the copy names answers again.
        server.on("/", vec![root(crate::scripted::INSTANCE)]);
        assert!(folder.answers_as_its_instance().unwrap());
        assert_eq!(server.seen("/").len(), 2, "one read of the root each");
    }

    fn failing_then(folder: &Folder, touched: &OsStr, change: impl FnOnce()) -> (usize, usize) {
        let probe = Arc::new(Probe::default());
        let (stop, ended) = (AtomicBool::new(false), AtomicBool::new(false));
        let watching = AtomicBool::new(false);
        let mut change = Some(change);
        let (mut before, mut after, mut ended_early) = (0, 0, false);
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let _heard = probe.install();
                let _unknown = crate::fault::fail_on_this_thread("writers-unknown");
                let _ = folder.watch(&stop, |event| {
                    if matches!(event, WatchEvent::Watching { .. }) {
                        watching.store(true, Ordering::SeqCst);
                    }
                    Ok::<(), ()>(())
                });
                ended.store(true, Ordering::SeqCst);
            });
            let _stop = Raise(&stop);
            // The file events of the folder's making arrive in order before this one, so none lands in the ten minutes.
            // Written again each second: a loaded machine's FSEvents can fold one write into an event that does not name it.
            let written = std::cell::Cell::new(None::<Instant>);
            until("the watch never heard its folder", &ended, || {
                let due = written
                    .get()
                    .is_none_or(|at| at.elapsed() >= Duration::from_secs(1));
                if watching.load(Ordering::SeqCst) && due {
                    std::fs::write(folder.root().join(".heard"), "").unwrap();
                    written.set(Some(Instant::now()));
                }
                probe.heard(OsStr::new(".heard"))
            });
            let mut taken_at = None;
            ten_minutes(&probe, &ended, |second| {
                if second == 590 {
                    before = probe.passes();
                    let earlier = probe.changes_to(touched);
                    change.take().unwrap()();
                    until("the watch never took the change", &ended, || {
                        probe.changes_to(touched) > earlier
                    });
                    taken_at = Some(second);
                }
                if taken_at.is_some_and(|at| second == at + 5) {
                    after = probe.passes();
                }
            });
            ended_early = ended.load(Ordering::SeqCst);
            stop.store(true, Ordering::SeqCst);
        });
        assert!(!ended_early, "the watch ended before it was stopped");
        let used = super::super::usage::Used::now();
        assert_eq!(
            (used.full_passes + used.quick_passes) as usize,
            probe.passes()
        );
        // The witness: the passes ran, and found the server cannot be reached.
        assert!(before >= 2, "{before} passes");
        assert!(
            before <= 12,
            "{before} passes in ten minutes of failing ones"
        );
        (before, after)
    }

    fn unreachable_folder() -> (
        crate::folder::test_support::ScannedDir,
        Folder,
        crate::clock::ManualClock,
    ) {
        let alone = crate::clock::alone();
        let (dir, folder, server) = online_folder(nothing_found());
        std::fs::write(
            folder.root().join("Waiting.md"),
            "a write the server never takes\n",
        )
        .unwrap();
        drop(server);
        (dir, folder, crate::clock::ManualClock::set(alone))
    }

    #[test]
    fn passes_that_keep_failing_back_off_and_a_real_change_ends_the_wait() {
        let (_dir, folder, _clock) = unreachable_folder();
        let (before, after) = failing_then(&folder, OsStr::new("Changed.md"), || {
            std::fs::write(folder.root().join("Changed.md"), "a real change\n").unwrap();
        });
        assert!(
            after > before,
            "no pass ran within five seconds of a change on disk"
        );
        let item = crate::folder::test_support::bound_item(&folder, "Changed.md")
            .expect("the change was not recorded");
        assert!(
            folder
                .core
                .queue()
                .unwrap()
                .iter()
                .any(|write| write.item_id.as_deref() == Some(item.as_str())),
            "the change was not queued to send"
        );
    }

    #[test]
    fn a_write_to_a_kept_file_ends_the_wait_between_failing_passes() {
        let (_dir, folder, _clock) = unreachable_folder();
        let root = folder.root().to_path_buf();
        let kept = root.join(landing::reserved("00000000000000000000000000000004"));
        std::fs::write(&kept, "as set aside\n").unwrap();
        std::fs::write(root.join("Plan.md"), "as the pull wrote it\n").unwrap();
        let metadata = crate::directory::Metadata::at(&kept).unwrap();
        let (device, inode) = landing::identity(&metadata);
        let at = landing::identity(&crate::directory::Metadata::at(&root).unwrap());
        super::super::state::set_retained(
            &folder.core.conn().unwrap(),
            &super::super::state::Retained {
                dir: String::new(),
                dir_at: at,
                aside: String::new(),
                aside_at: at,
                retained: landing::Retained {
                    id: "00000000000000000000000000000004".into(),
                    kind: landing::Displaced::Exchange,
                    target: "Plan.md".into(),
                    kept: kept.file_name().unwrap().to_string_lossy().into_owned(),
                    ours: None,
                    read: landing::Object {
                        device,
                        inode,
                        length: Some(metadata.len()),
                        modified: None,
                        hash: Some(super::super::state::hash(b"as set aside\n")),
                        born: None,
                    },
                    changed: None,
                    since: landing::seconds(crate::clock::system_time()),
                    writers: None,
                },
                base: None,
            },
        )
        .unwrap();

        let mut kept_when_written = false;
        let (before, after) = failing_then(&folder, kept.file_name().unwrap(), || {
            kept_when_written = folder.retains().unwrap() && kept.exists();
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&kept)
                .unwrap();
            std::io::Write::write_all(&mut file, b"what the program wrote after\n").unwrap();
        });
        assert!(
            kept_when_written,
            "the kept file was settled before the program wrote to it"
        );
        assert!(
            after > before,
            "no pass ran within five seconds of a program's write to a kept file"
        );
    }
}

#[cfg(all(test, debug_assertions))]
mod gate_tests {
    use super::*;
    use crate::catch_up::Stream;
    use crate::folder::held_links_tests::{nothing_found, online_folder};
    use crate::folder::test_support::watched_notes;
    use crate::scripted::{self, Then};

    fn posted(server: &crate::scripted::Scripted) -> usize {
        server
            .seen("/items")
            .iter()
            .filter(|seen| seen.method == "POST")
            .count()
    }

    #[test]
    fn a_pass_that_finds_the_directory_gone_reports_it_before_the_watch_ends() {
        let (dir, folder, server, mut passes) = watched_notes(&["a.md"]);
        let status = format!("/folders/{}/status", folder.folder);
        let away = dir.path().with_extension("away");
        std::fs::rename(dir.path(), &away).unwrap();
        let ran = passes.run(&folder, true);
        std::fs::rename(&away, dir.path()).unwrap();
        ran.unwrap();
        assert!(
            passes.telling.gone,
            "the witness: the pass let the folder go"
        );
        let reported = server.seen(&status);
        assert!(
            reported.iter().any(|seen| seen.method == "PUT"
                && String::from_utf8_lossy(&seen.body).contains("\"root_gone\"")),
            "no report named root_gone: {reported:?}"
        );
    }

    #[test]
    fn a_pass_whose_directory_is_deleted_after_its_scan_lets_the_folder_go() {
        let (dir, folder, server, mut passes) = watched_notes(&["a.md"]);
        let added = dir.path().join("b.md");
        std::fs::write(&added, "a note sent as its directory goes\n").unwrap();
        crate::fault::arm("folder-pass-drain");
        let ran = std::thread::scope(|scope| {
            let running = scope.spawn(|| passes.touching(&folder, &[added.as_path()]));
            while crate::fault::waiting("folder-pass-drain") == 0 {
                std::thread::sleep(Duration::from_millis(1));
            }
            std::fs::remove_dir_all(dir.path()).unwrap();
            crate::fault::release("folder-pass-drain");
            running.join().unwrap()
        });
        assert_eq!(
            posted(&server),
            1,
            "the witness: the drain ran after the directory went"
        );
        assert!(ran.is_ok(), "the pass failed: {ran:?}");
        assert!(passes.telling.gone, "the pass did not let the folder go");
    }

    #[test]
    fn a_stream_that_ends_while_a_pass_scans_holds_the_drain_and_keeps_the_edit_queued() {
        let (dir, folder, server, mut passes) = watched_notes(&["a.md"]);
        let added = dir.path().join("b.md");
        std::fs::write(&added, "a note added while the stream ends\n").unwrap();
        let health = passes.health();
        crate::fault::observe(true);
        crate::fault::arm("folder-quick-scan");
        std::thread::scope(|scope| {
            scope.spawn(|| {
                while crate::fault::waiting("folder-quick-scan") == 0 {
                    std::thread::sleep(Duration::from_millis(1));
                }
                health.lock().unwrap().observe(Stream::Closed);
                crate::fault::release("folder-quick-scan");
            });
            passes.touching(&folder, &[added.as_path()]).unwrap();
        });
        assert!(posted(&server) == 0, "a pass sent on a stream that ended");
        let item = crate::folder::test_support::bound_item(&folder, "b.md")
            .expect("the scan did not take the new note");
        assert!(
            folder
                .core
                .queue()
                .unwrap()
                .iter()
                .any(|write| write.item_id.as_deref() == Some(item.as_str())),
            "the new note was not queued to send"
        );
        // The witness: once a stream passes its checks, the next pass sends the note. The script answers it with no reach, which the pass refuses.
        health
            .lock()
            .unwrap()
            .observe(Stream::Checked { live: true });
        let _ = passes.run(&folder, false);
        assert_eq!(posted(&server), 1);
    }

    #[test]
    fn a_stream_the_server_ends_cleanly_leaves_the_next_one_unchecked_until_it_passes_its_checks() {
        let (_dir, folder, server) = online_folder(nothing_found());
        server.on(
            "/types",
            vec![scripted::certified(scripted::types(&[("core.note", None)]))],
        );
        server.on(
            "/edge-types",
            vec![scripted::certified(scripted::edge_types(&[]))],
        );
        server.on(
            "/items/bulk-get",
            vec![scripted::certified(scripted::json(
                200,
                r#"{"data":[],"metadata":[],"listed":[]}"#,
            ))],
        );
        server.on(
            "/events",
            vec![
                crate::hydrate_refill_tests::replay(Vec::new(), "10"),
                scripted::stream(
                    vec![scripted::copy_marker("stream_cursor", "10")],
                    Then::Hold {
                        keepalive: None,
                        lasting: None,
                    },
                ),
            ],
        );
        let health = Mutex::new(FollowHealth::default());
        let seen = Mutex::new(Vec::new());
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let following = scope.spawn(|| {
                folder.core().follow_observed(
                    &stop,
                    false,
                    |_| {},
                    |stream| {
                        seen.lock().unwrap().push(stream);
                        health.lock().unwrap().observe(stream);
                    },
                )
            });
            server.wait_for("/events", 2, Duration::from_secs(30));
            let checked = seen
                .lock()
                .unwrap()
                .contains(&Stream::Checked { live: true });
            let sends_now = sends(&health);
            stop.store(true, Ordering::SeqCst);
            following.join().unwrap().unwrap();
            // The witness: the stream the server ended had passed its checks.
            assert!(checked, "the first stream never passed its checks");
            assert!(
                !sends_now,
                "a pass would send before the new stream passed its checks"
            );
        });
    }

    fn closed(passes: &Passes) {
        passes.health().lock().unwrap().observe(Stream::Closed);
    }

    #[test]
    fn a_held_watch_with_a_stale_key_look_runs_no_pass_at_every_tick() {
        let key = |grant: &str| {
            scripted::json(
                200,
                &format!(r#"{{"id":"key","edge_permissions":{{"{grant}":"write"}}}}"#),
            )
        };
        let (_dir, folder, server, mut passes) = watched_notes(&["a.md", "b.md"]);
        server.on("/keys/current", vec![key("references")]);
        let id = crate::folder::test_support::id_at(&folder, "a.md");
        folder.withhold(&id, "a.md").unwrap();
        folder
            .core
            .conn()
            .unwrap()
            .execute(
                "DELETE FROM edges WHERE from_id = ?1 AND edge_type = ?2",
                [&id, crate::folder::PLACEMENT_EDGE],
            )
            .unwrap();
        passes.run(&folder, false).unwrap();
        assert!(
            passes.telling.key_due.is_some(),
            "the witness: the watch rested waiting on a key read"
        );

        closed(&passes);
        passes.elapse_key(&folder, Duration::from_secs(61));
        let ran = (0..30).filter(|_| passes.tick(&folder).unwrap()).count();
        assert!(ran <= 1, "a held watch ran {ran} passes in 30 ticks");
    }

    #[test]
    fn a_held_watch_out_of_reach_rests_unless_writes_wait() {
        let (dir, folder, _server, mut passes) = watched_notes(&["a.md"]);
        closed(&passes);
        passes
            .reach(&folder, Some("the server could not be reached".into()))
            .unwrap();
        assert!(
            !passes.telling.failing && passes.telling.at_rest,
            "a held watch with nothing to send backed off as failing"
        );
        let ran = (0..30).filter(|_| passes.tick(&folder).unwrap()).count();
        assert_eq!(ran, 0, "a held watch with nothing to send ran passes");

        std::fs::write(dir.path().join("b.md"), "a note written while offline\n").unwrap();
        passes.reach(&folder, None).unwrap();
        passes
            .reach(&folder, Some("the server could not be reached".into()))
            .unwrap();
        assert!(
            folder.has_unanswered_writes(),
            "the witness: the new note is queued"
        );
        assert!(
            passes.telling.failing && !passes.telling.at_rest,
            "a held watch with writes waiting did not back off"
        );
    }

    #[test]
    fn a_watch_out_of_reach_rests_with_a_file_held_to_be_judged() {
        use crate::folder::judged_in_watch_tests::{held_while, server_unavailable};
        let mut held = held_while(&["A.md"], server_unavailable);
        closed(&held.passes);
        held.passes
            .reach(&held.folder, Some("the server could not be reached".into()))
            .unwrap();
        assert_eq!(held.ticks(), 0, "an unreachable watch passed on its own");
        assert!(held.waiting("A.md"), "the witness: the file stays held");
    }

    #[test]
    fn a_file_held_again_after_judging_calls_for_one_pass_until_a_pass_finds_none() {
        let named = |names: &[&str]| names.iter().map(|name| name.to_string()).collect();
        let mut telling = Telling::default();
        assert!(telling.rejudge(named(&["A.md"])), "the first sighting");
        assert!(
            !telling.rejudge(named(&["A.md"])),
            "held again by that pass"
        );
        assert!(!telling.rejudge(named(&["A.md"])), "and by the next");
        assert!(telling.rejudge(named(&["A.md", "B.md"])), "another file");
        assert!(!telling.rejudge(named(&[])), "none held again");
        assert!(
            telling.rejudge(named(&["A.md"])),
            "held again after a pass found none"
        );
    }

    #[test]
    fn a_pass_held_back_still_asks_for_a_due_refill() {
        let (_dir, folder, _server, mut passes) = watched_notes(&["a.md"]);
        let base = serde_json::json!({ "query": { "types": ["core.note"] } });
        crate::folder::test_support::settled_under(&folder, base);
        assert!(
            !folder.refill_due().unwrap(),
            "the witness: settings the copy was built under ask for nothing"
        );
        crate::store::upsert_item(
            &folder.core.conn().unwrap(),
            &crate::store::testing::wire_item(
                &folder.folder,
                "system.folder",
                "active",
                "2026-01-01T00:00:00Z",
                serde_json::json!({ "query": { "types": ["core.note"], "filter": "tags contains \"work\"" } }),
            ),
            None,
            &Default::default(),
        )
        .unwrap();
        assert!(folder.refill_due().unwrap(), "the witness: the slice moved");

        closed(&passes);
        let (asked, refill) = (AtomicBool::new(false), AtomicBool::new(false));
        folder
            .pass(
                false,
                Touched::reading(&None),
                (&asked, &refill),
                &mut passes.telling,
                &mut |_| Ok::<(), ()>(()),
                &passes.health,
            )
            .unwrap();
        assert!(
            refill.load(Ordering::SeqCst),
            "a held pass did not ask the follow to refill"
        );
    }

    #[test]
    fn a_held_pass_out_of_reach_tells_what_it_took_and_what_waits() {
        let (dir, folder, _server, mut passes) = watched_notes(&["a.md"]);
        closed(&passes);
        passes
            .telling
            .reach(Some("the server could not be reached".into()));
        let added = dir.path().join("b.md");
        std::fs::write(&added, "a note written while offline\n").unwrap();
        let (asked, refill) = (AtomicBool::new(false), AtomicBool::new(false));
        let mut told = Vec::new();
        folder
            .pass(
                true,
                Touched::reading(&None),
                (&asked, &refill),
                &mut passes.telling,
                &mut |event| {
                    if let WatchEvent::Passed(pass) = event {
                        told.push((pass.scan.created, pass.drain.report.undelivered));
                    }
                    Ok::<(), ()>(())
                },
                &passes.health,
            )
            .unwrap();
        let waiting = folder.core.queue().unwrap();
        let waiting = waiting.iter().filter(|write| write.verdict.is_none());
        // The new note's item and its placement.
        assert_eq!(waiting.count(), 2);
        assert_eq!(told, [(1, 2)]);
    }
}
