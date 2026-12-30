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

/// What an edit names, whatever it read.
pub(super) fn fields_named(kind: WriteKind, body: &Value) -> HashSet<EditField> {
    let mut fields = HashSet::new();
    if let Some(named) = body.as_object() {
        for (key, value) in named {
            if matches!(key.as_str(), "version" | "properties_mode" | "retype") {
                continue;
            }
            if key == "clear_properties" {
                fields.extend(cleared(body).map(|key| (true, key.to_string())));
            } else if key == "properties"
                && let Some(properties) = value.as_object()
            {
                fields.extend(
                    properties
                        .iter()
                        .filter(|(_, value)| {
                            kind == WriteKind::UpdateEdge
                                || !value.is_null()
                                || replaces_properties(body)
                        })
                        .map(|(key, _)| (true, key.clone())),
                );
            } else {
                fields.insert((false, key.clone()));
            }
        }
    }
    fields
}

pub(super) fn edit_fields(
    conn: &Connection,
    row: &QueuedWrite,
) -> Result<HashSet<EditField>, CoreError> {
    let mut fields = fields_named(row.kind, &row.body);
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

fn set_aside_before(
    conn: &Connection,
    later: &QueuedWrite,
) -> Result<Vec<(QueuedWrite, CoveredEffect)>, CoreError> {
    let older = read_writes(
        conn,
        "WHERE verdict IN ('blocked', 'dead') AND seq < (SELECT seq FROM queue WHERE id = ?1)
          AND (item_id = ?2 OR edge_id = ?3 OR blob = ?4)",
        params![later.id, later.item_id, later.edge_id, later.blob],
    )?;
    let mut before = Vec::new();
    for earlier in older {
        let effect = covered_effect(conn, &earlier)?;
        if !effect.excluded_attempts.contains(&later.idempotency_key) {
            before.push((earlier, effect));
        }
    }
    Ok(before)
}

fn record_effect(conn: &Connection, id: &str, effect: &CoveredEffect) -> Result<(), CoreError> {
    meta_set(conn, &effect_key(id), &serde_json::to_string(effect)?)
}

// `queue-and-verdicts/undone-bin-covered`
pub(super) fn cover_undone_bins(conn: &Connection, refused: &QueuedWrite) -> Result<(), CoreError> {
    if !refused.leaves_bin() {
        return Ok(());
    }
    for (earlier, mut effect) in set_aside_before(conn, refused)? {
        if earlier.trashes() {
            effect.whole = true;
            record_effect(conn, &earlier.id, &effect)?;
        }
    }
    Ok(())
}

pub(super) fn learn_covered_effects(
    conn: &Connection,
    accepted: &QueuedWrite,
) -> Result<(), CoreError> {
    for (earlier, mut effect) in set_aside_before(conn, accepted)? {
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
            let whole = replaces_properties(&accepted.body);
            // A whole edit made over text that waits to become a conflicted copy carries the server's value where its person changed nothing.
            let read: Option<Value> = if super::restored::waits_as_copy(conn, &earlier.id)? {
                read_of(conn, &accepted.id)?
                    .map(|read| serde_json::from_str(&read))
                    .transpose()?
            } else {
                None
            };
            let changed = |(property, name): &EditField| {
                !property
                    || read.as_ref().is_none_or(|read| {
                        accepted.body["properties"].get(name) != read["properties"].get(name)
                    })
            };
            effect.fields.extend(
                original
                    .iter()
                    .filter(|field| covered.contains(*field) || (field.0 && whole))
                    .filter(|field| changed(field))
                    .cloned(),
            );
            if original.is_empty() && earlier.body == accepted.body {
                effect.whole = true;
            }
        } else if supersedes(accepted, &earlier) {
            effect.whole = true;
        }
        if effect.whole || !effect.fields.is_empty() {
            record_effect(conn, &earlier.id, &effect)?;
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

// The property changes a waiting write still asks for: what it sets otherwise than it `read`, and what it clears.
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

/// The body of an unsent whole edit as a merge of what it changes from what it read.
pub fn as_merge(conn: &Connection, row: &QueuedWrite) -> Result<Value, CoreError> {
    let read: Value = match read_of(conn, &row.id)? {
        Some(read) => serde_json::from_str(&read)?,
        None => Value::Null,
    };
    let empty = Map::new();
    let read = read["properties"].as_object().unwrap_or(&empty);
    let (changes, clears) = open_changes(conn, row, read)?;
    let mut body = row.body.clone();
    if let Some(body) = body.as_object_mut() {
        body.shift_remove("properties_mode");
        body.insert("properties".into(), Value::Object(changes));
        if !clears.is_empty() {
            body.insert("clear_properties".into(), clears.into());
        }
    }
    Ok(body)
}
