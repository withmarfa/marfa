//! The Swift-facing shape of `marfa_core`. Properties, bodies and answers
//! cross as `JsonValue` and `JsonObject`, values the generated Swift holds as
//! its own, not as text to parse.

// UniFFI error enums cannot hold a boxed field, and an app reads `server` whole.
#![allow(clippy::result_large_err)]

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

uniffi::setup_scaffolding!();

mod catalog;
mod changes;
mod counts;
mod errors;
mod file_cache;
mod filters;
mod folder_settings;
mod folders;
mod guard;
mod hydration;
mod instance;
mod items;
mod json;
mod links;
mod lists;
mod packed;
mod queue;
mod reads;
mod release_proof;
mod renewal;
mod tables;
mod trash;
mod views;

pub use counts::{Counted, ItemCount, StatusGroups};
use guard::guarded;
pub use instance::{InstanceDescription, instance_description};
use items::{edge, edge_page, item};
pub use json::{JsonMember, JsonObject, JsonValue};
use lists::{found, listing};
use queue::{drained, queued};
pub use release_proof::{ProofError, ProvenFile, ReleaseSource, release_proof};
pub use renewal::{CredentialRenewer, RenewalError, RenewalFailure};
use tables::{ChangedTable, TableFill};
pub use trash::{TrashPreview, TrashPreviewItem, TrashTaken};

/// The tier an item is in: `library` for lasting material, `feed` for an incoming stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Tier {
    Library,
    Feed,
}

/// The tiers a slice holds: one, or `All` for both.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SliceTier {
    Library,
    Feed,
    All,
}

/// Where an item is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ItemState {
    Active,
    Archived,
    Trashed,
    Revoked,
}

// Every sortable column is a verb plus `_at`, so the shared `At` suffix the
// lint reports is the naming rule rather than noise the variants could drop.
#[allow(clippy::enum_variant_names)]
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum SortField {
    CreatedAt,
    UpdatedAt,
    OccurredAt,
    /// When the item or any of its rows last changed, as the server sorts it.
    LastActivityAt,
    /// An item property, by name: `a` to `z`, `0` to `9` and `_`, else the list is refused `validation_error`.
    /// Numbers and booleans (`false` before `true`) order first, then text, and items lacking the property last in either direction; ties go by id, oldest first.
    Property {
        name: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SortDirection {
    Ascending,
    Descending,
}

/// An item as the copy holds it.
#[derive(Debug, Clone, uniffi::Record)]
#[cfg_attr(test, derive(PartialEq))]
pub struct Item {
    pub id: String,
    pub r#type: String,
    /// The item's properties, in the order the server answers them.
    /// Empty where `unreadable_properties` is set.
    pub properties: JsonObject,
    pub state: ItemState,
    pub tier: Option<Tier>,
    pub version: i64,
    pub schema_version: i64,
    pub source: String,
    pub source_id: Option<String>,
    pub occurred_at: String,
    pub created_at: String,
    pub updated_at: String,
    /// When the item or any of its rows last changed, as the server last told the copy, or later while a write this device queued to it or its rows waits; never before `updated_at`.
    pub last_activity_at: String,
    pub tags: Vec<String>,
    /// Where the item was captured, in degrees, as sent.
    #[uniffi(default = None)]
    pub capture_latitude: Option<f64>,
    #[uniffi(default = None)]
    pub capture_longitude: Option<f64>,
    /// When the item went to the bin; none outside it, and for a row an archive restored to the bin without the time.
    #[uniffi(default = None)]
    pub trashed_at: Option<String>,
    pub restored_at: Option<String>,
    /// Whether a connector holds the item read only, as the server last answered it, so an app can show it as not editable.
    /// A write to it is still taken and sent.
    #[uniffi(default = false)]
    pub read_only: bool,
    /// The text under the property the type's display hints name as its title, or `title` where they name none; none where that holds no string.
    #[uniffi(default = None)]
    pub title: Option<String>,
    /// The text under the property the type's display hints name as its body, or `body` where they name none; none where that holds no string.
    #[uniffi(default = None)]
    pub body: Option<String>,
    /// Why `properties` is empty where the copy holds the item but its stored properties cannot be read, such as a store written to by something else.
    /// Every other field is as the copy holds it. A hydration replaces the stored properties from the server.
    #[uniffi(default = None)]
    pub unreadable_properties: Option<String>,
    /// Why the connector that holds the item marked it read only, as the server last answered it.
    #[uniffi(default = None)]
    pub read_only_reason: Option<String>,
}

/// An item to name and preview: its type and properties, and its id where the copy may hold it, so a part is named after its host.
#[derive(Debug, Clone, uniffi::Record)]
pub struct ItemDisplayInput {
    pub r#type: String,
    pub properties: JsonObject,
    #[uniffi(default = None)]
    pub id: Option<String>,
}

/// How a device shows an item: its name and a line of preview text, each none where the item has nothing to show.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ItemDisplay {
    pub name: Option<String>,
    pub preview: Option<String>,
}

/// A page of the server's bin.
#[derive(Debug, Clone, uniffi::Record)]
pub struct BinPage {
    pub items: Vec<Item>,
    /// Where the next page starts; none on the last.
    pub next_cursor: Option<String>,
}

/// An edge as the copy holds it.
#[derive(Debug, Clone, uniffi::Record)]
pub struct Edge {
    pub id: String,
    pub from_id: String,
    pub to_id: String,
    pub edge_type: String,
    /// Empty where `unreadable_properties` is set.
    pub properties: JsonObject,
    pub version: i64,
    pub created_at: String,
    pub updated_at: String,
    /// Why `properties` is empty where the copy holds the edge but its stored properties cannot be read.
    #[uniffi(default = None)]
    pub unreadable_properties: Option<String>,
}

/// A page of one item's edges of chosen types.
#[derive(Debug, Clone, uniffi::Record)]
pub struct EdgePage {
    pub edges: Vec<Edge>,
    /// Every edge of those types the copy holds at that end of the item, whatever the page.
    pub total: u64,
    /// Where the next page starts; none on the last.
    pub next_cursor: Option<String>,
}

/// Narrowing for a search: the states and types a list takes, tags, a listing-grammar expression and `beneath`, each read as the list reads it.
#[derive(Debug, Clone, Default, uniffi::Record)]
pub struct SearchFilters {
    /// The types to answer, each with its subtree: up to ten.
    /// An empty list is refused.
    #[uniffi(default = None)]
    pub types: Option<Vec<String>>,
    /// The states to answer; none answers the active state.
    /// An empty list is refused, and so is a list beside `all_states`.
    #[uniffi(default = None)]
    pub states: Option<Vec<ItemState>>,
    #[uniffi(default = false)]
    pub all_states: bool,
    /// One tier; none answers both.
    #[uniffi(default = None)]
    pub tier: Option<Tier>,
    #[uniffi(default = [])]
    pub tags: Vec<String>,
    /// Only the items stamped with exactly this source; a blank one is refused `validation_error`.
    #[uniffi(default = None)]
    pub source: Option<String>,
    /// Exclusive lower bound on the item's own time. Either end alone works.
    #[uniffi(default = None)]
    pub occurred_after: Option<String>,
    /// Exclusive upper bound on the item's own time.
    #[uniffi(default = None)]
    pub occurred_before: Option<String>,
    /// Inclusive lower bound on the time the item was last changed. Either end alone works, and the hits stay in the order of their rank.
    #[uniffi(default = None)]
    pub updated_after: Option<String>,
    /// Exclusive upper bound on the time the item was last changed.
    #[uniffi(default = None)]
    pub updated_before: Option<String>,
    /// An expression in the server's listing grammar, answered as the server answers `filter` and refused `validation_error` where it refuses it.
    /// A `backref` condition is answered only on an edge type the copy holds whole, and refused `invalid` otherwise.
    #[uniffi(default = None)]
    pub filter: Option<String>,
    /// The IANA time zone in which the filter's relative dates count from today; none is the device's own, and an unknown one is refused `invalid`.
    #[uniffi(default = None)]
    pub time_zone: Option<String>,
    /// An item id: that item and every item it reaches along `parent-of` edges, as far as the copy holds them.
    #[uniffi(default = None)]
    pub beneath: Option<String>,
}

/// Narrowing for a list.
/// Leaving `states` unset answers the active state, as the server does; `all_states` lifts that. An empty `states` or `types` is refused, as is `states` beside `all_states` and more than ten types.
#[derive(Debug, Clone, Default, uniffi::Record)]
pub struct ListFilters {
    #[uniffi(default = None)]
    pub types: Option<Vec<String>>,
    #[uniffi(default = None)]
    pub states: Option<Vec<ItemState>>,
    #[uniffi(default = false)]
    pub all_states: bool,
    #[uniffi(default = None)]
    pub tier: Option<Tier>,
    #[uniffi(default = [])]
    pub tags: Vec<String>,
    #[uniffi(default = None)]
    pub occurred_after: Option<String>,
    #[uniffi(default = None)]
    pub occurred_before: Option<String>,
    /// Only the items stamped with this source.
    #[uniffi(default = None)]
    pub source: Option<String>,
    /// Inclusive lower bound on the time the item was last changed.
    /// The list is then ordered by that time and id, oldest first; a `sort` whose field or direction names another order is refused `validation_error`.
    #[uniffi(default = None)]
    pub updated_after: Option<String>,
    /// Exclusive upper bound on the time the item was last changed.
    #[uniffi(default = None)]
    pub updated_before: Option<String>,
    /// An expression in the server's listing grammar, answered as the server answers `filter` and refused `validation_error` where it refuses it.
    /// A `backref` condition is answered only on an edge type the copy holds whole, and refused `invalid` otherwise.
    #[uniffi(default = None)]
    pub filter: Option<String>,
    /// The IANA time zone in which the filter's relative dates count from today; none is the device's own, and an unknown one is refused `invalid`.
    #[uniffi(default = None)]
    pub time_zone: Option<String>,
    /// An item id: that item and every item it reaches along `parent-of` edges, as far as the copy holds them.
    #[uniffi(default = None)]
    pub beneath: Option<String>,
    #[uniffi(default = None)]
    pub limit: Option<u32>,
    #[uniffi(default = None)]
    pub offset: Option<u32>,
}

/// Either half left out is the list's own: `created_at` descending, or `updated_at` ascending beside `updated_after`, which refuses another.
#[derive(Debug, Clone, uniffi::Record)]
pub struct Sort {
    #[uniffi(default = None)]
    pub field: Option<SortField>,
    #[uniffi(default = None)]
    pub direction: Option<SortDirection>,
}

/// One hit of a search, with the item it found.
#[derive(Debug, Clone, uniffi::Record)]
pub struct SearchHit {
    pub item: Item,
    /// Higher is a better match.
    pub score: f64,
    /// An excerpt as HTML: the text escaped and each match in `<mark>` tags.
    pub snippet: String,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct HydrateReport {
    pub types: Vec<String>,
    pub tier: SliceTier,
    pub edge_types: Vec<String>,
    pub items: u64,
    pub edges: u64,
    /// The listing pages this call read, those of a walk it then started again from the first page included.
    pub pages: u64,
    /// The listing pages the hydration read in all, those of the interrupted calls it resumed included.
    pub pages_total: u64,
    /// Whether this call carried on from the page an interrupted hydration of the same slice had reached.
    pub resumed: bool,
    /// Why an interrupted hydration was filled again from the first page rather than resumed, such as `slice_changed` or `head_aged_out`.
    pub restarted: Option<String>,
    /// Whether the copy was filled again over the rows it held, which it answered marked stale meanwhile, rather than cleared first: so a refill fills it, and a hydration of a stale copy whose instance, reach and slice are those it was built under.
    pub in_place: bool,
    pub cursor: String,
    /// Types the app declared that the instance did not hold and now does.
    pub registered_types: Vec<String>,
    /// Declared types the instance did not hold and would not take.
    pub unregistered_types: Vec<UnregisteredType>,
    /// Declared `app.*` types the instance held in another definition and now holds as declared.
    pub replaced_types: Vec<String>,
    /// Declared `app.*` types the instance holds in another definition and would not replace; they stay as the server holds them.
    pub unreplaced_types: Vec<UnregisteredType>,
}

/// A declared type the instance refused to register or to replace, and why.
#[derive(Debug, Clone, uniffi::Record)]
pub struct UnregisteredType {
    pub id: String,
    /// The server's code for the refusal.
    pub code: String,
    pub message: String,
}

/// Raised to end a `hydrate`, `catchUp` or `drain` it was given to, soon after, with `MarfaError.Canceled`.
/// What the call had taken is consistent: an unfinished hydration answers lists and searches marked partial, a catch-up keeps the cursor it reached, and a drain leaves what it had not sent queued. A raised `Stop` stays raised, so a call given one afterwards ends at once.
#[derive(uniffi::Object)]
pub struct Stop {
    flag: Arc<AtomicBool>,
}

// unguarded: sets a flag.
#[uniffi::export]
impl Stop {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Stop {
            flag: Arc::new(AtomicBool::new(false)),
        })
    }

    pub fn raise(&self) {
        self.flag.store(true, Ordering::Relaxed);
    }
}

