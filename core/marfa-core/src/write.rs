use std::sync::MutexGuard;

use rusqlite::Connection;
use serde_json::Value;

use crate::catalog::CatalogExt;
use crate::edge_writes::refuse_self_loop;
#[cfg(debug_assertions)]
use crate::fault;
use crate::{
    Completeness, Core, CoreError, Draft, Edit, FOLDER_TYPE, Item, ItemState, QueuedWrite, Result,
    Seen, TagsWrite, Tier, WriteKind, body, catch_up, edge_rules, store,
};
use marfa_rules::lifecycle::{self, Write as BinWrite};

pub(crate) fn refuse_invalid_names(
    tags: &[String],
    properties: &serde_json::Map<String, Value>,
) -> Result<()> {
    marfa_rules::validation::tags(tags)?;
    marfa_rules::validation::property_names(properties)?;
    Ok(marfa_rules::integers::refuse_in_value(properties)?)
}

// `items/write-in-bin`
fn in_bin(id: &str) -> CoreError {
    CoreError::NotFound {
        server: None,
        code: "item_not_found".into(),
        message: format!("{id} is in the bin in this working copy; restore it to change it"),
    }
}

// Each `_in` below queues in the caller's transaction, whose lock on the store it holds.
pub(crate) fn update_in(
    tx: &Connection,
    id: &str,
    edit: &Edit,
    based: Based,
    body: Body,
) -> Result<QueuedWrite> {
    let completeness = store::refuse_unless_writable(tx)?;
    let catalog = crate::catalog::load(tx)?;
    store::refuse_removing(tx, id)?;
    let before = store::item_by_id(tx, id)?;
    if !store::item_held(tx, id)? {
        store::refuse_unless_held(completeness)?;
    }
    #[cfg(debug_assertions)]
    fault::gate("gate-local-update");
    let queued = queue_update(tx, &catalog, id, edit, &[], based)?;
    if body == Body::Read
        && let Some(before) = before
        && let Some(after) = store::item_by_id(tx, id)?
    {
        let old = body::rule::body_of(&catalog, &before).to_string();
        if let Some(copy) = queued.item_id.as_deref().filter(|item| *item != id) {
            body::rule::derive_from_copy(tx, copy, &before.r#type, &queued.id)?;
        } else if completeness != Completeness::Complete
            || edit.base_version.is_some_and(|base| base < before.version)
        {
            body::rule::derive_on_answer(tx, id, &old, &queued.id)?;
        } else {
            body::rule::derive(tx, &catalog, &old, &after, &queued.id)?;
        }
    }
    Ok(queued)
}

pub(crate) fn transition_in(
    tx: &Connection,
    id: &str,
    kind: WriteKind,
    state: ItemState,
    from: Option<ItemState>,
    payload: &str,
) -> Result<QueuedWrite> {
    let completeness = store::refuse_unless_writable(tx)?;
    store::refuse_removing(tx, id)?;
    let Some(held) = store::items_by_ids(tx, &[id.to_string()])?.pop() else {
        store::refuse_unless_held(completeness)?;
        return Err(CoreError::NotFound {
            server: None,
            code: "item_not_found".into(),
            message: format!("{id} is not a row this copy holds"),
        });
    };
    queue_transition(tx, &held, kind, state, from, payload)
}

pub(crate) fn add_tag_in(tx: &Connection, id: &str, tag: &str) -> Result<QueuedWrite> {
    let payload = serde_json::to_string(&serde_json::json!({ "tags": [tag] }))?;
    let tags = [tag.to_string()];
    tag_write(tx, id, WriteKind::AddTag, Some(tag), &tags, |tx| {
        store::add_tags(tx, id, &tags)?;
        Ok(payload)
    })
}

pub(crate) fn remove_tag_in(tx: &Connection, id: &str, tag: &str) -> Result<QueuedWrite> {
    tag_write(tx, id, WriteKind::RemoveTag, Some(tag), &[], |tx| {
        store::remove_tag(tx, id, tag)?;
        Ok("{}".to_string())
    })
}

fn tag_write(
    tx: &Connection,
    id: &str,
    kind: WriteKind,
    tag: Option<&str>,
    admitted: &[String],
    apply: impl FnOnce(&Connection) -> Result<String>,
) -> Result<QueuedWrite> {
    marfa_rules::validation::tags(admitted)?;
    let completeness = store::refuse_unless_writable(tx)?;
    store::refuse_removing(tx, id)?;
    refuse_unheld_or_binned(tx, completeness, id)?;
    let depends_on = store::untaken_creates_for_item(tx, id)?;
    store::hold_beneath_item(tx, id)?;
    let before = store::tag_count(tx, id)?;
    let payload = apply(tx)?;
    marfa_rules::validation::tag_count(before, store::tag_count(tx, id)?)?;
    store::reindex_item(tx, id)?;
    store::enqueue(
        tx,
        &store::NewWrite {
            kind,
            item_id: Some(id),
            to_id: None,
            edge_id: None,
            namespace: None,
            tag,
            blob: None,
            base_version: None,
            payload: &payload,
            depends_on: &depends_on,
        },
    )
}

fn refuse_unheld_or_binned(conn: &Connection, completeness: Completeness, id: &str) -> Result<()> {
    let Some(state) = store::held_state(conn, id)? else {
        store::refuse_unless_held(completeness)?;
        return Err(CoreError::NotFound {
            server: None,
            code: "item_not_found".into(),
            message: format!("{id} is not a row this copy holds"),
        });
    };
    if lifecycle::bin_refuses(&state, BinWrite::Item) {
        return Err(in_bin(id));
    }
    Ok(())
}

/// The server refuses a `system.*` write through the item operations to every key (`items/system-types`).
pub(crate) fn refuse_system_type(r#type: &str) -> Result<()> {
    if !store::is_system(r#type) {
        return Ok(());
    }
    let door = if r#type == FOLDER_TYPE {
        ": a folder is written through the folder operations, `device folders create`, `change` and `revoke` on the command line"
    } else {
        ""
    };
    Err(CoreError::Forbidden {
        server: None,
        code: "type_not_permitted".into(),
        message: format!(
            "{type} is written only through its own operation, never as an item{door}"
        ),
    })
}

