//! A plugin's types outlive its install record.

use std::sync::Arc;

use marfa_rules::plugin::{self, Version};
use marfa_rules::schema::{Obj, Problem};
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Value, json};

use super::App;
use super::access::{Caller, Level, Permission};
use super::answers::Listing;
use super::catalog::{self, Catalog, Origin, Snapshot};
use super::clock::Stamp;
use super::items::{self, Reader, reading};
use super::refusal::{Code, Refusal, Result};
use super::{connector_hosts, connector_settings, edge_types, types};

#[derive(Clone, Debug)]
pub struct Installed {
    pub name: String,
    pub version: String,
    pub manifest: Obj,
    pub edge_types: Vec<String>,
    pub fingerprint: String,
    pub installed_at: String,
    pub installed_by: Option<Value>,
    pub updated_at: String,
}

impl Installed {
    fn text(&self, key: &str) -> &str {
        self.manifest
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
    }
}

fn not_found(name: &str) -> Refusal {
    Refusal::new(
        Code::PluginNotFound,
        format!("No plugin named {name} is installed."),
    )
    .with_detail("name", name)
}

pub(crate) fn installed(tx: &Transaction<'_>, name: &str) -> Result<Option<Installed>> {
    row(tx, name)
}

fn row(tx: &Transaction<'_>, name: &str) -> Result<Option<Installed>> {
    let held: Option<Stored> = tx
        .query_row(
            "SELECT name, version, manifest, edge_types, fingerprint, installed_at, installed_by, \
             updated_at FROM plugins WHERE name = ?1",
            [name],
            stored,
        )
        .optional()?;
    held.map(read_row).transpose()
}

pub(super) fn bundle_of(tx: &Transaction<'_>, name: &str) -> Result<Option<Obj>> {
    Ok(row(tx, name)?.map(|held| held.manifest))
}

type Stored = (
    String,
    String,
    String,
    String,
    String,
    String,
    Option<String>,
    String,
);

fn stored(row: &rusqlite::Row<'_>) -> rusqlite::Result<Stored> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
    ))
}

fn read_row(
    (name, version, manifest, edge_types, fingerprint, installed_at, installed_by, updated_at): Stored,
) -> Result<Installed> {
    let Ok(Value::Object(manifest)) = serde_json::from_str::<Value>(&manifest) else {
        return Err(Refusal::internal(&format!(
            "the stored bundle of plugin {name} does not read"
        )));
    };
    let edge_types = edge_type_names(&serde_json::from_str(&edge_types).unwrap_or(Value::Null))
        .ok_or_else(|| {
            Refusal::internal(&format!("the edge types plugin {name} brought do not read"))
        })?;
    let installed_by = match installed_by {
        None => None,
        Some(text) => Some(serde_json::from_str(&text).map_err(|_| {
            Refusal::internal(&format!("who installed plugin {name} does not read"))
        })?),
    };
    if !plugin::is_sha256(&fingerprint) {
        return Err(Refusal::internal(&format!(
            "the stored fingerprint of plugin {name} does not read"
        )));
    }
    Ok(Installed {
        name,
        version,
        manifest,
        edge_types,
        fingerprint,
        installed_at,
        installed_by,
        updated_at,
    })
}

fn edge_type_names(value: &Value) -> Option<Vec<String>> {
    let mut names: Vec<String> = Vec::new();
    for held in value.as_array()? {
        let name = held.as_str()?;
        if names.iter().any(|seen| seen == name) {
            return None;
        }
        names.push(name.to_string());
    }
    Some(names)
}

pub fn find(tx: &Transaction<'_>, name: &str) -> Result<Option<Installed>> {
    row(tx, name)
}

fn rows(tx: &Transaction<'_>) -> Result<Vec<Installed>> {
    let mut statement = tx.prepare(
        "SELECT name, version, manifest, edge_types, fingerprint, installed_at, installed_by, \
         updated_at FROM plugins ORDER BY name",
    )?;
    let found = statement.query_map([], stored)?;
    let mut held = Vec::new();
    for read in found {
        held.push(read_row(read?)?);
    }
    Ok(held)
}

