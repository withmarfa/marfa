use marfa_rules::catalog::Catalog as Rules;
use marfa_rules::grammar;
use marfa_rules::number::{keep_forms, same_object};
use marfa_rules::plugin::with_owner_windows;
use marfa_rules::schema::{
    Early, Issue, OWN_TABLE_TYPE, Obj, Registry, Written, app_guidance_issue, as_restored,
    descendant_depth, early_refusal, evolution_of, icon_issue, labelled, parent_chain_fault,
    read_back_free, resolve, restored_chain_fault, validate_replacing_type, validate_restored_type,
    validate_type, validate_written_type, with_set_stored,
};
use std::collections::HashSet;

use arc_swap::ArcSwap;
use rusqlite::{Transaction, params};
use serde_json::{Value, json};

use super::windows::{install_lessens, installed_as};
use super::{
    CREATABLE, chain_refusal, check_id, completed, invalid_id, missing_field, presented,
    require_reach, revision_of, schema_refusal,
};
use crate::app::App;
use crate::app::access::{Axis, Caller, Door, Level, Permission, SchemaKind};
use crate::app::catalog::{self, Catalog, Origin, Snapshot};
use crate::app::connector_hosts;
use crate::app::faults::{Faults, TYPE_DEFINITION};
use crate::app::instance;
use crate::app::items;
use crate::app::items::thinning::Policy;
use crate::app::oauth::scope::Registries;
use crate::app::plugins;
use crate::app::refusal::{Code, Refusal, Result};
use crate::app::tables::{self, Unkept};
use crate::app::unit::Unit;

pub(super) fn not_found(id: &str) -> Refusal {
    Refusal::new(Code::TypeNotFound, format!("Type \"{id}\" not found"))
}

fn platform_locked(catalog: &Catalog, id: &str, what: &str) -> Result<()> {
    let platform = catalog
        .provenance
        .get(id)
        .is_some_and(|held| held.origin == Origin::Platform);
    if Catalog::ships(id) || platform {
        return Err(Refusal::new(
            Code::CoreTypeImmutable,
            format!("Cannot {what} platform-shipped types"),
        ));
    }
    Ok(())
}

fn text_of<'a>(schema: &'a Obj, key: &str) -> Option<&'a str> {
    schema.get(key).and_then(Value::as_str)
}

fn store(tx: &Transaction<'_>, id: &str, schema: &Obj, at: &str) -> Result<()> {
    tx.execute(
        "UPDATE types SET parent = ?2, definition = ?3, updated_at = ?4 WHERE id = ?1",
        params![
            id,
            text_of(schema, "parent"),
            Value::Object(schema.clone()).to_string(),
            at
        ],
    )?;
    catalog::raise(tx)
}

pub async fn register(app: &App, caller: &Caller, mut body: Obj) -> Result<Value> {
    body.remove(CREATABLE);
    let early = early_refusal(&body)
        .map_err(|error| Refusal::internal(&format!("the type grammar did not read: {error}")))?;
    if let Some(early) = early {
        return Err(match early {
            Early::NoFields => missing_field("fields"),
            Early::InvalidId => invalid_id("/id"),
            Early::Reserved(root) => {
                Refusal::new(Code::Forbidden, early.message()).with_detail("namespace", root)
            }
            Early::Installed => Refusal::new(Code::Forbidden, early.message())
                .with_detail("namespace", grammar::COMMON_ROOT),
        });
    }
    let named = text_of(&body, "id").map(str::to_string);
    let cache = app.catalog_handle();
    let created = app
        .write(caller, "type.register", move |unit| {
            unit.caller.require_door(SchemaKind::Types, Door::Register)?;
            let claimed = match &named {
                Some(id) => unit.caller.claim_vendor(unit.tx(), id, &unit.at)?,
                None => None,
            };
            let caller = claimed.as_ref().unwrap_or(&unit.caller);
            let catalog = catalog::current(&cache, unit.tx(), Snapshot::Pending)?;
            if let Some(id) = &named {
                caller.require_type(id, Level::Write).map_err(|refusal| {
                    let scope = (!catalog.holds(id))
                        .then(|| Registries::of(&catalog).namespace_write(Axis::Type, id))
                        .flatten();
                    match scope {
                        Some(scope) => refusal.with_detail("required_scope", scope),
                        None => refusal,
                    }
                })?;
            }
            let written = validate_written_type(&Value::Object(body), &catalog.types, None)
                .map_err(schema_refusal)?;
            let schema = labelled(written.schema);
            let id = text_of(&schema, "id")
                .ok_or_else(|| Refusal::internal("a registered type has no id"))?
                .to_string();
            require_reach(caller, &schema, None)?;
            if let Some(parent) = text_of(&schema, "parent")
                && let Some(fault) = parent_chain_fault(&catalog.types, &id, parent, 0)
            {
                return Err(Refusal::validation(fault));
            }
            if catalog.holds(&id) {
                return Err(Refusal::new(
                    Code::TypeExists,
                    format!("Type \"{id}\" already exists"),
                ));
            }
            caller.require_guidance(None, text_of(&schema, "guidance"), &unit.at)?;
            let creator = caller.actor();
            unit.tx().execute(
                "INSERT INTO types (id, parent, origin, created_by, definition, created_at, updated_at) \
                 VALUES (?1, ?2, 'registered', ?3, ?4, ?5, ?5)",
                params![
                    id,
                    text_of(&schema, "parent"),
                    creator.to_string(),
                    Value::Object(schema.clone()).to_string(),
                    unit.at,
                ],
            )?;
            catalog::raise(unit.tx())?;
            instance::raise_reach(unit.tx())?;
            let after = catalog::current(&cache, unit.tx(), Snapshot::Pending)?;
            items::rekey_changed(unit.tx(), &catalog.rules, &after.rules, std::slice::from_ref(&id))?;
            tables::rekey_types(unit.tx(), &catalog, &after, std::slice::from_ref(&id), &unit.at)?;
            items::relink_changed(unit.tx(), &catalog, &after, std::slice::from_ref(&id))?;
            items::drop_tombstones(unit.tx(), &id)?;
            items::reindex_changed(unit.tx(), &catalog.rules, &after.rules)?;
            unit.audit("type", &id, None)?;
            Ok(completed(
                presented(schema, after.provenance.get(&id), &after.types),
                &after,
                &unit.read_only()?,
                &id,
            ))
        })
        .await?;
    Ok(created)
}

