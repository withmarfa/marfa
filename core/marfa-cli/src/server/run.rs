use std::fs::{File, OpenOptions, TryLockError};
use std::io::{ErrorKind, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

use marfa_rules::environment::INSTALL_DIR;
use marfa_rules::update_record::{
    self as record, ASK_LIMIT, Ending, MARFA, Outcome, Pending, UNFINISHED_STARTS, Upgrade,
    cannot_put_back, finish_swap, keep_served_release, previous_of, put_back, release_of,
};

#[cfg(target_os = "linux")]
use std::os::unix::process::CommandExt;
use std::os::unix::process::ExitStatusExt;

use crate::error::CliError;
use crate::server::logs::{self, RotatingLog};
use crate::server::ran::{self, PutBack};
use crate::server::{Folder, RunArgs, files, launchd, native, shell_word};
use crate::test_hooks;

/// A refusal of the database, which a restart will not change.
pub const REFUSED: i32 = 78;

/// Said by the service when the server refused its database; `install` and `status` look for it in the log.
pub const REFUSED_DATABASE: &str = "will not start on the database";

/// Said by the service when it put back the programs that last ran after a refusal; `upgrade` looks for it in the log.
pub const RAN_PUT_BACK: &str = "the programs that last ran on this install were put back";

const SERVER: &str = record::SERVER;

/// A failed exit, which both service managers start again.
const RESTART: i32 = 75;

const TRIAL_LIMIT: Duration = Duration::from_secs(10 * 60);

/// Counted from the server's last mark that its upgrade got further. A server that works can go silent for the sync of a large copy to a slow disk, and one of an earlier release marks only the beginning of an upgrade that may take hours.
const UPGRADE_LIMIT: Duration = Duration::from_secs(2 * 60 * 60);

/// The last `marfa server run` of the install, or a server that outlived it, holds its files until it ends.
const LET_GO_WAIT: Duration = Duration::from_secs(30);

/// A server ends within nine seconds of a stop (`instance/stop-exits-in-time`), unless its disk holds it.
pub const STOP_GRACE: Duration = Duration::from_secs(15);

const LOOK_EVERY: Duration = Duration::from_secs(2);

const POLL: Duration = Duration::from_millis(100);

pub const OWN: &str = env!("CARGO_PKG_VERSION");

static CHILD: AtomicI32 = AtomicI32::new(0);
static STOP: AtomicBool = AtomicBool::new(false);
static GRACE_SECONDS: AtomicU32 = AtomicU32::new(0);
static KILLED: AtomicBool = AtomicBool::new(false);

fn pass_on(signal: libc::c_int) -> bool {
    let child = CHILD.load(Ordering::SeqCst);
    // SAFETY: `kill` is async-signal-safe, and the ID is of a child not yet waited for.
    child > 0 && unsafe { libc::kill(child, signal) } == 0
}

extern "C" fn forward(signal: libc::c_int) {
    let again = STOP.swap(true, Ordering::SeqCst);
    pass_on(signal);
    if !again {
        // SAFETY: `alarm` is async-signal-safe.
        unsafe { libc::alarm(GRACE_SECONDS.load(Ordering::SeqCst)) };
    }
}

extern "C" fn end_now(_signal: libc::c_int) {
    if pass_on(libc::SIGKILL) {
        KILLED.store(true, Ordering::SeqCst);
    }
}

fn stop_grace() -> Duration {
    Duration::from_secs(test_hooks::stop_grace(STOP_GRACE).as_secs().max(1))
}

fn forward_stops() {
    GRACE_SECONDS.store(stop_grace().as_secs() as u32, Ordering::SeqCst);
    let on = |signal, handler: extern "C" fn(libc::c_int)| {
        // SAFETY: each handler only touches atomics and calls `kill` and `alarm`.
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = handler as libc::sighandler_t;
            action.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&mut action.sa_mask);
            libc::sigaction(signal, &action, std::ptr::null_mut());
        }
    };
    on(libc::SIGALRM, end_now);
    on(libc::SIGTERM, forward);
    on(libc::SIGINT, forward);
}

/// macOS has no parent-death signal; there launchd sends the process group a SIGTERM once this process ends, which a stuck server outlives (macOS 27.2).
#[cfg(target_os = "linux")]
fn die_with_the_parent(command: &mut Command) {
    let parent = std::process::id() as libc::pid_t;
    // SAFETY: the closure makes only async-signal-safe calls between `fork`
    // and `exec`.
    unsafe {
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            // The parent may have ended before the request was made.
            if libc::getppid() != parent {
                return Err(std::io::Error::other("the parent ended"));
            }
            Ok(())
        });
    }
}

#[cfg(not(target_os = "linux"))]
fn die_with_the_parent(_command: &mut Command) {}

/// What `held` last found, where it still finds something after the wait.
fn still<T>(mut held: impl FnMut() -> Option<T>) -> Option<T> {
    let began = Instant::now();
    loop {
        let found = held()?;
        if began.elapsed() >= test_hooks::let_go_wait(LET_GO_WAIT) {
            return Some(found);
        }
        std::thread::sleep(POLL);
    }
}

fn spoken(limit: Duration) -> String {
    match limit.as_secs() {
        seconds if seconds >= 3600 && seconds % 3600 == 0 => format!("{} hours", seconds / 3600),
        seconds if seconds >= 60 && seconds % 60 == 0 => format!("{} minutes", seconds / 60),
        seconds if limit.subsec_millis() == 0 => format!("{seconds} seconds"),
        _ => format!("{} ms", limit.as_millis()),
    }
}

