//! The connector host program on this computer: setting it up for a Marfa, reading which host it is, having it update itself and the Apple bridge, and removing it.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::fd::OwnedFd;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};

use super::login::{self, LoginArgs};
use super::plugins::{self, HostInstaller};
use crate::credentials::Kept;
use crate::error::CliError;
use crate::held_signals::HeldSignals;
use crate::output::Printer;
use crate::remote::request::Request;
use crate::remote::{CredentialSource, Named, Remote};

const STATUS_LIMIT: Duration = Duration::from_secs(30);
const SCRIPT_LIMIT: Duration = Duration::from_secs(15 * 60);
// The program itself waits up to 75 seconds for a running host to stop.
const UNINSTALL_LIMIT: Duration = Duration::from_secs(3 * 60);
// Each downloads a release first. The bridge's own install can then take 4 minutes (withmarfa/plugins 0.0.72, `host/README.md`).
const UPDATE_LIMIT: Duration = Duration::from_secs(15 * 60);
const STOP_GRACE: Duration = Duration::from_secs(5);
// What the script exits with over a linked host, from withmarfa/plugins 0.0.71.
const LINKED_EXIT: i32 = 73;
const REPORT_LIMIT: Duration = Duration::from_secs(60);
const REPORT_STEP: Duration = Duration::from_secs(1);

pub struct SetUp<'a> {
    pub name: Option<&'a str>,
    /// Replaces a link the program already holds.
    pub replace: bool,
    /// Without it, the person runs the host under a supervisor of their own.
    pub service: bool,
    /// For a command with words of its own, which changed things before and takes no `--replace`: leaves out the installer's progress, that nothing was changed, and how to run this command again.
    pub quiet: bool,
}

impl SetUp<'_> {
    fn replacing(&self, remote: &Remote) -> String {
        if self.quiet {
            format!("run marfa{} hosts install --replace", server_flags(remote))
        } else {
            "run this command again with --replace".into()
        }
    }

    fn unchanged(&self) -> &'static str {
        if self.quiet {
            ""
        } else {
            " Nothing was changed."
        }
    }
}

/// What keeps this computer from becoming a host.
pub enum Obstacle {
    /// Its program holds a link, and why that link is no use here.
    Linked(String),
    Platform,
    Curl,
    NoService,
}

const NO_SERVICE: (&str, &str) = if cfg!(target_os = "macos") {
    (
        "the connector host's service runs only for an account that is logged in on this Mac's screen, and this one is not",
        "Log in to this Mac",
    )
} else {
    (
        "the connector host's service needs a systemd user manager, and `systemctl --user` does not work for this account, as in a container",
        "Use an account where it does",
    )
};
const REPLACING: &str = "deletes every connector's key and code on this computer";

impl Obstacle {
    pub fn why(&self) -> String {
        use std::env::consts::{ARCH, OS};
        match self {
            Obstacle::Linked(why) => why.clone(),
            Obstacle::Platform => format!("the connector host has no build for {OS} on {ARCH}"),
            Obstacle::Curl => {
                "the connector host's installer needs curl, which is not installed".into()
            }
            Obstacle::NoService => NO_SERVICE.0.into(),
        }
    }

    /// What gets past it, and the `marfa` command for that.
    pub fn way_past(&self) -> (String, &'static str) {
        match self {
            Obstacle::Linked(_) => (
                format!("This sets up a new host in its place, and {REPLACING}"),
                "hosts install --replace",
            ),
            Obstacle::Platform => (
                "This makes the link for one on another computer".into(),
                "hosts add 'My computer'",
            ),
            Obstacle::Curl => ("Once it is, this sets up the host".into(), "hosts install"),
            Obstacle::NoService => (
                format!(
                    "{} first, or set it up without a service and keep `marfa-connector-host run` running yourself",
                    NO_SERVICE.1
                ),
                "hosts install --no-service",
            ),
        }
    }

    fn refusal(&self) -> CliError {
        let why = self.why();
        CliError::ConnectorHost(match self {
            Obstacle::Linked(_) => format!(
                "{why}. Nothing was changed.\nTo set up a new host in its place, run this command again with --replace. That {REPLACING}."
            ),
            Obstacle::NoService => format!(
                "this computer can't be a connector host, because {why}. {} and run this command again, or add --no-service and run `marfa-connector-host run` under a supervisor of your own. Nothing was changed.",
                NO_SERVICE.1
            ),
            Obstacle::Platform | Obstacle::Curl => format!(
                "this computer can't be a connector host, because {why}. Nothing was changed."
            ),
        })
    }
}

