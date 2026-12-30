use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use napi::bindgen_prelude::*;
use napi_derive::napi;

use crate::{
    EdgeType, FileCache, ItemType, LinkCandidates, LinkState, MarfaCore, ServerCatalog, SliceTier,
    Stop, count, edge_type, failure, flag_of, item_type, object, record, rethrown,
};

#[napi(string_enum = "snake_case")]
pub enum Tier {
    Library,
    Feed,
}

#[napi(string_enum = "snake_case")]
pub enum ItemState {
    Active,
    Archived,
    Trashed,
    Revoked,
}

#[napi(string_enum = "snake_case")]
pub enum SortDirection {
    Asc,
    Desc,
}

#[napi(string_enum = "snake_case")]
pub enum Hydration {
    Never,
    InProgress,
    Complete,
    Expired,
    Stale,
}

/// Whether a local list or search was read from a whole copy; from one a hydration is still filling, which holds only the rows that have arrived; or from a stale one, which holds the rows it held when it went stale, some since changed or gone on the server, until a hydration has filled it again.
#[napi(string_enum = "snake_case")]
pub enum Completeness {
    Complete,
    Partial,
    Stale,
}

#[napi(object)]
pub struct Item {
    pub id: String,
    #[napi(js_name = "type")]
    pub type_: String,
    #[napi(ts_type = "Record<string, unknown>")]
    pub properties: serde_json::Value,
    pub state: ItemState,
    pub tier: Option<Tier>,
    pub version: i64,
    pub schema_version: i64,
    pub source: String,
    pub source_id: Option<String>,
    pub occurred_at: String,
    pub created_at: String,
    pub updated_at: String,
    /// When it or any of its rows last changed, as the server last told the copy, or later while a write this device queued to it or its rows waits; never before `updatedAt`.
    pub last_activity_at: String,
    pub tags: Vec<String>,
    /// Where it was captured, in degrees, as sent.
    pub capture_latitude: Option<f64>,
    pub capture_longitude: Option<f64>,
    /// When it went to the bin; absent outside it.
    pub trashed_at: Option<String>,
    pub restored_at: Option<String>,
    /// Whether a connector holds it read only, as the server last answered.
    pub read_only: bool,
    /// Why the connector that holds it marked it read only, as the server last answered.
    pub read_only_reason: Option<String>,
}

#[napi(object)]
pub struct Edge {
    pub id: String,
    pub from_id: String,
    pub to_id: String,
    pub edge_type: String,
    #[napi(ts_type = "Record<string, unknown>")]
    pub properties: serde_json::Value,
    pub version: i64,
    pub created_at: String,
    pub updated_at: String,
}

/// Narrowing for a search: the states and types a list takes, tags, a listing-grammar expression and `beneath`, each read as the list reads it.
#[napi(object)]
#[derive(Default)]
pub struct SearchFilters {
    /// The states to answer; unset answers the active state.
    /// An empty list is refused, and so is a list beside `allStates`.
    pub states: Option<Vec<ItemState>>,
    pub all_states: Option<bool>,
    /// The types to answer, each with its subtree: up to ten.
    /// An empty list is refused.
    pub types: Option<Vec<String>>,
    /// One tier; unset answers both.
    pub tier: Option<Tier>,
    pub tags: Option<Vec<String>>,
    /// Only the items stamped with exactly this source; a blank one is refused `validation_error`.
    pub source: Option<String>,
    /// Exclusive lower bound on the item's own time. Either end alone works.
    pub occurred_after: Option<String>,
    /// Exclusive upper bound on the item's own time.
    pub occurred_before: Option<String>,
    /// Inclusive lower bound on the time the item was last changed. Either end alone works, and the hits stay in the order of their rank.
    pub updated_after: Option<String>,
    /// Exclusive upper bound on the time the item was last changed.
    pub updated_before: Option<String>,
    /// An expression in the server's listing grammar, answered as the server answers `filter` and refused `validation_error` where it refuses it.
    /// A `backref` condition is answered only on an edge type the copy holds whole, and refused `invalid` otherwise.
    pub filter: Option<String>,
    /// The IANA time zone in which the filter's relative dates count from today, or the device's where none is named; an unknown one is refused `invalid`.
    pub time_zone: Option<String>,
    /// An item id: that item and every item it reaches along `parent-of` edges, as far as the copy holds them.
    pub beneath: Option<String>,
}

