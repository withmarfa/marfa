use std::io::IsTerminal;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::time::Duration;

use clap::{Args, Subcommand};
use marfa_core::http::Step;
use marfa_rules::plugin::{self, SourceFile};
use marfa_rules::schema::{Obj, Problem, shipped_registry};
use serde_json::Value;
use sha2::{Digest, Sha256};
use url::Url;

use super::first_run;
use super::hosts::Held;
use crate::error::{CliError, Exit};
use crate::output::{Printer, printable};
use crate::remote::Remote;
use crate::remote::request::Request;

pub const DEFAULT_RELEASE: &str = "https://github.com/withmarfa/plugins/releases/latest/download";
const RELEASE_VARIABLE: &str = "MARFA_PLUGINS_URL";
const REDIRECTS: u32 = 5;
const CONNECT_BUDGET: Duration = Duration::from_secs(10);
const RESPONSE_BUDGET: Duration = Duration::from_secs(30);
const BODY_BUDGET: Duration = Duration::from_secs(60);
const BODY_LIMIT: u64 = 16 * 1024 * 1024;
const PROOF: &str = "attestation.sigstore.json";
const CHECKSUMS: &str = "checksums.txt";
const HOST_SCRIPT: &str = "install-host.sh";
const PREDATING_PROOFS: RangeInclusive<u32> = 13..=41;

#[derive(Debug, Subcommand)]
pub enum PluginsCommand {
    /// Install a plugin by name from the latest plugins release, from a bundle file, or from a source folder. By name, it takes a new plugin with a connector to its first run: it asks for the settings the connector requires, takes you through the service's own sign-in where there is one, assigns the connector to your connector host, sets up this computer as one where you have none, waits for the first run and says what arrived. Run it again after it stopped, and it does only what is left. Without a terminal, or with `--json`, it asks nothing: it lists each step that is missing with its command and exits 6. Once a run has succeeded, it only updates the plugin. A plugin that reads a Mac's own apps through the Apple bridge, such as `apple-reminders`, is set up on that Mac, which needs macOS 27 or later: the command uses that Mac's own connector host, installs the bridge and turns it on, takes you through the permissions that only you can give, and has the bridge approve the plugin. Where another computer's host has such a plugin, it changes nothing until a run there has succeeded, and from then on it only updates the plugin, from any computer. A plugin from a release installs only once GitHub's proof holds that the plugins repository's release workflow built the release's `plugins.json` and the plugin's bundle. Requires `schema.write` and write access to each type and each forward and reverse edge name. A bundle with a connector also requires `connectors.manage`, and `--host` names the connector host to assign it to, which is looked up before anything is installed. A newer version may only add to its types and keeps its connector's source; one that changes its connector's code or sign-in also requires a sign-in from the last fifteen minutes, or the private local command (`--socket`).
    Install(InstallArgs),
    /// Every installed plugin: its name, version, whether it has a connector, and the host it is assigned to. A host is named by its ID where the credential cannot read hosts, which takes `connectors.manage`. `--json` carries each plugin in full.
    List,
    /// One installed plugin, with the types it installed.
    Get {
        /// The plugin's name.
        name: String,
    },
    /// Remove a plugin's install record. Its types, edge types and items stay, and keep saying which plugin they came from. A connector stops: its key is revoked and its registration goes, and its source keeps its state, agreements and purged links, which `marfa connectors kept clear` deletes. Needs `schema.write`, and `connectors.manage` for a plugin with a connector.
    Remove {
        /// The plugin's name.
        name: String,
    },
    /// Assign a plugin's connector to a connector host, or to none. Moving it revokes the key its former host minted for it. Requires `connectors.manage`.
    Assign(AssignArgs),
    /// A plugin connector's settings, each with its value or default, or set some with `--set` and clear some with `--clear`, in one request. A secret is listed as set or not, never shown, and set with `marfa plugins secret`. Requires `connectors.manage`.
    Settings(SettingsArgs),
    /// Set a secret setting of a plugin's connector from standard input, or from a prompt that does not echo at a terminal, where a setting that holds many lines ends at an empty one, or clear it with `--clear`. The value is never an argument and never printed. Requires `connectors.manage`.
    Secret(SecretArgs),
    /// Pause a plugin's connector: it stops itself and its host does not start it, and a run asked for is dropped. Marfa still takes its writes, so a run under way finishes. Requires `connectors.manage`.
    Pause {
        /// The plugin's name.
        name: String,
    },
    /// Resume a plugin's paused connector. Requires `connectors.manage`.
    Resume {
        /// The plugin's name.
        name: String,
    },
    /// Set how often a plugin's connector runs, in minutes, or return it to the interval the plugin declares with `--default`. The server takes a whole number from 5 to 1440. Requires `connectors.manage`.
    Interval(IntervalArgs),
    /// Ask a plugin's connector to run now. It reads the request and runs, and the run it reports naming that request clears it. A paused connector is refused. Requires `connectors.manage`.
    Run {
        /// The plugin's name.
        name: String,
    },
    /// What the owner wants of a plugin's connector: its host and registration, whether it is paused, a run asked for, its mapping's version, and the rewrites and previews waiting on it. Works with `connectors.manage` or the connector's own key.
    Status {
        /// The plugin's name.
        name: String,
    },
    /// A plugin connector's mapping: for each kind it brings, whether it comes in, the type and tier it lands as, its status words and its fields, and, where the plugin declares them, where its tags land and whether its favorites carry.
    Mapping {
        #[command(subcommand)]
        command: MappingCommand,
    },
    /// Start a plugin connector's sign-in to its provider and print the address to open in a browser, where the owner signs in; nothing is opened for you. With `--wait`, stay until the browser finishes this sign-in, printing a second line, or it fails, expires or a later start replaces it. Requires `connectors.manage`, and the connector's client ID and client secret set.
    #[command(name = "sign-in")]
    SignIn(SignInArgs),
    /// Judge a plugin's source folder as installing it would, with no server: `common.*` types are taken, and the roots kept for Marfa, apps and the owner are refused.
    Check {
        /// The source folder, holding `plugin.json`, `types/` and `edge-types/`.
        folder: PathBuf,
    },
    /// Build a source folder into the bundle that installs it, `<name>.plugin.json`, in the output folder.
    Bundle {
        /// The source folder.
        folder: PathBuf,
        /// The version to stamp, such as `1.4.0`.
        #[arg(long, default_value = plugin::DEVELOPMENT)]
        version: String,
        /// The folder to write the bundle in.
        #[arg(long, default_value = ".")]
        output: PathBuf,
    },
    /// Write `plugins.json`, the index a release lists, from the bundles in a folder.
    Index {
        /// The folder of `*.plugin.json` bundles; the index is written beside them.
        folder: PathBuf,
    },
}

#[derive(Debug, Subcommand)]
pub enum MappingCommand {
    /// Show the mapping. A kind no mapping was saved for shows its default, at version 0. Works with `connectors.manage` or the connector's own key.
    Show {
        /// The plugin's name.
        name: String,
    },
    /// Replace the mapping with the `kinds` a JSON or YAML file holds, such as one `marfa plugins mapping show` printed and you edited. Sends the file's `version`, or the version read now if it names none, so a mapping saved since is refused rather than overwritten. A kind or member left out takes its default. On a two-way kind, `owner_items: true` lets the connector's key read, write and delete your own items of the target type, existing ones included, as it does its own there, so edits and deletions made at the service reach them; items another connector holds stay closed. Needs `connectors.manage`.
    Set {
        /// The plugin's name.
        name: String,
        /// The file, JSON or YAML.
        file: PathBuf,
    },
    /// Count the connector's items that a rewrite moves onto each kind's target type, from the kind's own type and from each type the kind was mapped onto before, and ask the connector to move them to the mapping on its next run, as a numbered request it clears when done. Until it does, the connector's key reaches its own items on those former types to move them. Marfa changes no item itself. Needs `connectors.manage`.
    Rewrite {
        /// The plugin's name.
        name: String,
        /// Only count the items.
        #[arg(long)]
        dry_run: bool,
        /// A kind to rewrite; repeat for more. Without it, every kind that comes in.
        #[arg(long = "kind", value_name = "KIND")]
        kinds: Vec<String>,
    },
    /// Ask the connector to render how one kind would land, on one of its items, and print the preview. The connector answers on its next look; a preview is kept for 10 minutes. With `--wait`, stay until the connector answers or the preview expires. Needs `connectors.manage`.
    Preview(PreviewArgs),
}