pub enum NotSetUp {
    Obstacle(Obstacle),
    Failed(Box<CliError>),
}

impl From<CliError> for NotSetUp {
    fn from(error: CliError) -> NotSetUp {
        NotSetUp::Failed(Box::new(error))
    }
}

impl NotSetUp {
    pub fn into_error(self) -> CliError {
        match self {
            NotSetUp::Obstacle(obstacle) => obstacle.refusal(),
            NotSetUp::Failed(error) => *error,
        }
    }
}

/// How a command may ask the owner to confirm it's them.
pub struct Owner<'a> {
    pub named: &'a Named,
    pub json: bool,
    pub resume: &'a dyn Fn(&str),
}

impl Owner<'_> {
    // `None` where this command cannot ask: with `--json`, with a key, or where no browser can open.
    fn confirm(&self, remote: &Remote) -> Result<Option<Remote>, CliError> {
        let Some(Kept::Token { scope, .. }) = remote.kept() else {
            return Ok(None);
        };
        if self.json || !browser_opens() {
            return Ok(None);
        }
        crate::errln!("Making a connector host needs you to confirm it's you, in the browser.");
        let args = LoginArgs {
            scope,
            no_browser: false,
            print_token: false,
            client_id: None,
            name: None,
            fresh_sign_in: true,
        };
        login::run(args, self.named, &Printer { json: false }, self.resume)?;
        Remote::resolve(self.named).map(Some)
    }
}

#[derive(Debug, Deserialize)]
struct Status {
    linked: bool,
    id: Option<String>,
    name: Option<String>,
    origin: Option<String>,
    running: bool,
    files: PathBuf,
    service: Option<Service>,
    // `None` from a program that knows no bridge, and `Some(None)` where this Mac has none.
    #[serde(default, deserialize_with = "told")]
    bridge: Option<Option<HeldBridge>>,
}

#[derive(Debug, Deserialize)]
struct Service {
    file: Option<PathBuf>,
    label: Option<String>,
}

/// The Apple bridge on this Mac, as the connector host's program reports it.
#[derive(Debug, Deserialize)]
pub struct HeldBridge {
    pub path: PathBuf,
    /// `None` for a bridge too old to say how it stands.
    pub service: Option<String>,
}

fn told<'de, D: Deserializer<'de>>(told: D) -> Result<Option<Option<HeldBridge>>, D::Error> {
    Option::deserialize(told).map(Some)
}

/// The host this computer's program is linked as.
pub struct Linked {
    pub id: String,
    name: String,
    origin: String,
    running: bool,
    files: PathBuf,
    service: Option<Service>,
}

enum Standing {
    Here(Value),
    Forgotten,
    Elsewhere,
}

impl Linked {
    fn standing(&self, remote: &Remote) -> Result<Standing, CliError> {
        match read_host(remote, &self.id) {
            Ok(host) => Ok(Standing::Here(host)),
            Err(error) if is_absent(&error) => {
                // The link names the sign-in address, which need not be the address this command uses.
                let same = self.origin == remote.origin()
                    || Some(&self.origin) == sign_in_origin(remote)?.as_ref();
                Ok(if same {
                    Standing::Forgotten
                } else {
                    Standing::Elsewhere
                })
            }
            Err(error) => Err(error),
        }
    }

    // The host as Marfa holds it, where the link works for this Marfa.
    fn usable(&self, remote: &Remote) -> Result<Value, NotSetUp> {
        let useless = match self.standing(remote)? {
            Standing::Here(host) => match self.doubt(remote, &host) {
                Some(doubt) => doubt,
                None => return Ok(host),
            },
            Standing::Forgotten => self.but("that Marfa no longer has that host"),
            Standing::Elsewhere => self.but("that is another Marfa"),
        };
        Err(NotSetUp::Obstacle(Obstacle::Linked(useless)))
    }

