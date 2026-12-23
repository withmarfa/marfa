//! macOS keeps a permission for a program that is not an app by the path of the one launchd
//! started, and asks again for another path. So the agent of a native install or of the folder
//! watch starts a copy of `marfa` at one path, which starts the real one as its child.

use std::ffi::OsString;
use std::fs::File;
use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::os::unix::process::ExitStatusExt as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::sync::atomic::{AtomicI32, AtomicU32, Ordering};
use std::time::Duration;

use marfa_rules::update_record::{ASK_LIMIT, run_within};

use crate::autostart::{after, plist_strings};
use crate::error::CliError;
use crate::server::launchd;
use crate::test_hooks;

// macOS shows the file's name when it asks.
const FILE: &str = "Library/Application Support/Marfa/marfa";

pub const GRACE: Duration = Duration::from_secs(20);

const NOT_STARTED: u8 = 127;

const ANSWER: i32 = 47;

static CHILD: AtomicI32 = AtomicI32::new(0);
static EARLY: AtomicI32 = AtomicI32::new(0);
static GRACE_SECONDS: AtomicU32 = AtomicU32::new(0);

// What the launcher does with its arguments never changes: an installed one outlives the release
// that made it.
pub fn ran() -> Option<ExitCode> {
    let mut arguments = std::env::args_os().skip(1);
    let program = PathBuf::from(arguments.next()?);
    let launcher = cfg!(target_os = "macos")
        && program.is_absolute()
        && std::env::current_exe().is_ok_and(|own| own.ends_with(FILE));
    launcher.then(|| run(&program, arguments))
}

fn run(program: &Path, arguments: impl Iterator<Item = OsString>) -> ExitCode {
    forward_stops();
    // The child stays in this process group: launchd stops what is left of the group once the
    // launcher has died, and nothing else would stop a child whose launcher was killed.
    let mut child = match Command::new(program).args(arguments).spawn() {
        Ok(child) => child,
        Err(error) => {
            crate::errln!("marfa: cannot start {}: {error}", program.display());
            return ExitCode::from(NOT_STARTED);
        }
    };
    CHILD.store(child.id() as libc::pid_t, Ordering::SeqCst);
    let early = EARLY.swap(0, Ordering::SeqCst);
    if early != 0 {
        send(early);
    }
    let status = child.wait();
    CHILD.store(0, Ordering::SeqCst);
    ExitCode::from(match status {
        Ok(status) => status
            .code()
            .or(status.signal().map(|signal| 128 + signal))
            .and_then(|code| u8::try_from(code).ok())
            .unwrap_or(1),
        Err(_) => 1,
    })
}

fn send(signal: libc::c_int) {
    let child = CHILD.load(Ordering::SeqCst);
    if child > 0 {
        // SAFETY: `kill` is async-signal-safe, and the ID is of a child not yet waited for.
        unsafe { libc::kill(child, signal) };
    } else {
        EARLY.store(signal, Ordering::SeqCst);
    }
}

extern "C" fn stop(signal: libc::c_int) {
    send(signal);
    let grace = GRACE_SECONDS.swap(0, Ordering::SeqCst);
    if grace > 0 {
        // SAFETY: `alarm` is async-signal-safe.
        unsafe { libc::alarm(grace) };
    }
}

extern "C" fn end_now(_signal: libc::c_int) {
    send(libc::SIGKILL);
}

fn forward_stops() {
    let grace = test_hooks::launcher_grace(GRACE).as_secs().max(1);
    GRACE_SECONDS.store(grace as u32, Ordering::SeqCst);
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
    for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
        on(signal, stop);
    }
}

pub fn path(home: &Path) -> PathBuf {
    home.join(FILE)
}

fn arguments_of(plist: &str) -> Option<Vec<String>> {
    plist_strings(after(plist, "<key>ProgramArguments</key>")?, "</array>")
}

pub fn program_of(plist: &str) -> Option<Vec<String>> {
    let mut arguments = arguments_of(plist)?;
    if arguments
        .first()
        .is_some_and(|first| Path::new(first).ends_with(FILE))
    {
        arguments.remove(0);
    }
    Some(arguments)
}

pub fn starts(launcher: &Path, plist: &str) -> bool {
    arguments_of(plist)
        .and_then(|arguments| arguments.into_iter().next())
        .is_some_and(|first| Path::new(&first) == launcher)
}

// Held until the agent that starts by the launcher is loaded: another `marfa` may not judge,
// replace or remove the launcher before then.
pub struct Ready {
    pub replaced: bool,
    _held: File,
}

