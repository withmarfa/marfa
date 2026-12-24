use super::laying::{cleared, replaces_properties};
use super::meta::{meta_get, meta_set};
use super::queue::read_writes;
use super::verdicts::read_of;
use crate::error::CoreError;
use crate::model::{QueuedWrite, WriteKind};
use rusqlite::{Connection, params};
use serde_json::{Map, Value};
use std::collections::HashSet;

pub(super) type EditField = (bool, String);

#[derive(Default, serde::Serialize, serde::Deserialize)]
pub(super) struct CoveredEffect {
    pub(super) attempt: String,
    pub(super) excluded_attempts: HashSet<String>,
    pub(super) fields: HashSet<EditField>,
    pub(super) whole: bool,
}

pub(super) fn effect_key(id: &str) -> String {
    format!("dead_effect/{id}")
}

pub(super) fn covered_effect(
    conn: &Connection,
    row: &QueuedWrite,
) -> Result<CoveredEffect, CoreError> {
    let saved: CoveredEffect = meta_get(conn, &effect_key(&row.id))?
        .map(|json| serde_json::from_str(&json))
        .transpose()?
        .unwrap_or_default();
    Ok(if saved.attempt == row.idempotency_key {
        saved
    } else {
        CoveredEffect {
            attempt: row.idempotency_key.clone(),
            ..CoveredEffect::default()
        }
    })
}

pub(super) fn edit_fields(
    conn: &Connection,
    row: &QueuedWrite,
) -> Result<HashSet<EditField>, CoreError> {
    let mut fields = HashSet::new();
    if let Some(body) = row.body.as_object() {
        for (key, value) in body {
            if matches!(key.as_str(), "version" | "properties_mode" | "retype") {
                continue;
            }
            if key == "clear_properties" {
                fields.extend(cleared(&row.body).map(|key| (true, key.to_string())));
            } else if key == "properties"
                && let Some(properties) = value.as_object()
            {
                fields.extend(
                    properties
                        .iter()
                        .filter(|(_, value)| {
                            row.kind == WriteKind::UpdateEdge
                                || !value.is_null()
                                || replaces_properties(&row.body)
                        })
                        .map(|(key, _)| (true, key.clone())),
                );
            } else {
                fields.insert((false, key.clone()));
            }
        }
    }
    if replaces_properties(&row.body)
        && let Some(read) = read_of(conn, &row.id)?
    {
        let read: Value = serde_json::from_str(&read)?;
        if let Some(properties) = read.get("properties").and_then(Value::as_object) {
            fields.extend(properties.keys().map(|key| (true, key.clone())));
        }
    }
    Ok(fields)
}

pub(super) fn is_tag_write(row: &QueuedWrite) -> bool {
    matches!(
        row.kind,
        WriteKind::AddTag | WriteKind::RemoveTag | WriteKind::ReplaceTags
    )
}

pub(super) fn tag_targets(row: &QueuedWrite) -> Vec<String> {
    let named: Vec<String> = if row.kind == WriteKind::RemoveTag {
        row.tag.iter().cloned().collect()
    } else {
        row.body
            .get("tags")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|tag| tag.as_str().map(str::to_string))
            .collect()
    };
    let mut targets: Vec<String> = Vec::with_capacity(named.len());
    for tag in named {
        if !targets.contains(&tag) {
            targets.push(tag);
        }
    }
    targets
}

pub(super) fn tag_field(tag: &str) -> EditField {
    (false, format!("tag/{tag}"))
}

pub(super) fn same_tag_subject(a: &QueuedWrite, b: &QueuedWrite) -> bool {
    is_tag_write(a) && is_tag_write(b) && a.item_id.is_some() && a.item_id == b.item_id
}

pub(super) fn supersedes(later: &QueuedWrite, earlier: &QueuedWrite) -> bool {
    match (earlier.kind, later.kind) {
        (WriteKind::AddTag | WriteKind::RemoveTag, WriteKind::AddTag | WriteKind::RemoveTag) => {
            earlier.item_id.is_some()
                && earlier.item_id == later.item_id
                && earlier.tag.is_some()
                && earlier.tag == later.tag
        }
        (
            WriteKind::DeleteItem
            | WriteKind::TrashNamedItem
            | WriteKind::RestoreItem
            | WriteKind::TransitionItem,
            WriteKind::DeleteItem
            | WriteKind::TrashNamedItem
            | WriteKind::RestoreItem
            | WriteKind::TransitionItem,
        ) => earlier.item_id.is_some() && earlier.item_id == later.item_id,
        (WriteKind::CreateEdge | WriteKind::UpdateEdge, WriteKind::DeleteEdge)
        | (WriteKind::DeleteEdge, WriteKind::CreateEdge) => {
            earlier.edge_id.is_some() && earlier.edge_id == later.edge_id
        }
        (WriteKind::UploadBlob, WriteKind::UploadBlob) => {
            earlier.blob.is_some() && earlier.blob == later.blob
        }
        _ => {
            earlier.kind == later.kind
                && earlier.subject_id().is_some()
                && earlier.subject_id() == later.subject_id()
                && earlier.namespace == later.namespace
                && earlier.body == later.body
        }
    }
}

