use clap::Subcommand;
use serde_json::{Value, json};

use crate::error::CliError;
use crate::output::Printer;
use crate::remote::Remote;
use crate::remote::request::Request;

#[derive(Debug, Subcommand)]
pub enum HostsCommand {
    /// Make a connector host, a machine that runs connectors, and print its one-time link. Give the link to the host program once, within 15 minutes. Requires `connectors.manage` and a sign-in from the last fifteen minutes, or the private local command (`--socket`).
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
    /// Make a fresh one-time link for a host, to move it to a new machine. Redeeming it revokes the host's key. Requires `connectors.manage` and a sign-in from the last fifteen minutes, or the private local command (`--socket`).
    Link {
        /// The host's ID or name.
        host: String,
    },
    /// Remove a host: revoke its key and every connector key it minted, and assign its connectors to no host. Requires `connectors.manage`.
    Remove {
        /// The host's ID or name.
        host: String,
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
    fn read(host: &Value) -> Held {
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

pub fn run(command: HostsCommand, remote: &Remote, out: &Printer) -> Result<(), CliError> {
    match command {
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
        HostsCommand::Remove { host } => {
            let id = resolve(remote, &host)?;
            let answer = remote.json(&Request::delete(&["connector-hosts", &id]))?;
            out.report(&answer, removed_words)
        }
    }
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