fn types_from(catalog: &Catalog, name: &str) -> Vec<String> {
    let mut ids: Vec<String> = catalog
        .provenance
        .iter()
        .filter(|(_, held)| held.origin.plugin() == Some(name))
        .map(|(id, _)| id.clone())
        .collect();
    ids.sort();
    ids
}

fn edge_types_held(installed: &Installed, catalog: &Catalog) -> Vec<String> {
    installed
        .edge_types
        .iter()
        .filter(|id| catalog.edge_type(id).is_some())
        .cloned()
        .collect()
}

fn presented(tx: &Transaction<'_>, installed: &Installed, catalog: &Catalog) -> Result<Value> {
    Ok(json!({
        "name": installed.name,
        "version": installed.version,
        "title": installed.text("title"),
        "description": installed.text("description"),
        "mark": installed.text("mark"),
        "maker": installed.text("maker"),
        "marfa": installed.text("marfa"),
        "types": types_from(catalog, &installed.name),
        "edge_types": edge_types_held(installed, catalog),
        "connector": installed.manifest.get("connector").cloned().unwrap_or(Value::Null),
        "connector_host": connector_hosts::host_of(tx, &installed.name)?,
        "fingerprint": installed.fingerprint,
        "installed_at": installed.installed_at,
        "installed_by": installed.installed_by.clone().unwrap_or(Value::Null),
        "updated_at": installed.updated_at,
    }))
}

pub(crate) fn connector_of(bundle: &Obj) -> Option<&Obj> {
    bundle.get("connector").and_then(Value::as_object)
}

/// Each `default_mapping` of the bundle's connector a save of the mapping would refuse, judged on
/// the types `catalog` holds. A default lands only on the kind's own type, which the key's type
/// map alone decides, so no caller's write is asked.
fn default_faults(catalog: &Catalog, bundle: &Obj) -> Vec<Problem> {
    connector_of(bundle).map_or_else(Vec::new, |section| {
        marfa_rules::plugin_connector::default_faults(section, &catalog.rules, |_| true)
    })
}

fn paths_of(faults: &[Problem]) -> String {
    let named: Vec<&str> = faults.iter().map(|fault| fault.path.as_str()).collect();
    named.join(", ")
}

fn require_same_connector(held: &Installed, bundle: &Obj) -> Result<()> {
    let Some(before) = connector_of(&held.manifest) else {
        return Ok(());
    };
    let before = marfa_rules::plugin_connector::source(before);
    let (path, message) = match connector_of(bundle) {
        None => (
            "connector",
            "the newer version has no connector".to_string(),
        ),
        Some(after) if marfa_rules::plugin_connector::source(after) != before => (
            "connector.source",
            format!(
                "the connector's source must stay {}",
                before.unwrap_or_default()
            ),
        ),
        Some(_) => return Ok(()),
    };
    Err(Refusal::new(
        Code::PluginNarrows,
        format!(
            "A newer version of a plugin keeps its connector and the connector's source: {message}."
        ),
    )
    .with_detail(
        "changes",
        vec![json!({ "type": null, "path": path, "message": message })],
    ))
}

pub struct Plugins;

impl Listing for Plugins {
    type Named = String;

    fn named(&self, read: &Reader<'_, '_>) -> Result<Vec<String>> {
        let mut statement = read.tx.prepare("SELECT name FROM plugins ORDER BY name")?;
        let names = statement.query_map([], |row| row.get(0))?;
        Ok(names.collect::<rusqlite::Result<_>>()?)
    }

    fn record(&self, read: &Reader<'_, '_>, name: &String) -> Result<Option<Value>> {
        row(read.tx, name)?
            .map(|installed| presented(read.tx, &installed, &read.catalog))
            .transpose()
    }
}

pub async fn get(app: &App, caller: &Caller, name: String) -> Result<Value> {
    reading(app, caller, move |read| {
        let installed = row(read.tx, &name)?.ok_or_else(|| not_found(&name))?;
        presented(read.tx, &installed, &read.catalog)
    })
    .await
}

fn problems_json(problems: &[Problem]) -> Vec<Value> {
    problems
        .iter()
        .map(|problem| json!({ "path": problem.path, "message": problem.message }))
        .collect()
}

