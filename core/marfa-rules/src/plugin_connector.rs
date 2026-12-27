//! The `connector` section of a plugin's bundle.

use crate::pointer::token;
use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::catalog::Catalog;
use crate::connector;
use crate::grammar;
use crate::plugin::reserved_root;
use crate::schema::{Obj, Problem, edge_id, icon_issue};

/// The longest source, as a key's own source is held.
pub const SOURCE_CAP: usize = 200;
/// The longest source name, setting label, kind name or setting name.
pub const LABEL_CAP: usize = 100;
pub const NAME_CAP: usize = 64;
/// What a source may not start with, ignoring case: the server keeps these for itself.
pub const RESERVED_SOURCE_PREFIXES: [&str; 4] =
    ["oauth:", "restored:", "connector-host:", "import:"];

const SECTION_KEYS: [&str; 10] = [
    "source",
    "source_name",
    "source_mark",
    "kinds",
    "edge_types",
    "settings",
    "sign_in",
    "inbound",
    "runs",
    "code",
];
const INBOUND_KEYS: [&str; 5] = [
    "event_header",
    "events",
    "when_any_kind",
    "unread",
    "signature",
];
const SIGNATURE_KEYS: [&str; 5] = ["header", "algorithm", "encoding", "prefix", "secret"];
const HMAC_ALGORITHMS: [&str; 3] = ["sha256", "sha1", "sha512"];
const HMAC_ENCODINGS: [&str; 2] = ["hex", "base64"];
// The longest header name, as an endpoint's duplicate header is held.
const HEADER_CAP: usize = 100;
// The longest event value a declaration lists.
const EVENT_CAP: usize = 200;
// The longest text a signature's prefix holds.
const PREFIX_CAP: usize = 100;
const KIND_KEYS: [&str; 6] = [
    "name",
    "type",
    "direction",
    "default_mapping",
    "tags",
    "favorite",
];
const DIRECTIONS: [&str; 3] = ["in", "out", "both"];
const SETTING_KEYS: [&str; 8] = [
    "name",
    "label",
    "kind",
    "secret",
    "default",
    "required",
    "choices",
    "multiline",
];
const SETTING_KINDS: [&str; 4] = ["text", "number", "boolean", "choice"];
const SIGN_IN_KEYS: [&str; 6] = [
    "kind",
    "provider",
    "scopes",
    "client_id_setting",
    "client_secret_setting",
    "token_setting",
];
const SIGN_IN_KINDS: [&str; 1] = ["oauth2"];
const PROVIDERS: [&str; 1] = ["google"];
const RUNS_KEYS: [&str; 2] = ["on", "every_minutes"];
const RUNS_ON: [&str; 1] = ["host"];
/// The fewest minutes between a connector's runs.
pub const RUN_EVERY_MINUTES_MIN: i64 = 5;
/// The most minutes between a connector's runs: one day.
pub const RUN_EVERY_MINUTES_MAX: i64 = 1440;
/// The minutes between runs of a connector that declares none.
pub const RUN_EVERY_MINUTES_DEFAULT: i64 = 15;
const CODE_KEYS: [&str; 3] = ["url", "sha256", "size"];
/// The longest address a connector's code is fetched from.
pub const CODE_URL_CAP: usize = 2048;
/// The largest connector code file, in bytes.
pub const CODE_SIZE_CAP: u64 = 256 * 1024 * 1024;

fn fault(path: impl Into<String>, code: &'static str, message: impl Into<String>) -> Problem {
    Problem {
        path: path.into(),
        code,
        message: message.into(),
        hint: None,
    }
}

/// Whether `source` is one a key could hold as its own.
pub fn is_source(source: &str) -> bool {
    let lowered = source.to_ascii_lowercase();
    !source.is_empty()
        && source.trim() == source
        && source.chars().count() <= SOURCE_CAP
        && source != "."
        && source != ".."
        && !RESERVED_SOURCE_PREFIXES
            .iter()
            .any(|prefix| lowered.starts_with(prefix))
}

/// What a tailnet's proxy adds to name who sent a request; the server drops such a header from a delivery.
pub const DROPPED_HEADER_PREFIX: &str = "tailscale-";

/// Whether the server drops a header of this name from a delivery, in any case.
pub fn is_dropped_header(name: &str) -> bool {
    name.to_ascii_lowercase().starts_with(DROPPED_HEADER_PREFIX)
}

/// An HTTP header name: a token of 1 to 100 characters.
pub fn is_header_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= HEADER_CAP
        && name.chars().all(|character| {
            character.is_ascii_alphanumeric() || "!#$%&'*+.^_`|~-".contains(character)
        })
}

fn read_events(inbound: &Obj) -> BTreeSet<&str> {
    let kinds = inbound
        .get("events")
        .and_then(Value::as_object)
        .into_iter()
        .flat_map(|events| events.values());
    kinds
        .chain(inbound.get("when_any_kind"))
        .filter_map(Value::as_array)
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

fn kind_names(section: &Obj) -> BTreeSet<&str> {
    section
        .get("kinds")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|kind| kind.get("name").and_then(Value::as_str))
        .collect()
}

/// A setting's or a kind's name: lowercase letters, digits and underscores, starting with a letter.
pub fn is_identifier(name: &str) -> bool {
    name.len() <= NAME_CAP
        && name
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_lowercase())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

struct Judge {
    faults: Vec<Problem>,
}

impl Judge {
    fn source(&mut self, section: &Obj) {
        match section.get("source") {
            None => self.missing("/connector/source".into()),
            Some(Value::String(source)) if is_source(source) => {}
            Some(_) => self.wrong(
                "/connector/source".into(),
                format!(
                    "source must be 1 to {SOURCE_CAP} characters with no space at either end, not . or .., and not start with {}",
                    RESERVED_SOURCE_PREFIXES.join(", ")
                ),
            ),
        }
    }

    fn kind_type(&mut self, at: &str, id: &str, types: Option<&BTreeSet<&str>>) {
        if types.is_some_and(|types| !types.contains(id)) {
            self.wrong(
                format!("{at}/type"),
                format!("{id} is not one of the plugin's own types"),
            );
        }
    }

    fn unknown_keys(&mut self, object: &Obj, path: &str, known: &[&str]) {
        for key in object.keys().filter(|key| !known.contains(&key.as_str())) {
            self.faults.push(fault(
                format!("{path}/{}", token(key)),
                "validation_error",
                format!("A plugin's connector holds no {key} here"),
            ));
        }
    }

    fn missing(&mut self, path: String) {
        let named = path.rsplit('/').next().unwrap_or_default().to_string();
        self.faults.push(fault(
            path,
            "missing_required_field",
            format!("{named} is required"),
        ));
    }

    fn wrong(&mut self, path: String, message: impl Into<String>) {
        self.faults.push(fault(path, "validation_error", message));
    }

