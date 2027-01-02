//! `MARFA_AUTOSTART_ROOT` stands in for the home directory, with the `launchctl` to run in its `bin`, as for `folders autostart`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use marfa_rules::environment::SERVICE;
use marfa_rules::folder_access::SERVER_JOBS;

use crate::autostart::{ROOT_ENV, text, xml};
use crate::error::CliError;
use crate::launcher;
use crate::server::process::{self, Server};
use crate::test_hooks;

/// launchd starts an agent with almost no `PATH`, and Docker is in none of it.
const PATH: &str = "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin";

pub const ENGINE_WAIT: u64 = 600;

pub const EXIT_TIME_OUT: u64 = 25;

pub const UNLOAD_WAIT: Duration = Duration::from_secs(30);

// At `ExitTimeOut` launchd kills only the launcher; what it started gets a SIGTERM and no SIGKILL (macOS 27.0).
const _: () = assert!(crate::server::run::STOP_GRACE.as_secs() < launcher::GRACE.as_secs());
const _: () = assert!(launcher::GRACE.as_secs() < EXIT_TIME_OUT);
const _: () = assert!(EXIT_TIME_OUT < UNLOAD_WAIT.as_secs());

/// An agent that an earlier release wrote names no `ExitTimeOut`, and launchd's own is shorter than a server's stop.
const SERVER_END_WAIT: Duration = Duration::from_secs(15);

const POLL: Duration = Duration::from_millis(100);

pub fn label(name: &str) -> String {
    format!("{SERVER_JOBS}{name}")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Job {
    /// Started by the launcher at this path.
    Server {
        launcher: PathBuf,
    },
    Container,
}

pub struct Agent {
    pub name: String,
    pub job: Job,
    pub binary: PathBuf,
    pub dir: PathBuf,
    pub stdout: PathBuf,
    /// Loaded at every login, which is where launchd reads agents from; an
    /// agent that is not is read from the install's folder and loaded now.
    pub at_login: bool,
}

impl Agent {
    pub fn for_docker(name: &str, dir: &Path) -> Result<Agent, CliError> {
        Ok(Agent {
            name: name.to_string(),
            job: Job::Container,
            binary: crate::server::native::stable_binary_of_this()?,
            dir: dir.to_path_buf(),
            stdout: agent_log(name)?,
            at_login: true,
        })
    }

    pub fn plist(&self) -> Result<String, CliError> {
        let wait = ENGINE_WAIT.to_string();
        let binary = text(&self.binary)?;
        let mut arguments = match &self.job {
            Job::Server { launcher } => vec![text(launcher)?, binary, "server", "run"],
            Job::Container => vec![binary, "server", "start", "--wait", &wait],
        };
        arguments.extend(["--dir", text(&self.dir)?]);
        let arguments = arguments
            .iter()
            .map(|argument| format!("\t\t<string>{}</string>\n", xml(argument)))
            .collect::<String>();
        let log = xml(text(&self.stdout)?);
        let restart = match self.job {
            Job::Server { .. } => 10,
            Job::Container => 30,
        };
        let exit = match self.job {
            Job::Server { .. } => {
                format!("\t<key>ExitTimeOut</key>\n\t<integer>{EXIT_TIME_OUT}</integer>\n")
            }
            Job::Container => String::new(),
        };
        Ok(format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">
<plist version=\"1.0\">
<dict>
\t<key>Label</key>
\t<string>{label}</string>
\t<key>ProgramArguments</key>
\t<array>
{arguments}\t</array>
\t<key>EnvironmentVariables</key>
\t<dict>
\t\t<key>PATH</key>
\t\t<string>{PATH}</string>
\t\t<key>{SERVICE}</key>
\t\t<string>launchd</string>
\t</dict>
\t<key>RunAtLoad</key>
\t<true/>
\t<key>KeepAlive</key>
\t<dict>
\t\t<key>SuccessfulExit</key>
\t\t<false/>
\t</dict>
\t<key>ThrottleInterval</key>
\t<integer>{restart}</integer>
{exit}\t<key>StandardOutPath</key>
\t<string>{log}</string>
\t<key>StandardErrorPath</key>
\t<string>{log}</string>
</dict>
</plist>
",
            label = label(&self.name)
        ))
    }
}

fn stand_in() -> Option<PathBuf> {
    std::env::var_os(ROOT_ENV)
        .filter(|root| !root.is_empty())
        .map(PathBuf::from)
}

