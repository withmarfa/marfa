use super::Cached;
use super::covered::{
    EditField, covered_effect, is_tag_write, tag_field, tag_targets, uncovered_fields,
};
use super::forget::forget_row;
use super::marks::{edge_let_go_since, item_held, removal_read, removal_unsent};
use super::queue::{
    current_edge_writes, current_item_writes, edge_write_waits, read_writes, row_writes_wait,
    waiting_writes_for_edge,
};
use super::reads::{Unreadable, edge_by_id_with, edge_ends, items_by_ids_with};
use super::rows::{delete_edge, forget_edge, let_go_of_untaken_edge, upsert_edge, upsert_item};
use super::stamps::{
    beneath_edge, beneath_item, drop_beneath, hold_beneath_edge, owe_read_back, owed_of,
    put_server_edge, put_server_item,
};
use super::under_key::{
    drawn_base, edits_since, made_behind, read_by, replaced_by, save_naming, shown_with,
};
use super::verdicts::{Answered, payload_of, read_of, record_read, record_verdict};
use crate::error::CoreError;
use crate::model::{Edge, Item, ItemState, QueuedWrite, Subject, Tier, Verdict, WriteKind};
use crate::wire::{WireEdge, WireItem};
use marfa_rules::catalog::Indexing;
use marfa_rules::conflict::same;
use rusqlite::{Connection, params};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};

pub fn take_server_item(
    conn: &Connection,
    item: &WireItem,
    tags: Option<&[String]>,
    catalog: &marfa_rules::catalog::Catalog,
) -> Result<bool, CoreError> {
    if !put_server_item(conn, item, tags, catalog)? {
        return Ok(false);
    }
    lay_waiting_writes_over(conn, &item.id, &|laid| catalog.indexing(laid))?;
    Ok(true)
}

pub fn take_server_edge(conn: &Connection, edge: &WireEdge) -> Result<bool, CoreError> {
    take_edge(conn, edge, true)
}

// As `take_server_edge`, for an edge from a read or an answer that events can have overtaken while `Core::late_edges` is held.
pub fn take_late_edge(conn: &Connection, edge: &WireEdge) -> Result<bool, CoreError> {
    take_edge(conn, edge, !edge_let_go_since(conn, edge)?)
}

fn take_edge(conn: &Connection, edge: &WireEdge, news: bool) -> Result<bool, CoreError> {
    let shown = crate::model::projected_edge_id(&edge.from_id, &edge.edge_type, &edge.to_id);
    let moved = shown != edge.id
        && (settle_beside(conn, &shown, edge)?
            | readdress_edge_writes(conn, &shown, &edge.id, Some(edge))?);
    let taken = news && put_server_edge(conn, edge)?;
    if shown != edge.id {
        forget_edge(conn, &shown)?;
    }
    if !taken && moved {
        hold_beneath_edge(conn, &edge.id)?;
    }
    if taken || moved {
        lay_waiting_edge_writes_over(conn, &edge.id)?;
    }
    Ok(taken)
}