    fn text<'a>(&mut self, object: &'a Obj, path: &str, key: &str, cap: usize) -> Option<&'a str> {
        let at = format!("{path}/{}", token(key));
        match object.get(key) {
            None => {
                self.missing(at);
                None
            }
            Some(Value::String(text)) if !text.trim().is_empty() && text.chars().count() <= cap => {
                Some(text)
            }
            Some(_) => {
                self.wrong(at, format!("{key} must be text of 1 to {cap} characters"));
                None
            }
        }
    }

    fn word<'a>(
        &mut self,
        object: &'a Obj,
        path: &str,
        key: &str,
        words: &[&str],
    ) -> Option<&'a str> {
        let at = format!("{path}/{}", token(key));
        match object.get(key) {
            None => {
                self.missing(at);
                None
            }
            Some(Value::String(word)) if words.contains(&word.as_str()) => Some(word),
            Some(_) => {
                self.wrong(at, format!("{key} must be one of {}", words.join(", ")));
                None
            }
        }
    }

    fn identifier<'a>(&mut self, object: &'a Obj, path: &str, seen: &mut BTreeSet<&'a str>) {
        let at = format!("{path}/name");
        match object.get("name") {
            None => self.missing(at),
            Some(Value::String(name)) if is_identifier(name) => {
                if !seen.insert(name) {
                    self.wrong(at, format!("The connector names {name} more than once"));
                }
            }
            Some(_) => self.wrong(
                at,
                format!(
                    "name must be lowercase letters, digits and underscores, starting with a letter, at most {NAME_CAP} characters"
                ),
            ),
        }
    }

    fn flag(&mut self, object: &Obj, path: &str, key: &str, required: bool) -> bool {
        match object.get(key) {
            None if required => {
                self.missing(format!("{path}/{}", token(key)));
                false
            }
            None => false,
            Some(Value::Bool(flag)) => *flag,
            Some(_) => {
                self.wrong(
                    format!("{path}/{}", token(key)),
                    format!("{key} must be true or false"),
                );
                false
            }
        }
    }

    fn list<'a>(
        &mut self,
        object: &'a Obj,
        path: &str,
        key: &str,
    ) -> Option<Vec<(String, &'a Obj)>> {
        let at = format!("{path}/{}", token(key));
        let Some(Value::Array(entries)) = object.get(key) else {
            self.wrong(at, format!("{key} must be an array"));
            return None;
        };
        let mut held = Vec::new();
        for (index, entry) in entries.iter().enumerate() {
            let entry_path = format!("{at}/{}", token(index));
            match entry.as_object() {
                Some(entry) => held.push((entry_path, entry)),
                None => self.wrong(entry_path, format!("Each entry of {key} must be an object")),
            }
        }
        Some(held)
    }

    fn kinds(&mut self, section: &Obj, types: Option<&BTreeSet<&str>>) {
        let path = "/connector";
        if !section.contains_key("kinds") {
            self.missing(format!("{path}/kinds"));
            return;
        }
        let Some(kinds) = self.list(section, path, "kinds") else {
            return;
        };
        if kinds.is_empty() && section.get("kinds").is_some_and(Value::is_array) {
            self.wrong(format!("{path}/kinds"), "kinds must name at least one kind");
        }
        let mut seen = BTreeSet::new();
        for (at, kind) in kinds {
            self.unknown_keys(kind, &at, &KIND_KEYS);
            self.identifier(kind, &at, &mut seen);
            match kind.get("type") {
                None => self.missing(format!("{at}/type")),
                Some(Value::String(id)) => self.kind_type(&at, id, types),
                Some(_) => self.wrong(format!("{at}/type"), "type must be a type identifier"),
            }
            self.word(kind, &at, "direction", &DIRECTIONS);
            self.flag(kind, &at, "tags", false);
            self.flag(kind, &at, "favorite", false);
            match (kind.get("default_mapping"), kind.get("type")) {
                (None, _) => {}
                (Some(held), _) if !held.is_object() => self.wrong(
                    format!("{at}/default_mapping"),
                    "default_mapping must be an object",
                ),
                (Some(held), Some(Value::String(own_type))) => {
                    connector::read_default(
                        Some(held),
                        own_type,
                        &format!("{at}/default_mapping"),
                        &mut self.faults,
                    );
                }
                (Some(_), _) => {}
            }
        }
    }

    /// Each setting's name and whether it is secret, for the sign-in to name.
    fn settings<'a>(&mut self, section: &'a Obj) -> Vec<(&'a str, bool)> {
        let path = "/connector";
        let mut declared = Vec::new();
        if !section.contains_key("settings") {
            return declared;
        }
        let Some(settings) = self.list(section, path, "settings") else {
            return declared;
        };
        let mut seen = BTreeSet::new();
        for (at, setting) in settings {
            self.unknown_keys(setting, &at, &SETTING_KEYS);
            self.identifier(setting, &at, &mut seen);
            self.text(setting, &at, "label", LABEL_CAP);
            let kind = self.word(setting, &at, "kind", &SETTING_KINDS);
            let secret = self.flag(setting, &at, "secret", false);
            if secret && kind.is_some_and(|kind| kind != "text") {
                self.wrong(format!("{at}/secret"), "A secret setting is text");
            }
            self.flag(setting, &at, "required", true);
            let multiline = self.flag(setting, &at, "multiline", false);
            if multiline && kind.is_some_and(|kind| kind != "text") {
                self.wrong(
                    format!("{at}/multiline"),
                    "Only a text setting is multiline",
                );
            }
            let choices = self.choices(setting, &at, kind);
            if let Some(default) = setting.get("default") {
                let fits = match kind {
                    _ if secret => false,
                    Some("text") => default.is_string(),
                    Some("number") => default.is_number(),
                    Some("boolean") => default.is_boolean(),
                    Some("choice") => default.as_str().is_some_and(|word| choices.contains(&word)),
                    _ => true,
                };
                if !fits {
                    let said = if secret {
                        "A secret setting has no default: the owner sets it".to_string()
                    } else {
                        format!(
                            "default must be a {} the setting takes",
                            kind.unwrap_or("value")
                        )
                    };
                    self.wrong(format!("{at}/default"), said);
                }
            }
            if let Some(Value::String(name)) = setting.get("name") {
                declared.push((name.as_str(), secret));
            }
        }
        declared
    }

    fn choices<'a>(&mut self, setting: &'a Obj, at: &str, kind: Option<&str>) -> Vec<&'a str> {
        let path = format!("{at}/choices");
        match (kind, setting.get("choices")) {
            (Some("choice"), None) => {
                self.missing(path);
                Vec::new()
            }
            (Some("choice"), Some(Value::Array(choices))) => {
                let words: Vec<&str> = choices.iter().filter_map(Value::as_str).collect();
                let distinct: BTreeSet<&str> = words.iter().copied().collect();
                let good = !choices.is_empty()
                    && words.len() == choices.len()
                    && distinct.len() == words.len()
                    && words
                        .iter()
                        .all(|word| !word.trim().is_empty() && word.chars().count() <= LABEL_CAP);
                if !good {
                    self.wrong(
                        path,
                        format!("choices must list distinct text of 1 to {LABEL_CAP} characters"),
                    );
                }
                words
            }
            (Some("choice"), Some(_)) => {
                self.wrong(path, "choices must be an array");
                Vec::new()
            }
            (_, Some(_)) => {
                self.wrong(path, "Only a choice setting gives choices");
                Vec::new()
            }
            (_, None) => Vec::new(),
        }
    }

    fn sign_in(&mut self, section: &Obj, declared: &[(&str, bool)]) {
        let Some(held) = section.get("sign_in") else {
            return;
        };
        let at = "/connector/sign_in".to_string();
        let Some(sign_in) = held.as_object() else {
            self.wrong(at, "sign_in must be an object");
            return;
        };
        self.unknown_keys(sign_in, &at, &SIGN_IN_KEYS);
        self.word(sign_in, &at, "kind", &SIGN_IN_KINDS);
        self.word(sign_in, &at, "provider", &PROVIDERS);
        match sign_in.get("scopes") {
            None => self.missing(format!("{at}/scopes")),
            Some(Value::Array(scopes))
                if scopes
                    .iter()
                    .all(|scope| scope.as_str().is_some_and(|text| !text.trim().is_empty())) => {}
            Some(_) => self.wrong(format!("{at}/scopes"), "scopes must list text"),
        }
        for (key, secret) in [
            ("client_id_setting", false),
            ("client_secret_setting", true),
            ("token_setting", true),
        ] {
            let path = format!("{at}/{}", token(key));
            match sign_in.get(key) {
                None => self.missing(path),
                Some(Value::String(name)) => match declared.iter().find(|(held, _)| held == name) {
                    None => self.wrong(
                        path,
                        format!("{key} names {name}, which the connector does not declare"),
                    ),
                    Some((_, held_secret)) if secret && !held_secret => self.wrong(
                        path,
                        format!("{key} names {name}, which must be a secret setting"),
                    ),
                    Some((_, held_secret)) if !secret && *held_secret => self.wrong(
                        path,
                        format!(
                            "{key} names {name}, which must not be a secret setting: the sign-in address shows the client ID"
                        ),
                    ),
                    Some(_)
                        if key == "token_setting"
                            && sign_in.get("client_secret_setting") == sign_in.get(key) =>
                    {
                        self.wrong(
                            path,
                            format!("{key} names {name}, which client_secret_setting names too"),
                        );
                    }
                    Some(_) => {}
                },
                Some(_) => self.wrong(path, format!("{key} must name a setting")),
            }
        }
    }

    /// `own` holds the bundle's own edge types by id; `None` leaves an unknown id unjudged.
    fn edge_types(&mut self, section: &Obj, own: Option<&BTreeMap<&str, &Obj>>) {
        let at = "/connector/edge_types";
        let Some(held) = section.get("edge_types") else {
            return;
        };
        let Some(entries) = held.as_array() else {
            self.wrong(at.into(), "edge_types must be an array");
            return;
        };
        let mut seen = BTreeSet::new();
        for (index, entry) in entries.iter().enumerate() {
            let path = format!("{at}/{}", token(index));
            let Some(id) = entry.as_str().filter(|id| edge_id(id)) else {
                self.wrong(
                    path,
                    "Each entry of edge_types must be an edge type identifier",
                );
                continue;
            };
            if !seen.insert(id) {
                self.wrong(
                    path,
                    format!("The connector names edge type {id} more than once"),
                );
                continue;
            }
            if let Some(root) = reserved_root(id) {
                self.wrong(
                    path,
                    format!("{id} sits under {root}.*, which a connector does not write"),
                );
                continue;
            }
            match shipped_edge(id).or_else(|| own.and_then(|own| own.get(id).copied())) {
                Some(definition) if ends_on_system(definition) => self.wrong(
                    path,
                    format!("{id} has an end on a system type, which only Marfa writes"),
                ),
                Some(_) => {}
                None if own.is_some() => self.wrong(
                    path,
                    format!("{id} is neither one of the plugin's edge types nor one Marfa ships"),
                ),
                None => {}
            }
        }
    }

    fn header_name(&mut self, object: &Obj, path: &str, key: &str) {
        let at = format!("{path}/{}", token(key));
        match object.get(key) {
            None => self.missing(at),
            Some(Value::String(name)) if is_dropped_header(name) => self.wrong(
                at,
                format!("{key} must not start with {DROPPED_HEADER_PREFIX}, which a delivery never keeps"),
            ),
            Some(Value::String(name)) if is_header_name(name) => {}
            Some(_) => self.wrong(
                at,
                format!("{key} must be an HTTP header name of 1 to {HEADER_CAP} characters"),
            ),
        }
    }

    fn event_values(&mut self, value: &Value, path: &str) {
        self.event_list(value, path, false, "events must be an array");
    }

    fn events(&mut self, inbound: &Obj, section: &Obj) {
        let path = "/connector/inbound/events";
        match inbound.get("events") {
            None => self.missing(path.into()),
            Some(Value::Object(events)) => {
                let kinds = kind_names(section);
                for (name, values) in events {
                    let at = format!("{path}/{}", token(name));
                    if !kinds.contains(name.as_str()) {
                        self.wrong(
                            at.clone(),
                            format!("{name} is not a kind the connector declares"),
                        );
                    }
                    self.event_values(values, &at);
                }
            }
            Some(_) => self.wrong(path.into(), "events must be an object"),
        }
    }

    fn when_any(&mut self, inbound: &Obj) {
        let path = "/connector/inbound/when_any_kind";
        match inbound.get("when_any_kind") {
            None => self.missing(path.into()),
            Some(value) => self.event_values_allow_empty(value, path),
        }
    }

    fn event_values_allow_empty(&mut self, value: &Value, path: &str) {
        self.event_list(value, path, true, "when_any_kind must be an array");
    }

    fn unread(&mut self, inbound: &Obj) {
        let path = "/connector/inbound/unread";
        let Some(value) = inbound.get("unread") else {
            return;
        };
        self.event_list(value, path, true, "unread must be an array");
        let read = read_events(inbound);
        for (index, entry) in value.as_array().into_iter().flatten().enumerate() {
            if let Some(event) = entry.as_str()
                && read.contains(event)
            {
                self.wrong(
                    format!("{path}/{}", token(index)),
                    format!("{event} is read by a kind or kept while any kind is on, so it cannot be unread"),
                );
            }
        }
    }

    fn event_list(&mut self, value: &Value, path: &str, allow_empty: bool, not_array: &str) {
        let Some(listed) = value.as_array() else {
            self.wrong(path.into(), not_array);
            return;
        };
        if listed.is_empty() && !allow_empty {
            self.wrong(path.into(), "events must name at least one event");
            return;
        }
        let mut seen = BTreeSet::new();
        for (index, entry) in listed.iter().enumerate() {
            let at = format!("{path}/{}", token(index));
            let Some(text) = entry.as_str() else {
                self.wrong(
                    at,
                    format!("an event must be text of 1 to {EVENT_CAP} characters"),
                );
                continue;
            };
            if text.is_empty() || text.chars().count() > EVENT_CAP {
                self.wrong(
                    at,
                    format!("an event must be text of 1 to {EVENT_CAP} characters"),
                );
            } else if !seen.insert(text) {
                self.wrong(at, "names the event more than once");
            }
        }
    }

    fn signature(&mut self, inbound: &Obj, settings: &[(&str, bool)]) {
        let path = "/connector/inbound/signature";
        let Some(held) = inbound.get("signature") else {
            self.missing(path.into());
            return;
        };
        let Some(signature) = held.as_object() else {
            self.wrong(path.into(), "signature must be an object");
            return;
        };
        self.unknown_keys(signature, path, &SIGNATURE_KEYS);
        self.header_name(signature, path, "header");
        self.word(signature, path, "algorithm", &HMAC_ALGORITHMS);
        self.word(signature, path, "encoding", &HMAC_ENCODINGS);
        match signature.get("prefix") {
            None => self.missing(format!("{path}/prefix")),
            Some(Value::String(text)) if text.chars().count() <= PREFIX_CAP => {}
            Some(_) => self.wrong(
                format!("{path}/prefix"),
                format!("prefix must be text of at most {PREFIX_CAP} characters"),
            ),
        }
        match signature.get("secret") {
            None => self.missing(format!("{path}/secret")),
            Some(Value::String(name))
                if settings
                    .iter()
                    .any(|(setting, secret)| *setting == name && *secret) => {}
            Some(Value::String(_)) => self.wrong(
                format!("{path}/secret"),
                "secret must name one of the connector's secret settings",
            ),
            Some(_) => self.wrong(format!("{path}/secret"), "secret must name a setting"),
        }
    }

    fn inbound(&mut self, section: &Obj, settings: &[(&str, bool)]) {
        let Some(held) = section.get("inbound") else {
            return;
        };
        let Some(inbound) = held.as_object() else {
            self.wrong("/connector/inbound".into(), "inbound must be an object");
            return;
        };
        self.unknown_keys(inbound, "/connector/inbound", &INBOUND_KEYS);
        self.header_name(inbound, "/connector/inbound", "event_header");
        self.events(inbound, section);
        self.when_any(inbound);
        self.unread(inbound);
        self.signature(inbound, settings);
        let event = inbound.get("event_header").and_then(Value::as_str);
        let signed = inbound
            .get("signature")
            .and_then(|signature| signature.get("header"))
            .and_then(Value::as_str);
        if let (Some(event), Some(signed)) = (event, signed)
            && event.eq_ignore_ascii_case(signed)
        {
            self.wrong(
                "/connector/inbound/signature/header".into(),
                "the signature header must differ from event_header",
            );
        }
    }

    fn runs(&mut self, section: &Obj) {
        let at = "/connector/runs".to_string();
        match section.get("runs") {
            None => self.missing(at),
            Some(Value::Object(runs)) => {
                self.unknown_keys(runs, &at, &RUNS_KEYS);
                self.word(runs, &at, "on", &RUNS_ON);
                if let Some(held) = runs.get("every_minutes")
                    && !held.as_i64().is_some_and(is_run_interval)
                {
                    self.wrong(
                        format!("{at}/every_minutes"),
                        format!(
                            "every_minutes must be a whole number from {RUN_EVERY_MINUTES_MIN} to {RUN_EVERY_MINUTES_MAX}"
                        ),
                    );
                }
            }
            Some(_) => self.wrong(at, "runs must be an object"),
        }
    }

    fn code(&mut self, section: &Obj) {
        let at = "/connector/code";
        let Some(held) = section.get("code") else {
            return;
        };
        let Some(code) = held.as_object() else {
            self.wrong(at.into(), "code must be an object");
            return;
        };
        self.unknown_keys(code, at, &CODE_KEYS);
        match code.get("url") {
            None => self.missing(format!("{at}/url")),
            Some(Value::String(url)) if is_code_url(url) => {}
            Some(_) => self.wrong(
                format!("{at}/url"),
                format!(
                    "url must be an absolute https address with a host and no user name or password, at most {CODE_URL_CAP} characters"
                ),
            ),
        }
        match code.get("sha256") {
            None => self.missing(format!("{at}/sha256")),
            Some(Value::String(digest)) if is_sha256(digest) => {}
            Some(_) => self.wrong(
                format!("{at}/sha256"),
                "sha256 must be 64 lowercase hexadecimal characters",
            ),
        }
        match code.get("size") {
            None => self.missing(format!("{at}/size")),
            Some(size)
                if size
                    .as_u64()
                    .is_some_and(|size| (1..=CODE_SIZE_CAP).contains(&size)) => {}
            Some(_) => self.wrong(
                format!("{at}/size"),
                format!("size must be a whole number of bytes from 1 to {CODE_SIZE_CAP}"),
            ),
        }
    }
}

