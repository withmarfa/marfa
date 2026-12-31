use marfa_rules::schema::{
    Obj, canonical, parent_chain_fault, resolve, roles_of, stored_shape_conflicts,
    stored_thumbnail_conflicts, validate_written_type,
};
use serde_json::{Value, json};

use super::write::as_stored;
use super::{
    CREATABLE, chain_refusal, check_id, completed, presented, schema_refusal, unreadable_refusal,
};
use crate::app::App;
use crate::app::answers::Listing;
use crate::app::catalog::{self, Catalog, Snapshot, provenance_json};
use crate::app::connectors::{ReadOnly, read_only};
use crate::app::faults::TYPE_DEFINITION;
use crate::app::items::Reader;
use crate::app::refusal::{Code, Refusal, Result};

pub struct Types;

impl Listing for Types {
    type Named = String;

    fn named(&self, read: &Reader<'_, '_>) -> Result<Vec<String>> {
        let ids = read.catalog.types.ids();
        Ok(ids.into_iter().map(str::to_string).collect())
    }

    fn record(&self, read: &Reader<'_, '_>, id: &String) -> Result<Option<Value>> {
        Ok(listed(&read.catalog, &read.read_only, id))
    }
}

fn listed(catalog: &Catalog, read_only: &ReadOnly, id: &str) -> Option<Value> {
    let mut schema = catalog.types.owned(id)?;
    let mut own: Vec<&str> = schema
        .get("roles")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    own.sort_unstable();
    let own = json!(own);
    let plural = schema.remove("plural");
    if let Some(plural) =
        plural.filter(|plural| plural.as_str().is_some_and(|text| !text.is_empty()))
    {
        schema.insert("plural".into(), plural);
    }
    if let Ok(Some(roles)) = roles_of(&catalog.types, id) {
        schema.insert("roles".into(), json!(roles));
    }
    let conflicts: Vec<Value> = stored_shape_conflicts(&schema, &catalog.types)
        .into_iter()
        .chain(stored_thumbnail_conflicts(&schema, &catalog.types))
        .map(|conflict| {
            json!({
                "field": conflict.field,
                "attribute": conflict.attribute,
                "inherited": conflict.inherited,
                "declared": conflict.declared,
                "inherited_from": conflict.owner,
            })
        })
        .collect();
    if !conflicts.is_empty() {
        schema.insert("conflicts".into(), Value::Array(conflicts));
    }
    schema.insert("own_roles".into(), own);
    schema.insert(
        "provenance".into(),
        provenance_json(catalog.provenance.get(id)),
    );
    Some(completed(Value::Object(schema), catalog, read_only, id))
}

pub async fn get(app: &App, id: String) -> Result<Value> {
    let cache = app.catalog_handle();
    let marked = app.read_only_handle();
    let clock = app.clock.clone();
    let faults = app.faults.clone();
    app.db
        .read(move |tx| {
            let catalog = catalog::current(&cache, tx, Snapshot::Committed)?;
            if catalog.is_unreadable(&id) || faults.unreadable(TYPE_DEFINITION, &id) {
                return Err(unreadable_refusal(&id));
            }
            match resolve(&catalog.types, &id, false) {
                Ok(Some(schema)) => {
                    let shown = presented(schema, catalog.provenance.get(&id), &catalog.types);
                    let held =
                        read_only::current(&marked, tx, &clock.stamp(), Snapshot::Committed)?;
                    Ok(completed(shown, &catalog, &held, &id))
                }
                Ok(None) => Err(Refusal::new(
                    Code::TypeNotFound,
                    format!("Type \"{id}\" not found"),
                )),
                Err(fault) => Err(chain_refusal(&fault)),
            }
        })
        .await
}

pub async fn normalize(app: &App, mut body: Obj) -> Result<Value> {
    body.remove(CREATABLE);
    if let Some(id) = body.get("id").and_then(Value::as_str) {
        check_id(id, "/id")?;
    }
    let cache = app.catalog_handle();
    app.db
        .read(move |tx| {
            let catalog = catalog::current(&cache, tx, Snapshot::Committed)?;
            let written = validate_written_type(&Value::Object(body), &catalog.types, None)
                .map_err(schema_refusal)?;
            let id = written
                .schema
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| Refusal::internal("a judged type has no id"))?
                .to_string();
            let schema = as_stored(tx, &catalog, &id, &written)?;
            if let Some(parent) = schema.get("parent").and_then(Value::as_str)
                && let Some(fault) = parent_chain_fault(&catalog.types, &id, parent, 0)
            {
                return Err(Refusal::validation(fault));
            }
            let registered = catalog.types.get(&id).cloned().map(canonical);
            let resolved = resolve(&catalog.types.without_icons(), &id, true)
                .map_err(|fault| chain_refusal(&fault))?
                .map(canonical);
            Ok(json!({
                "type": canonical(schema),
                "registered_type": registered,
                "resolved_type": resolved,
            }))
        })
        .await
}
