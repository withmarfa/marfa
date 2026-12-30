//! A transaction shares the catalog only when its generation matches the database's.

use std::collections::HashMap;
use std::sync::Arc;

use arc_swap::ArcSwap;
use marfa_rules::builtin;
use marfa_rules::catalog::{Catalog as Rules, EdgeType};
use marfa_rules::edges::OnDelete;
use marfa_rules::schema::{Obj, Registry};
use marfa_rules::wire::WireEdgeType;
use rusqlite::{OptionalExtension, Transaction, params};
use serde_json::{Value, json};
use tokio::sync::Notify;

use super::App;
use super::items;
use super::refusal::{Refusal, Result};
use super::whole::whole_of;
use crate::db::After;

const GENERATION: &str = "catalog_generation";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    Platform,
    Registered,
    Plugin { name: String, version: String },
}

impl Origin {
    pub fn word(&self) -> &'static str {
        match self {
            Origin::Platform => "platform",
            Origin::Registered => "registered",
            Origin::Plugin { .. } => "plugin",
        }
    }

    pub fn plugin(&self) -> Option<&str> {
        match self {
            Origin::Plugin { name, .. } => Some(name),
            _ => None,
        }
    }

    pub fn columns(&self) -> (Option<&str>, Option<&str>) {
        match self {
            Origin::Plugin { name, version } => (Some(name), Some(version)),
            _ => (None, None),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Provenance {
    pub origin: Origin,
    pub created_by: Option<Value>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Snapshot {
    Committed,
    Pending,
}

#[derive(Debug)]
pub struct Catalog {
    pub generation: i64,
    edge_kinds: HashMap<String, EdgeType>,
    pub types: Registry,
    pub provenance: HashMap<String, Provenance>,
    pub unreadable: Vec<String>,
    pub edge_types: Vec<Obj>,
    pub unread_edge_names: Vec<String>,
    pub rules: Rules,
}

impl Catalog {
    pub fn empty() -> Catalog {
        Catalog {
            generation: -1,
            types: Registry::default(),
            provenance: HashMap::new(),
            unreadable: Vec::new(),
            edge_types: Vec::new(),
            unread_edge_names: Vec::new(),
            edge_kinds: HashMap::new(),
            rules: Rules::empty(),
        }
    }

    pub fn holds(&self, id: &str) -> bool {
        self.provenance.contains_key(id)
    }

    pub fn is_unreadable(&self, id: &str) -> bool {
        self.unreadable.iter().any(|held| held == id)
    }

    pub fn version_of(&self, type_id: &str) -> i64 {
        self.types
            .get(type_id)
            .and_then(|definition| definition.get("version"))
            .and_then(|version| version.as_i64().or_else(|| whole_of(version)))
            .unwrap_or(0)
    }

    pub fn link_field(&self, type_id: &str) -> Option<&str> {
        self.types.get(type_id)?.get("link_field")?.as_str()
    }

    pub fn ships(id: &str) -> bool {
        builtin::ships(id).unwrap_or(false)
    }

    pub fn edge_type(&self, id: &str) -> Option<&Obj> {
        self.edge_types
            .iter()
            .find(|held| held.get("id").and_then(Value::as_str) == Some(id))
    }

    pub fn edge_kind(&self, id: &str) -> Option<&EdgeType> {
        self.edge_kinds.get(id)
    }

    pub fn edge_kinds(&self) -> impl Iterator<Item = &EdgeType> {
        self.edge_kinds.values()
    }

    #[cfg(test)]
    pub fn shipped() -> Catalog {
        let rows: Vec<Obj> = builtin::shipped_types()
            .map(<[Obj]>::to_vec)
            .unwrap_or_default();
        Catalog {
            generation: 0,
            rules: rules_of(&rows),
            types: Registry::new(rows),
            provenance: HashMap::new(),
            unreadable: Vec::new(),
            edge_types: Vec::new(),
            unread_edge_names: Vec::new(),
            edge_kinds: edge_kinds_of(&[]).unwrap_or_default(),
        }
    }

    /// Registered beside this one, so a restore judges an archive's rows before it writes its registrations.
    pub fn with_registered(&self, types: &[Obj], edge_types: &[Obj]) -> Result<Catalog> {
        let mut rows: Vec<Obj> = self.types.rows().values().cloned().collect();
        let mut provenance = self.provenance.clone();
        for row in types {
            let Some(id) = row.get("id").and_then(Value::as_str) else {
                continue;
            };
            rows.retain(|held| held.get("id").and_then(Value::as_str) != Some(id));
            rows.push(row.clone());
            provenance.entry(id.to_string()).or_insert(Provenance {
                origin: Origin::Registered,
                created_by: None,
            });
        }
        let icons = rows
            .iter()
            .filter_map(|row| row.get("id").and_then(Value::as_str))
            .filter_map(|id| Some((id.to_string(), self.types.icon_of(id)?.to_string())))
            .collect();
        let mut registered = self.edge_types.clone();
        for row in edge_types {
            let id = row.get("id").and_then(Value::as_str);
            registered.retain(|held| held.get("id").and_then(Value::as_str) != id);
            registered.push(row.clone());
        }
        Ok(Catalog {
            generation: -1,
            rules: rules_of(&rows),
            types: Registry::new(rows).with_icons(icons),
            provenance,
            unreadable: self.unreadable.clone(),
            edge_kinds: edge_kinds_of(&registered)?,
            edge_types: registered,
            unread_edge_names: self.unread_edge_names.clone(),
        })
    }

    pub fn with_hosts_types(&self) -> Vec<&str> {
        self.edge_kinds
            .values()
            .filter(|kind| OnDelete::of(Some(&kind.cascade_on_delete)) == OnDelete::WithHosts)
            .map(|kind| kind.id.as_str())
            .collect()
    }
}

pub fn generation(tx: &Transaction<'_>) -> Result<i64> {
    let held: Option<String> = tx
        .prepare_cached("SELECT value FROM instance WHERE key = ?1")?
        .query_row([GENERATION], |row| row.get(0))
        .optional()?;
    Ok(held.and_then(|text| text.parse().ok()).unwrap_or(0))
}

pub fn raise(tx: &Transaction<'_>) -> Result<()> {
    tx.execute(
        "INSERT INTO instance (key, value) VALUES (?1, '1') \
         ON CONFLICT (key) DO UPDATE SET value = CAST(CAST(value AS INTEGER) + 1 AS TEXT)",
        [GENERATION],
    )?;
    Ok(())
}

fn readable(id: &str, definition: &str) -> Option<Obj> {
    let Ok(Value::Object(row)) = serde_json::from_str::<Value>(definition) else {
        return None;
    };
    let named = row.get("id").and_then(Value::as_str) == Some(id);
    let fields = row.get("fields").is_none_or(Value::is_object);
    (named && fields).then_some(row)
}

fn load(tx: &Transaction<'_>, generation: i64) -> Result<Catalog> {
    let mut rows = Vec::new();
    let mut icons = HashMap::new();
    let mut provenance = HashMap::new();
    let mut unreadable = Vec::new();
    let mut statement = tx.prepare(
        "SELECT id, origin, plugin_name, plugin_version, created_by, owner_icon, definition \
         FROM types ORDER BY id",
    )?;
    let mut found = statement.query([])?;
    while let Some(row) = found.next()? {
        let id: String = row.get(0)?;
        let origin: String = row.get(1)?;
        let plugin: (Option<String>, Option<String>) = (row.get(2)?, row.get(3)?);
        let created_by: Option<String> = row.get(4)?;
        let icon: Option<String> = row.get(5)?;
        let definition: String = row.get(6)?;
        let origin = match (origin.as_str(), plugin) {
            ("platform", _) => Origin::Platform,
            ("registered", _) => Origin::Registered,
            ("plugin", (Some(name), Some(version))) => Origin::Plugin { name, version },
            (other, _) => {
                return Err(Refusal::internal(&format!(
                    "type {id} stores the origin {other}, which does not read"
                )));
            }
        };
        provenance.insert(
            id.clone(),
            Provenance {
                origin,
                created_by: created_by.and_then(|text| serde_json::from_str(&text).ok()),
            },
        );
        match readable(&id, &definition) {
            Some(definition) => {
                if let Some(icon) = icon {
                    icons.insert(id.clone(), icon);
                }
                rows.push(definition);
            }
            None => unreadable.push(id),
        }
    }
    let mut edge_types = Vec::new();
    let mut unread_edge_names = Vec::new();
    let mut statement =
        tx.prepare("SELECT id, definition, reverse_name FROM edge_types ORDER BY id")?;
    let mut found = statement.query([])?;
    while let Some(row) = found.next()? {
        let id: String = row.get(0)?;
        let definition: String = row.get(1)?;
        match serde_json::from_str::<Value>(&definition) {
            Ok(Value::Object(definition)) => edge_types.push(definition),
            _ => {
                tracing::error!(edge_type = %id, "A stored edge type does not read");
                unread_edge_names.extend(row.get::<_, Option<String>>(2)?);
                unread_edge_names.push(id);
            }
        }
    }
    let rules = rules_of(&rows);
    let edge_kinds = edge_kinds_of(&edge_types)?;
    Ok(Catalog {
        generation,
        types: Registry::new(rows).with_icons(icons),
        provenance,
        unreadable,
        edge_types,
        unread_edge_names,
        edge_kinds,
        rules,
    })
}

fn edge_kinds_of(registered: &[Obj]) -> Result<HashMap<String, EdgeType>> {
    let shipped = builtin::shipped_edge_types()
        .map_err(|error| Refusal::internal(&format!("the shipped edge types: {error}")))?;
    let held = shipped
        .iter()
        .filter_map(Value::as_object)
        .chain(registered)
        .filter_map(|row| {
            let named = crate::app::edge_types::presented(row.clone());
            match serde_json::from_value::<WireEdgeType>(named) {
                Ok(wire) => EdgeType::from_wire(wire).ok(),
                Err(_) => None,
            }
            .or_else(|| {
                tracing::error!("A stored edge type does not read as an edge type");
                None
            })
        });
    Ok(held.map(|kind| (kind.id.clone(), kind)).collect())
}

fn rules_of(rows: &[Obj]) -> Rules {
    let (rules, unread) = Rules::from_rows(rows);
    for _ in 0..unread {
        tracing::error!("A stored type does not read as a type");
    }
    rules
}

/// A shared catalog read from a newer snapshot is never replaced by an older one.
pub fn current(
    cache: &ArcSwap<Catalog>,
    tx: &Transaction<'_>,
    snapshot: Snapshot,
) -> Result<Arc<Catalog>> {
    let held = cache.load_full();
    let generation = generation(tx)?;
    if held.generation == generation {
        return Ok(held);
    }
    let loaded = Arc::new(load(tx, generation)?);
    if snapshot == Snapshot::Committed {
        publish(cache, &loaded);
    }
    Ok(loaded)
}

fn publish(cache: &ArcSwap<Catalog>, loaded: &Arc<Catalog>) {
    cache.rcu(|shared| {
        if shared.generation < loaded.generation {
            loaded.clone()
        } else {
            shared.clone()
        }
    });
}

/// Some readers take the shared catalog as it is, so a write that changes the catalog shares it
/// before the write is answered. Only a commit that is known to have landed does.
pub fn publish_after(
    tx: &Transaction<'_>,
    after: &After,
    cache: &Arc<ArcSwap<Catalog>>,
    reindexing: &Arc<Notify>,
) -> Result<()> {
    if generation(tx)? == cache.load().generation {
        return Ok(());
    }
    let raised = current(cache, tx, Snapshot::Pending)?;
    let (cache, reindexing) = (cache.clone(), reindexing.clone());
    after.then(move |committed| {
        if committed {
            publish(&cache, &raised);
        }
        reindexing.notify_one();
    });
    Ok(())
}

// `None` is a type the instance does not hold, `Some(None)` one that no plugin brought.
pub fn bringer_of(tx: &Transaction<'_>, id: &str) -> Result<Option<Option<String>>> {
    Ok(tx
        .prepare_cached(
            "SELECT CASE origin WHEN 'plugin' THEN plugin_name END FROM types WHERE id = ?1",
        )?
        .query_row([id], |row| row.get(0))
        .optional()?)
}

pub fn reconcile(tx: &Transaction<'_>, at: &str) -> Result<()> {
    let shipped = builtin::shipped_types()
        .map_err(|error| Refusal::internal(&format!("the shipped types do not read: {error}")))?;
    let mut replaced = Vec::new();
    for definition in shipped {
        let id = definition
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| Refusal::internal("a shipped type has no id"))?;
        let text = Value::Object(definition.clone()).to_string();
        let held: Option<(String, String)> = tx
            .query_row(
                "SELECT definition, origin FROM types WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        match held {
            Some((definition, origin)) if definition == text && origin == "platform" => {}
            held => replaced.push((
                id.to_string(),
                definition
                    .get("parent")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                text,
                held.is_some(),
            )),
        }
    }
    if replaced.is_empty() {
        return Ok(());
    }
    let before = load(tx, generation(tx)?)?;
    for (id, parent, text, held) in &replaced {
        if *held {
            tx.execute(
                "UPDATE types SET definition = ?2, parent = ?3, origin = 'platform', \
                 created_by = NULL, updated_at = ?4 WHERE id = ?1",
                params![id, text, parent, at],
            )?;
        } else {
            tx.execute(
                "INSERT INTO types (id, parent, origin, definition, created_at, updated_at) \
                 VALUES (?1, ?2, 'platform', ?3, ?4, ?4)",
                params![id, parent, text, at],
            )?;
        }
    }
    raise(tx)?;
    let after = load(tx, generation(tx)?)?;
    // A subtype inherits its title field, so every type is weighed, not only those replaced.
    let ids: Vec<String> = after.rules.entries().keys().cloned().collect();
    items::rekey_changed(tx, &before.rules, &after.rules, &ids)?;
    items::reindex_changed(tx, &before.rules, &after.rules)
}

impl App {
    pub fn catalog(&self, tx: &Transaction<'_>, snapshot: Snapshot) -> Result<Arc<Catalog>> {
        current(&self.catalog, tx, snapshot)
    }
}

pub fn provenance_json(held: Option<&Provenance>) -> Value {
    match held {
        Some(held) => json!({
            "origin": held.origin.word(),
            "plugin": match &held.origin {
                Origin::Plugin { name, version } => json!({ "name": name, "version": version }),
                _ => Value::Null,
            },
            "created_by": held.created_by.clone().unwrap_or(Value::Null),
        }),
        None => json!({ "origin": "unknown", "plugin": null, "created_by": null }),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use serde_json::json;
    use tempfile::TempDir;

    use super::*;
    use crate::app::access::Caller;
    use crate::app::types;
    use crate::settings::{Environment, Settings};

    async fn started() -> (TempDir, Arc<App>) {
        let dir = TempDir::new().unwrap();
        let database = dir.path().join("marfa.db");
        let blobs = dir.path().join("blobs");
        let socket = dir.path().join("s.sock");
        let pairs = [
            ("MARFA_DATABASE_PATH", database.to_str().unwrap()),
            ("MARFA_BLOB_PATH", blobs.to_str().unwrap()),
            ("MARFA_CONTROL_SOCKET", socket.to_str().unwrap()),
        ];
        let settings = Settings::read(Environment::from_pairs(&pairs)).unwrap();
        (dir, App::start(settings).await.unwrap())
    }

    fn definition(id: &str, parent: Option<&str>) -> Obj {
        let mut body = json!({ "id": id, "fields": { "note": { "type": "string" } } });
        if let Some(parent) = parent {
            body["parent"] = json!(parent);
        }
        match body {
            Value::Object(body) => body,
            _ => unreachable!(),
        }
    }

    async fn register(app: &App, id: &str, parent: Option<&str>) {
        types::register(app, &Caller::local(), definition(id, parent))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn a_reader_in_an_old_snapshot_keeps_its_catalog_and_does_not_replace_the_newer_one() {
        let (_dir, app) = started().await;
        let cache = app.catalog_handle();
        let (started_tx, started_rx) = mpsc::channel();
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let reader = {
            let cache = cache.clone();
            let app = app.clone();
            tokio::spawn(async move {
                app.db
                    .read(move |tx| {
                        let before = generation(tx)?;
                        started_tx.send(()).ok();
                        go_rx.recv().ok();
                        let seen = current(&cache, tx, Snapshot::Committed)?;
                        Ok((
                            before,
                            seen.generation,
                            seen.types.get("acme.alpha").is_some(),
                        ))
                    })
                    .await
            })
        };
        tokio::task::spawn_blocking(move || started_rx.recv())
            .await
            .unwrap()
            .unwrap();
        register(&app, "acme.alpha", None).await;
        let published = cache.load().generation;
        go_tx.send(()).unwrap();
        let (before, saw, has_alpha) = reader.await.unwrap().unwrap();

        assert_eq!(saw, before);
        assert!(!has_alpha);
        assert_eq!(published, before + 1);
        assert_eq!(cache.load().generation, published);
        assert!(cache.load().types.get("acme.alpha").is_some());
    }

    #[tokio::test]
    async fn two_types_registered_in_a_row_are_both_in_the_catalog() {
        let (_dir, app) = started().await;
        let start = app.catalog_handle().load().generation;
        register(&app, "acme.alpha", None).await;
        register(&app, "acme.beta", Some("acme.alpha")).await;
        let held = app.catalog_handle().load_full();

        assert_eq!(held.generation, start + 2);
        assert!(held.types.get("acme.alpha").is_some() && held.types.get("acme.beta").is_some());
    }

    // Read as the sign-in doors read it, which never look at the database for a newer one.
    fn shared(app: &App, id: &str) -> bool {
        app.catalog_handle().load().types.get(id).is_some()
    }

    #[tokio::test]
    async fn a_registration_whose_request_is_dropped_during_the_write_is_in_the_shared_catalog() {
        let (_dir, app) = started().await;
        let (caller, registering) = (Caller::local(), definition("acme.alpha", None));
        let request = types::register(&app, &caller, registering);
        assert!(!shared(&app, "acme.alpha"));
        crate::db::tests::dropped_while_queued(&app.db, "type.register", request).await;
        assert!(shared(&app, "acme.alpha"));
    }

    #[tokio::test]
    async fn a_registration_whose_commit_fails_is_not_in_the_shared_catalog() {
        let (_dir, app) = started().await;
        let before = app.catalog_handle().load().generation;
        app.faults
            .set("fail:commit", Some("type.register"))
            .unwrap();
        let refused = types::register(&app, &Caller::local(), definition("acme.alpha", None)).await;
        assert!(refused.is_err());
        app.faults.clear(Some("fail:commit"));
        assert_eq!(app.catalog_handle().load().generation, before);
        register(&app, "acme.beta", None).await;
        assert!(shared(&app, "acme.beta") && !shared(&app, "acme.alpha"));
    }

    #[tokio::test]
    async fn a_rolled_back_registration_leaves_the_shared_catalog_and_the_next_generation_right() {
        let (_dir, app) = started().await;
        register(&app, "acme.alpha", None).await;
        let cache = app.catalog_handle();
        let published = cache.load().generation;

        let inner = cache.clone();
        let seen_inside = app
            .write(&Caller::local(), "type.register", move |unit| {
                let at = unit.at.as_str();
                unit.tx().execute(
                    "INSERT INTO types (id, origin, definition, created_at, updated_at) \
                     VALUES ('acme.ghost', 'user', ?1, ?2, ?2)",
                    params![
                        Value::Object(definition("acme.ghost", None)).to_string(),
                        at
                    ],
                )?;
                raise(unit.tx())?;
                let pending = current(&inner, unit.tx(), Snapshot::Pending)?;
                assert!(pending.types.get("acme.ghost").is_some());
                Err::<(), _>(Refusal::validation("not this time"))
            })
            .await;
        assert!(seen_inside.is_err());
        assert_eq!(cache.load().generation, published);
        assert!(cache.load().types.get("acme.ghost").is_none());

        register(&app, "acme.beta", None).await;
        let held = cache.load_full();
        assert_eq!(held.generation, published + 1);
        assert!(held.types.get("acme.beta").is_some() && held.types.get("acme.ghost").is_none());
        assert!(matches!(
            types::get(&app, "acme.ghost".into()).await,
            Err(refusal) if refusal.code == crate::app::refusal::Code::TypeNotFound
        ));
    }
}
