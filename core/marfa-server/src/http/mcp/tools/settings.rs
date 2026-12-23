use std::sync::Arc;

use serde_json::{Map, Value, json};

use super::{Definition, step_up};
use crate::app::App;
use crate::app::access::{Caller, Permission};
use crate::app::config::{self, Mode, Request};
use crate::app::refusal::{Code, Refusal};
use crate::http::mcp::results::{ANSWER_BUDGET_CHARS, Outcome, Stop, fit_list};
use crate::settings::registry::{ENTRIES, SIGN_IN_ADDRESS};

pub const READ_NAME: &str = "marfa_settings";
pub const CHANGE_NAME: &str = "marfa_change_settings";

const ROOM: usize = ANSWER_BUDGET_CHARS - 2_000;

const NOT_OFFERED: &str = "not_offered_over_mcp";
const SIGN_IN_ADDRESS_WITHHELD: &str = "sign_in_address is not changed from a tool: moving it ends every sign-in, this app's own included, and a passkey belongs to the address it was made at. The owner moves it with `marfa config set sign_in_address <address>` or from an app, then signs in again at the new address. Nothing changed.";

// The body holds each setting at its root, and the tool's arguments hold them under `settings`.
fn under_settings(refusal: Refusal) -> Refusal {
    refusal.repointed(|path| {
        let key = path.split('/').nth(1).unwrap_or_default();
        if ENTRIES.iter().any(|entry| entry.key == key) {
            format!("/settings{path}")
        } else {
            path.to_string()
        }
    })
}

pub fn read_definition() -> Definition {
    Definition {
        name: READ_NAME,
        title: "Read the instance's settings",
        description: "Use to see the instance's name, its enforcement levers and every setting: its value, its default, the rule it follows and whether a secret is set. A secret's value is never shown.",
        input: json!({
            "type": "object",
            "properties": {},
            "additionalProperties": false,
        }),
        output: json!({
            "type": "object",
            "properties": {
                "instance_id": { "type": "string" },
                "name": { "type": "string" },
                "enforcement": { "type": "object" },
                "enforcement_revision": { "type": "string" },
                "settings": { "type": "array", "items": { "type": "object" } },
                "start_only": { "type": "array", "items": { "type": "object" } },
                "left_out": { "type": "integer" },
            },
            "required": ["instance_id", "settings"],
        }),
        annotations: super::reads(),
        meta: None,
    }
}

pub fn change_definition() -> Definition {
    Definition {
        name: CHANGE_NAME,
        title: "Change the instance's settings",
        description: "Use to change the instance's name, its enforcement levers or its settings, as PATCH /config does: a value sets it, null returns it to its default. To change enforcement, read marfa_settings first and send its enforcement_revision, so a change made meanwhile is not undone. A source allow-list is stored even where nothing may write a listed type; the answer's types_without_writer names them, so tell the person. Changing whether the instance reaches private addresses, where it keeps files or where it backs up needs the person to have signed in to this app recently; if they have not, ask them to sign in to this app's connection again (re-authenticate it, not only reconnect). Moving sign_in_address is not offered here.",
        input: json!({
            "type": "object",
            "properties": {
                "name": { "type": ["string", "null"], "description": "The instance's name; null removes it." },
                "enforcement": { "type": ["object", "null"],
                    "description": "The enforcement levers: strict_mode, source_allowlist and source_filter; null removes them." },
                "enforcement_revision": { "type": "string",
                    "description": "The enforcement_revision marfa_settings answered with the enforcement you are changing. Refused if the enforcement has changed since." },
                "settings": { "type": "object",
                    "description": "Setting keys, as marfa_settings lists them, to their new values; null returns one to its default." },
            },
            "additionalProperties": false,
        }),
        output: json!({
            "type": "object",
            "properties": {
                "instance_id": { "type": "string" },
                "name": { "type": "string" },
                "enforcement": { "type": "object" },
                "enforcement_revision": { "type": "string" },
                "types_without_writer": { "type": "array", "items": { "type": "string" } },
            },
        }),
        annotations: json!({
            "readOnlyHint": false,
            "destructiveHint": true,
            "idempotentHint": true,
            "openWorldHint": true,
        }),
        meta: None,
    }
}

pub async fn read(app: &Arc<App>, caller: &Caller) -> Outcome {
    caller.require(Permission::ConfigManage)?;
    let document = config::read(app).await?;
    let listed = config::listing(app).await?;
    let lines = listed["data"].as_array().cloned().unwrap_or_default();
    let (kept, left_out) = fit_list(lines, ROOM);
    let mut answer = Map::new();
    for name in ["instance_id", "name", "enforcement", "enforcement_revision"] {
        if let Some(value) = document.get(name) {
            answer.insert(name.into(), value.clone());
        }
    }
    answer.insert("settings".into(), Value::Array(kept));
    answer.insert("start_only".into(), listed["start_only"].clone());
    if left_out > 0 {
        answer.insert("left_out".into(), left_out.into());
    }
    Ok(Value::Object(answer))
}

pub async fn change(app: &Arc<App>, caller: &Caller, arguments: Map<String, Value>) -> Outcome {
    caller.require(Permission::ConfigManage)?;
    let mut body = Map::new();
    for name in ["name", "enforcement"] {
        if let Some(value) = arguments.get(name) {
            body.insert(name.into(), value.clone());
        }
    }
    if let Some(Value::Object(settings)) = arguments.get("settings") {
        if settings.contains_key(SIGN_IN_ADDRESS.entry.key) {
            return Err(Stop::coded(NOT_OFFERED, SIGN_IN_ADDRESS_WITHHELD));
        }
        for (key, value) in settings {
            if key == "name" || key == "enforcement" || !ENTRIES.iter().any(|e| e.key == key) {
                return Err(Stop::invalid(format!(
                    "{key} is not a setting. Read the keys with marfa_settings."
                )));
            }
            body.insert(key.clone(), value.clone());
        }
    }
    if body.is_empty() {
        return Err(Stop::invalid(
            "Name what to change: name, enforcement or settings.",
        ));
    }
    let mut allowed = vec!["name", "enforcement", config::ENFORCEMENT_REVISION];
    allowed.extend(ENTRIES.iter().map(|entry| entry.key));
    if let Some(revision) = arguments.get(config::ENFORCEMENT_REVISION) {
        body.insert(config::ENFORCEMENT_REVISION.into(), revision.clone());
    }
    let request = Request::from_body(Mode::Patch, &body, &allowed, app.settings.sealer())
        .map_err(under_settings)?;
    match config::update(app, caller, request)
        .await
        .map_err(under_settings)
    {
        Ok(answer) => Ok(answer),
        Err(refusal) if refusal.code == Code::VersionConflict => Err(Stop::refused(refusal).with(
            "hint",
            "Read the settings again with marfa_settings, decide whether your change still applies, and send the enforcement_revision it answers.",
        )),
        Err(refusal) => Err(step_up::refused(app, caller, refusal).await),
    }
}