pub(super) fn learn_covered_effects(
    conn: &Connection,
    accepted: &QueuedWrite,
) -> Result<(), CoreError> {
    let older = read_writes(
        conn,
        "WHERE verdict IN ('blocked', 'dead') AND seq < (SELECT seq FROM queue WHERE id = ?1)
          AND (item_id = ?2 OR edge_id = ?3 OR blob = ?4)",
        params![
            accepted.id,
            accepted.item_id,
            accepted.edge_id,
            accepted.blob
        ],
    )?;
    for earlier in older {
        let mut effect = covered_effect(conn, &earlier)?;
        if effect.excluded_attempts.contains(&accepted.idempotency_key) {
            continue;
        }
        if same_tag_subject(&earlier, accepted) {
            if accepted.kind == WriteKind::ReplaceTags {
                effect.whole = true;
            } else {
                let original = tag_targets(&earlier);
                let covered = tag_targets(accepted);
                effect.fields.extend(
                    covered
                        .iter()
                        .filter(|tag| {
                            earlier.kind == WriteKind::ReplaceTags || original.contains(*tag)
                        })
                        .map(|tag| tag_field(tag)),
                );
                if original.is_empty()
                    && earlier.kind != WriteKind::ReplaceTags
                    && earlier.kind == accepted.kind
                    && earlier.body == accepted.body
                {
                    effect.whole = true;
                }
            }
        } else if matches!(earlier.kind, WriteKind::UpdateItem | WriteKind::UpdateEdge)
            && earlier.kind == accepted.kind
            && match earlier.kind {
                WriteKind::UpdateItem => {
                    earlier.item_id.is_some() && earlier.item_id == accepted.item_id
                }
                _ => earlier.edge_id.is_some() && earlier.edge_id == accepted.edge_id,
            }
        {
            let original = edit_fields(conn, &earlier)?;
            let covered = edit_fields(conn, accepted)?;
            effect.fields.extend(
                original
                    .iter()
                    .filter(|field| {
                        covered.contains(*field) || (field.0 && replaces_properties(&accepted.body))
                    })
                    .cloned(),
            );
            if original.is_empty() && earlier.body == accepted.body {
                effect.whole = true;
            }
        } else if supersedes(accepted, &earlier) {
            effect.whole = true;
        }
        if effect.whole || !effect.fields.is_empty() {
            meta_set(
                conn,
                &effect_key(&earlier.id),
                &serde_json::to_string(&effect)?,
            )?;
        }
    }
    Ok(())
}

pub(super) fn uncovered_fields(
    conn: &Connection,
    row: &QueuedWrite,
) -> Result<Option<HashSet<EditField>>, CoreError> {
    let effect = covered_effect(conn, row)?;
    if effect.whole {
        return Ok(Some(HashSet::new()));
    }
    if is_tag_write(row) && row.kind != WriteKind::ReplaceTags {
        let mut fields: HashSet<EditField> =
            tag_targets(row).iter().map(|tag| tag_field(tag)).collect();
        if fields.is_empty() {
            return Ok(None);
        }
        fields.retain(|field| !effect.fields.contains(field));
        return Ok(Some(fields));
    }
    if matches!(row.kind, WriteKind::UpdateItem | WriteKind::UpdateEdge) {
        let mut fields = edit_fields(conn, row)?;
        if fields.is_empty() {
            return Ok(None);
        }
        fields.retain(|field| !effect.fields.contains(field));
        // Beside what a later write took, a property sent as it was read asks for nothing.
        if !effect.fields.is_empty()
            && let Some(read) = read_of(conn, &row.id)?
        {
            let read: Value = serde_json::from_str(&read)?;
            let sent = &row.body["properties"];
            fields.retain(|(property, key)| {
                !property || sent.get(key).is_none() || sent.get(key) != read["properties"].get(key)
            });
        }
        Ok(Some(fields))
    } else {
        Ok(None)
    }
}