    /// Why this computer may not have `host`, which `remote` holds under the linked ID, or `None` once Marfa has taken the host's key kept here. A host that moved leaves its ID behind with a key that ended.
    pub fn doubt(&self, remote: &Remote, host: &Value) -> Option<String> {
        let why = match self.own_host(remote) {
            Ok(own) if own["id"] == self.id.as_str() => return None,
            Err(CliError::Refused {
                status: 401, code, ..
            }) if code == "unauthorized" => {
                let now = if host["linked"] == true {
                    "the host moved to another computer"
                } else {
                    "no computer has the host"
                };
                format!("that link has ended: {now}")
            }
            Ok(_) => "whether that link still works isn't known: its key is another host's".into(),
            Err(error) => {
                let error = error.to_string();
                format!(
                    "whether that link still works isn't known: {}",
                    error.trim_end_matches('.')
                )
            }
        };
        Some(self.but(&why))
    }

    // The key goes only to the address it was made for, and its refusal there counts only from the Marfa that holds the host.
    fn own_host(&self, remote: &Remote) -> Result<Value, CliError> {
        let file = self.files.join("host.key");
        let key = std::fs::read_to_string(&file).unwrap_or_default();
        let key = key.trim();
        if key.is_empty() {
            return Err(CliError::ConnectorHost(format!(
                "{} holds no key that can be read",
                file.display()
            )));
        }
        let at_link = Remote::keyed(&self.origin, key)?;
        if at_link.root()?["instance_id"] != remote.root()?["instance_id"] {
            return Err(CliError::ConnectorHost(format!(
                "another Marfa answers at {}",
                self.origin
            )));
        }
        at_link.json(&Request::get(&["connector-hosts", "self"]))
    }

    // `status --json` reports a `--no-service` install as it does a service that was lost (connector host 0.0.71), and only this file tells them apart.
    fn own_supervisor(&self) -> bool {
        std::fs::read_to_string(self.files.join("service.json"))
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            .is_some_and(|record| record["service"] == "none")
    }

    fn stopped(&self, host: &Value) -> CliError {
        let start = match &self.service {
            Some(Service {
                file: Some(file),
                label: Some(label),
            }) if cfg!(target_os = "macos") => format!(
                // The first starts a job launchd holds, the second loads one it doesn't.
                "launchctl kickstart gui/$(id -u)/{label} || launchctl bootstrap gui/$(id -u) {}",
                crate::hint::shell_word(&file.to_string_lossy())
            ),
            Some(Service {
                file: Some(_),
                label: Some(label),
            }) => format!("systemctl --user start {label}"),
            _ => "marfa-connector-host run".into(),
        };
        CliError::ConnectorHostStopped(format!(
            "this computer already has the host \"{}\" ({}) for this Marfa, but its program isn't running.\nTo see its log, run: marfa-connector-host logs\nTo start it, run: {start}",
            host["name"].as_str().unwrap_or_default(),
            self.id
        ))
    }

    fn but(&self, why: &str) -> String {
        format!(
            "this computer's connector host is linked as \"{}\" to {}, but {why}",
            self.name, self.origin
        )
    }
}

pub fn read_host(remote: &Remote, id: &str) -> Result<Value, CliError> {
    remote.json(&Request::get(&["connector-hosts", id]))
}

fn delete_host(remote: &Remote, id: &str) -> Result<(), CliError> {
    match remote.json(&Request::delete(&["connector-hosts", id])) {
        Ok(_) => Ok(()),
        Err(error) if is_absent(&error) => Ok(()),
        Err(error) => Err(error),
    }
}

fn is_absent(error: &CliError) -> bool {
    matches!(error, CliError::Refused { status: 404, code, .. } if code == "connector_host_not_found")
}

// The private socket serves no discovery document, and a key need not reach the settings.
fn sign_in_origin(remote: &Remote) -> Result<Option<String>, CliError> {
    let text = |value: &Value| value.as_str().map(str::to_string);
    if !remote.is_local() {
        let discovery =
            remote.json(&Request::get(&[".well-known", "oauth-authorization-server"]).public())?;
        return Ok(text(&discovery["issuer"]));
    }
    let listing = remote.json(&Request::get(&["config", "settings"]))?;
    let settings = listing["data"].as_array();
    let address = settings.and_then(|all| all.iter().find(|one| one["key"] == "sign_in_address"));
    Ok(address.and_then(|address| text(&address["value"])))
}

fn program() -> Option<PathBuf> {
    // A unit test must never reach the host of the person who runs it.
    if cfg!(test) {
        return None;
    }
    let home = std::env::var_os("HOME").filter(|home| !home.is_empty())?;
    let program = Path::new(&home).join(".local/bin/marfa-connector-host");
    program.exists().then_some(program)
}

