use std::collections::BTreeSet;
use std::net::IpAddr;

use marfa_rules::plugin_connector;
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Map, Value, json};

use super::App;
use super::access::{Axis, Caller, Grants, Level, Permission};
use super::answers::Listing;
use super::auth::limits::{connector_link_lanes, hold_to};
use super::catalog;
use super::clock::Stamp;
use super::connector_control;
use super::connectors;
use super::items::Reader;
use super::keys::{self, Maker};
use super::mapping;
use super::plugins;
use super::refusal::{Code, Refusal, Result};
use super::sources::CONNECTOR_HOST;
use super::unit::Unit;

pub const LINK_LIFE_MS: i64 = 15 * 60 * 1000;
pub const NAME_CAP: usize = 100;
const CODE_PREFIX: &str = "marfa_l1_";
const CODE_BYTES: usize = 32;
pub const CREATED: &str = "connector_host.create";
pub const LINKED: &str = "connector_host.link";
pub const REDEEMED: &str = "connector_host.redeem";
pub const REMOVED: &str = "connector_host.remove";
pub const ASSIGNED: &str = "plugin.connector_assign";
pub const KEY_MINTED: &str = "connector.key_mint";
const SEEN: &str = "connector_host.seen";
const SANDBOX_REPORTED: &str = "connector_host.sandbox";
const SANDBOX_WARNING: &str = "At its last reported start, this connector ran without the operating-system sandbox. The host's usual limits still applied.";

#[derive(Clone, Debug)]
pub struct Record {
    pub plugin: String,
    pub id: Option<String>,
    pub source: String,
    pub host_id: Option<String>,
    pub key_id: Option<String>,
    sandbox_mode: Option<String>,
    sandbox_start_sequence: i64,
}

#[derive(Clone, Debug)]
struct Host {
    id: String,
    name: String,
    key_id: Option<String>,
    last_seen_at: Option<String>,
    created_at: String,
    updated_at: String,
}

fn host_not_found(id: &str) -> Refusal {
    Refusal::new(
        Code::ConnectorHostNotFound,
        format!("No connector host has the id {id}."),
    )
    .with_detail("id", id)
}

fn link_not_found() -> Refusal {
    Refusal::new(
        Code::ConnectorLinkNotFound,
        "This link does not connect a host: it was used or replaced, it ended, or its host was removed. Make a fresh link.",
    )
}

fn plugin_not_found(name: &str) -> Refusal {
    Refusal::new(
        Code::PluginNotFound,
        format!("No plugin named {name} is installed and assigned to this host."),
    )
    .with_detail("name", name)
}

fn no_connector(name: &str) -> Refusal {
    Refusal::new(
        Code::ConnectorNotFound,
        format!("Plugin {name} has no connector."),
    )
    .with_detail("plugin", name)
}

fn hosts_only() -> Refusal {
    Refusal::new(
        Code::Forbidden,
        "Only a connector host's own key reaches this.",
    )
}

pub fn source_held_by_plugin(source: &str, plugin: &str) -> Refusal {
    Refusal::new(
        Code::ConnectorSourceHeld,
        format!("The connector of plugin {plugin} holds the source {source}."),
    )
    .with_detail("source", source)
    .with_detail("plugin", plugin)
}

fn source_held_by_key(source: &str, key_id: &str) -> Refusal {
    Refusal::new(
        Code::ConnectorSourceHeld,
        format!("A live key holds the source {source}. Revoke it, then install again."),
    )
    .with_detail("source", source)
    .with_detail("key_id", key_id)
}

fn record_of(row: &rusqlite::Row<'_>) -> rusqlite::Result<Record> {
    Ok(Record {
        plugin: row.get(0)?,
        source: row.get(1)?,
        host_id: row.get(2)?,
        key_id: row.get(3)?,
        id: row.get(4)?,
        sandbox_mode: row.get(5)?,
        sandbox_start_sequence: row.get(6)?,
    })
}