/// Narrowing for a list.
/// Unset `states` answers the active state, as the server does; `allStates` lifts that. An empty `states` or `types` is refused, as is `states` beside `allStates` and more than ten types.
#[napi(object)]
#[derive(Default)]
pub struct ListFilters {
    pub types: Option<Vec<String>>,
    pub states: Option<Vec<ItemState>>,
    pub all_states: Option<bool>,
    pub tier: Option<Tier>,
    pub tags: Option<Vec<String>>,
    pub occurred_after: Option<String>,
    pub occurred_before: Option<String>,
    /// Only the items stamped with this source.
    pub source: Option<String>,
    /// Inclusive lower bound on the time the item was last changed.
    /// The list is then ordered by that time and id, oldest first, and a `sort` naming another order is refused `validation_error`.
    pub updated_after: Option<String>,
    /// Exclusive upper bound on the time the item was last changed.
    pub updated_before: Option<String>,
    /// An expression in the server's listing grammar, answered as the server answers `filter` and refused `validation_error` where it refuses it.
    /// A `backref` condition is answered only on an edge type the copy holds whole, and refused `invalid` otherwise.
    pub filter: Option<String>,
    /// The IANA time zone in which the filter's relative dates count from today, or the device's where none is named; an unknown one is refused `invalid`.
    pub time_zone: Option<String>,
    /// An item id: that item and every item it reaches along `parent-of` edges, as far as the copy holds them.
    pub beneath: Option<String>,
    pub limit: Option<u32>,
    pub offset: Option<u32>,
}

#[napi(object)]
pub struct Sort {
    /// The server's own names: `created_at`, `updated_at`, `occurred_at`, `last_activity_at` or `properties.<name>`, the name `a` to `z`, `0` to `9` and `_`.
    /// A property orders numbers and booleans (`false` before `true`) first, then text, and items lacking it last in either direction; ties go by id, oldest first. Left out, `created_at`, or `updated_at` beside `updatedAfter`.
    #[napi(
        ts_type = "\"created_at\" | \"updated_at\" | \"occurred_at\" | \"last_activity_at\" | `properties.${string}`"
    )]
    pub field: Option<String>,
    /// Left out, descending, or ascending beside `updatedAfter`.
    pub direction: Option<SortDirection>,
}

#[napi(object)]
pub struct SearchHit {
    pub item: Item,
    /// Higher is a better match.
    pub score: f64,
    /// An excerpt as HTML: the text escaped and each match in `<mark>` tags.
    pub snippet: String,
}

/// The items a local list answers, and whether the copy was whole.
#[napi(object)]
pub struct Listing {
    pub items: Vec<Item>,
    pub completeness: Completeness,
}

/// The IDs a local list answers, in its order, and whether the copy was whole.
#[napi(object)]
pub struct IdListing {
    pub ids: Vec<String>,
    pub completeness: Completeness,
}

/// The hits a local search answers, best match first, and whether the copy was whole.
#[napi(object)]
pub struct Found {
    pub hits: Vec<SearchHit>,
    pub completeness: Completeness,
}

#[napi(object)]
pub struct Status {
    pub server_origin: Option<String>,
    /// The instance the copy was hydrated from.
    pub instance_id: Option<String>,
    pub slice_types: Vec<String>,
    pub slice_tier: Option<SliceTier>,
    pub slice_edge_types: Vec<String>,
    pub pinned: Vec<String>,
    pub event_cursor: Option<String>,
    pub hydration: Hydration,
    pub items: i64,
    /// While a hydration fills the copy, how many items its slice held on the server when it started; absent where the server did not count them.
    pub items_expected: Option<i64>,
    /// While a hydration fills the copy, how many rows its listings have brought, the figure to set against `items_expected`.
    pub items_listed: Option<i64>,
    pub edges: i64,
    /// Moves each time a refresh changes the catalog; absent where the copy has never held one.
    pub catalog_version: Option<i64>,
    /// When the copy last finished a pull from the server without error, an RFC 3339 UTC timestamp; absent where it has not since the store was made or a hydration last cleared it.
    pub synced_at: Option<String>,
    pub file_cache: FileCache,
}

/// An item to name and preview: its type and properties, and its id where the copy may hold it, so a part is named after its host.
#[napi(object)]
pub struct ItemDisplayInput {
    #[napi(js_name = "type")]
    pub type_: String,
    #[napi(ts_type = "Record<string, unknown>")]
    pub properties: Option<serde_json::Value>,
    pub id: Option<String>,
}