fn status() -> Result<Option<Status>, CliError> {
    let Some(program) = program() else {
        return Ok(None);
    };
    let mut command = Command::new(&program);
    command.args(["status", "--json"]);
    let unread = |why: String| {
        CliError::ConnectorHost(format!(
            "{} could not say which host this computer has: {why}",
            program.display()
        ))
    };
    let ran = run(command, STATUS_LIMIT)?;
    if !ran.succeeded() {
        return Err(unread(ran.reason(STATUS_LIMIT)));
    }
    serde_json::from_str(&ran.out)
        .map(Some)
        .map_err(|error| unread(error.to_string()))
}

/// `None` where no program is installed, or the one installed holds no link.
pub fn linked() -> Result<Option<Linked>, CliError> {
    match status()? {
        Some(Status {
            linked: true,
            id: Some(id),
            name,
            origin: Some(origin),
            running,
            files,
            service,
            ..
        }) => Ok(Some(Linked {
            id,
            name: name.unwrap_or_default(),
            origin,
            running,
            files,
            service,
        })),
        _ => Ok(None),
    }
}

/// The Apple bridge on this Mac, or `None` where there is none. A program too old to know the bridge is updated first, which `updating` announces.
pub fn bridge(updating: impl FnOnce()) -> Result<Option<HeldBridge>, CliError> {
    let told = || Ok::<_, CliError>(status()?.and_then(|status| status.bridge));
    if let Some(bridge) = told()? {
        return Ok(bridge);
    }
    updating();
    let refused = |why: String| {
        CliError::AppleBridge(format!(
            "the connector host on this Mac is too old to install the Apple bridge, and it could not be updated: {why}"
        ))
    };
    drive(&["update"]).map_err(refused)?;
    told()?.ok_or_else(|| refused("the newest release doesn't know the bridge either".into()))
}

/// Has the program install the newest Apple bridge, or update the one here in place. It turns none on.
pub fn install_bridge() -> Result<(), CliError> {
    drive(&["bridge", "install", "--json"]).map_err(|why| {
        CliError::AppleBridge(format!("the Apple bridge could not be installed: {why}"))
    })
}

fn drive(args: &[&str]) -> Result<(), String> {
    let mut command = Command::new(program().ok_or("its program is no longer installed")?);
    command.args(args);
    let ran = run(command, UPDATE_LIMIT).map_err(|error| error.to_string())?;
    if ran.succeeded() {
        Ok(())
    } else {
        Err(ran.reason(UPDATE_LIMIT))
    }
}

/// Makes a host in the Marfa `remote` reaches, and installs, links and starts its program here. Nothing changes before the host is made, and a failure before its program is installed and linked removes the host again.
pub fn set_up(wanted: &SetUp, remote: Remote, owner: &Owner) -> Result<Value, NotSetUp> {
    let refused = |why: String| CliError::ConnectorHost(format!("{why}.{}", wanted.unchanged()));
    let mut lock = fd_lock::RwLock::new(marks_file().map_err(refused)?);
    let mut marks = lock.try_write().map_err(|_| {
        refused("another `marfa` is setting up the connector host on this computer".into())
    })?;
    let linked = linked();
    let mut replaced = Value::Null;
    if wanted.replace {
        if let Ok(Some(linked)) = &linked {
            match read_host(&remote, &linked.id) {
                Ok(host) => {
                    if linked.doubt(&remote, &host).is_none() {
                        replaced = json!({ "id": host["id"], "name": host["name"] });
                    }
                }
                Err(error) if is_absent(&error) => {}
                Err(error) => return Err(error.into()),
            }
        }
    } else if let Some(linked) = &linked? {
        let host = linked.usable(&remote)?;
        mark(&mut marks, |ids| ids.retain(|id| *id != linked.id)).map_err(CliError::from)?;
        if !linked.running && !linked.own_supervisor() {
            return Err(linked.stopped(&host).into());
        }
        return Ok(json!({
            "outcome": "unchanged",
            "host": host,
            "release": null,
            "running": linked.running,
            "replaced": null,
        }));
    }
    let name = match wanted.name {
        Some(name) => name.to_string(),
        None => crate::auth::machine_name().ok_or_else(|| {
            CliError::Usage("this computer has no name to give the host: name it, as in `marfa hosts install \"Studio Mac\"`".into())
        })?,
    };
    if let Some(obstacle) = cannot_run(wanted.service) {
        return Err(NotSetUp::Obstacle(obstacle));
    }
    let installer = plugins::host_installer(wanted.quiet)?;
    let (remote, made, signals) = make(remote, &name, wanted, owner, &mut marks)?;
    let host = &made["host"];
    let id = host["id"].as_str().unwrap_or_default();
    let installed = clear_interrupted(&remote, id, &mut marks)
        .map_err(NotInstalled::from)
        .and_then(|()| install(&installer, &made, wanted));
    let done = match installed {
        Ok(()) => mark(&mut marks, |ids| ids.retain(|held| held != id))
            .map_err(|error| format!("its set-up record could not be cleared: {error}"))
            .and_then(|()| settled(&remote, id, wanted.service, &signals))
            .map_err(|unknown| kept(host, &unknown, wanted.service)),
        // Any other way, `undo` says that the host is still in Marfa.
        Err(NotInstalled::Linked) if wanted.quiet && removed(&remote, id, &mut marks).is_ok() => {
            return Err(NotSetUp::Obstacle(Obstacle::Linked(
                NotInstalled::Linked.to_string(),
            )));
        }
        Err(why) => {
            let mut why_not = why.to_string();
            if matches!(why, NotInstalled::Linked) {
                why_not.push_str(&format!(
                    ". To replace it, {}, which {REPLACING}.",
                    wanted.replacing(&remote)
                ));
            }
            Err(undo(&remote, host, &why_not, wanted, &mut marks))
        }
    };
    if let Err(failed) = &done
        && signals.arrived()
    {
        // Letting go of the signals ends this process with the one that came.
        crate::errln!("marfa: {failed}");
    }
    drop(signals);
    Ok(json!({
        "outcome": "installed",
        "host": done?,
        "release": installer.version,
        "running": wanted.service,
        "replaced": replaced,
    }))
}