pub(crate) fn check_create(catalog: &marfa_rules::catalog::Catalog, draft: &Draft) -> Result<()> {
    refuse_unmakeable_create(catalog, draft)?;
    if draft.source_id.is_none() {
        catalog.validate_properties(&draft.r#type, &draft.properties, true)?;
    }
    if catalog.request_limit().is_some() {
        let id = draft.id.as_deref().unwrap_or(MINTED_ID_SHAPE);
        catalog.refuse_over_request_limit(&draft.payload(id)?)?;
    }
    Ok(())
}

const MINTED_ID_SHAPE: &str = "00000000-0000-7000-8000-000000000000";

fn refuse_unmakeable_create(catalog: &marfa_rules::catalog::Catalog, draft: &Draft) -> Result<()> {
    refuse_invalid_names(&draft.tags, &draft.properties)?;
    if draft.base_version.is_some_and(|base| base < 0) {
        return Err(CoreError::Invalid(
            "a create names a version only the copy shows, over text that waits to become a conflicted copy; update the item instead".into(),
        ));
    }
    if let Some(id) = &draft.id {
        marfa_rules::validation::id("id", id)?;
    }
    refuse_system_type(&draft.r#type)?;
    if !catalog.known(&draft.r#type) {
        return Err(CoreError::UnknownType {
            server: None,
            message: format!("{} is not a type this copy holds", draft.r#type),
        });
    }
    // The states a type's lifecycle reaches from `active` (`items/initial-state-refused`).
    if draft.state == Some(ItemState::Revoked) {
        return Err(CoreError::Validation {
            server: None,
            code: "validation_error".into(),
            message: format!(
                "{} cannot start in the revoked state; use active, archived or trashed",
                draft.r#type
            ),
            details: None,
        });
    }
    for (name, value) in [
        ("capture_latitude", draft.capture_latitude),
        ("capture_longitude", draft.capture_longitude),
    ] {
        if value.is_some_and(|value| !value.is_finite()) {
            return Err(CoreError::Validation {
                server: None,
                code: "validation_error".into(),
                message: format!("{name} must be a number"),
                details: None,
            });
        }
    }
    for (edge_type, targets) in &draft.edges {
        if edge_type.is_empty() {
            return Err(CoreError::NotFound {
                server: None,
                code: "edge_type_not_found".into(),
                message: "edges names an edge type with an empty id, which no edge type has".into(),
            });
        }
        for target in targets {
            marfa_rules::validation::id("edges", target)?;
            if draft.id.as_deref() == Some(target.as_str()) {
                refuse_self_loop(edge_type, target, target)?;
            }
        }
    }
    Ok(())
}

/// Rewrites a queued create's body as `POST /items` asks for a conflicted copy: `versions/copy-asked-fields`.
pub(crate) fn as_copy(
    tx: &Connection,
    queued: &QueuedWrite,
    original: &str,
    tags: &[String],
) -> Result<()> {
    let sent: Value = serde_json::from_str(&store::payload_of(tx, &queued.id)?)?;
    let mut body = serde_json::Map::new();
    body.insert("conflicted_copy_of".into(), original.into());
    if !tags.is_empty() {
        body.insert("tags".into(), serde_json::to_value(tags)?);
    }
    for field in ["id", "type", "tier", "occurred_at", "properties"] {
        if let Some(value) = sent.get(field).filter(|value| !value.is_null()) {
            body.insert(field.into(), value.clone());
        }
    }
    store::set_unsent_payload(tx, &queued.id, &Value::Object(body).to_string())
}

pub(crate) fn queue_transition(
    tx: &Connection,
    held: &Item,
    kind: WriteKind,
    state: ItemState,
    from: Option<ItemState>,
    payload: &str,
) -> Result<QueuedWrite> {
    let id = held.id.as_str();
    if kind.deletes_item() && lifecycle::bin_refuses(held.state.as_str(), BinWrite::Item) {
        return Err(in_bin(id));
    }
    refuse_system_type(&held.r#type)?;
    if let Some(from) = from.filter(|from| *from != held.state) {
        return Err(CoreError::Validation {
            server: None,
            code: "state_conflict".into(),
            message: format!("{id} is {}, not {}", held.state.as_str(), from.as_str()),
            details: Some(Box::new(serde_json::json!({
                "expected": from.as_str(),
                "actual": held.state.as_str(),
            }))),
        });
    }
    if kind == WriteKind::TransitionItem && !lifecycle::moves(held.state.as_str(), state.as_str()) {
        return Err(CoreError::Validation {
            server: None,
            code: "invalid_transition".into(),
            message: format!(
                "{id} cannot move from {} to {}",
                held.state.as_str(),
                state.as_str()
            ),
            details: None,
        });
    }
    let deleting = kind.deletes_item();
    let carried = match kind {
        WriteKind::DeleteItem | WriteKind::TrashNamedItem => {
            serde_json::json!({ "version": held.version }).to_string()
        }
        WriteKind::TransitionItem => serde_json::json!({
            "state": state.as_str(),
            "from": held.state.as_str(),
        })
        .to_string(),
        _ => payload.to_string(),
    };
    let payload = carried.as_str();
    let depends_on = store::untaken_creates_for_item(tx, id)?;
    store::hold_beneath_item(tx, id)?;
    let queued = store::enqueue(
        tx,
        &store::NewWrite {
            kind,
            item_id: Some(id),
            to_id: None,
            edge_id: None,
            namespace: None,
            tag: None,
            blob: None,
            base_version: deleting.then_some(held.version),
            payload,
            depends_on: &depends_on,
        },
    )?;
    // Stamped with the write's own time, which a re-lay over a row the
    // server sends while it waits takes again.
    store::set_item_state(tx, id, state, &queued.queued_at)?;
    if deleting {
        store::record_read(tx, &queued.id, &serde_json::to_value(held)?)?;
    }
    store::note_trash_scope(tx, id, kind)?;
    Ok(queued)
}

pub(crate) fn queue_create(
    tx: &Connection,
    catalog: &marfa_rules::catalog::Catalog,
    draft: &Draft,
    after: &[String],
    credential: Option<&str>,
) -> Result<QueuedWrite> {
    refuse_unmakeable_create(catalog, draft)?;
    // A key naming no source is under the credential's own (`items/source-own`).
    let key_source = match &draft.source_id {
        Some(_) => store::source_of(tx, draft.source.as_deref(), credential)?,
        None => None,
    };
    let target = match (&key_source, &draft.source_id) {
        (Some(source), Some(source_id)) => store::item_under_key(tx, source, source_id)?,
        _ => None,
    };
    if let Some(held) = &target {
        store::refuse_removing(tx, &held.id)?;
    }
    if let Some(source_id) = &draft.source_id {
        store::refuse_removing_under_key(tx, source_id, key_source.as_deref())?;
    }
    let unresolved = target
        .as_ref()
        .map(|held| store::unanswered_keyed_create(tx, held))
        .transpose()?
        .unwrap_or(false);
    let current = target.as_ref().filter(|held| {
        !unresolved
            && held.r#type == draft.r#type
            && draft.base_version.is_none_or(|base| base == held.version)
    });
    let properties = if let Some(held) = current {
        let mut properties = held.properties.clone();
        properties.extend(catalog.projected_properties(&draft.r#type, &draft.properties, false));
        properties
    } else {
        draft.properties.clone()
    };
    // Landing on a held row, the create is an update of it, so a value it sends back unchanged is not judged (`types/field-tightened-held`).
    let landed = target.as_ref().filter(|held| held.r#type == draft.r#type);
    let written = match landed {
        Some(held) => marfa_rules::conflict::changed(&draft.properties, &held.properties),
        None => draft.properties.clone(),
    };
    // A natural key may name a row outside this slice. Its required fields
    // and a stale upsert's merged result can only be judged by the server.
    catalog.validate_merged(
        &draft.r#type,
        &properties,
        current.is_some() || draft.source_id.is_none(),
        &written,
        landed.map_or(&serde_json::Map::new(), |held| &held.properties),
    )?;
    // A tier is chosen where none is named: left out, the server gives a new
    // row the key's default, and a row shown at one tier would come back at
    // another. Held and sent in the order the server answers, so the copy
    // shows one order before the answer and after it.
    let mut draft = draft.clone();
    draft.properties = catalog.in_answer_order(
        &draft.r#type,
        &catalog.created_properties(
            &draft.r#type,
            &catalog.coerced_properties(&draft.r#type, &draft.properties),
        ),
    );
    // A key naming a row the server answered sends no tier: the server leaves that row's tier as it stands (`items/tier-upsert`). A key naming a create still waiting takes that create's tier. A key naming no row the copy holds from the server may name one at a tier the slice leaves out, so the drain asks the server first (`queue-and-verdicts/keyed-create-lookup`).
    let keyed_tier = target.as_ref().and_then(|held| held.tier);
    let mut chosen = None;
    if draft.tier.is_none() && unresolved {
        draft.tier = keyed_tier;
        chosen = keyed_tier;
    }
    if draft.tier.is_none() && (unresolved || keyed_tier.is_none()) {
        let tier = match store::slice(tx)? {
            Some((_, tier)) => tier.create_tier(),
            None if store::never_synced(tx)? => Tier::Library,
            None => return Err(CoreError::HydrationIncomplete),
        };
        draft.tier = Some(tier);
        chosen = Some(tier);
    }
    let chosen = chosen.filter(|_| draft.source_id.is_some());
    let draft = &draft;
    let shown_tier = draft.tier.or(keyed_tier);
    // An id minted here cannot be held by name, and with no natural key the
    // create cannot land on a held item, so a cut trash's hold on every item
    // does not refuse it.
    let fresh = draft.id.is_none() && draft.source_id.is_none();
    let enqueue = if fresh {
        store::enqueue_fresh
    } else {
        store::enqueue
    };
    let id = draft
        .id
        .clone()
        .unwrap_or_else(|| uuid::Uuid::now_v7().to_string());
    let from_id = target.as_ref().map_or(id.as_str(), |held| held.id.as_str());
    let inline: Vec<_> = draft
        .edges
        .iter()
        .flat_map(|(edge_type, targets)| {
            targets.iter().map(|to_id| edge_rules::Proposed {
                edge_type,
                from: edge_rules::FromEnd::Made {
                    id: from_id,
                    r#type: &draft.r#type,
                },
                to_id,
                replacing: None,
            })
        })
        .collect();
    edge_rules::refuse_unwritable_edges(tx, &inline)?;
    let payload = draft.payload(&id)?;
    catalog.refuse_over_request_limit(&payload)?;
    let mut row = draft.wire(&id);
    row.tier = shown_tier.map(|tier| tier.as_str().into());
    let under_key = match &draft.source_id {
        Some(source_id) => {
            let stand_in = draft.source.is_none().then_some(row.source.as_str());
            // A known source whose key holds nothing is not searched twice.
            let searched = if key_source.is_none() || target.is_some() {
                Some(key_source.as_deref())
            } else {
                stand_in.map(Some)
            };
            match searched {
                Some(source) => store::items_under_key(tx, source, source_id, stand_in)?,
                None => Vec::new(),
            }
        }
        None => Vec::new(),
    };
    let shown = store::shown_of(tx, draft, &under_key)?;
    store::upsert_item(
        tx,
        &row,
        Some(&draft.tags),
        &catalog.indexing(&draft.r#type),
    )?;
    // The server makes the item and every edge or none, so a refusal takes them out with the item.
    for edge in draft.projected_edges(&id, &row.updated_at) {
        store::upsert_edge(tx, &edge)?;
    }
    // The server needs each target before it can draw an edge to it.
    let mut depends_on = after.to_vec();
    for targets in draft.edges.values() {
        for target in targets {
            for waited in store::untaken_creates_for_item(tx, target)? {
                if !depends_on.contains(&waited) {
                    depends_on.push(waited);
                }
            }
        }
    }
    // The answer's echo would otherwise let go of a row the slice does not
    // hold, and a create shown as saved would vanish with nothing said.
    pin_unless_declared(tx, catalog, &row.r#type, shown_tier, &id)?;
    let queued = enqueue(
        tx,
        &store::NewWrite {
            kind: WriteKind::CreateItem,
            item_id: Some(&id),
            to_id: None,
            edge_id: None,
            namespace: None,
            tag: None,
            blob: None,
            base_version: draft.base_version,
            payload: &payload,
            depends_on: &depends_on,
        },
    )?;
    if let Some(tier) = chosen {
        store::choose_tier(tx, &queued.id, tier)?;
    }
    if !shown.is_empty() {
        store::record_shown(tx, &queued.id, shown)?;
    }
    if let (Some(source), Some(source_id)) = (&key_source, &draft.source_id) {
        store::follow_row_under_key(tx, &queued, source, source_id)?;
    }
    // Queued in the same transaction, so a create never drops its tags.
    for tag in &draft.tags {
        let body = serde_json::to_string(&serde_json::json!({ "tags": [tag] }))?;
        enqueue(
            tx,
            &store::NewWrite {
                kind: WriteKind::AddTag,
                item_id: Some(&id),
                to_id: None,
                edge_id: None,
                namespace: None,
                tag: Some(tag),
                blob: None,
                base_version: None,
                payload: &body,
                depends_on: std::slice::from_ref(&queued.id),
            },
        )?;
    }
    Ok(queued)
}

pub(crate) fn pin_unless_declared(
    tx: &Connection,
    catalog: &marfa_rules::catalog::Catalog,
    r#type: &str,
    tier: Option<Tier>,
    id: &str,
) -> Result<()> {
    let declared = match store::slice(tx)? {
        Some((types, slice_tier))
            if store::slice_takes(catalog, &types, slice_tier, r#type, tier) =>
        {
            match store::slice_query(tx)? {
                Some(query) => crate::slice::judge_held(
                    tx,
                    catalog,
                    &query,
                    crate::slice::Reading::Holds,
                    crate::slice::Scope::default(),
                    id,
                )?,
                None => true,
            }
        }
        _ => false,
    };
    if !declared {
        store::pin(tx, id)?;
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Body {
    Read,
    Folder,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Based {
    OnHeld,
    AsRead,
    /// The held version, which the server refuses `version_conflict` once
    /// the row has moved past it, rather than merging over another writer.
    /// The write is then blocked `conflict_unresolved` for the folder to
    /// withdraw; a caller's `Edit::exact` is refused instead.
    Exact,
}

pub(crate) fn queue_update(
    tx: &Connection,
    catalog: &marfa_rules::catalog::Catalog,
    id: &str,
    edit: &Edit,
    after: &[String],
    based: Based,
) -> Result<QueuedWrite> {
    refuse_invalid_names(&[], &edit.properties)?;
    marfa_rules::validation::cleared_names(&edit.clear_properties, &edit.properties)?;
    // Before the lookups, which skip an item in the bin.
    store::refuse_removing(tx, id)?;
    let Some(held) = store::item_by_id(tx, id)? else {
        return Err(CoreError::NotFound {
            server: None,
            code: "item_not_found".into(),
            message: format!("{id} is not a row this copy holds"),
        });
    };
    refuse_system_type(&held.r#type)?;
    if let Some(r#type) = &edit.r#type {
        refuse_system_type(r#type)?;
    }
    let Some(named) = edit.base_version else {
        return Err(CoreError::Invalid(format!(
            "an update to {id} carries no version; name the version the edit was based on"
        )));
    };
    let base = named;
    // A folder judges what its files were read at by a record of its own.
    let in_folder = store::restored::in_folder(tx)?;
    let as_read = based == Based::AsRead && !in_folder;
    let shown_over =
        base < 0 && base == -held.version && !store::restored::waiting_copies(tx, id)?.is_empty();
    // `queue-and-verdicts/waiting-copy-late-save-kept`
    let late = as_read
        && !edit.exact
        && !shown_over
        && held.version > 0
        && (base < 0 || base == 0 && store::copy_kept(tx, id)?);
    let base = if shown_over || late {
        held.version
    } else {
        base
    };
    if edit.clear_occurred_at && edit.occurred_at.is_some() {
        return Err(CoreError::Invalid(
            "an edit sets the item's time or clears it, not both".into(),
        ));
    }
    // The server sets a row's creation time when its create lands, so while
    // the create is unsent the time is cleared by sending none: not in the
    // create, nor in an edit queued behind it, all in this transaction.
    let mut unsent_create = None;
    // A create already sent fixed the time it names, and its row's creation
    // time is the server's, unknown until the answer: the clear is carried
    // out once it comes (`device/edit-occurred-at-clear-sent`).
    let mut sent_create = None;
    let waiting = store::untaken_creates_for_item(tx, id)?;
    if edit.clear_occurred_at
        && let [create] = waiting.as_slice()
    {
        if store::unsent(tx, create)? {
            unsent_create = store::queued_write(tx, create)?;
        } else {
            sent_create = Some(create.clone());
        }
    }
    // A new time sent in an edit is the person's last word on it, so a clear
    // the create's answer would have to carry out is no longer owed. A create
    // already answered still owes it while its answer waits to be read.
    if edit.occurred_at.is_some() {
        store::forget_owed_time_clears(tx, id)?;
    }
    if let Some(create) = &sent_create {
        store::meta_set(tx, &store::cleared_time_key(create), "1")?;
    }
    if let Some(create) = &unsent_create {
        // Once the create lands on a row the server already holds, the clear
        // is kept nowhere else: the create no longer names a time, so the
        // held row's own time stands. A create with no natural key is
        // placed at its own creation time.
        let payload: Value = serde_json::from_str(&store::payload_of(tx, &create.id)?)?;
        if payload.get("source_id").is_some() {
            store::meta_set(tx, &store::cleared_time_key(&create.id), "1")?;
        }
    }
    if unsent_create.is_some() {
        for row in store::waiting_writes_for_item(tx, id)? {
            if !matches!(row.kind, WriteKind::CreateItem | WriteKind::UpdateItem)
                || !store::unsent(tx, &row.id)?
            {
                continue;
            }
            let mut body: Value = serde_json::from_str(&store::payload_of(tx, &row.id)?)?;
            if body
                .as_object_mut()
                .and_then(|body| body.remove("occurred_at"))
                .is_some()
            {
                store::set_unsent_payload(tx, &row.id, &body.to_string())?;
            }
        }
    }
    // An unchanged type or tier is not sent: the drain reads one in a sent
    // edit as a move, and lets the row go where its answer is outside the
    // slice.
    let mut edit = Edit {
        r#type: edit.r#type.clone().filter(|r#type| *r#type != held.r#type),
        tier: edit.tier.filter(|tier| Some(*tier) != held.tier),
        properties: catalog.coerced_properties(
            edit.r#type.as_deref().unwrap_or(&held.r#type),
            &edit.properties,
        ),
        // The server holds no empty time: an item with none of its own
        // takes its creation time, which no write changes.
        occurred_at: match (edit.clear_occurred_at, &unsent_create, &sent_create) {
            (true, Some(_), _) | (true, _, Some(_)) => None,
            (true, None, None) => Some(held.created_at.clone()),
            (false, _, _) => edit.occurred_at.clone(),
        },
        clear_occurred_at: false,
        clear_properties: edit
            .clear_properties
            .iter()
            .enumerate()
            .filter(|(at, name)| !edit.clear_properties[..*at].contains(name))
            .map(|(_, name)| name.clone())
            .collect(),
        ..edit.clone()
    };
    let over = if as_read && !edit.exact && !shown_over && named <= held.version {
        crate::drain::typed_over(tx, &held, named, &mut edit)?
    } else {
        None
    };
    let edit = &edit;
    let (base, late) = match &over {
        Some(_) => (held.version, false),
        None => (base, late),
    };
    if let Some(r#type) = edit.r#type.as_ref().filter(|r#type| !catalog.known(r#type)) {
        return Err(CoreError::UnknownType {
            server: None,
            message: format!("{type} is not a type this copy holds, so {id} cannot move to it"),
        });
    }
    // Version 0 is how this copy showed its own create until the server took
    // it, so an editor can still hold the item as read there. Until the
    // create's answer is taken, the edit stays on 0 and moves with it.
    let own_create = based == Based::AsRead && base == 0 && held.version > 0;
    let base = if own_create {
        store::made_version(tx, id)?
            .filter(|made| *made > 0 && *made <= held.version)
            .unwrap_or(base)
    } else {
        base
    };
    let behind_own_create = own_create && base == 0 && store::own_create_untaken(tx, id)?;
    if edit.exact && base < held.version && !behind_own_create {
        return Err(CoreError::Validation {
            server: None,
            code: "version_conflict".into(),
            message: format!(
                "{id} is at version {} in this working copy, not {base}",
                held.version
            ),
            details: Some(Box::new(serde_json::json!({
                "expected": base,
                "actual": held.version,
            }))),
        });
    }
    let read_earlier = based == Based::AsRead
        && !edit.exact
        && (base > 0 || behind_own_create)
        && base <= held.version;
    if base != held.version && !read_earlier && !(edit.exact && behind_own_create) {
        return Err(CoreError::Invalid(format!(
            "the update to {id} is based on version {base} and this copy holds version {}; read it again",
            held.version
        )));
    }
    if let Some(r#type) = &edit.r#type {
        edge_rules::refuse_retype_breaking_edges(tx, id, r#type)?;
    }
    // Judged on any version: whatever the server holds by then, the field
    // ends up empty.
    let target = edit.r#type.as_deref().unwrap_or(&held.r#type);
    let required: Vec<String> = edit
        .clear_properties
        .iter()
        .filter(|name| catalog.requires(target, name))
        .map(|name| format!("{name}: Required"))
        .collect();
    if !required.is_empty() {
        return Err(CoreError::Validation {
            server: None,
            code: "invalid_properties".into(),
            message: required.join("; "),
            details: None,
        });
    }
    let mut payload = edit.payload(base)?;
    if based == Based::Exact || edit.exact {
        let mut body: Value = serde_json::from_str(&payload)?;
        if let Some(body) = body.as_object_mut() {
            body.insert("version_match".into(), Value::String("exact".into()));
        }
        payload = body.to_string();
    }
    catalog.refuse_over_request_limit(&payload)?;
    let projected = catalog.projected_properties(
        edit.r#type.as_deref().unwrap_or(&held.r#type),
        &edit.properties,
        edit.replace_properties,
    );
    // Recorded only where based on the held version: an edit based on an
    // earlier one was not made against the copy's row. A whole-properties
    // edit also changes every property it leaves out.
    let read = match &over {
        Some(over) => over.was.clone(),
        None => (base == held.version && !late).then(|| {
            let cleared = held.properties.keys().filter(|_| edit.replace_properties);
            projected
                .keys()
                .chain(cleared)
                .chain(&edit.clear_properties)
                .map(|key| {
                    let was = held.properties.get(key).cloned();
                    (key.clone(), was.unwrap_or(Value::Null))
                })
                .collect()
        }),
    };
    let shown_as = match &over {
        Some(over) => over.r#type.as_ref(),
        None => Some(&held.r#type),
    };
    let read = read.map(|properties| {
        let mut read = serde_json::json!({ "properties": properties });
        if let Some(r#type) = shown_as {
            read["type"] = r#type.as_str().into();
        }
        if as_read {
            read["as_read"] = true.into();
        }
        read
    });
    let mut next = held.clone();
    if edit.replace_properties && read.is_some() {
        next.properties = projected.clone();
    } else {
        for (key, value) in &projected {
            next.properties.insert(key.clone(), value.clone());
        }
    }
    for name in &edit.clear_properties {
        next.properties.shift_remove(name);
    }
    // The copy shows what the server will keep: bytes that change leave nothing read from the old.
    if catalog.matches("core.file", &next.r#type) {
        marfa_rules::conflict::forget_reading_of_old_bytes(
            &held.properties,
            &mut next.properties,
            &edit.properties,
        );
    }
    // The natural key moves on the copy too: the folder reads the copy to
    // answer "who holds this name", and the next file to take the old name
    // would otherwise base its create on this row, which the server resolves
    // as an upsert onto it.
    if let Some(source_id) = &edit.source_id {
        next.source_id = Some(source_id.clone());
    }
    if let Some(r#type) = &edit.r#type {
        next.r#type = r#type.clone();
    }
    if let Some(tier) = edit.tier {
        next.tier = Some(tier);
    }
    if let Some(occurred_at) = &edit.occurred_at {
        next.occurred_at = marfa_rules::time::projected(occurred_at);
    }
    if let Some(create) = &unsent_create {
        next.occurred_at.clone_from(&create.queued_at);
        next.created_at.clone_from(&create.queued_at);
    }
    if sent_create.is_some() {
        next.occurred_at.clone_from(&held.created_at);
    }
    // A value is judged where the edit changes it, as the server judges it:
    // a synced file sends every property back, and a value its field no
    // longer admits stands through that. A move changes them all.
    let written = if next.r#type == held.r#type {
        marfa_rules::conflict::changed(&edit.properties, &held.properties)
    } else {
        next.properties.clone()
    };
    // Required nulls remain invalid even where replace projection drops
    // them. Stale edits cannot prove the server's eventual merged result.
    catalog.validate_merged(
        &next.r#type,
        &edit.properties,
        false,
        &written,
        &held.properties,
    )?;
    if base == held.version && over.is_none() && !store::unanswered_keyed_create(tx, &held)? {
        catalog.validate_merged(
            &next.r#type,
            &next.properties,
            true,
            &written,
            &held.properties,
        )?;
    }
    store::hold_beneath_item(tx, id)?;
    store::upsert_item(tx, &next.as_wire(), None, &catalog.indexing(&next.r#type))?;
    // Only the row's untaken create, besides what the caller names: a write
    // held on every unanswered row would be refused with a sibling that
    // failed for its own reasons. Ordering behind earlier writes to the row
    // is recorded apart, by the queue.
    let mut depends_on = store::untaken_creates_for_item(tx, id)?;
    for waited in after {
        if !depends_on.contains(waited) {
            depends_on.push(waited.clone());
        }
    }
    let queued = store::enqueue(
        tx,
        &store::NewWrite {
            kind: WriteKind::UpdateItem,
            item_id: Some(id),
            to_id: None,
            edge_id: None,
            namespace: None,
            tag: None,
            blob: None,
            base_version: Some(base),
            payload: &payload,
            depends_on: &depends_on,
        },
    )?;
    if let Some(read) = &read {
        store::record_read(tx, &queued.id, read)?;
    }
    if edit.exact {
        store::refuse_when_moved(tx, &queued.id)?;
    }
    // On 0 the edit waits for the create's answer, which judges it.
    if let Some(over) = &over {
        crate::drain::place_over(tx, &queued, named, over)?;
    } else if late {
        crate::drain::keep_late(tx, &queued)?;
    } else if base > 0 && read.is_some() {
        crate::drain::place_queued(tx, &queued)?;
    }
    let queued = store::queued_write(tx, &queued.id)?
        .ok_or_else(|| CoreError::Store(format!("the queued write {} is gone", queued.id)))?;
    let on = queued.base_version;
    if !in_folder
        && queued.item_id.as_deref() == Some(id)
        && (Some(named), on) != (on, Some(held.version))
    {
        store::record_read_at(tx, &queued.id, named, held.version)?;
    }
    Ok(queued)
}

impl Core {
    /// The links and embeds in the item's body are queued as edges of their
    /// own, after it.
    pub fn create_item(&self, draft: &Draft) -> Result<QueuedWrite> {
        self.lock.refuse_unless_writer()?;
        self.noting_limit_refusal(self.write_create(draft, Body::Read, |_, _| Ok(())))
    }

    /// What the edit changes of the item's body's links and embeds is
    /// queued as edge writes of their own, after it.
    pub fn update_item(&self, id: &str, edit: &Edit) -> Result<QueuedWrite> {
        self.lock.refuse_unless_writer()?;
        self.noting_limit_refusal(self.write_update(id, edit, Based::OnHeld, Body::Read))
    }

    /// The base may be a version earlier than the one held, which the server merges against, so another device's write since is kept. A base of 0 on an item this copy created is read as the version the server gave that create. Where the copy showed this copy's own text over another writer's at that version, the edit never replaces the other text: it goes to the conflicted copy that keeps the own text, whose id the returned write then names, or becomes a conflicted copy.
    pub fn update_item_as_read(&self, id: &str, edit: &Edit) -> Result<QueuedWrite> {
        self.lock.refuse_unless_writer()?;
        self.noting_limit_refusal(self.write_update(id, edit, Based::AsRead, Body::Read))
    }

    /// Outside the write's transaction, which the refusal rolled back. A
    /// folder's scan keeps a mark of its own for the file it holds.
    fn noting_limit_refusal(&self, written: Result<QueuedWrite>) -> Result<QueuedWrite> {
        if matches!(&written, Err(CoreError::Validation { code, .. })
            if code == crate::model::OVER_REQUEST_LIMIT)
        {
            store::note_limit_refused(&*self.conn()?)?;
        }
        written
    }

    /// `device/conflicted-copy-door`: a create of `draft` as a conflicted copy of `original`, with `then` run in its transaction.
    pub(crate) fn create_conflicted_copy(
        &self,
        draft: &Draft,
        original: &str,
        then: impl FnOnce(&Connection, &QueuedWrite) -> Result<()>,
    ) -> Result<QueuedWrite> {
        self.lock.refuse_unless_writer()?;
        let mut conn = self.conn()?;
        store::refuse_unless_writable(&conn)?;
        let tx = conn.transaction()?;
        let catalog = crate::catalog::load(&tx)?;
        // The tags go in the request, which writes them with the copy, not as writes of their own.
        let bare = Draft {
            tags: Vec::new(),
            ..draft.clone()
        };
        let queued = queue_create(&tx, &catalog, &bare, &[], self.credential().as_deref())?;
        as_copy(&tx, &queued, original, &draft.tags)?;
        then(&tx, &queued)?;
        tx.commit()?;
        Ok(queued)
    }

    // `write` in one transaction with its statement journals in memory. It runs under `conn`, so it reads and writes through `tx` alone.
    pub(crate) fn queueing<T>(
        &self,
        write: impl FnOnce(&rusqlite::Transaction) -> Result<T>,
    ) -> Result<T> {
        self.lock.refuse_unless_writer()?;
        store::with_journals_in_memory(&mut *self.conn()?, write)
    }

    // `then` runs in the create's transaction, so what it writes lands with the create or not at all.
    pub(crate) fn write_create(
        &self,
        draft: &Draft,
        body: Body,
        then: impl FnOnce(&Connection, &QueuedWrite) -> Result<()>,
    ) -> Result<QueuedWrite> {
        self.queueing(|tx| {
            let completeness = store::refuse_unless_writable(tx)?;
            let catalog = crate::catalog::load(tx)?;
            let queued = queue_create(tx, &catalog, draft, &[], self.credential().as_deref())?;
            if body == Body::Read
                && let Some(item) = queued
                    .item_id
                    .as_deref()
                    .map(|id| store::item_by_id(tx, id))
                    .transpose()?
                    .flatten()
            {
                if completeness == Completeness::Complete {
                    body::rule::derive(tx, &catalog, "", &item, &queued.id)?;
                } else {
                    body::rule::derive_on_answer(tx, &item.id, "", &queued.id)?;
                }
            }
            then(tx, &queued)?;
            Ok(queued)
        })
    }

    /// Destroys a row in the bin on the server at once and takes it, its edges and its pin out of the copy once the server accepts it. Never queued. Sent at `version`, or else the version the copy holds.
    /// Refused before anything is sent with `Validation` (`item_being_removed`, `invalid_transition`), `NotFound` (`not_held`), `Invalid` while a write to it waits, `NoServer`, or what the server answered (`version_conflict`). A `Network` failure after the request went out may follow a purge the server made, which its `item.purged` event then shows.
    pub fn purge_item(&self, id: &str, version: Option<i64>) -> Result<()> {
        self.lock.refuse_unless_writer()?;
        let (version, _held) = {
            let conn = self.conn()?;
            store::refuse_unless_usable(&conn)?;
            let held = self.hold_removing(&conn, vec![id.to_string()], store::Removing::Purge)?;
            let item = store::items_by_ids(&conn, &[id.to_string()])?.pop();
            if let Some(item) = &item
                && item.state != ItemState::Trashed
            {
                return Err(CoreError::Validation {
                    server: None,
                    code: "invalid_transition".into(),
                    message: format!(
                        "{id} is {}, not in the bin, in this working copy; only a row in the bin can be purged",
                        item.state.as_str()
                    ),
                    details: None,
                });
            }
            let mut waiting = store::waiting_writes_for_item(&conn, id)?;
            waiting.extend(store::waiting_writes_reaching_item(&conn, id)?);
            if !waiting.is_empty() {
                drop(conn);
                return Err(CoreError::Invalid(format!(
                    "{id} has {} write(s) still waiting to be sent, which would go to a row that is gone; clear each before purging it, by the command named for it: {}",
                    waiting.len(),
                    self.exits_of(&waiting)?
                )));
            }
            let Some(version) = version.or(item.as_ref().map(|item| item.version)) else {
                return Err(CoreError::not_held(format!(
                    "{id} is not held in this working copy; name the version it was read at in the bin to purge it"
                )));
            };
            (version, held)
        };
        let http = &catch_up::refuse_another_instance(self, self.http()?)?;
        self.purge_sent(id, || {
            catch_up::write_naming_instance(self, http, |http| http.purge_item(id, version))
        })
    }

    pub(crate) fn write_update(
        &self,
        id: &str,
        edit: &Edit,
        based: Based,
        body: Body,
    ) -> Result<QueuedWrite> {
        self.lock.refuse_unless_writer()?;
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        let queued = update_in(&tx, id, edit, based, body)?;
        tx.commit()?;
        Ok(queued)
    }

    /// Not a purge: the row stays in the copy, trashed.
    pub fn delete_item(&self, id: &str) -> Result<QueuedWrite> {
        self.transition_locally(id, WriteKind::DeleteItem, ItemState::Trashed, None, "{}")
    }

    /// As `delete_item`, but the server moves only this item: nothing a cascade or a part would take goes with it.
    pub fn trash_named_item(&self, id: &str) -> Result<QueuedWrite> {
        self.transition_locally(
            id,
            WriteKind::TrashNamedItem,
            ItemState::Trashed,
            None,
            "{}",
        )
    }

    pub(crate) fn seen(&self, id: &str) -> Result<Option<Seen>> {
        let conn = self.conn()?;
        store::refuse_unless_usable(&conn)?;
        Seen::of(&conn, id)
    }

    /// Only while the copy still holds what `seen` read of the item, checked under the lock that queues the delete, so a change heard after the caller decided is never trashed with it.
    pub(crate) fn delete_item_at(&self, id: &str, seen: &Seen) -> Result<Option<QueuedWrite>> {
        self.lock.refuse_unless_writer()?;
        let conn = self.conn()?;
        store::refuse_unless_usable(&conn)?;
        match Seen::of(&conn, id)? {
            Some(now) if now == *seen => self
                .transition_held(
                    conn,
                    now.item,
                    WriteKind::DeleteItem,
                    ItemState::Trashed,
                    None,
                    "{}",
                )
                .map(Some),
            _ => Ok(None),
        }
    }

    /// A row the copy does not hold, such as one read from the bin, or any row while the copy is expired, is restored by id and left as it is until the server answers (`queue-and-verdicts/restore-by-id`, `queue-and-verdicts/restore-not-entered`, `queue-and-verdicts/restore-once`, `queue-and-verdicts/restore-expired-by-id`).
    pub fn restore_item(&self, id: &str) -> Result<QueuedWrite> {
        self.lock.refuse_unless_writer()?;
        let mut conn = self.conn()?;
        let expired = store::completeness_unless_expired(&conn)?.is_none();
        // Looked at and queued under one lock, so a row a held stream brings
        // in meanwhile is restored as a held row is.
        let tx = conn.transaction()?;
        store::refuse_removing(&tx, id)?;
        let held = store::items_by_ids(&tx, &[id.to_string()])?.pop();
        if let Some(held) = held.clone().filter(|_| !expired) {
            drop(tx);
            return self.transition_held(
                conn,
                held,
                WriteKind::RestoreItem,
                ItemState::Active,
                None,
                "{}",
            );
        }
        if let Some(held) = &held {
            refuse_system_type(&held.r#type)?;
        }
        if store::waiting_writes_for_item(&tx, id)?
            .iter()
            .any(|row| row.kind == WriteKind::RestoreItem)
        {
            return Err(CoreError::Invalid(format!(
                "a restore of {id} already waits to be sent"
            )));
        }
        let depends_on = store::untaken_creates_for_item(&tx, id)?;
        let queued = store::enqueue(
            &tx,
            &store::NewWrite {
                kind: WriteKind::RestoreItem,
                item_id: Some(id),
                to_id: None,
                edge_id: None,
                namespace: None,
                tag: None,
                blob: None,
                base_version: None,
                payload: "{}",
                depends_on: &depends_on,
            },
        )?;
        store::note_trash_scope(&tx, id, queued.kind)?;
        tx.commit()?;
        Ok(queued)
    }

    /// Only the server can move an item to `revoked`. With `from`, queued only while the copy shows the item in that state (`queue-and-verdicts/transition-from-held`).
    pub fn transition_item_from(
        &self,
        id: &str,
        state: ItemState,
        from: Option<ItemState>,
    ) -> Result<QueuedWrite> {
        if state == ItemState::Revoked {
            return Err(CoreError::Validation {
                server: None,
                code: "validation_error".into(),
                message: format!(
                    "state: a device cannot move {id} to the revoked state; it is reachable only on a reserved type and on the server's authority"
                ),
                details: None,
            });
        }
        self.transition_locally(id, WriteKind::TransitionItem, state, from, "{}")
    }

    fn transition_locally(
        &self,
        id: &str,
        kind: WriteKind,
        state: ItemState,
        from: Option<ItemState>,
        payload: &str,
    ) -> Result<QueuedWrite> {
        self.lock.refuse_unless_writer()?;
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        let queued = transition_in(&tx, id, kind, state, from, payload)?;
        tx.commit()?;
        Ok(queued)
    }

    /// Under the lock `conn` holds since `held` was read, so the write is queued against the row as read (`queue-and-verdicts/transition-names-from`).
    fn transition_held(
        &self,
        mut conn: MutexGuard<'_, Connection>,
        held: Item,
        kind: WriteKind,
        state: ItemState,
        from: Option<ItemState>,
        payload: &str,
    ) -> Result<QueuedWrite> {
        let tx = conn.transaction()?;
        let queued = queue_transition(&tx, &held, kind, state, from, payload)?;
        tx.commit()?;
        Ok(queued)
    }

    pub fn add_tag(&self, id: &str, tag: &str) -> Result<QueuedWrite> {
        self.tagging(|tx| add_tag_in(tx, id, tag))
    }

    /// A removal is not held to the bound on a tag's name: an archive restore
    /// writes tags as recorded, so a row can hold one the bound refuses and
    /// must still be able to shed it.
    pub fn remove_tag(&self, id: &str, tag: &str) -> Result<QueuedWrite> {
        self.tagging(|tx| remove_tag_in(tx, id, tag))
    }

    fn tagging(
        &self,
        write: impl FnOnce(&Connection) -> Result<QueuedWrite>,
    ) -> Result<QueuedWrite> {
        self.lock.refuse_unless_writer()?;
        let mut conn = self.conn()?;
        let tx = conn.transaction()?;
        let queued = write(&tx)?;
        tx.commit()?;
        Ok(queued)
    }

    /// Only the tags land locally; an extension namespace is not part of the copy and is its own write.
    pub fn replace_tags(&self, id: &str, write: &TagsWrite) -> Result<QueuedWrite> {
        self.tagging(|tx| {
            tag_write(tx, id, WriteKind::ReplaceTags, None, &write.tags, |tx| {
                let read = store::tags_held(tx, id)?;
                store::replace_tags(tx, id, &write.tags)?;
                write.payload(&read)
            })
        })
    }

    /// The caller names the namespace's `revision` it read, if any, for the server to refuse the write over a namespace changed since.
    pub fn write_extension(
        &self,
        id: &str,
        namespace: &str,
        body: &str,
        read_revision: Option<&str>,
    ) -> Result<QueuedWrite> {
        self.extension_write(
            id,
            namespace,
            WriteKind::WriteExtension,
            body,
            read_revision,
        )
    }

    pub fn delete_extension(
        &self,
        id: &str,
        namespace: &str,
        read_revision: Option<&str>,
    ) -> Result<QueuedWrite> {
        self.extension_write(
            id,
            namespace,
            WriteKind::DeleteExtension,
            "{}",
            read_revision,
        )
    }

    fn extension_write(
        &self,
        id: &str,
        namespace: &str,
        kind: WriteKind,
        payload: &str,
        read_revision: Option<&str>,
    ) -> Result<QueuedWrite> {
        self.lock.refuse_unless_writer()?;
        let mut conn = self.conn()?;
        let completeness = store::refuse_unless_writable(&conn)?;
        if namespace.is_empty() {
            return Err(CoreError::Invalid(
                "an extension write names no namespace, and the namespace is where it goes".into(),
            ));
        }
        if read_revision.is_some_and(str::is_empty) {
            return Err(CoreError::Invalid(
                "an extension write names an empty read revision; name the revision a read of \
                 the namespace answered, or none"
                    .into(),
            ));
        }
        if kind == WriteKind::WriteExtension {
            marfa_rules::integers::refuse_inexact_integers(payload)?;
        }
        store::refuse_removing(&conn, id)?;
        refuse_unheld_or_binned(&conn, completeness, id)?;
        let depends_on = store::untaken_creates_for_item(&conn, id)?;
        let tx = conn.transaction()?;
        let queued = store::enqueue(
            &tx,
            &store::NewWrite {
                kind,
                item_id: Some(id),
                to_id: None,
                edge_id: None,
                namespace: Some(namespace),
                tag: None,
                blob: None,
                base_version: None,
                payload,
                depends_on: &depends_on,
            },
        )?;
        if let Some(revision) = read_revision {
            store::record_read_revision(&tx, &queued.id, revision)?;
        }
        tx.commit()?;
        Ok(queued)
    }
}