fn require_shape(bundle: &Obj) -> Result<()> {
    let faults = plugin::bundle_faults(bundle);
    let (reserved, shape): (Vec<Problem>, Vec<Problem>) = faults
        .into_iter()
        .partition(|fault| fault.code == "forbidden");
    if !shape.is_empty() {
        let named: Vec<&str> = shape.iter().map(|fault| fault.path.as_str()).collect();
        return Err(Refusal::validation(format!(
            "The plugin bundle is not one this server installs: {}.",
            named.join(", ")
        ))
        .with_detail("errors", problems_json(&shape)));
    }
    if let Some(first) = reserved.first() {
        let root = bundle_ids(bundle, "types")
            .into_iter()
            .find_map(plugin::reserved_root)
            .unwrap_or_default();
        return Err(Refusal::new(Code::Forbidden, first.message.clone())
            .with_detail("namespace", root)
            .with_detail("errors", problems_json(&reserved)));
    }
    Ok(())
}

fn bundle_ids<'a>(bundle: &'a Obj, key: &str) -> Vec<&'a str> {
    bundle
        .get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| entry.get("id").and_then(Value::as_str))
        .collect()
}

fn bundle_objects(bundle: &Obj, key: &str) -> Vec<Obj> {
    bundle
        .get(key)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .cloned()
        .collect()
}

fn text(bundle: &Obj, key: &str) -> String {
    bundle
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn version_of(bundle: &Obj, key: &str) -> Result<Version> {
    Version::parse(&text(bundle, key))
        .ok_or_else(|| Refusal::internal("a checked bundle has no version"))
}

fn require_server(app: &App, bundle: &Obj) -> Result<()> {
    let marfa = version_of(bundle, "marfa")?;
    let server = Version::parse(app.release())
        .ok_or_else(|| Refusal::internal("this build's version does not read"))?;
    if plugin::server_takes(server, marfa) {
        return Ok(());
    }
    Err(Refusal::new(
        Code::PluginNeedsNewerServer,
        format!(
            "This plugin needs Marfa {marfa} or later, and this server runs {server}. Update the server, then install the plugin again."
        ),
    )
    .with_detail("marfa", marfa.to_string())
    .with_detail("server", server.to_string()))
}

fn require_install(caller: &Caller, bundle: &Obj, catalog: &Catalog) -> Result<()> {
    caller.require(Permission::SchemaWrite)?;
    for id in bundle_ids(bundle, "types") {
        caller.require_type(id, Level::Write)?;
    }
    edge_types::require_install_names(caller, catalog, &bundle_objects(bundle, "edge_types"))?;
    if bundle.get("connector").is_some_and(|held| !held.is_null()) {
        caller.require(Permission::ConnectorsManage)?;
    }
    Ok(())
}

fn changes_code_or_sign_in(held: &Installed, bundle: &Obj) -> bool {
    let (Some(before), Some(after)) = (connector_of(&held.manifest), connector_of(bundle)) else {
        return false;
    };
    code_apart_from_address(before) != code_apart_from_address(after)
        || before.get("sign_in") != after.get("sign_in")
}

fn code_apart_from_address(connector: &Obj) -> Option<Value> {
    let mut code = connector.get("code")?.clone();
    if let Some(members) = code.as_object_mut() {
        members.remove("url");
    }
    Some(code)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Installed,
    Updated,
    Unchanged,
}

impl Outcome {
    pub fn word(self) -> &'static str {
        match self {
            Outcome::Installed => "installed",
            Outcome::Updated => "updated",
            Outcome::Unchanged => "unchanged",
        }
    }
}