fn kept(host: &Value, unknown: &str, service: bool) -> CliError {
    let start = if service {
        ""
    } else {
        "\nTo start it, run: marfa-connector-host run"
    };
    CliError::ConnectorHost(format!(
        "this computer is linked as the host \"{}\" ({}) and its program is installed, but {}. Both were kept.{start}\nTo see the host's log, run: marfa-connector-host logs",
        host["name"].as_str().unwrap_or_default(),
        host["id"].as_str().unwrap_or_default(),
        unknown.trim_end_matches('.')
    ))
}

/// What would keep `set_up` from making this computer a host for `remote`, as far as can be told before it starts.
pub fn obstacle(remote: &Remote) -> Result<Option<Obstacle>, CliError> {
    let Some(linked) = linked()? else {
        return Ok(cannot_run(true));
    };
    match linked.usable(remote) {
        Ok(_) => Ok(None),
        Err(NotSetUp::Obstacle(obstacle)) => Ok(Some(obstacle)),
        Err(NotSetUp::Failed(error)) => Err(*error),
    }
}

fn cannot_run(service: bool) -> Option<Obstacle> {
    use std::env::consts::{ARCH, OS};
    if !matches!(OS, "macos" | "linux") || !matches!(ARCH, "aarch64" | "x86_64") {
        return Some(Obstacle::Platform);
    }
    if !on_path("curl") {
        return Some(Obstacle::Curl);
    }
    if !service {
        return None;
    }
    let manager = if cfg!(target_os = "macos") {
        // SAFETY: `getuid` takes no arguments and cannot fail.
        let uid = unsafe { libc::getuid() };
        let mut manager = Command::new("launchctl");
        manager.args(["print", &format!("gui/{uid}")]);
        manager
    } else {
        let mut manager = Command::new("systemctl");
        manager.args(["--user", "show-environment"]);
        manager
    };
    let answers = run(manager, STATUS_LIMIT).is_ok_and(|ran| ran.succeeded());
    (!answers).then_some(Obstacle::NoService)
}

type Made = (Remote, Value, HeldSignals);