/// How a device shows an item: its name and a line of preview text, each null where the item has nothing to show.
#[napi(object)]
pub struct ItemDisplay {
    pub name: Option<String>,
    pub preview: Option<String>,
}

/// Which handle this process holds on the store.
#[napi(string_enum = "snake_case")]
pub enum Handle {
    Writer,
    Reader,
}

impl From<Tier> for marfa_core::Tier {
    fn from(tier: Tier) -> Self {
        match tier {
            Tier::Library => marfa_core::Tier::Library,
            Tier::Feed => marfa_core::Tier::Feed,
        }
    }
}

impl From<marfa_core::Tier> for Tier {
    fn from(tier: marfa_core::Tier) -> Self {
        match tier {
            marfa_core::Tier::Library => Tier::Library,
            marfa_core::Tier::Feed => Tier::Feed,
        }
    }
}

impl From<ItemState> for marfa_core::ItemState {
    fn from(state: ItemState) -> Self {
        match state {
            ItemState::Active => marfa_core::ItemState::Active,
            ItemState::Archived => marfa_core::ItemState::Archived,
            ItemState::Trashed => marfa_core::ItemState::Trashed,
            ItemState::Revoked => marfa_core::ItemState::Revoked,
        }
    }
}

impl From<marfa_core::ItemState> for ItemState {
    fn from(state: marfa_core::ItemState) -> Self {
        match state {
            marfa_core::ItemState::Active => ItemState::Active,
            marfa_core::ItemState::Archived => ItemState::Archived,
            marfa_core::ItemState::Trashed => ItemState::Trashed,
            marfa_core::ItemState::Revoked => ItemState::Revoked,
        }
    }
}

impl From<marfa_core::Hydration> for Hydration {
    fn from(hydration: marfa_core::Hydration) -> Self {
        match hydration {
            marfa_core::Hydration::Never => Hydration::Never,
            marfa_core::Hydration::InProgress => Hydration::InProgress,
            marfa_core::Hydration::Complete => Hydration::Complete,
            marfa_core::Hydration::Expired => Hydration::Expired,
            marfa_core::Hydration::Stale => Hydration::Stale,
        }
    }
}

impl From<marfa_core::Completeness> for Completeness {
    fn from(completeness: marfa_core::Completeness) -> Self {
        match completeness {
            marfa_core::Completeness::Complete => Completeness::Complete,
            marfa_core::Completeness::Partial => Completeness::Partial,
            marfa_core::Completeness::Stale => Completeness::Stale,
        }
    }
}

impl From<SearchFilters> for marfa_core::SearchFilters {
    fn from(filters: SearchFilters) -> Self {
        marfa_core::SearchFilters {
            states: filters
                .states
                .map(|states| states.into_iter().map(Into::into).collect()),
            all_states: filters.all_states.unwrap_or(false),
            types: filters.types,
            tier: filters.tier.map(Into::into),
            tags: filters.tags.unwrap_or_default(),
            source: filters.source,
            occurred_after: filters.occurred_after,
            occurred_before: filters.occurred_before,
            updated_after: filters.updated_after,
            updated_before: filters.updated_before,
            filter: filters.filter,
            time_zone: filters.time_zone,
            beneath: filters.beneath,
        }
    }
}

pub(crate) fn item(item: marfa_core::Item) -> Item {
    Item {
        id: item.id,
        type_: item.r#type,
        properties: serde_json::Value::Object(item.properties),
        state: item.state.into(),
        tier: item.tier.map(Into::into),
        version: item.version,
        schema_version: item.schema_version,
        source: item.source,
        source_id: item.source_id,
        occurred_at: item.occurred_at,
        created_at: item.created_at,
        updated_at: item.updated_at,
        last_activity_at: item.last_activity_at,
        tags: item.tags,
        capture_latitude: item.capture_latitude,
        capture_longitude: item.capture_longitude,
        trashed_at: item.trashed_at,
        restored_at: item.restored_at,
        read_only: item.read_only,
        read_only_reason: item.read_only_reason,
    }
}

