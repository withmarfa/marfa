use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant};

use marfa_core::folder::{
    AddAgain, Every, EveryFolder, RETRY_MOST, Registry, TakeBack, Unwatched, WatchRecord,
};
use marfa_core::{CoreError, Folder, Server, WatchEnd, WatchError, WatchEvent, WatchPass};
use serde_json::Value;

use crate::error::CliError;
use crate::folders;
use crate::interrupt;
use crate::output;
use crate::remote::Named;
use crate::storage;

/// A pass can wait on a server that never answers, and the stop has to end the command anyway.
const INTERRUPT_GRACE: Duration = Duration::from_secs(2);

const POLL: Duration = Duration::from_millis(100);

// launchd starts a job with a soft limit of 256 open files, far below the hard limit.
#[cfg(unix)]
fn raise_open_file_limit() {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: `limit` is plain data the call writes.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
        return;
    }
    // setrlimit(2) on macOS refuses a soft limit above OPEN_MAX, 10240 in `sys/syslimits.h`.
    #[cfg(target_os = "macos")]
    let most = limit.rlim_max.min(10240);
    #[cfg(not(target_os = "macos"))]
    let most = limit.rlim_max;
    if limit.rlim_cur < most {
        limit.rlim_cur = most;
        // SAFETY: `limit` is plain data the call reads.
        unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limit) };
    }
}

#[cfg(not(unix))]
fn raise_open_file_limit() {}

pub fn watch(
    dir: &Path,
    named: &Named,
    stop_after: Option<Duration>,
    json: bool,
) -> Result<(), CliError> {
    raise_open_file_limit();
    let (server, renew) = folders::kept_session(named.session()?);
    let folder = folders::reopened(dir, &server, renew.as_ref())?;
    // Once the folder is open, so that an interrupt before then ends the
    // command as it always did.
    interrupt::stop_on_interrupt();
    let record = WatchRecord::located().map(Arc::new);
    if let Some(record) = &record {
        let record = Arc::clone(record);
        std::thread::spawn(move || {
            record.keep(|reason| record_unwritten(json, record.path(), reason));
        });
    }
    let (done, ended) = mpsc::channel();
    let kept = record.clone();
    std::thread::spawn(move || {
        let _ = done.send(keep_in_step(
            folder,
            &server,
            renew.as_ref(),
            stop_after,
            json,
            kept.as_deref(),
        ));
    });
    let result = await_end(&ended, interrupt::asked_to_stop, INTERRUPT_GRACE);
    if let Some(record) = &record {
        record.finish();
    }
    if result.is_ok() {
        interrupt::ended_by_interrupt();
    }
    result
}

pub fn watch_every(named: &Named, stop_after: Option<u64>, json: bool) -> Result<(), CliError> {
    let registry = Registry::located().ok_or_else(|| {
        CliError::Watch(
            "there is no folder registry to read: HOME is not set, and MARFA_FOLDER_REGISTRY names none".into(),
            None,
        )
    })?;
    raise_open_file_limit();
    interrupt::stop_on_interrupt();
    let stop = interrupt::stop_after(stop_after);
    crate::errln!(
        "watching every folder {} lists (interrupt to stop)",
        registry.path().display()
    );
    let machine = Machine {
        named: named.clone(),
        json,
        registry: registry.path().to_path_buf(),
        folders: Mutex::default(),
    };
    let record = Arc::new(WatchRecord::beside(&registry));
    let (done, ended) = mpsc::channel();
    let kept = Arc::clone(&record);
    std::thread::spawn(move || {
        let _ = done.send(marfa_core::folder::watch_every(
            &registry, stop, &machine, &kept,
        ));
    });
    let result = await_end(&ended, interrupt::asked_to_stop, INTERRUPT_GRACE);
    // A watch left behind at the end of the grace is not stopped, so its
    // folders are marked not watched here.
    record.finish();
    if result.is_ok() {
        interrupt::ended_by_interrupt();
    }
    result
}

struct Opened {
    server: String,
    /// A folder whose credential was refused is opened again only with another.
    bearer: String,
    refused: Option<Unwatched>,
    settings: Option<Vec<u8>>,
    look_at: Option<Instant>,
    conflicts: folders::Conflicts,
}

struct Machine {
    named: Named,
    json: bool,
    registry: PathBuf,
    folders: Mutex<HashMap<PathBuf, Opened>>,
}

impl Machine {
    fn folders(&self) -> MutexGuard<'_, HashMap<PathBuf, Opened>> {
        self.folders
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn still_refused(&self, dir: &Path, server: &str, bearer: &str) -> Option<Unwatched> {
        self.folders()
            .get(dir)
            .filter(|opened| opened.bearer == bearer)
            .filter(|opened| {
                opened.refused.as_ref().is_none_or(|refused| {
                    refused.code != INSTANCE_CHANGED
                        || (opened.server == server && opened.settings == settings_of(dir))
                })
            })
            .and_then(|opened| opened.refused.clone())
    }

    fn look_due(&self, dir: &Path, now: Instant) -> bool {
        let mut folders = self.folders();
        let Some(opened) = folders.get_mut(dir) else {
            return false;
        };
        let due = opened
            .refused
            .as_ref()
            .is_some_and(|refused| refused.code == INSTANCE_CHANGED)
            && opened.look_at.is_some_and(|at| now >= at);
        if due {
            opened.look_at = Some(now + instance_look());
        }
        due
    }

    /// The credential refusal a folder met, kept while no credential is held,
    /// so the person sees one reason until a new one is kept.
    fn ended_while_absent(&self, dir: &Path, error: &CliError) -> Option<Unwatched> {
        if !matches!(error, CliError::NoCredential { .. }) {
            return None;
        }
        self.folders()
            .get(dir)
            .and_then(|opened| opened.refused.clone())
    }

    fn opened_with(&self, dir: &Path, server: String, bearer: String) {
        self.folders().insert(
            dir.to_path_buf(),
            Opened {
                server,
                bearer,
                refused: None,
                settings: None,
                look_at: None,
                conflicts: folders::Conflicts::default(),
            },
        );
    }

    fn line(&self, value: &Value, human: impl FnOnce() -> String) -> Result<(), CliError> {
        output::line_of(value, self.json, human)
    }
}