fn flag_of(stop: Option<Arc<Stop>>) -> Arc<AtomicBool> {
    stop.map_or_else(
        || Arc::new(AtomicBool::new(false)),
        |stop| Arc::clone(&stop.flag),
    )
}

/// What a pin or an unpin answers.
#[derive(Debug, Clone, uniffi::Record)]
pub struct PinReport {
    /// Whether the row is pinned now.
    pub pinned: bool,
    /// Whether it was pinned before the call.
    pub was_pinned: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct CatchUpReport {
    pub applied: u64,
    pub skipped: u64,
    /// Rows a read of `read_only` changed, which no event brought.
    pub read_only_held: u64,
    pub cursor: String,
    /// The catch-up changed the catalog the copy holds.
    pub catalog_changed: bool,
    /// The fill of the tables the copy holds that were not whole.
    /// A fill that cannot reach the server after the events committed is named in its `failure`.
    pub tables: TableFill,
    /// Tables whose state or rows changed during catch-up, including fills.
    pub changed_tables: Vec<ChangedTable>,
}

/// A catch-up that failed.
/// The copy keeps the catalog a catch-up took whatever ends it, so `catalog_changed` says whether the types changed though the catch-up did not finish.
#[derive(Debug, Clone, PartialEq, uniffi::Error)]
pub enum CatchUpError {
    Failed {
        error: MarfaError,
        catalog_changed: bool,
    },
}

/// Whether a local list or search was read from a whole copy; from one a hydration is still filling, which holds only the rows that have arrived; or from a stale one, which holds the rows it held when it went stale, some since changed or gone on the server, until a hydration has filled it again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Completeness {
    Complete,
    Partial,
    Stale,
}

/// The items a local list answers, and whether the copy was whole.
#[derive(Debug, Clone, uniffi::Record)]
pub struct Listing {
    /// Each `Item`, in order, in the layout `packed.rs` states: a whole copy's listing read as records costs Swift several microseconds an item.
    pub rows: Vec<u8>,
    pub completeness: Completeness,
}

/// The IDs a local list answers, in its order, and whether the copy was whole.
#[derive(Debug, Clone, uniffi::Record)]
pub struct IdListing {
    pub ids: Vec<String>,
    pub completeness: Completeness,
}

/// Which of the IDs named a local list holds, in its order. `everything` is true where a change to the items named can change whether the list holds one that is not named: read the whole list again.
#[derive(Debug, Clone, uniffi::Record)]
pub struct ListedAmong {
    pub ids: Vec<String>,
    pub everything: bool,
    pub completeness: Completeness,
}

/// A tag on active items and the number of items that carry it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TagCount {
    pub tag: String,
    pub count: u64,
}

/// The tags a local copy holds on active items, most carried first, and whether the copy was whole.
#[derive(Debug, Clone, uniffi::Record)]
pub struct TagListing {
    pub tags: Vec<TagCount>,
    pub completeness: Completeness,
}

/// The hits a local search answers, best match first, and whether the copy was whole.
#[derive(Debug, Clone, uniffi::Record)]
pub struct Found {
    pub hits: Vec<SearchHit>,
    pub completeness: Completeness,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Hydration {
    Never,
    InProgress,
    Complete,
    Expired,
    Stale,
}

/// How the cache of fetched files chooses its budget.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FileBudget {
    /// The larger of 2 GiB and a tenth of the volume, held to what leaves a twentieth of the volume free.
    Default,
    /// This many bytes.
    Bytes { bytes: u64 },
    /// No budget: every file fetched stays.
    KeepAll,
}

/// The cache of fetched files as the state report gives it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FileCache {
    /// What was chosen.
    pub setting: FileBudget,
    /// The budget in force, in bytes; none while every file fetched is kept.
    pub budget: Option<u64>,
    /// The bytes of the files kept now; none where the cache could not be read.
    pub held: Option<u64>,
    /// Why `held` is unknown; none when it is known.
    pub held_unreadable: Option<String>,
    /// The bytes `remove_fetched_files` would take now; none where the cache or the queue could not be read.
    pub removable: Option<u64>,
    /// The default budget is 2 GiB because the disk could not be read.
    pub volume_unreadable: bool,
    /// Why the files fetched last could not be kept out of backups; none once a fetched file is marked.
    pub backup_mark_failure: Option<String>,
    /// The files attached to items the copy holds, which stay on the device outside the budget; none from the start of a hydration until one completes, for a folder's copy, and where the cache could not be read.
    pub attachments: Option<Attachments>,
}

/// Why an attachment's bytes are not held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum NotHeldReason {
    /// No fetch of them has been asked for since they became an attachment.
    NotFetched,
    /// The volume had no room for them, or for an attachment before them in the same fetch.
    NoRoom,
    /// The server, or the link it gave, could not be reached, or the link stopped sending part way.
    Unreachable,
    /// The server asked for a wait longer than a fetch of attachments makes, before them or an attachment before them in the same fetch.
    RateLimited,
    /// The server holds no bytes by that hash.
    Absent,
    /// The fetch failed otherwise.
    Failed,
    /// The edge is held but its file item is not.
    NotInCopy,
}

/// The attachments not held for one reason.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NotHeld {
    pub reason: NotHeldReason,
    pub attachments: u64,
    /// The bytes they state, counted once for files that share them.
    pub bytes: u64,
    /// How many of them state no size, so add nothing to `bytes`.
    pub unstated: u64,
}

/// The files attached to items the copy holds.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Attachments {
    /// The file items whose bytes the cache holds whole.
    pub held: u64,
    /// Their bytes, counted once for files that share them.
    pub held_bytes: u64,
    /// The bytes of partial files of attachments.
    pub partial_bytes: u64,
    /// The attachments whose bytes the cache does not hold whole.
    pub not_held: u64,
    /// The bytes they state, counted once for files that share them.
    pub not_held_bytes: u64,
    pub not_held_by_reason: Vec<NotHeld>,
}

/// What a fetch of the attachments did.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct KeptFetch {
    /// The files whose bytes it fetched, counted once for files that share them.
    pub fetched: u64,
    pub fetched_bytes: u64,
    /// The attachments after it, as the state report gives them.
    pub attachments: Option<Attachments>,
}

#[derive(Debug, Clone, uniffi::Record)]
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
    pub items: u64,
    /// While a hydration fills the copy, how many items its slice held on the server when it started; none where the server did not count them.
    pub items_expected: Option<u64>,
    /// While a hydration fills the copy, how many rows its listings have brought, the figure to set against `items_expected`.
    pub items_listed: Option<u64>,
    pub edges: u64,
    /// Moves each time a refresh changes the catalog; none where the copy has never held one.
    pub catalog_version: Option<u64>,
    /// When the copy last finished a pull from the server without error, an RFC 3339 UTC timestamp; none where it has not since the store was made or a hydration last cleared it.
    pub synced_at: Option<String>,
    pub file_cache: FileCache,
}

/// A field of an item type, or a property of an edge type.
#[derive(Debug, Clone, uniffi::Record)]
pub struct TypeField {
    pub name: String,
    /// The field's own type, such as `string` or `thumbnail`.
    pub field_type: String,
    pub required: bool,
    /// The name an app shows for the field: the nearest one its type's chain names, else one made from its name, such as `Due At` for `due_at`.
    pub label: String,
    pub description: Option<String>,
    /// The type that declares it: the type itself, or the nearest one it inherits the field from.
    pub declared_by: String,
    /// The definition whole, as the server answers it.
    pub definition: JsonObject,
}

/// Where a type came from: `Unknown` where the copy cannot tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TypeOrigin {
    Platform,
    Registered,
    Plugin,
    Unknown,
}

/// The plugin that installed a type.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TypePlugin {
    pub name: String,
    pub version: String,
}

/// An item type as the copy holds it, with the fields it inherits.
#[derive(Debug, Clone, uniffi::Record)]
pub struct ItemType {
    pub id: String,
    pub label: Option<String>,
    /// The name an app shows for more than one item of the type, such as `People`: the type's own, else one made from its label.
    pub plural: String,
    pub description: Option<String>,
    pub parent: Option<String>,
    pub version: i64,
    /// The `revision` the server last answered for the type, to send back as the `revision` of a `PUT` or `DELETE /types/{id}` (`types/revision-put-current`).
    /// It changes when the copy syncs a changed type. `nil` where the catalog carries none, such as a type Marfa ships.
    pub revision: Option<String>,
    pub fields: Vec<TypeField>,
    /// Each table the type declares or inherits, by name.
    pub tables: JsonObject,
    pub title_field: Option<String>,
    pub body_field: Option<String>,
    /// False where an item's body does not name it, such as a highlight's passage (`types/item-name-fields`).
    pub name_from_body: bool,
    /// The Iconify icon ID, `<set>:<name>`, such as `lucide:book-open`.
    pub icon: Option<String>,
    pub link_field: Option<String>,
    pub roles: Vec<String>,
    /// The resolved feed expiry window in days. `nil` when the type has no window.
    pub feed_days: Option<i64>,
    /// Where the type came from.
    pub origin: TypeOrigin,
    /// The plugin that installed the type, `nil` for any other origin.
    pub plugin: Option<TypePlugin>,
    /// Whether a person can create items of the type.
    /// `false` for a `system.*` or `app.*` type and for one connectors hold read only; it restricts no write and says nothing of what this credential may write.
    pub creatable: bool,
}

/// One end of an edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum EdgeEnd {
    From,
    To,
}

/// Which end of an edge has the file that writes it in a folder, or neither.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum EdgeWrittenFrom {
    From,
    To,
    None,
}

/// An edge type as the copy holds it.
#[derive(Debug, Clone, uniffi::Record)]
pub struct EdgeType {
    pub id: String,
    /// The name shown on the source end.
    pub label: String,
    /// The name shown on the target end.
    pub reverse_label: String,
    pub description: Option<String>,
    pub cardinality: String,
    /// The name the edge goes by read from its to item.
    pub reverse_name: Option<String>,
    pub written_from: EdgeWrittenFrom,
    pub from_type_constraints: Vec<String>,
    pub to_type_constraints: Vec<String>,
    pub cascade_on_delete: String,
    pub properties: Vec<TypeField>,
    pub shipped: bool,
    /// Whether the server refuses an edge of this type that closes a cycle through other edges of the type.
    pub acyclic: bool,
    /// Whether the server refuses a source its own target constraints admit.
    pub flat: bool,
}

/// A server's two catalogs as it lists them now.
#[derive(Debug, Clone, uniffi::Record)]
pub struct ServerCatalog {
    /// By id.
    pub item_types: Vec<ItemType>,
    /// By id.
    pub edge_types: Vec<EdgeType>,
}

/// The kinds of write a queue holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum WriteKind {
    CreateItem,
    UpdateItem,
    DeleteItem,
    TrashNamedItem,
    RestoreItem,
    TransitionItem,
    CreateEdge,
    UpdateEdge,
    DeleteEdge,
    ReplaceTags,
    AddTag,
    RemoveTag,
    WriteExtension,
    DeleteExtension,
    UploadBlob,
    WriteRows,
    UndoRows,
}