fn is_code_url(text: &str) -> bool {
    text.chars().count() <= CODE_URL_CAP
        && url::Url::parse(text).is_ok_and(|url| {
            url.scheme() == "https"
                && url.host().is_some()
                && url.username().is_empty()
                && url.password().is_none()
        })
}

fn is_sha256(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn shipped_edge(id: &str) -> Option<&'static Obj> {
    crate::builtin::shipped_edge_types()
        .ok()?
        .iter()
        .filter_map(Value::as_object)
        .find(|edge| edge.get("id").and_then(Value::as_str) == Some(id))
}

fn ends_on_system(definition: &Obj) -> bool {
    ["from_type_constraints", "to_type_constraints"]
        .iter()
        .filter_map(|key| definition.get(*key).and_then(Value::as_array))
        .flatten()
        .filter_map(Value::as_str)
        .any(|type_id| type_id.split('.').next() == Some("system"))
}

/// `types` and `edge_types` hold the bundle's own ids; `None` skips that check, as for `plugin.json`.
pub fn connector_faults(
    section: &Obj,
    types: Option<&BTreeSet<&str>>,
    edge_types: Option<&BTreeMap<&str, &Obj>>,
) -> Vec<Problem> {
    let mut judge = Judge { faults: Vec::new() };
    judge.unknown_keys(section, "/connector", &SECTION_KEYS);
    judge.source(section);
    judge.text(section, "/connector", "source_name", LABEL_CAP);
    if let Some(mark) = section.get("source_mark")
        && let Some(issue) = icon_issue(Some(mark), "source_mark")
    {
        judge.faults.push(fault(
            "/connector/source_mark",
            "validation_error",
            issue.message(),
        ));
    }
    judge.kinds(section, types);
    judge.edge_types(section, edge_types);
    let declared = judge.settings(section);
    judge.sign_in(section, &declared);
    judge.inbound(section, &declared);
    judge.runs(section);
    judge.code(section);
    judge.faults
}

