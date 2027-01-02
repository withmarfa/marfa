//! The Apple bridge's program on this Mac, as withmarfa/apple-bridge's `docs/command-line.md` says a program drives it.

use std::fs::File;
use std::io::Read;
use std::os::unix::fs::FileExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use serde::Deserialize;

use super::connector_host::{self, HeldBridge, Ran};
use crate::error::CliError;

pub const KEY_SETTING: &str = "apple_bridge_key";
/// What a plugin's connector says in a run that the bridge refused the key of.
pub const KEY_REFUSED: &str = "apple-bridge approve ";
const NEEDS_MACOS: u32 = 27;
const ANSWER_LIMIT: Duration = Duration::from_secs(30);
// An update that goes wrong can take 2 minutes and 40 seconds (withmarfa/apple-bridge 0.0.8).
const TURN_ON_LIMIT: Duration = Duration::from_secs(4 * 60);
const TURNED_OFF_IN_LOGIN_ITEMS: i32 = 5;
const SAID_BY: &str = "apple-bridge: ";

/// Why the bridge cannot run on this computer, or `None` on a Mac new enough for it.
pub fn cannot_run() -> Result<Option<String>, CliError> {
    let version = match crate::test_hooks::macos_version() {
        Some(version) => version,
        None if cfg!(target_os = "macos") => {
            let mut asked = Command::new("sw_vers");
            asked.arg("-productVersion");
            let ran = connector_host::run(asked, ANSWER_LIMIT)?;
            if !ran.succeeded() {
                return Err(CliError::AppleBridge(format!(
                    "could not tell which macOS this Mac runs: {}",
                    ran.reason(ANSWER_LIMIT)
                )));
            }
            ran.out.trim().to_string()
        }
        None => String::new(),
    };
    if version.is_empty() {
        return Ok(Some("this computer isn't a Mac".into()));
    }
    let major = version.split('.').next().and_then(|n| n.parse().ok());
    Ok(major
        .is_none_or(|major: u32| major < NEEDS_MACOS)
        .then(|| format!("this Mac runs macOS {version}")))
}

pub fn needs() -> String {
    format!("a Mac on macOS {NEEDS_MACOS} or later")
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub service: String,
    pub running: bool,
    #[serde(default)]
    permissions: Vec<Permission>,
    #[serde(default)]
    plugins: Vec<Known>,
}

#[derive(Debug, Deserialize)]
struct Permission {
    name: String,
    state: String,
    #[serde(rename = "allowURL")]
    allow_url: Option<String>,
}

/// What the bridge says of a plugin it knows.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Known {
    name: String,
    pub app: String,
    #[serde(default)]
    pub approved: bool,
    pub approved_at: Option<String>,
    pub read_needs: Vec<String>,
    pub change_needs: Vec<String>,
}

pub const GRANTED: &str = "granted";
pub const RESTRICTED: &str = "restricted";
pub const UNKNOWN: &str = "unknown";

impl Status {
    pub fn is_on(&self) -> bool {
        self.service == "on" && self.running
    }

    pub fn plugin(&self, name: &str) -> Option<&Known> {
        self.plugins.iter().find(|plugin| plugin.name == name)
    }

    pub fn state(&self, permission: &str) -> &str {
        self.named(permission).map_or(UNKNOWN, |held| &held.state)
    }

    /// The page of System Settings where the person turns the permission on, for one that has a page.
    pub fn page(&self, permission: &str) -> Option<&str> {
        self.named(permission)?
            .allow_url
            .as_deref()
            .filter(|url| url.starts_with("x-apple.systempreferences:"))
    }

    fn named(&self, permission: &str) -> Option<&Permission> {
        self.permissions.iter().find(|held| held.name == permission)
    }

    /// Whether the bridge has checked its permissions since it started.
    pub fn has_checked(&self) -> bool {
        self.permissions.iter().any(|held| held.state != UNKNOWN)
    }
}

pub enum TurnedOn {
    Yes,
    /// Off in System Settings, where only the person can turn it on.
    OnlyByPerson,
}

pub struct Bridge {
    program: PathBuf,
}

impl Bridge {
    pub fn of(held: &HeldBridge) -> Bridge {
        Bridge {
            program: held.path.join("Contents/MacOS/apple-bridge"),
        }
    }

    fn with(&self, args: &[&str]) -> Command {
        let mut command = Command::new(&self.program);
        command.args(args).env_remove("MARFA_API_KEY");
        command
    }