// `queue-and-verdicts/replaced-edge-write-follows` and `queue-and-verdicts/removal-beside-edit`
fn settle_beside(conn: &Connection, drawn: &str, served: &WireEdge) -> Result<bool, CoreError> {
    let Some(save) = save_naming(conn, served)? else {
        return Ok(false);
    };
    let ends_in =
        |writes: &[QueuedWrite], kind| writes.last().is_some_and(|write| write.kind == kind);
    let leaves =
        |writes: &[QueuedWrite]| (writes.iter()).any(|write| write.body.get("from_id").is_some());
    let on_drawn = waiting_writes_for_edge(conn, drawn)?;
    let on_served = edits_since(conn, &save.id, &served.id, served)?;
    let removed = ends_in(&on_drawn, WriteKind::DeleteEdge);
    let mut replaced = Vec::new();
    for id in replaced_by(conn, &save, served)? {
        let edits = edits_since(conn, &save.id, &id, served)?;
        replaced.push((id, edits));
    }
    let named = |writes: &[QueuedWrite]| -> Vec<String> {
        (writes
            .iter()
            .filter_map(|write| write.body["properties"].as_object()))
        .flat_map(|properties| properties.keys().cloned())
        .collect()
    };
    let mut follows = false;
    for (id, edits) in &replaced {
        let held = edge_ends(conn, id)?;
        // What stands on the served edge, or was written on another edge that became it, is never replaced unsaid.
        let mut kept: HashSet<String> = (replaced.iter().filter(|(other, _)| other != id))
            .flat_map(|(_, edits)| named(edits))
            .collect();
        if !removed {
            kept.extend(served.properties.keys().cloned());
            kept.extend(named(&on_drawn));
            kept.extend(named(&on_served));
        }
        // Moved to another item, by another writer or by the person, it is not this item's.
        if leaves(edits)
            || (held.as_ref()).is_some_and(|edge| edge.from_id != served.from_id)
            || named(edits).iter().any(|key| kept.contains(key))
        {
            continue;
        }
        if ends_in(edits, WriteKind::UpdateEdge) && (removed || !leaves(&on_drawn)) {
            follows = true;
            // As shown at the save: the refusal of an edit made before it takes that edit off the row.
            let shown = shown_with(conn, &save, &served.edge_type)?;
            let mut shown = (shown.iter().find(|edge| edge["id"] == **id))
                .and_then(|edge| edge["properties"].as_object().cloned())
                .or(held.map(|edge| edge.properties))
                .unwrap_or_default();
            shown.retain(|key, _| !kept.contains(key));
            for edit in edits {
                // Of one of two edges shown that both became this one.
                if edit.kind == WriteKind::DeleteEdge {
                    settle_overtaken(conn, edit, id)?;
                } else {
                    follow(conn, edit, served, std::mem::take(&mut shown), removed)?;
                }
            }
        }
        if !edge_write_waits(conn, id)? {
            forget_edge(conn, id)?;
        }
    }
    let stood = read_by(&save, &served.edge_type).any(|edge| edge["id"] == *served.id);
    let still_shown = follows
        || ends_in(&on_served, WriteKind::UpdateEdge)
        || stood && edge_ends(conn, &served.id)?.is_some();
    if removed && still_shown {
        for write in &on_drawn {
            settle_overtaken(conn, write, drawn)?;
        }
    }
    if ends_in(&on_drawn, WriteKind::UpdateEdge) && ends_in(&on_served, WriteKind::DeleteEdge) {
        for write in &on_served {
            settle_overtaken(conn, write, &served.id)?;
        }
    }
    Ok(follows)
}

fn follow(
    conn: &Connection,
    edit: &QueuedWrite,
    served: &WireEdge,
    mut held: Map<String, Value>,
    placed: bool,
) -> Result<(), CoreError> {
    let mut body = edit.body.clone();
    if let Some(Value::Object(named)) = body.get("properties") {
        held.extend(named.clone());
    }
    body["properties"] = held.into();
    if placed && body.get("to_id").is_none() {
        body["to_id"] = edit.to_id.clone().into();
    }
    conn.execute_cached(
        "UPDATE queue SET edge_id = ?2, payload = ?3 WHERE id = ?1",
        params![edit.id, served.id, body.to_string()],
    )?;
    let (version, print) = drawn_base(conn, &served.id, served)?;
    rebase_onto(conn, &edit.id, version, Some(print))
}

pub fn readdress_edge_writes(
    conn: &Connection,
    from: &str,
    to: &str,
    served: Option<&WireEdge>,
) -> Result<bool, CoreError> {
    let mut waiting = read_writes(
        conn,
        "WHERE edge_id = ?1 AND sent = 0 AND (verdict IS NULL OR verdict IN (?2, ?3))",
        [from, Verdict::Blocked.as_str(), Verdict::Dead.as_str()],
    )?;
    let mut overtaken = 0;
    if let Some(served) = served {
        for (at, row) in waiting.iter().enumerate() {
            if row.kind == WriteKind::DeleteEdge && made_behind(conn, &row.id, served)? {
                overtaken = at + 1;
            }
        }
    }
    for row in waiting.drain(..overtaken) {
        settle_overtaken(conn, &row, from)?;
    }
    for row in &waiting {
        let mut base = row.base_version;
        let mut payload = payload_of(conn, &row.id)?;
        let drawn = served.filter(|_| match row.kind {
            WriteKind::UpdateEdge => base == Some(0),
            WriteKind::DeleteEdge => base.is_none(),
            _ => false,
        });
        let fingerprint = if let Some(served) = drawn {
            let (version, print) = drawn_base(conn, from, served)?;
            base = Some(version);
            if row.kind == WriteKind::UpdateEdge {
                let mut body: Value = serde_json::from_str(&payload)?;
                body["version"] = Value::from(version);
                payload = body.to_string();
            }
            Some(print)
        } else {
            match base {
                Some(version) => super::restored::fingerprint_at(conn, Subject::Edge, to, version)?,
                None => None,
            }
        };
        conn.execute_cached(
            "UPDATE queue SET edge_id = ?2, base_version = ?3, payload = ?4, base_fingerprint = ?5
              WHERE id = ?1",
            params![row.id, to, base, payload, fingerprint],
        )?;
    }
    Ok(!waiting.is_empty())
}