fn release(server: &Path) -> Result<String, CliError> {
    release_of(server, ASK_LIMIT).map_err(CliError::Install)
}

fn beside() -> Result<PathBuf, CliError> {
    let exe = std::fs::canonicalize(std::env::current_exe()?)?;
    native::find_server(&exe).ok_or_else(|| {
        CliError::Install(format!(
            "{SERVER} was not found beside {}: it comes in the same package as marfa (Homebrew's marfa, or scripts/install.sh), so install that again. A {SERVER} elsewhere on the path is never used",
            exe.display()
        ))
    })
}

fn record_of(dir: &Path) -> record::Folder {
    record::Folder::beside(&native::Layout::new(dir).database())
}

fn server_locks(dir: &Path) -> Vec<PathBuf> {
    let layout = native::Layout::new(dir);
    let with = |path: PathBuf, suffix: &str| {
        let mut name = path.into_os_string();
        name.push(suffix);
        PathBuf::from(name)
    };
    vec![
        with(layout.database(), ".server-lock"),
        layout.blobs().join(".server-lock"),
        with(layout.socket(), ".lock"),
    ]
}

fn held(lock: &Path) -> bool {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(lock)
        .is_ok_and(|file| matches!(file.try_lock_shared(), Err(TryLockError::WouldBlock)))
}

fn trying(pending: &Pending, own: &str, theirs: &str) -> bool {
    theirs == pending.to && (own == pending.from || own == pending.to)
}

/// Another release is refused because the two share a database and a socket, except a new server the install in `dir` is trying after an update.
pub fn locate(dir: Option<&Path>) -> Result<PathBuf, CliError> {
    let server = beside()?;
    let theirs = release(&server)?;
    let pending = dir.and_then(|dir| record_of(dir).pending().ok().flatten());
    if pending.is_some_and(|pending| trying(&pending, OWN, &theirs)) {
        return Ok(server);
    }
    agree(&server, &theirs, OWN)?;
    Ok(server)
}

pub fn trying_update(dir: &Path, serviced: &str) -> bool {
    record_of(dir)
        .pending()
        .ok()
        .flatten()
        .is_some_and(|pending| {
            let part = |release: &str| release == pending.from || release == pending.to;
            part(serviced) && part(OWN)
        })
}

fn can_open(
    server: &Path,
    database: &Path,
    environment: &[(String, String)],
) -> std::io::Result<record::Ran> {
    let mut command = Command::new(server);
    command.arg("--can-open").arg(database);
    // The server reads settings beyond its own, such as `OTEL_*`, and what this shell sets is
    // not what the service starts it with.
    command.env_clear();
    for name in ["PATH", "HOME"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command.envs(environment.iter().map(|(name, value)| (name, value)));
    record::run_within(command, ASK_LIMIT)
}

pub fn will_not_open(
    server: &Path,
    database: &Path,
    environment: &[(String, String)],
) -> Option<String> {
    let ran = can_open(server, database, environment).ok()?;
    (ran.status.code() == Some(REFUSED)).then(|| ran.stderr.trim().to_string())
}

fn opens(server: &Path, database: &Path, environment: &[(String, String)]) -> Result<(), String> {
    let ran = can_open(server, database, environment).map_err(|error| error.to_string())?;
    match (ran.status.success(), ran.stderr.trim()) {
        (true, _) => Ok(()),
        (false, "") => Err(format!("it ended with {}", ran.status)),
        (false, said) => Err(said.to_string()),
    }
}

fn agree(server: &Path, theirs: &str, own: &str) -> Result<(), CliError> {
    if theirs != own {
        return Err(CliError::Install(format!(
            "{} is release {theirs} and this marfa is release {own}: the two are released together, so install the same release of both",
            server.display()
        )));
    }
    Ok(())
}

enum Sink {
    Inherit,
    File(Arc<Mutex<RotatingLog>>),
}

impl Sink {
    fn say(&self, line: &str) {
        crate::errln!("{line}");
        if let Sink::File(log) = self
            && let Ok(mut log) = log.lock()
        {
            let _ = log.write(format!("{line}\n").as_bytes());
        }
    }
}

fn pump(mut from: impl Read + Send + 'static, log: Arc<Mutex<RotatingLog>>) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let mut buffer = [0u8; 8192];
        loop {
            match from.read(&mut buffer) {
                Ok(0) => break,
                Ok(read) => {
                    if let Ok(mut log) = log.lock() {
                        let _ = log.write(&buffer[..read]);
                    }
                }
                Err(error) if error.kind() == ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
    })
}

fn now() -> String {
    let ms = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64);
    marfa_rules::time::written(ms)
}

enum Start {
    Trial { pending: Pending, counted: bool },
    Plain(String),
}

fn ended(sink: &Sink, ending: Ending) {
    match ending {
        Ending::Written => {}
        Ending::Marked(error) => sink.say(&format!(
            "The outcome of the update could not be written, so its record is marked as ended: {error}"
        )),
        Ending::Lost { written, marked } => sink.say(&format!(
            "The outcome of the update could not be kept: {written}; nor could its record be marked as ended: {marked}"
        )),
    }
}