#[derive(Debug, Args)]
pub struct PreviewArgs {
    /// The plugin's name.
    pub name: String,
    /// The kind to preview.
    #[arg(long)]
    pub kind: String,
    /// The ID of an item the connector brought to render it from. Without it, the connector chooses a recent one.
    #[arg(long = "item", value_name = "ID")]
    pub item: Option<String>,
    /// A JSON or YAML file holding a draft of the kind's mapping to render with, checked as a save checks it. Without it, the mapping in force.
    #[arg(long, value_name = "DRAFT")]
    pub file: Option<PathBuf>,
    /// Stay until the connector answers, printing the fields it rendered, or until the preview fails or expires.
    #[arg(long)]
    pub wait: bool,
}

#[derive(Debug, Args)]
pub struct InstallArgs {
    /// A plugin's name, or the path of a `.plugin.json` bundle or a source folder. A name is read from the release even beside a folder of that name, so give such a folder as `./tickets`.
    #[arg(value_name = "NAME_OR_PATH")]
    pub source: String,
    /// The version a source folder is built at, such as `1.4.0`. A folder installs at `0.0.0` without it.
    #[arg(long)]
    pub version: Option<String>,
    /// The connector host, by ID or name, to assign the plugin's connector to once it is installed.
    #[arg(long)]
    pub host: Option<String>,
    /// Install the plugin and do nothing else: assign no host, ask nothing and run nothing.
    #[arg(long, conflicts_with = "host")]
    pub no_setup: bool,
}

#[derive(Debug, Args)]
#[command(group = clap::ArgGroup::new("target").required(true))]
pub struct AssignArgs {
    /// The plugin's name.
    pub name: String,
    /// The connector host, by ID or name, to run the connector.
    #[arg(long, group = "target")]
    pub host: Option<String>,
    /// Assign the connector to no host.
    #[arg(long, group = "target")]
    pub none: bool,
}

#[derive(Debug, Args)]
pub struct IntervalArgs {
    /// The plugin's name.
    pub name: String,
    /// How many minutes the connector's host waits between runs.
    #[arg(
        value_parser = minutes,
        allow_negative_numbers = true,
        required_unless_present = "default",
        conflicts_with = "default"
    )]
    pub minutes: Option<serde_json::Number>,
    /// Return to the interval the plugin declares.
    #[arg(long)]
    pub default: bool,
}

/// Any number: the server judges whether it is one a connector runs at.
fn minutes(text: &str) -> Result<serde_json::Number, String> {
    text.parse().map_err(|_| format!("{text} is not a number"))
}

#[derive(Debug, Args)]
pub struct SettingsArgs {
    /// The plugin's name.
    pub name: String,
    /// A setting to set, as `name=value`; repeat it for more. The value is sent as the setting's kind: a number, `true` or `false`, or text.
    #[arg(long = "set", value_name = "NAME=VALUE")]
    pub set: Vec<String>,
    /// A setting whose value to remove, so it takes its default if it has one; a secret too. Repeat it for more.
    #[arg(long = "clear", value_name = "NAME")]
    pub clear: Vec<String>,
}

#[derive(Debug, Args)]
pub struct SecretArgs {
    /// The plugin's name.
    pub name: String,
    /// The secret setting's name.
    pub setting: String,
    /// Remove the value set, reading nothing.
    #[arg(long)]
    pub clear: bool,
    /// A value given here is refused: a shell history and a process list keep it.
    #[arg(hide = true)]
    pub value: Option<String>,
}

#[derive(Debug, Args)]
pub struct SignInArgs {
    /// The plugin's name.
    pub name: String,
    /// A path on the server, or an address on its sign-in address, to send the browser to once the sign-in finishes.
    #[arg(long, value_name = "PATH")]
    pub return_to: Option<String>,
    /// Stay until the browser finishes this sign-in, and exit 0 once the token is set. Exits 1 if it fails, expires or a later start replaces it.
    #[arg(long)]
    pub wait: bool,
}

pub fn list_request() -> Request {
    Request::get(&["plugins"])
}

pub fn get_request(name: &str) -> Request {
    Request::get(&["plugins", name])
}

/// The server's fingerprint is of the body's bytes, so they go as read or as built.
pub fn install_request(bundle: String) -> Request {
    Request::post(&["plugins"]).json_text(bundle)
}

pub fn remove_request(name: &str) -> Request {
    Request::delete(&["plugins", name])
}

pub fn settings_request(name: &str) -> Request {
    Request::get(&["plugins", name, "connector", "settings"])
}

pub fn update_settings_request(name: &str, body: Value) -> Request {
    Request::patch(&["plugins", name, "connector", "settings"]).json(body)
}

pub fn sign_in_request(name: &str, return_to: Option<&str>) -> Request {
    let body = match return_to {
        Some(back) => serde_json::json!({ "return_to": back }),
        None => serde_json::json!({}),
    };
    Request::post(&["plugins", name, "connector", "sign-in"]).json(body)
}

pub fn sign_in_status_request(name: &str) -> Request {
    Request::get(&["plugins", name, "connector", "sign-in"])
}

pub fn assign_request(name: &str, host: Option<&str>) -> Request {
    Request::put(&["plugins", name, "connector"]).json(serde_json::json!({ "host": host }))
}

pub fn mapping_request(name: &str) -> Request {
    Request::get(&["plugins", name, "connector", "mapping"])
}

pub fn save_mapping_request(name: &str, version: i64, kinds: Value) -> Request {
    Request::put(&["plugins", name, "connector", "mapping"])
        .json(serde_json::json!({ "version": version, "kinds": kinds }))
}

pub fn control_request(name: &str) -> Request {
    Request::get(&["plugins", name, "connector"])
}

pub fn interval_request(name: &str, minutes: Option<&serde_json::Number>) -> Request {
    let path = ["plugins", name, "connector", "interval"];
    match minutes {
        Some(minutes) => Request::put(&path).json(serde_json::json!({ "every_minutes": minutes })),
        None => Request::delete(&path),
    }
}

pub fn act_request(name: &str, act: &str) -> Request {
    Request::post(&["plugins", name, "connector", act])
}

pub fn preview_request(name: &str, body: Value) -> Request {
    Request::post(&["plugins", name, "connector", "previews"]).json(body)
}

pub fn read_preview_request(name: &str, id: &str) -> Request {
    Request::get(&["plugins", name, "connector", "previews", id])
}

pub fn rewrite_request(name: &str, dry_run: bool, kinds: &[String]) -> Request {
    let mut body = serde_json::json!({ "dry_run": dry_run });
    if !kinds.is_empty() {
        body["kinds"] = serde_json::json!(kinds);
    }
    Request::post(&["plugins", name, "connector", "mapping", "rewrite"]).json(body)
}

impl PluginsCommand {
    pub fn is_offline(&self) -> bool {
        matches!(
            self,
            PluginsCommand::Check { .. }
                | PluginsCommand::Bundle { .. }
                | PluginsCommand::Index { .. }
        )
    }
}

fn run_offline(command: PluginsCommand, out: &Printer) -> Result<(), CliError> {
    match command {
        PluginsCommand::Check { folder } => check(&folder, out),
        PluginsCommand::Bundle {
            folder,
            version,
            output,
        } => {
            let bundle = built(&folder, &version)?;
            let name = bundle
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let path = output.join(plugin::bundle_file_name(name));
            std::fs::write(&path, plugin::bundle_text(&bundle)).map_err(|error| {
                CliError::Invalid(format!("cannot write {}: {error}", path.display()))
            })?;
            let answer = serde_json::json!({
                "name": name,
                "version": version,
                "file": path.display().to_string(),
            });
            out.report(&answer, |_| format!("wrote {}", path.display()))
        }
        PluginsCommand::Index { folder } => {
            let index = index_of(&folder)?;
            let path = folder.join(plugin::INDEX);
            write_json(&path, &index)?;
            let count = index["plugins"].as_array().map_or(0, Vec::len);
            out.report(&index, |_| {
                format!("wrote {} listing {count}", path.display())
            })
        }
        _ => Err(CliError::Usage("this command needs a server".into())),
    }
}