/// Why a restore refuses an archived bundle's `connector`: it widens what the connector's key may write, or the server could not read it. `types` and `edge_types` hold the bundle's own.
/// No other rule of an install belongs here, for it would refuse the backups of every instance that broke it earlier.
pub fn restored_faults(
    bundle: &Obj,
    section: &Obj,
    types: &BTreeSet<&str>,
    edge_types: &BTreeMap<&str, &Obj>,
) -> Vec<Problem> {
    let mut judge = Judge { faults: Vec::new() };
    judge.source(section);
    let kinds = section.get("kinds").and_then(Value::as_array);
    for (index, kind) in kinds.into_iter().flatten().enumerate() {
        if let Some(id) = kind.get("type").and_then(Value::as_str) {
            let at = format!("/connector/kinds/{}", token(index));
            judge.kind_type(&at, id, Some(types));
            if !grammar::type_id(id).unwrap_or(false) {
                judge.wrong(
                    format!("{at}/type"),
                    format!("{id} is not a type identifier"),
                );
            }
        }
    }
    judge.edge_types(section, Some(edge_types));
    let reads = connector::connector_of(bundle).is_some()
        && settings(section).is_some()
        && sign_in(section).is_some()
        && inbound(section).is_some()
        && run_every_minutes(section).is_some();
    if judge.faults.is_empty() && !reads {
        judge.wrong(
            "/connector".into(),
            "The connector does not read as one this server runs",
        );
    }
    judge.faults
}

/// Each kind's `default_mapping` in a checked connector section, judged as a save of the mapping
/// judges the kind's entry on its own type, against the types `catalog` holds. `may_write` says
/// whether a type may be a target.
pub fn default_faults(
    section: &Obj,
    catalog: &Catalog,
    may_write: impl Fn(&str) -> bool,
) -> Vec<Problem> {
    let mut problems = Vec::new();
    let kinds = section.get("kinds").and_then(Value::as_array);
    for (index, kind) in kinds.into_iter().flatten().enumerate() {
        let Some(own_type) = kind.get("type").and_then(Value::as_str) else {
            continue;
        };
        let Some(default) = kind.get("default_mapping") else {
            continue;
        };
        let at = format!("/connector/kinds/{}/default_mapping", token(index));
        if let Some((mut entry, fields)) =
            connector::read_default(Some(default), own_type, &at, &mut problems)
        {
            if !fields {
                entry.fields = connector::identity(own_type, own_type, catalog);
            }
            if entry.enabled {
                connector::judge_entry(
                    own_type,
                    &entry,
                    None,
                    &at,
                    catalog,
                    &may_write,
                    &mut problems,
                );
            }
        }
    }
    problems
}

/// Whether a number of minutes is one a connector may run every.
pub fn is_run_interval(minutes: i64) -> bool {
    (RUN_EVERY_MINUTES_MIN..=RUN_EVERY_MINUTES_MAX).contains(&minutes)
}

/// The minutes between runs a connector section declares, the default where it declares none, and none where what it declares does not read.
pub fn run_every_minutes(section: &Obj) -> Option<i64> {
    let held = section
        .get("runs")
        .and_then(Value::as_object)
        .and_then(|runs| runs.get("every_minutes"));
    match held {
        None => Some(RUN_EVERY_MINUTES_DEFAULT),
        Some(held) => held.as_i64().filter(|minutes| is_run_interval(*minutes)),
    }
}

/// The source a checked connector section writes under.
pub fn source(section: &Obj) -> Option<&str> {
    section.get("source").and_then(Value::as_str)
}

/// The longest text a setting's value holds.
pub const VALUE_CAP: usize = 65_536;