pub(crate) fn record(tx: &Transaction<'_>, plugin: &str) -> Result<Option<Record>> {
    Ok(tx
        .prepare_cached(
            "SELECT plugin, source, host_id, key_id, id, sandbox_mode, sandbox_start_sequence \
             FROM plugin_connectors WHERE plugin = ?1",
        )?
        .query_row([plugin], record_of)
        .optional()?)
}

pub(crate) fn record_of_key(tx: &Transaction<'_>, key_id: &str) -> Result<Option<Record>> {
    Ok(tx
        .prepare_cached(
            "SELECT plugin, source, host_id, key_id, id, sandbox_mode, sandbox_start_sequence \
             FROM plugin_connectors WHERE key_id = ?1",
        )?
        .query_row([key_id], record_of)
        .optional()?)
}

pub(crate) fn record_of_live_key(tx: &Transaction<'_>, key_id: &str) -> Result<Record> {
    record_of_key(tx, key_id)?.ok_or_else(|| {
        Refusal::internal("a live key holds a registration and is no plugin's connector key")
    })
}

pub(crate) fn records(tx: &Transaction<'_>) -> Result<Vec<Record>> {
    let mut statement = tx.prepare_cached(
        "SELECT plugin, source, host_id, key_id, id, sandbox_mode, sandbox_start_sequence \
         FROM plugin_connectors ORDER BY plugin",
    )?;
    let rows = statement.query_map([], record_of)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn plugin_holding(tx: &Transaction<'_>, source: &str) -> Result<Option<String>> {
    Ok(tx
        .prepare_cached("SELECT plugin FROM plugin_connectors WHERE source = ?1")?
        .query_row([source], |row| row.get(0))
        .optional()?)
}

pub(crate) fn plugin_sources(tx: &Transaction<'_>) -> Result<Vec<String>> {
    let mut statement =
        tx.prepare_cached("SELECT source FROM plugin_connectors ORDER BY source")?;
    let rows = statement.query_map([], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn sources(tx: &Transaction<'_>) -> Result<BTreeSet<String>> {
    let mut statement = tx.prepare_cached(
        "SELECT source FROM plugin_connectors \
         UNION SELECT s.source FROM plugin_connectors p \
         JOIN api_keys k ON k.source = p.source AND k.revoked_at IS NULL \
         JOIN api_key_sources s ON s.key_id = k.id",
    )?;
    let rows = statement.query_map([], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(crate) fn require_source_free(tx: &Transaction<'_>, source: &str, at: &str) -> Result<()> {
    if let Some(plugin) = plugin_holding(tx, source)? {
        return Err(source_held_by_plugin(source, &plugin));
    }
    if let Some(key_id) = keys::oldest_holding(tx, source, at)? {
        return Err(source_held_by_key(source, &key_id));
    }
    Ok(())
}

pub(crate) fn add(tx: &Transaction<'_>, plugin: &str, source: &str, at: &str) -> Result<()> {
    tx.execute(
        "INSERT INTO plugin_connectors (plugin, source, id, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?4)",
        params![plugin, source, uuid::Uuid::now_v7().to_string(), at],
    )?;
    Ok(())
}

pub(crate) fn host_of(tx: &Transaction<'_>, plugin: &str) -> Result<Option<String>> {
    Ok(record(tx, plugin)?.and_then(|record| record.host_id))
}

fn live(tx: &Transaction<'_>, key_id: Option<&str>, at: &str) -> Result<bool> {
    match key_id {
        Some(id) => keys::stands(tx, id, at),
        None => Ok(false),
    }
}

fn forget_connector_key(unit: &Unit<'_, '_>, plugin: &str) -> Result<()> {
    unit.tx().execute(
        "UPDATE plugin_connectors SET key_id = NULL, sandbox_mode = NULL, sandbox_start_sequence = 0, \
         updated_at = ?2 WHERE plugin = ?1",
        params![plugin, unit.at],
    )?;
    Ok(())
}

fn end_connector_key(unit: &Unit<'_, '_>, record: &Record) -> Result<Option<String>> {
    let ended = match record.key_id.as_deref() {
        Some(id) if keys::unrevoked_by_id(unit.tx(), id)?.is_some() => {
            keys::end(unit, id)?;
            Some(id.to_string())
        }
        _ => None,
    };
    forget_connector_key(unit, &record.plugin)?;
    Ok(ended)
}

pub(crate) fn host_of_key(tx: &Transaction<'_>, key_id: &str) -> Result<Option<String>> {
    Ok(tx
        .prepare_cached("SELECT id FROM connector_hosts WHERE key_id = ?1")?
        .query_row([key_id], |row| row.get(0))
        .optional()?)
}

pub(crate) fn end_minted_keys(unit: &Unit<'_, '_>, host_id: &str) -> Result<()> {
    // The host key is in this set until it is revoked, and ending it calls this again.
    let minted = keys::live_of_host(unit.tx(), host_id, &unit.at)?;
    for id in &minted {
        keys::end(unit, id)?;
    }
    for record in assigned(unit.tx(), host_id)? {
        if record
            .key_id
            .as_deref()
            .is_some_and(|id| minted.iter().any(|ended| ended == id))
        {
            forget_connector_key(unit, &record.plugin)?;
        }
    }
    Ok(())
}

pub(crate) struct Removed {
    pub removed: Value,
    pub kept: Value,
}

pub(crate) fn remove_for_plugin(unit: &Unit<'_, '_>, plugin: &str) -> Result<Option<Removed>> {
    let Some(record) = record(unit.tx(), plugin)? else {
        return Ok(None);
    };
    let key_id = end_connector_key(unit, &record)?;
    let registrations: Vec<String> = connectors::remove_of_source(unit, &record.source)?
        .into_iter()
        .collect();
    let kept = connectors::Kept::of(unit.tx(), &record.source)?;
    unit.tx()
        .execute("DELETE FROM plugin_connectors WHERE plugin = ?1", [plugin])?;
    Ok(Some(Removed {
        removed: json!({
            "source": record.source,
            "key_id": key_id,
            "registrations": registrations,
        }),
        kept: json!({
            "source": record.source,
            "state": kept.state,
            "agreements": kept.agreements,
            "purged_links": kept.purged_links,
        }),
    }))
}

fn host_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Host> {
    Ok(Host {
        id: row.get(0)?,
        name: row.get(1)?,
        key_id: row.get(2)?,
        last_seen_at: row.get(3)?,
        created_at: row.get(4)?,
        updated_at: row.get(5)?,
    })
}

const HOST_COLUMNS: &str = "id, name, key_id, last_seen_at, created_at, updated_at";

fn host(tx: &Transaction<'_>, id: &str) -> Result<Option<Host>> {
    Ok(tx
        .prepare_cached(&format!(
            "SELECT {HOST_COLUMNS} FROM connector_hosts WHERE id = ?1"
        ))?
        .query_row([id], host_row)
        .optional()?)
}

fn found(tx: &Transaction<'_>, id: &str) -> Result<Host> {
    host(tx, id)?.ok_or_else(|| host_not_found(id))
}

fn assigned(tx: &Transaction<'_>, host_id: &str) -> Result<Vec<Record>> {
    let mut statement = tx.prepare_cached(
        "SELECT plugin, source, host_id, key_id, id, sandbox_mode, sandbox_start_sequence \
         FROM plugin_connectors WHERE host_id = ?1 \
         ORDER BY plugin",
    )?;
    let rows = statement.query_map([host_id], record_of)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn link_expires_at(tx: &Transaction<'_>, host_id: &str, at: &str) -> Result<Option<String>> {
    let held: Option<String> = tx
        .prepare_cached("SELECT expires_at FROM connector_host_links WHERE host_id = ?1")?
        .query_row([host_id], |row| row.get(0))
        .optional()?;
    let now = Stamp::read(at)?;
    Ok(match held {
        Some(end) if Stamp::read(&end)? > now => Some(end),
        _ => None,
    })
}

fn presented(tx: &Transaction<'_>, host: &Host, at: &str) -> Result<Value> {
    let mut connectors = Vec::new();
    for record in assigned(tx, &host.id)? {
        let installed = plugins::installed(tx, &record.plugin)?
            .ok_or_else(|| Refusal::internal("a plugin's connector outlived its plugin"))?;
        connectors.push(json!({
            "plugin": record.plugin,
            "version": installed.version,
            "key_minted": live(tx, record.key_id.as_deref(), at)?,
        }));
    }
    Ok(json!({
        "id": host.id,
        "name": host.name,
        "created_at": host.created_at,
        "updated_at": host.updated_at,
        "last_seen_at": host.last_seen_at,
        "linked": live(tx, host.key_id.as_deref(), at)?,
        "link_expires_at": link_expires_at(tx, &host.id, at)?,
        "connectors": connectors,
    }))
}

pub struct LinkCode {
    plain: String,
    hash: String,
}

fn new_code(app: &App) -> Result<LinkCode> {
    let mut bytes = [0u8; CODE_BYTES];
    getrandom::fill(&mut bytes).map_err(|_| Refusal::internal("no randomness was available"))?;
    let plain = format!("{CODE_PREFIX}{}", hex::encode(bytes));
    let hash = keys::digest_of(&app.settings.start.key_salt, &plain)?;
    Ok(LinkCode { plain, hash })
}

fn store_link(unit: &Unit<'_, '_>, host_id: &str, code: &LinkCode) -> Result<String> {
    let expires_at = Stamp::read(&unit.at)?.plus_ms(LINK_LIFE_MS)?.text();
    unit.tx().execute(
        "INSERT INTO connector_host_links (host_id, code_hash, expires_at, created_at) \
         VALUES (?1, ?2, ?3, ?4) ON CONFLICT (host_id) DO UPDATE SET \
         code_hash = excluded.code_hash, expires_at = excluded.expires_at, \
         created_at = excluded.created_at",
        params![host_id, code.hash, expires_at, unit.at],
    )?;
    Ok(expires_at)
}

fn linked_answer(
    origin: &str,
    tx: &Transaction<'_>,
    host: &Host,
    code: &str,
    expires_at: &str,
    at: &str,
) -> Result<Value> {
    Ok(json!({
        "host": presented(tx, host, at)?,
        "link": format!("{origin}/connect#{code}"),
        "code": code,
        "expires_at": expires_at,
    }))
}

pub fn checked_name(value: Option<&Value>) -> Result<String> {
    let name = value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|name| !name.is_empty() && name.chars().count() <= NAME_CAP);
    name.map(str::to_string).ok_or_else(|| {
        Refusal::validation(format!(
            "name must be text of 1 to {NAME_CAP} characters once trimmed."
        ))
        .with_detail(
            "errors",
            vec![json!({ "path": "/name", "message": "name is required: text of 1 to 100 characters" })],
        )
    })
}

pub async fn create(app: &App, caller: &Caller, name: Option<Value>) -> Result<Value> {
    caller.require(Permission::ConnectorsManage)?;
    let name = checked_name(name.as_ref())?;
    let code = new_code(app)?;
    let origin = app.addresses().sign_in().origin().to_string();
    app.write(caller, CREATED, move |unit| {
        unit.caller
            .require_step_up(Permission::ConnectorsManage, &unit.at)?;
        let id = uuid::Uuid::now_v7().to_string();
        unit.tx().execute(
            "INSERT INTO connector_hosts (id, name, created_at, updated_at) VALUES (?1, ?2, ?3, ?3)",
            params![id, name, unit.at],
        )?;
        let expires_at = store_link(unit, &id, &code)?;
        unit.audit("connector_host", &id, Some(json!({ "name": name })))?;
        let host = found(unit.tx(), &id)?;
        linked_answer(&origin, unit.tx(), &host, &code.plain, &expires_at, &unit.at)
    })
    .await
}

pub async fn link(app: &App, caller: &Caller, id: String) -> Result<Value> {
    let code = new_code(app)?;
    let origin = app.addresses().sign_in().origin().to_string();
    app.write(caller, LINKED, move |unit| {
        unit.caller.require(Permission::ConnectorsManage)?;
        let host = found(unit.tx(), &id)?;
        unit.caller
            .require_step_up(Permission::ConnectorsManage, &unit.at)?;
        let expires_at = store_link(unit, &id, &code)?;
        unit.tx().execute(
            "UPDATE connector_hosts SET updated_at = ?2 WHERE id = ?1",
            params![id, unit.at],
        )?;
        unit.audit("connector_host", &id, None)?;
        linked_answer(
            &origin,
            unit.tx(),
            &host,
            &code.plain,
            &expires_at,
            &unit.at,
        )
    })
    .await
}

pub struct ConnectorHosts;

impl Listing for ConnectorHosts {
    type Named = String;

    fn named(&self, read: &Reader<'_, '_>) -> Result<Vec<String>> {
        read.caller.require(Permission::ConnectorsManage)?;
        let mut statement = read
            .tx
            .prepare_cached("SELECT id FROM connector_hosts ORDER BY created_at, id")?;
        let ids = statement.query_map([], |row| row.get(0))?;
        Ok(ids.collect::<rusqlite::Result<_>>()?)
    }

    fn record(&self, read: &Reader<'_, '_>, id: &String) -> Result<Option<Value>> {
        host(read.tx, id)?
            .map(|host| presented(read.tx, &host, &read.at))
            .transpose()
    }
}

pub async fn get(app: &App, caller: &Caller, id: String) -> Result<Value> {
    connectors::reading(app, caller, move |tx, caller, at| {
        caller.require(Permission::ConnectorsManage)?;
        presented(tx, &found(tx, &id)?, at)
    })
    .await
}

pub async fn remove(app: &App, caller: &Caller, id: String) -> Result<Value> {
    app.write(caller, REMOVED, move |unit| {
        unit.caller.require(Permission::ConnectorsManage)?;
        let host = found(unit.tx(), &id)?;
        let ending = keys::live_of_host(unit.tx(), &id, &unit.at)?;
        for key_id in &ending {
            keys::end(unit, key_id)?;
        }
        let unassigned: Vec<String> = assigned(unit.tx(), &id)?
            .into_iter()
            .map(|record| record.plugin)
            .collect();
        unit.tx().execute(
            "UPDATE plugin_connectors SET host_id = NULL, key_id = NULL, sandbox_mode = NULL, sandbox_start_sequence = 0, updated_at = ?2 \
             WHERE host_id = ?1",
            params![id, unit.at],
        )?;
        unit.tx()
            .execute("DELETE FROM connector_hosts WHERE id = ?1", [&id])?;
        unit.audit(
            "connector_host",
            &id,
            Some(json!({ "revoked_keys": ending.len(), "unassigned": unassigned })),
        )?;
        Ok(json!({
            "removed": { "id": host.id, "name": host.name },
            "revoked_keys": ending.len(),
            "unassigned": unassigned,
        }))
    })
    .await
}

pub fn hold_redeem(app: &App, address: Option<IpAddr>) -> Result<()> {
    hold_to(
        app,
        connector_link_lanes(address),
        "Too many links tried from this address. Try again later.",
    )
}

/// The managing permission, judged before a door reads its body.
pub fn require_manager(caller: &Caller) -> Result<()> {
    caller.require(Permission::ConnectorsManage)
}

pub async fn redeem(app: &App, code: Option<Value>) -> Result<Value> {
    let code = match code {
        Some(Value::String(code)) => code,
        _ => {
            return Err(
                Refusal::validation("code must be the text of a one-time link.").with_detail(
                    "errors",
                    vec![json!({ "path": "/code", "message": "code is required, as text" })],
                ),
            );
        }
    };
    let digest = keys::digest_of(&app.settings.start.key_salt, &code)?;
    let (plain, hash) = keys::new_secret(app)?;
    app.write(&Caller::Server, REDEEMED, move |unit| {
        let held: Option<(String, String)> = unit
            .tx()
            .prepare_cached(
                "SELECT host_id, expires_at FROM connector_host_links WHERE code_hash = ?1",
            )?
            .query_row([&digest], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?;
        let Some((host_id, expires_at)) = held else {
            return Err(link_not_found());
        };
        if Stamp::read(&expires_at)? <= Stamp::read(&unit.at)? {
            return Err(link_not_found());
        }
        let host = found(unit.tx(), &host_id)?;
        unit.tx().execute(
            "DELETE FROM connector_host_links WHERE host_id = ?1",
            [&host_id],
        )?;
        if let Some(old) = host.key_id.as_deref() {
            if keys::unrevoked_by_id(unit.tx(), old)?.is_some() {
                keys::end(unit, old)?;
            } else {
                end_minted_keys(unit, &host_id)?;
            }
        }
        unit.tx().execute(
            "UPDATE plugin_connectors SET sandbox_mode = NULL, sandbox_start_sequence = 0 \
             WHERE host_id = ?1 AND sandbox_mode IS NOT NULL",
            [&host_id],
        )?;
        let grants = Grants {
            permissions: vec![Permission::ConnectorsHost],
            ..Grants::default()
        };
        let key = keys::given(
            format!("Connector host {}", host.name),
            format!("{CONNECTOR_HOST}{host_id}"),
            grants,
            "library",
            Maker::Host(host_id.clone()),
            &unit.at,
        );
        keys::store_given(unit, &key, &hash)?;
        unit.tx().execute(
            "UPDATE connector_hosts SET key_id = ?2, updated_at = ?3 WHERE id = ?1",
            params![host_id, key.id, unit.at],
        )?;
        unit.audit(
            "connector_host",
            &host_id,
            Some(json!({ "key_id": key.id })),
        )?;
        Ok(json!({
            "host": { "id": host.id, "name": host.name },
            "key": plain,
            "key_id": key.id,
        }))
    })
    .await
}

pub(crate) fn own_host(caller: &Caller) -> Result<String> {
    caller.host_id().map(str::to_string).ok_or_else(hosts_only)
}

pub async fn own(app: &App, caller: &Caller) -> Result<Value> {
    app.write(caller, SEEN, move |unit| {
        let host_id = own_host(&unit.caller)?;
        let host = found(unit.tx(), &host_id)?;
        unit.tx().execute(
            "UPDATE connector_hosts SET last_seen_at = ?2 WHERE id = ?1",
            params![host_id, unit.at],
        )?;
        let mut connectors = Vec::new();
        for record in assigned(unit.tx(), &host_id)? {
            let installed = plugins::installed(unit.tx(), &record.plugin)?
                .ok_or_else(|| Refusal::internal("a plugin's connector outlived its plugin"))?;
            let registration = match record.key_id.as_deref() {
                Some(key_id) => connectors::registration_of_key(unit.tx(), key_id)?,
                None => None,
            };
            let key_minted = live(unit.tx(), record.key_id.as_deref(), &unit.at)?;
            let mut connector = json!({
                "plugin": record.plugin,
                "version": installed.version,
                "fingerprint": installed.fingerprint,
                "connector": installed.manifest.get("connector").cloned().unwrap_or(Value::Null),
                "registration_id": registration,
                "key_minted": key_minted,
                "sandbox_start_sequence": if key_minted { record.sandbox_start_sequence } else { 0 },
                "key_id": record.key_id.filter(|_| key_minted),
            });
            if let Value::Object(members) = &mut connector {
                members.extend(connector_control::for_host(unit.tx(), &record.plugin, &installed.manifest)?);
            }
            connectors.push(connector);
        }
        Ok(json!({ "id": host.id, "name": host.name, "connectors": connectors }))
    })
    .await
}

fn sandbox_answer(mode: &str) -> Option<Value> {
    let warning = match mode {
        "on" => None,
        "off" => Some(SANDBOX_WARNING),
        _ => return None,
    };
    Some(json!({ "mode": mode, "warning": warning }))
}

pub(crate) fn sandbox_of_key(
    tx: &Transaction<'_>,
    key_id: Option<&str>,
    at: &str,
) -> Result<Value> {
    let Some(key_id) = key_id else {
        return Ok(Value::Null);
    };
    let mut statement = tx.prepare_cached(
        "SELECT pc.sandbox_mode, h.key_id FROM plugin_connectors pc \
         JOIN connector_hosts h ON h.id = pc.host_id \
         WHERE pc.key_id = ?1 AND pc.sandbox_mode IS NOT NULL",
    )?;
    let report: Option<(String, Option<String>)> = statement
        .query_row([key_id], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?;
    let Some((mode, host_key)) = report else {
        return Ok(Value::Null);
    };
    if !keys::stands(tx, key_id, at)? || !live(tx, host_key.as_deref(), at)? {
        return Ok(Value::Null);
    }
    sandbox_answer(&mode)
        .ok_or_else(|| Refusal::unread("the connector host's sandbox mode does not read"))
}

pub async fn report_sandbox(
    app: &App,
    caller: &Caller,
    plugin: String,
    key_id: String,
    mode: String,
    sequence: i64,
) -> Result<Value> {
    app.write(caller, SANDBOX_REPORTED, move |unit| {
        let host = own_host(&unit.caller)?;
        let answer =
            sandbox_answer(&mode).ok_or_else(|| Refusal::validation("mode must be on or off."))?;
        let assignment = record(unit.tx(), &plugin)?
            .filter(|assignment| {
                assignment.host_id.as_deref() == Some(host.as_str())
                    && assignment.key_id.as_deref() == Some(key_id.as_str())
            })
            .ok_or_else(|| plugin_not_found(&plugin))?;
        if !keys::stands(unit.tx(), &key_id, &unit.at)? {
            return Err(plugin_not_found(&plugin));
        }
        let mode_changed = assignment.sandbox_mode.as_deref() != Some(mode.as_str());
        if sequence == assignment.sandbox_start_sequence && !mode_changed {
            return Ok(answer);
        }
        if sequence <= assignment.sandbox_start_sequence {
            return Err(Refusal::new(Code::Conflict, "A report already exists for this or a later connector start."));
        }
        unit.tx().execute(
            "UPDATE plugin_connectors SET sandbox_mode = ?2, sandbox_start_sequence = ?3 WHERE plugin = ?1",
            params![plugin, mode, sequence],
        )?;
        if mode_changed {
            unit.audit(
                "plugin",
                &plugin,
                Some(json!({ "host": host, "mode": mode })),
            )?;
        }
        Ok(answer)
    })
    .await
}

pub(crate) fn type_problems(tx: &Transaction<'_>, key_id: &str) -> Result<Map<String, Value>> {
    let mut problems = Map::new();
    let (Some(Record { plugin, .. }), Some(key)) = (
        record_of_key(tx, key_id)?,
        keys::unrevoked_by_id(tx, key_id)?,
    ) else {
        return Ok(problems);
    };
    let held = key.grants.map(Axis::Type);
    for id in mapping::own_types_landed_on(tx, &plugin)? {
        if Axis::Type.level(held, &id) == Level::Write {
            continue;
        }
        let rest = match catalog::bringer_of(tx, &id)? {
            Some(Some(bringer)) if bringer == plugin => format!(
                "revoke its key, and its host makes a new one. The plugin {plugin} brought the type, but the key does not hold it."
            ),
            Some(_) => format!(
                "remove the plugin {plugin}, delete the type, then install the plugin and set up its connector again. The plugin did not bring the type here."
            ),
            None => format!(
                "remove the plugin {plugin}, then install it and set up its connector again. This instance does not hold the type."
            ),
        };
        let said = format!("To let this connector write the type {id}, {rest}");
        problems.insert(format!("type_not_written:{id}"), said.into());
    }
    Ok(problems)
}

pub(crate) fn drop_deleted_type(unit: &Unit<'_, '_>, id: &str) -> Result<()> {
    let Some(Some(plugin)) = catalog::bringer_of(unit.tx(), id)? else {
        return Ok(());
    };
    match record(unit.tx(), &plugin)?.and_then(|record| record.key_id) {
        Some(key_id) => keys::drop_type(unit, &key_id, id),
        None => Ok(()),
    }
}

pub async fn mint(app: &App, caller: &Caller, plugin: String) -> Result<Value> {
    let (plain, hash) = keys::new_secret(app)?;
    app.write(caller, KEY_MINTED, move |unit| {
        let host_id = own_host(&unit.caller)?;
        let record = record(unit.tx(), &plugin)?
            .filter(|record| record.host_id.as_deref() == Some(host_id.as_str()))
            .ok_or_else(|| plugin_not_found(&plugin))?;
        let installed =
            plugins::installed(unit.tx(), &plugin)?.ok_or_else(|| plugin_not_found(&plugin))?;
        let section = plugins::connector_of(&installed.manifest)
            .ok_or_else(|| Refusal::internal("a recorded connector's plugin has no connector"))?;
        let mut types = Vec::new();
        for id in plugin_connector::kind_types(section) {
            if catalog::bringer_of(unit.tx(), id)?.flatten().as_ref() == Some(&plugin) {
                types.push(id);
            }
        }
        let writing = |names: Vec<&str>| -> Value {
            Value::Object(
                names
                    .into_iter()
                    .map(|name| (name.to_string(), Value::from("write")))
                    .collect(),
            )
        };
        let mut grants = Grants::default();
        grants.maps[Axis::Type as usize] = Axis::Type.from_body(&writing(types))?;
        grants.maps[Axis::Edge as usize] =
            Axis::Edge.from_body(&writing(plugin_connector::edge_types(section)))?;
        end_connector_key(unit, &record)?;
        let key = keys::given(
            format!("{plugin} connector"),
            record.source.clone(),
            grants,
            "feed",
            Maker::Host(host_id.clone()),
            &unit.at,
        );
        keys::store_given(unit, &key, &hash)?;
        unit.tx().execute(
            "UPDATE plugin_connectors SET key_id = ?2, updated_at = ?3 WHERE plugin = ?1",
            params![plugin, key.id, unit.at],
        )?;
        unit.audit(
            "plugin",
            &plugin,
            Some(json!({ "host": host_id, "key_id": key.id })),
        )?;
        Ok(json!({
            "plugin": plugin,
            "key": plain,
            "key_id": key.id,
            "source": record.source,
        }))
    })
    .await
}

pub async fn assign(
    app: &App,
    caller: &Caller,
    plugin: String,
    host: Option<String>,
) -> Result<Value> {
    app.write(caller, ASSIGNED, move |unit| {
        unit.caller.require(Permission::ConnectorsManage)?;
        if plugins::installed(unit.tx(), &plugin)?.is_none() {
            return Err(Refusal::new(
                Code::PluginNotFound,
                format!("No plugin named {plugin} is installed."),
            )
            .with_detail("name", plugin.as_str()));
        }
        let record = record(unit.tx(), &plugin)?.ok_or_else(|| no_connector(&plugin))?;
        if let Some(id) = &host {
            found(unit.tx(), id)?;
        }
        let mut key_id = record.key_id.clone();
        if record.host_id != host {
            end_connector_key(unit, &record)?;
            key_id = None;
            unit.tx().execute(
                "UPDATE plugin_connectors SET host_id = ?2, updated_at = ?3, \
                 expected_from = CASE WHEN ?2 IS NOT NULL THEN ?3 END WHERE plugin = ?1",
                params![plugin, host, unit.at],
            )?;
        }
        unit.audit("plugin", &plugin, Some(json!({ "host": host })))?;
        Ok(json!({
            "plugin": plugin,
            "source": record.source,
            "host": host,
            "key_minted": live(unit.tx(), key_id.as_deref(), &unit.at)?,
        }))
    })
    .await
}

pub(crate) fn restore(
    tx: &Transaction<'_>,
    connectors: &[(String, String)],
    at: &str,
) -> Result<()> {
    for (plugin, source) in connectors {
        if record(tx, plugin)?.is_some() {
            continue;
        }
        if let Some(holder) = plugin_holding(tx, source)? {
            return Err(source_held_by_plugin(source, &holder));
        }
        if let Some(key_id) = keys::oldest_holding(tx, source, at)? {
            return Err(source_held_by_key(source, &key_id));
        }
        add(tx, plugin, source, at)?;
    }
    Ok(())
}
