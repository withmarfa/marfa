use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use marfa_rules::builtin;
use marfa_rules::catalog::End;
use marfa_rules::edges::OnDelete;
use marfa_rules::number::same_object;
use marfa_rules::schema::{
    EdgeIssues, Issue, Judging, Obj, constraint_evolution_changes, edge_id, edge_type_from_request,
    read_edge_keys, request_shape, restored_edge_type, unread_edge_keys,
};
use rusqlite::{Transaction, params};
use serde_json::Value;

use super::App;
use super::access::{Axis, Caller, Door, Level, Permission, SchemaKind};
use super::answers::Listing;
use super::catalog::{self, Catalog, Snapshot};
use super::edges;
use super::instance;
use super::items::Reader;
use super::oauth::scope::Registries;
use super::refusal::{Code, Refusal, Result};
use super::types::{issues_json, missing_field};
use super::unit::Unit;

const INVALID: &str = "Invalid edge type schema";

fn text_of<'a>(schema: &'a Obj, key: &str) -> Option<&'a str> {
    schema.get(key).and_then(Value::as_str)
}

fn shipped(id: &str) -> Result<bool> {
    let held = builtin::shipped_edge_types()
        .map_err(|error| Refusal::internal(&format!("the shipped edge types: {error}")))?;
    Ok(held
        .iter()
        .any(|edge| edge.get("id").and_then(Value::as_str) == Some(id)))
}

fn refusal_of(issues: EdgeIssues) -> Refusal {
    match issues {
        EdgeIssues::Missing { field } => missing_field(field),
        EdgeIssues::Validation { message, field } => {
            let refusal = Refusal::validation(message);
            match field {
                Some(field) => refusal.with_detail("field", field),
                None => refusal,
            }
        }
        EdgeIssues::Schema(issues) => {
            Refusal::new(Code::InvalidSchema, INVALID).with_detail("errors", issues_json(&issues))
        }
        EdgeIssues::Conflict {
            message,
            field,
            held_by,
        } => {
            let mut refusal = Refusal::new(Code::Conflict, message);
            if let Some(field) = field {
                refusal = refusal.with_detail("field", field);
            }
            if let Some(holder) = held_by {
                refusal = refusal.with_detail("held_by", holder);
            }
            refusal
        }
    }
}

pub(super) fn presented(mut schema: Obj) -> Value {
    if !schema.contains_key("reverse_label")
        && let Some(label) = schema.get("label").cloned()
    {
        schema.insert("reverse_label".into(), label);
    }
    for flag in ["shipped", "acyclic", "flat"] {
        schema.entry(flag).or_insert(Value::Bool(false));
    }
    Value::Object(schema)
}

fn require_names(caller: &Caller, id: &str, reverse: Option<&str>) -> Result<()> {
    caller.require_edge(id, Level::Write)?;
    if let Some(reverse) = reverse {
        caller.require_edge(reverse, Level::Write)?;
    }
    Ok(())
}

fn require_new_name(caller: &Caller, catalog: &Catalog, name: &str) -> Result<()> {
    caller.require_edge(name, Level::Write).map_err(|refusal| {
        let scope = catalog
            .edge_kind(name)
            .is_none()
            .then(|| Registries::of(catalog).namespace_write(Axis::Edge, name))
            .flatten();
        match scope {
            Some(scope) => refusal.with_detail("required_scope", scope),
            None => refusal,
        }
    })
}

pub fn all(catalog: &Catalog) -> Result<impl Iterator<Item = &Obj>> {
    let shipped = builtin::shipped_edge_types()
        .map_err(|error| Refusal::internal(&format!("the shipped edge types: {error}")))?;
    let shipped = shipped.iter().filter_map(Value::as_object);
    Ok(shipped.chain(&catalog.edge_types))
}

pub struct EdgeTypes {
    pub counted: bool,
}

/// The catalog the listing began with, the place in it and the count.
pub struct Placed(Arc<Catalog>, usize, Option<i64>);

impl Listing for EdgeTypes {
    type Named = Placed;