// A plugin's next version is judged against what this one declares, so a write drops none of that.
pub(super) fn as_stored(
    tx: &Transaction<'_>,
    catalog: &Catalog,
    id: &str,
    written: &Written,
) -> Result<Obj> {
    let origin = catalog.provenance.get(id).map(|held| &held.origin);
    let (Some(plugin), Some(held)) = (origin.and_then(Origin::plugin), catalog.types.get(id))
    else {
        return Ok(written.schema.clone());
    };
    let bundle = plugins::bundle_of(tx, plugin)?;
    Ok(match installed_as(catalog, bundle.as_ref(), id) {
        Some(declared) => written.keeping_declared(&as_restored(declared, &catalog.types)),
        None => written.keeping_declared(held),
    })
}

pub struct Merge {
    pub label: Option<String>,
    pub description: Option<String>,
    pub guidance: Option<String>,
    pub fields: Obj,
    pub tables: Obj,
}

enum Replacement {
    Whole {
        definition: Obj,
        revision: Option<String>,
    },
    // Read and written in one write, so there is nothing to name.
    Merge(Merge),
}

fn inherited_from<'a>(
    catalog: &'a Catalog,
    stored: &'a Obj,
    member: &str,
    name: &str,
) -> Option<&'a str> {
    let mut seen: Vec<&str> = Vec::new();
    let mut next = text_of(stored, "parent");
    while let Some(parent) = next {
        if seen.contains(&parent) {
            return None;
        }
        seen.push(parent);
        let definition = catalog.types.get(parent)?;
        if definition
            .get(member)
            .and_then(Value::as_object)
            .is_some_and(|held| held.contains_key(name))
        {
            return Some(parent);
        }
        next = text_of(definition, "parent");
    }
    None
}

fn inherited_removal(id: &str, name: &str, owner: &str) -> Refusal {
    Refusal::validation(format!(
        "{id} inherits {name} from {owner}, so it cannot remove it. Removing {name} from {owner} removes it from every type that inherits it."
    ))
}

fn merged(catalog: &Catalog, id: &str, stored: &Obj, merge: Merge) -> Result<Obj> {
    let mut definition = stored.clone();
    definition.remove("provenance");
    let mut fields = definition
        .get("fields")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for (name, value) in merge.fields {
        if !value.is_null() {
            fields.insert(name, value);
        } else if fields.shift_remove(&name).is_none()
            && let Some(owner) = inherited_from(catalog, stored, "fields", &name)
        {
            return Err(inherited_removal(id, &name, owner));
        }
    }
    definition.insert("fields".into(), Value::Object(fields));
    let mut tables = definition
        .get("tables")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    for (name, value) in merge.tables {
        if !value.is_null() {
            tables.insert(name, value);
        } else if tables.shift_remove(&name).is_none()
            && let Some(owner) = inherited_from(catalog, stored, "tables", &name)
        {
            return Err(inherited_removal(id, &name, owner));
        }
    }
    if tables.is_empty() {
        definition.remove("tables");
    } else {
        definition.insert("tables".into(), Value::Object(tables));
    }
    if let Some(label) = merge.label {
        definition.insert("label".into(), label.into());
    }
    if let Some(description) = merge.description {
        definition.insert("description".into(), description.into());
    }
    if let Some(guidance) = merge.guidance {
        definition.insert("guidance".into(), guidance.into());
    }
    Ok(definition)
}

/// Forced schema changes retain stored row values.
/// A `revision` in the body is the one the writer read: it is compared, never stored.
pub async fn replace(
    app: &App,
    caller: &Caller,
    id: String,
    mut body: Obj,
    force: bool,
) -> Result<Value> {
    let revision = match body.remove("revision") {
        None => None,
        Some(Value::String(revision)) => Some(revision),
        Some(_) => {
            return Err(
                Refusal::validation("revision is a string").with_detail("field", "revision")
            );
        }
    };
    let whole = Replacement::Whole {
        definition: body,
        revision,
    };
    replacing(app, caller, id, whole, force).await
}

fn require_revision(
    catalog: &Catalog,
    faults: &Faults,
    id: &str,
    named: Option<&str>,
) -> Result<()> {
    let current = revision_of(&catalog.types, id, catalog.provenance.get(id));
    let Some(named) = named else {
        // A type no read answers with a `revision` must stay repairable and removable.
        return match current {
            Some(_) if !faults.unreadable(TYPE_DEFINITION, id) => Err(missing_field("revision")),
            _ => Ok(()),
        };
    };
    if current.as_deref() == Some(named) {
        return Ok(());
    }
    let refusal = Refusal::new(
        Code::VersionConflict,
        format!("Type \"{id}\" has changed since that revision was read."),
    );
    Err(match current {
        Some(current) => refusal.with_detail("revision", current),
        None => refusal,
    })
}

/// Merges into the definition the write commits, so a change made meanwhile is kept.
pub async fn change(app: &App, caller: &Caller, id: String, merge: Merge) -> Result<Value> {
    replacing(app, caller, id, Replacement::Merge(merge), false).await
}