pub fn home() -> Result<PathBuf, CliError> {
    match stand_in() {
        Some(root) => Ok(root),
        None => std::env::var_os("HOME")
            .filter(|home| !home.is_empty())
            .map(PathBuf::from)
            .ok_or_else(|| CliError::Usage("HOME is not set".into())),
    }
}

pub fn supported() -> bool {
    cfg!(target_os = "macos") || stand_in().is_some()
}

pub fn logs() -> Result<PathBuf, CliError> {
    Ok(home()?.join("Library/Logs/Marfa"))
}

pub fn server_log(name: &str) -> Result<PathBuf, CliError> {
    Ok(logs()?.join(format!("{name}.log")))
}

pub fn agent_log(name: &str) -> Result<PathBuf, CliError> {
    Ok(logs()?.join(format!("{name}.launchd.log")))
}

pub fn remove_logs(name: &str) {
    let Ok(server) = server_log(name) else {
        return;
    };
    let mut older = server.clone().into_os_string();
    older.push(".1");
    for path in [Some(server), Some(older.into()), agent_log(name).ok()]
        .into_iter()
        .flatten()
    {
        let _ = std::fs::remove_file(path);
    }
}

fn at_login_file(name: &str) -> Result<PathBuf, CliError> {
    Ok(home()?
        .join("Library/LaunchAgents")
        .join(format!("{}.plist", label(name))))
}

fn in_folder_file(name: &str, dir: &Path) -> PathBuf {
    dir.join(format!("{}.plist", label(name)))
}

fn file(agent: &Agent) -> Result<PathBuf, CliError> {
    if agent.at_login {
        at_login_file(&agent.name)
    } else {
        Ok(in_folder_file(&agent.name, &agent.dir))
    }
}

fn launchctl(arguments: &[&str]) -> Command {
    let mut command = match stand_in() {
        Some(root) => Command::new(root.join("bin/launchctl")),
        None => Command::new("/bin/launchctl"),
    };
    command.args(arguments);
    command
}

fn domain() -> String {
    // SAFETY: `getuid` cannot fail.
    format!("gui/{}", unsafe { libc::getuid() })
}

fn target(name: &str) -> String {
    format!("{}/{}", domain(), label(name))
}

/// What launchd says of the agent `label`, or of every agent of this account.
pub fn printed(label: Option<&str>) -> Option<String> {
    let asked = match label {
        Some(label) => format!("{}/{label}", domain()),
        None => domain(),
    };
    let out = run(&["print", &asked]).ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn run(arguments: &[&str]) -> Result<std::process::Output, CliError> {
    launchctl(arguments)
        .output()
        .map_err(|error| CliError::Install(format!("cannot run launchctl: {error}")))
}

fn said(output: &std::process::Output) -> String {
    let text = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if text.is_empty() {
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    } else {
        text
    }
}

pub fn loaded(name: &str) -> bool {
    printed(Some(&label(name))).is_some()
}

pub fn running(name: &str) -> bool {
    printed(Some(&label(name))).is_some_and(|said| {
        said.lines()
            .find_map(|line| line.trim().strip_prefix("state = "))
            == Some("running")
    })
}

pub fn process_id(name: &str) -> Option<u32> {
    printed(Some(&label(name)))?
        .lines()
        .find_map(|line| line.trim().strip_prefix("pid = "))
        .and_then(|pid| pid.trim().parse().ok())
}

pub fn installed(name: &str, dir: &Path) -> Option<PathBuf> {
    [at_login_file(name).ok()?, in_folder_file(name, dir)]
        .into_iter()
        .find(|path| path.exists())
}

/// The file of the agent that has this name now. An agent that does not start at login is in the folder of its install, which only launchd can name.
pub fn standing(name: &str, dir: &Path) -> Option<PathBuf> {
    let at_login = at_login_file(name).ok().filter(|path| path.exists());
    at_login
        .or_else(|| {
            printed(Some(&label(name)))?
                .lines()
                .find_map(|line| line.trim().strip_prefix("path = "))
                .map(PathBuf::from)
                .filter(|path| path.exists())
        })
        .or_else(|| installed(name, dir))
}

// Ignored, not blocked or caught: a `launchctl` started meanwhile inherits an
// ignored signal, and Ctrl-C reaches its whole process group.
struct Held {
    before: Vec<(libc::c_int, libc::sigaction)>,
}

impl Held {
    fn signals() -> Held {
        let mut before = Vec::new();
        for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            // SAFETY: both actions are initialized, and `SIG_IGN` runs no code.
            unsafe {
                let mut old: libc::sigaction = std::mem::zeroed();
                let mut ignore: libc::sigaction = std::mem::zeroed();
                ignore.sa_sigaction = libc::SIG_IGN;
                libc::sigemptyset(&mut ignore.sa_mask);
                if libc::sigaction(signal, &ignore, &mut old) == 0 {
                    before.push((signal, old));
                }
            }
        }
        Held { before }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        for (signal, old) in &self.before {
            // SAFETY: `old` is the action `sigaction` handed back.
            unsafe { libc::sigaction(*signal, old, std::ptr::null_mut()) };
        }
    }
}