// Where `replaced` is said, the caller restarts its own agent, and every other is restarted here.
pub fn ready(path: &Path, own: &str) -> Result<Ready, CliError> {
    let failed = |error: std::io::Error| {
        CliError::Install(format!(
            "cannot write {}, the copy of marfa that launchd starts: {error}",
            path.display()
        ))
    };
    let folder = path.parent().unwrap_or(path);
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)
        .map_err(failed)?;
    let held = lock(folder).map_err(failed)?;
    let replaced = asked(path).is_err();
    if replaced {
        let staging = folder.join(".new");
        let _ = std::fs::remove_dir_all(&staging);
        let placed = place(path, &staging, failed);
        let _ = std::fs::remove_dir_all(&staging);
        placed?;
        restart_all_but(own, path);
    }
    Ok(Ready {
        replaced,
        _held: held,
    })
}

fn lock(folder: &Path) -> std::io::Result<File> {
    let folder = File::open(folder)?;
    folder.lock()?;
    Ok(folder)
}

// A launcher that is only slow is kept, since what runs from it would have to restart.
fn asked(launcher: &Path) -> Result<(), String> {
    let mut ask = Command::new(launcher);
    ask.args(["/bin/sh", "-c", &format!("exit {ANSWER}")]);
    match run_within(ask, ASK_LIMIT) {
        Ok(ran) if ran.status.code() == Some(ANSWER) => Ok(()),
        Ok(ran) => Err(format!("{} {}", ran.status, ran.stderr.trim())),
        Err(error) if error.kind() == std::io::ErrorKind::TimedOut => Ok(()),
        Err(error) => Err(error.to_string()),
    }
}

// The copy is asked before it takes the place of a launcher that agents may run from. It is staged
// under the launcher's own path, by which `marfa` knows it is one.
fn place(
    launcher: &Path,
    staging: &Path,
    failed: impl Fn(std::io::Error) -> CliError,
) -> Result<(), CliError> {
    let staged = path(staging);
    copy_to(&staged).map_err(&failed)?;
    asked(&staged).map_err(|reason| {
        CliError::Install(format!(
            "cannot run {}, the copy of marfa that launchd starts: {reason}",
            launcher.display()
        ))
    })?;
    std::fs::rename(&staged, launcher).map_err(failed)
}

// Never a hard link: macOS names a running program by the newest of its links.
fn copy_to(staged: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(staged.parent().unwrap_or(staged))?;
    std::fs::copy(std::env::current_exe()?, staged)?;
    std::fs::set_permissions(staged, std::fs::Permissions::from_mode(0o755))?;
    File::open(staged)?.sync_all()
}

// macOS refuses everything to a program whose file is gone.
fn restart_all_but(own: &str, launcher: &Path) {
    for job in jobs_of(launcher).unwrap_or_default() {
        if job.label == own || !job.running {
            continue;
        }
        match launchd::kickstart(&job.label) {
            Ok(()) => crate::errln!(
                "restarted {}, because the copy of marfa that starts it was made again",
                job.label
            ),
            Err(error) => crate::errln!(
                "{} runs from a copy of marfa that was replaced, and could not be restarted: {error}",
                job.label
            ),
        }
    }
}

struct Job {
    label: String,
    running: bool,
}

// `None` where launchd does not say.
fn jobs_of(launcher: &Path) -> Option<Vec<Job>> {
    let domain = launchd::printed(None)?;
    let labels: std::collections::BTreeSet<&str> = domain
        .split_whitespace()
        .filter(|word| word.starts_with("so.marfa."))
        .collect();
    let started_by = format!("program = {}", launcher.display());
    let jobs = labels.into_iter().filter_map(|label| {
        let printed = launchd::printed(Some(label))?;
        let says = |wanted: &str| printed.lines().any(|line| line.trim() == wanted);
        says(&started_by).then(|| Job {
            label: label.to_string(),
            running: says("state = running"),
        })
    });
    Some(jobs.collect())
}

pub fn remove_unless_used() {
    let Ok(home) = launchd::home() else {
        return;
    };
    let launcher = path(&home);
    if !launcher.exists() {
        return;
    }
    let removed = (|| {
        let _held = lock(launcher.parent().unwrap_or(&launcher))?;
        if named_in(&home.join("Library/LaunchAgents"), &launcher)?
            || jobs_of(&launcher).is_none_or(|jobs| !jobs.is_empty())
        {
            return Ok(());
        }
        std::fs::remove_file(&launcher)
    })();
    if let Err(error) = removed {
        crate::errln!(
            "{}, the copy of marfa that launchd started, was left: {error}",
            launcher.display()
        );
    }
}

fn named_in(agents: &Path, launcher: &Path) -> std::io::Result<bool> {
    let entries = match std::fs::read_dir(agents) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        let marfas = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with("so.marfa.") && name.ends_with(".plist"));
        if marfas && starts(launcher, &std::fs::read_to_string(entry.path())?) {
            return Ok(true);
        }
    }
    Ok(false)
}