    fn named(&self, read: &Reader<'_, '_>) -> Result<Vec<Placed>> {
        let ids: Vec<Option<&str>> = all(&read.catalog)?
            .map(|edge| text_of(edge, "id"))
            .collect();
        let mut counts = None;
        if self.counted {
            let ids: Vec<&str> = ids.iter().copied().flatten().collect();
            counts = edges::counts(read, &ids)?;
        }
        let count = |id: Option<&str>| counts.as_ref()?.get(id?).copied();
        let placed = |(at, id)| Placed(read.catalog.clone(), at, count(id));
        Ok(ids.into_iter().enumerate().map(placed).collect())
    }

    fn record(&self, _: &Reader<'_, '_>, named: &Placed) -> Result<Option<Value>> {
        let Placed(catalog, at, count) = named;
        Ok(all(catalog)?.nth(*at).cloned().map(|mut edge| {
            if let Some(count) = count {
                edge.insert("count".into(), (*count).into());
            }
            presented(edge)
        }))
    }
}

pub async fn register(app: &App, caller: &Caller, body: Obj) -> Result<(bool, Value)> {
    request_shape(&body).map_err(refusal_of)?;
    let id = text_of(&body, "id").unwrap_or_default().to_string();
    if shipped(&id)? {
        return Err(Refusal::new(
            Code::Conflict,
            format!("{id} is a core edge type and cannot be redefined"),
        ));
    }
    if !edge_id(&id) {
        return Err(Refusal::validation("Invalid edge-type identifier"));
    }
    let cache = app.catalog_handle();
    let outcome = app
        .write(caller, "edge_type.register", move |unit| {
            let caller = &unit.caller;
            caller.require_door(SchemaKind::EdgeTypes, Door::Register)?;
            let catalog = catalog::current(&cache, unit.tx(), Snapshot::Pending)?;
            require_new_name(caller, &catalog, &id)?;
            if let Some(reverse) = text_of(&body, "reverse_name") {
                require_new_name(caller, &catalog, reverse)?;
            }
            if body.contains_key("extends") {
                return Err(Refusal::validation(
                    "A registered edge type does not support `extends`",
                ));
            }
            let mut definition = body.clone();
            definition.remove("evolve_constraints");
            let unread: Vec<Issue> = unread_edge_keys(&definition);
            if !unread.is_empty() {
                return Err(refusal_of(EdgeIssues::Schema(unread)));
            }
            let existing = catalog.edge_type(&id);
            if let Some(existing) = existing {
                require_names(caller, &id, text_of(existing, "reverse_name"))?;
            }
            let taken = |name: &str| holder_of(&catalog, name);
            if body.get("evolve_constraints") == Some(&Value::Bool(true)) {
                let Some(existing) = existing else {
                    return Err(Refusal::new(
                        Code::EdgeTypeNotFound,
                        format!("Edge type {id} not found"),
                    ));
                };
                let mut asked = body.clone();
                if text_of(&asked, "label").is_none_or(str::is_empty)
                    && let Some(label) = existing.get("label")
                {
                    asked.insert("label".into(), label.clone());
                }
                if !asked.contains_key("reverse_label")
                    && let Some(label) = existing.get("reverse_label")
                {
                    asked.insert("reverse_label".into(), label.clone());
                }
                let built = edge_type_from_request(&asked, &taken, Judging::Evolve(existing)).map_err(refusal_of)?;
                let changes = constraint_evolution_changes(existing, &built);
                if !changes.is_empty() {
                    return Err(Refusal::new(
                        Code::Conflict,
                        "Constraint evolution may only add endpoint constraint tokens or allow every type; every other definition member except the labels must stay unchanged",
                    )
                    .with_detail("edge_type", id.as_str())
                    .with_detail("changes", changes));
                }
                if *existing == built {
                    return Ok((false, built));
                }
                unit.tx().execute(
                    "UPDATE edge_types SET reverse_name = ?2, definition = ?3, updated_at = ?4 WHERE id = ?1",
                    params![id, text_of(&built, "reverse_name"), Value::Object(built.clone()).to_string(), unit.at],
                )?;
                catalog::raise(unit.tx())?;
                unit.audit_also("edge_type.update", "edge_type", &id, None)?;
                return Ok((false, built));
            }
            if existing.is_some() {
                return Err(Refusal::new(
                    Code::Conflict,
                    format!("Edge type {id} already exists"),
                ));
            }
            let built = edge_type_from_request(&body, &taken, Judging::Register).map_err(refusal_of)?;
            require_stored_taken(unit.tx(), caller, &id, &built)?;
            insert(unit, &id, &built, None)?;
            catalog::raise(unit.tx())?;
            instance::raise_reach(unit.tx())?;
            unit.audit("edge_type", &id, None)?;
            Ok((true, built))
        })
        .await?;
    app.publish_catalog().await;
    Ok((outcome.0, presented(outcome.1)))
}