fn uncleared(sink: &Sink, error: &std::io::Error) {
    sink.say(&format!(
        "The update's record could not be cleared: {error}"
    ));
}

struct Install {
    dir: PathBuf,
    name: String,
    record: record::Folder,
    database: PathBuf,
    environment: Vec<(String, String)>,
    server_locks: Vec<PathBuf>,
    /// Held while this process runs, so a second `marfa server run` of the install starts no server.
    lock: Option<File>,
}

impl Install {
    fn end(&self, sink: &Sink, pending: &Pending, outcome: Outcome, reason: String) {
        sink.say(&reason);
        ended(
            sink,
            self.record
                .end_keeping(&now(), outcome, pending, Some(reason)),
        );
    }

    fn clear(&self, sink: &Sink) {
        if let Err(error) = self.record.clear_pending() {
            uncleared(sink, &error);
        }
    }

    fn close(&self, sink: &Sink, pending: &Pending, outcome: Outcome, reason: String) {
        sink.say(&reason);
        let closed = self.record.close(&now(), outcome, pending, Some(reason));
        ended(sink, closed.kept);
        if let Err(error) = closed.cleared {
            uncleared(sink, &error);
        }
    }

    /// A release put back may be one that keeps no such record itself.
    fn name_release(&self, sink: &Sink, release: &str) {
        if let Err(error) = keep_served_release(&self.database, release) {
            sink.say(&format!(
                "Release {release} could not be named beside the database: {error}"
            ));
        }
    }

    /// A record kept after it ended lets the old `marfa` go on starting the new server, which is then no longer on trial.
    fn ended(&self, pending: &Pending) -> bool {
        self.record
            .last()
            .ok()
            .flatten()
            .is_some_and(|last| last.ends(pending))
    }

    fn settled(&self, trial: &Pending) -> bool {
        match self.record.pending() {
            Ok(Some(now)) => now.to != trial.to || now.attempt != trial.attempt || self.ended(&now),
            Ok(None) => true,
            Err(_) => false,
        }
    }

    fn still_held(&self) -> Option<&Path> {
        let held_now = || self.server_locks.iter().find(|lock| held(lock));
        still(held_now).map(PathBuf::as_path)
    }

    fn supervise(&mut self, sink: &Sink) {
        let Some(lock) = self.lock.take() else {
            return;
        };
        let mut taken = false;
        let beside = still(|| match lock.try_lock() {
            Err(TryLockError::WouldBlock) => Some(()),
            // The folder may be on a file system that has no locks.
            Err(TryLockError::Error(_)) => None,
            Ok(()) => {
                taken = true;
                None
            }
        });
        if beside.is_some() {
            sink.say(&format!(
                "Another `marfa server run` of this install still runs after {}, so this one starts no server and ends for the service to start it again.",
                spoken(test_hooks::let_go_wait(LET_GO_WAIT))
            ));
            std::process::exit(RESTART);
        }
        self.lock = taken.then_some(lock);
    }

    /// Counts this start before any program of the new release runs, so a start that hangs on its first word is counted too.
    fn begin(&self, sink: &Sink, server: &Path, pending: Pending) -> Result<Start, CliError> {
        // Before anything is decided or moved: a server that outlived its run may still be
        // changing the database.
        if let Some(lock) = self.still_held() {
            sink.say(&format!(
                "The last server of this install still holds {} after {}, so this start of release {} is not counted and ends for the service to start it again.",
                lock.display(),
                spoken(test_hooks::let_go_wait(LET_GO_WAIT)),
                pending.to
            ));
            std::process::exit(RESTART);
        }
        if self.record.marked().unwrap_or(true) {
            let theirs = release(server)?;
            sink.say(&format!(
                "How an earlier update ended is not yet written to its record in {}, so this start of release {theirs} is not counted, timed or put back. Free disk space there, then restart this server's service.",
                self.record.path().display()
            ));
            return Ok(Start::Plain(theirs));
        }
        if self.ended(&pending) || (OWN != pending.from && OWN != pending.to) {
            let theirs = release(server)?;
            self.reconcile(sink, &pending, &theirs);
            return Ok(Start::Plain(theirs));
        }
        let (from, to) = (&pending.from, &pending.to);
        if pending.starts >= UNFINISHED_STARTS {
            match release_of(server, ASK_LIMIT) {
                Ok(theirs) if !trying(&pending, OWN, &theirs) => {
                    self.reconcile(sink, &pending, &theirs);
                    return Ok(Start::Plain(theirs));
                }
                _ => self.roll_back(
                    sink,
                    &pending,
                    &format!(
                        "Release {to} ended {} times before it settled",
                        pending.starts
                    ),
                ),
            }
        }
        if let Err(error) = self.record.clear_upgrade() {
            sink.say(&format!(
                "An earlier start's upgrade mark could not be cleared, so this start of release {to} is not counted and does not run: {error}"
            ));
            std::process::exit(RESTART);
        }
        let counted = Pending {
            starts: pending.starts + 1,
            ..pending.clone()
        };
        let (trial, counted) = self.count(sink, &pending, counted, record::Folder::keep_pending);
        match release_of(server, ASK_LIMIT) {
            Err(why) => {
                sink.say(&format!(
                    "{why}, so this start of release {to} ends before it settles; the service starts it again, and puts release {from} back after {UNFINISHED_STARTS} such starts that are counted."
                ));
                std::process::exit(RESTART);
            }
            Ok(theirs) if self.reconcile(sink, &trial, &theirs) => Ok(Start::Trial {
                pending: trial,
                counted,
            }),
            Ok(theirs) => Ok(Start::Plain(theirs)),
        }
    }