/// Why a `blocked` write has stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum BlockedReason {
    CredentialRefused,
    KeySpent,
    AncestorUnavailable,
    ConflictUnresolved,
    /// The write keeps meeting an environmental failure while the server answers other writes.
    FailingAlone,
    /// The write was queued against an instance other than the one the copy has been built from since, and is sent only once released.
    InstanceChanged,
    /// The write was carried from a store set aside where a record that decides how it is sent could not be read, and is sent only once released.
    RecordUnread,
    /// The device queued the write to put back what it held that a server restored to an earlier point no longer holds, and it is sent only once released.
    ServerRestored,
}

/// Which handle this process holds on the store.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Handle {
    Writer,
    Reader,
}

/// What the server made of a write: one of six, and absent while the write is unanswered.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum Verdict {
    Accepted,
    /// The server applied the write over changes made since, field by field.
    Merged {
        fields: Vec<String>,
    },
    /// Only item conflicts have a sibling; row conflicts name the replaced cells.
    Conflicted {
        sibling_id: Option<String>,
        fields: Vec<String>,
        conflicts: Vec<RowConflict>,
    },
    /// The refusal read into its parts.
    Refused {
        refusal: Refusal,
    },
    /// Stopped until something outside the queue changes.
    /// A write held behind another that has no answer yet is not blocked: it has no verdict, and its `waiting` says so.
    Blocked {
        reason: BlockedReason,
        refusal: Option<Refusal>,
    },
    /// Refused until the ceiling; released by id.
    /// The row's `answer` holds the last answer it got.
    Dead,
}

/// Why the server, or the drain for a write it never sent, refused a write.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Refusal {
    /// The server's code verbatim, or the sentence naming the write this one waited on where that write was refused.
    pub reason: String,
    /// The code in the server's envelope, where the server refused it.
    pub code: Option<String>,
    pub message: Option<String>,
    /// Each fault the server named in `details.errors`, by its `path`, and why.
    pub fields: Vec<FieldRefusal>,
    /// The row the write named is in the bin, and can be restored.
    pub trashed: bool,
    /// The permission the credential's key lacks, where the refusal names one.
    pub grant: Option<MissingGrant>,
    /// An unsent write exceeded the server's request limit.
    pub request_limit: Option<RequestLimit>,
}

/// An unsent write's request size and the server's limit, in bytes.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RequestLimit {
    /// The bytes of the write's request body.
    pub size: u64,
    /// The most bytes the server takes in one request.
    pub limit: u64,
}

/// A cell of a row that a row write replaced without the copy having shown it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RowConflict {
    pub row: String,
    pub column: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FieldRefusal {
    pub field: String,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MissingGrant {
    pub kind: GrantKind,
    /// The type or edge type id, or the extension namespace.
    pub name: String,
    pub level: GrantLevel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum GrantKind {
    Type,
    EdgeType,
    Extension,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum GrantLevel {
    Read,
    Write,
}

/// A create, before it is queued.
///
/// The tags are queued as writes of their own. Where `source_id` names a
/// row the server already holds, the create lands on it, and `base_version`
/// makes that conditional on the version it was read at.
///
/// With no `tier`, the copy uses its slice's tier, `library` in a slice of
/// both tiers, or `library` before its first hydration, and sends that tier
/// explicitly, unless the next paragraph applies.
///
/// Where `source` and `source_id` name an item the copy holds, or the
/// server's answer to a lookup of that natural key does not say that no row
/// holds it, a create with no `tier` is sent with no tier: a row keeps its
/// own, and a new row takes the key's default.
///
/// A create outside the slice is held as a pin.
#[derive(Debug, Clone, uniffi::Record)]
pub struct Draft {
    pub r#type: String,
    #[uniffi(default)]
    pub properties: JsonObject,
    /// Each queued as a write of its own, waiting on the create.
    #[uniffi(default = [])]
    pub tags: Vec<String>,
    #[uniffi(default = None)]
    pub tier: Option<Tier>,
    /// The state to create it in; none is active. `revoked` is refused.
    #[uniffi(default = None)]
    pub state: Option<ItemState>,
    #[uniffi(default = None)]
    pub id: Option<String>,
    #[uniffi(default = None)]
    pub source: Option<String>,
    #[uniffi(default = None)]
    pub source_id: Option<String>,
    #[uniffi(default = None)]
    pub occurred_at: Option<String>,
    /// Where it was captured, in degrees. Both or neither.
    #[uniffi(default = None)]
    pub capture_latitude: Option<f64>,
    #[uniffi(default = None)]
    pub capture_longitude: Option<f64>,
    /// Edge type to the ids of the items it points at.
    /// They are queued and sent with the create as one write: if the server refuses any, it makes none and the create stays in the queue as refused.
    /// Where `source_id` names an item the server holds, each list replaces the item's edges of its type, but an edge that the copy did not show when the create was queued stays. Of a type that lets an item hold one edge, such an edge makes the server refuse the create with `version_conflict`.
    #[uniffi(default)]
    pub edges: HashMap<String, Vec<String>>,
    /// The version this create is conditional on, where its natural key resolves a row the server holds.
    #[uniffi(default = None)]
    pub base_version: Option<i64>,
}

/// A change to an item, and the version it was read at.
///
/// A type or a tier the item already has moves nothing and is not sent. A
/// `type` the copy's catalog does not hold is refused `UnknownType` before
/// anything is queued.
#[derive(Debug, Clone, uniffi::Record)]
pub struct Edit {
    /// Whole field values; a device never merges inside a field.
    /// Unless `replace_properties` is set, each property given replaces its value and the rest stay, and a `null` clears nothing: the server drops it, and so does the copy, so the property keeps its value. To remove a property, name it in `clear_properties`.
    #[uniffi(default)]
    pub properties: JsonObject,
    /// The properties are the item's whole properties: one left out is cleared.
    /// Sent at a version older than the one the copy holds, through `update_item_as_read`, it is merged as a merge is.
    #[uniffi(default = false)]
    pub replace_properties: bool,
    /// Properties to remove from the item.
    /// Every other property stays as the row holds it, one the app cannot read included, so a removal needs no `replace_properties`. A name the item lacks is not an error; one also in `properties`, or a field the type requires, is refused before anything is queued.
    #[uniffi(default)]
    pub clear_properties: Vec<String>,
    /// The version the change was made against.
    pub base_version: i64,
    /// The natural key to move the row to.
    #[uniffi(default = None)]
    pub source_id: Option<String>,
    /// The type to move the row to, sent as the server's retype.
    /// The properties it ends up with are held to that type.
    #[uniffi(default = None)]
    pub r#type: Option<String>,
    /// The tier to move the row to.
    #[uniffi(default = None)]
    pub tier: Option<Tier>,
    /// When the item's content happened.
    #[uniffi(default = None)]
    pub occurred_at: Option<String>,
    /// Gives the item no time of its own again, so it is its creation time.
    /// Refused beside `occurred_at`.
    #[uniffi(default = false)]
    pub clear_occurred_at: bool,
    /// The server refuses the change, merging none of it, where the item has moved past `base_version`: the queued write is refused with the reason `version_conflict`, and the copy shows the item as the server holds it.
    /// A `base_version` older than the copy holds throws `Validation` with `version_conflict` and queues nothing, except `0` read behind this copy's own create that the server has yet to answer.
    #[uniffi(default = false)]
    pub exact: bool,
}

/// An edge, before it is queued.
#[derive(Debug, Clone, uniffi::Record)]
pub struct EdgeDraft {
    pub from_id: String,
    pub to_id: String,
    pub edge_type: String,
    #[uniffi(default)]
    pub properties: JsonObject,
    #[uniffi(default = None)]
    pub id: Option<String>,
}

/// A change to an edge's properties, a move of one of its ends, or both, and the version it was read at.
#[derive(Debug, Clone, uniffi::Record)]
pub struct EdgeEdit {
    /// Each property given replaces its whole value; every other one stays as it is.
    #[uniffi(default)]
    pub properties: JsonObject,
    pub base_version: i64,
    #[uniffi(default = None)]
    pub moves: Option<EdgeMove>,
}

/// The end an edge edit moves, and the item it moves it to.
#[derive(Debug, Clone, uniffi::Record)]
pub struct EdgeMove {
    pub end: EdgeEnd,
    pub to: String,
}

/// One queued write and what became of it.
#[derive(Debug, Clone, uniffi::Record)]
pub struct QueuedWrite {
    pub id: String,
    pub kind: WriteKind,
    pub item_id: Option<String>,
    pub to_id: Option<String>,
    pub edge_id: Option<String>,
    pub namespace: Option<String>,
    pub tag: Option<String>,
    /// The blob an upload carries, by its hash.
    pub blob: Option<String>,
    pub base_version: Option<i64>,
    pub idempotency_key: String,
    /// The writes this one cannot go without, and is refused with.
    pub depends_on: Vec<String>,
    /// The write ahead of this one to the same item or edge, which it goes out after and is not refused with.
    pub follows: Option<String>,
    /// None while the server has not answered it.
    pub verdict: Option<Verdict>,
    /// Held behind a write that has no answer yet: `depends_on` and `follows` say which.
    pub waiting: bool,
    /// The body the write sends, or sent: a refused write's content stays readable here until it is discarded.
    pub body: JsonObject,
    /// The server's answer, whole, as it arrived: the JSON it held, or, for an answer that was not JSON, its text as a string.
    pub answer: Option<JsonValue>,
    pub refusals: i64,
    /// The drains in a row in which the write met an environmental failure.
    pub environmental_streak: i64,
    /// What the write last met when the failure was environmental.
    pub last_failure: Option<LastFailure>,
    /// The write's queue number, given when it was queued: higher than that of every write the store queued before it, never given twice and never changed.
    /// Not the order writes are sent in, which a hydration changes when it puts kept row writes first.
    pub seq: i64,
    pub queued_at: String,
    pub answered_at: Option<String>,
    /// The highest `seq` the store had given when the answer was stored, so a write was queued before the answer when its `seq` is no higher.
    /// `None` while unanswered, and for an answer stored before it was kept.
    pub answered_after_seq: Option<i64>,
}

/// What a write met that was no answer to it: the HTTP status, absent where nothing answered, and the start of the answer's body when it is text.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LastFailure {
    pub status: Option<u16>,
    pub text: Option<String>,
}

/// How a file is attached.
/// Every field has a default: the MIME type from the file's extension, the title from its name, the type from the MIME type.
#[derive(Debug, Clone, Default, uniffi::Record)]
pub struct Attachment {
    #[uniffi(default = None)]
    pub mime_type: Option<String>,
    #[uniffi(default = None)]
    pub title: Option<String>,
    #[uniffi(default = None)]
    pub r#type: Option<String>,
    #[uniffi(default = None)]
    pub tier: Option<Tier>,
}

/// The three writes an attachment is, in the order they go out, and the text that embeds the file in the item's body.
#[derive(Debug, Clone, uniffi::Record)]
pub struct Attached {
    pub upload: QueuedWrite,
    pub item: QueuedWrite,
    pub edge: QueuedWrite,
    /// `![[title]]`, which reads back as the item's `references` edge to the file once written into the item's body; none where its title cannot name it alone in an embed.
    pub embed: Option<String>,
}

/// The two writes a file added on its own is, in the order they go out.
#[derive(Debug, Clone, uniffi::Record)]
pub struct Added {
    pub upload: QueuedWrite,
    pub item: QueuedWrite,
}

/// What a link or an embed in an item's body names.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum BodyTarget {
    /// The item it names; for an embed, the file item with the bytes.
    Item { id: String },
    /// Not yet looked up on the server.
    Pending,
    /// Names no item.
    Missing,
    /// Names more than one item.
    Ambiguous,
    /// The edge's write, or the server's lookup, was refused, for `reason`.
    Refused { reason: String },
}

/// A link or an embed as the body carries it, and what it names.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct BodyName {
    /// As typed: `[[Note|shown]]`, `![[photo.png]]`.
    pub text: String,
    /// What it is read as: the name before any `|` or `#`, or the embed's path or name.
    pub name: String,
    pub target: BodyTarget,
}

