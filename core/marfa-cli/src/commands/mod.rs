pub mod apple_bridge;
pub mod apps;
pub mod attention;
pub mod audit;
pub mod backups;
pub mod blobs;
pub mod cloud;
pub mod config;
pub mod connector_host;
pub mod connectors;
pub mod docs;
pub mod duplicate;
pub mod edge_types;
pub mod edges;
pub mod ending;
pub mod events;
pub mod export;
pub mod extensions;
pub mod first_run;
pub mod folders;
pub mod hosts;
pub mod housekeeping;
pub mod items;
pub mod keys;
pub mod login;
pub mod logout;
pub mod metrics;
pub mod operations;
pub mod overview;
pub mod owner;
mod owner_file;
pub mod owner_passkeys;
pub mod plugins;
pub mod profile;
pub mod restore;
pub mod rows;
pub mod said;
pub mod search;
pub mod sign_ins;
pub mod sources;
pub mod status;
pub mod tables;
pub mod tags;
pub mod transfer;
pub mod transfers;
pub mod types;
pub mod update;
pub mod views;
pub mod webhooks;
pub mod whoami;

use std::io::Read;
use std::path::PathBuf;

use clap::{Args, ValueEnum};
use marfa_rules::filter;
use serde_json::{Map, Value};

use crate::error::CliError;
use crate::output::Printer;
use crate::remote::Remote;
use crate::remote::request::Request;

/// What a server may hand to the system's opener: one address in a scheme the command expects, with nothing in it to hide or split it.
pub(crate) fn is_link(link: &str, schemes: &[&str]) -> bool {
    url::Url::parse(link).is_ok_and(|parsed| schemes.contains(&parsed.scheme()))
        && !link
            .chars()
            .any(|c| c.is_whitespace() || crate::output::needs_escape(c))
}

pub(crate) const WEB: &[&str] = &["http", "https"];

/// Reads items for a table with each one's `display`, which holds the name Marfa gives it. A server that does not know the value refuses it and is asked again without, and [`crate::output::named`] names the items.
fn displayed(
    remote: &Remote,
    request: &Request,
    all: bool,
    out: &Printer,
) -> Result<Value, CliError> {
    if !out.json {
        match remote.pages(&request.clone().displaying(), all) {
            Err(CliError::Refused {
                status: 400, code, ..
            }) if code == "validation_error" => {}
            answered => return answered,
        }
    }
    remote.pages(request, all)
}

pub(crate) fn open_link(link: &str) -> bool {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(opener)
        .arg(link)
        .status()
        .is_ok_and(|status| status.success())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum TierFilter {
    Library,
    Feed,
    All,
}

impl TierFilter {
    pub fn as_str(self) -> &'static str {
        match self {
            TierFilter::Library => "library",
            TierFilter::Feed => "feed",
            TierFilter::All => "all",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum StateFilter {
    Active,
    Archived,
    Trashed,
    Revoked,
    Any,
}

impl StateFilter {
    pub fn as_str(self) -> &'static str {
        match self {
            StateFilter::Active => "active",
            StateFilter::Archived => "archived",
            StateFilter::Trashed => "trashed",
            StateFilter::Revoked => "revoked",
            StateFilter::Any => "any",
        }
    }
}

pub fn state_list(states: &[StateFilter]) -> Result<Option<String>, CliError> {
    if states.len() > 1 && states.contains(&StateFilter::Any) {
        return Err(CliError::Usage(
            "--state takes `any` alone: it already answers every state, so give it without the others, or name the states you want".into(),
        ));
    }
    Ok((!states.is_empty()).then(|| {
        states
            .iter()
            .map(|state| state.as_str())
            .collect::<Vec<_>>()
            .join(",")
    }))
}

#[derive(Debug, Default, Args)]
pub struct PageArgs {
    /// How many at most.
    #[arg(long)]
    pub limit: Option<u32>,
    /// The cursor the previous page answered with.
    #[arg(long)]
    pub cursor: Option<String>,
    /// Read every page, one after another, and print them as one answer.
    /// `--limit` is then the size of each page.
    #[arg(long, conflicts_with = "cursor")]
    pub all: bool,
}

#[derive(Debug, Default, Args)]
pub struct BodySource {
    /// A file holding the JSON body; `-` reads stdin.
    #[arg(
        long,
        value_name = "PATH",
        conflicts_with = "body",
        required_unless_present = "body"
    )]
    pub file: Option<PathBuf>,
    /// The JSON body inline.
    #[arg(long, value_name = "JSON")]
    pub body: Option<String>,
}

impl BodySource {
    pub fn read(&self) -> Result<Value, CliError> {
        let text = match (&self.file, &self.body) {
            (Some(path), _) => read_text(path)?,
            (None, Some(body)) => body.clone(),
            (None, None) => {
                return Err(CliError::Invalid(
                    "a body is needed: --file PATH, --file - for stdin, or --body JSON".into(),
                ));
            }
        };
        marfa_core::refuse_inexact_integers(&text)?;
        serde_json::from_str(&text)
            .map_err(|error| CliError::Invalid(format!("the body is not JSON: {error}")))
    }
}

