//! The steps of a plugin that reads a Mac's own apps through the Apple bridge: this Mac's own host, the bridge, its permissions and its approval of the plugin.

use std::io::BufRead;
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use super::{Guide, Held, Runner, Standing};
use crate::commands::apple_bridge::{
    self, Asked, Bridge, GRANTED, KEY_REFUSED, KEY_SETTING, Known, RESTRICTED, Status, TurnedOn,
    UNKNOWN,
};
use crate::commands::{connector_host, hosts, plugins};
use crate::error::CliError;
use crate::held_signals::HeldSignals;
use crate::output::printable;
use crate::remote::Remote;

const ANSWER_LIMIT: Duration = Duration::from_secs(10 * 60);
const CHECKED_WITHIN: Duration = Duration::from_secs(20);
const LOOK_STEP: Duration = Duration::from_secs(1);
// A grant makes the bridge start again, and until it has it takes no request.
const ASK_TRIES: u32 = 3;
const ASK_AGAIN_WITHIN: Duration = Duration::from_secs(60);
const FULL_DISK_ACCESS: &str = "full-disk-access";
// The page's own identifier, in macOS 27's LoginItems.appex.
const LOGIN_ITEMS: &str = "x-apple.systempreferences:com.apple.LoginItems-Settings.extension";

pub fn needs_bridge(connector: &Value) -> bool {
    connector["settings"]
        .as_array()
        .is_some_and(|settings| settings.iter().any(|one| one["name"] == KEY_SETTING))
}

/// Refuses an install of a plugin that another computer's host runs, whose key only the bridge there takes.
pub fn refuse_elsewhere(
    remote: &Remote,
    bundle: &Value,
    standing: &Standing,
) -> Result<(), CliError> {
    let Some(assigned) = standing.host.as_deref() else {
        return Ok(());
    };
    if connector_host::linked()?.is_some_and(|linked| linked.id == assigned) {
        return Ok(());
    }
    let plugin = bundle["name"].as_str().unwrap_or_default();
    let title = printable(bundle["title"].as_str().unwrap_or(plugin));
    Err(elsewhere(
        remote,
        plugin,
        &title,
        assigned,
        " Nothing was changed.",
    )?)
}

fn elsewhere(
    remote: &Remote,
    plugin: &str,
    title: &str,
    assigned: &str,
    unchanged: &str,
) -> Result<CliError, CliError> {
    let name = hosts::all(remote)?
        .into_iter()
        .find(|host| host.id == assigned)
        .map_or_else(|| assigned.to_string(), |host| host.name);
    let marfa = format!("marfa{}", crate::hint::server_words(std::env::args_os()));
    let mut hint =
        format!("To only update the plugin, run: {marfa} plugins install {plugin} --no-setup");
    if apple_bridge::cannot_run()?.is_none() {
        hint.push_str(&format!(
            "\nTo move it to this Mac, run these, with the name of this Mac's own host at the end:\n  {marfa} hosts install\n  {marfa} plugins assign {plugin} --none\n  {marfa} plugins install {plugin} --host <host>"
        ));
    }
    Ok(CliError::AppleBridge(format!(
        "{title} already runs on the connector host {}, and its key works only with the Apple bridge there.{unchanged}",
        printable(&name)
    ))
    .with(&hint))
}

enum Answer {
    Granted,
    Skipped,
    Missing,
}

enum Typed {
    Nothing,
    Return,
    Gone,
}