// `queue-and-verdicts/removal-overtaken`
fn settle_overtaken(conn: &Connection, row: &QueuedWrite, shown: &str) -> Result<(), CoreError> {
    record_verdict(
        conn,
        &row.id,
        &Answered {
            verdict: Verdict::Accepted,
            reason: None,
            answer: None,
            conflicted_copy_id: None,
        },
    )?;
    // The server never took the removal, so no event will show it.
    removal_read(conn, Subject::Edge, shown)?;
    super::restored::set_aside(conn, Subject::Edge, shown)
}

// Only a delete of an edge a create drew names a version.
pub(crate) fn move_edge_deletes_behind(
    conn: &Connection,
    edit: &QueuedWrite,
    answered: &WireEdge,
) -> Result<(), CoreError> {
    if edit.kind != WriteKind::UpdateEdge {
        return Ok(());
    }
    for (id, base) in unsent_writes_behind(conn, edit, &answered.id, WriteKind::DeleteEdge)? {
        if base == Some(answered.version - 1) {
            super::queue::set_base(conn, &id, answered.version, Some(&answered.fingerprint()))?;
        }
    }
    Ok(())
}

pub fn refuse_edge_writes(conn: &Connection, id: &str, reason: &str) -> Result<(), CoreError> {
    let waiting = read_writes(
        conn,
        "WHERE edge_id = ?1 AND sent = 0 AND (verdict IS NULL OR verdict IN (?2, ?3))",
        [id, Verdict::Blocked.as_str(), Verdict::Dead.as_str()],
    )?;
    for row in waiting {
        record_verdict(
            conn,
            &row.id,
            &Answered {
                verdict: Verdict::Refused,
                reason: Some(reason),
                answer: None,
                conflicted_copy_id: None,
            },
        )?;
    }
    drop_beneath(conn, Subject::Edge, id)
}

