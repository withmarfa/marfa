use clap::Subcommand;
use serde_json::{Value, json};

use super::connector_host::{self, Owner, SetUp};
use crate::error::CliError;
use crate::output::Printer;
use crate::remote::request::Request;
use crate::remote::{Named, Remote};
use crate::server::prompt::Prompter;

#[derive(Debug, Subcommand)]
pub enum HostsCommand {
    /// Set up the connector host on this computer, so that it runs connectors for the Marfa this command is signed in to, which may be on another computer. It checks GitHub's proof of the newest plugins release, makes the host, installs and links its program, starts it and waits until Marfa hears from it. When this computer already has a host for this Marfa, it says which and changes nothing, and exits 1 if the host's program isn't running, unless you set it up with `--no-service`. Requires `connectors.manage` and a sign-in from the last fifteen minutes, which it asks for in the browser, or the private local command (`--socket`).
    Install {
        /// The name people see for the host. Defaults to this computer's name.
        name: Option<String>,
        /// Replace a link this computer's program already holds. That deletes every connector's key and code on this computer.
        #[arg(long)]
        replace: bool,
        /// Install no service, where you run `marfa-connector-host run` under a supervisor of your own.
        #[arg(long)]
        no_service: bool,
    },
    /// Make a connector host, a machine that runs connectors, and print its one-time link, for a host on another computer: `marfa hosts install` sets one up on this computer. Give the link to the host program once, within 15 minutes. Requires `connectors.manage` and a sign-in from the last fifteen minutes, or the private local command (`--socket`).
    Add {
        /// The name people see for the host, such as the machine's.
        name: String,
    },
    /// Every connector host, with the connectors assigned to each. Requires `connectors.manage`.
    List,
    /// One connector host, with the connectors assigned to it. Requires `connectors.manage`.
    Get {
        /// The host's ID or name.
        host: String,
    },
    /// Make a fresh one-time link for a host, to move it to another computer: `marfa hosts install` sets one up on this computer. Redeeming it revokes the host's key. Requires `connectors.manage` and a sign-in from the last fifteen minutes, or the private local command (`--socket`).
    Link {
        /// The host's ID or name.
        host: String,
    },
    /// Remove a host: revoke its key and every connector key it minted, and assign its connectors to no host. When the host is the one on this computer, a terminal also offers to remove its program. Requires `connectors.manage`.
    Remove {
        /// The host's ID or name.
        host: String,
        /// Also remove the host's program, its files and its service from this computer, asking nothing. Refused for a host on another computer.
        #[arg(long)]
        uninstall: bool,
    },
}

pub fn list_request() -> Request {
    Request::get(&["connector-hosts"])
}

fn is_id(word: &str) -> bool {
    marfa_rules::validation::id("host", word).is_ok()
}

fn listed(remote: &Remote) -> Result<Vec<Value>, CliError> {
    let answer = remote.json(&list_request())?;
    Ok(answer["data"].as_array().cloned().unwrap_or_default())
}

fn one_named<'a>(hosts: &'a [Value], name: &str) -> Result<&'a Value, CliError> {
    let named: Vec<&Value> = hosts
        .iter()
        .filter(|held| held["name"].as_str() == Some(name.trim()))
        .collect();
    match named[..] {
        [host] => Ok(host),
        [] => Err(CliError::Invalid(format!(
            "no connector host is named {name}; `marfa hosts list` shows them"
        ))),
        _ => Err(CliError::Invalid(format!(
            "{} connector hosts are named {name}; name one by its ID",
            named.len()
        ))),
    }
}

fn id_of(host: &Value) -> String {
    host["id"].as_str().unwrap_or_default().to_string()
}

pub fn resolve(remote: &Remote, host: &str) -> Result<String, CliError> {
    if is_id(host) {
        return Ok(host.to_string());
    }
    Ok(id_of(one_named(&listed(remote)?, host)?))
}

pub struct Held {
    pub id: String,
    pub name: String,
}

impl Held {
    pub fn read(host: &Value) -> Held {
        Held {
            id: id_of(host),
            name: host["name"].as_str().unwrap_or_default().to_string(),
        }
    }

    // The ID stands in for a name a shell cannot take as typed, or that clap would read as a flag.
    pub fn shell_word(&self) -> String {
        let name = &self.name;
        if name.is_empty() || name.starts_with('-') || name.chars().any(crate::output::needs_escape)
        {
            self.id.clone()
        } else {
            crate::hint::shell_word(name)
        }
    }
}

// Unlike `resolve`, refuses an ID the instance holds no host under.
pub fn find(remote: &Remote, host: &str) -> Result<Held, CliError> {
    let hosts = listed(remote)?;
    let found = if is_id(host) {
        hosts
            .iter()
            .find(|held| held["id"].as_str() == Some(host))
            .ok_or_else(|| {
                CliError::Invalid(format!(
                    "no connector host has the ID {host}; `marfa hosts list` shows them"
                ))
            })?
    } else {
        one_named(&hosts, host)?
    };
    Ok(Held::read(found))
}

pub fn all(remote: &Remote) -> Result<Vec<Held>, CliError> {
    Ok(listed(remote)?.iter().map(Held::read).collect())
}

// An ID stays where the hosts cannot be read, as with a key without `connectors.manage`.
pub fn name_in_place<'a>(remote: &Remote, ids: impl Iterator<Item = &'a mut Value>) {
    let ids: Vec<&mut Value> = ids.filter(|id| id.is_string()).collect();
    if ids.is_empty() {
        return;
    }
    let Ok(hosts) = all(remote) else { return };
    for id in ids {
        if let Some(host) = hosts.iter().find(|host| id.as_str() == Some(&host.id)) {
            *id = Value::String(host.name.clone());
        }
    }
}