pub fn run(
    command: PluginsCommand,
    remote: impl FnOnce() -> Result<Remote, CliError>,
    out: &Printer,
) -> Result<(), CliError> {
    let request = match &command {
        PluginsCommand::List => return list(&remote()?, out),
        PluginsCommand::Get { name } => get_request(name),
        PluginsCommand::Remove { name } => remove_request(name),
        PluginsCommand::Assign(args) => {
            let remote = remote()?;
            let host = match &args.host {
                Some(host) if !args.none => Some(super::hosts::resolve(&remote, host)?),
                _ => None,
            };
            let answer = remote.json(&assign_request(&args.name, host.as_deref()))?;
            let named = args.host.as_deref().map(str::trim);
            return out.report(&answer, |answer| assigned_words(answer, named));
        }
        PluginsCommand::Settings(args) if args.set.is_empty() && args.clear.is_empty() => {
            settings_request(&args.name)
        }
        PluginsCommand::Settings(args) => {
            let remote = remote()?;
            let listing = remote.json(&settings_request(&args.name))?;
            let body = settings_body(&args.name, &args.set, &args.clear, &listing)?;
            let answer = remote.json(&update_settings_request(&args.name, body))?;
            return out.report(&answer, |answer| changed_words(args, answer));
        }
        PluginsCommand::Secret(args) => {
            if args.value.is_some() {
                return Err(CliError::Usage(format!(
                    "{} takes no value as an argument, which a process list and a shell history keep; \
                     send it on standard input or run the command with no value to be asked",
                    args.setting
                )));
            }
            let remote = remote()?;
            let value = if args.clear {
                Value::Null
            } else {
                let many = std::io::stdin().is_terminal()
                    && takes_many_lines(&remote, &args.name, &args.setting)?;
                Value::String(super::config::secret_value(&args.setting, many)?)
            };
            let body = Value::Object(serde_json::Map::from_iter([(args.setting.clone(), value)]));
            let answer = remote.json(&update_settings_request(&args.name, body))?;
            let done = if args.clear { "cleared" } else { "set" };
            return out.report(&answer, |_| {
                format!("{done} {} for {}", args.setting, args.name)
            });
        }
        PluginsCommand::Pause { name } => act_request(name, "pause"),
        PluginsCommand::Resume { name } => act_request(name, "resume"),
        PluginsCommand::Run { name } => act_request(name, "run"),
        PluginsCommand::Interval(args) => {
            interval_request(&args.name, args.minutes.as_ref().filter(|_| !args.default))
        }
        PluginsCommand::Status { name } => control_request(name),
        PluginsCommand::Mapping { command } => return mapping(command, remote, out),
        PluginsCommand::SignIn(args) => return sign_in(&remote()?, args, out),
        _ => return run_offline(command, out),
    };
    let remote = remote()?;
    let answer = remote.json(&request)?;
    match &command {
        PluginsCommand::Remove { .. } => {
            // Read before the answer's text is escaped for the terminal, so the command names the source itself.
            let source = answer["removed"]["connector"]["source"]
                .as_str()
                .unwrap_or_default();
            let clear = super::connectors::kept_clear_command(source, std::env::args_os());
            out.report(&answer, |answer| removed_words(answer, &clear))
        }
        PluginsCommand::Settings(_) => out.report(&answer, settings_words),
        PluginsCommand::Pause { name }
        | PluginsCommand::Resume { name }
        | PluginsCommand::Run { name }
        | PluginsCommand::Status { name } => control_said(&remote, name, answer, out),
        PluginsCommand::Interval(args) => control_said(&remote, &args.name, answer, out),
        _ => out.value(&answer),
    }
}

fn takes_many_lines(remote: &Remote, plugin: &str, name: &str) -> Result<bool, CliError> {
    let listing = remote.json(&settings_request(plugin))?;
    let settings = listing["settings"].as_array();
    Ok(settings.is_some_and(|all| {
        all.iter()
            .any(|one| one["name"] == name && one["multiline"] == true)
    }))
}

fn list(remote: &Remote, out: &Printer) -> Result<(), CliError> {
    let mut answer = remote.json(&list_request())?;
    if !out.json {
        let assigned = answer["data"]
            .as_array_mut()
            .into_iter()
            .flatten()
            .filter_map(|plugin| plugin.get_mut("connector_host"));
        super::hosts::name_in_place(remote, assigned);
    }
    out.value(&answer)
}

fn control_said(
    remote: &Remote,
    name: &str,
    mut answer: Value,
    out: &Printer,
) -> Result<(), CliError> {
    if !out.json {
        super::hosts::name_in_place(remote, answer.get_mut("host").into_iter());
    }
    out.report(&answer, |answer| control_words(name, answer))
}

const SIGN_IN_STEP: Duration = Duration::from_secs(2);

pub fn sign_in(remote: &Remote, args: &SignInArgs, out: &Printer) -> Result<(), CliError> {
    let started = remote.json(&sign_in_request(&args.name, args.return_to.as_deref()))?;
    out.record(&started, |shown| {
        format!(
            "Open this address in a browser to sign in:\n{}",
            shown["url"].as_str().unwrap_or_default()
        )
    })?;
    if !args.wait {
        return Ok(());
    }
    let Some(own) = started["id"].as_str() else {
        return Err(CliError::Invalid(
            "the server answered a sign-in's start with no id".into(),
        ));
    };
    loop {
        std::thread::sleep(SIGN_IN_STEP);
        let status = remote.json(&sign_in_status_request(&args.name))?;
        if status["id"].as_str() != Some(own) {
            return Err(CliError::SignInEnded {
                plugin: args.name.clone(),
                status: "replaced".into(),
            });
        }
        match status["status"].as_str() {
            Some("pending") => {}
            Some("signed_in") => {
                return out.record(&status, |_| format!("signed in {}", args.name));
            }
            Some(ended) => {
                return Err(CliError::SignInEnded {
                    plugin: args.name.clone(),
                    status: ended.to_string(),
                });
            }
            None => {
                return Err(CliError::Invalid(
                    "the server answered a sign-in with no status".into(),
                ));
            }
        }
    }
}

pub fn install(args: &InstallArgs, with: &first_run::Setting) -> Result<Exit, CliError> {
    let by_name = plugin::is_name(&args.source) && !args.no_setup;
    let text = bundle_for(args, by_name)?;
    let remote = (with.open)()?;
    // Ahead of `POST /plugins`, so a `--host` that names no one host installs nothing.
    let host = args
        .host
        .as_deref()
        .map(|word| super::hosts::find(&remote, word))
        .transpose()?;
    let mut elsewhere = None;
    if by_name {
        let bundle: Value = serde_json::from_str(&text)?;
        if let Some(source) = bundle["connector"]["source"].as_str() {
            let standing = first_run::Standing::read(&remote, &args.source, source)?;
            let bridged = first_run::needs_bridge(&bundle["connector"]);
            let moves = bridged
                && host
                    .as_ref()
                    .is_some_and(|host| !standing.is_assigned_to(host));
            if !standing.is_settled() || moves {
                let chosen = args.host.as_deref().zip(host);
                return first_run::take(with, remote, &bundle, text, chosen, standing);
            }
            if bridged {
                // Ahead of `POST /plugins`, so that an update that worked ends well.
                elsewhere = first_run::runs_elsewhere(&remote, &args.source, &standing);
            }
        }
    }
    let answer = remote.json(&install_request(text))?;
    let host = host.filter(|_| elsewhere.is_none());
    installed(&remote, host, elsewhere, answer, with.out)?;
    Ok(Exit::Done)
}

fn assign_command(plugin: &str, host: &Held) -> String {
    format!(
        "marfa{} plugins assign {plugin} --host {}",
        crate::hint::server_words(std::env::args_os()),
        host.shell_word()
    )
}

