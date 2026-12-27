use marfa_rules::connector::{self, Connector};
use marfa_rules::plugin_connector;
use marfa_rules::pointer::token;
use marfa_rules::schema::Problem;
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Map, Value, json};

use super::App;
use super::access::{Caller, Level, Permission};
use super::catalog::{self, Snapshot};
use super::clock::{Stamp, Unread, readable};
use super::connector_hosts::{self, Record};
use super::connectors;
use super::items;
use super::mapping;
use super::plugins;
use super::refusal::{Code, Refusal, Result};

pub const PREVIEW_LIFE_MS: i64 = 10 * 60 * 1000;
pub const PREVIEW_CAP: i64 = 20;
pub const RESULT_CAP: usize = 65_536;
pub const ERROR_CAP: usize = 500;
pub const PAUSED: &str = "connector.pause";
pub const RESUMED: &str = "connector.resume";
pub const RUN_REQUESTED: &str = "connector.run_request";
pub const INTERVAL_SET: &str = "connector.interval";
pub const INTERVAL_CLEARED: &str = "connector.interval_clear";
const PREVIEW_REQUESTED: &str = "connector.preview_request";
const PREVIEW_ANSWERED: &str = "connector.preview_answer";
const STATUSES: [&str; 3] = ["pending", "ready", "failed"];

fn not_installed(name: &str) -> Refusal {
    Refusal::new(
        Code::PluginNotFound,
        format!("No plugin named {name} is installed."),
    )
    .with_detail("name", name)
}

fn no_connector(name: &str) -> Refusal {
    Refusal::new(
        Code::PluginConnectorNotFound,
        format!("Plugin {name} has no connector."),
    )
    .with_detail("name", name)
}

fn paused_refusal(name: &str) -> Refusal {
    Refusal::new(
        Code::ConnectorPaused,
        format!("The connector of plugin {name} is paused. Resume it, then ask it to run."),
    )
    .with_detail("plugin", name)
}

fn preview_not_found(id: &str) -> Refusal {
    Refusal::new(
        Code::ConnectorPreviewNotFound,
        format!("The plugin holds no mapping preview {id}, or it has expired."),
    )
    .with_detail("id", id)
}

fn invalid(what: &str, problems: &[Problem]) -> Refusal {
    let named: Vec<&str> = problems
        .iter()
        .map(|problem| problem.path.as_str())
        .collect();
    Refusal::validation(format!("{what}: {}.", named.join(", "))).with_detail(
        "errors",
        problems
            .iter()
            .map(|problem| json!({ "path": problem.path, "message": problem.message }))
            .collect::<Vec<_>>(),
    )
}

fn problem(path: &str, message: &str) -> Problem {
    Problem {
        path: path.to_string(),
        code: "invalid",
        message: message.to_string(),
        hint: None,
    }
}

#[derive(Clone, Copy)]
enum Door {
    Owner,
    Reader,
    Connector,
}

struct Held {
    name: String,
    connector: Connector,
    record: Record,
    paused: bool,
    run_requested_at: Option<String>,
    declared_every: i64,
    chosen_every: Option<i64>,
}

impl Held {
    fn every(&self) -> i64 {
        self.chosen_every.unwrap_or(self.declared_every)
    }
}

fn declared_every(name: &str, manifest: &Map<String, Value>) -> Result<i64> {
    manifest
        .get("connector")
        .and_then(Value::as_object)
        .and_then(plugin_connector::run_every_minutes)
        .ok_or_else(|| {
            Refusal::unread(&format!(
                "how often the connector of plugin {name} declares it runs does not read"
            ))
        })
}