async fn replacing(
    app: &App,
    caller: &Caller,
    id: String,
    replacement: Replacement,
    force: bool,
) -> Result<Value> {
    let cache = app.catalog_handle();
    let faults = app.faults.clone();
    let replaced = app
        .write(caller, "type.replace", move |unit| {
            let caller = &unit.caller;
            caller.require_door(SchemaKind::Types, Door::Replace)?;
            check_id(&id, "id")?;
            let catalog = catalog::current(&cache, unit.tx(), Snapshot::Pending)?;
            platform_locked(&catalog, &id, "replace")?;
            if !catalog.holds(&id) {
                return Err(not_found(&id));
            }
            caller.require_type(&id, Level::Write)?;
            if let Replacement::Whole { revision, .. } = &replacement {
                require_revision(&catalog, &faults, &id, revision.as_deref())?;
            }
            let stored = catalog.types.get(&id);
            let mut definition = match replacement {
                Replacement::Whole { definition, .. } => definition,
                Replacement::Merge(merge) => {
                    let held = stored.ok_or_else(|| not_found(&id))?;
                    merged(&catalog, &id, held, merge)?
                }
            };
            definition.remove("provenance");
            definition.remove("ancestor_guidance");
            definition.remove(CREATABLE);
            definition.insert("id".into(), Value::String(id.clone()));
            if let Some(held) = stored {
                keep_forms(&mut definition, held);
            }
            let definition = Value::Object(definition);
            let written = validate_written_type(&definition, &catalog.types, stored)
                .map_err(schema_refusal)?;
            let read = resolve(&catalog.types, &id, false).ok().flatten();
            let settled = |schema: Obj| {
                let schema = labelled(schema);
                match stored {
                    Some(stored) => {
                        read_back_free(schema, stored, read.as_ref(), catalog.types.icon_of(&id))
                    }
                    None => schema,
                }
            };
            let schema = settled(as_stored(unit.tx(), &catalog, &id, &written)?);
            let family = with_subtypes(unit.tx(), &id)?;
            // A key without schema.write changes nothing by writing its own definition again, whatever of it the write no longer stores.
            let judged = stored.map_or_else(
                || schema.clone(),
                |held| settled(written.keeping_declared(held)),
            );
            require_evolution(unit.tx(), caller, &family, stored, &judged)?;
            require_reach(caller, &schema, stored)?;
            caller.require_guidance(
                stored.and_then(|held| text_of(held, "guidance")),
                text_of(&schema, "guidance"),
                &unit.at,
            )?;
            if let Some(parent) = text_of(&schema, "parent") {
                let below = descendant_depth(&catalog.types, &id);
                if let Some(fault) = parent_chain_fault(&catalog.types, &id, parent, below) {
                    return Err(Refusal::validation(fault));
                }
            }
            let next = catalog.types.with(schema.clone());
            refuse_unkept_columns(unit.tx(), &catalog.types, &next, &family)?;
            if !force {
                let held = tables::held_in_use(unit.tx(), &catalog.types, &next, &family)?;
                if !held.is_empty() {
                    return Err(Refusal::new(
                        Code::TypeInUse,
                        format!(
                            "Rows hold {}, which this change removes. Remove those rows first, or replace the type with force=true to keep them as they are.",
                            held.join(", ")
                        ),
                    )
                    .with_detail("tables", held));
                }
            }
            if stored.and_then(|held| text_of(held, "parent")) != text_of(&schema, "parent") {
                instance::raise_reach(unit.tx())?;
            }
            store(unit.tx(), &id, &schema, &unit.at)?;
            let after = catalog::current(&cache, unit.tx(), Snapshot::Pending)?;
            items::rekey_changed(unit.tx(), &catalog.rules, &after.rules, &family)?;
            tables::rekey_types(unit.tx(), &catalog, &after, &family, &unit.at)?;
            items::relink_changed(unit.tx(), &catalog, &after, std::slice::from_ref(&id))?;
            items::reindex_changed(unit.tx(), &catalog.rules, &after.rules)?;
            unit.audit("type", &id, None)?;
            let shown = after
                .types
                .owned(&id)
                .ok_or_else(|| Refusal::internal("a replaced type is not in its registry"))?;
            let held = after.provenance.get(&id);
            let shown = presented(shown, held, &after.types);
            Ok(completed(shown, &after, &unit.read_only()?, &id))
        })
        .await?;
    Ok(replaced)
}

fn refuse_unkept_columns(
    tx: &Transaction<'_>,
    before: &Registry,
    after: &Registry,
    family: &[String],
) -> Result<()> {
    let unkept = tables::unkept_columns(tx, before, after, family)?;
    if unkept.is_empty() {
        return Ok(());
    }
    let issues = unkept
        .iter()
        .map(|Unkept { type_id, items, placed }| {
            if *placed {
                Issue::new(
                    "/parent",
                    "a parent under which every item's columns and order are ones a table takes",
                    format!("a parent at or under \"{OWN_TABLE_TYPE}\", while {items} item(s) of \"{type_id}\" hold columns or an order a table cannot take"),
                    "An item there keeps its own table from its columns and order. Correct or remove them first.",
                )
            } else {
                Issue::new(
                    "/fields/order",
                    "an order field while any item holds an order its own table cannot take",
                    format!("no order field, while {items} item(s) of \"{type_id}\" hold such an order"),
                    "Without the field, order names the column an item's table is ordered by. Remove or correct those orders first.",
                )
            }
        })
        .collect();
    Err(schema_refusal(issues))
}