const CREDENTIAL_ENDED: [&str; 2] = ["unauthorized", "signed_out"];

const INSTANCE_CHANGED: &str = "instance_changed";

const INSTANCE_LOOK: Duration = Duration::from_secs(3600);

/// [`INSTANCE_LOOK`], or in a debug build the milliseconds a fixture names.
fn instance_look() -> Duration {
    marfa_core::fault::named("instance-look")
        .and_then(|ms| ms.parse().ok())
        .map_or(INSTANCE_LOOK, Duration::from_millis)
}

fn settings_of(dir: &Path) -> Option<Vec<u8>> {
    std::fs::read(
        dir.join(marfa_core::folder::STATE_DIR)
            .join(marfa_core::folder::SETTINGS_FILE),
    )
    .ok()
}

fn unwatched(error: &CliError) -> Unwatched {
    let message = match error {
        // Its own words tell a one-off command to stop the other process.
        CliError::FolderHeld(_) => {
            "another process is working this directory, such as a `folders watch` of it alone; it joins this watch once that process lets it go".into()
        }
        other => other.to_string(),
    };
    Unwatched {
        code: error.code().to_string(),
        message,
    }
}

impl EveryFolder for Machine {
    type Error = CliError;

    fn open(&self, dir: &Path, origin: Option<&str>) -> Result<Folder, Unwatched> {
        let session = self.named.session_for(origin).map_err(|error| {
            self.ended_while_absent(dir, &error)
                .unwrap_or_else(|| unwatched(&error))
        })?;
        let (server, bearer) = (session.server.url.clone(), session.server.key.clone());
        let looking = match self.still_refused(dir, &server, &bearer) {
            Some(refused) if self.look_due(dir, Instant::now()) => Some(refused),
            Some(refused) => return Err(refused),
            None => None,
        };
        let folder = folders::opened(dir, Some(session)).map_err(|error| unwatched(&error))?;
        if let Some(refused) = looking
            && !folder.answers_as_its_instance().unwrap_or(false)
        {
            return Err(refused);
        }
        self.opened_with(dir, server, bearer);
        Ok(folder)
    }

    fn ended(&self, dir: &Path, reason: &Unwatched) {
        let lasting = CREDENTIAL_ENDED.contains(&reason.code.as_str());
        let instance_changed = reason.code == INSTANCE_CHANGED;
        if (lasting || instance_changed)
            && let Some(opened) = self.folders().get_mut(dir)
        {
            opened.refused = Some(reason.clone());
            opened.settings = instance_changed.then(|| settings_of(dir)).flatten();
            opened.look_at = instance_changed.then(|| Instant::now() + instance_look());
        }
    }

    fn tell(&self, event: Every<'_>) -> Result<(), CliError> {
        let json = self.json;
        match event {
            Every::Watching { dir } => {
                say(json, dir).line(serde_json::json!({ "watching": true }), || "watching".into())
            }
            Every::Storage { dir, cause } => {
                storage::warn_of(dir, cause);
                Ok(())
            }
            Every::Folder { dir, folder, event } => {
                let mut folders = self.folders();
                let opened = folders
                    .get_mut(dir)
                    .expect("a folder's events come after it is opened");
                tell(&opened.server, say(json, dir), folder, &mut opened.conflicts, event)
            }
            Every::Unwatched { dir, reason } => {
                say(json, dir).line(
                    serde_json::json!({
                        "watching": false,
                        "code": reason.code,
                        "reason": reason.message,
                    }),
                    || not_watched(reason),
                )
            }
            Every::HandedOver { dir } => say(json, dir).line(handed_over(), || {
                HANDED_OVER_LINE.into()
            }),
            Every::TakenBack { dir } => say(json, dir).line(taken_back(), || TAKEN_BACK_LINE.into()),
            Every::Missing { dirs } => self.line(
                &serde_json::json!({ "missing": dirs, "watching": false }),
                || {
                    format!(
                        "{} listed folder(s) cannot be found, so they are not watched; each is watched once its directory is back, and `marfa folders remove DIR` takes one off the list: {}",
                        dirs.len(),
                        dirs.iter()
                            .map(|dir| dir.display().to_string())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                },
            ),
            Every::Left { dir } => {
                self.folders().remove(dir);
                say(json, dir).line(
                    serde_json::json!({ "watching": false, "listed": false }),
                    || "no longer listed, so no longer watched".into(),
                )
            }
            Every::NoFolders => self.line(
                &serde_json::json!({ "registry": self.registry, "folders": 0 }),
                || {
                    format!(
                        "{} lists no folders; the watch waits for `folders add` to list one",
                        self.registry.display()
                    )
                },
            ),
            Every::Registry(Some(reason)) => self.line(
                &serde_json::json!({ "registry": self.registry, "readable": false, "reason": reason }),
                || format!("{}; the folders already watched keep syncing", output::printable(reason)),
            ),
            Every::Record { path, reason } => {
                record_unwritten(json, path, reason);
                Ok(())
            }
            Every::Registry(None) => self.line(
                &serde_json::json!({ "registry": self.registry, "readable": true, "reason": null }),
                || format!("the folder registry {} can be read again", self.registry.display()),
            ),
        }
    }
}

pub fn stopped_for_another_instance(dir: &Path) -> Option<String> {
    let record = WatchRecord::located()?;
    let file = crate::autostart::RecordFile::read(record.path())?;
    let followed = marfa_core::folder::followed(dir)?;
    stopped_in(&file, dir, &followed, std::time::SystemTime::now()).then(|| {
        followed
            .origin
            .unwrap_or_else(|| "this folder's address".into())
    })
}

/// Only an entry for the folder `dir` follows now counts, and a pass of that folder left in step after the entry was last written clears it.
fn stopped_in(
    file: &crate::autostart::RecordFile,
    dir: &Path,
    followed: &marfa_core::folder::Followed,
    now: std::time::SystemTime,
) -> bool {
    let Some(id) = followed.folder.as_deref() else {
        return false;
    };
    let succeeded = followed
        .last_success_at
        .as_deref()
        .and_then(|at| marfa_rules::time::read(at).ok());
    let same = |listed: &str| {
        let listed = Path::new(listed);
        listed == dir
            || matches!(
                (std::fs::canonicalize(listed), std::fs::canonicalize(dir)),
                (Ok(a), Ok(b)) if a == b
            )
    };
    let (mut stopped, mut held) = (false, false);
    for process in &file.processes {
        let written = process.written_at();
        for folder in process
            .folders
            .iter()
            .filter(|folder| folder.folder.as_deref() == Some(id) && same(&folder.dir))
        {
            held |= folder.watching && process.current(now);
            stopped |= folder.reason.as_deref() == Some(INSTANCE_CHANGED)
                && succeeded.is_none_or(|at| written.is_some_and(|written| at <= written));
        }
    }
    stopped && !held
}

fn record_unwritten(json: bool, path: &Path, reason: &str) {
    if json {
        let _ = output::line_of(
            &serde_json::json!({ "record": path, "written": false, "reason": reason }),
            true,
            String::new,
        );
    } else {
        crate::errln!(
            "{}; the watch goes on without it",
            output::printable(reason)
        );
    }
}

const HANDED_OVER_LINE: &str =
    "let go to a command that asked for it; taken back once that command ends";

const TAKEN_BACK_LINE: &str = "taken back from the command it was let go to, and watched again";

fn not_watched(reason: &Unwatched) -> String {
    if reason.code == marfa_core::http::SERVER_RESTORED {
        return format!("not watched: {}", output::printable_lines(&reason.message));
    }
    let message = output::printable(&reason.message);
    if CREDENTIAL_ENDED.contains(&reason.code.as_str()) {
        format!(
            "not watched: {message}; it is watched again once `marfa login` or `marfa keys keep` keeps a new credential"
        )
    } else if reason.code == INSTANCE_CHANGED {
        format!(
            "not watched: {message}; its server is asked once an hour whether the folder's instance answers there again, and it is tried again at once if its key, its server or its settings change"
        )
    } else {
        format!("not watched: {message}; trying again")
    }
}

fn handed_over() -> Value {
    serde_json::json!({
        "watching": false,
        "code": marfa_core::folder::HANDED_OVER,
        "reason": HANDED_OVER_LINE,
    })
}

const PAUSED_LINE: &str = "this directory's sync is paused; it is watched again once `marfa folders resume` lets it go on";

fn paused_line() -> Value {
    serde_json::json!({
        "watching": false,
        "code": marfa_core::folder::PAUSED,
        "reason": PAUSED_LINE,
    })
}

fn taken_back() -> Value {
    serde_json::json!({ "watching": true, "taken_back": true })
}

#[derive(Clone, Copy)]
struct Say<'a> {
    json: bool,
    dir: Option<&'a Path>,
}