/// Call after anything puts the server's row into the copy. The row is indexed as the type it is laid over as, since a waiting retype moves it.
pub fn lay_waiting_writes_over(
    conn: &Connection,
    item_id: &str,
    indexing: &dyn Fn(&str) -> Indexing,
) -> Result<(), CoreError> {
    let waiting = current_item_writes(conn, item_id)?;
    if waiting.is_empty() {
        return Ok(());
    }
    let mut damaged = Unreadable::Keep(HashMap::new());
    let Some(mut item) = items_by_ids_with(
        conn,
        std::slice::from_ref(&item_id.to_string()),
        &mut damaged,
    )?
    .pop() else {
        return Ok(());
    };
    // A row whose stored properties cannot be read has nothing to lay the writes over: they stay queued, and failing here would fail a hydration or a catch-up for one damaged row.
    if damaged.why(item_id).is_some() {
        return Ok(());
    }
    let mut tags = item.tags.clone();
    let mut own_edit_waits = false;
    for mut row in waiting {
        // `queue-and-verdicts/laid-update-exact`
        if row.kind == WriteKind::UpdateItem
            && row.base_version != Some(item.version)
            && !own_edit_waits
            && super::refused_when_moved(conn, &row.id)?
        {
            continue;
        }
        own_edit_waits |= row.verdict.is_none()
            && matches!(row.kind, WriteKind::UpdateItem | WriteKind::CreateItem);
        let mut read = read_of(conn, &row.id)?
            .map(|read| serde_json::from_str::<Value>(&read))
            .transpose()?;
        let covers = matches!(row.verdict, Some(Verdict::Blocked | Verdict::Dead));
        if covers
            && row.kind == WriteKind::UpdateItem
            && let Some(fields) = uncovered_fields(conn, &row)?
        {
            retain_edit_fields(&mut row.body, &fields);
            if let Some(read) = &mut read {
                retain_edit_fields(read, &fields);
            }
        }
        if covers && is_tag_write(&row) {
            let effect = covered_effect(conn, &row)?;
            let mut desired = tag_targets(&row);
            desired.retain(|tag| !effect.fields.contains(&tag_field(tag)));
            if row.kind == WriteKind::ReplaceTags {
                desired.extend(
                    tags.iter()
                        .filter(|tag| effect.fields.contains(&tag_field(tag)))
                        .cloned(),
                );
            }
            if matches!(row.kind, WriteKind::AddTag | WriteKind::ReplaceTags) {
                row.body["tags"] = serde_json::to_value(desired)?;
            }
        }
        lay_write(conn, &mut item, &mut tags, &row, read.as_ref())?;
    }
    upsert_item(conn, &item.as_wire(), Some(&tags), &indexing(&item.r#type))
}

pub(super) fn retain_edit_fields(body: &mut Value, fields: &HashSet<EditField>) {
    if let Some(body) = body.as_object_mut() {
        body.retain(|key, _| {
            matches!(
                key.as_str(),
                "version" | "properties_mode" | "retype" | "properties" | "clear_properties"
            ) || fields.contains(&(false, key.clone()))
        });
        if let Some(properties) = body.get_mut("properties").and_then(Value::as_object_mut) {
            properties.retain(|key, _| fields.contains(&(true, key.clone())));
        }
        retain_cleared(body, |key| fields.contains(&(true, key.to_string())));
    }
}

pub fn cleared(body: &Value) -> impl Iterator<Item = &str> {
    body.get("clear_properties")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
}

/// An empty cleared list reads as no change to the server, so the field is dropped once it names none.
fn retain_cleared(body: &mut Map<String, Value>, keep: impl Fn(&str) -> bool) {
    if let Some(Value::Array(names)) = body.get_mut("clear_properties") {
        names.retain(|name| name.as_str().is_some_and(&keep));
        if names.is_empty() {
            body.shift_remove("clear_properties");
        }
    }
}

pub(crate) fn drop_properties(body: &mut Value, names: &[&str]) {
    let Some(body) = body.as_object_mut() else {
        return;
    };
    retain_cleared(body, |key| !names.contains(&key));
    if let Some(Value::Object(properties)) = body.get_mut("properties") {
        properties.retain(|key, _| !names.contains(&key.as_str()));
    }
}

pub(crate) fn lay_item_edit(
    conn: &Connection,
    item: &mut Item,
    payload: &Value,
    base_version: Option<i64>,
    read: Option<&Value>,
) -> Result<(), CoreError> {
    let read = read
        .and_then(|read| read.get("properties"))
        .and_then(Value::as_object);
    // A body that asks for a conflicted copy names the whole item, of which the edit changed what it read.
    let copy = payload.get("conflicted_copy_of").is_some();
    let whole = copy || replaces_properties(payload);
    // `queue-and-verdicts/laid-update-unchanged`
    let over_its_base = base_version == Some(item.version);
    let sent_back = |key: &str, sent: &Value| {
        !whole
            && !over_its_base
            && read
                .and_then(|read| read.get(key))
                .is_some_and(|was| same(was, sent))
    };
    if let Some(Value::Object(properties)) = payload.get("properties") {
        let mut properties = properties.clone();
        if let Some(read) = read.filter(|_| copy) {
            properties.retain(|key, _| read.contains_key(key));
        }
        properties.retain(|key, sent| !sent_back(key, sent));
        let properties = &properties;
        if let Some(read) = read.filter(|_| whole) {
            lay_changes(&mut item.properties, properties, read);
            if over_its_base {
                item.properties = in_sent_order(&item.properties, properties);
            }
        } else {
            let projected = if properties.values().any(Value::is_null) {
                crate::catalog::load(conn)?.projected_properties(
                    payload
                        .get("type")
                        .and_then(Value::as_str)
                        .unwrap_or(&item.r#type),
                    properties,
                    replaces_properties(payload),
                )
            } else {
                properties.clone()
            };
            item.properties.extend(projected);
        }
    }
    for name in cleared(payload) {
        if !sent_back(name, &Value::Null) {
            item.properties.shift_remove(name);
        }
    }
    if let Some(Value::String(key)) = payload.get("source_id") {
        item.source_id = Some(key.clone());
    }
    if payload.get("retype") == Some(&Value::Bool(true))
        && let Some(Value::String(r#type)) = payload.get("type")
    {
        item.r#type = r#type.clone();
    }
    if let Some(tier) = payload.get("tier").and_then(Value::as_str) {
        item.tier = Tier::parse_wire(Some(tier))?;
    }
    if let Some(occurred_at) = payload.get("occurred_at").and_then(Value::as_str) {
        item.occurred_at = marfa_rules::time::projected(occurred_at);
    }
    Ok(())
}

pub(super) fn lay_write(
    conn: &Connection,
    item: &mut Item,
    tags: &mut Vec<String>,
    row: &QueuedWrite,
    read: Option<&Value>,
) -> Result<(), CoreError> {
    let payload = &row.body;
    let named_tags = || -> Vec<String> {
        payload
            .get("tags")
            .and_then(Value::as_array)
            .map(|tags| {
                tags.iter()
                    .filter_map(|tag| tag.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default()
    };
    match row.kind {
        WriteKind::CreateItem => {
            let draft = crate::model::Draft::from_payload(&serde_json::to_string(payload)?)?;
            item.properties.extend(draft.properties);
            item.r#type = draft.r#type;
            if let Some(tier) = draft.tier {
                item.tier = Some(tier);
            }
            if let Some(source) = draft.source {
                item.source = source;
            }
            if let Some(source_id) = draft.source_id {
                item.source_id = Some(source_id);
            }
            if let Some(occurred_at) = draft.occurred_at {
                item.occurred_at = marfa_rules::time::projected(&occurred_at);
            }
            if let Some(state) = draft.state {
                item.move_to(state, &row.queued_at);
            }
            if draft.capture_latitude.is_some() {
                item.capture_latitude = draft.capture_latitude;
            }
            if draft.capture_longitude.is_some() {
                item.capture_longitude = draft.capture_longitude;
            }
        }
        WriteKind::UpdateItem => lay_item_edit(conn, item, payload, row.base_version, read)?,
        // `queue-and-verdicts/laid-transition-from`
        WriteKind::TransitionItem => {
            let from = payload.get("from").and_then(Value::as_str);
            if let Some(state) = payload.get("state").and_then(Value::as_str)
                && from.is_none_or(|from| from == item.state.as_str())
            {
                item.move_to(state.parse()?, &row.queued_at);
            }
        }
        WriteKind::DeleteItem | WriteKind::TrashNamedItem => {
            item.move_to(ItemState::Trashed, &row.queued_at)
        }
        WriteKind::RestoreItem => item.move_to(ItemState::Active, &row.queued_at),
        WriteKind::AddTag => {
            for tag in named_tags() {
                if !tags.contains(&tag) {
                    tags.push(tag);
                }
            }
        }
        WriteKind::RemoveTag => tags.retain(|tag| Some(tag) != row.tag.as_ref()),
        WriteKind::ReplaceTags => *tags = named_tags(),
        WriteKind::CreateEdge
        | WriteKind::UpdateEdge
        | WriteKind::DeleteEdge
        | WriteKind::WriteExtension
        | WriteKind::DeleteExtension
        | WriteKind::UploadBlob
        | WriteKind::WriteRows
        | WriteKind::UndoRows => {}
    }
    Ok(())
}

// Takes `moved` off the item it was laid over.
pub(crate) fn lay_moved(
    conn: &Connection,
    moved: &QueuedWrite,
    copy: &str,
) -> Result<(), CoreError> {
    put_back(conn, moved)?;
    if item_held(conn, copy)? {
        super::stamps::hold_beneath_item(conn, copy)?;
        let catalog = crate::catalog::load(conn)?;
        lay_waiting_writes_over(conn, copy, &|laid| catalog.indexing(laid))?;
    }
    Ok(())
}

pub fn record_refusal(
    conn: &Connection,
    row: &QueuedWrite,
    reason: &str,
    answer: Option<&str>,
    owe: bool,
) -> Result<(), CoreError> {
    let owed = if owe { owed_of(conn, row)? } else { None };
    record_verdict(
        conn,
        &row.id,
        &Answered {
            verdict: Verdict::Refused,
            reason: Some(reason),
            answer,
            conflicted_copy_id: None,
        },
    )?;
    put_back(conn, row)?;
    if let Some(owed) = owed {
        owe_read_back(conn, &owed)?;
    }
    Ok(())
}

pub fn put_back(conn: &Connection, row: &QueuedWrite) -> Result<(), CoreError> {
    match row.kind.subject() {
        Some(Subject::Item) => {
            let Some(id) = row.item_id.as_deref() else {
                return Ok(());
            };
            if row.kind == WriteKind::CreateItem {
                return forget_row(conn, id);
            }
            let catalog = crate::catalog::load(conn)?;
            if let Some(held) = beneath_item(conn, id)?
                && item_held(conn, id)?
            {
                upsert_item(
                    conn,
                    &held.as_wire(),
                    Some(&held.tags),
                    &catalog.indexing(&held.r#type),
                )?;
            }
            lay_waiting_writes_over(conn, id, &|laid| catalog.indexing(laid))?;
            if !row_writes_wait(conn, id)? {
                drop_beneath(conn, Subject::Item, id)?;
            }
        }
        Some(Subject::Edge) => {
            let Some(id) = row.edge_id.as_deref() else {
                return Ok(());
            };
            if row.kind == WriteKind::CreateEdge {
                delete_edge(conn, id)?;
                drop_beneath(conn, Subject::Edge, id)?;
            } else {
                if let Some(held) = beneath_edge(conn, id)? {
                    upsert_edge(conn, &held.as_wire())?;
                }
                lay_waiting_edge_writes_over(conn, id)?;
                if !edge_write_waits(conn, id)? {
                    drop_beneath(conn, Subject::Edge, id)?;
                    removal_unsent(conn, Subject::Edge, id)?;
                }
                let_go_of_untaken_edge(conn, id)?;
            }
        }
        None => {}
    }
    Ok(())
}

/// `whole` names the edge types the copy takes whichever items it holds.
pub(crate) fn lay_edge_create(
    conn: &Connection,
    row: &QueuedWrite,
    whole: &[String],
) -> Result<(), CoreError> {
    let (id, draft) = crate::model::EdgeDraft::from_payload(&payload_of(conn, &row.id)?)?;
    if edge_ends(conn, &id)?.is_none()
        && super::takes_edge(conn, &draft.from_id, &draft.edge_type, whole)?
    {
        let mut wire = draft.wire(&id);
        wire.created_at.clone_from(&row.queued_at);
        wire.updated_at.clone_from(&row.queued_at);
        upsert_edge(conn, &wire)?;
    }
    Ok(())
}

pub fn lay_waiting_edge_writes_over(conn: &Connection, edge_id: &str) -> Result<(), CoreError> {
    let waiting = current_edge_writes(conn, edge_id)?;
    let mut damaged = Unreadable::Keep(HashMap::new());
    let Some(mut edge) = edge_by_id_with(conn, edge_id, &mut damaged)? else {
        return Ok(());
    };
    if damaged.why(edge_id).is_some() {
        return Ok(());
    }
    for mut row in waiting {
        if matches!(row.verdict, Some(Verdict::Blocked | Verdict::Dead))
            && row.kind == WriteKind::UpdateEdge
            && let Some(fields) = uncovered_fields(conn, &row)?
        {
            retain_edit_fields(&mut row.body, &fields);
        }
        match row.kind {
            WriteKind::CreateEdge => {
                let (_, draft) =
                    crate::model::EdgeDraft::from_payload(&payload_of(conn, &row.id)?)?;
                edge.from_id = draft.from_id;
                edge.to_id = draft.to_id;
                edge.edge_type = draft.edge_type;
                edge.properties.extend(draft.properties);
            }
            WriteKind::UpdateEdge => lay_edge_edit(&mut edge, &row.body),
            WriteKind::DeleteEdge => {
                delete_edge(conn, edge_id)?;
                return Ok(());
            }
            _ => {}
        }
    }
    upsert_edge(conn, &edge.as_wire())
}

pub(crate) fn lay_edge_edit(edge: &mut Edge, body: &Value) {
    if let Some(Value::Object(properties)) = body.get("properties") {
        edge.properties.extend(properties.clone());
    }
    for (end, key) in [(&mut edge.from_id, "from_id"), (&mut edge.to_id, "to_id")] {
        if let Some(moved) = body.get(key).and_then(Value::as_str) {
            *end = moved.to_string();
        }
    }
}

/// Drops every property the edit carries unchanged from what it read: sent on
/// another version it would overwrite whatever another device wrote since.
pub fn move_edit(
    conn: &Connection,
    id: &str,
    version: i64,
    onto: Option<&Map<String, Value>>,
) -> Result<(), CoreError> {
    move_edit_printed(conn, id, version, onto, None)
}

/// `move_edit` onto a version whose fingerprint the caller holds, such as the one an answer gave.
pub fn move_edit_printed(
    conn: &Connection,
    id: &str,
    version: i64,
    onto: Option<&Map<String, Value>>,
    print: Option<&str>,
) -> Result<(), CoreError> {
    let Some(print) = moved_print(conn, id, version, print)? else {
        return Ok(());
    };
    if let Some(read) = read_of(conn, id)? {
        let read: Value = serde_json::from_str(&read)?;
        let mut body: Value = serde_json::from_str(&payload_of(conn, id)?)?;
        let whole = replaces_properties(&body);
        // A property it read no value for may have been written since by
        // another device, and on the new version the server would clear that.
        if let (Some(Value::Object(read)), Some(body)) =
            (read.get("properties"), body.as_object_mut())
        {
            retain_cleared(body, |key| read.get(key).is_some_and(|was| !was.is_null()));
        }
        if let (Some(Value::Object(read)), Some(Value::Object(properties))) =
            (read.get("properties").cloned(), body.get_mut("properties"))
        {
            if !whole {
                properties.retain(|key, value| read.get(key) != Some(value));
            } else if let Some(onto) = onto {
                let mut moved = onto.clone();
                lay_changes(&mut moved, properties, &read);
                *properties = in_sent_order(&moved, properties);
                // Recorded against the answer, so a later move reads its changes from there.
                record_read(conn, id, &serde_json::json!({ "properties": onto }))?;
            }
        }
        conn.execute_cached(
            "UPDATE queue SET payload = ?2 WHERE id = ?1",
            params![id, body.to_string()],
        )?;
    }
    rebase_onto(conn, id, version, print)
}

fn lay_changes(row: &mut Map<String, Value>, sent: &Map<String, Value>, read: &Map<String, Value>) {
    for (key, was) in read {
        match sent.get(key) {
            Some(Value::Null) => {
                row.shift_remove(key);
            }
            Some(value) if value != was => {
                row.insert(key.clone(), value.clone());
            }
            Some(_) => {}
            None => {
                row.shift_remove(key);
            }
        }
    }
    for (key, value) in sent {
        if !read.contains_key(key) && !value.is_null() {
            row.insert(key.clone(), value.clone());
        }
    }
}

/// The order the server answers a whole edit made at the row's version in (`items/property-order-replace`).
fn in_sent_order(row: &Map<String, Value>, sent: &Map<String, Value>) -> Map<String, Value> {
    let mut ordered: Map<String, Value> = sent
        .keys()
        .filter_map(|key| row.get(key).map(|value| (key.clone(), value.clone())))
        .collect();
    for (key, value) in row {
        if !ordered.contains_key(key) {
            ordered.insert(key.clone(), value.clone());
        }
    }
    ordered
}

pub fn replaces_properties(body: &Value) -> bool {
    body.get("properties_mode").and_then(Value::as_str) == Some("replace")
}

/// The payload and the column both move, so the queue reports what was sent. `print` is the fingerprint of `version` where the caller holds it.
pub fn rebase(
    conn: &Connection,
    id: &str,
    version: i64,
    print: Option<&str>,
) -> Result<(), CoreError> {
    match moved_print(conn, id, version, print)? {
        Some(print) => rebase_onto(conn, id, version, print),
        None => Ok(()),
    }
}

/// The fingerprint a write moved onto `version` names: `Some(None)` moves it naming none, and `None` leaves a folder's write on the base it recorded, which a version-only send would no longer guard. A move back is always made, since the write then names what it read.
fn moved_print(
    conn: &Connection,
    id: &str,
    version: i64,
    print: Option<&str>,
) -> Result<Option<Option<String>>, CoreError> {
    if let Some(print) = print {
        return Ok(Some(Some(print.to_string())));
    }
    let Some(row) = super::queue::queued_write(conn, id)? else {
        return Ok(Some(None));
    };
    let found = base_fingerprint_of(conn, &row, version)?;
    if found.is_none()
        && row.base_version.is_some_and(|base| version > base)
        && super::queue::base_fingerprint(conn, id)?.is_some()
        && super::meta_get(conn, crate::folder::settings_file::META_FOLDER)?.is_some()
    {
        return Ok(None);
    }
    Ok(Some(found))
}

pub(super) fn rebase_onto(
    conn: &Connection,
    id: &str,
    version: i64,
    fingerprint: Option<String>,
) -> Result<(), CoreError> {
    let mut payload: Value = serde_json::from_str(&payload_of(conn, id)?)?;
    if let Some(body) = payload.as_object_mut() {
        body.insert("version".into(), Value::from(version));
        body.remove("fingerprint");
    }
    conn.execute_cached(
        "UPDATE queue SET payload = ?2, base_version = ?3, base_fingerprint = ?4 WHERE id = ?1",
        params![id, payload.to_string(), version, fingerprint],
    )?;
    Ok(())
}

fn base_fingerprint_of(
    conn: &Connection,
    row: &QueuedWrite,
    version: i64,
) -> Result<Option<String>, CoreError> {
    match row.kind.subject() {
        Some(Subject::Item) => match row.item_id.as_deref() {
            Some(item) => super::restored::fingerprint_at(conn, Subject::Item, item, version),
            None => Ok(None),
        },
        Some(Subject::Edge) => match row.edge_id.as_deref() {
            Some(edge) => super::restored::fingerprint_at(conn, Subject::Edge, edge, version),
            None => Ok(None),
        },
        None => Ok(None),
    }
}

pub fn readdress_item_edit(conn: &Connection, id: &str, to: &str) -> Result<(), CoreError> {
    conn.execute_cached(
        "UPDATE queue SET item_id = ?2 WHERE id = ?1 AND sent = 0",
        params![id, to],
    )?;
    // No editor read `to` at a version the edit names.
    let held = super::stamps::held_version(conn, to)?.unwrap_or(1);
    super::write_state::record_read_at(conn, id, 0, held)
}

pub(crate) fn follow_to_copy(conn: &Connection, id: &str, copy: &str) -> Result<(), CoreError> {
    let ahead = super::queue::last_write_to(conn, Subject::Item, copy)?;
    readdress_item_edit(conn, id, copy)?;
    conn.execute_cached(
        "UPDATE queue SET follows = ?2 WHERE id = ?1",
        params![id, ahead],
    )?;
    Ok(())
}

/// Only edits never sent: a sent body is fixed by the key it went under, and
/// a changed one is refused as that key reused. Nor one whose body asks for a conflicted copy, which names no base, or one laid on the server's item, which keeps the base its release proves.
pub fn edits_behind(
    conn: &Connection,
    answered: &QueuedWrite,
    subject: &str,
) -> Result<Vec<(String, Option<i64>)>, CoreError> {
    let Some(kind) = answered.kind.edit() else {
        return Ok(Vec::new());
    };
    unsent_writes_behind(conn, answered, subject, kind)
}

pub fn unsent_writes_behind(
    conn: &Connection,
    answered: &QueuedWrite,
    subject: &str,
    kind: WriteKind,
) -> Result<Vec<(String, Option<i64>)>, CoreError> {
    let Some(subject_kind) = kind.subject() else {
        return Ok(Vec::new());
    };
    let column = subject_kind.column();
    let mut statement = conn.prepare(&format!(
        "SELECT id, base_version FROM queue
          WHERE kind = ?1 AND {column} = ?2 AND sent = 0
            AND (verdict IS NULL OR verdict = ?3)
            AND seq > (SELECT seq FROM queue WHERE id = ?4)
            AND id NOT IN (SELECT write_id FROM recoveries WHERE phase IN ('copy', 'merge'))
          ORDER BY seq"
    ))?;
    let behind = statement
        .query_map(
            params![
                kind.as_str(),
                subject,
                Verdict::Blocked.as_str(),
                answered.id
            ],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?
        .collect::<Result<_, _>>()?;
    Ok(behind)
}