// Signals are held from the request on, so a stop never leaves a host nobody notes.
fn make(
    remote: Remote,
    name: &str,
    wanted: &SetUp,
    owner: &Owner,
    marks: &mut File,
) -> Result<Made, CliError> {
    let ask = |remote: &Remote, marks: &mut File| {
        let signals = HeldSignals::hold();
        let made = remote.json(
            &Request::post(&["connector-hosts"])
                .json(json!({ "name": name }))
                .minting(),
        )?;
        let id = made["host"]["id"].as_str().unwrap_or_default().to_string();
        if let Err(error) = mark(marks, |ids| ids.push(id)) {
            let why = error.to_string();
            return Err(undo(remote, &made["host"], &why, wanted, marks));
        }
        Ok((made, signals))
    };
    let (remote, asked) = match ask(&remote, marks) {
        Err(error) if is_stale(&error) => {
            let confirmed = owner.confirm(&remote).map_err(|error| {
                if wanted.quiet {
                    error
                } else {
                    error.with("Nothing was changed.")
                }
            })?;
            match confirmed {
                Some(confirmed) => {
                    let asked = ask(&confirmed, marks);
                    (confirmed, asked)
                }
                None => (remote, Err(error)),
            }
        }
        asked => (remote, asked),
    };
    match asked {
        Ok((made, signals)) => Ok((remote, made, signals)),
        Err(error) if is_stale(&error) => {
            let steps = owner_steps(&remote);
            Err(error.with(&format!(
                "Nothing was changed. The owner confirms it's them first. On this computer, run:\n{steps}"
            )))
        }
        Err(error) if needs_person(&error) => {
            let steps = owner_steps(&remote);
            Err(error.with(&format!(
                "Nothing was changed. A key can't make a connector host, so the owner does it. In their own terminal on this computer, with MARFA_API_KEY and MARFA_NO_KEYCHAIN unset, they run:\n{steps}"
            )))
        }
        // The request may have reached the server though its answer did not reach here.
        Err(error) if error.exit() == crate::error::Exit::Environment => Err(error.with(&format!(
            "Marfa may have made the host {}: `marfa hosts list` shows it, and `marfa hosts remove` removes it.",
            crate::hint::shell_word(name)
        ))),
        Err(error) => Err(error),
    }
}

pub fn needs_owner(error: &CliError) -> bool {
    is_stale(error) || needs_person(error)
}

pub fn is_stale(error: &CliError) -> bool {
    matches!(unadvised(error), CliError::Refused { status: 401, code, .. } if code == "insufficient_user_authentication")
}

fn needs_person(error: &CliError) -> bool {
    matches!(unadvised(error), CliError::Refused { status: 403, code, .. } if code == "app_sign_in_required")
}

fn unadvised(error: &CliError) -> &CliError {
    match error {
        CliError::Advised { error, .. } => unadvised(error),
        error => error,
    }
}

/// The flags that reach this server from the owner's own terminal, where this command's environment may not hold.
pub fn server_flags(remote: &Remote) -> String {
    let server = crate::hint::server_words(std::env::args_os());
    if server.is_empty() && remote.credential() != Some(CredentialSource::Keychain) {
        format!(" --url {}", crate::hint::shell_word(remote.url()))
    } else {
        server
    }
}

fn owner_steps(remote: &Remote) -> String {
    let args: Vec<_> = std::env::args_os().collect();
    let server = server_flags(remote);
    let again = crate::hint::same_command(&args);
    format!("  marfa{server} login --fresh-sign-in\n  marfa{server} {again}")
}

#[derive(Debug, thiserror::Error)]
enum NotInstalled {
    #[error("this computer already holds a connector host's link")]
    Linked,
    #[error("{0}")]
    Failed(String),
}

impl From<String> for NotInstalled {
    fn from(why: String) -> NotInstalled {
        NotInstalled::Failed(why)
    }
}

// The script takes the link only as an argument.
fn install(installer: &HostInstaller, made: &Value, wanted: &SetUp) -> Result<(), NotInstalled> {
    let link = made["link"]
        .as_str()
        .ok_or_else(|| "the server answered a host with no link".to_string())?;
    let folder = tempfile::Builder::new()
        .prefix("marfa-connector-host-")
        .tempdir()
        .map_err(|error| format!("no folder could be made for its installer: {error}"))?;
    let script = folder.path().join("install.sh");
    std::fs::write(&script, &installer.script)
        .map_err(|error| format!("its installer could not be saved: {error}"))?;
    if !wanted.quiet {
        crate::errln!("installing the connector host {}", installer.version);
    }
    let mut command = Command::new("/bin/sh");
    command
        .arg(&script)
        .arg(link)
        .args((!wanted.service).then_some("--no-service"))
        .args(wanted.replace.then_some("--replace"))
        .env("MARFA_CONNECTOR_HOST_VERSION", &installer.version)
        .env(
            "MARFA_CONNECTOR_HOST_CHECKSUMS_SHA256",
            &installer.checksums_sha256,
        )
        .env_remove("MARFA_API_KEY");
    let ran = run(command, SCRIPT_LIMIT).map_err(|error| error.to_string())?;
    let hidden = |text: &str| {
        let text = text.trim_end().replace(link, "<link>");
        match made["code"].as_str().filter(|code| !code.is_empty()) {
            Some(code) => text.replace(code, "<code>"),
            None => text,
        }
    };
    if !wanted.replace && ran.code() == Some(LINKED_EXIT) {
        return Err(NotInstalled::Linked);
    }
    if !ran.succeeded() {
        return Err(hidden(&ran.reason(SCRIPT_LIMIT)).into());
    }
    // On Linux this names the command that keeps the host running once the person logs out.
    if !wanted.quiet || cfg!(target_os = "linux") {
        crate::errln!("{}", hidden(&ran.out));
    }
    Ok(())
}

