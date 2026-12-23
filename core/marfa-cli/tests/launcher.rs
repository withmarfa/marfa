//! macOS gives a program its permissions by the path of the one that launchd started, so launchd starts a copy of `marfa` at a path that stays, and that copy starts the real one.
#![cfg(target_os = "macos")]

#[path = "support/quiet.rs"]
mod quiet;

use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

struct Launcher {
    home: tempfile::TempDir,
    path: PathBuf,
}

impl Launcher {
    fn new() -> Launcher {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().join("Library/Application Support/Marfa");
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("marfa");
        std::fs::copy(quiet::marfa().get_program(), &path).unwrap();
        Launcher { home, path }
    }

    fn command(&self, arguments: &[&str]) -> Command {
        let mut command = quiet::quiet(Command::new(&self.path));
        command.args(arguments);
        command
    }

    /// Runs a shell that writes its process ID once it is ready for a signal.
    fn started(&self, script: &str, env: &[(&str, &str)]) -> Hop {
        let ready = self.home.path().join("ready");
        let _ = std::fs::remove_file(&ready);
        let script = format!(
            "{script}; echo $$ > '{0}.new'; mv '{0}.new' '{0}'; while :; do sleep 0.05; done",
            ready.display()
        );
        let child = self
            .command(&["/bin/sh", "-c", &script])
            .envs(env.iter().copied())
            .spawn()
            .unwrap();
        let program = within(10, || std::fs::read_to_string(&ready).ok())
            .expect("the program never started")
            .trim()
            .parse()
            .unwrap();
        Hop { child, program }
    }
}

struct Hop {
    child: Child,
    program: libc::pid_t,
}

impl Hop {
    fn signal(&self, signal: libc::c_int) {
        // SAFETY: the child is not yet waited for, so the ID is its own.
        let sent = unsafe { libc::kill(self.child.id() as libc::pid_t, signal) };
        assert_eq!(sent, 0);
    }

    fn ended(&mut self) -> Option<ExitStatus> {
        within(15, || self.child.try_wait().unwrap())
    }

    fn program_runs(&self) -> bool {
        // SAFETY: signal 0 only asks whether the process is there.
        unsafe { libc::kill(self.program, 0) == 0 }
    }
}

impl Drop for Hop {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if self.program_runs() {
            // SAFETY: the test started this process.
            unsafe { libc::kill(self.program, libc::SIGKILL) };
        }
    }
}

fn within<T>(seconds: u64, mut found: impl FnMut() -> Option<T>) -> Option<T> {
    let until = Instant::now() + Duration::from_secs(seconds);
    while Instant::now() < until {
        if let Some(found) = found() {
            return Some(found);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    None
}

#[test]
fn it_starts_the_program_it_is_given_and_ends_as_that_ended() {
    let launcher = Launcher::new();
    let ran = launcher
        .command(&[
            "/bin/sh",
            "-c",
            "echo \"$0 $1\"; echo no >&2; exit 7",
            "a b",
            "--url",
        ])
        .output()
        .unwrap();
    assert_eq!(ran.status.code(), Some(7));
    assert_eq!(String::from_utf8_lossy(&ran.stdout), "a b --url\n");
    assert_eq!(String::from_utf8_lossy(&ran.stderr), "no\n");
    let ended = |script: &str| {
        let mut command = launcher.command(&["/bin/sh", "-c", script]);
        command.stdin(Stdio::null()).status().unwrap().code()
    };
    assert_eq!(ended("exit 0"), Some(0));
    assert_eq!(ended("kill -KILL $$"), Some(137), "a signal is a failure");
}

#[test]
fn it_passes_a_stop_on_and_ends_only_after_the_program() {
    let launcher = Launcher::new();
    for (name, signal) in [
        ("TERM", libc::SIGTERM),
        ("INT", libc::SIGINT),
        ("HUP", libc::SIGHUP),
    ] {
        let mut hop = launcher.started(&format!("trap 'sleep 0.3; exit 3' {name}"), &[]);
        hop.signal(signal);
        let status = hop.ended().expect("the launcher outlived the stop");
        assert_eq!(status.code(), Some(3), "{name}");
        assert!(!hop.program_runs(), "{name}");
    }
}

#[test]
fn it_kills_a_program_that_outlives_a_stop() {
    let launcher = Launcher::new();
    let grace = [("MARFA_TEST_LAUNCHER_GRACE_MS", "1000")];
    let mut hop = launcher.started("trap '' TERM", &grace);
    hop.signal(libc::SIGTERM);
    let status = hop.ended().expect("the launcher waited for ever");
    assert_eq!(status.code(), Some(137));
    assert!(!hop.program_runs());
}

#[test]
fn it_says_which_program_it_cannot_start() {
    let launcher = Launcher::new();
    let ran = launcher
        .command(&["/gone/bin/marfa", "server"])
        .output()
        .unwrap();
    assert_eq!(ran.status.code(), Some(127));
    let said = String::from_utf8_lossy(&ran.stderr);
    assert!(said.contains("/gone/bin/marfa"), "{said}");
}

#[test]
fn a_marfa_anywhere_else_starts_no_program_and_the_launcher_is_still_marfa() {
    let launcher = Launcher::new();
    let version = launcher.command(&["--version"]).output().unwrap();
    assert!(version.status.success());
    let elsewhere: &Path = &launcher.home.path().join("marfa");
    std::fs::copy(&launcher.path, elsewhere).unwrap();
    let ran = quiet::quiet(Command::new(elsewhere))
        .args(["/bin/sh", "-c", "exit 7"])
        .output()
        .unwrap();
    assert_eq!(ran.status.code(), Some(2));
}