impl Say<'_> {
    fn report(&self, value: Value, human: impl FnOnce() -> String) -> Result<(), CliError> {
        match self.dir {
            None => output::report(&value, self.json, human),
            Some(_) => self.line(value, human),
        }
    }

    fn line(&self, value: Value, human: impl FnOnce() -> String) -> Result<(), CliError> {
        match self.dir {
            None => output::line_of(&value, self.json, human),
            Some(dir) => {
                output::line_of(&naming(value, dir), self.json, || prefixed(dir, &human()))
            }
        }
    }

    fn note(&self, text: &str) {
        match self.dir {
            None => crate::errln!("{text}"),
            Some(dir) => crate::errln!("{}", prefixed(dir, text)),
        }
    }
}

fn say(json: bool, dir: &Path) -> Say<'_> {
    Say {
        json,
        dir: Some(dir),
    }
}

fn naming(mut value: Value, dir: &Path) -> Value {
    if let Value::Object(map) = &mut value {
        map.insert("dir".into(), serde_json::json!(dir));
    }
    value
}

fn prefixed(dir: &Path, text: &str) -> String {
    text.lines()
        .map(|line| format!("{}: {line}", output::printable(&dir.display().to_string())))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Once `interrupted` has been true for `grace` and the watch has not ended, it is left to the process's end: what a pass had not finished stays queued or on disk for the next one.
fn await_end(
    ended: &mpsc::Receiver<Result<(), CliError>>,
    interrupted: impl Fn() -> bool,
    grace: Duration,
) -> Result<(), CliError> {
    let mut interrupted_at = None;
    loop {
        match ended.recv_timeout(POLL) {
            Ok(result) => return result,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if interrupted()
                    && interrupted_at.get_or_insert_with(Instant::now).elapsed() >= grace
                {
                    return Ok(());
                }
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(CliError::Core(CoreError::Fault(
                    "the watch ended in a fault".into(),
                )));
            }
        }
    }
}