/// The links in an item's body, and its embeds of files, in body order.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct BodyLinks {
    pub links: Vec<BodyName>,
    pub embeds: Vec<BodyName>,
}

/// A link in a text, as `link_parts` reads it.
/// Every position is a range of UTF-16 code units in the text, as `NSString` and TextKit count them.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LinkParts {
    /// As it appears in the text, brackets included.
    pub text: String,
    pub start: u64,
    pub end: u64,
    /// The text between the brackets, trimmed, with an escaped pipe in a table cell read as the bar: what the link is bound by and what `link_candidates` takes.
    pub target: String,
    /// What the link names. Empty for a link to a heading of the same text.
    pub name: LinkPart,
    pub heading: Option<LinkPart>,
    /// The row a `#^` names, in place of a heading.
    pub row: Option<LinkPart>,
    pub alias: Option<LinkPart>,
}

/// One part of a link, trimmed, and where it sits in the text.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LinkPart {
    pub text: String,
    pub start: u64,
    pub end: u64,
}

/// Whether a link names one item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum LinkState {
    /// Saving the link in the item's body would make its edge to `item`.
    Bound,
    /// More than one item the copy holds answers to it.
    Ambiguous,
    /// No item, or one the copy cannot tell is the only one, since it holds a slice: the server's lookup decides.
    Unresolved,
}

/// The items a link could name, from the copy alone.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LinkCandidates {
    /// The link's text between its brackets, as asked.
    pub target: String,
    pub state: LinkState,
    /// The item it names, where `state` is `Bound`.
    pub item: Option<String>,
    /// Every item outside the bin the copy holds that answers to the link's name, by id, title or file path, without regard to case or Unicode form; and the bound item.
    pub candidates: Vec<String>,
}

/// What became of one write a drain answered, sent or not.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DrainVerdict {
    pub id: String,
    pub kind: WriteKind,
    /// An edge write's source; otherwise the item written to.
    pub item_id: Option<String>,
    pub edge_id: Option<String>,
    pub verdict: Option<Verdict>,
    pub refusals: i64,
    /// The server answered from its record of this idempotency key rather than writing again.
    pub replayed: bool,
}

/// What a drain did.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DrainReport {
    /// Writes the server answered this drain, whatever it answered.
    pub answered: u64,
    pub held: u64,
    /// Writes it could not deliver, each still waiting, uncounted, for the next drain.
    pub undelivered: u64,
    /// Writes it gave a verdict without sending them: refused for a write they waited on or for bytes no longer held, or settled by another write's answer.
    pub unsent: u64,
    /// Writes whose request could not be made: each is counted against its write and waits for the next drain, or is dead at the ceiling.
    /// The writes a refused credential parks are counted in `stopped`.
    pub unmade: u64,
    /// Why the drain ended before the queue was through: the server could not be reached, failed, or asked to be left alone for a while.
    pub unavailable: Option<String>,
    pub verdicts: Vec<DrainVerdict>,
    /// Why the drain stopped: the server refused the credential, and every write waits until it is replaced.
    pub stopped: Option<String>,
    /// The sources the server said this credential's key does not claim, where a create naming one was refused for it: every create naming one is blocked `credential_refused` until the key claims it.
    pub unclaimed_sources: Vec<String>,
    pub retry_after_seconds: Option<u64>,
}

/// A server's answer, without the device's interpretation.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ServerAnswer {
    pub status: u16,
    pub code: Option<String>,
    pub details: Option<JsonValue>,
    /// The server's `X-Request-ID`, which a report of a problem can quote.
    pub request_id: Option<String>,
}

/// Every variant carries `message`, the core's own sentence for it, because UniFFI renders an error's description by reflection otherwise.
#[derive(Debug, Clone, PartialEq, uniffi::Error)]
pub enum MarfaError {
    NotFound {
        code: String,
        message: String,
        /// What a server sent, present only where one answered.
        server: Option<ServerAnswer>,
    },
    Unauthorized {
        code: String,
        message: String,
        server: Option<ServerAnswer>,
    },
    Forbidden {
        code: String,
        message: String,
        server: Option<ServerAnswer>,
    },
    Validation {
        code: String,
        message: String,
        /// The copy's own details; a server's details belong in `server`.
        details: Option<JsonValue>,
        server: Option<ServerAnswer>,
    },
    UnknownType {
        message: String,
        server: Option<ServerAnswer>,
    },
    RateLimited {
        code: String,
        message: String,
        retry_after_seconds: Option<u64>,
        server: Option<ServerAnswer>,
    },
    Server {
        status: u16,
        code: String,
        message: String,
        details: Option<JsonValue>,
        server: Option<ServerAnswer>,
    },
    Io {
        message: String,
    },
    Network {
        message: String,
    },
    /// Something in front of the server answered `status` naming no contract: taken as the network failing, never as the server's word.
    Unnamed {
        status: u16,
        message: String,
        server: Option<ServerAnswer>,
    },
    Decoding {
        message: String,
    },
    Store {
        message: String,
    },
    StoreBusy {
        message: String,
    },
    Redirected {
        origin: String,
        status: u16,
        location: Option<String>,
        message: String,
        server: Option<ServerAnswer>,
    },
    StorageFull {
        message: String,
    },
    SignedOut {
        origin: String,
        message: String,
    },
    NoKeychain {
        message: String,
    },
    NoServer {
        message: String,
    },
    NoCursor {
        message: String,
    },
    HydrationIncomplete {
        message: String,
    },
    /// The copy has never held the type catalog: a hydration reads it.
    NoCatalog {
        message: String,
    },
    /// A store another build made.
    WrongSchema {
        path: String,
        reason: String,
        /// Writes still waiting to be sent, which only the build that made the store can send; `None` where its queue cannot be read.
        unsent: Option<u64>,
        message: String,
    },
    ReadingHandle {
        message: String,
    },
    /// A store SQLite cannot read, or one whose set-aside stopped part way: `setAsideDamaged` keeps it and carries the writes it can read.
    StoreDamaged {
        /// Empty where the damage was met part way through a call, which does not know the store's path: `checkStore` names it.
        path: String,
        reason: String,
        /// Writes in its queue the server has not taken; `None` where the queue cannot be read whole.
        unsent: Option<u64>,
        /// True while set-aside recovery blocks removal or replacement.
        set_aside_stopped: bool,
        message: String,
    },
    /// A removal of a store was refused, leaving it as it was, because the writes it holds that the server has not taken are not those its confirmation was given with.
    /// An app reads them again with `readUnsent`, shows them to the person and asks again.
    UnsentDiffers {
        path: String,
        /// How many such writes the store holds; `None` where they cannot be read.
        unsent: Option<u64>,
        message: String,
    },
    /// The copy can no longer be kept current from its cursor: a hydration is owed, and the queue survives it.
    CopyExpired {
        reason: String,
        message: String,
        /// What a server sent, where its answer ended the copy.
        server: Option<ServerAnswer>,
    },
    StreamIncomplete {
        reason: String,
        message: String,
        server: Option<ServerAnswer>,
    },
    WrongServer {
        expected: String,
        got: String,
        message: String,
    },
    /// The item is whole and its bytes are not here, nor can they be fetched.
    BytesAbsent {
        hash: String,
        reason: String,
        message: String,
    },
    /// The volume holding the file cache has less room than a fetch still has to receive.
    NoRoom {
        hash: String,
        size: u64,
        free: u64,
        message: String,
    },
    /// The server speaks a contract this build was not made for, and its answer was not read.
    ContractMismatch {
        /// The contract the answer named, or none where a success named none.
        served: Option<String>,
        expected: u64,
        status: Option<u16>,
        /// The answer was to a write, which may have taken effect.
        write_sent: bool,
        message: String,
        /// The answer's status, where it was read; its body was not.
        server: Option<ServerAnswer>,
    },
    /// The server's root names a release older than this build supports.
    ServerTooOld {
        /// The release the server's root names.
        served: String,
        /// The oldest release this build works with.
        oldest: String,
        message: String,
    },
    /// The `Stop` the call was given was raised before it finished.
    Canceled {
        message: String,
    },
    /// A folder's first sync waits for confirmation, so the call that would write or send for it was refused.
    FirstSyncWaiting {
        message: String,
    },
    /// A directory's sync is paused, so the call that would read the server's side or write either side was refused until `Folders.resume`.
    SyncPaused {
        message: String,
    },
    /// The app's `CredentialRenewer` threw `Refused`: the renewal failed for `reason` and the sign-in still stands, which is neither the app's own bad arguments nor a network failure.
    /// Queued writes stay queued and the next refusal asks the renewer again. `message` is the renewer's own text, for logs.
    RenewalRefused {
        reason: RenewalFailure,
        message: String,
    },
    Invalid {
        message: String,
    },
    /// The working copy lacks the edges or items needed for a link count.
    NotAnswerable {
        message: String,
    },
    /// The core panicked, or a listener it called did, and it caught the panic.
    /// A fault in the core, never the caller's input.
    Fault {
        message: String,
    },
}

// unguarded: names the variant it is called on.
#[uniffi::export]
impl MarfaError {
    /// The classification shared with the command line and Node binding.
    pub fn code(&self) -> String {
        let kind = match self {
            MarfaError::NotFound { .. } => marfa_core::CoreErrorKind::NotFound,
            MarfaError::Unauthorized { .. } => marfa_core::CoreErrorKind::Unauthorized,
            MarfaError::Forbidden { .. } => marfa_core::CoreErrorKind::Forbidden,
            MarfaError::Validation { .. } => marfa_core::CoreErrorKind::Validation,
            MarfaError::UnknownType { .. } => marfa_core::CoreErrorKind::UnknownType,
            MarfaError::RateLimited { .. } => marfa_core::CoreErrorKind::RateLimited,
            MarfaError::Server { .. } => marfa_core::CoreErrorKind::Server,
            MarfaError::Io { .. } => marfa_core::CoreErrorKind::Io,
            MarfaError::Network { .. } => marfa_core::CoreErrorKind::Network,
            MarfaError::Unnamed { .. } => marfa_core::CoreErrorKind::Unnamed,
            MarfaError::Decoding { .. } => marfa_core::CoreErrorKind::Decoding,
            MarfaError::Store { .. } => marfa_core::CoreErrorKind::Store,
            MarfaError::StoreBusy { .. } => marfa_core::CoreErrorKind::StoreBusy,
            MarfaError::StorageFull { .. } => marfa_core::CoreErrorKind::StorageFull,
            MarfaError::SignedOut { .. } => marfa_core::CoreErrorKind::SignedOut,
            MarfaError::NoKeychain { .. } => marfa_core::CoreErrorKind::NoKeychain,
            MarfaError::Redirected { .. } => marfa_core::CoreErrorKind::Redirected,
            MarfaError::NoServer { .. } => marfa_core::CoreErrorKind::NoServer,
            MarfaError::NoCursor { .. } => marfa_core::CoreErrorKind::NoCursor,
            MarfaError::HydrationIncomplete { .. } => {
                marfa_core::CoreErrorKind::HydrationIncomplete
            }
            MarfaError::NoCatalog { .. } => marfa_core::CoreErrorKind::NoCatalog,
            MarfaError::ReadingHandle { .. } => marfa_core::CoreErrorKind::ReadingHandle,
            MarfaError::WrongSchema { .. } => marfa_core::CoreErrorKind::WrongSchema,
            MarfaError::StoreDamaged { .. } => marfa_core::CoreErrorKind::StoreDamaged,
            MarfaError::UnsentDiffers { .. } => marfa_core::CoreErrorKind::UnsentDiffers,
            MarfaError::CopyExpired { .. } => marfa_core::CoreErrorKind::CopyExpired,
            MarfaError::StreamIncomplete { .. } => marfa_core::CoreErrorKind::StreamIncomplete,
            MarfaError::WrongServer { .. } => marfa_core::CoreErrorKind::WrongServer,
            MarfaError::BytesAbsent { .. } => marfa_core::CoreErrorKind::BytesAbsent,
            MarfaError::NoRoom { .. } => marfa_core::CoreErrorKind::NoRoom,
            MarfaError::ContractMismatch { .. } => marfa_core::CoreErrorKind::ContractMismatch,
            MarfaError::ServerTooOld { .. } => marfa_core::CoreErrorKind::ServerTooOld,
            MarfaError::Canceled { .. } => marfa_core::CoreErrorKind::Canceled,
            MarfaError::FirstSyncWaiting { .. } => marfa_core::CoreErrorKind::FirstSyncWaiting,
            MarfaError::SyncPaused { .. } => marfa_core::CoreErrorKind::SyncPaused,
            MarfaError::RenewalRefused { .. } => marfa_core::CoreErrorKind::RenewalRefused,
            MarfaError::Invalid { .. } => marfa_core::CoreErrorKind::Invalid,
            MarfaError::NotAnswerable { .. } => marfa_core::CoreErrorKind::NotAnswerable,
            MarfaError::Fault { .. } => marfa_core::CoreErrorKind::Fault,
        };
        kind.code().to_string()
    }
}