fn insert(unit: &Unit<'_, '_>, id: &str, built: &Obj, plugin: Option<&str>) -> Result<()> {
    unit.tx().execute(
        "INSERT INTO edge_types (id, reverse_name, created_by, plugin_name, definition, created_at, \
         updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
        params![
            id,
            text_of(built, "reverse_name"),
            unit.caller.actor().to_string(),
            plugin,
            Value::Object(built.clone()).to_string(),
            unit.at,
        ],
    )?;
    Ok(())
}

pub fn registering_plugins(tx: &Transaction<'_>) -> Result<HashMap<String, String>> {
    let mut statement =
        tx.prepare("SELECT id, plugin_name FROM edge_types WHERE plugin_name IS NOT NULL")?;
    let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<std::result::Result<_, _>>()?)
}

fn takes(edge: &Obj) -> Option<End> {
    OnDelete::of(text_of(edge, "cascade_on_delete")).takes()
}

pub fn taking_gained(catalog: &Catalog, archived: &[Archived]) -> HashSet<String> {
    let archived: HashMap<&str, Option<End>> = archived
        .iter()
        .filter_map(|edge| Some((text_of(&edge.definition, "id")?, takes(&edge.definition))))
        .collect();
    catalog
        .edge_types
        .iter()
        .filter_map(|edge| {
            let id = text_of(edge, "id")?;
            let end = takes(edge)?;
            (archived.get(id) != Some(&Some(end))).then(|| id.to_string())
        })
        .collect()
}

// The refusal names no type, since the item can be one the caller cannot read.
fn require_stored_taken(
    tx: &Transaction<'_>,
    caller: &Caller,
    id: &str,
    built: &Obj,
) -> Result<()> {
    let Some(end) = takes(built) else {
        return Ok(());
    };
    for type_id in edges::types_at(tx, id, end)? {
        caller.require_taken(&type_id).map_err(|_| {
            Refusal::new(
                Code::TypeNotPermitted,
                "Deleting an item could trash items you may not write, through edges stored under this ID.",
            )
        })?;
    }
    Ok(())
}

fn holder_of(catalog: &Catalog, name: &str) -> Option<String> {
    catalog.edge_types.iter().find_map(|edge| {
        let id = text_of(edge, "id")?;
        (id == name || text_of(edge, "reverse_name") == Some(name)).then(|| id.to_string())
    })
}

pub async fn delete(app: &App, caller: &Caller, id: String, force: bool) -> Result<()> {
    let cache = app.catalog_handle();
    app.write(caller, "edge_type.delete", move |unit| {
        let caller = &unit.caller;
        caller.require(Permission::SchemaWrite)?;
        if shipped(&id)? {
            return Err(Refusal::validation(format!(
                "{id} is a core edge type and cannot be deleted"
            )));
        }
        let catalog = catalog::current(&cache, unit.tx(), Snapshot::Pending)?;
        let Some(existing) = catalog.edge_type(&id) else {
            return Err(Refusal::new(
                Code::EdgeTypeNotFound,
                format!("Edge type {id} not found"),
            ));
        };
        require_names(caller, &id, text_of(existing, "reverse_name"))?;
        if !force && edges::count_of_type(unit.tx(), &id)? > 0 {
            return Err(Refusal::new(
                Code::EdgeTypeInUse,
                format!("Edges of type {id} still exist."),
            )
            .with_detail("edge_type", id.as_str()));
        }
        unit.tx()
            .execute("DELETE FROM edge_types WHERE id = ?1", [&id])?;
        catalog::raise(unit.tx())?;
        instance::raise_reach(unit.tx())?;
        unit.audit("edge_type", &id, None)?;
        Ok(())
    })
    .await?;
    app.publish_catalog().await;
    Ok(())
}

