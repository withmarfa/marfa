//! Takes a plugin installed by name to its connector's first run. Each step is read from Marfa, so a run that stopped part way goes on from there.

mod apple;

use std::collections::HashSet;
use std::time::{Duration, Instant};

use marfa_rules::wire::plural_from_label;
use serde_json::{Map, Value, json};

use super::apple_bridge::KEY_SETTING;
use super::connector_host::{self, NotSetUp, Obstacle, Owner, SetUp};
use super::hosts::Held;
use super::plugins;
use crate::error::{CliError, Exit};
use crate::hidden;
use crate::output::{Printer, printable};
use crate::remote::request::Request;
use crate::remote::{Named, Remote};
use crate::server::prompt::Prompter;

pub use apple::{needs_bridge, runs_elsewhere};

const WAIT_LIMIT: Duration = Duration::from_secs(5 * 60);
const WAIT_STEP: Duration = Duration::from_secs(2);
// A host asks Marfa for its work once a minute.
const HEARD_WITHIN: Duration = Duration::from_secs(3 * 60);
// `connectors/runs-capped-drop-earliest`
const RUNS_KEPT: usize = 100;
const TYPES_AT_ONCE: usize = 10;

/// What the command was given and how it may ask.
pub struct Setting<'a> {
    pub named: &'a Named,
    pub open: &'a dyn Fn() -> Result<Remote, CliError>,
    pub out: &'a Printer,
    pub resume: &'a dyn Fn(&str),
}

/// How far a plugin is, as Marfa holds it.
pub struct Standing {
    host: Option<String>,
    registration: Option<Value>,
    settled: bool,
}

impl Standing {
    /// `source` is the connector's.
    pub fn read(remote: &Remote, plugin: &str, source: &str) -> Result<Standing, CliError> {
        let installed = match remote.json(&plugins::get_request(plugin)) {
            Ok(installed) => installed,
            Err(CliError::Refused { code, .. }) if code == "plugin_not_found" => Value::Null,
            Err(error) => return Err(error),
        };
        let registration = registration(remote, source)?;
        let settled = match &registration {
            Some(held) if installed["connector"].is_object() => was_set_up(remote, held)?,
            _ => false,
        };
        Ok(Standing {
            host: installed["connector_host"].as_str().map(str::to_string),
            registration,
            settled,
        })
    }

    pub fn is_assigned_to(&self, host: &Held) -> bool {
        self.host.as_deref() == Some(&host.id)
    }

    /// Whether the connector's set-up has ended, so that an install only updates the plugin.
    pub fn is_settled(&self) -> bool {
        self.settled
    }
}

fn registration(remote: &Remote, source: &str) -> Result<Option<Value>, CliError> {
    let listed = remote.json(&super::connectors::list_request())?;
    Ok(super::connectors::of_source(&listed, source).cloned())
}

// A list that has reached `RUNS_KEPT` may have dropped the run that succeeded.
fn was_set_up(remote: &Remote, registration: &Value) -> Result<bool, CliError> {
    if registration["last_run"].is_null() {
        return Ok(false);
    }
    let id = registration["id"].as_str().unwrap_or_default();
    let mut listed = 0;
    let mut cursor: Option<String> = None;
    loop {
        let page = remote.json(
            &Request::get(&["connectors", id, "runs"])
                .query("limit", "200")
                .query_opt("cursor", cursor.as_deref()),
        )?;
        for run in page["data"].as_array().into_iter().flatten() {
            listed += 1;
            if run["outcome"] == "succeeded" || listed >= RUNS_KEPT {
                return Ok(true);
            }
        }
        cursor = page["next_cursor"].as_str().map(str::to_string);
        if cursor.is_none() {
            return Ok(false);
        }
    }
}

enum Runner {
    Known(Held),
    /// This computer is the host, and becomes one where it isn't yet, unless something keeps it from that.
    Here(Option<Obstacle>),
    /// What the owner has to do first is already listed as missing.
    Missing,
}

struct Missing {
    step: &'static str,
    setting: Option<String>,
    words: String,
    command: String,
}