fn installed(
    remote: &Remote,
    host: Option<Held>,
    mut also: Option<String>,
    mut answer: Value,
    out: &Printer,
) -> Result<(), CliError> {
    let name = answer["name"].as_str().unwrap_or_default().to_string();
    let has_connector = answer["connector"].is_object();
    if let Some(host) = &host {
        if !has_connector {
            return Err(CliError::Invalid(format!(
                "installed {name}, which has no connector to assign to a host"
            )));
        }
        let assigned = remote
            .json(&assign_request(&name, Some(&host.id)))
            .map_err(|error| CliError::InstalledUnassigned {
                plugin: name.clone(),
                finish: assign_command(&name, host),
                error: Box::new(error),
            })?;
        answer["connector_host"] = assigned["host"].clone();
        also = Some(format!(
            "its connector runs on host {}",
            printable(&host.name)
        ));
    } else if has_connector && answer["connector_host"].is_null() {
        // `plugins assign` alone would leave it with a key that only another Mac's bridge takes.
        let finish = if first_run::needs_bridge(&answer["connector"]) {
            format!("plugins install {name} --host `host`, on the Mac that has that host")
        } else {
            format!("plugins assign {name} --host `host`")
        };
        also = Some(format!(
            "its connector runs on no host yet: marfa{} {finish}",
            crate::hint::server_words(std::env::args_os())
        ));
    }
    out.report(&answer, |answer| match &also {
        Some(also) => format!("{}; {also}", installed_words(answer)),
        None => installed_words(answer),
    })
}

fn settings_body(
    plugin: &str,
    pairs: &[String],
    clears: &[String],
    listing: &Value,
) -> Result<Value, CliError> {
    let declared = |name: &str| {
        listing["settings"]
            .as_array()
            .and_then(|settings| settings.iter().find(|setting| setting["name"] == name))
            .ok_or_else(|| {
                CliError::Usage(format!(
                    "{plugin}'s connector has no setting {name}; `marfa plugins settings {plugin}` lists them"
                ))
            })
    };
    let mut body = serde_json::Map::new();
    for name in clears {
        declared(name)?;
        body.insert(name.clone(), Value::Null);
    }
    for pair in pairs {
        let Some((name, text)) = pair.split_once('=') else {
            return Err(CliError::Usage(format!(
                "--set takes `name=value`, and {pair:?} has no `=`"
            )));
        };
        if clears.iter().any(|cleared| cleared == name) {
            return Err(CliError::Usage(format!(
                "{name} is given to both --set and --clear; give it to one"
            )));
        }
        let setting = declared(name)?;
        if setting["secret"].as_bool() == Some(true) {
            return Err(CliError::Usage(format!(
                "{name} is a secret, so --set does not take it: a process list and a shell history keep \
                 an argument. Use `marfa plugins secret {plugin} {name}`"
            )));
        }
        body.insert(name.to_string(), setting_value(name, setting, text)?);
    }
    Ok(Value::Object(body))
}

/// What was typed, as the setting's kind.
pub fn setting_value(name: &str, setting: &Value, text: &str) -> Result<Value, CliError> {
    let wrong =
        |wanted: &str| CliError::Usage(format!("{name} takes {wanted}, and {text:?} is not that"));
    Ok(match setting["kind"].as_str() {
        Some("number") => serde_json::from_str::<Value>(text)
            .ok()
            .filter(Value::is_number)
            .ok_or_else(|| wrong("a number"))?,
        Some("boolean") => match text {
            "true" => Value::Bool(true),
            "false" => Value::Bool(false),
            _ => return Err(wrong("`true` or `false`")),
        },
        _ => Value::String(text.to_string()),
    })
}

fn changed_words(args: &SettingsArgs, answer: &Value) -> String {
    let mut lines = Vec::new();
    if !args.set.is_empty() {
        let set: Vec<&str> = args
            .set
            .iter()
            .filter_map(|pair| pair.split_once('=').map(|(name, _)| name))
            .collect();
        lines.push(format!("set {} for {}", set.join(", "), args.name));
    }
    for name in &args.clear {
        let now = answer["settings"]
            .as_array()
            .and_then(|settings| settings.iter().find(|setting| setting["name"] == *name))
            .map(setting_words)
            .unwrap_or_default();
        lines.push(format!("cleared {name} for {}: {now}", args.name));
    }
    lines.join("\n")
}

fn settings_words(answer: &Value) -> String {
    let mut lines = Vec::new();
    for setting in answer["settings"].as_array().into_iter().flatten() {
        let name = setting["name"].as_str().unwrap_or_default();
        lines.push(format!("{name}: {}", setting_words(setting)));
    }
    if let Some(missing) = answer["missing"]
        .as_array()
        .filter(|missing| !missing.is_empty())
    {
        let names: Vec<&str> = missing.iter().filter_map(Value::as_str).collect();
        lines.push(format!("missing: {}", names.join(", ")));
    }
    lines.join("\n")
}

fn setting_words(setting: &Value) -> String {
    let required = if setting["required"].as_bool() == Some(true) {
        ", required"
    } else {
        ""
    };
    let said = if setting["secret"].as_bool() == Some(true) {
        match (setting["set"].as_bool(), setting["unreadable"].as_bool()) {
            (_, Some(true)) => "secret, unreadable here: set it again".to_string(),
            (Some(true), _) => "secret, set".to_string(),
            _ => "secret, not set".to_string(),
        }
    } else if setting["set"].as_bool() == Some(true) {
        setting["value"].to_string()
    } else if setting["value"].is_null() {
        "not set".to_string()
    } else {
        format!("{} (default)", setting["value"])
    };
    format!("{said}{required}")
}

fn assigned_words(answer: &Value, named: Option<&str>) -> String {
    let name = answer["plugin"].as_str().unwrap_or_default();
    match answer["host"].as_str() {
        Some(id) => format!("{name}'s connector runs on host {}", named.unwrap_or(id)),
        None => format!("{name}'s connector runs on no host"),
    }
}

fn mapping(
    command: &MappingCommand,
    remote: impl FnOnce() -> Result<Remote, CliError>,
    out: &Printer,
) -> Result<(), CliError> {
    match command {
        MappingCommand::Show { name } => out.value(&remote()?.json(&mapping_request(name))?),
        MappingCommand::Set { name, file } => {
            let (version, kinds) = mapping_file(file)?;
            let remote = remote()?;
            let version = match version {
                Some(version) => version,
                None => remote.json(&mapping_request(name))?["version"]
                    .as_i64()
                    .ok_or_else(|| CliError::Invalid("the mapping read names no version".into()))?,
            };
            let answer = remote.json(&save_mapping_request(name, version, kinds))?;
            out.report(&answer, |answer| {
                format!(
                    "saved the mapping of {name} at version {}",
                    answer["version"].as_i64().unwrap_or_default()
                )
            })
        }
        MappingCommand::Rewrite {
            name,
            dry_run,
            kinds,
        } => {
            let answer = remote()?.json(&rewrite_request(name, *dry_run, kinds))?;
            out.report(&answer, |answer| rewrite_words(name, answer))
        }
        MappingCommand::Preview(args) => preview(args, remote, out),
    }
}

fn control_words(name: &str, answer: &Value) -> String {
    let state = if answer["paused"].as_bool() == Some(true) {
        "paused".to_string()
    } else if let Some(asked) = answer["run_requested_at"].as_str() {
        format!("asked to run at {asked}")
    } else {
        "running as scheduled".to_string()
    };
    let host = match answer["host"].as_str() {
        Some(host) => format!("host {host}"),
        None => "no host assigned".to_string(),
    };
    let every = match (
        answer["run_every_minutes"].as_i64(),
        answer.get("run_every_minutes_set"),
    ) {
        (Some(every), Some(Value::Null)) => {
            format!("; runs every {every} minutes (the plugin's default)")
        }
        (Some(every), Some(_)) => format!("; runs every {every} minutes (your choice)"),
        (Some(every), None) => format!("; runs every {every} minutes"),
        (None, _) => String::new(),
    };
    format!(
        "{name}'s connector: {state}{every}; {host}; mapping version {}; {} rewrites and {} previews waiting\nhost sandbox: {}",
        answer["mapping_version"].as_i64().unwrap_or_default(),
        answer["rewrites"].as_i64().unwrap_or_default(),
        answer["previews"].as_i64().unwrap_or_default(),
        crate::output::host_sandbox_status(answer),
    )
}