    // The record is read back, because a write can fail after it put the record in place.
    fn count(
        &self,
        sink: &Sink,
        pending: &Pending,
        counted: Pending,
        write: impl FnOnce(&record::Folder, &Pending) -> std::io::Result<()>,
    ) -> (Pending, bool) {
        let to = &pending.to;
        let Err(error) = write(&self.record, &counted) else {
            return (counted, true);
        };
        if self.record.pending().ok().flatten().as_ref() == Some(&counted) {
            sink.say(&format!(
                "This start of release {to} was counted, but writing its record did not finish: {error}"
            ));
            return (counted, true);
        }
        sink.say(&format!(
            "This start of release {to} could not be counted, so it runs uncounted: {error}"
        ));
        (pending.clone(), false)
    }

    fn roll_back(&self, sink: &Sink, pending: &Pending, why: &str) -> ! {
        let (from, to, programs) = (&pending.from, &pending.to, &pending.programs);
        let why = &match &pending.limit_ended {
            Some(limit) => format!("{why}, and a start was ended because it {limit}"),
            None => why.to_string(),
        };
        if let Some(cannot) = cannot_put_back(pending, &self.database, &self.environment) {
            self.finish_forward(
                sink,
                pending,
                &format!("{why}, and release {from} cannot be put back: {cannot}"),
                ", and the server's log says why it ends.",
            );
        }
        match put_back(programs, OWN == to.as_str()) {
            Ok(()) => {
                self.name_release(sink, from);
                self.close(
                    sink,
                    pending,
                    Outcome::RolledBack,
                    format!("{why}, so release {from} was put back."),
                );
            }
            // Nothing was put back, so the new release is still whole but for its `marfa`.
            Err(error) if previous_of(programs, SERVER).is_file() => self.finish_forward(
                sink,
                pending,
                &format!("{why}, and release {from} could not be put back: {error}"),
                ", with both of its programs in place.",
            ),
            Err(error) => sink.say(&format!(
                "{why}, and release {from}'s server was put back, but not all of its programs: {error}. The next start finishes putting it back."
            )),
        }
        std::process::exit(RESTART);
    }

    /// When its `marfa` cannot be put in place, the record stays, ended, so the old `marfa` goes on starting the new server.
    fn finish_forward(&self, sink: &Sink, pending: &Pending, why: &str, stays: &str) -> ! {
        let (from, to) = (&pending.from, &pending.to);
        match finish_swap(&pending.programs) {
            Ok(()) => self.close(
                sink,
                pending,
                Outcome::Failed,
                format!("{why}. Release {to} stays{stays}"),
            ),
            Err(error) => self.end(
                sink,
                pending,
                Outcome::Failed,
                format!(
                    "{why}, and release {to}'s marfa could not be put in place: {error}. Release {from}'s marfa goes on starting release {to}'s server. Install release {to} on this host, then restart this server's service."
                ),
            ),
        }
        std::process::exit(RESTART);
    }

    fn reconcile(&self, sink: &Sink, pending: &Pending, theirs: &str) -> bool {
        let (from, to, programs) = (&pending.from, &pending.to, &pending.programs);
        if trying(pending, OWN, theirs) {
            return true;
        }
        let ended_already = self.ended(pending);
        let reason = if OWN == from && theirs == from {
            let _ = record::drop_next(programs);
            (!ended_already).then(|| {
                (
                    Outcome::RolledBack,
                    format!("The update to release {to} did not finish, so release {from} runs."),
                )
            })
        } else if OWN == to && theirs == from {
            // Putting back stopped between the two programs.
            let restored = std::fs::rename(previous_of(programs, MARFA), programs.join(MARFA))
                .and_then(|()| record::drop_next(programs))
                .and_then(|()| record::sync_folder(programs));
            self.name_release(sink, from);
            let (outcome, reason) = match restored {
                Ok(()) => (
                    Outcome::RolledBack,
                    format!(
                        "Release {from}'s server was put back before this start, so its marfa was put back too."
                    ),
                ),
                Err(error) => (
                    Outcome::Failed,
                    format!(
                        "Release {from}'s server was put back, but its marfa could not be: {error}. Install release {from} on this host, then run `marfa server upgrade` for this server."
                    ),
                ),
            };
            self.close(sink, pending, outcome, reason);
            std::process::exit(RESTART);
        } else {
            let _ = record::drop_next(programs);
            (!ended_already).then(|| {
                (
                    Outcome::Failed,
                    format!(
                        "The programs were replaced with release {theirs} before release {to} settled, so the update to release {to} ended."
                    ),
                )
            })
        };
        match reason {
            Some((outcome, reason)) => self.close(sink, pending, outcome, reason),
            None => self.clear(sink),
        }
        false
    }
}