struct Guide<'a> {
    with: &'a Setting<'a>,
    remote: Remote,
    plugin: String,
    title: String,
    prompter: Prompter,
    asking: bool,
    /// The flags that reach the same server.
    server: String,
    again: String,
    before_asking: Vec<String>,
    done: Vec<&'static str>,
    missing: Vec<Missing>,
    /// The host is this computer and its owner runs its program, which isn't running.
    stopped_here: bool,
}

/// `chosen` is the host that `--host` names, after the word it was given as.
pub fn take(
    with: &Setting,
    remote: Remote,
    bundle: &Value,
    text: String,
    chosen: Option<(&str, Held)>,
    standing: Standing,
) -> Result<Exit, CliError> {
    let plugin = bundle["name"].as_str().unwrap_or_default().to_string();
    let title = bundle["title"].as_str().unwrap_or(&plugin);
    let connector = &bundle["connector"];
    let prompter = Prompter::new(with.out.json);
    let server = crate::hint::server_words(std::env::args_os());
    let word = chosen
        .as_ref()
        .map(|(word, _)| crate::hint::shell_word(word));
    let named = word
        .as_ref()
        .map_or_else(String::new, |word| format!(" --host {word}"));
    let mut guide = Guide {
        with,
        remote,
        title: printable(title),
        asking: prompter.asking() && crate::output::stderr_is_terminal(),
        prompter,
        again: format!("marfa{server} plugins install {plugin}{named}"),
        server,
        plugin,
        before_asking: Vec::new(),
        done: Vec::new(),
        missing: Vec::new(),
        stopped_here: false,
    };
    let chosen = chosen.map(|(_, host)| host);
    let runner = if needs_bridge(connector) {
        // The plugin is no use without this Mac's own host, so that comes first.
        match guide.this_mac(chosen, standing.host.as_deref())? {
            Runner::Here(None) => {
                let why = format!(
                    "{} reads the apps of the Mac it runs on, so this Mac runs it for your Marfa.",
                    guide.title
                );
                let again = format!("Then run this again: {}", guide.again);
                guide
                    .set_up_here(&why)
                    .map_err(|error| error.with(&again))?
            }
            runner => runner,
        }
    } else {
        match chosen {
            Some(host) => Runner::Known(host),
            None => guide.runner(standing.host.as_deref())?,
        }
    };
    let mut answer = guide.install(text)?;
    let taken = guide.after_install(connector, runner, &standing, &mut answer);
    taken.map_err(|error| match error {
        // It says how to go on itself.
        CliError::FirstRunFailed(_) => error,
        error => error.with(&format!(
            "What was done so far is kept. To go on from there, run: {}",
            guide.again
        )),
    })
}

