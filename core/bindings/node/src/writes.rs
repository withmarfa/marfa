use napi::bindgen_prelude::*;
use napi_derive::napi;

use crate::{ItemState, MarfaCore, QueuedWrite, Tier, failure, queued};

/// One end of an edge.
#[napi(string_enum = "snake_case")]
pub enum EdgeEnd {
    From,
    To,
}

/// A create, before it is queued.
#[napi(object)]
pub struct Draft {
    #[napi(js_name = "type")]
    pub type_: String,
    pub id: Option<String>,
    #[napi(ts_type = "Record<string, unknown>")]
    pub properties: Option<serde_json::Value>,
    /// Each queued as a write of its own, waiting on the create.
    pub tags: Option<Vec<String>>,
    pub tier: Option<Tier>,
    /// The state to create it in; unset, active. `revoked` is refused.
    pub state: Option<ItemState>,
    pub source: Option<String>,
    pub source_id: Option<String>,
    pub occurred_at: Option<String>,
    /// Where it was captured, in degrees. Both or neither.
    pub capture_latitude: Option<f64>,
    pub capture_longitude: Option<f64>,
    /// Edge type to the ids of the items it points at.
    /// They are queued and sent with the create as one write: if the server refuses any, it makes none, and the create stays in the queue as refused.
    /// Where `sourceId` names an item the server holds, each list replaces the item's edges of its type, but an edge that the copy did not show when the create was queued stays. Of a type that lets an item hold one edge, such an edge makes the server refuse the create with `version_conflict`.
    #[napi(ts_type = "Record<string, string[]>")]
    pub edges: Option<std::collections::HashMap<String, Vec<String>>>,
    /// The version this create is conditional on, where its natural key resolves a row the server holds.
    pub base_version: Option<i64>,
}

/// A change to an item, and the version it was read at.
#[napi(object)]
pub struct Edit {
    /// Whole field values; a device never merges inside a field.
    #[napi(ts_type = "Record<string, unknown>")]
    pub properties: serde_json::Value,
    /// Required: an update naming no version is refused before it is sent.
    pub base_version: Option<i64>,
    /// The natural key to move the row to.
    pub source_id: Option<String>,
    /// When the item's content happened.
    pub occurred_at: Option<String>,
    /// Gives the item no time of its own again, so it is its creation time.
    /// Refused beside `occurredAt`.
    pub clear_occurred_at: Option<bool>,
    /// Properties to remove from the item.
    /// A name the item lacks is not an error; one also in `properties`, or a field the type requires, is refused before anything is queued.
    pub clear_properties: Option<Vec<String>>,
    /// The server refuses the change, merging none of it, where the item has moved past `baseVersion`: the queued write is refused with the reason `version_conflict`, and the copy shows the item as the server holds it.
    /// A `baseVersion` older than the copy holds throws `version_conflict` and queues nothing, except `0` read behind this copy's own create that the server has yet to answer.
    pub exact: Option<bool>,
}

/// An edge, before it is queued.
#[napi(object)]
pub struct EdgeDraft {
    pub from_id: String,
    pub to_id: String,
    pub edge_type: String,
    #[napi(ts_type = "Record<string, unknown>")]
    pub properties: Option<serde_json::Value>,
    pub id: Option<String>,
}

/// A change to an edge's properties, a move of one of its ends, or both, and the version it was read at.
#[napi(object)]
pub struct EdgeEdit {
    #[napi(ts_type = "Record<string, unknown>")]
    pub properties: serde_json::Value,
    pub base_version: Option<i64>,
    pub moves: Option<EdgeMove>,
}

/// The end an edge edit moves, and the item it moves it to.
#[napi(object)]
pub struct EdgeMove {
    pub end: EdgeEnd,
    pub to: String,
}

pub(crate) fn object(
    value: Option<serde_json::Value>,
) -> Result<serde_json::Map<String, serde_json::Value>> {
    match value {
        None => Ok(serde_json::Map::new()),
        Some(serde_json::Value::Object(map)) => Ok(map),
        Some(_) => Err(Error::new(
            napi::Status::InvalidArg,
            "invalid: properties must be an object",
        )),
    }
}