/// A stored definition that does not read can be replaced only by a schema writer.
fn require_evolution(
    tx: &Transaction<'_>,
    caller: &Caller,
    family: &[String],
    stored: Option<&Obj>,
    next: &Obj,
) -> Result<()> {
    if caller.holds(Permission::SchemaWrite) {
        return Ok(());
    }
    let Some(stored) = stored else {
        return caller.require(Permission::SchemaWrite);
    };
    let (mut changes, additions) = evolution_of(stored, next);
    let held = items::held_names(tx, family, &additions)?;
    changes.extend(held.iter().map(|name| format!("fields.{name}")));
    if changes.is_empty() {
        return Ok(());
    }
    changes.sort();
    Err(Refusal::new(
        Code::Forbidden,
        format!(
            "Changing {} requires schema.write. A credential holding metadata.types:write alone may add optional fields that no stored item holds a value under, add a table or an optional column, and name an order for a table without one. It may also change the type's label, plural, description, display hints and version, field, table and column labels and descriptions, and status word descriptions.",
            changes.join(", ")
        ),
    )
    .with_detail("required_scope", Permission::SchemaWrite.word())
    .with_detail("changes", changes))
}

fn remove_row(unit: &Unit<'_, '_>, id: &str) -> Result<()> {
    connector_hosts::drop_deleted_type(unit, id)?;
    unit.tx().execute("DELETE FROM types WHERE id = ?1", [id])?;
    Ok(())
}

/// `force` keeps a type's items, unregistered; the local command removes only unused types.
pub async fn delete(
    app: &App,
    caller: &Caller,
    id: String,
    force: bool,
    revision: Option<String>,
) -> Result<()> {
    let cache = app.catalog_handle();
    let faults = app.faults.clone();
    app.write(caller, "type.delete", move |unit| {
        let caller = &unit.caller;
        caller.require(Permission::SchemaWrite)?;
        let catalog = catalog::current(&cache, unit.tx(), Snapshot::Pending)?;
        platform_locked(&catalog, &id, "delete")?;
        if !catalog.holds(&id) {
            return Err(not_found(&id));
        }
        if caller.is_local() {
            if force {
                return Err(Refusal::new(
                    Code::Forbidden,
                    "The local command removes only unused types. Move their items to another type, and change the folders, views and webhooks that name them, first.",
                ));
            }
        } else {
            caller.require_type(&id, Level::Write)?;
        }
        require_revision(&catalog, &faults, &id, revision.as_deref())?;
        let subtypes = subtypes_of(unit.tx(), &id)?;
        if !subtypes.is_empty() {
            let quoted: Vec<String> = subtypes.iter().map(|subtype| format!("\"{subtype}\"")).collect();
            return Err(Refusal::new(
                Code::TypeHasSubtypes,
                format!(
                    "Type \"{id}\" cannot be deleted while {} inherit from it. Delete them first, or give each a different parent with PUT /types/{{id}}. This is not what ?force=true covers, which is existing items.",
                    quoted.join(", ")
                ),
            )
            .with_detail("subtype_ids", subtypes));
        }
        let held = items::count_of_type(unit.tx(), &id)?;
        let settings = super::moving::naming(unit.tx(), caller, &id, &[])?;
        let named = settings.as_array().is_some_and(|named| !named.is_empty());
        let columns: Vec<String> = tables::constraining_columns(unit.tx(), &catalog, caller, &id)?
            .into_iter()
            .map(|column| column.label)
            .collect();
        if (held > 0 || named || !columns.is_empty()) && !force {
            return Err(Refusal::new(
                Code::TypeInUse,
                format!(
                    "Type \"{id}\" still has {held} item(s), or a folder, view, webhook or table column names it. Move its items to another type, which rewrites those settings, or delete with ?force=true to keep the items, settings and columns as they are."
                ),
            )
            .with_detail("item_count", held)
            .with_detail("settings", settings)
            .with_detail("columns", columns));
        }
        remove_row(unit, &id)?;
        catalog::raise(unit.tx())?;
        instance::raise_reach(unit.tx())?;
        let after = catalog::current(&cache, unit.tx(), Snapshot::Pending)?;
        items::rekey_changed(unit.tx(), &catalog.rules, &after.rules, std::slice::from_ref(&id))?;
        tables::rekey_types(unit.tx(), &catalog, &after, std::slice::from_ref(&id), &unit.at)?;
        items::relink_changed(unit.tx(), &catalog, &after, std::slice::from_ref(&id))?;
        items::reindex_changed(unit.tx(), &catalog.rules, &after.rules)?;
        unit.audit("type", &id, None)?;
        Ok(())
    })
    .await?;
    Ok(())
}

pub(crate) fn ids_under_vendor(tx: &Transaction<'_>, vendor: &str) -> Result<Vec<String>> {
    let mut statement = tx.prepare_cached(
        "SELECT id FROM types WHERE substr(id, 1, length(?1) + 1) = ?1 || '.' ORDER BY id",
    )?;
    let found = statement.query_map([vendor], |row| row.get::<_, String>(0))?;
    let mut ids = Vec::new();
    for id in found {
        let id = id?;
        if crate::app::vendors::vendor_of(&id) == Some(vendor) {
            ids.push(id);
        }
    }
    Ok(ids)
}