fn bootout(name: &str, dir: &Path, trace: bool) -> Result<bool, CliError> {
    let server = process::server_of(dir);
    let was_loaded = loaded(name);
    if was_loaded {
        unload(name, trace)?;
    }
    await_end(server, dir)?;
    Ok(was_loaded || server.is_some())
}

pub fn end_server(dir: &Path) -> Result<(), CliError> {
    await_end(process::server_of(dir), dir)
}

fn await_end(server: Option<Server>, dir: &Path) -> Result<(), CliError> {
    let wait = test_hooks::server_end_wait(SERVER_END_WAIT);
    let began = Instant::now();
    let mut asked = None;
    while let Some(left) = server
        .filter(Server::runs)
        .or_else(|| process::server_of(dir))
    {
        if began.elapsed() >= wait {
            return Err(CliError::Install(format!(
                "the server in {} is still running as process {id}, though its service is stopped and does not start it again. End it with `kill -KILL {id}`, then run this command again",
                dir.display(),
                id = left.id
            )));
        }
        if asked != Some(left) {
            left.ask_to_end(dir);
            asked = Some(left);
        }
        std::thread::sleep(POLL);
    }
    Ok(())
}

fn unload(name: &str, trace: bool) -> Result<(), CliError> {
    if trace {
        crate::errln!("  $ launchctl bootout {}", target(name));
    }
    let ran = run(&["bootout", &target(name)])?;
    if !ran.status.success() && loaded(name) {
        return Err(CliError::Install(format!(
            "`launchctl bootout {}` failed: {}",
            target(name),
            said(&ran)
        )));
    }
    // A load straight after an unload can find the old agent still there.
    let started = Instant::now();
    while loaded(name) {
        if started.elapsed() > UNLOAD_WAIT {
            return Err(CliError::Install(format!(
                "launchd still holds {} after it was unloaded",
                label(name)
            )));
        }
        std::thread::sleep(POLL);
    }
    Ok(())
}

fn bootstrap(path: &Path, name: &str, trace: bool) -> Result<(), CliError> {
    let path_text = text(path)?;
    if trace {
        crate::errln!("  $ launchctl bootstrap {} {path_text}", domain());
    }
    let ran = run(&["bootstrap", &domain(), path_text])?;
    if ran.status.success() {
        return Ok(());
    }
    Err(CliError::Install(format!(
        "launchd refused to load {}: {}. Load it yourself with `launchctl bootstrap {} {path_text}`",
        label(name),
        said(&ran),
        domain()
    )))
}

pub fn on(agent: &Agent, trace: bool) -> Result<bool, CliError> {
    let path = file(agent)?;
    let plist = agent.plist()?;
    let ready = match &agent.job {
        Job::Server { launcher } => Some(launcher::ready(launcher, &label(&agent.name))?),
        Job::Container => None,
    };
    let replaced = ready.as_ref().is_some_and(|ready| ready.replaced);
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    if let Some(folder) = agent.stdout.parent() {
        std::fs::create_dir_all(folder)?;
    }
    // The other place the agent could be read from is the old choice.
    let other = if agent.at_login {
        in_folder_file(&agent.name, &agent.dir)
    } else {
        at_login_file(&agent.name)?
    };
    let moved = other.exists();
    let changed = crate::server::files::write_if_changed(
        &path,
        &plist,
        crate::server::files::Perms::READABLE,
    )?;
    let was_loaded = loaded(&agent.name);
    if was_loaded && !changed && !moved && !replaced {
        return Ok(false);
    }
    let _held = Held::signals();
    bootout(&agent.name, &agent.dir, trace)?;
    match std::fs::remove_file(&other) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    bootstrap(&path, &agent.name, trace)?;
    Ok(true)
}