/// What a setting holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Number,
    Boolean,
    Choice,
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Kind::Text => "text",
            Kind::Number => "number",
            Kind::Boolean => "boolean",
            Kind::Choice => "choice",
        }
    }

    fn of(word: &str) -> Option<Kind> {
        match word {
            "text" => Some(Kind::Text),
            "number" => Some(Kind::Number),
            "boolean" => Some(Kind::Boolean),
            "choice" => Some(Kind::Choice),
            _ => None,
        }
    }
}

/// A setting a checked connector section declares.
#[derive(Clone, Debug, PartialEq)]
pub struct Setting {
    pub name: String,
    pub label: String,
    pub kind: Kind,
    pub secret: bool,
    pub required: bool,
    pub multiline: bool,
    pub default: Option<Value>,
    pub choices: Vec<String>,
}

/// `None` when the section is not one the install check passed.
pub fn settings(section: &Obj) -> Option<Vec<Setting>> {
    let Some(listed) = section.get("settings") else {
        return Some(Vec::new());
    };
    listed
        .as_array()?
        .iter()
        .map(|setting| {
            let setting = setting.as_object()?;
            let text = |key: &str| setting.get(key).and_then(Value::as_str);
            let flag = |key: &str| match setting.get(key) {
                None => Some(false),
                Some(value) => value.as_bool(),
            };
            let choices = match setting.get("choices") {
                None => Vec::new(),
                Some(listed) => listed
                    .as_array()?
                    .iter()
                    .map(|word| word.as_str().map(str::to_string))
                    .collect::<Option<_>>()?,
            };
            Some(Setting {
                name: text("name")?.to_string(),
                label: text("label")?.to_string(),
                kind: Kind::of(text("kind")?)?,
                secret: flag("secret")?,
                required: setting.get("required")?.as_bool()?,
                multiline: flag("multiline")?,
                default: setting.get("default").cloned(),
                choices,
            })
        })
        .collect()
}

impl Setting {
    /// The reason never repeats the value, which may be a secret.
    pub fn refuses(&self, value: &Value) -> Option<String> {
        let name = &self.name;
        let fits = match self.kind {
            Kind::Text => value.as_str().is_some_and(|text| {
                let count = text.chars().count();
                (1..=VALUE_CAP).contains(&count) && !(self.secret && text.trim() != text)
            }),
            Kind::Number => value.is_number(),
            Kind::Boolean => value.is_boolean(),
            Kind::Choice => value
                .as_str()
                .is_some_and(|word| self.choices.iter().any(|choice| choice == word)),
        };
        if fits {
            return None;
        }
        Some(match self.kind {
            Kind::Text if self.secret => format!(
                "{name} takes text of 1 to {VALUE_CAP} characters with no white space at either end"
            ),
            Kind::Text => format!("{name} takes text of 1 to {VALUE_CAP} characters"),
            Kind::Number => format!("{name} takes a number"),
            Kind::Boolean => format!("{name} takes true or false"),
            Kind::Choice => format!("{name} takes one of {}", self.choices.join(", ")),
        })
    }

    /// Whether a value set under `earlier`, this setting in an earlier version, stays set.
    pub fn keeps(&self, earlier: &Setting, value: Option<&Value>) -> bool {
        self.kind == earlier.kind
            && self.secret == earlier.secret
            && (self.kind != Kind::Choice
                || value.is_some_and(|value| self.refuses(value).is_none()))
    }
}

/// The `sign_in` a checked connector section declares.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignIn {
    pub provider: String,
    pub scopes: Vec<String>,
    pub client_id_setting: String,
    pub client_secret_setting: String,
    pub token_setting: String,
}

impl SignIn {
    /// Whether a token got under `earlier` is one this sign-in uses: the same provider's, in the
    /// same setting.
    pub fn keeps_token(&self, earlier: &SignIn) -> bool {
        self.provider == earlier.provider && self.token_setting == earlier.token_setting
    }
}

/// `Some(None)` when the section declares no sign-in; `None` when it is not one the install check passed.
pub fn sign_in(section: &Obj) -> Option<Option<SignIn>> {
    let Some(held) = section.get("sign_in") else {
        return Some(None);
    };
    let held = held.as_object()?;
    let text = |key: &str| held.get(key).and_then(Value::as_str).map(str::to_string);
    let scopes = held
        .get("scopes")?
        .as_array()?
        .iter()
        .map(|scope| scope.as_str().map(str::to_string))
        .collect::<Option<Vec<_>>>()?;
    Some(Some(SignIn {
        provider: text("provider").filter(|word| PROVIDERS.contains(&word.as_str()))?,
        scopes,
        client_id_setting: text("client_id_setting")?,
        client_secret_setting: text("client_secret_setting")?,
        token_setting: text("token_setting")?,
    }))
}

/// The HMAC a declared inbound check uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HmacAlgorithm {
    Sha256,
    Sha1,
    Sha512,
}

impl HmacAlgorithm {
    fn parse(word: &str) -> Option<HmacAlgorithm> {
        match word {
            "sha256" => Some(HmacAlgorithm::Sha256),
            "sha1" => Some(HmacAlgorithm::Sha1),
            "sha512" => Some(HmacAlgorithm::Sha512),
            _ => None,
        }
    }
}

/// How a declared inbound check writes the digest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HmacEncoding {
    Hex,
    Base64,
}

impl HmacEncoding {
    fn parse(word: &str) -> Option<HmacEncoding> {
        match word {
            "hex" => Some(HmacEncoding::Hex),
            "base64" => Some(HmacEncoding::Base64),
            _ => None,
        }
    }
}

/// The signature check an inbound declaration names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InboundSignature {
    pub header: String,
    pub algorithm: HmacAlgorithm,
    pub encoding: HmacEncoding,
    pub prefix: String,
    /// The connector setting that holds the secret.
    pub secret: String,
}

/// What a plugin's connector declares about the deliveries it reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inbound {
    pub event_header: String,
    pub events: BTreeMap<String, Vec<String>>,
    pub when_any_kind: Vec<String>,
    /// Events no kind reads; an empty list when the declaration names none.
    pub unread: Vec<String>,
    pub signature: InboundSignature,
}

fn listed_events(value: &Value, allow_empty: bool) -> Option<Vec<String>> {
    let listed = value.as_array()?;
    if listed.is_empty() && !allow_empty {
        return None;
    }
    let mut seen = BTreeSet::new();
    let mut events = Vec::new();
    for entry in listed {
        let text = entry.as_str()?;
        if text.is_empty() || text.chars().count() > EVENT_CAP || !seen.insert(text) {
            return None;
        }
        events.push(text.to_string());
    }
    Some(events)
}

/// `Some(None)` when the section declares no inbound check; `None` when it is not one the install check passed.
pub fn inbound(section: &Obj) -> Option<Option<Inbound>> {
    let Some(held) = section.get("inbound") else {
        return Some(None);
    };
    let held = held.as_object()?;
    if held.keys().any(|key| !INBOUND_KEYS.contains(&key.as_str())) {
        return None;
    }
    let event_header = held.get("event_header")?.as_str()?;
    if !is_header_name(event_header) || is_dropped_header(event_header) {
        return None;
    }
    let events = held.get("events")?.as_object()?;
    let kinds = kind_names(section);
    let mut named = BTreeMap::new();
    for (name, values) in events {
        if !kinds.contains(name.as_str()) {
            return None;
        }
        named.insert(name.clone(), listed_events(values, false)?);
    }
    let when_any_kind = listed_events(held.get("when_any_kind")?, true)?;
    let unread = match held.get("unread") {
        None => Vec::new(),
        Some(value) => listed_events(value, true)?,
    };
    let read = read_events(held);
    if unread.iter().any(|event| read.contains(event.as_str())) {
        return None;
    }
    let signature = held.get("signature")?.as_object()?;
    if signature
        .keys()
        .any(|key| !SIGNATURE_KEYS.contains(&key.as_str()))
    {
        return None;
    }
    let header = signature.get("header")?.as_str()?;
    if !is_header_name(header)
        || is_dropped_header(header)
        || header.eq_ignore_ascii_case(event_header)
    {
        return None;
    }
    let prefix = signature.get("prefix")?.as_str()?;
    if prefix.chars().count() > PREFIX_CAP {
        return None;
    }
    Some(Some(Inbound {
        event_header: event_header.to_ascii_lowercase(),
        events: named,
        when_any_kind,
        unread,
        signature: InboundSignature {
            header: header.to_ascii_lowercase(),
            algorithm: HmacAlgorithm::parse(signature.get("algorithm")?.as_str()?)?,
            encoding: HmacEncoding::parse(signature.get("encoding")?.as_str()?)?,
            prefix: prefix.to_string(),
            secret: signature.get("secret")?.as_str()?.to_string(),
        },
    }))
}