pub(crate) fn require_set_free(
    tx: &Transaction<'_>,
    catalog: &Catalog,
    caller: &Caller,
    ids: &[String],
    dropping: &[String],
) -> Result<()> {
    for id in ids {
        platform_locked(catalog, id, "delete")?;
        let outside: Vec<String> = subtypes_of(tx, id)?
            .into_iter()
            .filter(|subtype| !ids.contains(subtype))
            .collect();
        if !outside.is_empty() {
            let quoted: Vec<String> = outside
                .iter()
                .map(|subtype| format!("\"{subtype}\""))
                .collect();
            return Err(Refusal::new(
                Code::TypeHasSubtypes,
                format!(
                    "Type \"{id}\" cannot be deleted while {} inherit from it. Delete them first, or give each a different parent with PUT /types/{{id}}.",
                    quoted.join(", ")
                ),
            )
            .with_detail("subtype_ids", outside));
        }
        let settings = super::moving::naming(tx, caller, id, dropping)?;
        let named = settings.as_array().is_some_and(|named| !named.is_empty());
        let columns: Vec<String> = tables::constraining_columns(tx, catalog, caller, id)?
            .into_iter()
            .filter(|column| !ids.contains(&column.owner))
            .map(|column| column.label)
            .collect();
        if named || !columns.is_empty() {
            return Err(Refusal::new(
                Code::TypeInUse,
                format!(
                    "A folder, view, webhook or table column names type \"{id}\". Change it to name another type, or delete it, first."
                ),
            )
            .with_detail("item_count", items::count_of_type(tx, id)?)
            .with_detail("settings", settings)
            .with_detail("columns", columns));
        }
    }
    Ok(())
}

fn children_first<'a>(
    ids: &[String],
    parent_of: impl Fn(&str) -> Option<&'a str>,
) -> Result<Vec<String>> {
    let mut left: Vec<String> = ids.to_vec();
    let mut ordered = Vec::with_capacity(ids.len());
    while !left.is_empty() {
        let parents: HashSet<&str> = left.iter().filter_map(|id| parent_of(id)).collect();
        let (leaves, rest): (Vec<String>, Vec<String>) = left
            .into_iter()
            .partition(|id| !parents.contains(id.as_str()));
        if leaves.is_empty() {
            return Err(Refusal::internal("the types to delete parent each other"));
        }
        ordered.extend(leaves);
        left = rest;
    }
    Ok(ordered)
}

pub(crate) fn delete_set(
    unit: &Unit<'_, '_>,
    cache: &ArcSwap<Catalog>,
    ids: &[String],
    dropping: &[String],
) -> Result<usize> {
    if ids.is_empty() {
        return Ok(0);
    }
    let catalog = catalog::current(cache, unit.tx(), Snapshot::Pending)?;
    require_set_free(unit.tx(), &catalog, &unit.caller, ids, dropping)?;
    let ordered = children_first(ids, |id| catalog.types.parent_of(id))?;
    for id in &ordered {
        if items::count_of_type(unit.tx(), id)? > 0 {
            return Err(Refusal::internal("a type to delete still holds items"));
        }
        remove_row(unit, id)?;
    }
    catalog::raise(unit.tx())?;
    instance::raise_reach(unit.tx())?;
    let after = catalog::current(cache, unit.tx(), Snapshot::Pending)?;
    items::rekey_changed(unit.tx(), &catalog.rules, &after.rules, &ordered)?;
    tables::rekey_types(unit.tx(), &catalog, &after, &ordered, &unit.at)?;
    items::relink_changed(unit.tx(), &catalog, &after, &ordered)?;
    items::reindex_changed(unit.tx(), &catalog.rules, &after.rules)?;
    for id in &ordered {
        unit.audit_also("type.delete", "type", id, None)?;
    }
    Ok(ordered.len())
}

pub(super) fn subtypes_of(tx: &Transaction<'_>, id: &str) -> Result<Vec<String>> {
    let mut statement = tx.prepare("SELECT id FROM types WHERE parent = ?1 ORDER BY id")?;
    let found = statement.query_map([id], |row| row.get(0))?;
    Ok(found.collect::<std::result::Result<_, _>>()?)
}

fn with_subtypes(tx: &Transaction<'_>, id: &str) -> Result<Vec<String>> {
    let mut family = vec![id.to_string()];
    let mut at = 0;
    while let Some(held) = family.get(at).cloned() {
        for subtype in subtypes_of(tx, &held)? {
            if !family.contains(&subtype) {
                family.push(subtype);
            }
        }
        at += 1;
    }
    Ok(family)
}

pub async fn set_icon(app: &App, caller: &Caller, id: String, body: Obj) -> Result<Value> {
    let icon = body
        .get("icon")
        .ok_or_else(|| missing_field("icon"))?
        .clone();
    if !icon.is_string() {
        return Err(Refusal::validation("icon is a string").with_detail("field", "icon"));
    }
    if let Some(issue) = icon_issue(Some(&icon), "/icon") {
        return Err(Refusal::new(Code::InvalidSchema, "Invalid type icon")
            .with_detail("errors", json!([issue.to_json()])));
    }
    change_icon(
        app,
        caller,
        id,
        "type.icon.set",
        icon.as_str().map(str::to_string),
    )
    .await
}

pub async fn clear_icon(app: &App, caller: &Caller, id: String) -> Result<Value> {
    change_icon(app, caller, id, "type.icon.clear", None).await
}

async fn change_icon(
    app: &App,
    caller: &Caller,
    id: String,
    action: &'static str,
    icon: Option<String>,
) -> Result<Value> {
    let cache = app.catalog_handle();
    let answered = app
        .write(caller, action, move |unit| {
            let caller = &unit.caller;
            caller.require_door(SchemaKind::Types, Door::Change)?;
            let catalog = catalog::current(&cache, unit.tx(), Snapshot::Pending)?;
            if !catalog.holds(&id) {
                return Err(not_found(&id));
            }
            caller.require_type(&id, Level::Write)?;
            unit.tx().execute(
                "UPDATE types SET owner_icon = ?2, updated_at = ?3 WHERE id = ?1",
                params![id, icon, unit.at],
            )?;
            catalog::raise(unit.tx())?;
            unit.audit("type", &id, None)?;
            let after = catalog::current(&cache, unit.tx(), Snapshot::Pending)?;
            let resolved = resolve(&after.types, &id, false)
                .map_err(|fault| chain_refusal(&fault))?
                .ok_or_else(|| not_found(&id))?;
            let held = after.provenance.get(&id);
            Ok(completed(
                presented(resolved, held, &after.types),
                &after,
                &unit.read_only()?,
                &id,
            ))
        })
        .await?;
    Ok(answered)
}