fn edge(edge: marfa_core::Edge) -> Edge {
    Edge {
        id: edge.id,
        from_id: edge.from_id,
        to_id: edge.to_id,
        edge_type: edge.edge_type,
        properties: serde_json::Value::Object(edge.properties),
        version: edge.version,
        created_at: edge.created_at,
        updated_at: edge.updated_at,
    }
}

pub(crate) fn filters(filters: Option<ListFilters>) -> marfa_core::ListFilters {
    let filters = filters.unwrap_or_default();
    marfa_core::ListFilters {
        types: filters.types,
        states: filters
            .states
            .map(|states| states.into_iter().map(Into::into).collect()),
        all_states: filters.all_states.unwrap_or(false),
        tier: filters.tier.map(Into::into),
        tags: filters.tags.unwrap_or_default(),
        occurred_after: filters.occurred_after,
        occurred_before: filters.occurred_before,
        source: filters.source,
        updated_after: filters.updated_after,
        updated_before: filters.updated_before,
        filter: filters.filter,
        time_zone: filters.time_zone,
        beneath: filters.beneath,
        limit: filters.limit,
        offset: filters.offset,
    }
}

/// Unset, the core's own order for `filters`.
fn sort(
    env: Env,
    sort: Option<Sort>,
    filters: &marfa_core::ListFilters,
) -> Result<Option<marfa_core::Sort>> {
    let Some(sort) = sort else {
        return Ok(None);
    };
    let field = sort
        .field
        .map(|field| {
            field
                .parse()
                .map_err(|error| failure(env, marfa_core::CoreError::from(error)))
        })
        .transpose()?;
    let direction = sort.direction.map(|direction| match direction {
        SortDirection::Asc => marfa_core::SortDirection::Ascending,
        SortDirection::Desc => marfa_core::SortDirection::Descending,
    });
    Ok(marfa_core::Sort::named(field, direction, filters))
}

pub struct ReadServerCatalog {
    core: Arc<marfa_core::Core>,
    stop: Arc<AtomicBool>,
    failed: Option<marfa_core::CoreError>,
}

#[napi]
impl Task for ReadServerCatalog {
    type Output = marfa_core::ServerCatalog;
    type JsValue = ServerCatalog;

    fn reject(&mut self, env: Env, error: Error) -> Result<Self::JsValue> {
        Err(rethrown(env, self.failed.take(), error))
    }

    fn compute(&mut self) -> Result<Self::Output> {
        self.core
            .server_catalog_until(&self.stop)
            .map_err(|error| record(&mut self.failed, error))
    }

    fn resolve(&mut self, _: Env, served: Self::Output) -> Result<Self::JsValue> {
        Ok(ServerCatalog {
            item_types: served.item_types.into_iter().map(item_type).collect(),
            edge_types: served.edge_types.into_iter().map(edge_type).collect(),
        })
    }
}

#[napi]
impl MarfaCore {
    #[napi]
    pub fn list(
        &self,
        env: Env,
        filters: Option<ListFilters>,
        sort: Option<Sort>,
    ) -> Result<Listing> {
        let filters = self::filters(filters);
        let sort = self::sort(env, sort, &filters)?;
        let listed = self
            .inner
            .list(&filters, sort)
            .map_err(|error| failure(env, error))?;
        Ok(Listing {
            completeness: listed.completeness.into(),
            items: listed.rows.into_iter().map(item).collect(),
        })
    }

    /// The IDs `list` answers for the same filters and sort, in its order, without reading any item's properties.
    #[napi]
    pub fn list_ids(
        &self,
        env: Env,
        filters: Option<ListFilters>,
        sort: Option<Sort>,
    ) -> Result<IdListing> {
        let filters = self::filters(filters);
        let sort = self::sort(env, sort, &filters)?;
        let listed = self
            .inner
            .list_ids(&filters, sort)
            .map_err(|error| failure(env, error))?;
        Ok(IdListing {
            completeness: listed.completeness.into(),
            ids: listed.rows,
        })
    }

    #[napi]
    pub fn list_in_folder(
        &self,
        env: Env,
        id: String,
        sort: Option<Sort>,
        limit: Option<u32>,
        offset: Option<u32>,
    ) -> Result<Listing> {
        let listed = self
            .inner
            .list_in_folder(
                &id,
                self::sort(env, sort, &marfa_core::ListFilters::default())?.unwrap_or_default(),
                limit,
                offset,
            )
            .map_err(|error| failure(env, error))?;
        Ok(Listing {
            completeness: listed.completeness.into(),
            items: listed
                .rows
                .into_iter()
                .map(|(value, _)| item(value))
                .collect(),
        })
    }

