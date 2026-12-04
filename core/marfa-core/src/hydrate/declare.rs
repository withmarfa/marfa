use std::sync::atomic::AtomicBool;

use crate::error::CoreError;
use crate::http::{Http, Registration, Replacement};
use crate::model::UnregisteredType;
use crate::store;
use crate::{Core, Result};
use marfa_rules::wire::WireCatalog;

#[derive(Default)]
pub(super) struct Declared {
    pub(super) registered: Vec<String>,
    pub(super) unregistered: Vec<UnregisteredType>,
    pub(super) replaced: Vec<String>,
    pub(super) unreplaced: Vec<UnregisteredType>,
    pub(super) changed: bool,
}

pub(super) fn registration_needs(id: &str, json: &str) -> Vec<String> {
    let Ok(definition) = serde_json::from_str::<serde_json::Value>(json) else {
        return Vec::new();
    };
    let parent = definition.get("parent").and_then(serde_json::Value::as_str);
    let constraints = definition
        .get("tables")
        .and_then(serde_json::Value::as_object)
        .into_iter()
        .flat_map(|tables| tables.values())
        .filter_map(|table| table.get("columns")?.as_object())
        .flat_map(|columns| columns.values())
        .filter_map(|column| column.get("type_constraints")?.as_array())
        .flatten()
        .filter_map(serde_json::Value::as_str);
    let mut needs: Vec<String> = Vec::new();
    for named in parent.into_iter().chain(constraints) {
        if named != id && !needs.iter().any(|held| held == named) {
            needs.push(named.to_string());
        }
    }
    needs
}

pub(super) fn parent_need(id: &str, json: &str) -> Vec<String> {
    serde_json::from_str::<serde_json::Value>(json)
        .ok()
        .and_then(|row| row.get("parent")?.as_str().map(str::to_string))
        .filter(|parent| parent != id)
        .into_iter()
        .collect()
}

type Row = (String, String);

pub(super) fn in_order_of_need(
    mut rows: Vec<Row>,
    needs: fn(&str, &str) -> Vec<String>,
) -> (Vec<Row>, Vec<Row>) {
    let mut waits: Vec<Vec<String>> = rows.iter().map(|(id, json)| needs(id, json)).collect();
    let mut ordered = Vec::with_capacity(rows.len());
    while let Some(at) = (0..rows.len()).find(|&at| {
        !waits[at]
            .iter()
            .any(|need| rows.iter().any(|(id, _)| id == need))
    }) {
        waits.remove(at);
        ordered.push(rows.remove(at));
    }
    (ordered, rows)
}

pub(super) fn in_order_of_registration(
    rows: Vec<(String, String)>,
) -> Result<Vec<(String, String)>> {
    let (ordered, left) = in_order_of_need(rows, registration_needs);
    if left.is_empty() {
        return Ok(ordered);
    }
    let waits: Vec<Vec<String>> = left
        .iter()
        .map(|(id, json)| registration_needs(id, json))
        .collect();
    Err(waiting_on_each_other(&left, &waits))
}

fn waiting_on_each_other(rows: &[(String, String)], waits: &[Vec<String>]) -> CoreError {
    let mut path: Vec<usize> = Vec::new();
    let mut at = 0;
    let ring: Vec<&str> = loop {
        if let Some(from) = path.iter().position(|&seen| seen == at) {
            break path[from..]
                .iter()
                .chain(std::iter::once(&at))
                .map(|&at| rows[at].0.as_str())
                .collect();
        }
        path.push(at);
        match waits[at]
            .iter()
            .find_map(|need| rows.iter().position(|(id, _)| id == need))
        {
            Some(next) => at = next,
            None => break rows.iter().map(|(id, _)| id.as_str()).collect(),
        }
    };
    CoreError::Invalid(format!(
        "the declared types {} each need the next registered first, as a parent \
         or in a table column's type_constraints, so none of them can be registered",
        ring.join(" -> ")
    ))
}

/// A declaration outside `app.` or naming `provenance` is reported `invalid` and not sent. "Another definition" is judged by the server (`POST /types/normalize`).
pub(super) fn declare_on_instance(
    core: &Core,
    http: &Http,
    catalog: &WireCatalog,
    stop: &AtomicBool,
) -> Result<Declared> {
    let declared: Vec<(String, String)> = {
        let conn = core.conn()?;
        store::declared_type_rows(&conn)?
    };
    let mut done = Declared::default();
    let mut owned = Vec::new();
    for (id, json) in declared {
        match stored_declaration(&id, &json) {
            Ok(()) => owned.push((id, json)),
            Err(refusal) => done.unregistered.push(UnregisteredType {
                id,
                code: refusal.code.as_str().to_string(),
                message: refusal.message,
            }),
        }
    }
    let held = |id: &str| catalog.types.iter().any(|held| held.id == id);
    let (present, missing): (Vec<_>, Vec<_>) = owned.into_iter().partition(|(id, _)| held(id));
    let missing = in_order_of_registration(missing)?;
    let (mut own, looped) = in_order_of_need(present, parent_need);
    own.extend(looped);
    for (id, json) in missing {
        crate::catch_up::refuse_if_stopped(stop)?;
        match http.register_type(&json)? {
            Registration::Registered => {
                done.registered.push(id);
                done.changed = true;
            }
            Registration::Held => done.changed = true,
            Registration::Refused { code, message } => {
                done.unregistered
                    .push(UnregisteredType { id, code, message })
            }
        }
    }
    for (id, json) in own {
        crate::catch_up::refuse_if_stopped(stop)?;
        // A refused normalization is no verdict that the type matches: the replacement is asked for.
        let differs = match http.normalized_type(&json) {
            Ok(normalized) => !normalized.is_held(),
            Err(error) if error.is_environmental() => return Err(error),
            Err(
                CoreError::Validation { .. }
                | CoreError::Forbidden { .. }
                | CoreError::NotFound { .. }
                | CoreError::Server { .. },
            ) => true,
            Err(error) => return Err(error),
        };
        if !differs {
            continue;
        }
        // Read just before the write: replacing a parent moves its subtypes' revisions.
        let revision = match http.type_revision(&id) {
            Ok(revision) => revision,
            Err(error) if error.is_environmental() => return Err(error),
            // A type that does not read has none, and the replacement's answer is the verdict.
            Err(
                CoreError::Validation { .. }
                | CoreError::Forbidden { .. }
                | CoreError::NotFound { .. }
                | CoreError::Server { .. },
            ) => None,
            Err(error) => return Err(error),
        };
        match http.replace_type(&id, &naming(&json, revision))? {
            Replacement::Replaced => {
                done.replaced.push(id);
                done.changed = true;
            }
            Replacement::Refused { code, message } => {
                done.unreplaced.push(UnregisteredType { id, code, message })
            }
        }
    }
    Ok(done)
}

fn naming(definition: &str, revision: Option<String>) -> String {
    match (serde_json::from_str(definition), revision) {
        (Ok(serde_json::Value::Object(mut row)), Some(revision)) => {
            row.insert("revision".into(), revision.into());
            serde_json::Value::Object(row).to_string()
        }
        _ => definition.to_string(),
    }
}

fn stored_declaration(id: &str, json: &str) -> std::result::Result<(), marfa_rules::RuleError> {
    marfa_rules::catalog::app_declaration(id)?;
    match serde_json::from_str::<serde_json::Value>(json) {
        Ok(serde_json::Value::Object(row)) => {
            marfa_rules::catalog::refuse_declared_provenance(id, &row)
        }
        _ => Ok(()),
    }
}