fn edit_of(edit: Edit) -> Result<marfa_core::Edit> {
    Ok(marfa_core::Edit {
        properties: object(Some(edit.properties))?,
        base_version: edit.base_version,
        source_id: edit.source_id,
        occurred_at: edit.occurred_at,
        clear_occurred_at: edit.clear_occurred_at.unwrap_or(false),
        clear_properties: edit.clear_properties.unwrap_or_default(),
        exact: edit.exact.unwrap_or(false),
        ..Default::default()
    })
}

#[napi]
impl MarfaCore {
    /// Writes a new item into the local copy and queues it for the server.
    #[napi]
    pub fn create_item(&self, env: Env, draft: Draft) -> Result<QueuedWrite> {
        let draft = marfa_core::Draft {
            r#type: draft.type_,
            id: draft.id,
            properties: object(draft.properties)?,
            tags: draft.tags.unwrap_or_default(),
            tier: draft.tier.map(Into::into),
            state: draft.state.map(Into::into),
            source: draft.source,
            source_id: draft.source_id,
            occurred_at: draft.occurred_at,
            capture_latitude: draft.capture_latitude,
            capture_longitude: draft.capture_longitude,
            edges: draft.edges.unwrap_or_default().into_iter().collect(),
            base_version: draft.base_version,
        };
        queued(
            env,
            self.inner
                .create_item(&draft)
                .map_err(|error| failure(env, error))?,
        )
    }

    /// Changes an item in the local copy and queues the change.
    #[napi]
    pub fn update_item(&self, env: Env, id: String, edit: Edit) -> Result<QueuedWrite> {
        let edit = edit_of(edit)?;
        queued(
            env,
            self.inner
                .update_item(&id, &edit)
                .map_err(|error| failure(env, error))?,
        )
    }

    /// Changes an item in the local copy and queues the change, based on a version read before the one the copy holds now, which the server merges the change against.
    #[napi]
    pub fn update_item_as_read(&self, env: Env, id: String, edit: Edit) -> Result<QueuedWrite> {
        let edit = edit_of(edit)?;
        queued(
            env,
            self.inner
                .update_item_as_read(&id, &edit)
                .map_err(|error| failure(env, error))?,
        )
    }

    /// Moves an item to the bin locally and queues the delete.
    #[napi]
    pub fn delete_item(&self, env: Env, id: String) -> Result<QueuedWrite> {
        queued(
            env,
            self.inner
                .delete_item(&id)
                .map_err(|error| failure(env, error))?,
        )
    }

    /// As `deleteItem`, but the server moves only this item: nothing a cascade or a part would take goes with it.
    #[napi]
    pub fn trash_named_item(&self, env: Env, id: String) -> Result<QueuedWrite> {
        queued(
            env,
            self.inner
                .trash_named_item(&id)
                .map_err(|error| failure(env, error))?,
        )
    }

    /// Takes an item out of the bin and queues the restore: locally where the copy holds it and has not expired, and by id otherwise, the item arriving once the server answers where the slice takes it.
    #[napi]
    pub fn restore_item(&self, env: Env, id: String) -> Result<QueuedWrite> {
        queued(
            env,
            self.inner
                .restore_item(&id)
                .map_err(|error| failure(env, error))?,
        )
    }

    /// Moves an item to another lifecycle state.
    /// With `from`, the state the person saw it in, throws `state_conflict` and queues nothing where the copy shows another.
    /// A move the server's graph does not hold, such as from the bin to archived, throws `invalid_transition` and queues nothing.
    #[napi]
    pub fn transition_item(
        &self,
        env: Env,
        id: String,
        state: ItemState,
        from: Option<ItemState>,
    ) -> Result<QueuedWrite> {
        queued(
            env,
            self.inner
                .transition_item_from(&id, state.into(), from.map(Into::into))
                .map_err(|error| failure(env, error))?,
        )
    }

    /// Throws the error `createEdge` would throw for `draft` now, and queues nothing.
    /// Returning is not the server's verdict, which a queued edge still meets.
    #[napi]
    pub fn check_edge(&self, env: Env, draft: EdgeDraft) -> Result<()> {
        let draft = marfa_core::EdgeDraft {
            from_id: draft.from_id,
            to_id: draft.to_id,
            edge_type: draft.edge_type,
            properties: object(draft.properties)?,
            id: draft.id,
        };
        self.inner
            .check_edge(&draft)
            .map_err(|error| failure(env, error))
    }