    #[napi]
    pub fn search_in_folder(
        &self,
        env: Env,
        query: String,
        id: String,
        limit: Option<u32>,
    ) -> Result<Found> {
        let found = self
            .inner
            .search_in_folder(&query, &id, limit.unwrap_or(20) as usize)
            .map_err(|error| failure(env, error))?;
        Ok(Found {
            completeness: found.completeness.into(),
            hits: found
                .rows
                .into_iter()
                .map(|(hit, _)| SearchHit {
                    item: item(hit.item),
                    score: hit.score,
                    snippet: hit.snippet,
                })
                .collect(),
        })
    }

    #[napi]
    pub fn get(&self, env: Env, id: String) -> Result<Option<Item>> {
        Ok(self
            .inner
            .get(&id)
            .map_err(|error| failure(env, error))?
            .map(item))
    }

    /// What each of `targets`, the text between a link's brackets as `linkParts` gives it, could name from the copy alone, in order.
    /// With `item`, each is read as a link in that item's body: `bound` where saving it there would make its edge. Refuses `item_not_found` for an item the copy does not hold.
    #[napi]
    pub fn link_candidates(
        &self,
        env: Env,
        item: Option<String>,
        targets: Vec<String>,
    ) -> Result<Vec<LinkCandidates>> {
        Ok(self
            .inner
            .link_candidates(item.as_deref(), &targets)
            .map_err(|error| failure(env, error))?
            .into_iter()
            .map(|link| LinkCandidates {
                target: link.target,
                state: match link.state {
                    marfa_core::LinkState::Bound => LinkState::Bound,
                    marfa_core::LinkState::Ambiguous => LinkState::Ambiguous,
                    marfa_core::LinkState::Unresolved => LinkState::Unresolved,
                },
                item: link.item,
                candidates: link.candidates,
            })
            .collect())
    }

    #[napi]
    pub fn edges_from(&self, env: Env, id: String) -> Result<Vec<Edge>> {
        Ok(self
            .inner
            .edges_from(&id)
            .map_err(|error| failure(env, error))?
            .into_iter()
            .map(edge)
            .collect())
    }

    #[napi]
    pub fn edges_to(&self, env: Env, id: String) -> Result<Vec<Edge>> {
        Ok(self
            .inner
            .edges_to(&id)
            .map_err(|error| failure(env, error))?
            .into_iter()
            .map(edge)
            .collect())
    }

    #[napi]
    pub fn edges_of_type(&self, env: Env, edge_type: String) -> Result<Vec<Edge>> {
        Ok(self
            .inner
            .edges_of_type(&edge_type)
            .map_err(|error| failure(env, error))?
            .into_iter()
            .map(edge)
            .collect())
    }

    /// The ID of the item a conflicted copy was made from, or `null` where `id` is not a held conflicted copy outside the bin.
    #[napi]
    pub fn original_of_conflicted_copy(&self, env: Env, id: String) -> Result<Option<String>> {
        self.inner
            .original_of_conflicted_copy(&id)
            .map_err(|error| failure(env, error))
    }

    /// The held conflicted copies made from `id` that are outside the bin, oldest link first.
    #[napi]
    pub fn conflicted_copies_of(&self, env: Env, id: String) -> Result<Vec<Item>> {
        Ok(self
            .inner
            .conflicted_copies_of(&id)
            .map_err(|error| failure(env, error))?
            .into_iter()
            .map(item)
            .collect())
    }

    #[napi]
    pub fn search(
        &self,
        env: Env,
        query: String,
        filters: Option<SearchFilters>,
        limit: Option<u32>,
    ) -> Result<Found> {
        let filters = filters.unwrap_or_default();
        let found = self
            .inner
            .search(&query, &filters.into(), limit.unwrap_or(20) as usize)
            .map_err(|error| failure(env, error))?;
        Ok(Found {
            completeness: found.completeness.into(),
            hits: found
                .rows
                .into_iter()
                .map(|hit| SearchHit {
                    item: item(hit.item),
                    score: hit.score,
                    snippet: hit.snippet,
                })
                .collect(),
        })
    }