pub fn start(name: &str, dir: &Path, trace: bool) -> Result<(), CliError> {
    // Looked for before the agent, which starts one of its own.
    let server = process::server_of(dir);
    if running(name) {
        return Ok(());
    }
    if server.is_some() || !loaded(name) {
        return restart(name, dir, trace);
    }
    if trace {
        crate::errln!("  $ launchctl kickstart {}", target(name));
    }
    let ran = run(&["kickstart", &target(name)])?;
    if ran.status.success() {
        return Ok(());
    }
    Err(CliError::Install(format!(
        "`launchctl kickstart {}` failed: {}",
        target(name),
        said(&ran)
    )))
}

pub fn at_login(name: &str) -> bool {
    at_login_file(name).is_ok_and(|path| path.exists())
}

pub fn restart(name: &str, dir: &Path, trace: bool) -> Result<(), CliError> {
    let Some(path) = installed(name, dir) else {
        return Err(CliError::Usage(format!(
            "{} has no launchd agent: `marfa server install` writes it",
            dir.display()
        )));
    };
    let _held = Held::signals();
    bootout(name, dir, trace)?;
    bootstrap(&path, name, trace)
}

/// Ends the running process of an agent and starts it again.
pub fn kickstart(label: &str) -> Result<(), CliError> {
    let target = format!("{}/{label}", domain());
    let ran = run(&["kickstart", "-k", &target])?;
    if ran.status.success() {
        return Ok(());
    }
    Err(CliError::Install(format!(
        "`launchctl kickstart -k {target}` failed: {}",
        said(&ran)
    )))
}

/// Stops the agent's process and unloads it. An agent that starts at login
/// starts again then.
pub fn stop(name: &str, dir: &Path, trace: bool) -> Result<bool, CliError> {
    bootout(name, dir, trace)
}

pub fn off(name: &str, dir: &Path, trace: bool) -> Result<bool, CliError> {
    let was_running = bootout(name, dir, trace)?;
    let mut removed = false;
    for path in [at_login_file(name)?, in_folder_file(name, dir)] {
        match std::fs::remove_file(&path) {
            Ok(()) => removed = true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    launcher::remove_unless_used();
    Ok(removed || was_running)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn started() -> Job {
        Job::Server {
            launcher: "/Users/x/Library/Application Support/Marfa/marfa".into(),
        }
    }

    fn agent(job: Job) -> Agent {
        Agent {
            name: "marfa".into(),
            job,
            binary: "/opt/homebrew/bin/marfa".into(),
            dir: "/Users/x/Services/apis/marfa".into(),
            stdout: "/Users/x/Library/Logs/Marfa/marfa.launchd.log".into(),
            at_login: true,
        }
    }

    #[test]
    fn the_server_agent_runs_the_server_and_restarts_only_a_failure() {
        let plist = agent(started()).plist().unwrap();
        for part in [
            "<string>so.marfa.server.marfa</string>",
            "<string>/Users/x/Library/Application Support/Marfa/marfa</string>\n\t\t<string>/opt/homebrew/bin/marfa</string>\n\t\t<string>server</string>\n\t\t<string>run</string>\n\t\t<string>--dir</string>\n\t\t<string>/Users/x/Services/apis/marfa</string>",
            "<key>RunAtLoad</key>\n\t<true/>",
            "<key>SuccessfulExit</key>\n\t\t<false/>",
            "<key>MARFA_SERVICE</key>\n\t\t<string>launchd</string>",
            "<string>/Users/x/Library/Logs/Marfa/marfa.launchd.log</string>",
            "/usr/local/bin",
            "<key>ExitTimeOut</key>\n\t<integer>25</integer>",
        ] {
            assert!(plist.contains(part), "{part}\n{plist}");
        }
    }

    #[test]
    fn the_container_agent_brings_the_engine_up_first() {
        let plist = agent(Job::Container).plist().unwrap();
        assert!(
            plist.contains(
                "<string>start</string>\n\t\t<string>--wait</string>\n\t\t<string>600</string>"
            ),
            "{plist}"
        );
        assert!(!plist.contains("<string>run</string>"));
    }

    #[test]
    fn neither_the_agent_nor_its_path_can_carry_a_secret() {
        for job in [started(), Job::Container] {
            let plist = agent(job).plist().unwrap();
            assert!(!plist.contains("SECRET") && !plist.contains("SALT"));
        }
    }

    #[test]
    fn a_path_with_markup_is_escaped() {
        let mut odd = agent(started());
        odd.dir = "/Users/x/a&b <c>".into();
        let plist = odd.plist().unwrap();
        assert!(plist.contains("/Users/x/a&amp;b &lt;c&gt;"), "{plist}");
    }
}