pub fn run(args: &RunArgs) -> Result<(), CliError> {
    // A service manager may start this under a umask that opens what it makes to a group.
    // SAFETY: `umask` takes a mask and cannot fail.
    unsafe { libc::umask(0o077) };
    let dir = &args.dir;
    let server = beside()?;
    let mut command = Command::new(&server);
    command.stdin(Stdio::null());
    let mut sink = Sink::Inherit;
    let mut folder_arg = String::new();
    let mut install = None;
    let mut log_path = None;
    if dir.dir.is_some() {
        let folder = Folder::new(dir)?;
        let (state, _) = folder.require_state()?;
        folder_arg = format!(" --dir {}", shell_word(&folder.dir));
        let settings = folder.read(files::SETTINGS)?.unwrap_or_default();
        let environment = native::environment(&folder.dir, state.port, &settings);
        command.envs(environment.iter().map(|(name, value)| (name, value)));
        if launchd::supported() {
            log_path = Some(launchd::server_log(&state.name)?);
        }
        let record = record_of(&folder.dir);
        // A check runs beside the service it checks, and must not take the service's lock.
        let lock = match args.check {
            true => None,
            false => Some(record.supervisor_lock().map_err(|error| {
                CliError::Io(std::io::Error::new(
                    error.kind(),
                    format!(
                        "cannot open the update's lock in {}: {error}",
                        record.path().display()
                    ),
                ))
            })?),
        };
        install = Some(Install {
            dir: folder.dir.clone(),
            name: state.name.clone(),
            record,
            database: native::Layout::new(&folder.dir).database(),
            environment,
            server_locks: server_locks(&folder.dir),
            lock,
        });
    }
    let accept = |install: Option<&Install>, theirs: &str| {
        let pending = install.and_then(|install| install.record.pending().ok().flatten());
        match pending.is_some_and(|pending| trying(&pending, OWN, theirs)) {
            true => Ok(()),
            false => agree(&server, theirs, OWN),
        }
    };
    if args.check {
        return accept(install.as_ref(), &release(&server)?);
    }
    if let Some(path) = &log_path {
        let log = RotatingLog::open(path, logs::LIMIT).map_err(|error| {
            CliError::Io(std::io::Error::new(
                error.kind(),
                format!("cannot open the log {}: {error}", path.display()),
            ))
        })?;
        sink = Sink::File(Arc::new(Mutex::new(log)));
    }
    if let Some(install) = &mut install {
        install.supervise(&sink);
    }
    let supervising = install.as_ref().filter(|install| install.lock.is_some());
    if let Some(install) = supervising {
        command.env(INSTALL_DIR, &install.dir);
    }
    if let Some(Err(error)) = supervising.map(|install| install.record.unmark()) {
        sink.say(&format!(
            "How an earlier update ended is still not written to its record: {error}"
        ));
    }
    let pending = match supervising.map(|install| install.record.pending()) {
        Some(Ok(pending)) => pending,
        Some(Err(error)) => {
            sink.say(&format!(
                "The update's record does not read, so this start ignores it: {error}"
            ));
            None
        }
        None => None,
    };
    let start = match (supervising, pending) {
        (Some(install), Some(pending)) => install.begin(&sink, &server, pending)?,
        _ => Start::Plain(release(&server)?),
    };
    let mut keeping = None;
    let trial = match start {
        Start::Trial { pending, counted } => supervising.map(|install| (install, pending, counted)),
        Start::Plain(theirs) => {
            accept(install.as_ref(), &theirs)?;
            keeping = supervising.and_then(|install| keep_ran(install, &sink, &server, &theirs));
            None
        }
    };
    let mut pumps = Vec::new();
    if let Sink::File(_) = &sink {
        command.stdout(Stdio::piped()).stderr(Stdio::piped());
    }
    // The server stays in this process's group so a service manager's clean-up reaches it.
    die_with_the_parent(&mut command);
    forward_stops();
    let mut child = command.spawn().map_err(|error| {
        CliError::Install(format!("cannot start {}: {error}", server.display()))
    })?;
    CHILD.store(child.id() as i32, Ordering::SeqCst);
    if STOP.load(Ordering::SeqCst) {
        pass_on(libc::SIGTERM);
        // SAFETY: `alarm` takes a number and cannot fail. The stop's own may have gone off already.
        unsafe { libc::alarm(GRACE_SECONDS.load(Ordering::SeqCst)) };
    }
    if let Sink::File(log) = &sink {
        if let Some(out) = child.stdout.take() {
            pumps.push(pump(out, log.clone()));
        }
        if let Some(err) = child.stderr.take() {
            pumps.push(pump(err, log.clone()));
        }
    }
    let (status, limit_ended) = match &trial {
        Some((install, pending, _)) => on_trial(install, &sink, &mut child, pending)?,
        None => (serve(&mut child, &sink, keeping)?, None),
    };
    CHILD.store(0, Ordering::SeqCst);
    for pump in pumps {
        let _ = pump.join();
    }
    if KILLED.load(Ordering::SeqCst) {
        sink.say(&format!(
            "{SERVER} did not end within {} of the stop, so it was killed.",
            spoken(stop_grace())
        ));
    }
    // A start ended at the limit stays counted, whatever stop came after.
    let stopped = STOP.load(Ordering::SeqCst) && limit_ended.is_none();
    if let Some((install, pending, counted)) = &trial {
        ended_trial(
            install,
            &sink,
            pending,
            *counted,
            status,
            stopped,
            limit_ended,
        );
    }
    if status.code() == Some(REFUSED) && !stopped {
        if let (None, Some(install)) = (&trial, supervising) {
            put_back_ran(install, &sink, &server);
        }
        sink.say(&format!(
            "{SERVER} {REFUSED_DATABASE} (exit status {REFUSED}); the lines above say why. This service stays up and does nothing, so that it is not started again into the same refusal. Stop it with `marfa server stop{folder_arg}`, fix the database, then run `marfa server start{folder_arg}`."
        ));
        while !STOP.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(250));
        }
        std::process::exit(0);
    }
    std::process::exit(exit_code(status, stopped));
}