/// Where a blob's bytes are held.
/// No trim in this process takes them while this is held, so a caller that waits for it on another thread holds it until it has opened the path.
#[derive(uniffi::Object)]
pub struct BlobPath {
    inner: marfa_core::BlobPath,
}

// unguarded: converts a path the object holds.
#[uniffi::export]
impl BlobPath {
    pub fn path(&self) -> String {
        self.inner.path().to_string_lossy().into_owned()
    }
}

/// A local copy of a slice of one server.
/// Every method blocks; call from off the main thread.
#[derive(uniffi::Object)]
pub struct Core {
    inner: Arc<marfa_core::Core>,
}

/// An item's thumbnail: the image's type and its bytes.
#[derive(uniffi::Record)]
pub struct Thumbnail {
    pub mime_type: String,
    pub bytes: Vec<u8>,
}

/// What a held stream changed in the copy, what became of the server, or what became of the queue it drained then.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum Change {
    /// An event the stream applied, by the event's type, with the item or edge it was about.
    Applied {
        event: String,
        item_id: Option<String>,
        edge_id: Option<String>,
        cursor: String,
    },
    /// A stream it opened read a catalog that differs from the one held.
    CatalogChanged { cursor: String },
    /// No stream can be had, told once until one is had again.
    /// `reason` is the failure, such as the network failing, a rate limit, a failing server or a refusal naming no contract.
    ServerUnreachable { reason: MarfaError, cursor: String },
    /// A stream is had again.
    /// Where a drain has work queued, the follow drains once and tells `QueueDrained` or `QueueNotDrained`.
    ServerReachable { cursor: String },
    /// The queue was drained once a stream was had again, and what that drain did, as `drain` returns it.
    QueueDrained { report: DrainReport, cursor: String },
    /// The drain started once a stream was had again ended with `error`.
    /// The answers it had recorded stay recorded.
    QueueNotDrained { error: MarfaError, cursor: String },
    /// Told by a watch of a reading handle: another process saved to the store, which now has this data version.
    Saved { data_version: i64, cursor: String },
    /// Told by a watch, once, when what feeds it fails.
    /// A follow that failed holds no stream until the next hydration or catch-up; a reading handle's reads go on, and the first that works is told as `Saved`.
    WatchFailed { reason: MarfaError, cursor: String },
    /// The follow finished filling this table or found it over the cap.
    TableFilled {
        item_id: String,
        table: String,
        cursor: String,
    },
}

/// What an app hands `follow` or `watch`: told of each change as it lands, on a thread of the core's, and once when the stream ends, with the error that ended it or none where it was stopped.
#[uniffi::export(with_foreign)]
pub trait ChangeListener: Send + Sync {
    fn changed(&self, change: Change);
    fn ended(&self, error: Option<MarfaError>);
}

/// A held stream, a folder's watch, or a place in a store's watch, stopped by `stop` or by letting it go.
/// A follow ends within a quarter second of either; a folder's watch within about a second, or once the pass under way is done. `ended` is called once it has.
#[derive(uniffi::Object)]
pub struct Subscription {
    ending: Ending,
}

enum Ending {
    Flag(Arc<AtomicBool>),
    Listening(marfa_core::Listening),
}

impl Subscription {
    fn raising(stop: Arc<AtomicBool>) -> Arc<Subscription> {
        Arc::new(Subscription {
            ending: Ending::Flag(stop),
        })
    }
}

// unguarded: raises a flag or stops a place in a watch, and answers nothing.
#[uniffi::export]
impl Subscription {
    pub fn stop(&self) {
        match &self.ending {
            Ending::Flag(stop) => stop.store(true, Ordering::Relaxed),
            Ending::Listening(listening) => listening.stop(),
        }
    }
}

/// The thread holds the core, and with it the writer's claim on the store, so a subscription nobody holds any more must end it.
impl Drop for Subscription {
    fn drop(&mut self) {
        if let Ending::Flag(stop) = &self.ending {
            stop.store(true, Ordering::Relaxed);
        }
    }
}

/// Hands a watch's changes to an app's listener.
struct Telling(Arc<dyn ChangeListener>);

pub(crate) fn server_of(
    url: Option<String>,
    key: Option<String>,
) -> Result<Option<marfa_core::Server>, MarfaError> {
    match (url, key) {
        (Some(url), Some(key)) => Ok(Some(marfa_core::Server { url, key })),
        (None, None) => Ok(None),
        _ => Err(MarfaError::Invalid {
            message: "url and key go together".into(),
        }),
    }
}

impl Core {
    fn renewing(core: marfa_core::Core, renewal: Option<Arc<renewal::Renewal>>) -> Arc<Self> {
        if let Some(renewal) = renewal {
            core.renew_credential_with(renewal.renew());
        }
        Arc::new(Core {
            inner: Arc::new(core),
        })
    }
}

// unguarded: `follow` runs on a thread of its own, where the core ends a panic
// with a fault it hands to `ended`, and `held_handle` matches a value the core
// holds.
#[uniffi::export]
impl Core {
    /// Holds the event stream open on a thread of its own and applies each event as it arrives, telling `listener` of each change.
    /// On a copy never hydrated, or whose hydration was interrupted, it waits, asking the server nothing, until a hydration completes; an expired copy is refused. `told_unreachable` says the app was last told `ServerUnreachable` by a follow before this one, so this one tells `ServerReachable` when a stream first takes an event or goes live.
    /// Each time it tells `ServerReachable` with work queued for a drain, it drains once, after any drain under way, and tells `QueueDrained` or `QueueNotDrained`; `ended` follows that drain's end.
    pub fn follow(
        self: Arc<Self>,
        told_unreachable: bool,
        listener: Arc<dyn ChangeListener>,
    ) -> Arc<Subscription> {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        std::thread::spawn(move || {
            let ended = self.inner.follow(&flag, told_unreachable, |change| {
                listener.changed(change.into())
            });
            // Let go of the store before saying so: a listener that opens it
            // again on being told must find the writer's role free.
            drop(self);
            listener.ended(ended.err().map(Into::into));
        });
        Subscription::raising(stop)
    }

    /// Which handle this process holds: the one that may write, or a second opener that reads and refuses every write.
    /// Not named `handle`, which the generated Swift object already uses for its own pointer.
    pub fn held_handle(&self) -> Handle {
        match self.inner.handle() {
            marfa_core::Handle::Writer => Handle::Writer,
            marfa_core::Handle::Reader => Handle::Reader,
        }
    }
}