pub async fn install(
    app: &App,
    caller: &Caller,
    bundle: Obj,
    fingerprint: String,
) -> Result<(Outcome, Value)> {
    require_shape(&bundle)?;
    require_server(app, &bundle)?;
    let cache = app.catalog_handle();
    let seeds = app.settings.seeds();
    let answered = app
        .write(caller, "plugin.install", move |unit| {
            let caller = &unit.caller;
            let catalog = catalog::current(&cache, unit.tx(), Snapshot::Pending)?;
            require_install(caller, &bundle, &catalog)?;
            let name = text(&bundle, "name");
            let version = version_of(&bundle, "version")?;
            let held = row(unit.tx(), &name)?;
            if let Some(held) = &held {
                let installed = Version::parse(&held.version).ok_or_else(|| {
                    Refusal::internal(&format!("the installed version of {name} does not read"))
                })?;
                if version == installed {
                    if held.fingerprint != fingerprint {
                        return Err(Refusal::new(
                            Code::PluginVersionInstalled,
                            format!(
                                "{name} {installed} is installed with other contents."
                            ),
                        )
                        .with_detail("installed", installed.to_string())
                        .with_detail("fingerprint", held.fingerprint.clone())
                        .with_detail("sent", fingerprint.clone()));
                    }
                    return Ok((Outcome::Unchanged, presented(unit.tx(), held, &catalog)?));
                }
                if version < installed {
                    return Err(Refusal::new(
                        Code::PluginVersionOlder,
                        format!(
                            "Version {installed} of {name} is installed, and {version} is older. Remove the plugin first to install an older version."
                        ),
                    )
                    .with_detail("installed", installed.to_string())
                    .with_detail("version", version.to_string()));
                }
            }
            if let Some(held) = &held {
                require_same_connector(held, &bundle)?;
                if changes_code_or_sign_in(held, &bundle) {
                    caller.require_step_up(Permission::ConnectorsManage, &unit.at)?;
                }
            }
            let recorded = connector_hosts::record(unit.tx(), &name)?.is_some();
            let new_source = connector_of(&bundle)
                .and_then(marfa_rules::plugin_connector::source)
                .filter(|_| !recorded)
                .map(str::to_string);
            if let Some(source) = &new_source {
                connector_hosts::require_source_free(unit.tx(), source, &unit.at)?;
            }
            let definitions = bundle_objects(&bundle, "types");
            let origin = Origin::Plugin {
                name: name.clone(),
                version: version.to_string(),
            };
            let plan = types::write::plan_install(
                caller,
                &catalog,
                &name,
                &definitions,
                held.as_ref().map(|held| &held.manifest),
                || items::thinning::instance_policy(unit.tx(), &seeds),
                &unit.at,
            )?;
            edge_types::install(
                unit,
                &catalog,
                &name,
                &bundle_objects(&bundle, "edge_types"),
                &held
                    .as_ref()
                    .map(|held| bundle_objects(&held.manifest, "edge_types"))
                    .unwrap_or_default(),
            )?;
            let before = catalog::current(&cache, unit.tx(), Snapshot::Pending)?;
            types::write::write_install(unit, &cache, &before, plan, &origin)?;
            let after = catalog::current(&cache, unit.tx(), Snapshot::Pending)?;
            let faults = default_faults(&after, &bundle);
            if !faults.is_empty() {
                return Err(Refusal::validation(format!(
                    "The plugin's connector holds a default mapping this server refuses: {}.",
                    paths_of(&faults)
                ))
                .with_detail("errors", problems_json(&faults)));
            }
            let manifest = Value::Object(bundle.clone()).to_string();
            let mut brought = held.as_ref().map(|held| held.edge_types.clone()).unwrap_or_default();
            for id in bundle_ids(&bundle, "edge_types") {
                if !brought.iter().any(|seen| seen == id) {
                    brought.push(id.to_string());
                }
            }
            let by = caller.actor().to_string();
            unit.tx().execute(
                "INSERT INTO plugins (name, version, title, description, mark, maker, marfa, \
                 manifest, installed_at, installed_by, updated_at, fingerprint, edge_types) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?9, ?11, ?12) \
                 ON CONFLICT (name) DO UPDATE SET version = excluded.version, \
                 title = excluded.title, description = excluded.description, \
                 mark = excluded.mark, maker = excluded.maker, marfa = excluded.marfa, \
                 manifest = excluded.manifest, updated_at = excluded.updated_at, \
                 fingerprint = excluded.fingerprint, edge_types = excluded.edge_types",
                params![
                    name,
                    version.to_string(),
                    text(&bundle, "title"),
                    text(&bundle, "description"),
                    text(&bundle, "mark"),
                    text(&bundle, "maker"),
                    text(&bundle, "marfa"),
                    manifest,
                    unit.at,
                    by,
                    fingerprint,
                    Value::from(brought).to_string(),
                ],
            )?;
            if let Some(source) = &new_source {
                connector_hosts::add(unit.tx(), &name, source, &unit.at)?;
            }
            if let Some(before) = held.as_ref().filter(|_| recorded) {
                let after = row(unit.tx(), &name)?
                    .ok_or_else(|| Refusal::internal("an updated plugin has no record"))?;
                connector_settings::follow_update(unit.tx(), &name, before, &after)?;
            }
            unit.audit("plugin", &name, Some(json!({ "version": version.to_string() })))?;
            let after = catalog::current(&cache, unit.tx(), Snapshot::Pending)?;
            let installed = row(unit.tx(), &name)?
                .ok_or_else(|| Refusal::internal("an installed plugin has no record"))?;
            let outcome = if held.is_some() {
                Outcome::Updated
            } else {
                Outcome::Installed
            };
            Ok((outcome, presented(unit.tx(), &installed, &after)?))
        })
        .await?;
    Ok(answered)
}