impl Guide<'_> {
    /// This Mac as the plugin's host, and no other computer's. Nothing is changed before it answers.
    pub(super) fn this_mac(
        &self,
        chosen: Option<Held>,
        assigned: Option<&str>,
    ) -> Result<Runner, CliError> {
        if let Some(why) = apple_bridge::cannot_run()? {
            return Err(CliError::AppleBridge(format!(
                "{} needs {}, and {why}. Nothing was changed.\nOn such a Mac, run: marfa plugins install {}",
                self.title,
                apple_bridge::needs(),
                self.plugin
            )));
        }
        let linked = connector_host::linked()?;
        let obstacle = connector_host::obstacle(&self.remote)?;
        let here = linked.filter(|_| obstacle.is_none()).map(|host| host.id);
        if let Some(assigned) = assigned
            && here.as_deref() != Some(assigned)
        {
            let unchanged = " Nothing was changed.";
            return Err(elsewhere(
                &self.remote,
                &self.plugin,
                &self.title,
                assigned,
                unchanged,
            )?);
        }
        if let Some(host) = chosen
            && here.as_ref() != Some(&host.id)
        {
            return Err(CliError::Usage(format!(
                "{} reads the apps of the Mac it runs on, so this Mac's own connector host runs it, and {} is not this Mac's. Nothing was changed.",
                self.title,
                printable(&host.name)
            ))
            .with(&format!(
                "To set it up on this Mac, run: marfa{} plugins install {}",
                self.server, self.plugin
            )));
        }
        Ok(Runner::Here(obstacle))
    }

    /// Ends with the bridge's key for the plugin in Marfa, or with what only the person can do listed as missing.
    pub(super) fn bridge(
        &mut self,
        host: &Held,
        settings: &Value,
        standing: &Standing,
    ) -> Result<(), CliError> {
        let bridge = self.installed_bridge()?;
        if self.turned_on(&bridge)? {
            self.permissions(&bridge)?;
        }
        self.approval(&bridge, host, settings, standing)
    }

    fn installed_bridge(&mut self) -> Result<Bridge, CliError> {
        let mut installed = false;
        loop {
            let held = connector_host::bridge(|| {
                self.say("Updating the connector host on this Mac, which is too old to install the Apple bridge.");
            })?;
            if let Some(held) = held.as_ref().filter(|held| held.service.is_some()) {
                let bridge = Bridge::of(held);
                if bridge.status()?.plugin(&self.plugin).is_some() {
                    return Ok(bridge);
                }
            }
            if installed {
                return Err(CliError::AppleBridge(format!(
                    "the newest Apple bridge can't serve {} yet",
                    self.title
                )));
            }
            self.say(&format!(
                "{} the Apple bridge, which {} reads this Mac's apps through. This can take a few minutes.",
                if held.is_some() { "Updating" } else { "Installing" },
                self.title
            ));
            connector_host::install_bridge()?;
            self.done.push("bridge");
            installed = true;
        }
    }

    fn turned_on(&mut self, bridge: &Bridge) -> Result<bool, CliError> {
        if bridge.status()?.is_on() {
            return Ok(true);
        }
        self.say("Turning on the Apple bridge.");
        match bridge.turn_on()? {
            TurnedOn::Yes => {
                if !self.done.contains(&"bridge") {
                    self.done.push("bridge");
                }
                Ok(true)
            }
            TurnedOn::OnlyByPerson => {
                self.miss(
                    "bridge",
                    None,
                    "the Apple bridge, which is turned off in System Settings > General > Login Items. Only you can turn it on, and this opens the page".into(),
                    format!("open {LOGIN_ITEMS}"),
                );
                Ok(false)
            }
        }
    }

    fn known(&self, status: &Status) -> Result<Known, CliError> {
        status.plugin(&self.plugin).cloned().ok_or_else(|| {
            CliError::AppleBridge(format!("the Apple bridge no longer knows {}", self.title))
        })
    }

    fn permissions(&mut self, bridge: &Bridge) -> Result<(), CliError> {
        let limit = crate::test_hooks::permission_wait(CHECKED_WITHIN);
        let started = Instant::now();
        let status = loop {
            let status = bridge.status()?;
            if status.has_checked() || started.elapsed() >= limit {
                break status;
            }
            std::thread::sleep(LOOK_STEP.min(limit));
        };
        let plugin = self.known(&status)?;
        let app = printable(&plugin.app);
        let reads = plugin.read_needs.iter().map(|name| (name, true));
        let changes = plugin.change_needs.iter().map(|name| (name, false));
        let mut answering = self.asking;
        for (permission, reads) in reads.chain(changes) {
            let state = status.state(permission);
            if state == GRANTED {
                continue;
            }
            let answer = if state == RESTRICTED {
                if reads {
                    Answer::Missing
                } else {
                    Answer::Skipped
                }
            } else if answering {
                self.wait_for(bridge, permission, &app, reads)?
            } else {
                Answer::Missing
            };
            let name = words(permission);
            match answer {
                Answer::Granted => {
                    self.say(&format!("{name} is allowed."));
                    if !self.done.contains(&"permissions") {
                        self.done.push("permissions");
                    }
                }
                Answer::Skipped => {
                    let why = if state == RESTRICTED {
                        format!("This Mac's settings or a profile don't allow {name}, so")
                    } else {
                        format!("Without {name},")
                    };
                    self.say(&format!(
                        "{why} {} only reads {app}. To allow it later, run: {}",
                        self.title,
                        bridge.command(&format!("allow {permission}"))
                    ));
                    break;
                }
                Answer::Missing => {
                    answering = false;
                    self.miss_permission(bridge, permission, state, &app, reads);
                }
            }
        }
        Ok(())
    }

    fn miss_permission(
        &mut self,
        bridge: &Bridge,
        permission: &str,
        state: &str,
        app: &str,
        reads: bool,
    ) {
        let stands = match state {
            RESTRICTED => " This Mac's settings or a profile don't allow it.",
            UNKNOWN => " The bridge can't tell yet whether it has it.",
            "denied" | "addOnly" => {
                " It's turned off in System Settings > Privacy & Security, where you turn it on."
            }
            _ => "",
        };
        let skipped = if reads {
            String::new()
        } else {
            format!(
                " To have {} only read, run `{}` at a terminal and press Return when it asks for this.",
                self.title, self.again
            )
        };
        self.miss(
            "permission",
            None,
            format!(
                "the permission {}, to {} {app}, which only you can give, on this Mac's screen.{stands}{skipped} This asks for it",
                words(permission),
                does(reads)
            ),
            bridge.command(&format!("allow {permission}")),
        );
    }

    fn wait_for(
        &self,
        bridge: &Bridge,
        permission: &str,
        app: &str,
        reads: bool,
    ) -> Result<Answer, CliError> {
        let name = words(permission);
        let password = if permission == FULL_DISK_ACCESS {
            " Turning it on asks for this Mac's password or Touch ID."
        } else {
            ""
        };
        let without = if reads {
            String::new()
        } else {
            format!(
                " To go on without it, press Return: {} then only reads {app}.",
                self.title
            )
        };
        self.say(&format!(
            "To {} {app}, {} needs the permission {name}.{password}{without}",
            does(reads),
            self.title
        ));
        forget_typed();
        let limit = crate::test_hooks::permission_wait(ANSWER_LIMIT);
        let started = Instant::now();
        let mut asking = None;
        let mut asked_at = started;
        let mut tries = 0;
        let (mut guided, mut told, mut complained) = (false, false, false);
        loop {
            let late = started.elapsed() >= limit;
            let status = match bridge.status() {
                Ok(status) => Some(status),
                Err(error) if late => return Err(error),
                Err(_) => None,
            };
            let state = status.as_ref().map_or(UNKNOWN, |now| now.state(permission));
            if state == GRANTED {
                return Ok(Answer::Granted);
            }
            if late {
                return Ok(Answer::Missing);
            }
            if asking.is_none() && status.as_ref().is_some_and(|now| now.running) {
                asking = Some(bridge.allow(permission)?);
                asked_at = Instant::now();
                tries += 1;
            }
            let mut again = false;
            if let Some(asked) = &mut asking {
                if !guided && let Some(line) = asked.guidance() {
                    self.say(&printable(&line));
                    guided = true;
                }
                match asked.ended()? {
                    Asked::Waiting => {}
                    Asked::Granted => return Ok(Answer::Granted),
                    Asked::Answered => {
                        // Full Disk Access reads as denied until it's given.
                        let off =
                            matches!(state, "denied" | "addOnly") && permission != FULL_DISK_ACCESS;
                        if off && !told {
                            let page = status.as_ref().and_then(|now| now.page(permission));
                            self.say(&turned_off(&name, page));
                            told = true;
                        }
                    }
                    Asked::Failed(_)
                        if tries < ASK_TRIES && asked_at.elapsed() < ASK_AGAIN_WITHIN =>
                    {
                        again = true;
                    }
                    Asked::Failed(why) if !complained => {
                        self.say(&format!(
                            "The Apple bridge couldn't ask for it: {}",
                            printable(&why)
                        ));
                        complained = true;
                    }
                    Asked::Failed(_) => {}
                }
            }
            if again {
                asking = None;
            }
            match typed_within(LOOK_STEP.min(limit))? {
                Typed::Nothing => {}
                Typed::Gone => return Ok(Answer::Missing),
                Typed::Return if !reads => return Ok(Answer::Skipped),
                Typed::Return => self.say(&format!(
                    "{} can't read {app} without it. To stop here, press Ctrl-C.",
                    self.title
                )),
            }
        }
    }

    fn approval(
        &mut self,
        bridge: &Bridge,
        host: &Held,
        settings: &Value,
        standing: &Standing,
    ) -> Result<(), CliError> {
        let plugin = self.known(&bridge.status()?)?;
        let held = settings["settings"].as_array().is_some_and(|all| {
            all.iter()
                .any(|one| one["name"] == KEY_SETTING && one["set"] == true)
        });
        let last_run = standing.registration.as_ref().map(|held| &held["last_run"]);
        if plugin.approved && held && !last_run.is_some_and(|run| refused_since(run, &plugin)) {
            return Ok(());
        }
        // Held so that a stop never comes between the new key and Marfa.
        let signals = HeldSignals::hold();
        let now = self.remote.json(&plugins::get_request(&self.plugin))?;
        if let Some(other) = now["connector_host"].as_str().filter(|id| *id != host.id) {
            return Err(elsewhere(
                &self.remote,
                &self.plugin,
                &self.title,
                other,
                "",
            )?);
        }
        let key = bridge.approve(&self.plugin)?;
        let body = Value::Object(Map::from_iter([(KEY_SETTING.to_string(), key.into())]));
        if let Err(error) = self
            .remote
            .json(&plugins::update_settings_request(&self.plugin, body))
        {
            // Marfa may hold an older key, which the next run would take for this one.
            bridge.revoke(&self.plugin);
            return Err(error.with(&format!(
                "The Apple bridge approved {}, but Marfa didn't take its key. The next run approves it again.",
                self.title
            )));
        }
        drop(signals);
        self.say(&format!(
            "The Apple bridge approved {}, and Marfa has its key.",
            self.title
        ));
        self.done.push("approval");
        Ok(())
    }
}