fn held(tx: &Transaction<'_>, caller: &Caller, name: &str, door: Door) -> Result<Held> {
    let installed = plugins::find(tx, name)?;
    let connector = installed
        .as_ref()
        .and_then(|installed| connector::connector_of(&installed.manifest));
    let source = connector
        .as_ref()
        .map(|connector| connector.source.as_str());
    match door {
        Door::Owner => caller.require(Permission::ConnectorsManage)?,
        Door::Reader => caller.require_mapping_reader(source)?,
        Door::Connector => caller.require_connector_source(source.unwrap_or_default())?,
    }
    let installed = installed.ok_or_else(|| not_installed(name))?;
    let connector = connector.ok_or_else(|| no_connector(name))?;
    let record = connector_hosts::record(tx, &installed.name)?
        .filter(|record| record.source == connector.source)
        .ok_or_else(|| no_connector(name))?;
    let owner = chosen(tx, &installed.name)?;
    let declared_every = declared_every(&installed.name, &installed.manifest)?;
    Ok(Held {
        name: installed.name,
        connector,
        record,
        paused: owner.paused,
        run_requested_at: owner.run_requested_at,
        declared_every,
        chosen_every: owner.run_every_minutes,
    })
}

pub(crate) struct Chosen {
    paused: bool,
    run_requested_at: Option<String>,
    run_every_minutes: Option<i64>,
}