fn keep_ran(install: &Install, sink: &Sink, server: &Path, release: &str) -> Option<ran::Keeping> {
    if native::from_homebrew(server) {
        sink.say("Homebrew installed these programs, so they are not kept to be put back after a refused start: Homebrew keeps only its newest release.");
        return None;
    }
    let programs = ran::programs_of(server);
    let link = |from: &Path, to: &Path| std::fs::hard_link(from, to);
    let kept = ran::Kept::new(programs.clone(), &install.name);
    match ran::keep(kept, release, &install.database, link) {
        Ok(keeping) => Some(keeping),
        Err(error) => {
            sink.say(&format!(
                "The programs in {} cannot be kept to be put back after a refused start: {error}",
                programs.display()
            ));
            None
        }
    }
}

fn serve(
    child: &mut Child,
    sink: &Sink,
    mut keeping: Option<ran::Keeping>,
) -> std::io::Result<ExitStatus> {
    let mut wait = POLL;
    while let Some(kept) = keeping.take() {
        // Asked after `try_wait`, so a server that named its release and ended is still kept.
        let exited = child.try_wait()?;
        if kept.ran() {
            promote(sink, kept);
        } else if exited.is_none() {
            keeping = Some(kept);
            std::thread::sleep(wait);
            wait = (wait * 2).min(LOOK_EVERY);
        }
        if let Some(status) = exited {
            return Ok(status);
        }
    }
    child.wait()
}

fn promote(sink: &Sink, kept: ran::Keeping) {
    let release = kept.release().to_string();
    if let Err(error) = kept.promote() {
        sink.say(&format!(
            "Release {release}'s programs could not be kept as the ones that last ran on this install: {error}"
        ));
    }
}