const PREVIEW_STEP: Duration = Duration::from_secs(1);
/// A preview lasts 10 minutes on the server; this waits a little more.
const PREVIEW_WAIT: Duration = Duration::from_secs(10 * 60 + 30);

fn preview(
    args: &PreviewArgs,
    remote: impl FnOnce() -> Result<Remote, CliError>,
    out: &Printer,
) -> Result<(), CliError> {
    let mut body = serde_json::json!({ "kind": args.kind });
    if let Some(item) = &args.item {
        body["item_id"] = Value::String(item.clone());
    }
    if let Some(file) = &args.file {
        body["mapping"] = draft_file(file)?;
    }
    let remote = remote()?;
    let made = remote.json(&preview_request(&args.name, body))?;
    if !args.wait {
        return out.report(&made, |made| {
            format!(
                "asked {}'s connector for a preview of {}, as {}",
                args.name,
                args.kind,
                made["id"].as_str().unwrap_or_default()
            )
        });
    }
    let id = made["id"]
        .as_str()
        .ok_or_else(|| CliError::Invalid("the server answered a preview with no id".into()))?
        .to_string();
    let started = std::time::Instant::now();
    loop {
        std::thread::sleep(PREVIEW_STEP);
        let read = match remote.json(&read_preview_request(&args.name, &id)) {
            Ok(read) => read,
            Err(CliError::Refused { code, .. }) if code == "connector_preview_not_found" => {
                return Err(CliError::PreviewEnded {
                    plugin: args.name.clone(),
                    reason: "it expired before the connector answered".into(),
                });
            }
            Err(error) => return Err(error),
        };
        match read["status"].as_str() {
            Some("ready") => return out.report(&read, |read| read["result"].to_string()),
            Some("failed") => {
                return Err(CliError::PreviewEnded {
                    plugin: args.name.clone(),
                    reason: format!(
                        "the connector could not render it: {}",
                        read["error"].as_str().unwrap_or_default()
                    ),
                });
            }
            Some(_) if started.elapsed() < PREVIEW_WAIT => {}
            Some(_) => {
                return Err(CliError::PreviewEnded {
                    plugin: args.name.clone(),
                    reason: "the connector did not answer in time".into(),
                });
            }
            None => {
                return Err(CliError::Invalid(
                    "the server answered a preview with no status".into(),
                ));
            }
        }
    }
}

fn draft_file(path: &Path) -> Result<Value, CliError> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| CliError::Invalid(format!("cannot read {}: {error}", path.display())))?;
    let held = match serde_json::from_str::<Value>(&text) {
        Ok(value) => value,
        Err(_) => yaml_value(&text).map_err(|error| {
            CliError::Invalid(format!(
                "{} is neither JSON nor YAML: {error}",
                path.display()
            ))
        })?,
    };
    if held.is_object() {
        Ok(held)
    } else {
        Err(CliError::Invalid(format!(
            "{} does not hold an object: a kind's mapping",
            path.display()
        )))
    }
}

fn rewrite_words(name: &str, answer: &Value) -> String {
    let counted: Vec<String> = answer["kinds"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(kind, held)| {
            format!(
                "{kind}: {} onto {}",
                held["count"].as_i64().unwrap_or_default(),
                held["target_type"].as_str().unwrap_or_default()
            )
        })
        .collect();
    let counted = if counted.is_empty() {
        "no kind".to_string()
    } else {
        counted.join(", ")
    };
    if answer["dry_run"].as_bool() == Some(true) {
        format!("a rewrite of {name} would move {counted}")
    } else {
        format!(
            "asked {name}'s connector to move {counted}, as request {}",
            answer["number"].as_i64().unwrap_or_default()
        )
    }
}

fn mapping_file(path: &Path) -> Result<(Option<i64>, Value), CliError> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| CliError::Invalid(format!("cannot read {}: {error}", path.display())))?;
    let held = match serde_json::from_str::<Value>(&text) {
        Ok(value) => value,
        Err(_) => yaml_value(&text).map_err(|error| {
            CliError::Invalid(format!(
                "{} is neither JSON nor YAML: {error}",
                path.display()
            ))
        })?,
    };
    let Value::Object(held) = held else {
        return Err(CliError::Invalid(format!(
            "{} does not hold an object with kinds",
            path.display()
        )));
    };
    let kinds = held
        .get("kinds")
        .cloned()
        .ok_or_else(|| CliError::Invalid(format!("{} holds no kinds", path.display())))?;
    let version = match held.get("version") {
        None | Some(Value::Null) => None,
        Some(version) => Some(version.as_i64().ok_or_else(|| {
            CliError::Invalid(format!(
                "{} names a version that is not a whole number",
                path.display()
            ))
        })?),
    };
    Ok((version, kinds))
}

fn yaml_value(text: &str) -> Result<Value, String> {
    let mut documents =
        yaml_rust2::YamlLoader::load_from_str(text).map_err(|error| error.to_string())?;
    if documents.len() != 1 {
        return Err("it must hold one document".into());
    }
    json_of(documents.remove(0))
}

fn json_of(yaml: yaml_rust2::Yaml) -> Result<Value, String> {
    use yaml_rust2::Yaml;
    Ok(match yaml {
        Yaml::Null => Value::Null,
        Yaml::Boolean(held) => Value::Bool(held),
        Yaml::Integer(held) => Value::from(held),
        Yaml::Real(text) => text
            .parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map(Value::Number)
            .ok_or_else(|| format!("{text} is not a number JSON holds"))?,
        Yaml::String(text) => Value::String(text),
        Yaml::Array(items) => {
            Value::Array(items.into_iter().map(json_of).collect::<Result<_, _>>()?)
        }
        Yaml::Hash(entries) => {
            let mut object = serde_json::Map::new();
            for (key, value) in entries {
                let Yaml::String(key) = key else {
                    return Err("every key must be text".into());
                };
                object.insert(key, json_of(value)?);
            }
            Value::Object(object)
        }
        Yaml::Alias(_) | Yaml::BadValue => return Err("it holds a value JSON cannot".into()),
    })
}

fn installed_words(answer: &Value) -> String {
    let field = |key: &str| answer.get(key).and_then(Value::as_str).unwrap_or_default();
    let types = answer["types"].as_array().map_or(0, Vec::len);
    let types = &format!("{} {}", types, if types == 1 { "type" } else { "types" });
    match field("outcome") {
        "unchanged" => format!(
            "{} {} is already installed",
            field("name"),
            field("version")
        ),
        outcome => format!(
            "{outcome} {} {} with {types}",
            field("name"),
            field("version")
        ),
    }
}

fn removed_words(answer: &Value, clear: &str) -> String {
    let name = answer["removed"]["name"].as_str().unwrap_or_default();
    let kept = answer["kept"]["types"].as_array().map_or(0, Vec::len);
    let mut said = format!(
        "removed {}; its {kept} {} and their items stay",
        name,
        if kept == 1 { "type" } else { "types" }
    );
    let removed = &answer["removed"]["connector"];
    if removed.is_object() {
        let registrations = removed["registrations"].as_array().map_or(0, Vec::len);
        let kept = &answer["kept"]["connector"];
        let source = removed["source"].as_str().unwrap_or_default();
        said.push_str(&format!(
            "; its connector stopped: {}, {registrations} {} removed; source {source} keeps ",
            if removed["key_id"].is_string() {
                "its key revoked"
            } else {
                "no key to revoke"
            },
            if registrations == 1 {
                "registration"
            } else {
                "registrations"
            },
        ));
        match super::connectors::kept_words(kept) {
            Some(words) => said.push_str(&format!(
                "{words}, for the plugin installed again; to delete that: {clear}"
            )),
            None => said.push_str("nothing of its connector"),
        }
    }
    said
}

fn write_json(path: &Path, value: &Value) -> Result<(), CliError> {
    let mut text = serde_json::to_string_pretty(value)?;
    text.push('\n');
    std::fs::write(path, text)
        .map_err(|error| CliError::Invalid(format!("cannot write {}: {error}", path.display())))
}