pub(crate) fn chosen(tx: &Transaction<'_>, plugin: &str) -> Result<Chosen> {
    let (paused, asked, every): (i64, Option<String>, Option<i64>) = tx
        .prepare_cached(
            "SELECT paused, run_requested_at, run_every_minutes \
             FROM plugin_connectors WHERE plugin = ?1",
        )?
        .query_row([plugin], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .optional()?
        .ok_or_else(|| no_connector(plugin))?;
    if let Some(asked) = &asked {
        Stamp::read(asked)?;
    }
    if every.is_some_and(|every| !plugin_connector::is_run_interval(every)) {
        return Err(Refusal::unread(&format!(
            "how often the owner chose the connector of plugin {plugin} runs does not read"
        )));
    }
    let paused = match paused {
        0 => false,
        1 => true,
        _ => {
            return Err(Refusal::unread(&format!(
                "whether the connector of plugin {plugin} is paused does not read"
            )));
        }
    };
    Ok(Chosen {
        paused,
        run_requested_at: asked,
        run_every_minutes: every,
    })
}

pub(crate) struct Expected {
    pub plugin: String,
    pub source: String,
    pub host: String,
    pub paused: bool,
    pub from: Option<Stamp>,
}

pub(crate) fn expected(tx: &Transaction<'_>) -> Result<Vec<Expected>> {
    let mut statement = tx.prepare_cached(
        "SELECT c.plugin, c.source, h.name, c.paused, c.expected_from FROM plugin_connectors AS c \
         JOIN connector_hosts AS h ON h.id = c.host_id ORDER BY c.plugin",
    )?;
    let rows = statement.query_map([], |row| {
        let from: Option<String> = row.get(4)?;
        Ok(Expected {
            plugin: row.get(0)?,
            source: row.get(1)?,
            host: row.get(2)?,
            paused: row.get(3)?,
            // A time that does not read is one connector's, and must not end the check of every other.
            from: from.and_then(|from| Stamp::read(&from).ok()),
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn expect_from(tx: &Transaction<'_>, source: &str, at: &str) -> Result<()> {
    tx.prepare_cached("UPDATE plugin_connectors SET expected_from = ?2 WHERE source = ?1")?
        .execute(params![source, at])?;
    Ok(())
}

fn pending_count(tx: &Transaction<'_>, plugin: &str, at: &str) -> Result<i64> {
    Ok(tx
        .prepare_cached(
            "SELECT count(*) FROM connector_previews \
             WHERE plugin = ?1 AND status = 'pending' AND expires_at > ?2",
        )?
        .query_row(params![plugin, at], |row| row.get(0))?)
}

fn answered(tx: &Transaction<'_>, held: &Held, at: &str) -> Result<Value> {
    let registration = match held.record.key_id.as_deref() {
        Some(key_id) => connectors::registration_of_key(tx, key_id)?,
        None => None,
    };
    let (mapping_version, rewrites) = mapping::standing(tx, &held.name)?;
    Ok(json!({
        "plugin": held.name,
        "source": held.record.source,
        "host": held.record.host_id,
        "host_sandbox": connector_hosts::sandbox_of_key(tx, held.record.key_id.as_deref(), at)?,
        "registration": registration,
        "paused": held.paused,
        "run_requested_at": held.run_requested_at,
        "mapping_version": mapping_version,
        "rewrites": rewrites,
        "previews": pending_count(tx, &held.name, at)?,
        "run_every_minutes": held.every(),
        "run_every_minutes_default": held.declared_every,
        "run_every_minutes_set": held.chosen_every,
        "held_sources": mapping::connector_sources(tx)?,
    }))
}

pub async fn read(app: &App, caller: &Caller, name: String) -> Result<Value> {
    connectors::reading(app, caller, move |tx, caller, at| {
        let held = held(tx, caller, &name, Door::Reader)?;
        answered(tx, &held, at)
    })
    .await
}

pub async fn pause(app: &App, caller: &Caller, name: String, paused: bool) -> Result<Value> {
    let action = if paused { PAUSED } else { RESUMED };
    app.write(caller, action, move |unit| {
        let mut held = held(unit.tx(), &unit.caller, &name, Door::Owner)?;
        unit.tx().execute(
            "UPDATE plugin_connectors SET paused = ?2, \
             run_requested_at = CASE WHEN ?2 = 1 THEN NULL ELSE run_requested_at END, \
             expected_from = CASE WHEN paused = 1 AND ?2 = 0 THEN ?3 ELSE expected_from END, \
             updated_at = ?3 WHERE plugin = ?1",
            params![held.name, paused, unit.at],
        )?;
        unit.audit("plugin", &held.name, None)?;
        held.paused = paused;
        if paused {
            held.run_requested_at = None;
        }
        answered(unit.tx(), &held, &unit.at)
    })
    .await
}

pub async fn run(app: &App, caller: &Caller, name: String) -> Result<Value> {
    app.write(caller, RUN_REQUESTED, move |unit| {
        let mut held = held(unit.tx(), &unit.caller, &name, Door::Owner)?;
        if held.paused {
            return Err(paused_refusal(&held.name));
        }
        unit.tx().execute(
            "UPDATE plugin_connectors SET run_requested_at = ?2, updated_at = ?2 WHERE plugin = ?1",
            params![held.name, unit.at],
        )?;
        unit.audit("plugin", &held.name, None)?;
        held.run_requested_at = Some(unit.at.clone());
        answered(unit.tx(), &held, &unit.at)
    })
    .await
}

pub async fn set_interval(app: &App, caller: &Caller, name: String, minutes: i64) -> Result<Value> {
    app.write(caller, INTERVAL_SET, move |unit| {
        let mut held = held(unit.tx(), &unit.caller, &name, Door::Owner)?;
        if held.chosen_every != Some(minutes) {
            unit.tx().execute(
                "UPDATE plugin_connectors SET run_every_minutes = ?2, updated_at = ?3 \
                 WHERE plugin = ?1",
                params![held.name, minutes, unit.at],
            )?;
            unit.audit(
                "plugin",
                &held.name,
                Some(json!({ "every_minutes": minutes })),
            )?;
            held.chosen_every = Some(minutes);
        }
        answered(unit.tx(), &held, &unit.at)
    })
    .await
}

pub async fn clear_interval(app: &App, caller: &Caller, name: String) -> Result<Value> {
    app.write(caller, INTERVAL_CLEARED, move |unit| {
        let mut held = held(unit.tx(), &unit.caller, &name, Door::Owner)?;
        if held.chosen_every.is_some() {
            unit.tx().execute(
                "UPDATE plugin_connectors SET run_every_minutes = NULL, updated_at = ?2 \
                 WHERE plugin = ?1",
                params![held.name, unit.at],
            )?;
            unit.audit("plugin", &held.name, None)?;
            held.chosen_every = None;
        }
        answered(unit.tx(), &held, &unit.at)
    })
    .await
}

pub fn interval_of(body: &Map<String, Value>) -> Result<i64> {
    let mut problems: Vec<Problem> = body
        .keys()
        .filter(|key| key.as_str() != "every_minutes")
        .map(|key| {
            problem(
                &format!("/{}", token(key)),
                "The body takes only every_minutes.",
            )
        })
        .collect();
    let minutes = body
        .get("every_minutes")
        .and_then(Value::as_i64)
        .filter(|minutes| plugin_connector::is_run_interval(*minutes));
    if minutes.is_none() {
        problems.push(problem(
            "/every_minutes",
            "every_minutes must be a whole number from 5 to 1440. To go back to the plugin's own interval, delete the choice.",
        ));
    }
    match minutes {
        Some(minutes) if problems.is_empty() => Ok(minutes),
        _ => Err(invalid(
            "The interval is not one a connector runs at",
            &problems,
        )),
    }
}

/// Clears the plugin's run request only when the run names that same instant.
pub(crate) fn run_reported(tx: &Transaction<'_>, source: &str, acted_on: &str) -> Result<()> {
    let Some(plugin) = connector_hosts::plugin_holding(tx, source)? else {
        return Ok(());
    };
    let Some(asked) = chosen(tx, &plugin)?.run_requested_at else {
        return Ok(());
    };
    if Stamp::read(acted_on)? == Stamp::read(&asked)? {
        tx.execute(
            "UPDATE plugin_connectors SET run_requested_at = NULL WHERE plugin = ?1",
            [&plugin],
        )?;
    }
    Ok(())
}

struct Preview {
    id: String,
    kind: String,
    item_id: Option<String>,
    mapping: Option<String>,
    status: String,
    result: Option<String>,
    error: Option<String>,
    created_at: String,
    expires_at: String,
    answered_at: Option<String>,
}

const PREVIEW_COLUMNS: &str =
    "id, kind, item_id, mapping, status, result, error, created_at, expires_at, answered_at";

fn preview_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Preview> {
    Ok(Preview {
        id: row.get(0)?,
        kind: row.get(1)?,
        item_id: row.get(2)?,
        mapping: row.get(3)?,
        status: row.get(4)?,
        result: row.get(5)?,
        error: row.get(6)?,
        created_at: row.get(7)?,
        expires_at: row.get(8)?,
        answered_at: row.get(9)?,
    })
}

impl Preview {
    fn to_json(&self) -> Result<Value> {
        let parsed = |text: &Option<String>, what: &str| -> Result<Value> {
            text.as_deref()
                .map(serde_json::from_str::<Value>)
                .transpose()
                .map(Option::unwrap_or_default)
                .map_err(|_| {
                    Refusal::unread(&format!("the {what} of preview {} does not read", self.id))
                })
        };
        if !STATUSES.contains(&self.status.as_str()) {
            return Err(Refusal::unread(&format!(
                "the status of preview {} does not read",
                self.id
            )));
        }
        Ok(json!({
            "id": self.id,
            "kind": self.kind,
            "item_id": self.item_id,
            "mapping": parsed(&self.mapping, "mapping")?,
            "status": self.status,
            "result": parsed(&self.result, "result")?,
            "error": self.error,
            "created_at": self.created_at,
            "expires_at": self.expires_at,
            "answered_at": self.answered_at,
        }))
    }
}

impl Preview {
    fn target(&self, tx: &Transaction<'_>, held: &Held) -> Result<Option<String>> {
        let unread =
            || Refusal::unread(&format!("the mapping of preview {} does not read", self.id));
        if let Some(draft) = &self.mapping {
            return serde_json::from_str::<Value>(draft)
                .ok()
                .and_then(|draft| Some(draft.get("target_type")?.as_str()?.to_string()))
                .map(Some)
                .ok_or_else(unread);
        }
        mapping::target_of(tx, &held.name, &held.connector, &self.kind)
    }
}

fn live_preview(tx: &Transaction<'_>, plugin: &str, id: &str, at: &str) -> Result<Preview> {
    tx.prepare_cached(&format!(
        "SELECT {PREVIEW_COLUMNS} FROM connector_previews \
         WHERE plugin = ?1 AND id = ?2 AND expires_at > ?3"
    ))?
    .query_row(params![plugin, id, at], preview_row)
    .optional()?
    .ok_or_else(|| preview_not_found(id))
}

struct Asked {
    kind: String,
    item_id: Option<String>,
    mapping: Option<Value>,
}

fn asked(
    tx: &Transaction<'_>,
    body: &Value,
    plugin: &str,
    connector: &Connector,
    rules: &marfa_rules::catalog::Catalog,
    may_write: impl Fn(&str) -> bool,
) -> Result<Asked> {
    let what = "The preview cannot be asked for";
    let Some(held) = body.as_object() else {
        return Err(invalid(
            what,
            &[problem("", "Must be an object holding kind.")],
        ));
    };
    let mut problems: Vec<Problem> = held
        .keys()
        .filter(|member| !["kind", "item_id", "mapping"].contains(&member.as_str()))
        .map(|member| {
            problem(
                &format!("/{}", token(member)),
                "Is not a member of a preview request.",
            )
        })
        .collect();
    let kind = held
        .get("kind")
        .and_then(Value::as_str)
        .and_then(|name| connector.kind(name));
    if kind.is_none() {
        problems.push(problem("/kind", "Must name a kind this connector brings."));
    }
    let item_id = match held.get("item_id") {
        None | Some(Value::Null) => None,
        Some(Value::String(id)) => {
            let under = items::type_and_source_of(tx, id)?
                .is_some_and(|(_, source)| source == connector.source);
            if !under {
                problems.push(problem(
                    "/item_id",
                    "Must be the id of an item this connector brought.",
                ));
            }
            Some(id.clone())
        }
        Some(_) => {
            problems.push(problem("/item_id", "Must be the id of an item, as text."));
            None
        }
    };
    let mapping = match held.get("mapping") {
        None | Some(Value::Null) => None,
        Some(draft @ Value::Object(_)) => match kind {
            Some(kind) => {
                let stored = mapping::saved_kinds(tx, plugin)?;
                match connector::read_draft(
                    draft,
                    stored.as_ref(),
                    connector,
                    kind,
                    rules,
                    "/mapping",
                    &may_write,
                ) {
                    Ok(entry) => Some(entry.to_json()),
                    Err(faults) => {
                        problems.extend(faults);
                        None
                    }
                }
            }
            None => None,
        },
        Some(_) => {
            problems.push(problem("/mapping", "Must be an object: a kind's mapping."));
            None
        }
    };
    match kind {
        Some(kind) if problems.is_empty() => Ok(Asked {
            kind: kind.name.clone(),
            item_id,
            mapping,
        }),
        _ => Err(invalid(what, &problems)),
    }
}

pub async fn request_preview(
    app: &App,
    caller: &Caller,
    name: String,
    body: Value,
) -> Result<Value> {
    let cache = app.catalog_handle();
    app.write(caller, PREVIEW_REQUESTED, move |unit| {
        let held = held(unit.tx(), &unit.caller, &name, Door::Owner)?;
        let catalog = catalog::current(&cache, unit.tx(), Snapshot::Pending)?;
        let asked = asked(
            unit.tx(),
            &body,
            &held.name,
            &held.connector,
            &catalog.rules,
            |target| unit.caller.require_type(target, Level::Write).is_ok(),
        )?;
        unit.tx().execute(
            "DELETE FROM connector_previews WHERE plugin = ?1 AND expires_at <= ?2",
            params![held.name, unit.at],
        )?;
        make_room(unit.tx(), &held.name)?;
        let preview = Preview {
            id: uuid::Uuid::now_v7().to_string(),
            kind: asked.kind,
            item_id: asked.item_id,
            mapping: asked.mapping.as_ref().map(Value::to_string),
            status: "pending".to_string(),
            result: None,
            error: None,
            created_at: unit.at.clone(),
            expires_at: unit.instant.plus_ms(PREVIEW_LIFE_MS)?.text(),
            answered_at: None,
        };
        unit.tx().execute(
            "INSERT INTO connector_previews (id, plugin, kind, item_id, mapping, status, \
             created_at, expires_at) VALUES (?1, ?2, ?3, ?4, ?5, 'pending', ?6, ?7)",
            params![
                preview.id,
                held.name,
                preview.kind,
                preview.item_id,
                preview.mapping,
                preview.created_at,
                preview.expires_at
            ],
        )?;
        preview.to_json()
    })
    .await
}

pub const PREVIEWS_UNREAD: Unread<'static> = Unread {
    table: "connector_previews",
    time: "expires_at",
    scope: "1",
};

pub fn remove_expired_previews(tx: &Transaction<'_>, cutoff: Stamp, limit: i64) -> Result<i64> {
    let removed = tx.execute(
        &format!(
            "DELETE FROM connector_previews WHERE id IN ( \
             SELECT id FROM connector_previews WHERE {} AND expires_at <= ?1 LIMIT ?2)",
            readable("expires_at")
        ),
        params![cutoff, limit],
    )?;
    Ok(i64::try_from(removed).unwrap_or(i64::MAX))
}

fn make_room(tx: &Transaction<'_>, plugin: &str) -> Result<()> {
    let held: i64 = tx
        .prepare_cached("SELECT count(*) FROM connector_previews WHERE plugin = ?1")?
        .query_row([plugin], |row| row.get(0))?;
    if held < PREVIEW_CAP {
        return Ok(());
    }
    let removed = tx.execute(
        "DELETE FROM connector_previews WHERE rowid = (SELECT rowid FROM connector_previews \
         WHERE plugin = ?1 AND status IN ('ready', 'failed') ORDER BY created_at, rowid LIMIT 1)",
        [plugin],
    )?;
    if removed == 0 {
        return Err(Refusal::new(
            Code::ConnectorPreviewsFull,
            format!(
                "Plugin {plugin} already has {PREVIEW_CAP} mapping previews waiting on its connector."
            ),
        )
        .with_detail("limit", PREVIEW_CAP));
    }
    Ok(())
}

pub fn checked_status(status: Option<String>) -> Result<Option<String>> {
    match status {
        Some(status) if !STATUSES.contains(&status.as_str()) => {
            Err(Refusal::validation("status is pending, ready or failed.")
                .with_detail("field", "status"))
        }
        status => Ok(status),
    }
}

pub async fn list_previews(
    app: &App,
    caller: &Caller,
    name: String,
    status: Option<String>,
) -> Result<Value> {
    connectors::reading(app, caller, move |tx, caller, at| {
        let held = held(tx, caller, &name, Door::Reader)?;
        let mut statement = tx.prepare_cached(&format!(
            "SELECT {PREVIEW_COLUMNS} FROM connector_previews \
             WHERE plugin = ?1 AND expires_at > ?2 AND (?3 IS NULL OR status = ?3) \
             ORDER BY created_at, rowid"
        ))?;
        let rows = statement.query_map(params![held.name, at, status], preview_row)?;
        let mut data = Vec::new();
        for row in rows {
            data.push(row?.to_json()?);
        }
        Ok(json!({ "data": data, "next_cursor": null }))
    })
    .await
}

pub async fn read_preview(app: &App, caller: &Caller, name: String, id: String) -> Result<Value> {
    connectors::reading(app, caller, move |tx, caller, at| {
        let held = held(tx, caller, &name, Door::Reader)?;
        live_preview(tx, &held.name, &id, at)?.to_json()
    })
    .await
}

const RESULT_MEMBERS: [&str; 5] = ["type", "properties", "title", "tags", "source_item"];

fn result_faults(result: &Map<String, Value>, target: Option<&str>) -> Vec<Problem> {
    let mut problems: Vec<Problem> = result
        .keys()
        .filter(|member| !RESULT_MEMBERS.contains(&member.as_str()))
        .map(|member| {
            problem(
                &format!("/result/{}", token(member)),
                "Is not a member of a rendered result.",
            )
        })
        .collect();
    match target {
        Some(target) if result.get("type").and_then(Value::as_str) == Some(target) => {}
        Some(target) => problems.push(problem(
            "/result/type",
            &format!("Must be the kind's target type, {target}."),
        )),
        None => problems.push(problem(
            "/result/type",
            "The connector no longer has the kind, so nothing can be rendered for it.",
        )),
    }
    if !result.get("properties").is_some_and(Value::is_object) {
        problems.push(problem(
            "/result/properties",
            "Must be an object of the rendered fields.",
        ));
    }
    if result.get("title").is_some_and(|title| !title.is_string()) {
        problems.push(problem("/result/title", "Must be text."));
    }
    if result.get("tags").is_some_and(|tags| {
        !tags
            .as_array()
            .is_some_and(|tags| tags.iter().all(Value::is_string))
    }) {
        problems.push(problem("/result/tags", "Must be a list of text."));
    }
    if result
        .get("source_item")
        .is_some_and(|item| !item.is_string() && !item.is_null())
    {
        problems.push(problem(
            "/result/source_item",
            "Must be the id of the item rendered, or null.",
        ));
    }
    problems
}

fn answer_of(body: &Value, target: Option<&str>) -> Result<(Option<String>, Option<String>)> {
    let what = "The answer cannot be kept";
    let Some(held) = body.as_object() else {
        return Err(invalid(
            what,
            &[problem("", "Must be an object holding result or error.")],
        ));
    };
    let mut problems: Vec<Problem> = held
        .keys()
        .filter(|member| *member != "result" && *member != "error")
        .map(|member| {
            problem(
                &format!("/{}", token(member)),
                "Is not a member of a preview's answer.",
            )
        })
        .collect();
    let result = match held.get("result") {
        None => None,
        Some(result @ Value::Object(members)) => {
            problems.extend(result_faults(members, target));
            let text = result.to_string();
            if text.len() > RESULT_CAP {
                problems.push(problem(
                    "/result",
                    &format!("Must be at most {RESULT_CAP} bytes written as JSON."),
                ));
            }
            Some(text)
        }
        Some(_) => {
            problems.push(problem(
                "/result",
                "Must be an object: the rendered fields.",
            ));
            None
        }
    };
    let error = match held.get("error") {
        None => None,
        Some(Value::String(text)) if (1..=ERROR_CAP).contains(&text.chars().count()) => {
            Some(text.clone())
        }
        Some(_) => {
            problems.push(problem(
                "/error",
                &format!("Must be text of 1 to {ERROR_CAP} characters."),
            ));
            None
        }
    };
    let given = [held.contains_key("result"), held.contains_key("error")];
    if given == [false, false] {
        problems.push(problem("", "Must hold result or error."));
    } else if given == [true, true] {
        problems.push(problem("", "Must hold result or error, not both."));
    }
    if problems.is_empty() {
        Ok((result, error))
    } else {
        Err(invalid(what, &problems))
    }
}

pub async fn answer_preview(
    app: &App,
    caller: &Caller,
    name: String,
    id: String,
    body: Value,
) -> Result<Value> {
    app.write(caller, PREVIEW_ANSWERED, move |unit| {
        let held = held(unit.tx(), &unit.caller, &name, Door::Connector)?;
        let mut preview = live_preview(unit.tx(), &held.name, &id, &unit.at)?;
        let target = preview.target(unit.tx(), &held)?;
        let (result, error) = answer_of(&body, target.as_deref())?;
        if preview.status != "pending" {
            return Err(Refusal::new(
                Code::ConnectorPreviewAnswered,
                format!("The connector already answered preview {id}."),
            )
            .with_detail("id", id.as_str())
            .with_detail("status", preview.status.as_str()));
        }
        preview.status = if result.is_some() { "ready" } else { "failed" }.to_string();
        unit.tx().execute(
            "UPDATE connector_previews SET status = ?3, result = ?4, error = ?5, answered_at = ?6 \
             WHERE plugin = ?1 AND id = ?2",
            params![held.name, id, preview.status, result, error, unit.at],
        )?;
        preview.result = result;
        preview.error = error;
        preview.answered_at = Some(unit.at.clone());
        preview.to_json()
    })
    .await
}

pub(crate) fn for_host(
    tx: &Transaction<'_>,
    plugin: &str,
    manifest: &Map<String, Value>,
) -> Result<Map<String, Value>> {
    let owner = chosen(tx, plugin)?;
    let every = match owner.run_every_minutes {
        Some(chosen) => chosen,
        None => declared_every(plugin, manifest)?,
    };
    let mut members = Map::new();
    members.insert("paused".into(), owner.paused.into());
    members.insert("run_requested_at".into(), owner.run_requested_at.into());
    members.insert("run_every_minutes".into(), every.into());
    Ok(members)
}