fn put_back_ran(install: &Install, sink: &Sink, server: &Path) {
    if native::from_homebrew(server) {
        return;
    }
    let kept = ran::Kept::new(ran::programs_of(server), &install.name);
    let opens = |kept: &Path| opens(kept, &install.database, &install.environment);
    match ran::put_back_refused(&kept, &install.dir, OWN, opens) {
        Ok((release, left)) => {
            for line in left {
                sink.say(&line);
            }
            sink.say(&format!(
                "{SERVER} {REFUSED_DATABASE} (exit status {REFUSED}); the lines above say why. Release {release} last ran on this install, so {RAN_PUT_BACK}, and the service starts {release} again."
            ));
            std::process::exit(RESTART);
        }
        Err(PutBack::Absent | PutBack::Done { .. }) => {}
        Err(PutBack::Left(why)) => sink.say(&format!(
            "The programs that last ran on this install stay where they are: {why}."
        )),
        Err(PutBack::Partly(why)) => sink.say(&why),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Starting,
    Upgrading,
    Upgraded,
}

fn on_trial(
    install: &Install,
    sink: &Sink,
    child: &mut Child,
    trial: &Pending,
) -> std::io::Result<(ExitStatus, Option<String>)> {
    let settle_limit = test_hooks::trial_limit(TRIAL_LIMIT);
    let upgrade_limit = test_hooks::upgrade_limit(UPGRADE_LIMIT);
    let allowed = |stage| match stage {
        Stage::Upgrading => upgrade_limit,
        Stage::Starting | Stage::Upgraded => settle_limit,
    };
    let (mut stage, mut since) = (Stage::Starting, Instant::now());
    let mut looked = since;
    let mut marked_at = None;
    loop {
        if let Some(status) = child.try_wait()? {
            return Ok((status, None));
        }
        if since.elapsed() >= allowed(stage) || looked.elapsed() >= LOOK_EVERY {
            looked = Instant::now();
            if install.settled(trial) {
                return Ok((child.wait()?, None));
            }
            let marked = install.record.upgrade().ok().flatten();
            let now = match (stage, marked) {
                (Stage::Starting, Some(Upgrade::Began)) => Stage::Upgrading,
                (Stage::Starting | Stage::Upgrading, Some(Upgrade::Ended)) => Stage::Upgraded,
                _ => stage,
            };
            let mut further = false;
            if let Ok(at) = install.record.upgrade_marked_at() {
                further = marked_at.replace(at) != Some(at) && now == Stage::Upgrading;
            }
            if now != stage || further {
                (stage, since) = (now, Instant::now());
            }
        }
        // A stop someone asked for has reached the server already.
        if since.elapsed() >= allowed(stage) && !STOP.load(Ordering::SeqCst) {
            let why = match stage {
                Stage::Starting => {
                    format!("did not settle within {} of starting", spoken(settle_limit))
                }
                Stage::Upgrading => format!(
                    "showed no progress in upgrading the database for {}",
                    spoken(upgrade_limit)
                ),
                Stage::Upgraded => format!(
                    "did not settle within {} of upgrading the database",
                    spoken(settle_limit)
                ),
            };
            sink.say(&format!(
                "Release {} {why}, so this start of it is ended.",
                trial.to
            ));
            return Ok((stop(child)?, Some(why)));
        }
        std::thread::sleep(POLL);
    }
}

fn stop(child: &mut Child) -> std::io::Result<ExitStatus> {
    // SAFETY: a signal to a process this one started and has not yet waited for.
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    let began = Instant::now();
    while began.elapsed() < STOP_GRACE {
        if let Some(status) = child.try_wait()? {
            return Ok(status);
        }
        std::thread::sleep(POLL);
    }
    let _ = child.kill();
    child.wait()
}

fn exit_code(status: ExitStatus, stopped: bool) -> i32 {
    match (status.code(), status.signal()) {
        (Some(code), _) => code,
        // A stop that was passed on ended it as asked.
        (None, Some(libc::SIGTERM | libc::SIGINT)) if stopped => 0,
        (None, signal) => 128 + signal.unwrap_or(0),
    }
}

fn ended_trial(
    install: &Install,
    sink: &Sink,
    trial: &Pending,
    counted: bool,
    status: ExitStatus,
    stopped: bool,
    limit_ended: Option<String>,
) {
    let to = &trial.to;
    let pending = match install.record.pending() {
        Ok(Some(pending))
            if pending.to == trial.to
                && pending.attempt == trial.attempt
                && !install.ended(&pending) =>
        {
            pending
        }
        Ok(_) => return,
        Err(error) => {
            sink.say(&format!(
                "The update's record does not read after the server ended: {error}"
            ));
            std::process::exit(RESTART);
        }
    };
    if stopped {
        // A stop someone asked for is not the new release failing.
        let uncounted = Pending {
            starts: pending.starts.saturating_sub(1),
            ..pending
        };
        if let Err(error) = counted
            .then(|| install.record.keep_pending(&uncounted))
            .transpose()
        {
            sink.say(&format!(
                "This stop could not be taken off the starts of release {to}: {error}"
            ));
        }
        std::process::exit(exit_code(status, stopped));
    }
    if let Some(why) = limit_ended {
        let limited = Pending {
            limit_ended: Some(why),
            ..pending.clone()
        };
        if let Err(error) = install.record.keep_pending(&limited) {
            sink.say(&format!(
                "Why the limit ended this start of release {to} could not be kept: {error}"
            ));
        }
    } else if status.code() == Some(REFUSED) {
        install.roll_back(
            sink,
            &pending,
            &format!(
                "Release {to} refused this server's database or settings (exit status {REFUSED})"
            ),
        );
    }
    sink.say(&format!(
        "Release {to} ended before it settled ({}); the service starts it again, and puts release {} back after {UNFINISHED_STARTS} such starts that are counted.",
        match (status.code(), status.signal()) {
            (Some(code), _) => format!("exit status {code}"),
            (None, Some(signal)) => format!("signal {signal}"),
            (None, None) => "no status".to_string(),
        },
        pending.from
    ));
    std::process::exit(RESTART);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_of_another_release_is_refused_by_name() {
        let server = Path::new("marfa-server");
        agree(server, "0.0.70", "0.0.70").unwrap();
        let error = agree(server, "0.0.70", "0.0.71").unwrap_err().to_string();
        assert!(
            error.contains("0.0.70") && error.contains("0.0.71"),
            "{error}"
        );
    }

    #[test]
    fn only_the_new_server_of_an_unsettled_update_runs_under_another_release() {
        let pending = Pending {
            from: "0.0.74".into(),
            to: "0.0.75".into(),
            schema: Some(1),
            starts: 0,
            programs: PathBuf::from("/bin"),
            attempt: None,
            limit_ended: None,
        };
        assert!(trying(&pending, "0.0.74", "0.0.75"));
        assert!(trying(&pending, "0.0.75", "0.0.75"));
        assert!(!trying(&pending, "0.0.74", "0.0.74"));
        assert!(!trying(&pending, "0.0.75", "0.0.74"));
        assert!(!trying(&pending, "0.0.74", "0.0.76"));
        assert!(!trying(&pending, "0.0.73", "0.0.75"));
    }

    #[test]
    fn programs_of_another_release_do_not_turn_a_success_into_a_failure() {
        let dir = tempfile::tempdir().unwrap();
        let install = Install {
            dir: dir.path().to_path_buf(),
            name: "marfa".into(),
            record: record_of(dir.path()),
            database: dir.path().join("marfa.db"),
            environment: Vec::new(),
            server_locks: Vec::new(),
            lock: None,
        };
        let pending = Pending {
            from: "0.0.74".into(),
            to: "0.0.75".into(),
            schema: Some(1),
            starts: 1,
            programs: dir.path().to_path_buf(),
            attempt: Some("attempt".into()),
            limit_ended: None,
        };
        let reconciled = || {
            install.record.keep_pending(&pending).unwrap();
            install.reconcile(&Sink::Inherit, &pending, "0.0.76");
            assert_eq!(install.record.pending().unwrap(), None);
            install.record.last().unwrap().unwrap().outcome
        };
        assert_eq!(reconciled(), "failed", "the witness");
        install
            .record
            .end(&now(), Outcome::Succeeded, "0.0.75", None, Some("attempt"))
            .unwrap();
        assert_eq!(reconciled(), "succeeded");
    }

    fn trial(dir: &Path) -> (Install, Pending) {
        let install = Install {
            dir: dir.to_path_buf(),
            name: "marfa".into(),
            record: record_of(dir),
            database: dir.join("marfa.db"),
            environment: Vec::new(),
            server_locks: Vec::new(),
            lock: None,
        };
        let pending = Pending {
            from: "0.0.74".into(),
            to: "0.0.75".into(),
            schema: Some(1),
            starts: 1,
            programs: dir.to_path_buf(),
            attempt: Some("attempt".into()),
            limit_ended: None,
        };
        install.record.keep_pending(&pending).unwrap();
        (install, pending)
    }

    // A folder where the outcome's partial write goes makes writing it fail, as a full disk does.
    fn unwritable(install: &Install) {
        std::fs::create_dir_all(install.record.path().join("last.json.partial")).unwrap();
    }

    #[test]
    fn an_ending_found_at_start_that_cannot_be_written_is_marked_and_the_record_goes() {
        let dir = tempfile::tempdir().unwrap();
        let (install, pending) = trial(dir.path());
        unwritable(&install);
        install.reconcile(&Sink::Inherit, &pending, "0.0.76");
        assert_eq!(install.record.pending().unwrap(), None);
        assert!(install.record.path().join("ended-failed.json").exists());
        let last = install.record.last().unwrap().unwrap();
        assert_eq!(
            (last.outcome.as_str(), last.release.as_str()),
            ("failed", "0.0.75")
        );
    }

    #[test]
    fn a_start_beside_a_marked_ending_counts_ends_and_puts_back_nothing() {
        use std::os::unix::fs::PermissionsExt;
        let start = |marked: bool| {
            let dir = tempfile::tempdir().unwrap();
            let (install, pending) = trial(dir.path());
            let server = dir.path().join(SERVER);
            std::fs::write(&server, "#!/bin/sh\necho 'marfa-server 0.0.75'\n").unwrap();
            std::fs::set_permissions(&server, std::fs::Permissions::from_mode(0o700)).unwrap();
            let marker = install.record.path().join("ended-succeeded.json");
            if marked {
                std::fs::write(&marker, serde_json::to_string(&pending).unwrap()).unwrap();
            }
            let started = install
                .begin(&Sink::Inherit, &server, pending.clone())
                .unwrap();
            assert!(matches!(started, Start::Plain(ref theirs) if theirs == "0.0.75"));
            assert_eq!(marker.exists(), marked);
            install.record.pending().unwrap() == Some(pending)
        };
        // This test's own release is neither the update's old nor its new one.
        assert!(
            !start(false),
            "the witness: without a marker, the start ends the update"
        );
        assert!(start(true), "the record is left as it was");
    }

    #[test]
    fn a_start_on_trial_that_cannot_be_counted_still_runs() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let (install, pending) = trial(dir.path());
        let pending = Pending {
            from: OWN.into(),
            ..pending
        };
        install.record.keep_pending(&pending).unwrap();
        let server = dir.path().join(SERVER);
        std::fs::write(&server, "#!/bin/sh\necho 'marfa-server 0.0.75'\n").unwrap();
        std::fs::set_permissions(&server, std::fs::Permissions::from_mode(0o700)).unwrap();
        // Stands in for a full disk: the record cannot be written again.
        let partial = install.record.path().join("pending.json.partial");
        std::fs::create_dir_all(&partial).unwrap();
        let started = install
            .begin(&Sink::Inherit, &server, pending.clone())
            .unwrap();
        assert!(matches!(
            started,
            Start::Trial { pending: ref trial, counted: false } if *trial == pending
        ));
        assert_eq!(install.record.pending().unwrap(), Some(pending.clone()));

        std::fs::remove_dir(&partial).unwrap();
        let started = install
            .begin(&Sink::Inherit, &server, pending.clone())
            .unwrap();
        assert!(
            matches!(
                started,
                Start::Trial { pending: ref trial, counted: true } if trial.starts == pending.starts + 1
            ),
            "the witness: with room, the start is counted"
        );
        assert_eq!(
            install.record.pending().unwrap().unwrap().starts,
            pending.starts + 1
        );
    }

    #[test]
    fn a_start_whose_record_failed_after_it_was_in_place_is_counted() {
        let dir = tempfile::tempdir().unwrap();
        let (install, pending) = trial(dir.path());
        let counted = Pending {
            starts: pending.starts + 1,
            ..pending.clone()
        };
        let failing = |before: bool| {
            move |record: &record::Folder, kept: &Pending| {
                if !before {
                    record.keep_pending(kept)?;
                }
                Err(std::io::Error::other("the folder did not sync"))
            }
        };
        let (kept, was_counted) =
            install.count(&Sink::Inherit, &pending, counted.clone(), failing(true));
        assert_eq!((kept, was_counted), (pending.clone(), false), "the witness");
        let (kept, was_counted) =
            install.count(&Sink::Inherit, &pending, counted.clone(), failing(false));
        assert_eq!((kept, was_counted), (counted.clone(), true));
        assert_eq!(install.record.pending().unwrap(), Some(counted));
    }

    #[test]
    fn a_limit_is_said_in_minutes_when_it_is_whole_minutes() {
        assert_eq!(spoken(TRIAL_LIMIT), "10 minutes");
        assert_eq!(spoken(UPGRADE_LIMIT), "2 hours");
        assert_eq!(spoken(Duration::from_millis(1500)), "1500 ms");
        assert_eq!(spoken(LET_GO_WAIT), "30 seconds");
    }
}