// The host as Marfa holds it, once Marfa has heard from it where a service runs it.
fn settled(
    remote: &Remote,
    id: &str,
    service: bool,
    signals: &HeldSignals,
) -> Result<Value, String> {
    let limit = crate::test_hooks::host_report(REPORT_LIMIT);
    let started = Instant::now();
    loop {
        if signals.arrived() {
            return Err("this command was stopped before Marfa said how the host is".into());
        }
        let read = read_host(remote, id);
        match read {
            Ok(host) if !service || host["last_seen_at"].is_string() => return Ok(host),
            read if started.elapsed() >= limit => {
                return Err(match read {
                    Err(error) => format!("Marfa could not say how the host is: {error}"),
                    Ok(_) => format!(
                        "Marfa has not heard from it within {} seconds",
                        limit.as_secs()
                    ),
                });
            }
            _ => std::thread::sleep(REPORT_STEP.min(limit)),
        }
    }
}

fn removed(remote: &Remote, id: &str, marks: &mut File) -> Result<(), CliError> {
    delete_host(remote, id)?;
    let _ = mark(marks, |ids| ids.retain(|held| held != id));
    Ok(())
}

fn undo(remote: &Remote, host: &Value, reason: &str, wanted: &SetUp, marks: &mut File) -> CliError {
    let id = host["id"].as_str().unwrap_or_default();
    let name = host["name"].as_str().unwrap_or_default();
    let mut said = format!("the connector host was not set up: {}", reason.trim_end());
    if !said.ends_with(['.', ')']) {
        said.push('.');
    }
    match removed(remote, id, marks) {
        Ok(()) => said.push_str(&format!("\nThe host \"{name}\" was removed from Marfa again.")),
        Err(error) => said.push_str(&format!(
            "\nThe host \"{name}\" is still listed in Marfa, because removing it failed: {error}\nTo remove it, run: marfa{} hosts remove {id}",
            crate::hint::server_words(std::env::args_os())
        )),
    }
    if linked().is_ok_and(|linked| linked.is_some_and(|linked| linked.id == id)) {
        said.push_str(&format!(
            "\nThe program on this computer still holds its link, so to try again, {}.",
            wanted.replacing(remote)
        ));
    }
    CliError::ConnectorHost(said)
}

fn marks_file() -> Result<File, String> {
    let profiles = crate::profiles::path()?;
    let path = profiles.with_file_name("connector-host-setup");
    let open = || {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
    };
    open().map_err(|error| format!("{} could not be opened: {error}", path.display()))
}

// Changes the list of hosts made here whose set-up has not ended, which a run that was killed leaves for the next.
fn mark(marks: &mut File, change: impl FnOnce(&mut Vec<String>)) -> std::io::Result<()> {
    let mut ids = marked(marks)?;
    change(&mut ids);
    marks.set_len(0)?;
    marks.seek(SeekFrom::Start(0))?;
    for id in ids {
        writeln!(marks, "{id}")?;
    }
    marks.sync_all()
}

/// The hosts that a set-up which has not ended made, which the next set-up removes.
pub fn interrupted() -> Vec<String> {
    marks_file()
        .ok()
        .and_then(|mut marks| marked(&mut marks).ok())
        .unwrap_or_default()
}

fn marked(marks: &mut File) -> std::io::Result<Vec<String>> {
    let mut text = String::new();
    marks.seek(SeekFrom::Start(0))?;
    marks.read_to_string(&mut text)?;
    Ok(text.lines().map(str::to_string).collect())
}