fn bundle_for(args: &InstallArgs, quiet: bool) -> Result<String, CliError> {
    // A name means the release whatever the working folder holds.
    if plugin::is_name(&args.source) {
        if args.version.is_some() {
            return Err(CliError::Usage(format!(
                "--version builds a source folder, and a release's bundle carries its own version. {} is read as a plugin's name: give a folder of that name as ./{}",
                args.source, args.source
            )));
        }
        return Release::from_environment(quiet)?
            .tagged()?
            .fetch(&args.source);
    }
    let path = Path::new(&args.source);
    match std::fs::metadata(path) {
        Ok(held) if held.is_dir() => {
            let version = args.version.as_deref().unwrap_or(plugin::DEVELOPMENT);
            let text = plugin::bundle_text(&built(path, version)?);
            crate::hint::folder_built();
            crate::errln!(
                "built {} at {version}, SHA-256 {}",
                path.display(),
                hex::encode(Sha256::digest(text.as_bytes()))
            );
            Ok(text)
        }
        Ok(_) if args.version.is_some() => Err(CliError::Usage(
            "--version builds a source folder, and a bundle carries its own version".into(),
        )),
        Ok(_) => read_bundle(path),
        Err(error) => Err(CliError::Usage(format!(
            "{} is neither a plugin's name nor a file or folder this command can read: {error}",
            args.source
        ))),
    }
}

fn object(bytes: &[u8], said: &str) -> Result<Obj, CliError> {
    match serde_json::from_slice::<Value>(bytes) {
        Ok(Value::Object(object)) => Ok(object),
        Ok(_) => Err(CliError::Invalid(format!("{said} is not a JSON object"))),
        Err(error) => Err(CliError::Invalid(format!(
            "{said} is not valid JSON: {error}"
        ))),
    }
}

fn object_text(bytes: Vec<u8>, said: &str) -> Result<(Obj, String), CliError> {
    let bundle = object(&bytes, said)?;
    let text =
        String::from_utf8(bytes).map_err(|_| CliError::Invalid(format!("{said} is not UTF-8")))?;
    Ok((bundle, text))
}

fn read_bundle(path: &Path) -> Result<String, CliError> {
    let bytes = std::fs::read(path)
        .map_err(|error| CliError::Invalid(format!("cannot read {}: {error}", path.display())))?;
    Ok(object_text(bytes, &path.display().to_string())?.1)
}

fn source_files(folder: &Path) -> Result<Vec<SourceFile>, CliError> {
    match std::fs::metadata(folder) {
        Ok(held) if held.is_dir() => {}
        Ok(_) => {
            return Err(CliError::Usage(format!(
                "{} is not a folder: name a plugin's source folder",
                folder.display()
            )));
        }
        Err(error) => {
            return Err(CliError::Usage(format!(
                "cannot read {}: {error}",
                folder.display()
            )));
        }
    }
    let mut files = Vec::new();
    for (below, path) in [
        (None, folder.to_path_buf()),
        (Some(plugin::TYPES), folder.join(plugin::TYPES)),
        (Some(plugin::EDGE_TYPES), folder.join(plugin::EDGE_TYPES)),
    ] {
        let entries = match std::fs::read_dir(&path) {
            Ok(entries) => entries,
            Err(error) if below.is_some() && error.kind() == std::io::ErrorKind::NotFound => {
                continue;
            }
            Err(error) => {
                return Err(CliError::Invalid(format!(
                    "cannot read the folder {}: {error}",
                    path.display()
                )));
            }
        };
        for entry in entries {
            let entry = entry.map_err(|error| {
                CliError::Invalid(format!(
                    "cannot read the folder {}: {error}",
                    path.display()
                ))
            })?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let relative = match below {
                Some(folder) => format!("{folder}/{name}"),
                None => name,
            };
            if !SourceFile::wanted(&relative) {
                continue;
            }
            let content = match std::fs::metadata(entry.path()) {
                Ok(held) if held.is_file() => {
                    std::fs::read(entry.path()).map_err(|error| error.to_string())
                }
                Ok(_) => Err("it is not a regular file".to_string()),
                Err(error) => Err(error.to_string()),
            };
            files.push(SourceFile {
                path: relative,
                content,
            });
        }
    }
    Ok(files)
}