#[derive(Clone)]
pub struct Archived {
    pub definition: Value,
    pub origin: Origin,
    pub created_by: Option<Value>,
}

pub struct Restoring {
    fresh: Vec<(String, Obj, Origin, Option<Value>)>,
    pub skipped: usize,
    pub kept: Vec<String>,
}

impl Restoring {
    pub fn registered(&self) -> usize {
        self.fresh.len()
    }

    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.fresh.iter().map(|(id, _, _, _)| id.as_str())
    }

    pub fn require_guidance(&self, caller: &Caller, at: &str) -> Result<()> {
        self.fresh.iter().try_for_each(|(_, schema, _, _)| {
            caller.require_guidance(None, text_of(schema, "guidance"), at)
        })
    }

    pub fn rows(&self) -> Vec<Obj> {
        self.fresh
            .iter()
            .map(|(_, schema, _, _)| schema.clone())
            .collect()
    }
}

fn reserved(id: &str, why: String) -> Refusal {
    Refusal::new(
        Code::Forbidden,
        format!("The archive registers {id}, {why}, which no archive can restore."),
    )
}

// No registration rule belongs here: it would refuse the backup of an instance that held the type before the rule.
pub fn plan_restored(catalog: &Catalog, archived: &[Archived]) -> Result<Restoring> {
    let mut plan = Restoring {
        fresh: Vec::new(),
        skipped: 0,
        kept: Vec::new(),
    };
    let mut fresh = Vec::new();
    // A held type that does not read is judged by nothing, and its archived definition stands in for it where a new type names it as parent.
    let mut judged_with = Vec::new();
    for line in archived {
        let definition = line.definition.as_object().ok_or_else(|| {
            Refusal::new(Code::InvalidSchema, "An archived type is not an object")
        })?;
        let id = text_of(definition, "id").unwrap_or_default();
        check_id(id, "/id")?;
        if let Some(root) = grammar::platform_root(id) {
            return Err(reserved(
                id,
                format!("a type in the reserved {root}.* namespace"),
            ));
        }
        let held = catalog.types.get(id);
        if held.is_none() {
            judged_with.push(definition.clone());
        }
        if !catalog.holds(id) {
            fresh.push((line, definition));
        } else if held.is_some_and(|held| same_when_restored(catalog, held, definition)) {
            plan.skipped += 1;
        } else {
            plan.kept.push(id.to_string());
        }
    }
    let registry = with_set_stored(&catalog.types, &judged_with);
    for (_, definition) in &fresh {
        let id = text_of(definition, "id").unwrap_or_default();
        if let Some(parent) = text_of(definition, "parent").filter(|parent| !parent.is_empty())
            && let Some(fault) = restored_chain_fault(&registry, id, parent)
        {
            return Err(Refusal::validation(fault).with_detail("type_id", id));
        }
    }
    for (line, definition) in fresh {
        if let Some(issue) = app_guidance_issue(definition) {
            return Err(schema_refusal(vec![issue]));
        }
        let id = text_of(definition, "id").unwrap_or_default().to_string();
        let schema = validate_restored_type(&line.definition, &registry)
            .map_err(|issues| schema_refusal(issues).with_detail("type_id", id.as_str()))?;
        plan.fresh.push((
            id,
            labelled(schema),
            line.origin.clone(),
            line.created_by.clone(),
        ));
    }
    Ok(plan)
}

pub fn archived_rules(catalog: &Catalog, archived: &[Archived]) -> Rules {
    let definitions: Vec<Obj> = archived
        .iter()
        .filter_map(|line| line.definition.as_object().cloned())
        .collect();
    let registry = with_set_stored(&catalog.types, &definitions);
    Rules::from_rows(registry.rows().values()).0
}

fn same_when_restored(catalog: &Catalog, held: &Obj, archived: &Obj) -> bool {
    let restored = |definition| labelled(as_restored(definition, &catalog.types));
    same_object(&restored(held), &restored(archived))
}

pub fn write_restored(
    unit: &crate::app::unit::Unit<'_, '_>,
    cache: &arc_swap::ArcSwap<Catalog>,
    before: &Catalog,
    plan: Restoring,
) -> Result<()> {
    if plan.fresh.is_empty() {
        return Ok(());
    }
    let tx = unit.tx();
    let mut ids = Vec::new();
    for (id, schema, origin, created_by) in plan.fresh {
        let parent = text_of(&schema, "parent").map(str::to_string);
        let (plugin, version) = origin.columns();
        tx.execute(
            "INSERT INTO types (id, parent, origin, plugin_name, plugin_version, created_by, \
             definition, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
            params![
                id,
                parent,
                origin.word(),
                plugin,
                version,
                created_by.map(|by| by.to_string()),
                Value::Object(schema).to_string(),
                unit.at,
            ],
        )?;
        unit.audit("type", &id, None)?;
        ids.push(id);
    }
    catalog::raise(tx)?;
    instance::raise_reach(tx)?;
    let after = catalog::current(cache, tx, Snapshot::Pending)?;
    items::rekey_changed(tx, &before.rules, &after.rules, &ids)?;
    tables::rekey_types(tx, before, &after, &ids, &unit.at)?;
    items::relink_changed(tx, before, &after, &ids)?;
    for id in &ids {
        items::drop_tombstones(tx, id)?;
    }
    items::reindex_changed(tx, &before.rules, &after.rules)
}