/// The type of each kind a checked connector section brings, each once.
pub fn kind_types(section: &Obj) -> Vec<&str> {
    let mut types: Vec<&str> = section
        .get("kinds")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|kind| kind.get("type").and_then(Value::as_str))
        .collect();
    types.sort_unstable();
    types.dedup();
    types
}

/// The edge types a checked connector section writes.
pub fn edge_types(section: &Obj) -> Vec<&str> {
    section
        .get("edge_types")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn section(value: Value) -> Obj {
        value.as_object().cloned().unwrap()
    }

    fn base() -> Value {
        json!({
            "source": "rss",
            "source_name": "RSS",
            "kinds": [{ "name": "entry", "type": "rss.entry", "direction": "in" }],
            "runs": { "on": "host" },
        })
    }

    fn paths(value: Value) -> Vec<String> {
        let types: BTreeSet<&str> = ["rss.entry"].into_iter().collect();
        let own_edge = section(json!({ "id": "rss.cites", "to_type_constraints": ["rss.entry"] }));
        let to_system =
            section(json!({ "id": "rss.filed", "to_type_constraints": ["system.folder"] }));
        let edges: BTreeMap<&str, &Obj> = [("rss.cites", &own_edge), ("rss.filed", &to_system)]
            .into_iter()
            .collect();
        connector_faults(&section(value), Some(&types), Some(&edges))
            .into_iter()
            .map(|problem| problem.path)
            .collect()
    }

    #[test]
    fn code_is_an_https_address_a_lowercase_digest_and_a_bounded_size() {
        let mut held = base();
        let digest = "0123456789abcdef".repeat(4);
        held["code"] = json!({
            "url": format!("https://example.com/{}", "a".repeat(2048 - 20)),
            "sha256": digest,
            "size": 268_435_456,
        });
        assert!(paths(held.clone()).is_empty());
        for (code, path) in [
            (
                json!({ "url": "http://example.com/a.mjs", "sha256": digest, "size": 1 }),
                "url",
            ),
            (
                json!({ "url": "HTTPS://example.com/a.mjs", "sha256": digest, "size": 1 }),
                "",
            ),
            (
                json!({ "url": "https://", "sha256": digest, "size": 1 }),
                "url",
            ),
            (
                json!({ "url": "https://u@example.com/a.mjs", "sha256": digest, "size": 1 }),
                "url",
            ),
            (
                json!({ "url": format!("https://example.com/{}", "a".repeat(2049 - 20)), "sha256": digest, "size": 1 }),
                "url",
            ),
            (
                json!({ "url": "https://example.com/a.mjs", "sha256": digest.to_uppercase(), "size": 1 }),
                "sha256",
            ),
            (
                json!({ "url": "https://example.com/a.mjs", "sha256": &digest[1..], "size": 1 }),
                "sha256",
            ),
            (
                json!({ "url": "https://example.com/a.mjs", "sha256": digest, "size": 0 }),
                "size",
            ),
            (
                json!({ "url": "https://example.com/a.mjs", "sha256": digest, "size": -1 }),
                "size",
            ),
            (
                json!({ "url": "https://example.com/a.mjs", "sha256": digest, "size": 2.5 }),
                "size",
            ),
            (
                json!({ "url": "https://example.com/a.mjs", "sha256": digest, "size": 268_435_457 }),
                "size",
            ),
            (
                json!({ "url": "https://example.com/a.mjs", "sha256": digest }),
                "size",
            ),
            (
                json!({ "url": "https://example.com/a.mjs", "sha256": digest, "size": 1, "mirror": "x" }),
                "mirror",
            ),
        ] {
            held["code"] = code.clone();
            let expected: Vec<String> = if path.is_empty() {
                Vec::new()
            } else {
                vec![format!("/connector/code/{path}")]
            };
            assert_eq!(paths(held.clone()), expected, "{code}");
        }
        held["code"] = json!("https://example.com/a.mjs");
        assert_eq!(paths(held), ["/connector/code"]);
    }

    #[test]
    fn edge_types_name_own_or_shipped_edges_once_and_none_on_a_system_type() {
        let mut held = base();
        held["edge_types"] = json!(["attached-to", "rss.cites", "parent-of"]);
        assert!(paths(held.clone()).is_empty());
        held["edge_types"] = json!([
            "rss.cites",
            "nowhere",
            "rss.cites",
            "in-folder",
            "rss.filed",
            "core.link",
            7,
            "Bad Id"
        ]);
        assert_eq!(
            paths(held.clone()),
            [1, 2, 3, 4, 5, 6, 7].map(|index| format!("/connector/edge_types/{index}"))
        );
        let unjudged = connector_faults(&section(held.clone()), None, None);
        let unjudged: Vec<&str> = unjudged
            .iter()
            .map(|problem| problem.path.as_str())
            .collect();
        assert_eq!(
            unjudged,
            [2, 3, 5, 6, 7].map(|index| format!("/connector/edge_types/{index}"))
        );
        held["edge_types"] = json!("attached-to");
        assert_eq!(paths(held.clone()), ["/connector/edge_types"]);
        held["edge_types"] = json!(["attached-to", "rss.cites"]);
        assert_eq!(edge_types(&section(held)), ["attached-to", "rss.cites"]);
        assert!(edge_types(&section(base())).is_empty());
    }

    #[test]
    fn a_well_formed_section_has_no_fault() {
        assert!(paths(base()).is_empty());
        let mut full = base();
        full["source_mark"] = json!("lucide:rss");
        full["settings"] = json!([
            { "name": "url", "label": "URL", "kind": "text", "required": true },
            { "name": "every", "label": "Every", "kind": "number", "default": 5, "required": false },
            { "name": "order", "label": "Order", "kind": "choice", "choices": ["a", "b"], "default": "a", "required": false },
            { "name": "id", "label": "ID", "kind": "text", "required": false },
            { "name": "secret", "label": "Secret", "kind": "text", "secret": true, "required": false },
            { "name": "token", "label": "Token", "kind": "text", "secret": true, "required": false },
        ]);
        full["sign_in"] = json!({
            "kind": "oauth2", "provider": "google", "scopes": ["a"],
            "client_id_setting": "id", "client_secret_setting": "secret", "token_setting": "token",
        });
        assert!(paths(full).is_empty());
    }

    #[test]
    fn a_default_mapping_sets_enabled_tier_overrides_and_fields() {
        let mut odd = base();
        odd["kinds"] = json!([
            { "name": "entry", "type": "rss.entry", "direction": "in",
              "default_mapping": { "target_type": "core.note", "enabled": "no", "colour": 1,
                                   "tags": "marfa", "favorite": true } },
            { "name": "item", "type": "rss.entry", "direction": "in",
              "default_mapping": { "tier": "library", "enabled": false } },
        ]);
        let mut found = paths(odd);
        found.sort_unstable();
        assert_eq!(
            found,
            [
                "/connector/kinds/0/default_mapping/colour",
                "/connector/kinds/0/default_mapping/enabled",
                "/connector/kinds/0/default_mapping/favorite",
                "/connector/kinds/0/default_mapping/tags",
                "/connector/kinds/0/default_mapping/target_type",
            ]
        );
    }

    #[test]
    fn a_kind_declares_tags_and_favorite_as_booleans() {
        let mut declared = base();
        declared["kinds"] = json!([
            { "name": "entry", "type": "rss.entry", "direction": "in", "tags": true, "favorite": false },
        ]);
        assert!(paths(declared).is_empty());
        let mut odd = base();
        odd["kinds"] = json!([
            { "name": "entry", "type": "rss.entry", "direction": "in", "tags": "yes", "favorite": 1 },
        ]);
        assert_eq!(
            paths(odd),
            ["/connector/kinds/0/tags", "/connector/kinds/0/favorite"]
        );
    }

    #[test]
    fn runs_every_minutes_is_a_whole_number_from_5_to_1440() {
        for held in [json!(5), json!(15), json!(1440)] {
            let mut ok = base();
            ok["runs"]["every_minutes"] = held;
            assert!(paths(ok).is_empty());
        }
        for held in [
            json!(4),
            json!(0),
            json!(-15),
            json!(1441),
            json!(30.5),
            json!(30.0),
            json!("30"),
            json!(null),
            json!(true),
            json!([30]),
        ] {
            let mut odd = base();
            odd["runs"]["every_minutes"] = held.clone();
            assert_eq!(paths(odd), ["/connector/runs/every_minutes"], "{held}");
        }
    }

    #[test]
    fn the_declared_interval_or_the_default() {
        assert_eq!(run_every_minutes(&section(base())), Some(15));
        let mut declared = base();
        declared["runs"]["every_minutes"] = json!(60);
        assert_eq!(run_every_minutes(&section(declared)), Some(60));
        let mut unread = base();
        unread["runs"]["every_minutes"] = json!("60");
        assert_eq!(run_every_minutes(&section(unread)), None);
    }

    #[test]
    fn each_fault_names_its_path() {
        let mut odd = base();
        odd["extra"] = json!(1);
        odd["runs"] = json!({ "on": "host", "where": "mac" });
        odd["kinds"] = json!([
            { "name": "entry", "type": "core.note", "direction": "in" },
            { "name": "entry", "type": "rss.entry", "direction": "up", "default_mapping": [] },
        ]);
        let found = paths(odd);
        for path in [
            "/connector/extra",
            "/connector/runs/where",
            "/connector/kinds/0/type",
            "/connector/kinds/1/name",
            "/connector/kinds/1/direction",
            "/connector/kinds/1/default_mapping",
        ] {
            assert!(found.iter().any(|held| held == path), "{path}: {found:?}");
        }
        let mut empty = base();
        empty["kinds"] = json!([]);
        assert_eq!(paths(empty), ["/connector/kinds"]);
    }

    #[test]
    fn a_source_follows_a_keys_rules() {
        for (source, good) in [
            ("rss", true),
            ("Restored:x", false),
            ("OAUTH:x", false),
            ("connector-host:x", false),
            ("Import:x", false),
            (" rss", false),
            ("", false),
            ("..", false),
        ] {
            let mut held = base();
            held["source"] = json!(source);
            assert_eq!(paths(held).is_empty(), good, "{source}");
        }
        assert!(is_source(&"s".repeat(SOURCE_CAP)));
        assert!(!is_source(&"s".repeat(SOURCE_CAP + 1)));
    }

    #[test]
    fn a_settings_default_fits_its_kind_and_a_secret_has_none() {
        for (setting, path) in [
            (
                json!({ "name": "a", "label": "A", "kind": "number", "default": "5", "required": false }),
                "/connector/settings/0/default",
            ),
            (
                json!({ "name": "a", "label": "A", "kind": "text", "secret": true, "default": "x", "required": false }),
                "/connector/settings/0/default",
            ),
            (
                json!({ "name": "a", "label": "A", "kind": "choice", "required": false }),
                "/connector/settings/0/choices",
            ),
            (
                json!({ "name": "a", "label": "A", "kind": "text", "choices": ["x"], "required": false }),
                "/connector/settings/0/choices",
            ),
            (
                json!({ "name": "A", "label": "A", "kind": "text", "required": false }),
                "/connector/settings/0/name",
            ),
        ] {
            let mut held = base();
            held["settings"] = json!([setting]);
            assert_eq!(paths(held), [path]);
        }
    }

    #[test]
    fn a_sign_in_names_declared_settings_and_secrets() {
        let mut held = base();
        held["settings"] = json!([
            { "name": "id", "label": "ID", "kind": "text", "required": false },
            { "name": "token", "label": "Token", "kind": "text", "required": false },
        ]);
        held["sign_in"] = json!({
            "kind": "oauth2", "provider": "google", "scopes": [],
            "client_id_setting": "id", "client_secret_setting": "gone", "token_setting": "token",
        });
        assert_eq!(
            paths(held),
            [
                "/connector/sign_in/client_secret_setting",
                "/connector/sign_in/token_setting"
            ]
        );
    }

    #[test]
    fn a_sign_in_names_a_client_id_that_is_no_secret_and_three_settings() {
        let faults = |changed: Value| {
            let mut held = base();
            held["settings"] = json!([
                { "name": "id", "label": "ID", "kind": "text", "required": false },
                { "name": "secret", "label": "Secret", "kind": "text", "secret": true, "required": false },
                { "name": "token", "label": "Token", "kind": "text", "secret": true, "required": false },
            ]);
            held["sign_in"] = json!({
                "kind": "oauth2", "provider": "google", "scopes": [],
                "client_id_setting": "id", "client_secret_setting": "secret",
                "token_setting": "token",
            });
            for (key, name) in changed.as_object().unwrap() {
                held["sign_in"][key] = name.clone();
            }
            paths(held)
        };
        assert!(faults(json!({})).is_empty());
        for changed in ["secret", "token"] {
            assert_eq!(
                faults(json!({ "client_id_setting": changed })),
                ["/connector/sign_in/client_id_setting"]
            );
        }
        for changed in [
            json!({ "token_setting": "secret" }),
            json!({ "client_secret_setting": "token" }),
        ] {
            assert_eq!(faults(changed), ["/connector/sign_in/token_setting"]);
        }
        assert_eq!(
            faults(json!({ "client_secret_setting": "id", "token_setting": "id" })),
            [
                "/connector/sign_in/client_secret_setting",
                "/connector/sign_in/token_setting"
            ]
        );
    }

    #[test]
    fn a_folder_manifest_leaves_kind_types_unjudged() {
        let mut odd = base();
        odd["kinds"][0]["type"] = json!("elsewhere.entry");
        assert!(connector_faults(&section(odd), None, None).is_empty());
        assert_eq!(kind_types(&section(base())), ["rss.entry"]);
        assert_eq!(source(&section(base())), Some("rss"));
    }

    #[test]
    fn a_checked_sign_in_reads_whole_and_an_absent_one_reads_as_none() {
        assert_eq!(sign_in(&section(base())), Some(None));
        let mut held = base();
        held["sign_in"] = json!({
            "kind": "oauth2", "provider": "google", "scopes": ["a", "b"],
            "client_id_setting": "id", "client_secret_setting": "secret", "token_setting": "token",
        });
        let read = sign_in(&section(held.clone())).flatten().unwrap();
        assert_eq!(read.provider, "google");
        assert_eq!(read.scopes, ["a", "b"]);
        assert_eq!(read.token_setting, "token");
        held["sign_in"]["provider"] = json!("elsewhere");
        assert_eq!(sign_in(&section(held)), None);
    }

    #[test]
    fn a_value_fits_its_settings_kind_and_a_secret_is_used_as_written() {
        let mut held = base();
        held["settings"] = json!([
            { "name": "feed", "label": "Feed", "kind": "text", "required": true },
            { "name": "every", "label": "Every", "kind": "number", "default": 3, "required": false },
            { "name": "on", "label": "On", "kind": "boolean", "required": false },
            { "name": "order", "label": "Order", "kind": "choice", "choices": ["a", "b"], "required": false },
            { "name": "token", "label": "Token", "kind": "text", "secret": true, "required": true },
        ]);
        let declared = settings(&section(held)).unwrap();
        let [feed, every, on, order, token] = &declared[..] else {
            panic!("five settings");
        };
        assert_eq!(every.default, Some(json!(3)));
        assert!(token.secret && token.required && !feed.secret);
        for (setting, good, bad) in [
            (feed, json!(" padded is fine "), json!("")),
            (
                feed,
                json!("x".repeat(VALUE_CAP)),
                json!("x".repeat(VALUE_CAP + 1)),
            ),
            (every, json!(-1.5), json!("1")),
            (on, json!(false), json!(0)),
            (order, json!("b"), json!("c")),
            (token, json!("hush"), json!(" hush")),
        ] {
            assert_eq!(setting.refuses(&good), None, "{}", setting.name);
            let said = setting.refuses(&bad).unwrap();
            assert!(said.starts_with(&setting.name), "{said}");
            assert!(!said.contains("hush"), "{said}");
        }
    }

    #[test]
    fn a_secret_setting_is_text() {
        for kind in ["number", "boolean", "choice", "text"] {
            let mut held = base();
            let mut one = json!({ "name": "s", "label": "S", "kind": kind, "secret": true, "required": false });
            if kind == "choice" {
                one["choices"] = json!(["a"]);
            }
            held["settings"] = json!([one]);
            let expected: &[&str] = if kind == "text" {
                &[]
            } else {
                &["/connector/settings/0/secret"]
            };
            assert_eq!(paths(held), expected, "{kind}");
        }
    }

    #[test]
    fn only_a_text_setting_is_multiline_and_it_is_true_or_false() {
        for (kind, secret, multiline, expected) in [
            ("text", false, json!(true), None),
            ("text", true, json!(true), None),
            ("text", false, json!(false), None),
            (
                "number",
                false,
                json!(true),
                Some("/connector/settings/0/multiline"),
            ),
            (
                "boolean",
                false,
                json!(true),
                Some("/connector/settings/0/multiline"),
            ),
            (
                "choice",
                false,
                json!(true),
                Some("/connector/settings/0/multiline"),
            ),
            ("number", false, json!(false), None),
            (
                "text",
                false,
                json!("yes"),
                Some("/connector/settings/0/multiline"),
            ),
            (
                "text",
                false,
                json!(1),
                Some("/connector/settings/0/multiline"),
            ),
        ] {
            let mut held = base();
            let mut one = json!({ "name": "s", "label": "S", "kind": kind, "secret": secret, "multiline": multiline, "required": false });
            if kind == "choice" {
                one["choices"] = json!(["a"]);
            }
            held["settings"] = json!([one]);
            let expected: Vec<&str> = expected.into_iter().collect();
            assert_eq!(paths(held), expected, "{kind} {secret} {multiline}");
        }
    }

    #[test]
    fn a_setting_is_multiline_only_when_it_says_so() {
        let mut held = base();
        held["settings"] = json!([
            { "name": "a", "label": "A", "kind": "text", "multiline": true, "required": false },
            { "name": "b", "label": "B", "kind": "text", "required": false },
        ]);
        let listed = settings(&section(held)).unwrap();
        assert_eq!(
            listed.iter().map(|one| one.multiline).collect::<Vec<_>>(),
            [true, false]
        );
    }

    #[test]
    fn a_newer_version_keeps_a_value_whose_setting_keeps_its_kind_secrecy_and_choice() {
        let setting = |kind: &str, secret: bool, choices: &[&str]| {
            let mut held = base();
            let mut one = json!({ "name": "s", "label": "S", "kind": kind, "secret": secret, "required": false });
            if !choices.is_empty() {
                one["choices"] = json!(choices);
            }
            held["settings"] = json!([one]);
            settings(&section(held)).unwrap().remove(0)
        };
        let text = setting("text", false, &[]);
        assert!(text.keeps(&text, Some(&json!("x"))));
        assert!(!setting("number", false, &[]).keeps(&text, Some(&json!("x"))));
        assert!(!setting("text", true, &[]).keeps(&text, None));
        let wide = setting("choice", false, &["a", "b"]);
        assert!(setting("choice", false, &["b", "c"]).keeps(&wide, Some(&json!("b"))));
        assert!(!setting("choice", false, &["c"]).keeps(&wide, Some(&json!("b"))));
        let mut lines = text.clone();
        lines.multiline = true;
        assert!(lines.keeps(&text, Some(&json!("x"))));
        assert!(text.keeps(&lines, Some(&json!("x"))));
    }

    fn with_secret(inbound: Value) -> Value {
        let mut held = base();
        held["settings"] = json!([
            { "name": "signing_secret", "label": "Secret", "kind": "text", "secret": true, "required": false }
        ]);
        held["inbound"] = inbound;
        held
    }

    fn signed() -> Value {
        json!({
            "event_header": "X-Event",
            "events": { "entry": ["created"] },
            "when_any_kind": ["ping"],
            "signature": {
                "header": "X-Signature",
                "algorithm": "sha256",
                "encoding": "hex",
                "prefix": "sha256=",
                "secret": "signing_secret"
            }
        })
    }

    #[test]
    fn an_inbound_declaration_names_its_kinds_and_a_secret_setting() {
        let ok = with_secret(signed());
        assert!(paths(ok.clone()).is_empty());
        let read = inbound(&section(ok)).unwrap().unwrap();
        assert_eq!(read.event_header, "x-event");
        assert_eq!(read.events["entry"], ["created"]);
        assert_eq!(read.when_any_kind, ["ping"]);
        assert_eq!(read.signature.header, "x-signature");
        assert_eq!(read.signature.prefix, "sha256=");

        let mut missing = signed();
        missing.as_object_mut().unwrap().remove("signature");
        assert!(paths(with_secret(missing)).contains(&"/connector/inbound/signature".to_string()));

        let mut odd = signed();
        odd["signature"]["algorithm"] = json!("md5");
        odd["nope"] = json!(true);
        assert_eq!(
            paths(with_secret(odd)),
            [
                "/connector/inbound/nope",
                "/connector/inbound/signature/algorithm"
            ]
        );

        let mut dropped = signed();
        dropped["event_header"] = json!("Tailscale-Event");
        dropped["signature"]["header"] = json!("tailscale-signature");
        let refused = with_secret(dropped);
        assert_eq!(
            paths(refused.clone()),
            [
                "/connector/inbound/event_header",
                "/connector/inbound/signature/header"
            ]
        );
        assert_eq!(inbound(&section(refused)), None);

        let mut same = signed();
        same["signature"]["header"] = json!("x-event");
        let refused = with_secret(same);
        assert_eq!(
            paths(refused.clone()),
            ["/connector/inbound/signature/header"]
        );
        assert_eq!(inbound(&section(refused)), None);

        let mut unread = signed();
        unread["unread"] = json!(["pushed", "created", "ping"]);
        let refused = with_secret(unread);
        assert_eq!(
            paths(refused.clone()),
            ["/connector/inbound/unread/1", "/connector/inbound/unread/2"]
        );
        assert_eq!(inbound(&section(refused)), None);
        let mut apart = signed();
        apart["unread"] = json!(["pushed"]);
        assert_eq!(
            inbound(&section(with_secret(apart)))
                .unwrap()
                .unwrap()
                .unread,
            ["pushed"]
        );
        assert!(read.unread.is_empty());

        let mut named = signed();
        named["events"] = json!({ "other": ["created"] });
        named["signature"]["secret"] = json!("missing");
        assert_eq!(
            paths(with_secret(named)),
            [
                "/connector/inbound/events/other",
                "/connector/inbound/signature/secret"
            ]
        );
    }
}