impl Guide<'_> {
    fn after_install(
        &mut self,
        connector: &Value,
        runner: Runner,
        standing: &Standing,
        answer: &mut Value,
    ) -> Result<Exit, CliError> {
        if let Runner::Here(Some(obstacle)) = &runner {
            self.before_asking.push(format!(
                "This computer can't run {} yet, because {}. What to do about it comes at the end.",
                self.title,
                obstacle.why()
            ));
        }
        // Only a plugin that withmarfa/plugins released gets this far, and the docs have a page for each of its connectors.
        self.before_asking.push(format!(
            "To find out where to get what {} needs, open {}/catalog/connectors/{}",
            self.title,
            super::docs::DEFAULT_SITE,
            self.plugin
        ));
        let settings = self.settings()?;
        self.sign_in(connector, &settings)?;
        let host = match runner {
            Runner::Known(host) => Some(host),
            Runner::Here(Some(obstacle)) => {
                self.blocked(&obstacle);
                None
            }
            Runner::Here(None) => match self
                .set_up_here("No computer runs plugins for your Marfa yet, so this one will.")?
            {
                Runner::Known(host) => Some(host),
                _ => None,
            },
            Runner::Missing => None,
        };
        if host.is_some() && needs_bridge(connector) {
            self.bridge(&settings)?;
        }
        if let Some(host) = &host {
            answer["host"] = json!({ "id": host.id, "name": host.name });
        }
        let Some(host) = host.filter(|_| self.missing.is_empty()) else {
            return self.stop(answer);
        };
        if standing.host.as_deref() != Some(&host.id) {
            self.remote
                .json(&plugins::assign_request(&self.plugin, Some(&host.id)))?;
            self.done.push("assignment");
        }
        answer["connector_host"] = host.id.as_str().into();
        let control = self.remote.json(&plugins::control_request(&self.plugin))?;
        if control["paused"] == true {
            self.miss(
                "resume",
                None,
                "to be resumed, because its connector is paused".into(),
                format!("marfa{} plugins resume {}", self.server, self.plugin),
            );
            return self.stop(answer);
        }
        if self.stopped_here {
            self.miss(
                "host",
                None,
                format!(
                    "the connector host's program on this computer, which isn't running. {} starts once it runs under your own supervisor. This runs it",
                    self.title
                ),
                "marfa-connector-host run".into(),
            );
        }
        if !self.missing.is_empty() || self.silent(&host)? {
            return self.stop(answer);
        }
        self.first_run(&host, connector, standing, answer)
    }

    fn say(&self, line: &str) {
        if !self.with.out.json {
            crate::errln!("{line}");
        }
    }

    fn miss(&mut self, step: &'static str, setting: Option<&str>, words: String, command: String) {
        self.missing.push(Missing {
            step,
            setting: setting.map(str::to_string),
            words,
            command,
        });
    }

    fn runner(&self, assigned: Option<&str>) -> Result<Runner, CliError> {
        let hosts = super::hosts::all(&self.remote)?;
        if let Some(id) = assigned {
            let held = hosts.into_iter().find(|host| host.id == id);
            return Ok(Runner::Known(held.unwrap_or_else(|| Held {
                id: id.to_string(),
                name: id.to_string(),
            })));
        }
        // What a killed set-up left is removed by the next one.
        let left = connector_host::interrupted();
        let mut hosts: Vec<Held> = hosts
            .into_iter()
            .filter(|host| !left.contains(&host.id))
            .collect();
        match hosts.len() {
            0 => connector_host::obstacle(&self.remote).map(Runner::Here),
            1 => Ok(Runner::Known(hosts.remove(0))),
            _ => {
                let choices: Vec<String> = hosts
                    .iter()
                    .map(|host| format!("  {} --host {}", self.again, host.shell_word()))
                    .collect();
                Err(CliError::Usage(format!(
                    "{} can run on any of your {} connector hosts, so choose one. Nothing was changed.",
                    self.title,
                    hosts.len()
                ))
                .with(&format!("Run one of these:\n{}", choices.join("\n"))))
            }
        }
    }

    fn install(&mut self, text: String) -> Result<Value, CliError> {
        let mut answer = self.remote.json(&plugins::install_request(text))?;
        let version = printable(answer["version"].as_str().unwrap_or_default());
        if answer["outcome"] == "unchanged" {
            self.say(&format!("Going on with {} {version}.", self.title));
        } else {
            self.done.push("plugin");
            self.say(&format!("Installed {} {version}.", self.title));
        }
        if !self.with.out.json {
            crate::held_signals::say_when_interrupted(&format!(
                "\nStopped. What was done so far is kept. To go on from there, run: {}\n",
                self.again
            ));
        }
        answer["host"] = Value::Null;
        answer["run"] = Value::Null;
        Ok(answer)
    }

    fn settings(&mut self) -> Result<Value, CliError> {
        let listing = self.remote.json(&plugins::settings_request(&self.plugin))?;
        let missing = listing["missing"].as_array().cloned().unwrap_or_default();
        for setting in listing["settings"].as_array().into_iter().flatten() {
            let name = setting["name"].as_str().unwrap_or_default();
            // The Apple bridge makes its own key, which nobody can type.
            if name == KEY_SETTING || !missing.iter().any(|missing| missing == name) {
                continue;
            }
            if self.asking {
                self.say_before_asking();
                self.ask(name, setting)?;
                if !self.done.contains(&"settings") {
                    self.done.push("settings");
                }
                continue;
            }
            let label = printable(setting["label"].as_str().unwrap_or(name));
            let (words, command) = if setting["secret"] == true {
                (
                    format!("{label}, sent on standard input"),
                    format!("secret {} {name}", self.plugin),
                )
            } else {
                (
                    label,
                    format!("settings {} --set {name}=<value>", self.plugin),
                )
            };
            self.miss(
                "setting",
                Some(name),
                words,
                format!("marfa{} plugins {command}", self.server),
            );
        }
        Ok(listing)
    }

    fn say_before_asking(&mut self) {
        for line in std::mem::take(&mut self.before_asking) {
            self.say(&line);
        }
    }

    fn ask(&self, name: &str, setting: &Value) -> Result<(), CliError> {
        let label = printable(setting["label"].as_str().unwrap_or(name));
        let choices: Vec<&str> = setting["choices"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        loop {
            let value = if setting["secret"] == true {
                let value = if setting["multiline"] == true {
                    hidden::lines(&format!("{label}, one on each line."))?
                } else {
                    hidden::line(&label)?
                };
                Ok((!value.is_empty()).then_some(Value::String(value)))
            } else {
                let hint = match setting["kind"].as_str() {
                    Some("boolean") => " (true or false)".to_string(),
                    Some("choice") => format!(" ({})", printable(&choices.join(", "))),
                    _ => String::new(),
                };
                let text = self.prompter.text(&format!("{label}{hint}"), None, "")?;
                plugins::setting_value(&label, setting, &text).map(Some)
            };
            let refused = match value {
                Ok(None) => "It needs a value.".to_string(),
                Ok(Some(value)) => {
                    let body = Value::Object(Map::from_iter([(name.to_string(), value)]));
                    let request = plugins::update_settings_request(&self.plugin, body);
                    match self.remote.json(&request) {
                        Ok(_) => return Ok(()),
                        Err(CliError::Refused {
                            status: 400,
                            details,
                            message,
                            ..
                        }) => details
                            .as_deref()
                            .and_then(|details| details["errors"][0]["message"].as_str())
                            .unwrap_or(&message)
                            .to_string(),
                        Err(error) => return Err(error),
                    }
                }
                Err(wrong) => wrong.to_string(),
            };
            crate::errln!("{}. Try again.", printable(refused.trim_end_matches('.')));
        }
    }

    fn sign_in(&mut self, connector: &Value, settings: &Value) -> Result<(), CliError> {
        let Some(token) = connector["sign_in"]["token_setting"].as_str() else {
            return Ok(());
        };
        let held = settings["settings"].as_array().is_some_and(|all| {
            all.iter()
                .any(|one| one["name"] == token && one["set"] == true)
        });
        let status = self
            .remote
            .json(&plugins::sign_in_status_request(&self.plugin))?;
        if held && status["refused_at"].is_null() {
            return Ok(());
        }
        let command = format!(
            "marfa{} plugins sign-in {} --wait",
            self.server, self.plugin
        );
        if !self.asking {
            let words = format!("the sign-in to {}, in a browser", self.title);
            self.miss("sign_in", None, words, command);
            return Ok(());
        }
        self.say_before_asking();
        let args = plugins::SignInArgs {
            name: self.plugin.clone(),
            return_to: None,
            wait: true,
        };
        plugins::sign_in(&self.remote, &args, self.with.out)?;
        self.done.push("sign_in");
        Ok(())
    }

    fn blocked(&mut self, obstacle: &Obstacle) {
        let (past, command) = obstacle.way_past();
        self.miss(
            "host",
            None,
            format!(
                "a connector host. This computer can't be one yet, because {}. {past}",
                obstacle.why()
            ),
            format!(
                "marfa{} {command}",
                connector_host::server_flags(&self.remote)
            ),
        );
    }

    fn set_up_here(&mut self, why: &str) -> Result<Runner, CliError> {
        let here = self.remote.is_local() || on_this_computer(self.remote.url());
        let awake = if here {
            String::new()
        } else {
            format!(" {} syncs only while it's awake.", self.title)
        };
        if !matches!(connector_host::linked(), Ok(Some(_))) {
            self.say(&format!("{why}{awake}"));
        }
        let wanted = SetUp {
            name: None,
            replace: false,
            service: true,
            quiet: true,
        };
        let owner = Owner {
            named: self.with.named,
            json: !self.asking,
            resume: self.with.resume,
        };
        let made = match connector_host::set_up(&wanted, (self.with.open)()?, &owner) {
            Ok(made) => made,
            Err(NotSetUp::Obstacle(obstacle)) => {
                self.blocked(&obstacle);
                return Ok(Runner::Missing);
            }
            Err(NotSetUp::Failed(error)) if connector_host::needs_owner(&error) => {
                let (words, command) = if connector_host::is_stale(&error) {
                    (
                        "a sign-in from the last fifteen minutes",
                        "login --fresh-sign-in",
                    )
                } else {
                    (
                        "a connector host, which the owner sets up in their own terminal, with MARFA_API_KEY and MARFA_NO_KEYCHAIN unset",
                        "hosts install",
                    )
                };
                let server = connector_host::server_flags(&self.remote);
                self.miss(
                    "host",
                    None,
                    words.into(),
                    format!("marfa{server} {command}"),
                );
                return Ok(Runner::Missing);
            }
            Err(NotSetUp::Failed(error)) => return Err(*error),
        };
        // Confirming it's the owner leaves a newer sign-in in the keychain.
        self.remote = (self.with.open)()?;
        let host = Held::read(&made["host"]);
        self.stopped_here = made["running"] == false;
        if made["outcome"] == "unchanged" {
            return Ok(Runner::Known(host));
        }
        self.done.push("host");
        self.say(&format!(
            "This computer now runs plugins for your Marfa, as the connector host {}.",
            printable(&host.name)
        ));
        Ok(Runner::Known(host))
    }

    /// Where Marfa doesn't hear from the host, lists what brings it back.
    fn silent(&mut self, host: &Held) -> Result<bool, CliError> {
        let read = connector_host::read_host(&self.remote, &host.id)?;
        let seen = read["last_seen_at"].as_str();
        if seen.is_some_and(heard_lately) {
            return Ok(false);
        }
        let name = printable(&host.name);
        let (words, command) = if read["linked"] == true {
            let heard = seen.map_or_else(
                || "which Marfa has never heard from".to_string(),
                |seen| format!("which Marfa last heard from at {seen}"),
            );
            (
                format!(
                    "the connector host {name}, {heard}. {} starts once it's running. On that computer, this says how to start it",
                    self.title
                ),
                "marfa hosts install".to_string(),
            )
        } else {
            (
                format!(
                    "the connector host {name}, which no computer is linked as. This makes the link that its program needs"
                ),
                format!("marfa{} hosts link {}", self.server, host.shell_word()),
            )
        };
        self.miss("host", None, words, command);
        Ok(true)
    }

    fn first_run(
        &mut self,
        host: &Held,
        connector: &Value,
        standing: &Standing,
        answer: &mut Value,
    ) -> Result<Exit, CliError> {
        let source = connector["source"].as_str().unwrap_or_default();
        let earlier = standing
            .registration
            .as_ref()
            .and_then(|held| held["last_run"]["id"].as_str());
        // A host holds back a connector that failed, one installed again included, until its owner asks for a run.
        self.remote
            .json(&plugins::act_request(&self.plugin, "run"))?;
        self.say(&format!(
            "Waiting for the first run on {}, which can take a few minutes.",
            printable(&host.name)
        ));
        let limit = crate::test_hooks::first_run(WAIT_LIMIT);
        let started = Instant::now();
        let ended = loop {
            let late = started.elapsed() >= limit;
            match self.ended_run(source, earlier, late) {
                Ok(Some(held)) => break Some(held),
                Err(error) if error.exit() != Exit::Environment => return Err(error),
                _ if late => break None,
                _ => std::thread::sleep(WAIT_STEP.min(limit)),
            }
        };
        let Some(held) = ended else {
            if self.silent(host)? {
                return self.stop(answer);
            }
            self.close(answer)?;
            self.finish(answer, |guide, _| {
                format!(
                    "{}'s first run hasn't ended yet. It goes on by itself. To see how it went, run: marfa{} connectors list",
                    guide.title, guide.server
                )
            })?;
            return Ok(Exit::Done);
        };
        let run = &held["last_run"];
        answer["run"] = run.clone();
        if run["outcome"] != "succeeded" {
            let failed = CliError::FirstRunFailed(self.failure(connector, run));
            self.close(answer)?;
            if self.with.out.json {
                self.with.out.value(answer)?;
            }
            return Err(failed);
        }
        self.done.push("run");
        let arrived = self.arrived(source, connector, &held);
        answer["run"]["arrived"] = arrived.as_ref().map_or(Value::Null, |arrived| {
            arrived
                .iter()
                .map(|(name, count)| (name.clone(), json!(count)))
                .collect::<Map<_, _>>()
                .into()
        });
        self.close(answer)?;
        let problems = held["problems"].as_object().map_or(0, Map::len);
        self.finish(answer, |guide, answer| {
            let mut said = match &arrived {
                Some(arrived) => arrived_words(arrived),
                None => answer["run"]["summary"]
                    .as_str()
                    .unwrap_or("The first run ended well")
                    .to_string(),
            };
            said.push_str(&format!(". {} now syncs by itself.", guide.title));
            if problems > 0 {
                said.push_str(&format!(
                    "\nIt also reported {problems} {}. To read {}, run: marfa{} connectors list",
                    if problems == 1 { "problem" } else { "problems" },
                    if problems == 1 { "it" } else { "them" },
                    guide.server
                ));
            }
            said
        })?;
        Ok(Exit::Done)
    }

    /// The registration once the run this command asked for has ended, or, when `late`, once any has since.
    fn ended_run(
        &self,
        source: &str,
        earlier: Option<&str>,
        late: bool,
    ) -> Result<Option<Value>, CliError> {
        // Read first: a run that answers the request is then in the registration read after it.
        let asked = earlier.is_some()
            && !late
            && !self.remote.json(&plugins::control_request(&self.plugin))?["run_requested_at"]
                .is_null();
        let Some(held) = registration(&self.remote, source)? else {
            return Ok(None);
        };
        let run = &held["last_run"];
        let new = run["id"].as_str().is_some_and(|id| Some(id) != earlier);
        // A failed run that was under way when this one was asked for says nothing of what changed since.
        Ok((new && (run["outcome"] == "succeeded" || !asked)).then_some(held))
    }

    /// How many items of each enabled kind Marfa holds from this connector since it first registered, or `None` where it cannot be told.
    fn arrived(
        &self,
        source: &str,
        connector: &Value,
        registration: &Value,
    ) -> Option<Vec<(String, u64)>> {
        let since = registration["registered_at"].as_str()?;
        let mapping = self
            .remote
            .json(&plugins::mapping_request(&self.plugin))
            .ok()?;
        let kinds: Vec<(&str, &str)> = connector["kinds"]
            .as_array()?
            .iter()
            .filter_map(|kind| kind["name"].as_str())
            .map(|name| (name, &mapping["kinds"][name]))
            .filter(|(_, mapped)| mapped["enabled"] == true)
            .map(|(name, mapped)| Some((name, mapped["target_type"].as_str()?)))
            .collect::<Option<_>>()?;
        let types: HashSet<&str> = kinds.iter().map(|(_, kind)| *kind).collect();
        if types.len() < kinds.len() {
            // Items don't say which kind they came as.
            return None;
        }
        let mut arrived = Vec::new();
        for kinds in kinds.chunks(TYPES_AT_ONCE) {
            // Each type is named, so one this credential cannot read is refused and not left out of the counts.
            let types: Vec<&str> = kinds.iter().map(|(_, kind)| *kind).collect();
            let counts = self
                .remote
                .json(
                    &super::items::stats_request(Some(super::items::StatsBy::Type))
                        .query("type", types.join(","))
                        .query("source", source)
                        .query("filter", format!("created_at gte \"{since}\"")),
                )
                .ok()?;
            for (name, kind) in kinds {
                let count = counts[*kind].as_u64().unwrap_or_default();
                arrived.push((name.to_string(), count));
            }
        }
        Some(arrived)
    }

    fn failure(&self, connector: &Value, run: &Value) -> String {
        let error = run["error"].as_str().unwrap_or("it gave no reason").trim();
        let mut said = format!("{}'s first run failed: {error}", self.title);
        // A connector's own words often name the command, and nobody gives a plugin the bridge's key by hand.
        if !needs_bridge(connector) && !error.contains("marfa plugins ") {
            let secrets = connector["settings"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|setting| setting["required"] == true && setting["secret"] == true)
                .filter_map(|setting| setting["name"].as_str())
                .map(|name| format!("secret {} {name}", self.plugin));
            let sign_in = connector["sign_in"]
                .is_object()
                .then(|| format!("sign-in {} --wait", self.plugin));
            let mut fixes: Vec<String> = secrets.chain(sign_in).collect();
            if fixes.is_empty() {
                fixes.push(format!("settings {}", self.plugin));
            }
            said.push_str("\nTo change what it was given, run:");
            for fix in fixes {
                said.push_str(&format!("\n  marfa{} plugins {fix}", self.server));
            }
        }
        said.push_str(&format!("\nThen run this again:\n  {}", self.again));
        said
    }

    /// Ends with what is left for the person to do.
    fn stop(&mut self, answer: &mut Value) -> Result<Exit, CliError> {
        self.close(answer)?;
        self.finish(answer, |guide, _| {
            let mut said = format!("{} isn't syncing yet. It still needs:", guide.title);
            for missing in &guide.missing {
                said.push_str(&format!("\n- {}:\n  {}", missing.words, missing.command));
            }
            said.push_str(&format!("\nThen run this again:\n  {}", guide.again));
            said
        })?;
        Ok(Exit::Unfinished)
    }

    fn close(&self, answer: &mut Value) -> Result<(), CliError> {
        answer["done"] = serde_json::to_value(&self.done)?;
        answer["missing"] = self
            .missing
            .iter()
            .map(|one| {
                json!({
                    "step": one.step,
                    "setting": one.setting,
                    "needs": one.words,
                    "command": one.command,
                })
            })
            .collect();
        Ok(())
    }

    fn finish(
        &self,
        answer: &Value,
        words: impl FnOnce(&Self, &Value) -> String,
    ) -> Result<(), CliError> {
        self.with.out.report(answer, |answer| words(self, answer))
    }
}