pub struct Archived {
    pub definition: Obj,
    pub plugin: Option<String>,
}

pub struct Restoring {
    fresh: Vec<Archived>,
    pub skipped: usize,
    pub kept: Vec<String>,
    pub refused: usize,
}

impl Restoring {
    pub fn require_stored_taken(&self, tx: &Transaction<'_>, caller: &Caller) -> Result<()> {
        self.fresh
            .iter()
            .try_for_each(|Archived { definition, .. }| {
                let id = text_of(definition, "id").unwrap_or_default();
                require_stored_taken(tx, caller, id, definition)
                    .map_err(|refused| refused.with_detail("edge_type", id))
            })
    }

    /// Leaves out each edge type `require_stored_taken` would refuse.
    pub fn leave_out_refused(&mut self, tx: &Transaction<'_>, caller: &Caller) -> Result<()> {
        for edge in std::mem::take(&mut self.fresh) {
            let id = text_of(&edge.definition, "id").unwrap_or_default();
            match require_stored_taken(tx, caller, id, &edge.definition) {
                Ok(()) => self.fresh.push(edge),
                Err(refused) if refused.code == Code::TypeNotPermitted => self.refused += 1,
                Err(refused) => return Err(refused),
            }
        }
        Ok(())
    }

    pub fn registered(&self) -> usize {
        self.fresh.len()
    }

    pub fn rows(&self) -> Vec<Obj> {
        self.fresh
            .iter()
            .map(|edge| edge.definition.clone())
            .collect()
    }
}

pub fn plan_restored(catalog: &Catalog, archived: &[Archived]) -> Result<Restoring> {
    let mut plan = Restoring {
        fresh: Vec::new(),
        skipped: 0,
        kept: Vec::new(),
        refused: 0,
    };
    let mut taken: HashSet<String> = all(catalog)?.flat_map(names_of).collect();
    taken.extend(catalog.unread_edge_names.iter().cloned());
    for Archived { definition, plugin } in archived {
        let body = read_edge_keys(definition);
        let names = names_of(&body);
        let id = text_of(&body, "id").unwrap_or_default();
        if edge_id(id)
            && (names.iter().any(|name| taken.contains(name))
                || names.iter().skip(1).any(|name| name == id))
        {
            let held = catalog.edge_type(id).map(read_edge_keys);
            let restored = |edge: &Obj| restored_edge_type(edge).unwrap_or_else(|_| edge.clone());
            if held.is_some_and(|held| same_object(&restored(&held), &restored(&body))) {
                plan.skipped += 1;
            } else {
                plan.kept.push(id.to_string());
            }
            continue;
        }
        plan.fresh.push(Archived {
            definition: restored_edge_type(&body).map_err(refusal_of)?,
            plugin: plugin.clone(),
        });
        taken.extend(names);
    }
    Ok(plan)
}

// The ID comes first, which `plan_restored` counts on.
fn names_of(edge: &Obj) -> Vec<String> {
    ["id", "reverse_name"]
        .iter()
        .filter_map(|key| text_of(edge, key))
        .map(str::to_string)
        .collect()
}

pub fn write_restored(unit: &Unit<'_, '_>, plan: Restoring) -> Result<()> {
    if plan.fresh.is_empty() {
        return Ok(());
    }
    for Archived { definition, plugin } in plan.fresh {
        let id = text_of(&definition, "id").unwrap_or_default().to_string();
        insert(unit, &id, &definition, plugin.as_deref())?;
        unit.audit("edge_type", &id, None)?;
    }
    catalog::raise(unit.tx())?;
    instance::raise_reach(unit.tx())
}

