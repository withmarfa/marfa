//! The steps of a plugin that reads a Mac's own apps through the Apple bridge: this Mac's own host, the bridge, its permissions and its approval of the plugin.

use std::io::BufRead;
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

use super::{Guide, Held, Runner, Standing};
use crate::commands::apple_bridge::{
    self, Asked, Bridge, GRANTED, KEY_SETTING, Known, Status, TurnedOn, UNKNOWN,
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
    Err(elsewhere(remote, plugin, &title, assigned)?)
}

fn elsewhere(
    remote: &Remote,
    plugin: &str,
    title: &str,
    assigned: &str,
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
        "{title} already runs on the connector host {}, and its key works only with the Apple bridge there. Nothing was changed.",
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
            return Err(elsewhere(
                &self.remote,
                &self.plugin,
                &self.title,
                assigned,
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
    pub(super) fn bridge(&mut self, settings: &Value) -> Result<(), CliError> {
        let bridge = self.installed_bridge()?;
        if self.turned_on(&bridge)? {
            self.permissions(&bridge)?;
        }
        self.approval(&bridge, settings)
    }

    fn installed_bridge(&mut self) -> Result<Bridge, CliError> {
        let mut installed = false;
        loop {
            let held = connector_host::bridge()?;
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
        let mut missing = Vec::new();
        for (permission, reads) in reads.chain(changes) {
            if status.state(permission) == GRANTED {
                continue;
            }
            let answer = if answering {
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
                    self.say(&format!(
                        "Without {name}, {} only reads {app}. To allow it later, run: {}",
                        self.title,
                        bridge.command(&format!("allow {permission}"))
                    ));
                    break;
                }
                Answer::Missing => {
                    answering = false;
                    missing.push((permission, reads));
                }
            }
        }
        if !missing.is_empty() {
            let status = bridge.status()?;
            for (permission, reads) in missing {
                self.miss_permission(bridge, permission, &status, &app, reads);
            }
        }
        Ok(())
    }

    fn miss_permission(
        &mut self,
        bridge: &Bridge,
        permission: &str,
        status: &Status,
        app: &str,
        reads: bool,
    ) {
        let state = status.state(permission);
        if state == GRANTED {
            return;
        }
        let allow = || bridge.command(&format!("allow {permission}"));
        let (stands, command) = if turned_off(permission, state) {
            // macOS asks for it once only.
            (
                "It's turned off in System Settings > Privacy & Security, and this opens the page",
                status.page(permission).map_or_else(allow, open),
            )
        } else if state == UNKNOWN {
            (
                "The bridge can't tell yet whether it has it. This asks for it",
                allow(),
            )
        } else {
            ("This asks for it", allow())
        };
        let skip = if reads {
            ""
        } else {
            " To go on without it, press Return when the install asks for it at a terminal."
        };
        self.miss(
            "permission",
            None,
            format!(
                "the permission {}, to {} {app}, which only you can give, on this Mac's screen.{skip} {stands}",
                words(permission),
                does(reads),
            ),
            command,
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
        let without = if reads {
            String::new()
        } else {
            format!(
                " To go on without it, press Return: {} then only reads {app}.",
                self.title
            )
        };
        self.say(&format!(
            "To {} {app}, {} needs the permission {name}.{without}",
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
                    if permission == FULL_DISK_ACCESS {
                        self.say("In the list, turn on Marfa Apple Bridge. If macOS offers Quit & Reopen, choose it. Turning it on asks for this Mac's password or Touch ID.");
                    }
                    guided = true;
                }
                if guided && !told && turned_off(permission, state) {
                    let page = status.as_ref().and_then(|now| now.page(permission));
                    let open = page.map_or_else(String::new, |page| {
                        format!(
                            " To open the page, run this in another window: {}",
                            open(page)
                        )
                    });
                    self.say(&format!(
                        "{name} is turned off for Marfa Apple Bridge. Turn it on in System Settings > Privacy & Security.{open}"
                    ));
                    told = true;
                }
                match asked.ended()? {
                    Asked::Waiting => {}
                    Asked::Granted => return Ok(Answer::Granted),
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

    fn approval(&mut self, bridge: &Bridge, settings: &Value) -> Result<(), CliError> {
        let plugin = self.known(&bridge.status()?)?;
        let held = settings["settings"].as_array().is_some_and(|all| {
            all.iter()
                .any(|one| one["name"] == KEY_SETTING && one["set"] == true)
        });
        if plugin.approved && held {
            return Ok(());
        }
        // Held so that a stop never comes between the new key and Marfa.
        let signals = HeldSignals::hold();
        let key = bridge.approve(&self.plugin)?;
        let body = Value::Object(Map::from_iter([(KEY_SETTING.to_string(), key.into())]));
        if let Err(error) = self
            .remote
            .json(&plugins::update_settings_request(&self.plugin, body))
        {
            return Err(error.with(&format!(
                "Marfa didn't take the key that the Apple bridge made for {}.",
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

fn does(reads: bool) -> &'static str {
    if reads { "read" } else { "make changes in" }
}

fn turned_off(permission: &str, state: &str) -> bool {
    // Full Disk Access reads as denied until it's given.
    matches!(state, "denied" | "addOnly") && permission != FULL_DISK_ACCESS
}

fn open(page: &str) -> String {
    format!("open {}", crate::hint::shell_word(&printable(page)))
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

    #[test]
    fn a_permission_is_named_as_macos_writes_it() {
        assert_eq!(words("full-disk-access"), "Full Disk Access");
        assert_eq!(words("calendar"), "Calendar");
    }
}