fn arrived_words(arrived: &[(String, u64)]) -> String {
    let mut counted: Vec<String> = arrived
        .iter()
        .filter(|(_, count)| *count > 0)
        .map(|(name, count)| {
            let name = name.replace('_', " ");
            let name = if *count == 1 {
                name
            } else {
                plural_from_label(&name)
            };
            format!("{count} {name}")
        })
        .collect();
    let last = counted.pop();
    match (counted.is_empty(), last) {
        (_, None) => "Nothing new arrived".into(),
        (true, Some(only)) => format!("{only} arrived"),
        (false, Some(last)) => format!("{} and {last} arrived", counted.join(", ")),
    }
}

fn heard_lately(seen: &str) -> bool {
    let since = crate::auth::now_seconds().saturating_sub(HEARD_WITHIN.as_secs()) as i64;
    marfa_rules::time::epoch_ms(seen).is_some_and(|seen| seen / 1000 >= since)
}

fn on_this_computer(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|url| marfa_telemetry::host::is_loopback(&url))
        || crate::server::serving(url).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_arrived_is_counted_in_the_plugin_s_own_names() {
        for (arrived, words) in [
            (&[("task", 0)][..], "Nothing new arrived"),
            (&[("task", 1)], "1 task arrived"),
            (&[("list", 2), ("task", 42)], "2 lists and 42 tasks arrived"),
            (
                &[("file_image", 3), ("entry", 2), ("issue", 0), ("list", 1)],
                "3 file images, 2 entries and 1 list arrived",
            ),
        ] {
            let arrived: Vec<_> = arrived
                .iter()
                .map(|(name, n)| (name.to_string(), *n))
                .collect();
            assert_eq!(arrived_words(&arrived), words);
        }
    }
}