pub async fn remove(app: &Arc<App>, caller: &Caller, name: String) -> Result<Value> {
    let cache = app.catalog_handle();
    let forgetting = (app.clone(), name.clone());
    app.write(caller, "plugin.remove", move |unit| {
        unit.caller.require(Permission::SchemaWrite)?;
        let held = row(unit.tx(), &name)?.ok_or_else(|| not_found(&name))?;
        if connector_of(&held.manifest).is_some() {
            unit.caller.require(Permission::ConnectorsManage)?;
        }
        let connector = connector_hosts::remove_for_plugin(unit, &name)?;
        unit.tx()
            .execute("DELETE FROM plugins WHERE name = ?1", [&name])?;
        unit.audit("plugin", &name, Some(json!({ "version": held.version })))?;
        let catalog = catalog::current(&cache, unit.tx(), Snapshot::Pending)?;
        let (removed, kept) = match connector {
            Some(stopped) => (stopped.removed, stopped.kept),
            None => (Value::Null, Value::Null),
        };
        unit.after.then(move |_| {
            let (app, name) = forgetting;
            app.access_tokens.forget(&name);
        });
        Ok(json!({
            "removed": { "name": held.name, "version": held.version, "connector": removed },
            "kept": {
                "types": types_from(&catalog, &name),
                "edge_types": edge_types_held(&held, &catalog),
                "connector": kept,
            },
        }))
    })
    .await
}

#[derive(Clone, Debug)]
pub struct Archived {
    pub name: String,
    line: Installed,
    row: usize,
}

pub fn archive_lines(tx: &Transaction<'_>) -> Result<Vec<Value>> {
    Ok(rows(tx)?
        .into_iter()
        .map(|held| {
            json!({ "plugin": {
                "name": held.name,
                "version": held.version,
                "bundle": held.manifest,
                "edge_types": held.edge_types,
                "fingerprint": held.fingerprint,
                "installed_at": held.installed_at,
                "installed_by": held.installed_by,
                "updated_at": held.updated_at,
            } })
        })
        .collect())
}

pub fn is_actor(value: &Value) -> bool {
    let Some(actor) = value.as_object() else {
        return false;
    };
    let text = |key: &str| actor.get(key).and_then(Value::as_str);
    actor.len() == 3
        && matches!(text("kind"), Some("local" | "key" | "browser" | "app"))
        && text("id").is_some_and(|id| !id.is_empty())
        && text("name").is_some()
}