    #[napi]
    pub fn status(&self, env: Env) -> Result<Status> {
        let status = self.inner.status().map_err(|error| failure(env, error))?;
        Ok(Status {
            server_origin: status.server_origin,
            instance_id: status.instance_id,
            slice_types: status.slice_types,
            slice_tier: status.slice_tier.map(Into::into),
            slice_edge_types: status.slice_edge_types,
            pinned: status.pinned,
            event_cursor: status.event_cursor,
            hydration: status.hydration.into(),
            items: count(status.items),
            items_expected: status.items_expected.map(count),
            items_listed: status.items_listed.map(count),
            edges: count(status.edges),
            catalog_version: status.catalog_version.map(count),
            synced_at: status.synced_at,
            file_cache: status.file_cache.into(),
        })
    }

    /// Declares the types this app saves, each an object with its `id`, its `fields` and whatever else a type carries.
    /// An app declares only types under `app.`, and a set that names another is refused. The call is the app's whole set and replaces every earlier declaration.
    #[napi]
    pub fn declare_types(
        &self,
        env: Env,
        #[napi(ts_arg_type = "Record<string, unknown>[]")] types: Vec<serde_json::Value>,
    ) -> Result<()> {
        self.inner
            .declare_types(&types)
            .map_err(|error| failure(env, error))
    }

    /// The declarations this copy holds, by id, with the empty `fields` and the `version` a registration needs filled in where the app left them out.
    #[napi(ts_return_type = "Record<string, unknown>[]")]
    pub fn declared_types(&self, env: Env) -> Result<Vec<serde_json::Value>> {
        self.inner
            .declared_types()
            .map_err(|error| failure(env, error))
    }

    /// Every item type the copy holds, by id, read from the copy alone.
    #[napi]
    pub fn item_types(&self, env: Env) -> Result<Vec<ItemType>> {
        Ok(self
            .inner
            .item_types()
            .map_err(|error| failure(env, error))?
            .into_iter()
            .map(item_type)
            .collect())
    }

    /// `not_found` where the catalog holds no such type.
    #[napi]
    pub fn item_type(&self, env: Env, id: String) -> Result<ItemType> {
        Ok(item_type(
            self.inner
                .item_type(&id)
                .map_err(|error| failure(env, error))?,
        ))
    }

    /// The name and preview text of each item, in order, by the copy's held catalog and rows.
    #[napi]
    pub fn item_displays(
        &self,
        env: Env,
        items: Vec<ItemDisplayInput>,
    ) -> Result<Vec<ItemDisplay>> {
        let items = items
            .into_iter()
            .map(|item| Ok((item.id, item.type_, object(item.properties)?)))
            .collect::<Result<Vec<_>>>()?;
        let items: Vec<_> = items
            .iter()
            .map(|(id, item_type, properties)| (id.as_deref(), item_type.as_str(), properties))
            .collect();
        Ok(self
            .inner
            .item_displays(&items)
            .map_err(|error| failure(env, error))?
            .into_iter()
            .map(|display| ItemDisplay {
                name: display.name,
                preview: display.preview,
            })
            .collect())
    }

    /// Every edge type the copy holds, by id, read from the copy alone.
    #[napi]
    pub fn edge_types(&self, env: Env) -> Result<Vec<EdgeType>> {
        Ok(self
            .inner
            .edge_types()
            .map_err(|error| failure(env, error))?
            .into_iter()
            .map(edge_type)
            .collect())
    }

    /// `not_found` where the catalog holds no such edge type.
    #[napi]
    pub fn edge_type(&self, env: Env, id: String) -> Result<EdgeType> {
        Ok(edge_type(
            self.inner
                .edge_type(&id)
                .map_err(|error| failure(env, error))?,
        ))
    }

    /// The server's item types and edge types, read from it now, so a caller can choose a slice before a first hydration.
    #[napi]
    pub fn server_catalog(&self, stop: Option<&Stop>) -> AsyncTask<ReadServerCatalog> {
        AsyncTask::new(ReadServerCatalog {
            core: Arc::clone(&self.inner),
            failed: None,
            stop: flag_of(stop),
        })
    }

    /// Which handle this process holds: the one that may write, or a second opener that reads and refuses every write.
    #[napi]
    pub fn held_handle(&self) -> Handle {
        match self.inner.handle() {
            marfa_core::Handle::Writer => Handle::Writer,
            marfa_core::Handle::Reader => Handle::Reader,
        }
    }
}