fn keep_in_step(
    mut folder: Folder,
    server: &Server,
    renew: Option<&folders::Renewal>,
    stop_after: Option<Duration>,
    json: bool,
    record: Option<&WatchRecord>,
) -> Result<(), CliError> {
    let stop = interrupt::stop();
    let say = Say { json, dir: None };
    let url = server.url.as_str();
    let mut conflicts = folders::Conflicts::default();
    let mut timed = false;
    let mut let_go = false;
    let mut back: Option<Back> = None;
    // A directory paused before the watch began is refused; one paused under it is waited for.
    let mut begun = false;
    loop {
        let paused = begun && folder.is_paused()?;
        let opened_at = folder.root().to_path_buf();
        let end = (if paused {
            Ok(WatchEnd::HandedOver)
        } else {
            let tell_event = |event: WatchEvent| {
                if let WatchEvent::Watching { .. } = &event {
                    if let (false, Some(limit)) = (timed, stop_after) {
                        timed = true;
                        // Detached: the process ends with the watch.
                        std::thread::spawn(move || {
                            std::thread::sleep(limit);
                            stop.store(true, Ordering::SeqCst);
                        });
                    }
                    if let Some(back) = back.take() {
                        let_go = false;
                        return match back {
                            Back::TakenBack => say.line(taken_back(), || TAKEN_BACK_LINE.into()),
                            Back::Watching => say
                                .line(serde_json::json!({ "watching": true }), || {
                                    "watched again".into()
                                }),
                        };
                    }
                }
                tell(url, say, &folder, &mut conflicts, event)
            };
            match record {
                Some(record) => record.watch_folder(&folder, stop, tell_event),
                None => folder.watch_handing_over(stop, tell_event),
            }
        })
        .map_err(|error| ended(url, &opened_at, error))?;
        if end == WatchEnd::Stopped {
            return Ok(());
        }
        begun = true;
        // The path it was opened by, which reaches it however it was named.
        let root = folder.root().to_path_buf();
        let listed = Folder::listed_at(&root);
        drop(folder);
        if paused {
            let_go = true;
            say.line(paused_line(), || PAUSED_LINE.into())?;
            if let Some(record) = record {
                record.unwatched(&root, Some(marfa_core::folder::PAUSED));
            }
            if !Folder::wait_resumed(&root, stop) {
                return Ok(());
            }
            back = Some(Back::Watching);
        } else if !let_go {
            let_go = true;
            say.line(handed_over(), || HANDED_OVER_LINE.into())?;
        }
        let taken = Folder::take_back(
            &root,
            listed,
            stop,
            || folders::reopening(&root, server, renew),
            || held_elsewhere(say, record, &root),
        )
        .map_err(|error| ended(url, &root, error))?;
        folder = match taken {
            TakeBack::Folder { folder, held } => {
                if held || !paused {
                    back = Some(if held {
                        Back::Watching
                    } else {
                        Back::TakenBack
                    });
                }
                *folder
            }
            TakeBack::Stopped => return Ok(()),
            TakeBack::Removed => {
                return say.line(
                    serde_json::json!({ "watching": false, "listed": false }),
                    || "no longer follows a folder, so no longer watched".into(),
                );
            }
            TakeBack::Unlisted => {
                return say.line(
                    serde_json::json!({ "watching": false, "listed": false }),
                    || "no longer listed, so no longer watched".into(),
                );
            }
        };
    }
}

enum Back {
    TakenBack,
    Watching,
}

const HELD_LINE: &str = "held by another process, not the command it was let go to; watched again once that process lets it go";

fn held_elsewhere(say: Say<'_>, record: Option<&WatchRecord>, root: &Path) -> Result<(), CliError> {
    if let Some(record) = record {
        record.unwatched(root, Some(CoreError::ReadingHandle.code()));
    }
    say.line(
        serde_json::json!({
            "watching": false,
            "code": CoreError::ReadingHandle.code(),
            "reason": HELD_LINE,
        }),
        || HELD_LINE.into(),
    )
}

fn ended(server: &str, dir: &Path, error: WatchError<CliError>) -> CliError {
    match error {
        WatchError::CredentialRefused(error) if error.is_signed_out() => signed_out(error),
        WatchError::CredentialRefused(error) => refused_credential(server, &error),
        WatchError::FollowEnded(error) => CliError::Watch(
            format!(
                "the server's changes stopped reaching this directory: {}",
                output::printable(&error.to_string())
            ),
            error.answer().map(Box::new),
        ),
        WatchError::AddAgain {
            why: AddAgain::InstanceChanged,
            server,
        } => CliError::InstanceChanged(server),
        WatchError::AddAgain {
            why: AddAgain::ServerRestored,
            ..
        } => folders::server_restored(dir),
        WatchError::Unwatchable(reason) => CliError::Watch(reason, None),
        WatchError::Core(error) => error.into(),
        WatchError::Told(error) => error,
    }
}

fn signed_out(error: CoreError) -> CliError {
    match error {
        CoreError::RenewalFailed(cause) => signed_out(*cause),
        CoreError::SignedOut { origin } => CliError::SignedOut { origin },
        other => other.into(),
    }
}

fn tell(
    server: &str,
    say: Say<'_>,
    folder: &Folder,
    conflicts: &mut folders::Conflicts,
    event: WatchEvent,
) -> Result<(), CliError> {
    match event {
        WatchEvent::Watching { dir, storage } => {
            if let Some(cause) = &storage {
                storage::warn_of(&dir, cause);
            }
            say.note(&format!("watching {} (interrupt to stop)", dir.display()));
            Ok(())
        }
        WatchEvent::Busy { passes } => {
            say.note(&format!(
                "busy: {passes} passes started in the last minute; a folder at rest starts almost none"
            ));
            Ok(())
        }
        WatchEvent::Reclaimed { from, to } => {
            say.note(&format!(
                "gave back {} of disk the copy no longer needs ({from} bytes became {to})",
                from.saturating_sub(to)
            ));
            Ok(())
        }
        WatchEvent::ReclaimFailed(error) => {
            say.note(&format!(
                "warning: the copy could not be compacted ({}); it is tried again later and nothing was changed",
                output::printable(&error.to_string())
            ));
            Ok(())
        }
        WatchEvent::Missed { path } => {
            say.note(&format!(
                "warning: the hourly check rewrote {}, which a change had reached and the watch had left as it was",
                output::printable(&path)
            ));
            Ok(())
        }
        WatchEvent::WatcherFailed(error) => {
            say.note(&format!(
                "watch error: {}",
                output::printable(&error.to_string())
            ));
            Ok(())
        }
        WatchEvent::Retrying { error, wait } if marfa_core::folder::copy_changed(&error) => {
            say.note(&format!(
                "the copy changed under the pull as the server's changes arrived; the next pass, in {wait:?}, pulls again"
            ));
            Ok(())
        }
        WatchEvent::Retrying {
            error: error @ CoreError::StoreBusy(_),
            wait,
        } => {
            say.note(&format!(
                "another program kept writing to the directory's saved state while the watch wrote to it ({}); the watch goes on and tries again in {wait:?}",
                output::printable(&error.to_string())
            ));
            Ok(())
        }
        WatchEvent::Retrying { error, wait } => {
            say.note(&format!(
                "could not read the folder's items from the server ({}); trying again in {wait:?}, and after each failure \
                 a wait that doubles to {RETRY_MOST:?}, or longer where the server names one",
                output::printable(&error.to_string())
            ));
            Ok(())
        }
        WatchEvent::QueryWaits { error, wait } => {
            say.note(&format!(
                "the directory's changed query waits: the items it now holds could not be fetched ({error}); trying again in {wait:?}"
            ));
            Ok(())
        }
        WatchEvent::Reach(Some(reason)) => say.line(
            serde_json::json!({ "server": server, "reachable": false, "reason": reason }),
            || {
                format!(
                    "cannot reach the server at {server} ({}); edits wait here and go when it answers",
                    output::printable(&reason)
                )
            },
        ),
        WatchEvent::Limited { wait } => {
            let seconds = wait.map(|wait| wait.as_secs());
            say.line(
                serde_json::json!({ "server": server, "limited": true, "wait_seconds": seconds }),
                || match seconds {
                    Some(seconds) => format!("the server is limiting requests; waiting {seconds}s"),
                    None => "the server is limiting requests; waiting before sending again".into(),
                },
            )
        }
        WatchEvent::Reach(None) => say.line(
            serde_json::json!({ "server": server, "reachable": true, "reason": null }),
            || format!("the server at {server} answers again"),
        ),
        WatchEvent::Waiting { settings, scan } => say.report(
            serde_json::json!({ "settings": settings, "scan": scan }),
            || format!(
                "waiting: {}",
                output::printable(scan.root_gone.as_deref().unwrap_or_default())
            ),
        ),
        WatchEvent::Passed(pass) => passed(say, folder, conflicts, &pass),
    }
}