fn clear_interrupted(remote: &Remote, made: &str, marks: &mut File) -> Result<(), String> {
    let failed = |error: std::io::Error| format!("its set-up record could not be read: {error}");
    for id in marked(marks).map_err(failed)? {
        if id == made || marfa_rules::validation::id("host", &id).is_err() {
            continue;
        }
        delete_host(remote, &id).map_err(|error| {
            format!("a host that an interrupted set-up left, {id}, could not be removed: {error}")
        })?;
        mark(marks, |ids| ids.retain(|held| *held != id)).map_err(failed)?;
    }
    Ok(())
}

pub fn uninstall() -> Result<(), String> {
    let program = program().ok_or("it is no longer installed")?;
    let mut command = Command::new(program);
    command.args(["uninstall", "--yes"]);
    let ran = run(command, UNINSTALL_LIMIT).map_err(|error| error.to_string())?;
    if ran.succeeded() {
        Ok(())
    } else {
        Err(ran.reason(UNINSTALL_LIMIT))
    }
}

pub fn on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|folder| folder.join(program).is_file())
    })
}

fn browser_opens() -> bool {
    if cfg!(target_os = "macos") {
        return on_path("open");
    }
    on_path("xdg-open")
        && ["DISPLAY", "WAYLAND_DISPLAY"]
            .iter()
            .any(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))
}

/// How a program that was run here ended.
pub struct Ran {
    // `None` when it was ended here, for a signal or its time limit.
    status: Option<ExitStatus>,
    stopped: bool,
    pub out: String,
    err: String,
}

impl Ran {
    pub fn code(&self) -> Option<i32> {
        self.status.and_then(|status| status.code())
    }

    pub fn succeeded(&self) -> bool {
        self.status.is_some_and(|status| status.success())
    }

    pub fn reason(&self, limit: Duration) -> String {
        let said = self.err.trim();
        let said = ["marfa-connector-host: ", "apple-bridge: "]
            .iter()
            .find_map(|name| said.strip_prefix(name))
            .unwrap_or(said);
        match self.status {
            _ if self.stopped => "it was stopped".into(),
            None => format!("it did not end within {} seconds", limit.as_secs()),
            Some(_) if !said.is_empty() => said.to_string(),
            Some(status) => format!("it ended with {status} and gave no reason"),
        }
    }
}

/// Runs `command` in a process group of its own, which ends at `limit` or with this command.
pub fn run(command: Command, limit: Duration) -> Result<Ran, CliError> {
    // A service it starts can hold a pipe open after it ends.
    let out = tempfile::tempfile()?;
    let to = out.try_clone()?.into();
    ended(command, limit, to, |_| Some(out))
}

/// As `run`, for a command that starts nothing and prints a secret, which reaches no file. It may print no more than a pipe holds.
pub fn run_secret(command: Command, limit: Duration) -> Result<Ran, CliError> {
    ended(command, limit, Stdio::piped(), |child| {
        child
            .stdout
            .take()
            .map(|pipe| File::from(OwnedFd::from(pipe)))
    })
}

fn ended(
    mut command: Command,
    limit: Duration,
    to: Stdio,
    printed: impl FnOnce(&mut Child) -> Option<File>,
) -> Result<Ran, CliError> {
    let signals = HeldSignals::hold();
    let mut err = tempfile::tempfile()?;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(to)
        .stderr(err.try_clone()?)
        .process_group(0)
        .spawn()?;
    let group = child.id() as libc::pid_t;
    let started = Instant::now();
    let mut asked: Option<Instant> = None;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        match asked {
            None if signals.arrived() || started.elapsed() >= limit => {
                // SAFETY: the group is the child's own, and the child is not yet reaped.
                unsafe { libc::killpg(group, libc::SIGTERM) };
                asked = Some(Instant::now());
            }
            Some(since) if since.elapsed() >= STOP_GRACE => {
                // SAFETY: as above.
                unsafe { libc::killpg(group, libc::SIGKILL) };
                break child.wait()?;
            }
            _ => {}
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let read = |file: &mut File| -> std::io::Result<String> {
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    };
    let out = match printed(&mut child) {
        Some(mut out) => {
            let _ = out.rewind();
            read(&mut out)?
        }
        None => String::new(),
    };
    err.rewind()?;
    Ok(Ran {
        status: asked.is_none().then_some(status),
        stopped: asked.is_some() && signals.arrived(),
        out,
        err: read(&mut err)?,
    })
}