    /// The command as a person runs it, by the link the bridge makes where that answers.
    pub fn command(&self, args: &str) -> String {
        let program = if connector_host::on_path("apple-bridge") {
            "apple-bridge".into()
        } else {
            crate::hint::shell_word(&self.program.to_string_lossy())
        };
        format!("{program} {args}")
    }

    pub fn status(&self) -> Result<Status, CliError> {
        let failed = |why: String| {
            CliError::AppleBridge(format!(
                "the Apple bridge could not say how it stands: {why}"
            ))
        };
        let ran = connector_host::run(self.with(&["status", "--json"]), ANSWER_LIMIT)
            .map_err(|error| failed(error.to_string()))?;
        if !ran.succeeded() {
            return Err(failed(ran.reason(ANSWER_LIMIT)));
        }
        serde_json::from_str(&ran.out).map_err(|error| failed(error.to_string()))
    }

    pub fn turn_on(&self) -> Result<TurnedOn, CliError> {
        let ran = connector_host::run(self.with(&["service", "on"]), TURN_ON_LIMIT)?;
        if ran.code() == Some(TURNED_OFF_IN_LOGIN_ITEMS) {
            return Ok(TurnedOn::OnlyByPerson);
        }
        succeeded(&ran, TURN_ON_LIMIT, "could not be turned on")?;
        Ok(TurnedOn::Yes)
    }

    /// Makes the plugin a new key, which ends any it had.
    pub fn approve(&self, plugin: &str) -> Result<String, CliError> {
        let ran = connector_host::run_secret(self.with(&["approve", plugin]), ANSWER_LIMIT)?;
        succeeded(&ran, ANSWER_LIMIT, &format!("could not approve {plugin}"))?;
        let key = ran.out.trim();
        if key.is_empty() {
            return Err(CliError::AppleBridge(format!(
                "the Apple bridge approved {plugin} and gave no key"
            )));
        }
        Ok(key.to_string())
    }

    pub fn revoke(&self, plugin: &str) -> bool {
        connector_host::run(self.with(&["revoke", plugin]), ANSWER_LIMIT)
            .is_ok_and(|ran| ran.succeeded())
    }

    /// Starts asking for the permission, which ends with the person's answer or after 2 minutes.
    pub fn allow(&self, permission: &str) -> std::io::Result<Asking> {
        let (out, err) = (tempfile::tempfile()?, tempfile::tempfile()?);
        let child = self
            .with(&["allow", permission])
            .stdin(Stdio::null())
            .stdout(out.try_clone()?)
            .stderr(err.try_clone()?)
            .spawn()?;
        Ok(Asking { child, out, err })
    }
}

fn succeeded(ran: &Ran, limit: Duration, what: &str) -> Result<(), CliError> {
    if ran.succeeded() {
        return Ok(());
    }
    Err(CliError::AppleBridge(format!(
        "the Apple bridge {what}: {}",
        ran.reason(limit)
    )))
}

/// A request for a permission, which ends when this is dropped.
pub struct Asking {
    child: Child,
    out: File,
    err: File,
}

pub enum Asked {
    Waiting,
    Granted,
    Answered,
    Failed(String),
}

impl Asking {
    /// What the bridge tells the person to do, once it has said it.
    pub fn guidance(&self) -> Option<String> {
        let said = text(&self.err);
        let (line, _) = said.split_once('\n')?;
        (!line.starts_with(SAID_BY)).then(|| line.to_string())
    }

    pub fn ended(&mut self) -> std::io::Result<Asked> {
        let Some(status) = self.child.try_wait()? else {
            return Ok(Asked::Waiting);
        };
        if !status.success() {
            let said = text(&self.err);
            let why = said
                .lines()
                .rev()
                .find_map(|line| line.strip_prefix(SAID_BY));
            return Ok(Asked::Failed(why.unwrap_or("it gave no reason").into()));
        }
        // The bridge can tell whether it may control an app only while that app is open, which asking makes sure of.
        let granted = text(&self.out).trim_end().ends_with(": granted");
        Ok(if granted {
            Asked::Granted
        } else {
            Asked::Answered
        })
    }
}

impl Drop for Asking {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// The child shares the file's offset, so this reads without moving it.
fn text(file: &File) -> String {
    struct At<'a>(&'a File, u64);
    impl Read for At<'_> {
        fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
            let read = self.0.read_at(into, self.1)?;
            self.1 += read as u64;
            Ok(read)
        }
    }
    let mut bytes = Vec::new();
    let _ = At(file, 0).read_to_end(&mut bytes);
    String::from_utf8_lossy(&bytes).into_owned()
}