fn refused_credential(server: &str, said: &CoreError) -> CliError {
    CliError::Core(CoreError::Unauthorized {
        server: said.answer().map(Box::new),
        code: "credential_refused".into(),
        message: format!(
            "{}, and the next watch or push sends them",
            marfa_core::folder::credential_refused_said(server, said)
        ),
    })
}

fn drain_clause(report: &marfa_core::DrainReport) -> String {
    let mut clause = crate::output::folder_counts(report);
    if let Some(undelivered) = crate::output::folder_undelivered(report, "the next pass") {
        clause.push_str(&format!(", {undelivered}"));
    }
    clause
}

/// The refusal of the folder's title lookups is said only when it changes itself, so a held file or an excluded secret does not say an unchanged refusal again.
fn standing(
    scanned: &marfa_core::ScanReport,
    pulled: &marfa_core::PullReport,
    flagged: &[marfa_core::folder::Flagged],
    embeds: &[marfa_core::folder::Flagged],
    notices_changed: bool,
    lookup_changed: bool,
) -> Vec<String> {
    let notices: Vec<String> = if notices_changed {
        folders::unsure_lines(scanned)
            .into_iter()
            .chain(folders::uncarried_line(&pulled.uncarried))
            .chain((scanned.paused > 0).then(|| folders::paused_line(scanned.paused, false)))
            .chain((pulled.paused > 0).then(|| folders::paused_line(pulled.paused, true)))
            .chain(
                (scanned.paused_additions > 0)
                    .then(|| folders::paused_additions_line(scanned.paused_additions)),
            )
            .chain(
                (scanned.held_outside > 0)
                    .then(|| folders::held_outside_line(scanned.held_outside)),
            )
            .chain(scanned.warnings.iter().map(|file| {
                format!(
                    "{}: {}",
                    output::printable(&file.path),
                    output::printable(&file.reason)
                )
            }))
            .chain(folders::directory_lines(&scanned.directories))
            .chain(folders::secret_lines(&scanned.secrets))
            .chain(scanned.settling.iter().map(|path| {
                format!(
                    "{}: still changing, so not sent yet; it is sent once it stops",
                    output::printable(path)
                )
            }))
            .chain(folders::flagged_lines(flagged))
            .chain(folders::embed_lines(embeds))
            .collect()
    } else {
        Vec::new()
    };
    notices
        .into_iter()
        .chain(folders::lookup_line(scanned).filter(|_| lookup_changed))
        .collect()
}