pub fn restore_icons(
    unit: &crate::app::unit::Unit<'_, '_>,
    catalog: &Catalog,
    icons: &[(String, String)],
) -> Result<(usize, usize)> {
    let (mut added, mut held) = (0, 0);
    for (id, icon) in icons {
        if catalog.types.icon_of(id).is_some() {
            held += 1;
            continue;
        }
        unit.tx().execute(
            "UPDATE types SET owner_icon = ?2, updated_at = ?3 WHERE id = ?1",
            params![id, icon, unit.at],
        )?;
        added += 1;
    }
    if added > 0 {
        catalog::raise(unit.tx())?;
    }
    Ok((added, held))
}

pub struct InstallPlan {
    fresh: Vec<Obj>,
    replaced: Vec<Obj>,
}

fn clashes_refusal(clashes: Vec<marfa_rules::plugin::ChildClash>) -> Refusal {
    let mut named: Vec<&str> = clashes.iter().map(|clash| clash.type_id.as_str()).collect();
    named.dedup();
    let message = format!(
        "This version of the plugin gives a type a field or status word that {} already declares in another shape. Change or remove it on {}, then install again.",
        named.join(", "),
        if named.len() == 1 {
            "that type"
        } else {
            "each of those types"
        }
    );
    let conflicts: Vec<Value> = clashes
        .iter()
        .map(|clash| {
            json!({
                "type": clash.type_id,
                "field": clash.field,
                "attribute": clash.attribute,
                "inherited_from": clash.inherited_from,
                "inherited": clash.inherited,
                "declared": clash.declared,
            })
        })
        .collect();
    Refusal::new(Code::PluginChildConflict, message).with_detail("conflicts", conflicts)
}

fn narrows_refusal(changes: Vec<Value>) -> Refusal {
    let named: Vec<String> = changes
        .iter()
        .filter_map(|change| {
            Some(format!(
                "{} {}",
                change.get("type")?.as_str()?,
                change.get("path")?.as_str()?
            ))
        })
        .collect();
    Refusal::new(
        Code::PluginNarrows,
        format!(
            "A newer version of a plugin may only add to its types, and this one removes or narrows: {}.",
            named.join(", ")
        ),
    )
    .with_detail("changes", changes)
}

fn narrowed(id: &str, narrowing: marfa_rules::plugin::Narrowing) -> Value {
    json!({ "type": id, "path": narrowing.path, "message": narrowing.message })
}

fn dropped(id: &str) -> Value {
    json!({
        "type": id,
        "path": "",
        "message": format!("The plugin no longer holds {id}, which a newer version cannot do"),
    })
}

fn early_install_refusal(definition: &Obj, id: &str) -> Result<()> {
    let early = early_refusal(definition)
        .map_err(|error| Refusal::internal(&format!("the type grammar did not read: {error}")))?;
    match early.filter(|early| early.applies_to_install()) {
        Some(Early::NoFields) => Err(missing_field("fields").with_detail("type_id", id)),
        Some(_) => Err(invalid_id("/id").with_detail("type_id", id)),
        None => Ok(()),
    }
}