pub fn archived(body: &Value, row: usize) -> std::result::Result<Archived, String> {
    let line = body.as_object().ok_or("is not an object")?;
    let read = |key: &str| line.get(key).and_then(Value::as_str).map(str::to_string);
    let bundle = line
        .get("bundle")
        .and_then(Value::as_object)
        .ok_or("names no bundle")?
        .clone();
    let name = read("name")
        .filter(|name| plugin::is_name(name))
        .ok_or("names no name")?;
    let version = read("version")
        .filter(|version| Version::parse(version).is_some())
        .ok_or("names no version")?;
    if bundle.get("name").and_then(Value::as_str) != Some(name.as_str())
        || bundle.get("version").and_then(Value::as_str) != Some(version.as_str())
    {
        return Err("names another name or version than its bundle".into());
    }
    let edge_types = line
        .get("edge_types")
        .and_then(edge_type_names)
        .filter(|names| names.iter().all(|id| marfa_rules::schema::edge_id(id)))
        .filter(|names| {
            bundle_ids(&bundle, "edge_types")
                .iter()
                .all(|id| names.iter().any(|name| name == id))
        })
        .ok_or("names no edge_types listing each edge type its bundle holds, once each")?;
    let stamped = |key: &str| {
        read(key)
            .filter(|at| Stamp::parsed(at).is_some())
            .ok_or_else(|| format!("names no {key} time in the stored form"))
    };
    let fingerprint = read("fingerprint")
        .filter(|held| plugin::is_sha256(held))
        .ok_or("names no fingerprint as a SHA-256 in lowercase hexadecimal")?;
    let installed_at = stamped("installed_at")?;
    let updated_at = stamped("updated_at")?;
    let installed_by = match line.get("installed_by") {
        Some(Value::Null) => None,
        Some(by) if is_actor(by) => Some(by.clone()),
        _ => return Err("names who installed it in no form a sign-in is named".into()),
    };
    Ok(Archived {
        name: name.clone(),
        line: Installed {
            name,
            version,
            manifest: bundle,
            edge_types,
            fingerprint,
            installed_at,
            installed_by,
            updated_at,
        },
        row,
    })
}

pub fn judge_restored(tx: &Transaction<'_>, caller: &Caller, archived: &[Archived]) -> Result<()> {
    for line in archived {
        if row(tx, &line.name)?.is_some() {
            continue;
        }
        let faults = plugin::restored_bundle_faults(&line.line.manifest);
        if !faults.is_empty() {
            return Err(Refusal::validation(format!(
                "Line {} of instance.ndjson.gz holds plugin {} with a bundle no restore takes: {}.",
                line.row,
                line.name,
                paths_of(&faults)
            ))
            .with_detail("entry", "instance.ndjson.gz")
            .with_detail("line", line.row)
            .with_detail("name", line.name.as_str())
            .with_detail("errors", problems_json(&faults)));
        }
        let Some(section) = connector_of(&line.line.manifest) else {
            continue;
        };
        let named = |refused: Refusal| refused.with_detail("plugin", line.name.as_str());
        for id in marfa_rules::plugin_connector::kind_types(section) {
            caller.require_type(id, Level::Write).map_err(named)?;
        }
        for id in bundle_ids(&line.line.manifest, "edge_types") {
            caller.require_edge(id, Level::Write).map_err(named)?;
        }
    }
    Ok(())
}

pub(crate) fn connectors_restoring<'a>(
    tx: &Transaction<'_>,
    archived: &'a [Archived],
) -> Result<Vec<(&'a str, &'a Obj)>> {
    let mut found = Vec::new();
    for line in archived {
        if let Some(section) = connector_of(&line.line.manifest)
            && row(tx, &line.name)?.is_none()
        {
            found.push((line.name.as_str(), section));
        }
    }
    Ok(found)
}

pub fn restore(
    tx: &Transaction<'_>,
    archived: &[Archived],
    at: &str,
) -> Result<(Vec<String>, usize)> {
    let (mut added, mut held) = (Vec::new(), 0);
    let mut connectors = Vec::new();
    for line in archived {
        let installed = &line.line;
        if row(tx, &installed.name)?.is_some() {
            held += 1;
            continue;
        }
        tx.execute(
            "INSERT INTO plugins (name, version, title, description, mark, maker, marfa, \
             manifest, installed_at, installed_by, updated_at, fingerprint, edge_types) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                installed.name,
                installed.version,
                installed.text("title"),
                installed.text("description"),
                installed.text("mark"),
                installed.text("maker"),
                installed.text("marfa"),
                Value::Object(installed.manifest.clone()).to_string(),
                installed.installed_at,
                installed.installed_by.as_ref().map(Value::to_string),
                installed.updated_at,
                installed.fingerprint,
                Value::from(installed.edge_types.clone()).to_string(),
            ],
        )?;
        if let Some(source) =
            connector_of(&installed.manifest).and_then(marfa_rules::plugin_connector::source)
        {
            connectors.push((installed.name.clone(), source.to_string()));
        }
        added.push(installed.name.clone());
    }
    connector_hosts::restore(tx, &connectors, at)?;
    Ok((added, held))
}