fn problems_said(problems: &[Problem]) -> String {
    problems
        .iter()
        .map(|problem| match problem.path.as_str() {
            "" => problem.message.clone(),
            path => format!("{path}: {}", problem.message),
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn built(folder: &Path, version: &str) -> Result<Obj, CliError> {
    let files = source_files(folder)?;
    plugin::build_bundle(&files, version).map_err(|problems| {
        let said = format!(
            "{} does not build into a bundle: {}",
            folder.display(),
            problems_said(&problems)
        );
        if problems
            .iter()
            .any(|problem| problem.code == "file_name_mismatch")
        {
            CliError::FileNameMismatch(said)
        } else {
            CliError::Invalid(said)
        }
    })
}

fn problem_json(problem: &Problem) -> Value {
    serde_json::json!({ "path": problem.path, "code": problem.code, "message": problem.message })
}

fn check(folder: &Path, out: &Printer) -> Result<(), CliError> {
    let files = source_files(folder)?;
    let registry = shipped_registry().map_err(marfa_core::CoreError::from)?;
    let verdict = plugin::check_source(&files, &registry).map_err(marfa_core::CoreError::from)?;
    let types: Vec<Value> = verdict
        .types
        .files
        .iter()
        .map(|file| {
            serde_json::json!({
                "file": format!("{}/{}", plugin::TYPES, file.file),
                "id": file.id,
                "ok": file.problems.is_empty(),
                "problems": file.problems.iter().map(problem_json).collect::<Vec<_>>(),
            })
        })
        .collect();
    let count = verdict.problem_count();
    let answer = serde_json::json!({
        "ok": count == 0,
        "problems": verdict.problems.iter().map(problem_json).collect::<Vec<_>>(),
        "types": types,
    });
    out.report(&answer, |answer| {
        let mut lines = Vec::new();
        for problem in answer["problems"].as_array().into_iter().flatten() {
            lines.push(format!(
                "{}: {} ({})",
                problem["path"].as_str().unwrap_or_default(),
                problem["message"].as_str().unwrap_or_default(),
                problem["code"].as_str().unwrap_or_default()
            ));
        }
        for file in answer["types"].as_array().into_iter().flatten() {
            let name = file["file"].as_str().unwrap_or_default();
            if file["ok"] == Value::Bool(true) {
                lines.push(format!("{name}: ok"));
                continue;
            }
            lines.push(format!("{name}: refused"));
            for problem in file["problems"].as_array().into_iter().flatten() {
                lines.push(format!(
                    "  {}: {} ({})",
                    problem["path"].as_str().unwrap_or_default(),
                    problem["message"].as_str().unwrap_or_default(),
                    problem["code"].as_str().unwrap_or_default()
                ));
            }
        }
        lines.push(if count == 0 {
            "the plugin passes".to_string()
        } else {
            format!(
                "{count} {}",
                if count == 1 { "problem" } else { "problems" }
            )
        });
        lines.join("\n")
    })?;
    match count {
        0 => Ok(()),
        count => Err(CliError::Invalid(format!(
            "the plugin has {count} {}",
            if count == 1 { "problem" } else { "problems" }
        ))),
    }
}

fn index_of(folder: &Path) -> Result<Value, CliError> {
    let entries = std::fs::read_dir(folder).map_err(|error| {
        CliError::Usage(format!(
            "cannot read the folder {}: {error}",
            folder.display()
        ))
    })?;
    let mut listed = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| {
            CliError::Invalid(format!(
                "cannot read the folder {}: {error}",
                folder.display()
            ))
        })?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(plugin::BUNDLE_SUFFIX) {
            continue;
        }
        let bytes = std::fs::read(entry.path())
            .map_err(|error| CliError::Invalid(format!("cannot read {name}: {error}")))?;
        let bundle = object(&bytes, &name)?;
        let faults = plugin::bundle_faults(&bundle);
        if !faults.is_empty() {
            return Err(CliError::Invalid(format!(
                "{name} is not a bundle a server installs: {}",
                problems_said(&faults)
            )));
        }
        let named = bundle
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if name != plugin::bundle_file_name(named) {
            return Err(CliError::Invalid(format!(
                "{name} holds the plugin {named}, so name it {}",
                plugin::bundle_file_name(named)
            )));
        }
        listed.push(plugin::index_entry(
            &bundle,
            &hex::encode(Sha256::digest(&bytes)),
        ));
    }
    Ok(plugin::index(listed))
}

struct Release {
    base: String,
    agents: marfa_core::http::Agents,
    quiet: bool,
}

impl Release {
    fn from_environment(quiet: bool) -> Result<Release, CliError> {
        match std::env::var(RELEASE_VARIABLE) {
            Ok(address) => Release::at(Some(address), quiet),
            Err(std::env::VarError::NotPresent) => Release::at(None, quiet),
            Err(std::env::VarError::NotUnicode(_)) => Err(CliError::Invalid(format!(
                "{RELEASE_VARIABLE} is not text this command can read: set it to the release address alone"
            ))),
        }
    }

    fn at(address: Option<String>, quiet: bool) -> Result<Release, CliError> {
        let address = match address {
            Some(address) if !address.trim().is_empty() => address,
            _ => DEFAULT_RELEASE.to_string(),
        };
        let base = address.trim().trim_end_matches('/').to_string();
        let parsed = Url::parse(&base).ok();
        if parsed
            .as_ref()
            .is_some_and(|url| !url.username().is_empty() || url.password().is_some())
        {
            return Err(CliError::Invalid(format!(
                "{RELEASE_VARIABLE} carries a user name or password, which this command never sends: set it to the release address alone"
            )));
        }
        let usable = parsed.is_some_and(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.host_str().is_some()
                && url.query().is_none()
                && url.fragment().is_none()
        });
        if !usable {
            // An address that does not parse may still carry a password, so it is never printed.
            return Err(CliError::Invalid(format!(
                "{RELEASE_VARIABLE} is not an http or https address with a host and no query or fragment"
            )));
        }
        let agents = marfa_core::http::Agents::new(|| {
            marfa_tls::agent_config()
                .http_status_as_error(false)
                .timeout_connect(Some(CONNECT_BUDGET))
                .timeout_recv_response(Some(RESPONSE_BUDGET))
                .timeout_recv_body(Some(BODY_BUDGET))
                .user_agent(concat!("marfa/", env!("CARGO_PKG_VERSION")))
        })?;
        Ok(Release {
            base,
            agents,
            quiet,
        })
    }

    fn say(&self, line: std::fmt::Arguments) {
        if !self.quiet {
            crate::errln!("{line}");
        }
    }

    fn unreachable(&self, reason: impl Into<String>) -> CliError {
        CliError::PluginsUnreachable {
            address: self.base.clone(),
            reason: reason.into(),
        }
    }

    fn unproven(&self, reason: impl Into<String>) -> CliError {
        CliError::PluginsUnproven {
            address: self.base.clone(),
            reason: reason.into(),
        }
    }

    fn on_plugins_repository(&self) -> bool {
        under(
            &self.base,
            &crate::test_hooks::plugins_repository(marfa_proof::PLUGINS_RELEASES.repository),
        )
    }

    fn tagged(self) -> Result<Tagged, CliError> {
        if let Some(version) = tag_version(&self.base) {
            return Ok(Tagged {
                version,
                release: self,
            });
        }
        let url = format!("{}/{}", self.base, plugin::INDEX);
        self.say(format_args!("reading {url}"));
        let untagged = || {
            self.unproven(format!(
                "it names no release tag, so who built it cannot be checked: end the address in `v` and a version, or serve its {} as a redirect to such an address",
                plugin::INDEX
            ))
        };
        let step = self
            .agents
            .step(&url, &[])
            .map_err(|error| self.unreachable(format!("{}: {error}", plugin::INDEX)))?;
        let to = match step {
            Step::Redirect { to, .. } => to,
            Step::Answer(response) => {
                let status = response.status().as_u16();
                return Err(if (200..300).contains(&status) {
                    untagged()
                } else {
                    self.unreachable(format!("answered {status} for {}", plugin::INDEX))
                });
            }
        };
        let Some((base, version)) = to
            .strip_suffix(&format!("/{}", plugin::INDEX))
            .and_then(|base| Some((base.to_string(), tag_version(base)?)))
        else {
            return Err(untagged());
        };
        Ok(Tagged {
            version,
            release: Release { base, ..self },
        })
    }

    fn get(&self, file: &str) -> Result<Vec<u8>, CliError> {
        self.published(file)?
            .ok_or_else(|| self.unreachable(format!("answered 404 for {file}")))
    }

    fn published(&self, file: &str) -> Result<Option<Vec<u8>>, CliError> {
        let url = format!("{}/{file}", self.base);
        self.say(format_args!("reading {url}"));
        let mut response = self
            .agents
            .get(&url, &[], REDIRECTS)
            .map_err(|error| self.unreachable(format!("{file}: {error}")))?;
        let status = response.status().as_u16();
        if status == 404 {
            return Ok(None);
        }
        if !(200..300).contains(&status) {
            return Err(self.unreachable(format!("answered {status} for {file}")));
        }
        response
            .body_mut()
            .with_config()
            .limit(BODY_LIMIT)
            .read_to_vec()
            .map(Some)
            .map_err(|error| self.unreachable(format!("{file}: {error}")))
    }
}

/// The connector host's installer as a proven release holds it.
pub struct HostInstaller {
    pub version: String,
    pub script: Vec<u8>,
    pub checksums_sha256: String,
}

pub fn host_installer(quiet: bool) -> Result<HostInstaller, CliError> {
    Release::from_environment(quiet)?.tagged()?.host_installer()
}

struct Tagged {
    release: Release,
    version: String,
}

impl Tagged {
    fn fetch(&self, name: &str) -> Result<String, CliError> {
        let release = &self.release;
        let listed = release.get(plugin::INDEX)?;
        let proof = release
            .published(PROOF)?
            .ok_or_else(|| release.unproven(self.no_proof(name)))?;
        let proven = marfa_proof::check(
            &proof,
            &marfa_proof::PLUGINS_RELEASES,
            &self.version,
            plugin::INDEX,
            &hex::encode(Sha256::digest(&listed)),
        )
        .map_err(|refused| self.refused(plugin::INDEX, &refused, name))?;
        let index: Value = serde_json::from_slice(&listed).map_err(|error| {
            release.unreachable(format!("{} is not JSON: {error}", plugin::INDEX))
        })?;
        let (file, digest) = plugin::index_lookup(&index, name).map_err(|why| {
            let unlisted = index["plugins"].as_array().is_some_and(|entries| {
                entries
                    .iter()
                    .all(|entry| entry["name"].as_str() != Some(name))
            });
            if unlisted && std::fs::metadata(name).is_ok() {
                release.unreachable(format!(
                    "{why}. To install what is here under that name, give it as ./{name}"
                ))
            } else {
                release.unreachable(why)
            }
        })?;
        if let Ok(held) = std::fs::metadata(name) {
            let kind = if held.is_dir() { "folder" } else { "file" };
            crate::errln!(
                "Installing {name} from the release; give the {kind} here as ./{name} to install it."
            );
        }
        let bytes = release.get(file)?;
        let found = hex::encode(Sha256::digest(&bytes));
        if !proven
            .iter()
            .any(|named| named.name == file && named.sha256.eq_ignore_ascii_case(&found))
        {
            let refused =
                marfa_proof::Refused::new(&self.version, &format!("it does not name this {file}"));
            return Err(self.refused(file, &refused, name));
        }
        release.say(format_args!(
            "GitHub's proof holds: the withmarfa/plugins release workflow built {} and {file} at v{}",
            plugin::INDEX,
            self.version
        ));
        if !found.eq_ignore_ascii_case(digest) {
            return Err(release.unreachable(format!(
                "{file} has the SHA-256 {found}, and {} lists {digest}",
                plugin::INDEX
            )));
        }
        let (bundle, text) = object_text(bytes, file)?;
        if bundle.get("name").and_then(Value::as_str) != Some(name) {
            return Err(release.unreachable(format!("{file} holds another plugin than {name}")));
        }
        Ok(text)
    }