pub fn run(
    command: HostsCommand,
    remote: Remote,
    named: &Named,
    out: &Printer,
    resume: &dyn Fn(&str),
) -> Result<(), CliError> {
    if let HostsCommand::Install {
        name,
        replace,
        no_service,
    } = command
    {
        let wanted = SetUp {
            name: name.as_deref(),
            replace,
            service: !no_service,
            quiet: false,
        };
        let owner = Owner {
            named,
            json: out.json,
            resume,
        };
        let answer = connector_host::set_up(&wanted, remote, &owner)
            .map_err(connector_host::NotSetUp::into_error)?;
        return out.report(&answer, set_up_words);
    }
    let remote = &remote;
    match command {
        HostsCommand::Install { .. } => unreachable!("answered above"),
        HostsCommand::Add { name } => {
            let answer =
                remote.json(&Request::post(&["connector-hosts"]).json(json!({ "name": name })))?;
            out.report(&answer, linked_words)
        }
        HostsCommand::List => out.value(&remote.json(&list_request())?),
        HostsCommand::Get { host } => {
            let id = resolve(remote, &host)?;
            out.value(&remote.json(&Request::get(&["connector-hosts", &id]))?)
        }
        HostsCommand::Link { host } => {
            let id = resolve(remote, &host)?;
            let answer = remote.json(&Request::post(&["connector-hosts", &id, "link"]))?;
            out.report(&answer, linked_words)
        }
        HostsCommand::Remove { host, uninstall } => remove(remote, &host, uninstall, out),
    }
}

fn remove(remote: &Remote, host: &str, uninstall: bool, out: &Printer) -> Result<(), CliError> {
    let id = resolve(remote, host)?;
    let here = connector_host::linked();
    let linked_here = match &here {
        Ok(Some(linked)) if linked.id == id => Some(linked),
        _ => None,
    };
    if uninstall && linked_here.is_none() {
        here?;
        return Err(CliError::Invalid(format!(
            "--uninstall removes this computer's program, which is not linked as the host {host}. Nothing was removed."
        )));
    }
    let doubt = match linked_here {
        Some(linked) => linked.doubt(remote, &connector_host::read_host(remote, &id)?),
        None => None,
    };
    if uninstall && let Some(doubt) = &doubt {
        return Err(CliError::Invalid(format!(
            "{doubt}. Nothing was removed. To remove the program left on this computer, run: marfa-connector-host uninstall"
        )));
    }
    let on_this_computer = linked_here.is_some() && doubt.is_none();
    let asking = on_this_computer && !out.json && crate::output::stderr_is_terminal();
    let uninstall = uninstall
        || (asking
            && Prompter::new(false).yes_no(
                "This host is on this computer. Remove its program and files too?",
                false,
            )?);
    let mut answer = remote.json(&Request::delete(&["connector-hosts", &id]))?;
    if uninstall && let Err(reason) = connector_host::uninstall() {
        return Err(CliError::ConnectorHost(format!(
            "{}, but its program is still on this computer: {reason}\nTo remove it, run: marfa-connector-host uninstall --yes",
            removed_words(&answer)
        )));
    }
    answer["program_removed"] = uninstall.into();
    out.report(&answer, |answer| {
        let said = removed_words(answer);
        if uninstall {
            format!("{said}\nremoved its program from this computer")
        } else if on_this_computer {
            format!(
                "{said}\nits program is still on this computer; to remove it, run: marfa-connector-host uninstall"
            )
        } else if let Some(doubt) = &doubt {
            format!(
                "{said}\n{doubt}; to remove the program left on this computer, run: marfa-connector-host uninstall"
            )
        } else {
            said
        }
    })
}

fn set_up_words(answer: &Value) -> String {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
    let host = format!(
        "{} ({})",
        text(&answer["host"]["name"]),
        text(&answer["host"]["id"])
    );
    let running = answer["running"] == true;
    if answer["outcome"] == "unchanged" {
        let state = if running {
            ""
        } else {
            "; it isn't running: start it under your supervisor with `marfa-connector-host run`, and see its log with `marfa-connector-host logs`"
        };
        return format!("this computer already has the host {host} for this Marfa{state}");
    }
    let release = text(&answer["release"]);
    let mut said = if running {
        format!(
            "set up the host {host} on this computer, release {release}; Marfa has heard from it"
        )
    } else {
        format!(
            "linked this computer as the host {host}, release {release}; to start it, run: marfa-connector-host run"
        )
    };
    if let Some(id) = answer["replaced"]["id"].as_str() {
        said.push_str(&format!(
            "\nit replaces the host {}, which now runs nowhere; to remove it from Marfa, run: marfa hosts remove {id}",
            text(&answer["replaced"]["name"])
        ));
    }
    said
}

fn linked_words(answer: &Value) -> String {
    let text = |value: &Value| value.as_str().unwrap_or_default().to_string();
    format!(
        "host {} ({}); give this link to the host program once, before {}:\n{}",
        text(&answer["host"]["name"]),
        text(&answer["host"]["id"]),
        text(&answer["expires_at"]),
        text(&answer["link"]),
    )
}

fn removed_words(answer: &Value) -> String {
    let keys = answer["revoked_keys"].as_u64().unwrap_or_default();
    let unassigned: Vec<&str> = answer["unassigned"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut said = format!(
        "removed host {}; revoked {keys} {}",
        answer["removed"]["name"].as_str().unwrap_or_default(),
        if keys == 1 { "key" } else { "keys" }
    );
    if !unassigned.is_empty() {
        said.push_str(&format!(
            "; these connectors now run on no host: {}",
            unassigned.join(", ")
        ));
    }
    said
}