fn refused_since(run: &Value, plugin: &Known) -> bool {
    let at = |time: Option<&str>| time.and_then(marfa_rules::time::epoch_ms);
    let refused = run["outcome"] == "failed"
        && run["error"]
            .as_str()
            .is_some_and(|error| error.contains(KEY_REFUSED));
    refused && at(run["finished_at"].as_str()) > at(plugin.approved_at.as_deref())
}

fn does(reads: bool) -> &'static str {
    if reads { "read" } else { "make changes in" }
}

fn turned_off(name: &str, page: Option<&str>) -> String {
    let open = page.map_or_else(String::new, |page| {
        format!(
            " To open the page, run this in another window: open {}",
            crate::hint::shell_word(&printable(page))
        )
    });
    format!(
        "{name} is turned off for the Apple bridge. Turn it on in System Settings > Privacy & Security.{open}"
    )
}

/// The bridge's name for a permission as macOS writes one.
fn words(permission: &str) -> String {
    let words: Vec<String> = permission
        .split('-')
        .map(|word| {
            let mut letters = word.chars();
            letters.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(letters).collect()
            })
        })
        .collect();
    printable(&words.join(" "))
}

fn forget_typed() {
    // SAFETY: the call only names a descriptor.
    unsafe { libc::tcflush(libc::STDIN_FILENO, libc::TCIFLUSH) };
}