pub fn read_text(path: &PathBuf) -> Result<String, CliError> {
    if path.as_os_str() == "-" {
        let mut text = String::new();
        std::io::stdin().read_to_string(&mut text)?;
        return Ok(text);
    }
    std::fs::read_to_string(path)
        .map_err(|error| CliError::Invalid(format!("cannot read {}: {error}", path.display())))
}

#[derive(Debug, Default, Args)]
pub struct PropertyArgs {
    /// The properties, as a JSON object.
    #[arg(long, value_name = "JSON")]
    pub properties: Option<String>,
    /// One property as key=value, repeatable. The value is read as the field's
    /// kind, which the CLI looks up on the server: a whole number, a number,
    /// true or false, or JSON for an object or a list. A field the type does
    /// not name is sent as text.
    #[arg(long = "prop", value_name = "KEY=VALUE")]
    pub props: Vec<String>,
}

impl PropertyArgs {
    pub fn is_empty(&self) -> bool {
        self.properties.is_none() && self.props.is_empty()
    }

    pub fn read(
        &self,
        fields: Option<&Map<String, Value>>,
    ) -> Result<Map<String, Value>, CliError> {
        let mut map = match &self.properties {
            Some(text) => object(text, "--properties")?,
            None => Map::new(),
        };
        for pair in &self.props {
            let Some((key, value)) = pair.split_once('=') else {
                return Err(CliError::Invalid(format!(
                    "--prop takes key=value, not {pair:?}"
                )));
            };
            if map.contains_key(key) {
                return Err(CliError::Invalid(format!(
                    "the property {key:?} was given both in --properties and as --prop"
                )));
            }
            let kind = fields
                .and_then(|fields| fields.get(key))
                .and_then(|field| field.get("type"))
                .and_then(Value::as_str);
            map.insert(key.to_string(), prop_value(key, value, kind)?);
        }
        Ok(map)
    }
}

pub fn prop_value(key: &str, text: &str, kind: Option<&str>) -> Result<Value, CliError> {
    let refuse = |kind: &str, wanted: &str| {
        CliError::Invalid(format!(
            "--prop {key}={text}: the field {key} is {kind}, and {text:?} is not {wanted}"
        ))
    };
    match kind {
        Some("integer") => text
            .parse::<i64>()
            .map(Value::from)
            .map_err(|_| refuse("an integer", "a whole number")),
        Some("number") => match text.parse::<i64>() {
            Ok(whole) => Ok(Value::from(whole)),
            Err(_) => text
                .parse::<f64>()
                .ok()
                .and_then(serde_json::Number::from_f64)
                .map(Value::Number)
                .ok_or_else(|| refuse("a number", "a number")),
        },
        Some("boolean") => match text {
            "true" => Ok(Value::Bool(true)),
            "false" => Ok(Value::Bool(false)),
            _ => Err(refuse("a boolean", "true or false")),
        },
        Some(kind @ ("object" | "array")) => {
            marfa_core::refuse_inexact_integers(text)?;
            match (kind, serde_json::from_str::<Value>(text)) {
                ("object", Ok(value @ Value::Object(_))) => Ok(value),
                ("array", Ok(value @ Value::Array(_))) => Ok(value),
                _ => Err(refuse(
                    if kind == "object" {
                        "an object"
                    } else {
                        "a list"
                    },
                    if kind == "object" {
                        "a JSON object"
                    } else {
                        "a JSON list"
                    },
                )),
            }
        }
        _ => Ok(Value::String(text.to_string())),
    }
}

pub fn object(text: &str, flag: &str) -> Result<Map<String, Value>, CliError> {
    marfa_core::refuse_inexact_integers(text)?;
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(map)) => Ok(map),
        Ok(_) => Err(CliError::Invalid(format!("{flag} takes a JSON object"))),
        Err(error) => Err(CliError::Invalid(format!("{flag} is not JSON: {error}"))),
    }
}

pub fn pairs(values: &[String], flag: &str) -> Result<Map<String, Value>, CliError> {
    let mut map = Map::new();
    for pair in values {
        let Some((key, value)) = pair.split_once('=') else {
            return Err(CliError::Invalid(format!(
                "{flag} takes key=value, not {pair:?}"
            )));
        };
        map.insert(key.to_string(), Value::String(value.to_string()));
    }
    Ok(map)
}

pub fn asked_or_own_zone(asked: Option<&str>) -> Result<String, CliError> {
    asked
        .map(str::to_string)
        .or_else(marfa_core::device_zone_name)
        .ok_or_else(|| {
            CliError::Usage(
                "this computer's time zone has no IANA name to send, as a rule in TZ has none: name one with --time-zone, such as --time-zone Europe/Paris".into(),
            )
        })
}

// An older server refuses a `time_zone`, which it does not know, so a filter that needs none sends none.
pub fn filter_zone(asked: Option<&str>, filter: Option<&str>) -> Result<Option<String>, CliError> {
    let relative = |text| filter::parse(text).is_ok_and(|read| read.is_relative());
    if asked.is_none() && !filter.is_some_and(relative) {
        return Ok(None);
    }
    asked_or_own_zone(asked).map(Some)
}

pub fn insert_opt(body: &mut Map<String, Value>, key: &str, value: Option<impl Into<Value>>) {
    if let Some(value) = value {
        body.insert(key.to_string(), value.into());
    }
}

#[cfg(test)]
pub(super) mod driven;
#[cfg(test)]
mod tests;