pub fn require_install_names(
    caller: &Caller,
    catalog: &Catalog,
    definitions: &[Obj],
) -> Result<()> {
    for body in definitions {
        let Some(id) = text_of(body, "id") else {
            continue;
        };
        require_names(caller, id, text_of(body, "reverse_name"))?;
        if let Some(held) = catalog.edge_type(id) {
            require_names(caller, id, text_of(held, "reverse_name"))?;
        }
    }
    Ok(())
}

fn same_as_installed(installed: &[Obj], body: &Obj) -> bool {
    let alone = |body: &Obj| {
        marfa_rules::plugin::judge_edge_type(body, &|_| None)
            .ok()
            .map(presented)
    };
    installed
        .iter()
        .find(|held| text_of(held, "id") == text_of(body, "id"))
        .and_then(alone)
        .is_some_and(|before| alone(body) == Some(before))
}

pub fn install(
    unit: &Unit<'_, '_>,
    catalog: &Catalog,
    plugin: &str,
    definitions: &[Obj],
    installed: &[Obj],
) -> Result<()> {
    let registering = registering_plugins(unit.tx())?;
    let mut named: Vec<(String, String)> = Vec::new();
    let mut changed = false;
    for body in definitions {
        let id = text_of(body, "id").unwrap_or_default().to_string();
        let existing = catalog.edge_type(&id);
        let taken = |name: &str| {
            named
                .iter()
                .find(|(held, _)| held == name)
                .map(|(_, owner)| owner.clone())
                .or_else(|| holder_of(catalog, name).filter(|owner| *owner != id))
        };
        let kept = existing.is_some() && same_as_installed(installed, body);
        let taken: &dyn Fn(&str) -> Option<String> = if kept { &|_| None } else { &taken };
        let built = marfa_rules::plugin::judge_edge_type(body, taken)
            .map_err(|issues| refusal_of(issues).with_detail("edge_type", id.as_str()))?;
        named.push((id.clone(), id.clone()));
        if let Some(reverse) = text_of(&built, "reverse_name") {
            named.push((reverse.to_string(), id.clone()));
        }
        match existing {
            Some(held) if kept || *held == built => {}
            Some(held) => {
                let mut changes = constraint_evolution_changes(held, &built);
                let registrant = registering.get(&id);
                let registered = registrant.is_some_and(|name| name == plugin);
                if registered {
                    changes.retain(|key| *key != "description");
                } else {
                    let (held, built) = (presented(held.clone()), presented(built.clone()));
                    changes.extend(
                        ["label", "reverse_label"]
                            .into_iter()
                            .filter(|key| held.get(key) != built.get(key)),
                    );
                }
                if !changes.is_empty() {
                    let message = match registrant {
                        Some(_) if registered => format!(
                            "Edge type {id} is registered in another shape. An update may change its description and labels and widen the types its ends take, and nothing else."
                        ),
                        Some(other) => format!(
                            "Edge type {id} is registered in another shape, and {other} registered it, so {plugin} may only widen the types its ends take."
                        ),
                        None => format!(
                            "Edge type {id} is registered in another shape, and this instance has no record that {plugin} registered it, so {plugin} may only widen the types its ends take. To let {plugin} register it, delete the edge type with force, which keeps its edges, then install this version again."
                        ),
                    };
                    return Err(Refusal::new(Code::Conflict, message)
                        .with_detail("edge_type", id.as_str())
                        .with_detail("changes", changes));
                }
                unit.tx().execute(
                    "UPDATE edge_types SET reverse_name = ?2, definition = ?3, updated_at = ?4 WHERE id = ?1",
                    params![id, text_of(&built, "reverse_name"), Value::Object(built.clone()).to_string(), unit.at],
                )?;
                unit.audit_also("edge_type.update", "edge_type", &id, None)?;
                changed = true;
            }
            None => {
                require_stored_taken(unit.tx(), &unit.caller, &id, &built)
                    .map_err(|refused| refused.with_detail("edge_type", id.as_str()))?;
                insert(unit, &id, &built, Some(plugin))?;
                unit.audit_also("edge_type.register", "edge_type", &id, None)?;
                changed = true;
            }
        }
    }
    if changed {
        catalog::raise(unit.tx())?;
        instance::raise_reach(unit.tx())?;
    }
    Ok(())
}