fn passed(
    say: Say<'_>,
    folder: &Folder,
    conflicts: &mut folders::Conflicts,
    pass: &WatchPass,
) -> Result<(), CliError> {
    let WatchPass {
        settings,
        scan: scanned,
        drain: drained,
        pull: pulled,
        flagged,
        embeds,
        unplaced_changed,
        stopped_changed,
        notices_changed,
        lookup_changed,
    } = pass;
    let unplaced = unplaced_changed
        .then(|| folders::unplaced_line(pulled.unplaced))
        .flatten();
    let stopped = output::folder_stopped(&drained.report).filter(|_| *stopped_changed);
    // What stands is said when it changes; what happened, every time.
    let standing = standing(
        scanned,
        pulled,
        flagged,
        embeds,
        *notices_changed,
        *lookup_changed,
    );
    let said: Vec<String> = if say.json {
        Vec::new()
    } else {
        folders::trashed_lines(scanned)
            .into_iter()
            .chain(stopped)
            .chain(conflicts.say(folder, &drained.report))
            .chain(standing)
            .collect()
    };
    say.report(
        serde_json::json!({
            "settings": settings,
            "scan": scanned,
            "drain": drained,
            "pull": pulled,
        }),
        || {
            let held = pulled.unwritten + pulled.busy + pulled.outside + pulled.unsuited + pulled.absent;
            // A standing refusal of the settings file is said when it changes,
            // and an edit sent, whenever it is.
            let sent = marfa_core::SettingsFileReport {
                flagged: None,
                unwritten: None,
                ..settings.clone()
            };
            let settings: String = if *notices_changed {
                folders::settings_lines(settings, Some(&pulled.settings))
            } else {
                folders::settings_lines(&sent, None)
            }
            .into_iter()
            .map(|line| format!("{line}\n"))
            .collect();
            format!(
                "{settings}{} created, {} updated, {} renamed, {} deleted; {}; {} file(s) written{}{}{}{}",
                scanned.created,
                scanned.updated,
                scanned.renamed,
                scanned.deleted,
                drain_clause(&drained.report),
                pulled.written + pulled.rewritten,
                if held > 0 {
                    format!(", {held} not written")
                } else {
                    String::new()
                },
                [
                    (scanned.lost > 0)
                        .then(|| format!(", {} bound to an item that is gone", scanned.lost)),
                    (scanned.unreached > 0).then(|| {
                        format!(
                            ", {} held where the walk did not reach them",
                            scanned.unreached
                        )
                    }),
                    (scanned.carried > 0).then(|| {
                        format!(
                            ", {} kept because a file the folder holds or does not send carries them",
                            scanned.carried
                        )
                    }),
                ]
                .into_iter()
                .flatten()
                .collect::<String>(),
                [
                    (pulled.unmatched > 0).then(|| {
                        format!(
                        ", {} whose item the query does not match",
                            pulled.unmatched
                        )
                    }),
                    (pulled.removed > pulled.purged).then(|| {
                        format!(
                            ", {} removed whose item was trashed or left by state",
                            pulled.removed - pulled.purged
                        )
                    }),
                    (pulled.purged > 0)
                        .then(|| format!(", {} removed whose item was purged", pulled.purged)),
                ]
                .into_iter()
                .flatten()
                .collect::<String>(),
                [
                    (drained.gave_way > 0).then(|| folders::gave_way_line(drained.gave_way)),
                    unplaced.clone(),
                ]
                .into_iter()
                .flatten()
                .map(|line| format!("; {line}"))
                .collect::<String>()
            ) + &said
                .iter()
                .map(|line| format!("\n{line}"))
                .collect::<String>()
        },
    )
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    use super::*;
    use crate::output::tests::{pass, verdict};
    use marfa_core::{Verdict, WriteKind};

    #[test]
    fn a_folder_stopped_for_a_rollback_prints_each_step_on_its_own_line_naming_its_folder() {
        let reason =
            Unwatched::restored(Path::new("/notes"), "01a00000-0000-7000-8000-000000000001");
        let said = prefixed(Path::new("/notes"), &not_watched(&reason));
        assert!(!said.contains("\\u{a}"), "{said}");
        assert!(!said.contains("trying again"), "{said}");
        for step in 1..=5 {
            assert!(
                said.lines()
                    .any(|line| line.starts_with(&format!("/notes:   {step}. "))),
                "step {step}: {said}"
            );
        }
    }

    #[test]
    fn a_refusal_in_an_all_folders_watch_stays_one_line_naming_its_folder() {
        let reason = Unwatched {
            code: "unauthorized".into(),
            message: "refused\nother: not watched: fine\u{1b}[2K".into(),
        };
        let line = prefixed(Path::new("/notes"), &not_watched(&reason));
        assert_eq!(line.lines().count(), 1, "{line:?}");
        assert!(
            line.starts_with("/notes: not watched: refused\\u{a}other"),
            "{line:?}"
        );
        assert!(!line.contains('\u{1b}'), "{line:?}");
    }

    #[test]
    fn a_watch_line_says_the_pass_in_the_words_a_push_does() {
        let mut report = pass(
            3,
            12,
            vec![
                verdict(WriteKind::CreateItem, Some(Verdict::Accepted)),
                verdict(WriteKind::CreateItem, Some(Verdict::Accepted)),
            ],
        );
        report.undelivered = 2;
        assert_eq!(
            drain_clause(&report),
            "the server answered 3 change(s), creating 2 item(s); 12 more held back until the change each follows is answered, 2 change(s) not delivered, waiting for the next pass"
        );
        assert!(
            drain_clause(&report).starts_with(&crate::output::folder_counts(&report)),
            "the watch and the push say the same pass differently"
        );
        assert_eq!(
            drain_clause(&pass(0, 0, Vec::new())),
            "the server answered 0 change(s)"
        );
    }

    #[test]
    fn a_standing_lookup_refusal_is_said_when_it_changes_and_not_when_another_notice_does() {
        let why = "links by name wait, since the server has no title lookup";
        let refused = marfa_core::ScanReport {
            lookup_refused: Some(why.into()),
            secrets: vec![".env".into()],
            ..Default::default()
        };
        let pulled = marfa_core::PullReport::default();
        let say = |notices_changed, lookup_changed| {
            standing(&refused, &pulled, &[], &[], notices_changed, lookup_changed)
        };
        let excluded = say(true, false);
        assert!(
            excluded.iter().any(|line| line.contains(".env")),
            "the witness: the notice that changed is said: {excluded:?}"
        );
        assert!(
            !excluded.iter().any(|line| line == why),
            "another notice said the unchanged refusal again: {excluded:?}"
        );
        let refusal = say(false, true);
        assert_eq!(refusal, [why], "a refusal that changed was not said alone");
        let both = say(true, true);
        assert!(
            both.iter().any(|line| line == why) && both.len() == 2,
            "{both:?}"
        );
        assert!(say(false, false).is_empty());
    }

    #[test]
    fn a_refused_credential_reports_the_answer_the_server_sent_and_none_it_did_not() {
        let said = CoreError::Forbidden {
            code: "type_not_permitted".into(),
            message: "no".into(),
            server: Some(Box::new(marfa_core::ServerAnswer {
                status: 403,
                code: Some("type_not_permitted".into()),
                details: Some(serde_json::json!({ "grant": "core.note" })),
                request_id: None,
            })),
        };
        let envelope = refused_credential("https://one.test", &said).envelope();
        assert_eq!(envelope["error"]["code"], "unauthorized");
        assert_eq!(envelope["error"]["server"]["status"], 403);
        assert_eq!(envelope["error"]["server"]["details"]["grant"], "core.note");
        assert_eq!(envelope["error"]["local"]["code"], "credential_refused");

        let out = CoreError::SignedOut {
            origin: "https://one.test".into(),
        };
        let envelope = refused_credential("https://one.test", &out).envelope();
        assert!(envelope["error"]["server"].is_null());
    }

    #[test]
    fn a_refused_credential_is_not_sent_again_and_one_kept_since_is_tried_once() {
        let machine = Machine {
            named: Named::default(),
            json: false,
            registry: PathBuf::from("folders.json"),
            folders: Mutex::default(),
        };
        let dir = Path::new("/notes");
        let refused = Unwatched {
            code: "unauthorized".into(),
            message: "the server refused this folder's credential".into(),
        };
        machine.opened_with(dir, "https://one.test".into(), "first".into());
        machine.ended(dir, &refused);
        assert_eq!(
            machine.still_refused(dir, "https://one.test", "first"),
            Some(refused.clone())
        );
        // The witness: another credential is tried.
        assert_eq!(
            machine.still_refused(dir, "https://one.test", "second"),
            None
        );
        // Refused the same way, so nothing is said of it: kept all the same.
        machine.opened_with(dir, "https://one.test".into(), "second".into());
        machine.ended(dir, &refused);
        assert_eq!(
            machine.still_refused(dir, "https://one.test", "second"),
            Some(refused.clone()),
            "a second refused credential would be sent again at every try"
        );
        // A watch that ends otherwise does not hold its credential back.
        let ended = Unwatched {
            code: "not_found".into(),
            message: "the server's changes stopped reaching this directory".into(),
        };
        machine.opened_with(dir, "https://one.test".into(), "third".into());
        machine.ended(dir, &ended);
        assert_eq!(
            machine.still_refused(dir, "https://one.test", "third"),
            None
        );
    }

    #[test]
    fn a_folder_another_instance_answers_for_is_tried_again_only_once_its_key_server_or_settings_change()
     {
        let machine = Machine {
            named: Named::default(),
            json: false,
            registry: PathBuf::from("folders.json"),
            folders: Mutex::default(),
        };
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let settings = dir
            .join(marfa_core::folder::STATE_DIR)
            .join(marfa_core::folder::SETTINGS_FILE);
        std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
        std::fs::write(&settings, "folder: one\n").unwrap();
        let changed = Unwatched {
            code: INSTANCE_CHANGED.into(),
            message: marfa_core::folder::instance_changed_said("https://one.test"),
        };
        machine.opened_with(dir, "https://one.test".into(), "first".into());
        machine.ended(dir, &changed);
        assert_eq!(
            machine.still_refused(dir, "https://one.test", "first"),
            Some(changed.clone())
        );
        // The witness: each change is tried.
        assert_eq!(
            machine.still_refused(dir, "https://one.test", "second"),
            None
        );
        assert_eq!(
            machine.still_refused(dir, "https://two.test", "first"),
            None
        );
        std::fs::write(&settings, "folder: two\n").unwrap();
        assert_eq!(
            machine.still_refused(dir, "https://one.test", "first"),
            None
        );
        assert!(not_watched(&changed).contains("an hour"));
    }

    #[test]
    fn a_folder_s_stop_for_another_instance_counts_only_for_the_folder_it_follows_and_until_a_later_pass()
     {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let entry = |folder: &str,
                     heartbeat: &str,
                     ended: Option<&str>,
                     watching: bool,
                     reason: Option<&str>| {
            serde_json::json!({
                "pid": 1,
                "heartbeat_at": heartbeat,
                "heartbeat_interval_seconds": 5,
                "ended_at": ended,
                "folders": [{
                    "dir": dir,
                    "folder": folder,
                    "watching": watching,
                    "reason": reason,
                }],
            })
        };
        let record = |processes: Vec<serde_json::Value>| {
            serde_json::from_value::<crate::autostart::RecordFile>(
                serde_json::json!({ "processes": processes }),
            )
            .unwrap()
        };
        let followed = |folder: &str, last_success_at: Option<&str>| marfa_core::folder::Followed {
            origin: Some("https://one.test".into()),
            folder: Some(folder.into()),
            last_success_at: last_success_at.map(str::to_owned),
        };
        let now = std::time::SystemTime::UNIX_EPOCH
            + Duration::from_millis(
                u64::try_from(marfa_rules::time::read("2026-11-20T12:00:00.000Z").unwrap())
                    .unwrap(),
            );
        let stop = || {
            entry(
                "one",
                "2026-11-20T11:00:00.000Z",
                Some("2026-11-20T11:00:01.000Z"),
                false,
                Some(INSTANCE_CHANGED),
            )
        };
        let ended = record(vec![stop()]);
        // The witness: the same entry for the folder it follows, with no pass since.
        assert!(stopped_in(&ended, dir, &followed("one", None), now));
        assert!(stopped_in(
            &ended,
            dir,
            &followed("one", Some("2026-11-20T10:59:00.000Z")),
            now
        ));
        // The directory was added again and follows another folder.
        assert!(!stopped_in(&ended, dir, &followed("two", None), now));
        // A watch left the folder in step after the stop was written.
        assert!(!stopped_in(
            &ended,
            dir,
            &followed("one", Some("2026-11-20T11:30:00.000Z")),
            now
        ));
        // A current watch holds it.
        let held = record(vec![
            stop(),
            entry("one", "2026-11-20T11:59:59.000Z", None, true, None),
        ]);
        assert!(!stopped_in(&held, dir, &followed("one", None), now));
    }

    #[test]
    fn a_folder_another_instance_answers_for_has_its_root_read_once_an_hour() {
        let machine = Machine {
            named: Named::default(),
            json: false,
            registry: PathBuf::from("folders.json"),
            folders: Mutex::default(),
        };
        let dir = Path::new("/notes");
        let changed = Unwatched {
            code: INSTANCE_CHANGED.into(),
            message: marfa_core::folder::instance_changed_said("https://one.test"),
        };
        machine.opened_with(dir, "https://one.test".into(), "first".into());
        let stopped = Instant::now();
        machine.ended(dir, &changed);
        let minutes = |count: u64| stopped + Duration::from_secs(60 * count);
        let looks = [0, 5, 30, 59, 61, 62, 90, 121, 122, 125]
            .into_iter()
            .filter(|&at| machine.look_due(dir, minutes(at)))
            .collect::<Vec<_>>();
        assert_eq!(looks, [61, 121]);
        // The witness: a folder held for its credential is never looked at.
        let refused = Unwatched {
            code: "unauthorized".into(),
            message: "refused".into(),
        };
        machine.opened_with(dir, "https://one.test".into(), "first".into());
        machine.ended(dir, &refused);
        assert!(!machine.look_due(dir, minutes(600)));
    }

    #[test]
    fn a_directory_added_again_after_a_rollback_is_not_refused_from_memory() {
        let machine = Machine {
            named: Named::default(),
            json: false,
            registry: PathBuf::from("folders.json"),
            folders: Mutex::default(),
        };
        let dir = Path::new("/notes");
        // The mark in the folder's store is what stops it, and a directory added again has a new store, perhaps before the watch reads the registry without it.
        machine.opened_with(dir, "https://one.test".into(), "first".into());
        machine.ended(
            dir,
            &Unwatched::restored(dir, "01a00000-0000-7000-8000-000000000001"),
        );
        assert_eq!(
            machine.still_refused(dir, "https://one.test", "first"),
            None
        );
        // The witness: a refused credential is remembered.
        let refused = Unwatched {
            code: "unauthorized".into(),
            message: "refused".into(),
        };
        machine.ended(dir, &refused);
        assert_eq!(
            machine.still_refused(dir, "https://one.test", "first"),
            Some(refused)
        );
    }

    #[test]
    fn a_folder_signed_out_is_not_opened_again_with_the_credential_that_ended() {
        let machine = Machine {
            named: Named::default(),
            json: false,
            registry: PathBuf::from("folders.json"),
            folders: Mutex::default(),
        };
        let dir = Path::new("/notes");
        let out = Unwatched {
            code: "signed_out".into(),
            message: "signed out of https://one.test: sign in again".into(),
        };
        machine.opened_with(dir, "https://one.test".into(), "first".into());
        machine.ended(dir, &out);
        assert_eq!(
            machine.still_refused(dir, "https://one.test", "first"),
            Some(out)
        );
        // The witness: a credential kept since is tried.
        assert_eq!(
            machine.still_refused(dir, "https://one.test", "second"),
            None
        );
    }

    #[test]
    fn a_folder_signed_out_is_not_opened_with_that_credential_at_any_retry() {
        let named = |key: &str| Named {
            url: Some("https://one.test".into()),
            key: Some(key.into()),
            profile: None,
        };
        let dir = Path::new("/notes");
        let out = Unwatched {
            code: "signed_out".into(),
            message: "signed out of https://one.test: sign in again".into(),
        };
        let machine = Machine {
            named: named("first"),
            json: false,
            registry: PathBuf::from("folders.json"),
            folders: Mutex::default(),
        };
        machine.opened_with(dir, "https://one.test".into(), "first".into());
        machine.ended(dir, &out);
        for retry in 0..3 {
            let refused = machine.open(dir, Some("https://one.test")).err();
            assert_eq!(refused, Some(out.clone()), "retry {retry}");
        }
        // The witness: with another credential the folder is opened, which
        // here fails on its missing directory, not with the stored reason.
        let other = Machine {
            named: named("second"),
            ..machine
        };
        let opened = other.open(dir, Some("https://one.test")).err().unwrap();
        assert_ne!(opened, out);
    }

    #[test]
    fn a_folder_signed_out_stays_signed_out_while_its_credential_is_gone() {
        let machine = Machine {
            named: Named::default(),
            json: false,
            registry: PathBuf::from("folders.json"),
            folders: Mutex::default(),
        };
        let dir = Path::new("/notes");
        let gone = CliError::NoCredential {
            origin: "https://one.test".into(),
            profile: None,
        };
        // Nothing met yet: the absence is its own reason.
        assert_eq!(machine.ended_while_absent(dir, &gone), None);
        let out = Unwatched {
            code: "signed_out".into(),
            message: "signed out of https://one.test: sign in again".into(),
        };
        machine.opened_with(dir, "https://one.test".into(), "first".into());
        machine.ended(dir, &out);
        // Past the retry the renewal has dropped the credential: same reason.
        assert_eq!(machine.ended_while_absent(dir, &gone), Some(out));
        // The witness: another failure to read a credential is told as it is.
        let locked = CliError::NoKeychain("locked".into());
        assert_eq!(machine.ended_while_absent(dir, &locked), None);
    }

    #[test]
    fn a_watch_whose_sign_in_ended_leaves_with_the_credential_status_and_says_to_sign_in() {
        use crate::error::Exit;
        let origin = "http://localhost:8600".to_string();
        let signed_out = CoreError::SignedOut {
            origin: origin.clone(),
        };
        for error in [
            signed_out.clone(),
            CoreError::RenewalFailed(Box::new(signed_out)),
        ] {
            let ended = ended(
                &origin,
                Path::new("/folder"),
                WatchError::CredentialRefused(error),
            );
            assert_eq!(ended.exit(), Exit::Credential, "{ended}");
            assert!(ended.to_string().contains("marfa login"), "{ended}");
        }
        // The witness: a follow that ends for another cause is still the environment's.
        let other = ended(
            &origin,
            Path::new("/folder"),
            WatchError::FollowEnded(CoreError::NoServer),
        );
        assert_ne!(other.exit(), Exit::Credential);
    }

    #[test]
    fn an_interrupt_ends_a_watch_whose_pass_never_finishes_after_the_grace_and_not_before() {
        let (_never, ended) = mpsc::channel::<Result<(), CliError>>();
        let interrupted = Arc::new(AtomicBool::new(false));
        let seen = Arc::clone(&interrupted);
        let waiting = std::thread::spawn(move || {
            await_end(
                &ended,
                || seen.load(Ordering::SeqCst),
                Duration::from_millis(300),
            )
            .is_ok()
        });
        // The witness: with no interrupt it goes on waiting.
        std::thread::sleep(Duration::from_millis(700));
        assert!(!waiting.is_finished(), "ended with no interrupt");
        let raised = Instant::now();
        interrupted.store(true, Ordering::SeqCst);
        assert!(waiting.join().unwrap());
        let took = raised.elapsed();
        assert!(took >= Duration::from_millis(250), "{took:?}");
        assert!(took < Duration::from_secs(2), "{took:?}");
    }

    #[test]
    fn a_watch_that_ends_gives_its_own_result_and_a_thread_that_died_is_a_fault() {
        let (done, ended) = mpsc::channel();
        done.send(Err(CliError::Watch("stopped".into(), None)))
            .unwrap();
        let result = await_end(&ended, || true, Duration::from_secs(60));
        assert!(matches!(result, Err(CliError::Watch(ref reason, _)) if reason == "stopped"));
        let (done, ended) = mpsc::channel::<Result<(), CliError>>();
        drop(done);
        let result = await_end(&ended, || false, Duration::from_secs(60));
        assert!(matches!(result, Err(CliError::Core(CoreError::Fault(_)))));
    }
}