    fn host_installer(self) -> Result<HostInstaller, CliError> {
        let release = &self.release;
        let unchanged = if release.quiet {
            ""
        } else {
            " Nothing was changed."
        };
        let sums = release.get(CHECKSUMS)?;
        let proof = release.published(PROOF)?.ok_or_else(|| {
            release.unproven(format!(
                "it publishes no {PROOF}, GitHub's proof of who built it.{unchanged}"
            ))
        })?;
        let refused = |file: &str, refused: &marfa_proof::Refused| {
            let advice = if refused.outdated() {
                "Update this `marfa`, then try again."
            } else {
                "The release may have been altered."
            };
            release.unproven(format!("{file}: {refused} {advice}{unchanged}"))
        };
        let checksums_sha256 = hex::encode(Sha256::digest(&sums));
        let proven = marfa_proof::check(
            &proof,
            &marfa_proof::PLUGINS_RELEASES,
            &self.version,
            CHECKSUMS,
            &checksums_sha256,
        )
        .map_err(|why| refused(CHECKSUMS, &why))?;
        let script = release.get(HOST_SCRIPT)?;
        let found = hex::encode(Sha256::digest(&script));
        if !proven
            .iter()
            .any(|named| named.name == HOST_SCRIPT && named.sha256.eq_ignore_ascii_case(&found))
        {
            let why = marfa_proof::Refused::new(
                &self.version,
                &format!("it does not name this {HOST_SCRIPT}"),
            );
            return Err(refused(HOST_SCRIPT, &why));
        }
        release.say(format_args!(
            "GitHub's proof holds: the withmarfa/plugins release workflow built {CHECKSUMS} and {HOST_SCRIPT} at v{}",
            self.version
        ));
        Ok(HostInstaller {
            script: crate::test_hooks::host_script(script),
            checksums_sha256,
            version: self.version,
        })
    }

    fn no_proof(&self, name: &str) -> String {
        let missing = format!("it publishes no {PROOF}, GitHub's proof of who built it");
        let (first, last) = (PREDATING_PROOFS.start(), PREDATING_PROOFS.end());
        if predates_proofs(&self.version) {
            format!(
                "{missing}: plugins releases v0.0.{first} to v0.0.{last} predate proofs, so its bundle cannot be checked. {}",
                self.file_route(name)
            )
        } else {
            format!(
                "{missing}, though every plugins release but v0.0.{first} to v0.0.{last} publishes one, so it may have been altered"
            )
        }
    }

    fn refused(&self, file: &str, refused: &marfa_proof::Refused, name: &str) -> CliError {
        let reason = match refused.other_repository() {
            Some(repository) if !self.release.on_plugins_repository() => format!(
                "GitHub's proof holds, and shows that {repository} made {file}, not {}. A name installs only from withmarfa/plugins releases. {}",
                marfa_proof::PLUGINS_RELEASES.repository,
                self.file_route(name)
            ),
            _ if refused.outdated() => format!(
                "{file}: {refused} Update this `marfa`, then try again. Nothing was installed."
            ),
            _ => format!("{file}: {refused} The release may have been altered."),
        };
        self.release.unproven(reason)
    }

    fn file_route(&self, name: &str) -> String {
        let bundle = plugin::bundle_file_name(name);
        format!(
            "To install its bundle anyway, unchecked, download {}/{bundle} and give its path: `marfa plugins install ./{bundle}`",
            self.release.base
        )
    }
}

fn predates_proofs(version: &str) -> bool {
    version.strip_prefix("0.0.").is_some_and(|patch| {
        !patch.starts_with('0')
            && patch.bytes().all(|byte| byte.is_ascii_digit())
            && patch
                .parse()
                .is_ok_and(|patch| PREDATING_PROOFS.contains(&patch))
    })
}

fn under(address: &str, repository: &str) -> bool {
    let (Ok(address), Ok(repository)) = (Url::parse(address), Url::parse(repository)) else {
        // An address that cannot be judged gets the stricter refusal.
        return true;
    };
    // GitHub reads an owner's and a repository's name without case.
    let segments = |url: &Url| -> Vec<String> {
        url.path_segments()
            .into_iter()
            .flatten()
            .filter(|segment| !segment.is_empty())
            .map(str::to_ascii_lowercase)
            .collect()
    };
    address.host_str() == repository.host_str()
        && address.port() == repository.port()
        && segments(&address).starts_with(&segments(&repository))
}

fn tag_version(address: &str) -> Option<String> {
    let version = address.rsplit('/').next()?.strip_prefix('v')?;
    let named = version.starts_with(|first: char| first.is_ascii_digit())
        && version
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'+'));
    named.then(|| version.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_assignment_names_the_host_as_the_person_named_it() {
        let onto =
            serde_json::json!({"plugin": "rss", "host": "01a29164-0000-7000-8000-000000000000"});
        assert_eq!(
            assigned_words(&onto, Some("feeds runner")),
            "rss's connector runs on host feeds runner"
        );
        let off = serde_json::json!({"plugin": "rss", "host": null});
        assert_eq!(
            assigned_words(&off, None),
            "rss's connector runs on no host"
        );
    }

    #[test]
    fn an_address_that_does_not_parse_is_refused_without_printing_it() {
        for address in [
            "http://reader:hunter2@[not-a-host",
            "reader:hunter2@example.com",
            "http://reader:hunter2@example.com:99999",
        ] {
            let Err(refused) = Release::at(Some(address.into()), false) else {
                panic!("{address} was taken");
            };
            let said = refused.to_string();
            assert!(said.contains(RELEASE_VARIABLE), "{said}");
            assert!(!said.contains("hunter2"), "{said}");
        }
        assert!(Release::at(Some("https://example.com/download".into()), false).is_ok());
    }

    #[test]
    fn only_a_plugins_release_published_before_proofs_predates_them() {
        for (version, older) in [
            ("0.0.41", true),
            ("00.0.41", false),
            ("0.1.13", false),
            ("0.0.41-rc.1", false),
            ("0.0.41.1", false),
            ("0.0.+41", false),
            ("0.0.", false),
        ] {
            assert_eq!(predates_proofs(version), older, "{version}");
        }
    }

    #[test]
    fn a_release_is_the_plugins_repository_s_only_at_or_below_its_address() {
        let home = marfa_proof::PLUGINS_RELEASES.repository;
        for (address, on) in [
            (
                "https://github.com/withmarfa/plugins/releases/download/v0.0.42",
                true,
            ),
            (
                "https://github.com/WithMarfa/Plugins/releases/download/v0.0.42",
                true,
            ),
            (
                "http://github.com/withmarfa/plugins/releases/download/v0.0.42",
                true,
            ),
            (
                "https://github.com/withmarfa/plugins-fork/releases/download/v0.0.42",
                false,
            ),
            (
                "https://github.com/someone/plugins/releases/download/v0.0.42",
                false,
            ),
            (
                "https://github.com/withmarfa/releases/download/v0.0.42",
                false,
            ),
            (
                "https://mirror.example/withmarfa/plugins/releases/download/v0.0.42",
                false,
            ),
            (
                "https://github.com:8443/withmarfa/plugins/releases/download/v0.0.42",
                false,
            ),
        ] {
            assert_eq!(under(address, home), on, "{address}");
        }
    }

    #[test]
    fn a_release_address_names_its_tag_only_in_its_last_part() {
        for (address, version) in [
            (
                "https://github.com/withmarfa/plugins/releases/download/v0.0.42",
                Some("0.0.42"),
            ),
            ("http://127.0.0.1:9/v1.2.3-rc.1", Some("1.2.3-rc.1")),
            (DEFAULT_RELEASE, None),
            ("http://127.0.0.1:9/v0.0.42/download", None),
            ("http://127.0.0.1:9/download/v", None),
            ("http://127.0.0.1:9/download/version", None),
            ("http://127.0.0.1:9/download/v0.0.42%2F..", None),
        ] {
            assert_eq!(tag_version(address).as_deref(), version, "{address}");
        }
    }
}