guarded! {
    #[uniffi::export]
    impl Core {
        /// Opens a store another process writes, to read it only: never the writer, never a write, and a path with no store is refused.
        #[uniffi::constructor]
        pub fn open_reader(path: String) -> Result<Arc<Self>, MarfaError> {
            Ok(Arc::new(Core {
                inner: Arc::new(marfa_core::Core::open_reader(path)?),
            }))
        }

        /// A number that moves each time another process saves to the store.
        pub fn data_version(&self) -> Result<i64, MarfaError> {
            Ok(self.inner.data_version()?)
        }

        /// Adds `listener` to this store's watch, and starts it if it was idle.
        /// However many listeners there are, one source runs: a writer with a
        /// server holds the event stream and tells what `follow` tells, and a
        /// reading handle tells `Saved` each time another process saves.
        ///
        /// A hydration or catch-up takes the stream for its duration and gives it
        /// back, and no listener is told of the gap.
        ///
        /// A listener hears what changes after it joins, and is first told the
        /// outage or failure that holds then.
        ///
        /// `told_unreachable` says the app was last told `ServerUnreachable` by an
        /// earlier watch, so it is told `ServerReachable` once the server is
        /// reached, and not `ServerUnreachable` again before.
        ///
        /// A request that reaches the server tells `ServerReachable` to a listener
        /// that was told it did not: the follow's, a hydration's or catch-up's that
        /// succeeded, or a drain's that answered a write.
        ///
        /// A follow that fails ends no listener: each is told `WatchFailed` once,
        /// and no stream is held until the next hydration or catch-up.
        ///
        /// The first stream the watch has after the server was lost, or after a
        /// drain left a write undelivered, is drained to once, and the drain is
        /// told as `follow` tells it.
        ///
        /// Throws `NoServer` for a writer with no server. `changed` must return
        /// promptly, and a hydration or catch-up called from inside it throws
        /// `Invalid`.
        pub fn watch(
            self: Arc<Self>,
            told_unreachable: bool,
            listener: Arc<dyn ChangeListener>,
        ) -> Result<Arc<Subscription>, MarfaError> {
            let listening = self
                .inner
                .watch(told_unreachable, Arc::new(Telling(listener)))?;
            Ok(Arc::new(Subscription {
                ending: Ending::Listening(listening),
            }))
        }

        /// Only the writer creates a missing store.
        /// Omit both `url` and `key` for offline use. With both set, `renewer` can refresh a key the server refuses.
        #[uniffi::constructor(default(renewer = None))]
        pub fn open(
            path: String,
            url: Option<String>,
            key: Option<String>,
            renewer: Option<Arc<dyn CredentialRenewer>>,
        ) -> Result<Arc<Self>, MarfaError> {
            let server = server_of(url, key)?;
            let renewal = renewal::Renewal::of(renewer, server.as_ref())?;
            Ok(Self::renewing(
                marfa_core::Core::open(path, server)?,
                renewal,
            ))
        }

        /// Replaces the store at `path` that `open` refuses with `WrongSchema` by an empty one, and opens it, taking `url`, `key` and `renewer` as `open` does.
        /// Refuses with `ReadingHandle` while another process writes the store, with `WrongSchema` and its `unsent` count while it holds a write the server has not taken, and with `Invalid` where `open` would not refuse it, leaving the store as it is. The new store keeps only the old store's file budget, so pins are lost: read it first.
        #[uniffi::constructor(default(renewer = None))]
        pub fn replace_refused(
            path: String,
            url: Option<String>,
            key: Option<String>,
            renewer: Option<Arc<dyn CredentialRenewer>>,
        ) -> Result<Arc<Self>, MarfaError> {
            let server = server_of(url, key)?;
            let renewal = renewal::Renewal::of(renewer, server.as_ref())?;
            Ok(Self::renewing(
                marfa_core::Core::replace_refused(path, server)?,
                renewal,
            ))
        }

        /// Replaces the local copy with the declared types at `tier`, one tier or `all` for both.
        /// `["*"]` alone is every type but the hidden ones (`system.*` and `app.*`); beside hidden types it adds them, and beside any other type it is refused `invalid`.
        pub fn hydrate(
            &self,
            types: Vec<String>,
            tier: SliceTier,
            stop: Option<Arc<Stop>>,
        ) -> Result<HydrateReport, MarfaError> {
            self.hydrate_with(types, tier, Vec::new(), false, stop)
        }

        /// A hydration that also holds every edge of `edge_types` the key reads,
        /// whichever ends the copy holds. `types` reads as in `hydrate`, so
        /// `["*"]` alone is every type but the hidden ones.
        ///
        /// With `in_place_only`, it fills only a stale copy, and only in place.
        ///
        /// Where the instance, the key's reach or the slice has changed, the server
        /// was restored to an earlier point, or the copy is not stale, it is
        /// refused `copy_expired` before it changes anything, and the copy, its
        /// queue and its files stay as they were.
        ///
        /// The refusal's reason is `instance_changed`, `reach_changed`,
        /// `slice_changed`, `head_past_log` or `not_stale`.
        ///
        /// Where the server refuses the credential or the reach, the stale copy
        /// still ends, keeping its queue, which can also carry `reach_changed`.
        ///
        /// Read `status().hydration` before offering to keep the copy stale, since
        /// a refused fill leaves a stale copy `stale` and an ended copy is
        /// `expired`.
        #[uniffi::method(default(in_place_only = false))]
        pub fn hydrate_with(
            &self,
            types: Vec<String>,
            tier: SliceTier,
            edge_types: Vec<String>,
            in_place_only: bool,
            stop: Option<Arc<Stop>>,
        ) -> Result<HydrateReport, MarfaError> {
            let stop = flag_of(stop);
            Ok(if in_place_only {
                self.inner
                    .hydrate_in_place_only(&types, tier.into(), &edge_types, &stop)?
            } else {
                self.inner
                    .hydrate_until(&types, tier.into(), &edge_types, &stop)?
            }
            .into())
        }

        /// Fills the copy again in place over the slice it holds, as an app's "Download Again" does, keeping its queue, its files and its pins.
        ///
        /// It reads what it is judged by from the server first, so a server that cannot be reached or refuses it leaves a current copy as it was. From then on the copy answers marked stale until a fill completes, through a stop or a lost connection, and the next `refill` or `hydrate` carries on. A server that refuses the credential or the reach meanwhile expires the copy.
        ///
        /// It never clears the copy: where only that would do, it is refused `copy_expired` with the reason `instance_changed`, `reach_changed` or `head_past_log`.
        /// A copy that has no whole slice to fill again is refused as `catch_up` is: hydrate it.
        pub fn refill(&self, stop: Option<Arc<Stop>>) -> Result<HydrateReport, MarfaError> {
            Ok(self.inner.refill(&flag_of(stop))?.into())
        }

        /// Declares the types this app saves, each an object with its `id`, its `fields` and whatever else a type carries.
        /// An app declares only types under `app.`. The call is the app's whole set and replaces every earlier declaration. A set that names a type outside `app.`, or one id twice, throws `Invalid`.
        pub fn declare_types(&self, types: Vec<JsonObject>) -> Result<(), MarfaError> {
            let parsed = types
                .into_iter()
                .map(|declaration| declaration.into_map().map(serde_json::Value::Object))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(self.inner.declare_types(&parsed)?)
        }

        /// The declarations this copy holds, with the empty `fields` and the `version` a registration needs filled in where the app left them out.
        pub fn declared_types(&self) -> Result<Vec<JsonObject>, MarfaError> {
            self.inner
                .declared_types()?
                .into_iter()
                .map(|declaration| match declaration {
                    serde_json::Value::Object(map) => Ok(map.into()),
                    other => Err(MarfaError::Store {
                        message: format!("a declared type is not an object: {other}"),
                    }),
                })
                .collect()
        }

        /// Holds one row by id whatever the slice says of it, read now.
        /// An item in the bin throws `NotFound` with the code `trashed`.
        pub fn pin(&self, id: String) -> Result<PinReport, MarfaError> {
            Ok(PinReport {
                pinned: true,
                was_pinned: self.inner.pin(&id)?,
            })
        }

        /// Stops holding a row by id; one the slice does not take goes, unless writes to it still wait.
        pub fn unpin(&self, id: String) -> Result<PinReport, MarfaError> {
            Ok(PinReport {
                pinned: false,
                was_pinned: self.inner.unpin(&id)?,
            })
        }

        pub fn catch_up(&self, stop: Option<Arc<Stop>>) -> Result<CatchUpReport, CatchUpError> {
            let report = self.inner.catch_up_until(&flag_of(stop))?;
            Ok(CatchUpReport {
                applied: report.applied,
                skipped: report.skipped,
                read_only_held: report.read_only_held,
                cursor: report.cursor,
                catalog_changed: report.catalog_changed,
                tables: report.tables.into(),
                changed_tables: report.changed_tables.into_iter().map(Into::into).collect(),
            })
        }

        /// Without a `sort` the list is newest created first, oldest changed first where `updated_after` is set, or newest binned first for the bin alone.
        pub fn list(&self, filters: ListFilters, sort: Option<Sort>) -> Result<Listing, MarfaError> {
            let filters = filters.into();
            let sort = sort.and_then(|sort| sort.named(&filters));
            Ok(listing(self.inner.list_kept(&filters, sort)?))
        }

        /// The IDs `list` answers for the same filters and sort, in its order, without reading any item's properties or body. Read the rows on screen with `get`.
        pub fn list_ids(
            &self,
            filters: ListFilters,
            sort: Option<Sort>,
        ) -> Result<IdListing, MarfaError> {
            let filters = filters.into();
            let sort = sort.and_then(|sort| sort.named(&filters));
            let listed = self.inner.list_ids(&filters, sort)?;
            Ok(IdListing {
                ids: listed.rows,
                completeness: listed.completeness.into(),
            })
        }

        /// Which of `ids` `list_ids` answers for the same filters and sort, in its order. More than 1,000 are refused. An ID the copy does not hold is left out.
        pub fn list_ids_among(
            &self,
            ids: Vec<String>,
            filters: ListFilters,
            sort: Option<Sort>,
        ) -> Result<ListedAmong, MarfaError> {
            let filters = filters.into();
            let sort = sort.and_then(|sort| sort.named(&filters));
            let listed = self.inner.list_ids_among(&ids, &filters, sort)?;
            Ok(ListedAmong {
                ids: listed.ids,
                everything: listed.everything,
                completeness: listed.completeness.into(),
            })
        }

        /// Every tag on an active item the copy lists, with its item count, most carried first and then by tag, as the server's tag list answers. Hidden types are left out.
        pub fn list_tags(&self) -> Result<TagListing, MarfaError> {
            let listed = self.inner.list_tags()?;
            Ok(TagListing {
                tags: listed
                    .rows
                    .into_iter()
                    .map(|tag| TagCount {
                        tag: tag.tag,
                        count: tag.count,
                    })
                    .collect(),
                completeness: listed.completeness.into(),
            })
        }

        pub fn get(&self, id: String) -> Result<Option<Item>, MarfaError> {
            Ok(self
                .inner
                .get_kept(&id)?
                .map(|(held, shown)| item(held, shown)))
        }

        pub fn edges_from(&self, id: String) -> Result<Vec<Edge>, MarfaError> {
            Ok(self
                .inner
                .edges_from_kept(&id)?
                .into_iter()
                .map(|(held, why)| edge(held, why))
                .collect())
        }

        pub fn edges_to(&self, id: String) -> Result<Vec<Edge>, MarfaError> {
            Ok(self
                .inner
                .edges_to_kept(&id)?
                .into_iter()
                .map(|(held, why)| edge(held, why))
                .collect())
        }

        /// The edges from an item whose type is one of `types`, oldest created first.
        /// `limit` none answers them all, and `0` answers only `total`. `after` is a `next_cursor` this read gave. An empty `types` or a malformed cursor throws `Invalid`.
        pub fn edges_from_of_types(
            &self,
            id: String,
            types: Vec<String>,
            limit: Option<u32>,
            after: Option<String>,
        ) -> Result<EdgePage, MarfaError> {
            let page = self.inner.edges_of_types_kept(
                marfa_core::End::From,
                &id,
                &types,
                limit.map(|limit| limit as usize),
                after.as_deref(),
            )?;
            Ok(edge_page(page))
        }

        /// The edges to an item whose type is one of `types`, as `edges_from_of_types` answers.
        pub fn edges_to_of_types(
            &self,
            id: String,
            types: Vec<String>,
            limit: Option<u32>,
            after: Option<String>,
        ) -> Result<EdgePage, MarfaError> {
            let page = self.inner.edges_of_types_kept(
                marfa_core::End::To,
                &id,
                &types,
                limit.map(|limit| limit as usize),
                after.as_deref(),
            )?;
            Ok(edge_page(page))
        }

        pub fn edges_of_type(&self, edge_type: String) -> Result<Vec<Edge>, MarfaError> {
            Ok(self
                .inner
                .edges_of_type_kept(&edge_type)?
                .into_iter()
                .map(|(held, why)| edge(held, why))
                .collect())
        }

        /// The ID of the item a conflicted copy was made from, or `nil` where `id` is not a held conflicted copy outside the bin.
        pub fn original_of_conflicted_copy(&self, id: String) -> Result<Option<String>, MarfaError> {
            Ok(self.inner.original_of_conflicted_copy(&id)?)
        }

        /// The held conflicted copies made from `id` that are outside the bin, oldest link first.
        pub fn conflicted_copies_of(&self, id: String) -> Result<Vec<Item>, MarfaError> {
            Ok(self
                .inner
                .conflicted_copies_kept(&id)?
                .into_iter()
                .map(|(held, shown)| item(held, shown))
                .collect())
        }

        pub fn search(
            &self,
            query: String,
            filters: SearchFilters,
            limit: u32,
        ) -> Result<Found, MarfaError> {
            Ok(found(self.inner.search_kept(
                &query,
                &filters.into(),
                limit as usize,
            )?))
        }

        pub fn status(&self) -> Result<Status, MarfaError> {
            let status = self.inner.status()?;
            Ok(Status {
                server_origin: status.server_origin,
                instance_id: status.instance_id,
                slice_types: status.slice_types,
                slice_tier: status.slice_tier.map(Into::into),
                slice_edge_types: status.slice_edge_types,
                pinned: status.pinned,
                event_cursor: status.event_cursor,
                hydration: match status.hydration {
                    marfa_core::Hydration::Never => Hydration::Never,
                    marfa_core::Hydration::InProgress => Hydration::InProgress,
                    marfa_core::Hydration::Complete => Hydration::Complete,
                    marfa_core::Hydration::Expired => Hydration::Expired,
                    marfa_core::Hydration::Stale => Hydration::Stale,
                },
                items: status.items,
                items_expected: status.items_expected,
                items_listed: status.items_listed,
                edges: status.edges,
                catalog_version: status.catalog_version,
                synced_at: status.synced_at,
                file_cache: status.file_cache.into(),
            })
        }

        /// Every item type the copy holds, by id, read from the copy alone.
        pub fn item_types(&self) -> Result<Vec<ItemType>, MarfaError> {
            Ok(self
                .inner
                .item_types()?
                .into_iter()
                .map(Into::into)
                .collect())
        }

        /// `NotFound` where the catalog holds no such type.
        pub fn item_type(&self, id: String) -> Result<ItemType, MarfaError> {
            Ok(self.inner.item_type(&id)?.into())
        }

        /// The name and preview text of each item, in order, by the copy's held catalog and rows.
        pub fn item_displays(
            &self,
            items: Vec<ItemDisplayInput>,
        ) -> Result<Vec<ItemDisplay>, MarfaError> {
            let items = items
                .into_iter()
                .map(|item| Ok((item.id, item.r#type, item.properties.into_map()?)))
                .collect::<Result<Vec<_>, MarfaError>>()?;
            let items: Vec<_> = items
                .iter()
                .map(|(id, item_type, properties)| (id.as_deref(), item_type.as_str(), properties))
                .collect();
            Ok(self
                .inner
                .item_displays(&items)?
                .into_iter()
                .map(Into::into)
                .collect())
        }

        /// Every edge type the copy holds, by id, read from the copy alone.
        pub fn edge_types(&self) -> Result<Vec<EdgeType>, MarfaError> {
            Ok(self
                .inner
                .edge_types()?
                .into_iter()
                .map(Into::into)
                .collect())
        }

        /// `NotFound` where the catalog holds no such edge type.
        pub fn edge_type(&self, id: String) -> Result<EdgeType, MarfaError> {
            Ok(self.inner.edge_type(&id)?.into())
        }

        /// The server's item types and edge types, read from it now, so an app can choose a slice before a first hydration.
        pub fn server_catalog(&self, stop: Option<Arc<Stop>>) -> Result<ServerCatalog, MarfaError> {
            let served = self.inner.server_catalog_until(&flag_of(stop))?;
            Ok(ServerCatalog {
                item_types: served.item_types.into_iter().map(Into::into).collect(),
                edge_types: served.edge_types.into_iter().map(Into::into).collect(),
            })
        }

        /// Writes a new item into the local copy and queues it for the server.
        pub fn create_item(&self, draft: Draft) -> Result<QueuedWrite, MarfaError> {
            let draft = marfa_core::Draft {
                properties: draft.properties.into_map()?,
                r#type: draft.r#type,
                id: draft.id,
                tags: draft.tags,
                tier: draft.tier.map(Into::into),
                state: draft.state.map(Into::into),
                source: draft.source,
                source_id: draft.source_id,
                occurred_at: draft.occurred_at,
                capture_latitude: draft.capture_latitude,
                capture_longitude: draft.capture_longitude,
                edges: draft.edges.into_iter().collect(),
                base_version: draft.base_version,
            };
            queued(self.inner.create_item(&draft)?)
        }

        /// Changes an item in the local copy and queues the change.
        pub fn update_item(&self, id: String, edit: Edit) -> Result<QueuedWrite, MarfaError> {
            queued(self.inner.update_item(&id, &edit.core()?)?)
        }

        /// Changes an item in the local copy and queues the change, based on a version read before the one the copy holds now, which the server merges the change against.
        pub fn update_item_as_read(&self, id: String, edit: Edit) -> Result<QueuedWrite, MarfaError> {
            queued(self.inner.update_item_as_read(&id, &edit.core()?)?)
        }

        /// Moves an item to the bin locally and queues the delete.
        pub fn delete_item(&self, id: String) -> Result<QueuedWrite, MarfaError> {
            queued(self.inner.delete_item(&id)?)
        }

        /// As `delete_item`, but the server moves only this item: nothing a cascade or a part would take goes with it.
        pub fn trash_named_item(&self, id: String) -> Result<QueuedWrite, MarfaError> {
            queued(self.inner.trash_named_item(&id)?)
        }

        /// Destroys an item in the bin on the server now, never queued, and takes it, its edges and its pin out of the copy once the server accepts it.
        /// Sent at `version`, the one the caller was shown, such as a bin entry's, or else the version the copy holds, and only with no write to the item waiting. Throws `NotFound` with `not_held` for an item the copy does not hold where no version is named, `Validation` with `invalid_transition` for one the copy shows outside the bin, `Invalid` while a write waits, and `Forbidden` for a key without `items.purge`, or without write on the item's type.
        /// Every error leaves the copy and the queue as they were, but `CopyExpired` for another instance at the origin. `Network` means the server was not reached or did not answer, and in the second case it may have purged the item, which its event then shows. The server refuses an item it does not hold in the bin `Validation` with `invalid_transition`, and one that moved since the copy read it `Server` with the status 409 and `version_conflict`.
        pub fn purge_item(&self, id: String, version: Option<i64>) -> Result<(), MarfaError> {
            Ok(self.inner.purge_item(&id, version)?)
        }

        /// A page of the server's bin, newest binned first, read online and held nowhere in the copy.
        /// Offline it throws `Network`, and `NoServer` for a copy with none.
        pub fn bin(
            &self,
            r#type: Option<String>,
            cursor: Option<String>,
            limit: u32,
        ) -> Result<BinPage, MarfaError> {
            let page = self
                .inner
                .bin(r#type.as_deref(), cursor.as_deref(), limit)?;
            Ok(BinPage {
                items: page
                    .items
                    .into_iter()
                    .map(|(held, shown)| item(held, shown))
                    .collect(),
                next_cursor: page.next_cursor,
            })
        }

        /// Takes an item out of the bin and queues the restore: locally where the copy holds it and has not expired, and by id otherwise, the item arriving once the server answers where the slice takes it.
        pub fn restore_item(&self, id: String) -> Result<QueuedWrite, MarfaError> {
            queued(self.inner.restore_item(&id)?)
        }

        /// Moves an item to another lifecycle state.
        /// With `from`, the state the person saw it in, throws `state_conflict` and queues nothing where the copy shows another.
        /// A move the server's graph does not hold, such as from the bin to archived, throws `invalid_transition` and queues nothing.
        #[uniffi::method(default(from = None))]
        pub fn transition_item(
            &self,
            id: String,
            state: ItemState,
            from: Option<ItemState>,
        ) -> Result<QueuedWrite, MarfaError> {
            queued(self.inner.transition_item_from(&id, state.into(), from.map(Into::into))?)
        }

        /// Throws the error `create_edge` would throw for `draft` now, and queues nothing.
        /// Returning is not the server's verdict, which a queued edge still meets.
        pub fn check_edge(&self, draft: EdgeDraft) -> Result<(), MarfaError> {
            let draft = marfa_core::EdgeDraft {
                properties: draft.properties.into_map()?,
                from_id: draft.from_id,
                to_id: draft.to_id,
                edge_type: draft.edge_type,
                id: draft.id,
            };
            Ok(self.inner.check_edge(&draft)?)
        }

        /// Throws the error `update_edge` would throw for a move of edge `id`'s end now, whatever version the edit would carry, and queues nothing.
        /// A move onto the end the edge holds already changes nothing and returns. Returning is not the server's verdict, which a queued move still meets.
        pub fn check_edge_move(&self, id: String, moves: EdgeMove) -> Result<(), MarfaError> {
            let end = match moves.end {
                EdgeEnd::From => marfa_core::End::From,
                EdgeEnd::To => marfa_core::End::To,
            };
            Ok(self.inner.check_edge_move(&id, end, &moves.to)?)
        }

        /// Links two items. An edge is its own write.
        pub fn create_edge(&self, draft: EdgeDraft) -> Result<QueuedWrite, MarfaError> {
            let draft = marfa_core::EdgeDraft {
                properties: draft.properties.into_map()?,
                from_id: draft.from_id,
                to_id: draft.to_id,
                edge_type: draft.edge_type,
                id: draft.id,
            };
            queued(self.inner.create_edge(&draft)?)
        }

        /// Answers `nil` for an edit that names no property and no new end, which queues no write.
        pub fn update_edge(
            &self,
            id: String,
            edit: EdgeEdit,
        ) -> Result<Option<QueuedWrite>, MarfaError> {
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
                properties: edit.properties.into_map()?,
                base_version: Some(edit.base_version),
                from_id,
                to_id,
            };
            self.inner.update_edge(&id, &edit)?.map(queued).transpose()
        }

        pub fn delete_edge(&self, id: String) -> Result<QueuedWrite, MarfaError> {
            queued(self.inner.delete_edge(&id)?)
        }

        /// Puts one tag on an item, as its own write.
        pub fn add_tag(&self, id: String, tag: String) -> Result<QueuedWrite, MarfaError> {
            queued(self.inner.add_tag(&id, &tag)?)
        }

        pub fn remove_tag(&self, id: String, tag: String) -> Result<QueuedWrite, MarfaError> {
            queued(self.inner.remove_tag(&id, &tag)?)
        }

        /// Writes the item's tags whole, dropping any not named.
        pub fn replace_tags(&self, id: String, tags: Vec<String>) -> Result<QueuedWrite, MarfaError> {
            let write = marfa_core::TagsWrite { tags };
            queued(self.inner.replace_tags(&id, &write)?)
        }

        /// Writes one extension namespace, as its own write.
        /// `read_revision` is the namespace's `revision` as a read answered it; the server then refuses the write if the namespace changed since.
        #[uniffi::method(default(read_revision = None))]
        pub fn write_extension(
            &self,
            id: String,
            namespace: String,
            body: JsonObject,
            read_revision: Option<String>,
        ) -> Result<QueuedWrite, MarfaError> {
            let body = serde_json::Value::Object(body.into_map()?).to_string();
            queued(self.inner.write_extension(
                &id,
                &namespace,
                &body,
                read_revision.as_deref(),
            )?)
        }

        /// Removes one extension namespace, guarded by `read_revision` as a write is.
        #[uniffi::method(default(read_revision = None))]
        pub fn delete_extension(
            &self,
            id: String,
            namespace: String,
            read_revision: Option<String>,
        ) -> Result<QueuedWrite, MarfaError> {
            queued(self.inner.delete_extension(&id, &namespace, read_revision.as_deref())?)
        }

        /// Every queued write and what became of it.
        pub fn queue(&self) -> Result<Vec<QueuedWrite>, MarfaError> {
            self.inner.queue()?.into_iter().map(queued).collect()
        }

        /// The queued writes with these IDs, as `queue` shows them, without reading the rest of the queue. An ID that names no write is left out.
        pub fn queue_named(&self, ids: Vec<String>) -> Result<Vec<QueuedWrite>, MarfaError> {
            self.inner
                .queue_named(&ids)?
                .into_iter()
                .map(queued)
                .collect()
        }

        /// Holds a file's bytes beside the store and queues their upload.
        pub fn put_blob(
            &self,
            path: String,
            mime_type: Option<String>,
        ) -> Result<QueuedWrite, MarfaError> {
            queued(
                self.inner
                    .put_blob(std::path::Path::new(&path), mime_type.as_deref())?,
            )
        }

        /// Attaches a file to an item: its upload, a file item naming the bytes, and an `attached-to` edge, three queued writes.
        pub fn attach(
            &self,
            id: String,
            path: String,
            attachment: Attachment,
        ) -> Result<Attached, MarfaError> {
            let attached = self.inner.attach(
                &id,
                std::path::Path::new(&path),
                &marfa_core::Attachment {
                    mime_type: attachment.mime_type,
                    title: attachment.title,
                    r#type: attachment.r#type,
                    tier: attachment.tier.map(Into::into),
                },
            )?;
            Ok(Attached {
                upload: queued(attached.upload)?,
                item: queued(attached.item)?,
                edge: queued(attached.edge)?,
                embed: attached.embed,
            })
        }

        /// Adds a file as an item of its own, attached to nothing: its upload and a file item naming the bytes, and a write for each tag.
        pub fn add_file(
            &self,
            path: String,
            attachment: Attachment,
            tags: Vec<String>,
        ) -> Result<Added, MarfaError> {
            let added = self.inner.add_file(
                std::path::Path::new(&path),
                &marfa_core::Attachment {
                    mime_type: attachment.mime_type,
                    title: attachment.title,
                    r#type: attachment.r#type,
                    tier: attachment.tier.map(Into::into),
                },
                &tags,
            )?;
            Ok(Added {
                upload: queued(added.upload)?,
                item: queued(added.item)?,
            })
        }

        /// Each link and each embed of a file in an item's body, with the item it names or why it names none yet, from the copy alone.
        /// An item the copy does not hold throws `NotFound`.
        pub fn body_links(&self, id: String) -> Result<BodyLinks, MarfaError> {
            Ok(self.inner.body_links(&id)?.into())
        }

        /// What each of `targets`, the text between a link's brackets as `link_parts` gives it, could name from the copy alone, in order.
        /// With `item`, each is read as a link in that item's body: `Bound` where saving it there would make its edge. An item the copy does not hold throws `NotFound`.
        pub fn link_candidates(
            &self,
            item: Option<String>,
            targets: Vec<String>,
        ) -> Result<Vec<LinkCandidates>, MarfaError> {
            Ok(self
                .inner
                .link_candidates(item.as_deref(), &targets)?
                .into_iter()
                .map(Into::into)
                .collect())
        }

        /// The text that embeds the file item `file` in the body of `id`, which names that file alone; throws `Invalid` where no embed can.
        pub fn embed_text(&self, id: String, file: String) -> Result<String, MarfaError> {
            Ok(self.inner.embed_text(&id, &file)?)
        }

        /// Where a blob's bytes are held, fetching them first where this store does not hold them yet.
        /// Refused `BytesAbsent` where they can be neither read nor fetched. No trim in this process takes the bytes until the answer is released; after that a trim may, so open the path before releasing it.
        pub fn blob(&self, hash: String) -> Result<Arc<BlobPath>, MarfaError> {
            Ok(Arc::new(BlobPath {
                inner: self.inner.blob(&hash)?,
            }))
        }

        /// The cache of fetched files: its setting, the budget in force and the bytes held.
        pub fn file_cache(&self) -> Result<FileCache, MarfaError> {
            Ok(self.inner.file_cache()?.into())
        }

        /// Chooses the cache's budget, trims to it at once and answers the bytes the trim took.
        /// Refused to a reading handle.
        pub fn set_file_budget(&self, budget: FileBudget) -> Result<u64, MarfaError> {
            Ok(self.inner.set_file_budget(budget.into())?)
        }

        /// Trims the cache to its budget now and answers the bytes it took.
        /// Refused to a reading handle.
        pub fn trim_files(&self) -> Result<u64, MarfaError> {
            Ok(self.inner.trim_files()?)
        }

        /// Removes every file the cache holds that can be fetched again and answers the bytes it took, leaving the budget as it was.
        /// Keeps the files of attachments and reads in progress, the files that queued writes upload or name, and the part of a file a fetch is writing. Takes nothing and fails where the cache, the queue or the attachments cannot be read; refused to a reading handle.
        pub fn remove_fetched_files(&self) -> Result<u64, MarfaError> {
            Ok(self.inner.remove_fetched_files()?)
        }

        /// Fetches the bytes of every file attached to an item the copy holds that the cache does not hold whole, smallest first, and answers what it fetched and the attachments after it, resuming the part of one an earlier fetch left.
        /// Waits out a server that asks for a wait of a minute or less, and stops at the first the disk has no room for, once the server cannot be reached, or once it asks for a longer wait. Refused to a reading handle and for a folder's copy.
        pub fn fetch_kept(&self, stop: Option<Arc<Stop>>) -> Result<KeptFetch, MarfaError> {
            let fetched = self.inner.fetch_kept_until(&flag_of(stop))?;
            Ok(KeptFetch {
                fetched: fetched.fetched,
                fetched_bytes: fetched.fetched_bytes,
                attachments: fetched.attachments.map(Into::into),
            })
        }

        /// Whether a blob's bytes are held beside the store, with no request.
        pub fn blob_held(&self, hash: String) -> Result<bool, MarfaError> {
            Ok(self.inner.blob_held(&hash)?)
        }

        /// The thumbnail an item carries, from the copy with no request; none where its type declares none or it carries none.
        /// An item the copy does not hold throws `NotFound` with the code `not_held`, and a held value that is not a thumbnail throws `Decoding` naming the item.
        pub fn thumbnail(&self, id: String) -> Result<Option<Thumbnail>, MarfaError> {
            Ok(self.inner.thumbnail(&id)?.map(|thumbnail| Thumbnail {
                mime_type: thumbnail.mime_type,
                bytes: thumbnail.bytes,
            }))
        }

        /// Sends what the queue holds and records what came back. One pass.
        pub fn drain(&self, stop: Option<Arc<Stop>>) -> Result<DrainReport, MarfaError> {
            drained(self.inner.drain_until(&flag_of(stop))?)
        }

        /// Sends a blocked or dead write again.
        /// It keeps its idempotency key unless it was blocked `key_spent`, `conflict_unresolved` or `ancestor_unavailable`, which go under a fresh one. Answers whether the row was one a release applies to.
        pub fn release(&self, id: String) -> Result<bool, MarfaError> {
            Ok(self.inner.release(&id)?)
        }

        /// Releases the named write only while it is blocked for the given reason.
        pub fn release_if_blocked(&self, id: String, reason: BlockedReason) -> Result<bool, MarfaError> {
            Ok(self.inner.release_if_blocked(&id, reason.into())?)
        }

        /// Releases every write blocked for one reason, and says how many.
        pub fn release_reason(&self, reason: BlockedReason) -> Result<u64, MarfaError> {
            Ok(self.inner.release_reason(reason.into())? as u64)
        }

        /// Returns every withdrawn ID, including the other writes in a table batch.
        pub fn withdraw(&self, id: String) -> Result<Vec<String>, MarfaError> {
            Ok(self.inner.withdraw(&id)?)
        }

        /// Clears the writes the server has answered, and says how many went.
        /// A refused write that carried content stays until it is discarded.
        pub fn forget_answered(&self) -> Result<u64, MarfaError> {
            Ok(self.inner.forget_answered()? as u64)
        }

        /// Clears only the named writes, under the rules `forget_answered` keeps, and says how many went.
        /// An id that names no write, or one not answered, is ignored.
        pub fn forget_answered_ids(&self, ids: Vec<String>) -> Result<u64, MarfaError> {
            Ok(self.inner.forget_answered_ids(&ids)? as u64)
        }

        /// Clears what `forget_answered` clears and returns each write it took, as `queue` showed it, in one step: two callers taking at once never both get one answer, and none is cleared unreturned.
        /// A refused write that carried content stays until it is discarded.
        pub fn take_answered(&self) -> Result<Vec<QueuedWrite>, MarfaError> {
            self.inner
                .take_answered()?
                .into_iter()
                .map(queued)
                .collect()
        }

        /// Takes a refused write out of the queue, with the content it carried.
        /// In a synced directory's store, the next pull then writes the item over the file, or removes the file where its item has left the folder.
        pub fn discard(&self, id: String) -> Result<bool, MarfaError> {
            Ok(self.inner.discard(&id)?)
        }
    }
}

guarded! {
    /// Removes the store at `path`: the store, its log, the bytes it fetched
    /// and its writer lock, and nothing else beside it, unlinking a symbolic
    /// link at any of those names rather than what it leads to.
    ///
    /// A store of any schema is removed, including one `open` refuses with
    /// `WrongSchema`. Drop every `Core` on the store first.
    ///
    /// `confirmation` is the one `readUnsent` gave with the writes the person
    /// was shown and agreed to lose.
    ///
    /// Throws `UnsentDiffers`, leaving the store as it was, unless the writes
    /// it holds that the server has not taken are those, with every field
    /// `readUnsent` shows unchanged.
    ///
    /// A store whose writes cannot be read is never removed.
    ///
    /// Throws `ReadingHandle` while another process, or another `Core` in this
    /// one, writes the store, and `Invalid` for a folder's store.
    ///
    /// With nothing at `path`, `readUnsent` shows no writes, and removing with
    /// its confirmation takes what a removal stopped part way left there. A
    /// process that only reads the store does not stop the removal and keeps
    /// showing the old copy until it reopens.
    pub fn remove_store(path: String, confirmation: String) -> Result<(), MarfaError> {
        Ok(marfa_core::Core::remove_store(path, &confirmation)?)
    }
}

guarded! {
    /// Like `removeStore`, but accepts loss without a list only for an unreadable or empty queue.
    pub fn remove_store_losing_all(path: String) -> Result<(), MarfaError> {
        Ok(marfa_core::Core::remove_store_losing_all(path)?)
    }
}

guarded! {
    /// Reads every page of the store at `path`, and checks each index against its rows.
    /// Throws `StoreDamaged`, naming it and how many writes its queue holds that the server has not taken, where SQLite cannot read it, `WrongSchema` where another build made it, and `ReadingHandle` while another process, or another `Core` in this one, writes it. Changes nothing, and reads the whole file.
    pub fn check_store(path: String) -> Result<(), MarfaError> {
        Ok(marfa_core::Core::check_store(path)?)
    }
}

/// An unsent write with the kind and verdict recorded by the store's build.
#[derive(uniffi::Record)]
pub struct UnsentWrite {
    pub id: String,
    /// As the store names it, which may be a kind this build does not send.
    pub kind: String,
    pub item_id: Option<String>,
    /// The body it sends, as the store holds it.
    pub body: String,
    /// The stored verdict, including values this build does not recognize.
    pub verdict: Option<String>,
}

/// The writes a store holds that the server has not taken, and the confirmation `removeStore` takes to lose exactly these.
#[derive(uniffi::Record)]
pub struct UnsentWrites {
    /// In queue order.
    pub writes: Vec<UnsentWrite>,
    /// Opaque; pass it to `removeStore` unchanged.
    pub confirmation: String,
}

guarded! {
    /// Lists the unsent writes of a store of any build, a refused one included, with the confirmation `removeStore` takes; see BINDINGS.md for refusals.
    pub fn read_unsent(path: String) -> Result<UnsentWrites, MarfaError> {
        let unsent = marfa_core::Core::read_unsent(path)?;
        Ok(UnsentWrites {
            writes: unsent
                .writes
                .into_iter()
                .map(|write| UnsentWrite {
                    id: write.id,
                    kind: write.kind,
                    item_id: write.item_id,
                    body: write.body,
                    verdict: write.verdict,
                })
                .collect(),
            confirmation: unsent.confirmation,
        })
    }
}

/// What `setAsideDamaged` did.
#[derive(uniffi::Record)]
pub struct SetAside {
    /// Where the damaged store now is, with its logs beside it.
    pub set_aside: String,
    /// The writes the new store holds that the server has not taken.
    pub carried: u64,
    /// The writes found in the old queue that could not be read.
    pub unread: u64,
    /// The id of each unread write whose id could be read.
    pub unread_ids: Vec<String>,
    /// Whether every write the old queue holds was found, and every record that decides how a carried write is sent, and of the bytes an earlier set-aside keeps, was read; where not, or where a write did not read, the store set aside may hold more, and every byte the cache held as it was set aside stays until that store is removed or moved from where the set-aside put it.
    pub whole: bool,
    /// The carried writes held blocked `recordUnread`, because a record that decides how each is sent could not be read; release one to send it without that record.
    /// Where the store is built from another instance than the one the write was made for, or that one cannot be told, a release holds it `instanceChanged` instead.
    pub record_unread: u64,
}

guarded! {
    /// Sets aside the store at `path`, which `open` refuses with `StoreDamaged`: moves it and its logs to `<path>.damaged-<n>` beside it (beside the file a symbolic link at `path` leads to), never deleting them, and makes a new store at `path` that carries every write its queue lets be read, under its id and idempotency key, with its body, base version and verdict, and the server and instance it was built from.
    /// Drop every `Core` on the store first. The new store holds no copy: hydrate it, then drain, to send what it carries. Throws `Invalid` for a store that opens as it is or a folder's store, `WrongSchema` for a store another build made, and `ReadingHandle` while another process writes it. One that stopped part way is finished by calling again.
    pub fn set_aside_damaged(path: String) -> Result<SetAside, MarfaError> {
        let done = marfa_core::Core::set_aside_damaged(path)?;
        Ok(SetAside {
            set_aside: done.set_aside,
            carried: done.carried,
            unread: done.unread,
            unread_ids: done.unread_ids,
            whole: done.whole,
            record_unread: done.record_unread,
        })
    }
}

/// Every link in `text` in order, repeats included, split as Marfa reads it, with each part's place in the text.
// unguarded: a pure parse of the text given, with no store to fail and no error in its answer to carry a fault.
#[uniffi::export]
pub fn link_parts(text: String) -> Vec<LinkParts> {
    marfa_core::link_parts(&text)
        .into_iter()
        .map(Into::into)
        .collect()
}

#[cfg(test)]
mod catalog_tests;
#[cfg(test)]
mod damaged_row_tests;
#[cfg(test)]
mod edit_tests;
#[cfg(test)]
mod errors_tests;
#[cfg(test)]
mod file_cache_tests;
#[cfg(test)]
mod follow_tests;
#[cfg(test)]
mod lists_tests;
#[cfg(test)]
mod queue_tests;
#[cfg(test)]
mod renewing_tests;
#[cfg(test)]
mod store_tests;
#[cfg(test)]
mod test_support;