fn typed_within(step: Duration) -> std::io::Result<Typed> {
    let mut input = libc::pollfd {
        fd: libc::STDIN_FILENO,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: `input` is one entry and lives through the call.
    let ready = unsafe { libc::poll(&mut input, 1, step.as_millis() as libc::c_int) };
    if ready <= 0 {
        return Ok(Typed::Nothing);
    }
    let mut line = String::new();
    Ok(match std::io::stdin().lock().read_line(&mut line)? {
        0 => Typed::Gone,
        _ => Typed::Return,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn known(approved_at: &str) -> Known {
        serde_json::from_value(json!({
            "name": "a-plugin", "app": "An app", "approved": true, "approvedAt": approved_at,
            "readNeeds": [], "changeNeeds": [],
        }))
        .unwrap()
    }

    #[test]
    fn a_key_is_refused_only_by_a_run_that_came_after_its_approval() {
        let run = |outcome: &str, error: &str| json!({ "outcome": outcome, "error": error, "finished_at": "2027-01-02T10:00:00.000Z" });
        let refused = run("failed", "Run `apple-bridge approve a-plugin | marfa …`.");
        assert!(refused_since(&refused, &known("2027-01-02T09:59:00Z")));
        assert!(!refused_since(&refused, &known("2027-01-02T10:01:00Z")));
        let others = [run("failed", "The bridge isn't running"), Value::Null];
        for other in others {
            assert!(!refused_since(&other, &known("2027-01-02T09:59:00Z")));
        }
    }

    #[test]
    fn a_permission_is_named_as_macos_writes_it() {
        assert_eq!(words("full-disk-access"), "Full Disk Access");
        assert_eq!(words("calendar"), "Calendar");
    }
}