pub fn plan_install(
    caller: &Caller,
    catalog: &Catalog,
    name: &str,
    definitions: &[Obj],
    installed: Option<&Obj>,
    defaults: impl FnOnce() -> Result<Policy>,
    at: &str,
) -> Result<InstallPlan> {
    let ids: Vec<&str> = definitions
        .iter()
        .filter_map(|definition| text_of(definition, "id"))
        .collect();
    for id in &ids {
        check_id(id, "/id")?;
        if catalog.holds(id)
            && catalog
                .provenance
                .get(*id)
                .and_then(|held| held.origin.plugin())
                != Some(name)
        {
            return Err(Refusal::new(
                Code::TypeExists,
                format!("Type \"{id}\" already exists, and this plugin did not install it."),
            )
            .with_detail("type_id", *id));
        }
    }
    let published: Vec<Obj> = installed
        .and_then(|bundle| bundle.get("types"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object)
        .cloned()
        .collect();
    let mut changes: Vec<Value> = published
        .iter()
        .filter_map(|held| text_of(held, "id"))
        .filter(|id| !ids.contains(id))
        .map(dropped)
        .collect();
    changes.extend(
        catalog
            .provenance
            .iter()
            .filter(|(id, held)| held.origin.plugin() == Some(name) && !ids.contains(&id.as_str()))
            .map(|(id, _)| dropped(id)),
    );
    let registry = with_set_stored(&catalog.types, definitions);
    let shaped = definitions
        .iter()
        .fold(catalog.types.clone(), |held, definition| {
            held.with(marfa_rules::plugin::provisional(definition))
        });
    let clashes = marfa_rules::plugin::child_clashes(&catalog.types, &shaped, &ids);
    if !clashes.is_empty() {
        return Err(clashes_refusal(clashes));
    }
    for definition in definitions {
        let id = text_of(definition, "id").unwrap_or_default();
        if let Some(parent) = text_of(definition, "parent") {
            if let Some(fault) = parent_chain_fault(&registry, id, parent, 0) {
                return Err(Refusal::validation(fault).with_detail("type_id", id));
            }
            let outside = !ids.contains(&parent)
                && !Catalog::ships(parent)
                && parent.split('.').next() != Some("common");
            if outside {
                caller.require_type(parent, Level::Write)?;
            }
        }
    }
    let mut plan = InstallPlan {
        fresh: Vec::new(),
        replaced: Vec::new(),
    };
    for definition in definitions {
        let id = text_of(definition, "id").unwrap_or_default();
        early_install_refusal(definition, id)?;
        let input = Value::Object(definition.clone());
        let stored = catalog.types.get(id).filter(|_| catalog.holds(id));
        let judged = match stored {
            Some(held) => validate_replacing_type(&input, &registry, held),
            None => validate_type(&input, &registry),
        };
        let schema =
            labelled(judged.map_err(|issues| schema_refusal(issues).with_detail("type_id", id))?);
        if let Some(before) = published
            .iter()
            .find(|held| text_of(held, "id") == Some(id))
        {
            changes.extend(
                marfa_rules::plugin::narrowings(before, definition)
                    .into_iter()
                    .map(|narrowing| narrowed(id, narrowing)),
            );
        }
        caller.require_guidance(
            stored.and_then(|held| text_of(held, "guidance")),
            text_of(&schema, "guidance"),
            at,
        )?;
        match stored {
            Some(held) => {
                changes.extend(
                    marfa_rules::plugin::narrowings(held, &schema)
                        .into_iter()
                        .map(|narrowing| narrowed(id, narrowing)),
                );
                let shipped = installed_as(catalog, installed, id);
                plan.replaced
                    .push(with_owner_windows(shipped, held, schema));
            }
            None => plan.fresh.push(schema),
        }
    }
    if !plan.replaced.is_empty() {
        let planned: Vec<Obj> = plan.fresh.iter().chain(&plan.replaced).cloned().collect();
        changes.extend(
            install_lessens(defaults()?, &catalog.types, definitions, &planned)
                .into_iter()
                .map(|(id, narrowing)| narrowed(&id, narrowing)),
        );
    }
    if !changes.is_empty() {
        changes.sort_by(|a, b| {
            (a["type"].as_str(), a["path"].as_str()).cmp(&(b["type"].as_str(), b["path"].as_str()))
        });
        changes.dedup_by(|a, b| a["type"] == b["type"] && a["path"] == b["path"]);
        return Err(narrows_refusal(changes));
    }
    Ok(plan)
}

pub fn write_install(
    unit: &crate::app::unit::Unit<'_, '_>,
    cache: &arc_swap::ArcSwap<Catalog>,
    before: &Catalog,
    plan: InstallPlan,
    origin: &Origin,
) -> Result<()> {
    let tx = unit.tx();
    let (plugin, version) = origin.columns();
    let creator = unit.caller.actor().to_string();
    let mut fresh = Vec::new();
    for schema in &plan.fresh {
        let id = text_of(schema, "id").unwrap_or_default().to_string();
        tx.execute(
            "INSERT INTO types (id, parent, origin, plugin_name, plugin_version, created_by, \
             definition, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?8)",
            params![
                id,
                text_of(schema, "parent"),
                origin.word(),
                plugin,
                version,
                creator,
                Value::Object(schema.clone()).to_string(),
                unit.at,
            ],
        )?;
        unit.audit_also("type.register", "type", &id, None)?;
        fresh.push(id);
    }
    let mut family = fresh.clone();
    for schema in &plan.replaced {
        let id = text_of(schema, "id").unwrap_or_default().to_string();
        tx.execute(
            "UPDATE types SET parent = ?2, definition = ?3, origin = ?4, plugin_name = ?5, \
             plugin_version = ?6, updated_at = ?7 WHERE id = ?1",
            params![
                id,
                text_of(schema, "parent"),
                Value::Object(schema.clone()).to_string(),
                origin.word(),
                plugin,
                version,
                unit.at,
            ],
        )?;
        unit.audit_also("type.replace", "type", &id, None)?;
        for held in with_subtypes(tx, &id)? {
            if !family.contains(&held) {
                family.push(held);
            }
        }
    }
    if family.is_empty() {
        return Ok(());
    }
    catalog::raise(tx)?;
    instance::raise_reach(tx)?;
    let after = catalog::current(cache, tx, Snapshot::Pending)?;
    items::rekey_changed(tx, &before.rules, &after.rules, &family)?;
    tables::rekey_types(tx, before, &after, &family, &unit.at)?;
    items::relink_changed(tx, before, &after, &family)?;
    for id in &fresh {
        items::drop_tombstones(tx, id)?;
    }
    items::reindex_changed(tx, &before.rules, &after.rules)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::catalog::Provenance;

    #[test]
    fn a_set_of_types_is_deleted_children_before_parents() {
        let parents = [
            ("app.acme.leaf", Some("app.acme.middle")),
            ("app.acme.middle", Some("app.acme.root")),
            ("app.acme.root", Some("core.note")),
            ("app.acme.alone", None),
        ];
        let parent_of = |id: &str| {
            parents
                .iter()
                .find(|(type_id, _)| *type_id == id)
                .and_then(|(_, parent)| *parent)
        };
        let ids: Vec<String> = [
            "app.acme.root",
            "app.acme.alone",
            "app.acme.middle",
            "app.acme.leaf",
        ]
        .map(str::to_string)
        .to_vec();
        let ordered = children_first(&ids, parent_of).unwrap();
        let at = |id: &str| ordered.iter().position(|one| one == id).unwrap();
        assert_eq!(ordered.len(), 4);
        assert!(at("app.acme.leaf") < at("app.acme.middle"));
        assert!(at("app.acme.middle") < at("app.acme.root"));
    }

    #[test]
    fn types_that_parent_each_other_are_refused_not_looped() {
        let parent_of = |id: &str| match id {
            "app.acme.a" => Some("app.acme.b"),
            _ => Some("app.acme.a"),
        };
        let ids = vec!["app.acme.a".to_string(), "app.acme.b".to_string()];
        assert!(children_first(&ids, parent_of).is_err());
    }

    #[test]
    fn a_named_revision_never_matches_a_type_that_does_not_read() {
        let mut catalog = Catalog::empty();
        catalog.provenance.insert(
            "acme.damaged".into(),
            Provenance {
                origin: Origin::Registered,
                created_by: None,
            },
        );
        let faults = Faults::default();
        assert!(require_revision(&catalog, &faults, "acme.damaged", None).is_ok());
        let refused = require_revision(&catalog, &faults, "acme.damaged", Some("0")).unwrap_err();
        assert_eq!(refused.code, Code::VersionConflict);
    }
}