/// The property changes a waiting write still asks for: what it sets otherwise than it `read`, and what it clears.
pub fn open_changes(
    conn: &Connection,
    row: &QueuedWrite,
    read: &Map<String, Value>,
) -> Result<(Map<String, Value>, Vec<String>), CoreError> {
    let effect = match row.verdict {
        None => CoveredEffect::default(),
        Some(_) => covered_effect(conn, row)?,
    };
    if effect.whole {
        return Ok((Map::new(), Vec::new()));
    }
    let open = |field: &String| !effect.fields.contains(&(true, field.clone()));
    let mut changes = row
        .body
        .get("properties")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let mut clears: Vec<String> = cleared(&row.body).map(str::to_string).collect();
    if replaces_properties(&row.body) {
        let left_out = |(field, was): &(&String, &Value)| {
            !was.is_null() && !changes.contains_key(field.as_str())
        };
        clears.extend(read.iter().filter(left_out).map(|(field, _)| field.clone()));
    }
    changes.retain(|field, value| read.get(field) != Some(value) && open(field));
    clears.retain(open);
    Ok((changes, clears))
}

/// What a held edit still asks for, as a merge: each property it changes from what it read, and each it clears.
pub struct OpenEdit {
    pub body: Map<String, Value>,
    /// A later write of this device's took some of the edit's fields.
    pub trimmed: bool,
}

impl OpenEdit {
    pub fn is_empty(&self) -> bool {
        !self
            .body
            .keys()
            .any(|key| !matches!(key.as_str(), "version" | "retype"))
    }

    /// Lets go of each property the item already holds as the edit asks for it.
    pub fn let_go_of_held(&mut self, held: &Map<String, Value>) {
        let same = |field: &str, value: &Value| {
            held.get(field)
                .is_some_and(|held| marfa_rules::number::same_value(held, value))
        };
        let (mut properties, mut clears) = self.take();
        let asked = properties.len() + clears.len();
        properties.retain(|field, value| !same(field, value));
        clears.retain(|field| held.contains_key(field));
        self.trimmed |= properties.len() + clears.len() < asked;
        self.put(properties, clears);
    }

    /// Leaves the edit setting only `kept` of its properties, and answers the others it sets.
    pub fn keep_only(&mut self, kept: &std::collections::BTreeSet<String>) -> Map<String, Value> {
        let (properties, clears) = self.take();
        let (kept, rest) = properties
            .into_iter()
            .partition(|(field, _)| kept.contains(field));
        self.put(kept, clears);
        rest
    }

    /// Lays a later edit of the same item over this one.
    pub fn lay(&mut self, mut later: OpenEdit) {
        let (set, cleared) = later.take();
        let (mut properties, mut clears) = self.take();
        later.body.shift_remove("version");
        self.body.extend(later.body);
        clears.retain(|field| !set.contains_key(field));
        properties.extend(set);
        for field in cleared {
            properties.shift_remove(&field);
            if !clears.contains(&field) {
                clears.push(field);
            }
        }
        self.trimmed |= later.trimmed;
        self.put(properties, clears);
    }

    fn take(&mut self) -> (Map<String, Value>, Vec<String>) {
        let clears = match self.body.shift_remove("clear_properties") {
            Some(Value::Array(names)) => names,
            _ => Vec::new(),
        };
        let properties = match self.body.shift_remove("properties") {
            Some(Value::Object(properties)) => properties,
            _ => Map::new(),
        };
        let named = clears.iter().filter_map(Value::as_str).map(str::to_string);
        (properties, named.collect())
    }

    fn put(&mut self, properties: Map<String, Value>, clears: Vec<String>) {
        if !properties.is_empty() {
            self.body
                .insert("properties".into(), Value::Object(properties));
        }
        if !clears.is_empty() {
            self.body.insert("clear_properties".into(), clears.into());
        }
    }
}

pub fn open_edit(conn: &Connection, row: &QueuedWrite) -> Result<OpenEdit, CoreError> {
    let read = match read_of(conn, &row.id)? {
        Some(read) => serde_json::from_str::<Value>(&read)?["properties"]
            .as_object()
            .cloned()
            .unwrap_or_default(),
        None => Map::new(),
    };
    let (properties, clears) = open_changes(conn, row, &read)?;
    let effect = covered_effect(conn, row)?;
    let mut body = row.body.as_object().cloned().unwrap_or_default();
    body.retain(|key, _| {
        !matches!(
            key.as_str(),
            "properties" | "clear_properties" | "properties_mode" | "fingerprint"
        ) && !effect.fields.contains(&(false, key.clone()))
            && !(effect.whole && key != "version")
    });
    if !body.contains_key("type") {
        body.shift_remove("retype");
    }
    let mut open = OpenEdit {
        body,
        trimmed: effect.whole || !effect.fields.is_empty(),
    };
    open.put(properties, clears);
    Ok(open)
}