    /// Throws the error `updateEdge` would throw for a move of edge `id`'s end now, whatever version the edit would carry, and queues nothing.
    /// A move onto the end the edge holds already changes nothing and returns. Returning is not the server's verdict, which a queued move still meets.
    #[napi]
    pub fn check_edge_move(&self, env: Env, id: String, moves: EdgeMove) -> Result<()> {
        let end = match moves.end {
            EdgeEnd::From => marfa_core::End::From,
            EdgeEnd::To => marfa_core::End::To,
        };
        self.inner
            .check_edge_move(&id, end, &moves.to)
            .map_err(|error| failure(env, error))
    }

    /// Links two items. An edge is its own write.
    #[napi]
    pub fn create_edge(&self, env: Env, draft: EdgeDraft) -> Result<QueuedWrite> {
        let draft = marfa_core::EdgeDraft {
            from_id: draft.from_id,
            to_id: draft.to_id,
            edge_type: draft.edge_type,
            properties: object(draft.properties)?,
            id: draft.id,
        };
        queued(
            env,
            self.inner
                .create_edge(&draft)
                .map_err(|error| failure(env, error))?,
        )
    }

    /// Answers `null` for an edit that names no property and no new end, which queues no write.
    #[napi]
    pub fn update_edge(&self, env: Env, id: String, edit: EdgeEdit) -> Result<Option<QueuedWrite>> {
        let (from_id, to_id) = match edit.moves {
            None => (None, None),
            Some(EdgeMove {
                end: EdgeEnd::From,
                to,
            }) => (Some(to), None),
            Some(EdgeMove {
                end: EdgeEnd::To,
                to,
            }) => (None, Some(to)),
        };
        let edit = marfa_core::EdgeEdit {
            properties: object(Some(edit.properties))?,
            base_version: edit.base_version,
            from_id,
            to_id,
        };
        self.inner
            .update_edge(&id, &edit)
            .map_err(|error| failure(env, error))?
            .map(|write| queued(env, write))
            .transpose()
    }

    #[napi]
    pub fn delete_edge(&self, env: Env, id: String) -> Result<QueuedWrite> {
        queued(
            env,
            self.inner
                .delete_edge(&id)
                .map_err(|error| failure(env, error))?,
        )
    }

    /// Puts one tag on an item, as its own write.
    #[napi]
    pub fn add_tag(&self, env: Env, id: String, tag: String) -> Result<QueuedWrite> {
        queued(
            env,
            self.inner
                .add_tag(&id, &tag)
                .map_err(|error| failure(env, error))?,
        )
    }

    #[napi]
    pub fn remove_tag(&self, env: Env, id: String, tag: String) -> Result<QueuedWrite> {
        queued(
            env,
            self.inner
                .remove_tag(&id, &tag)
                .map_err(|error| failure(env, error))?,
        )
    }

    /// Writes the item's tags whole, dropping any not named.
    #[napi]
    pub fn replace_tags(&self, env: Env, id: String, tags: Vec<String>) -> Result<QueuedWrite> {
        let write = marfa_core::TagsWrite { tags };
        queued(
            env,
            self.inner
                .replace_tags(&id, &write)
                .map_err(|error| failure(env, error))?,
        )
    }

    /// Writes one extension namespace, as its own write.
    /// `readRevision` is the namespace's `revision` as a read answered it; the server then refuses the write if the namespace changed since.
    #[napi]
    pub fn write_extension(
        &self,
        env: Env,
        id: String,
        namespace: String,
        #[napi(ts_arg_type = "Record<string, unknown>")] body: serde_json::Value,
        read_revision: Option<String>,
    ) -> Result<QueuedWrite> {
        let body = serde_json::Value::Object(object(Some(body))?).to_string();
        queued(
            env,
            self.inner
                .write_extension(&id, &namespace, &body, read_revision.as_deref())
                .map_err(|error| failure(env, error))?,
        )
    }

    /// Removes one extension namespace, guarded by `readRevision` as a write is.
    #[napi]
    pub fn delete_extension(
        &self,
        env: Env,
        id: String,
        namespace: String,
        read_revision: Option<String>,
    ) -> Result<QueuedWrite> {
        queued(
            env,
            self.inner
                .delete_extension(&id, &namespace, read_revision.as_deref())
                .map_err(|error| failure(env, error))?,
        )
    }
}
