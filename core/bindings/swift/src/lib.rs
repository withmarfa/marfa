//! The Swift-facing shape of `marfa_core`. Properties, bodies and answers
//! cross as `JsonValue` and `JsonObject`, values the generated Swift holds as
//! its own, not as text to parse.

// UniFFI error enums cannot hold a boxed field, and an app reads `server` whole.
#![allow(clippy::result_large_err)]

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

uniffi::setup_scaffolding!();

mod counts;
mod filters;
mod folder_settings;
mod folders;
mod guard;
mod instance;
mod json;
mod packed;
mod reads;
mod renewal;
mod tables;
mod transfer;
mod trash;
mod views;

pub use counts::{Counted, ItemCount, StatusGroups};
use guard::guarded;
pub use instance::{InstanceDescription, instance_description};
pub use json::{JsonMember, JsonObject, JsonValue};
pub use renewal::{CredentialRenewer, RenewalError, RenewalFailure};
use tables::{ChangedTable, TableFill};
pub use trash::{TrashPreview, TrashPreviewItem, TrashTaken};

/// The tier an item is in: `library` for lasting material, `feed` for an
/// incoming stream.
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
    /// An item property, by name: `a` to `z`, `0` to `9` and `_`, else the
    /// list is refused `validation_error`. Numbers and booleans (`false`
    /// before `true`) order first, then text, and items lacking the property
    /// last in either direction; ties go by id, oldest first.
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
    /// The item's properties, in the order the server answers them. Empty
    /// where `unreadable_properties` is set.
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
    pub tags: Vec<String>,
    /// Where the item was captured, in degrees, as sent.
    #[uniffi(default = None)]
    pub capture_latitude: Option<f64>,
    #[uniffi(default = None)]
    pub capture_longitude: Option<f64>,
    /// When the item went to the bin; none outside it, and for a row an
    /// archive restored to the bin without the time.
    #[uniffi(default = None)]
    pub trashed_at: Option<String>,
    /// Whether a connector holds the item read only, as the server last
    /// answered it, so an app can show it as not editable. A write to it is
    /// still taken and sent.
    #[uniffi(default = false)]
    pub read_only: bool,
    /// The text under the property the type's display hints name as its
    /// title, or `title` where they name none; none where that holds no
    /// string.
    #[uniffi(default = None)]
    pub title: Option<String>,
    /// The text under the property the type's display hints name as its
    /// body, or `body` where they name none; none where that holds no
    /// string.
    #[uniffi(default = None)]
    pub body: Option<String>,
    /// Why `properties` is empty where the copy holds the item but its stored
    /// properties cannot be read, such as a store written to by something
    /// else. Every other field is as the copy holds it. A hydration replaces
    /// the stored properties from the server.
    #[uniffi(default = None)]
    pub unreadable_properties: Option<String>,
}

/// An item to name and preview: its type and properties, and its id where
/// the copy may hold it, so a part is named after its host.
#[derive(Debug, Clone, uniffi::Record)]
pub struct ItemDisplayInput {
    pub r#type: String,
    pub properties: JsonObject,
    #[uniffi(default = None)]
    pub id: Option<String>,
}

/// How a device shows an item: its name and a line of preview text, each
/// none where the item has nothing to show.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ItemDisplay {
    pub name: Option<String>,
    pub preview: Option<String>,
}

impl From<marfa_core::ItemDisplay> for ItemDisplay {
    fn from(display: marfa_core::ItemDisplay) -> Self {
        ItemDisplay {
            name: display.name,
            preview: display.preview,
        }
    }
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
    /// Why `properties` is empty where the copy holds the edge but its stored
    /// properties cannot be read.
    #[uniffi(default = None)]
    pub unreadable_properties: Option<String>,
}

/// Narrowing for a search: the states and types a list takes, tags, a
/// listing-grammar expression and `beneath`, each read as the list reads it.
#[derive(Debug, Clone, Default, uniffi::Record)]
pub struct SearchFilters {
    /// The types to answer, each with its subtree: up to ten. An empty list
    /// is refused.
    #[uniffi(default = None)]
    pub types: Option<Vec<String>>,
    /// The states to answer; none answers the active state. An empty list
    /// is refused, and so is a list beside `all_states`.
    #[uniffi(default = None)]
    pub states: Option<Vec<ItemState>>,
    #[uniffi(default = false)]
    pub all_states: bool,
    /// One tier; none answers both.
    #[uniffi(default = None)]
    pub tier: Option<Tier>,
    #[uniffi(default = [])]
    pub tags: Vec<String>,
    /// Exclusive lower bound on the item's own time. Either end alone works.
    #[uniffi(default = None)]
    pub occurred_after: Option<String>,
    /// Exclusive upper bound on the item's own time.
    #[uniffi(default = None)]
    pub occurred_before: Option<String>,
    /// An expression in the server's listing grammar, answered as the server
    /// answers `filter` and refused `validation_error` where it refuses it.
    /// A `backref` condition is refused `invalid`.
    #[uniffi(default = None)]
    pub filter: Option<String>,
    /// An item id: that item and every item it reaches along `parent-of`
    /// edges, as far as the copy holds them.
    #[uniffi(default = None)]
    pub beneath: Option<String>,
}

/// Narrowing for a list. Leaving `states` unset answers the active state, as
/// the server does; `all_states` lifts that. An empty `states` or `types` is
/// refused, as is `states` beside `all_states` and more than ten types.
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
    /// Inclusive lower bound on the time the item was last changed. The list
    /// is then ordered by that time and id, oldest first; a `sort` whose
    /// field or direction names another order is refused `validation_error`.
    #[uniffi(default = None)]
    pub updated_after: Option<String>,
    /// Exclusive upper bound on the time the item was last changed.
    #[uniffi(default = None)]
    pub updated_before: Option<String>,
    /// An expression in the server's listing grammar, answered as the server
    /// answers `filter` and refused `validation_error` where it refuses it.
    /// A `backref` condition is refused `invalid`.
    #[uniffi(default = None)]
    pub filter: Option<String>,
    /// An item id: that item and every item it reaches along `parent-of`
    /// edges, as far as the copy holds them.
    #[uniffi(default = None)]
    pub beneath: Option<String>,
    #[uniffi(default = None)]
    pub limit: Option<u32>,
    #[uniffi(default = None)]
    pub offset: Option<u32>,
}

/// Either half left out is the list's own: `created_at` descending, or
/// `updated_at` ascending beside `updated_after`, which refuses another.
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
    /// The listing pages this call read, those of a walk it then started
    /// again from the first page included.
    pub pages: u64,
    /// The listing pages the hydration read in all, those of the interrupted
    /// calls it resumed included.
    pub pages_total: u64,
    /// Whether this call carried on from the page an interrupted hydration
    /// of the same slice had reached.
    pub resumed: bool,
    /// Why an interrupted hydration was filled again from the first page
    /// rather than resumed, such as `slice_changed` or `head_aged_out`.
    pub restarted: Option<String>,
    /// Whether the copy was filled again over the rows it held, which it
    /// answered marked stale meanwhile, rather than cleared first: so it is
    /// filled when the event log let its cursor go and the instance, the reach
    /// and the slice are those it was built under.
    pub in_place: bool,
    pub cursor: String,
    /// Types the app declared that the instance did not hold and now does.
    pub registered_types: Vec<String>,
    /// Declared types the instance did not hold and would not take.
    pub unregistered_types: Vec<UnregisteredType>,
    /// Declared `app.*` types the instance held in another definition and now
    /// holds as declared.
    pub replaced_types: Vec<String>,
    /// Declared `app.*` types the instance holds in another definition and
    /// would not replace; they stay as the server holds them.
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

/// Raised to end a `hydrate`, `catchUp` or `drain` it was given to, soon
/// after, with `MarfaError.Canceled`. What the call had taken is consistent:
/// a hydration left unfinished answers lists and searches marked partial and
/// takes writes only to the rows it holds and new ones, and no edge writes, until a hydration completes (the next one of the same slice carries on from the page it reached where it can), a catch-up keeps the cursor it reached, and a drain leaves what it had not sent queued, and an upload or
/// item or edge write it had in flight queued as sent, for the next drain to
/// send again under the same key. A raised `Stop` stays raised, so a call given one afterwards
/// ends at once.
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
    /// The fill of the tables the copy holds that were not whole. A fill that
    /// cannot reach the server after the events committed is named in its
    /// `failure`.
    pub tables: TableFill,
    /// Tables whose state or rows changed during catch-up, including fills.
    pub changed_tables: Vec<ChangedTable>,
}

/// A catch-up that failed. The copy keeps the catalog a catch-up took
/// whatever ends it, so `catalog_changed` says whether the types changed
/// though the catch-up did not finish.
#[derive(Debug, Clone, PartialEq, uniffi::Error)]
pub enum CatchUpError {
    Failed {
        error: MarfaError,
        catalog_changed: bool,
    },
}

impl std::fmt::Display for CatchUpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let CatchUpError::Failed { error, .. } = self;
        error.fmt(f)
    }
}

impl From<marfa_core::CatchUpFailed> for CatchUpError {
    fn from(failed: marfa_core::CatchUpFailed) -> Self {
        CatchUpError::Failed {
            error: failed.error.into(),
            catalog_changed: failed.catalog_changed,
        }
    }
}

/// Whether a local list or search was read from a whole copy; from one a
/// hydration is still filling, which holds only the rows that have arrived;
/// or from one the server's event log no longer reaches, which holds the rows
/// it held then, some since changed or gone on the server, until a hydration
/// has filled it again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Completeness {
    Complete,
    Partial,
    Stale,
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

/// The items a local list answers, and whether the copy was whole.
#[derive(Debug, Clone, uniffi::Record)]
pub struct Listing {
    /// Each `Item`, in order, in the layout `packed.rs` states: a whole
    /// copy's listing read as records costs Swift several microseconds an
    /// item.
    pub rows: Vec<u8>,
    pub completeness: Completeness,
}

#[cfg(test)]
impl Listing {
    pub(crate) fn items(&self) -> Vec<Item> {
        packed::unpack(&self.rows)
    }
}

/// The hits a local search answers, best match first, and whether the copy
/// was whole.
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
    /// The larger of 2 GiB and a tenth of the volume, held to what leaves a
    /// twentieth of the volume free.
    Default,
    /// This many bytes.
    Bytes { bytes: u64 },
    /// No budget: every file fetched stays.
    KeepAll,
}

impl From<marfa_core::FileBudget> for FileBudget {
    fn from(budget: marfa_core::FileBudget) -> Self {
        match budget {
            marfa_core::FileBudget::Default => FileBudget::Default,
            marfa_core::FileBudget::Bytes(bytes) => FileBudget::Bytes { bytes },
            marfa_core::FileBudget::KeepAll => FileBudget::KeepAll,
        }
    }
}

impl From<FileBudget> for marfa_core::FileBudget {
    fn from(budget: FileBudget) -> Self {
        match budget {
            FileBudget::Default => marfa_core::FileBudget::Default,
            FileBudget::Bytes { bytes } => marfa_core::FileBudget::Bytes(bytes),
            FileBudget::KeepAll => marfa_core::FileBudget::KeepAll,
        }
    }
}

/// The cache of fetched files as the state report gives it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FileCache {
    /// What was chosen.
    pub setting: FileBudget,
    /// The budget in force, in bytes; none while every file fetched is kept.
    pub budget: Option<u64>,
    /// The bytes of the files kept now; none where the cache could not be
    /// read.
    pub held: Option<u64>,
    /// Why `held` is unknown; none when it is known.
    pub held_unreadable: Option<String>,
    /// The default budget is 2 GiB because the disk could not be read.
    pub volume_unreadable: bool,
    /// Why the files fetched last could not be kept out of backups; none
    /// once a fetched file is marked.
    pub backup_mark_failure: Option<String>,
    /// The files attached to items the copy holds, which stay on the device
    /// outside the budget; none from the start of a hydration until one
    /// completes, for a folder's copy, and where the cache could not be read.
    pub attachments: Option<Attachments>,
}

impl From<marfa_core::FileCache> for FileCache {
    fn from(cache: marfa_core::FileCache) -> Self {
        FileCache {
            setting: cache.setting.into(),
            budget: cache.budget,
            held: cache.held,
            held_unreadable: cache.held_unreadable,
            volume_unreadable: cache.volume_unreadable,
            backup_mark_failure: cache.backup_mark_failure,
            attachments: cache.attachments.map(Into::into),
        }
    }
}

/// Why an attachment's bytes are not held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum NotHeldReason {
    /// No fetch of them has been asked for since they became an attachment.
    NotFetched,
    /// The volume had no room for them, or for an attachment before them in
    /// the same fetch.
    NoRoom,
    /// The server, or the link it gave, could not be reached, or the link
    /// stopped sending part way.
    Unreachable,
    /// The server asked for a wait longer than a fetch of attachments
    /// makes, before them or an attachment before them in the same fetch.
    RateLimited,
    /// The server holds no bytes by that hash.
    Absent,
    /// The fetch failed otherwise.
    Failed,
    /// The edge is held but its file item is not.
    NotInCopy,
}

impl From<marfa_core::NotHeldReason> for NotHeldReason {
    fn from(reason: marfa_core::NotHeldReason) -> Self {
        use marfa_core::NotHeldReason as Why;
        match reason {
            Why::NotFetched => NotHeldReason::NotFetched,
            Why::NoRoom => NotHeldReason::NoRoom,
            Why::Unreachable => NotHeldReason::Unreachable,
            Why::RateLimited => NotHeldReason::RateLimited,
            Why::Absent => NotHeldReason::Absent,
            Why::Failed => NotHeldReason::Failed,
            Why::NotInCopy => NotHeldReason::NotInCopy,
        }
    }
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

impl From<marfa_core::Attachments> for Attachments {
    fn from(found: marfa_core::Attachments) -> Self {
        Attachments {
            held: found.held,
            held_bytes: found.held_bytes,
            partial_bytes: found.partial_bytes,
            not_held: found.not_held,
            not_held_bytes: found.not_held_bytes,
            not_held_by_reason: found
                .not_held_by_reason
                .into_iter()
                .map(|group| NotHeld {
                    reason: group.reason.into(),
                    attachments: group.attachments,
                    bytes: group.bytes,
                    unstated: group.unstated,
                })
                .collect(),
        }
    }
}

/// What a fetch of the attachments did.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct KeptFetch {
    /// The files whose bytes it fetched, counted once for files that share
    /// them.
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
    /// While a hydration fills the copy, how many items its slice held on the
    /// server when it started; none where the server did not count them.
    pub items_expected: Option<u64>,
    /// While a hydration fills the copy, how many rows its listings have
    /// brought, the figure to set against `items_expected`.
    pub items_listed: Option<u64>,
    pub edges: u64,
    /// Moves each time a refresh changes the catalog; none where the copy has
    /// never held one.
    pub catalog_version: Option<u64>,
    /// When the copy last finished a pull from the server without error, an
    /// RFC 3339 UTC timestamp; none where it has not since the store was made
    /// or a hydration last cleared it.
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
    /// The name an app shows for the field: the nearest one its type's chain
    /// names, else one made from its name, such as `Due At` for `due_at`.
    pub label: String,
    pub description: Option<String>,
    /// The type that declares it: the type itself, or the nearest one it
    /// inherits the field from.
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
    /// The name an app shows for more than one item of the type, such as
    /// `People`: the type's own, else one made from its label.
    pub plural: String,
    pub description: Option<String>,
    pub parent: Option<String>,
    pub version: i64,
    /// The `revision` the server last answered for the type, to send back as the `revision` of a
    /// `PUT` or `DELETE /types/{id}` (`types/revision-put-current`). It changes when the copy
    /// syncs a changed type. `nil` where the catalog carries none, such as a type Marfa ships.
    pub revision: Option<String>,
    pub fields: Vec<TypeField>,
    /// Each table the type declares or inherits, by name.
    pub tables: JsonObject,
    pub title_field: Option<String>,
    pub body_field: Option<String>,
    /// False where an item's body does not name it, such as a highlight's
    /// passage (`types/item-name-fields`).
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
    /// Whether a person can create items of the type. `false` for a `system.*` or `app.*` type and
    /// for one connectors hold read only; it restricts no write and says nothing of what this
    /// credential may write.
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
    /// Whether the server refuses an edge of this type that closes a cycle
    /// through other edges of the type.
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

impl From<marfa_core::TypeField> for TypeField {
    fn from(field: marfa_core::TypeField) -> Self {
        TypeField {
            name: field.name,
            field_type: field.r#type,
            required: field.required,
            label: field.label,
            description: field.description,
            declared_by: field.declared_by,
            definition: match field.definition {
                serde_json::Value::Object(map) => map.into(),
                _ => JsonObject::default(),
            },
        }
    }
}

impl From<marfa_core::ItemType> for ItemType {
    fn from(held: marfa_core::ItemType) -> Self {
        ItemType {
            id: held.id,
            label: held.label,
            plural: held.plural,
            description: held.description,
            parent: held.parent,
            version: held.version,
            revision: held.revision,
            fields: held.fields.into_iter().map(Into::into).collect(),
            tables: held.tables.into(),
            title_field: held.title_field,
            body_field: held.body_field,
            name_from_body: held.name_from_body,
            icon: held.icon,
            link_field: held.link_field,
            roles: held.roles,
            feed_days: held.feed_days,
            origin: match held.origin {
                marfa_core::TypeOrigin::Platform => TypeOrigin::Platform,
                marfa_core::TypeOrigin::Registered => TypeOrigin::Registered,
                marfa_core::TypeOrigin::Plugin => TypeOrigin::Plugin,
                marfa_core::TypeOrigin::Unknown => TypeOrigin::Unknown,
            },
            plugin: held.plugin.map(|plugin| TypePlugin {
                name: plugin.name,
                version: plugin.version,
            }),
            creatable: held.creatable,
        }
    }
}

impl From<marfa_core::EdgeType> for EdgeType {
    fn from(held: marfa_core::EdgeType) -> Self {
        EdgeType {
            id: held.id,
            label: held.label,
            reverse_label: held.reverse_label,
            description: held.description,
            cardinality: held.cardinality,
            reverse_name: held.reverse_name,
            written_from: match held.written_from {
                marfa_core::WrittenFrom::From => EdgeWrittenFrom::From,
                marfa_core::WrittenFrom::To => EdgeWrittenFrom::To,
                marfa_core::WrittenFrom::None => EdgeWrittenFrom::None,
            },
            from_type_constraints: held.from_type_constraints,
            to_type_constraints: held.to_type_constraints,
            cascade_on_delete: held.cascade_on_delete,
            properties: held.properties.into_iter().map(Into::into).collect(),
            shipped: held.shipped,
            acyclic: held.acyclic,
            flat: held.flat,
        }
    }
}

/// The kinds of write a queue holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum WriteKind {
    CreateItem,
    UpdateItem,
    DeleteItem,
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
    /// The write keeps meeting an environmental failure while the server
    /// answers other writes.
    FailingAlone,
    /// The write was queued against an instance other than the one the copy
    /// has been built from since, and is sent only once released.
    InstanceChanged,
    /// The write was carried from a store set aside where a record that
    /// decides how it is sent could not be read, and is sent only once
    /// released.
    RecordUnread,
    /// The device queued the write to put back what it held that a server
    /// restored to an earlier point no longer holds, and it is sent only once
    /// released.
    ServerRestored,
}

/// Which handle this process holds on the store.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Handle {
    Writer,
    Reader,
}

/// What the server made of a write: one of six, and absent while the write
/// is unanswered.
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
    /// Stopped until something outside the queue changes. A write held
    /// behind another that has no answer yet is not blocked: it has no
    /// verdict, and its `waiting` says so.
    Blocked {
        reason: BlockedReason,
        refusal: Option<Refusal>,
    },
    /// Refused until the ceiling; released by id. The row's `answer` holds
    /// the last answer it got.
    Dead,
}

/// Why the server, or the drain for a write it never sent, refused a write.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Refusal {
    /// The server's code verbatim, or the sentence naming the write this one
    /// waited on where that write was refused.
    pub reason: String,
    /// The code in the server's envelope, where the server refused it.
    pub code: Option<String>,
    pub message: Option<String>,
    /// Each property the server would not take, and why.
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
/// The tags are queued as writes of their own. Where `source_id` names a row
/// the server already holds, the create lands on it, and `base_version` makes
/// that conditional on the version it was read at. With no `tier`, the copy
/// uses its slice's tier, `library` in a slice of both tiers, or `library`
/// before its first hydration, and sends that tier explicitly, unless
/// `source` and `source_id` name an item the copy holds, or the server's
/// answer to a lookup of that natural key does not say that no row holds
/// it. The create is then sent with no tier: a row keeps its own, and a new
/// row takes the key's default. A create outside the slice is held as a pin.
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
    /// Edge type to the ids of the items it points at. They are queued and
    /// sent with the create as one write: if the server refuses any, it makes
    /// none and the create stays in the queue as refused.
    #[uniffi(default)]
    pub edges: HashMap<String, Vec<String>>,
    /// The version this create is conditional on, where its natural key
    /// resolves a row the server holds.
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
    /// Whole field values; a device never merges inside a field. Unless
    /// `replace_properties` is set, each property given replaces its value and
    /// the rest stay, and a `null` clears nothing: the server drops it, and
    /// so does the copy, so the property keeps its value. To remove a
    /// property, name it in `clear_properties`.
    #[uniffi(default)]
    pub properties: JsonObject,
    /// The properties are the item's whole properties: one left out is
    /// cleared. Sent at a version older than the one the copy holds, through
    /// `update_item_as_read`, it is merged as a merge is.
    #[uniffi(default = false)]
    pub replace_properties: bool,
    /// Properties to remove from the item. Every other property stays as the
    /// row holds it, one the app cannot read included, so a removal needs no
    /// `replace_properties`. A name the item lacks is not an error; one also
    /// in `properties`, or a field the type requires, is refused before
    /// anything is queued.
    #[uniffi(default)]
    pub clear_properties: Vec<String>,
    /// The version the change was made against.
    pub base_version: i64,
    /// The natural key to move the row to.
    #[uniffi(default = None)]
    pub source_id: Option<String>,
    /// The type to move the row to, sent as the server's retype. The
    /// properties it ends up with are held to that type.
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
    /// The server refuses the change, merging none of it, where the item has
    /// moved past `base_version`: the queued write is refused with the reason
    /// `version_conflict`, and the copy shows the item as the server holds
    /// it. A `base_version` older than the copy holds throws `Validation`
    /// with `version_conflict` and queues nothing, except `0` read behind this
    /// copy's own create that the server has yet to answer: it is queued on
    /// the version that create made, and the server refuses it if the item has
    /// moved since.
    #[uniffi(default = false)]
    pub exact: bool,
}

impl Edit {
    fn core(self) -> Result<marfa_core::Edit, MarfaError> {
        Ok(marfa_core::Edit {
            properties: self.properties.into_map()?,
            base_version: Some(self.base_version),
            source_id: self.source_id,
            r#type: self.r#type,
            tier: self.tier.map(Into::into),
            occurred_at: self.occurred_at,
            clear_occurred_at: self.clear_occurred_at,
            replace_properties: self.replace_properties,
            clear_properties: self.clear_properties,
            exact: self.exact,
        })
    }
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

/// A change to an edge's properties, a move of one of its ends, or both,
/// and the version it was read at.
#[derive(Debug, Clone, uniffi::Record)]
pub struct EdgeEdit {
    /// Each property given replaces its whole value; every other one stays as
    /// it is.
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
    /// The write ahead of this one to the same item or edge, which it goes
    /// out after and is not refused with.
    pub follows: Option<String>,
    /// None while the server has not answered it.
    pub verdict: Option<Verdict>,
    /// Held behind a write that has no answer yet: `depends_on` and
    /// `follows` say which.
    pub waiting: bool,
    /// The body the write sends, or sent: a refused write's content stays
    /// readable here until it is discarded.
    pub body: JsonObject,
    /// The server's answer, whole, as it arrived: the JSON it held, or, for
    /// an answer that was not JSON, its text as a string.
    pub answer: Option<JsonValue>,
    pub refusals: i64,
    /// The drains in a row in which the write met an environmental failure.
    pub environmental_streak: i64,
    /// What the write last met when the failure was environmental.
    pub last_failure: Option<LastFailure>,
    /// The write's queue number, given when it was queued: higher than that of
    /// every write the store queued before it, never given twice and never
    /// changed. Not the order writes are sent in, which a hydration changes
    /// when it puts kept row writes first.
    pub seq: i64,
    pub queued_at: String,
    pub answered_at: Option<String>,
    /// The highest `seq` the store had given when the answer was stored, so
    /// a write was queued before the answer when its `seq` is no higher.
    /// None while unanswered, and for an answer stored before it was kept.
    pub answered_after_seq: Option<i64>,
}

/// What a write met that was no answer to it: the HTTP status, absent where
/// nothing answered, and the start of the answer's body when it is text.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LastFailure {
    pub status: Option<u16>,
    pub text: Option<String>,
}

/// How a file is attached. Every field has a default: the MIME type from the
/// file's extension, the title from its name, the type from the MIME type.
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

/// The three writes an attachment is, in the order they go out, and the
/// text that embeds the file in the item's body.
#[derive(Debug, Clone, uniffi::Record)]
pub struct Attached {
    pub upload: QueuedWrite,
    pub item: QueuedWrite,
    pub edge: QueuedWrite,
    /// `![[title]]`, which reads back as the item's `references` edge to the
    /// file once written into the item's body; none where its title cannot
    /// name it alone in an embed.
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
    /// What it is read as: the name before any `|` or `#`, or the embed's
    /// path or name.
    pub name: String,
    pub target: BodyTarget,
}

/// The links in an item's body, and its embeds of files, in body order.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct BodyLinks {
    pub links: Vec<BodyName>,
    pub embeds: Vec<BodyName>,
}

impl From<marfa_core::BodyLinks> for BodyLinks {
    fn from(links: marfa_core::BodyLinks) -> BodyLinks {
        BodyLinks {
            links: links.links.into_iter().map(Into::into).collect(),
            embeds: links.embeds.into_iter().map(Into::into).collect(),
        }
    }
}

impl From<marfa_core::BodyName> for BodyName {
    fn from(name: marfa_core::BodyName) -> BodyName {
        BodyName {
            text: name.text,
            name: name.name,
            target: match name.target {
                marfa_core::BodyTarget::Item { id } => BodyTarget::Item { id },
                marfa_core::BodyTarget::Pending => BodyTarget::Pending,
                marfa_core::BodyTarget::Missing => BodyTarget::Missing,
                marfa_core::BodyTarget::Ambiguous => BodyTarget::Ambiguous,
                marfa_core::BodyTarget::Refused { reason } => BodyTarget::Refused { reason },
            },
        }
    }
}

/// A link in a text, as `link_parts` reads it. Every position is a range of
/// UTF-16 code units in the text, as `NSString` and TextKit count them.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LinkParts {
    /// As it appears in the text, brackets included.
    pub text: String,
    pub start: u64,
    pub end: u64,
    /// The text between the brackets, trimmed, with an escaped pipe in a table
    /// cell read as the bar: what the link is bound by and what
    /// `link_candidates` takes.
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

impl From<marfa_core::LinkPart> for LinkPart {
    fn from(part: marfa_core::LinkPart) -> LinkPart {
        LinkPart {
            text: part.text,
            start: part.start,
            end: part.end,
        }
    }
}

impl From<marfa_core::LinkParts> for LinkParts {
    fn from(link: marfa_core::LinkParts) -> LinkParts {
        LinkParts {
            text: link.text,
            start: link.start,
            end: link.end,
            target: link.target,
            name: link.name.into(),
            heading: link.heading.map(Into::into),
            row: link.row.map(Into::into),
            alias: link.alias.map(Into::into),
        }
    }
}

/// Whether a link names one item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum LinkState {
    /// Saving the link in the item's body would make its edge to `item`.
    Bound,
    /// More than one item the copy holds answers to it.
    Ambiguous,
    /// No item, or one the copy cannot tell is the only one, since it holds a
    /// slice: the server's lookup decides.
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
    /// Every item outside the bin the copy holds that answers to the link's
    /// name, by id, title or file path, without regard to case or Unicode
    /// form; and the bound item.
    pub candidates: Vec<String>,
}

impl From<marfa_core::LinkCandidates> for LinkCandidates {
    fn from(link: marfa_core::LinkCandidates) -> LinkCandidates {
        LinkCandidates {
            target: link.target,
            state: match link.state {
                marfa_core::LinkState::Bound => LinkState::Bound,
                marfa_core::LinkState::Ambiguous => LinkState::Ambiguous,
                marfa_core::LinkState::Unresolved => LinkState::Unresolved,
            },
            item: link.item,
            candidates: link.candidates,
        }
    }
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
    /// The server answered from its record of this idempotency key rather
    /// than writing again.
    pub replayed: bool,
}

/// What a drain did.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DrainReport {
    /// Writes the server answered this drain, whatever it answered.
    pub answered: u64,
    pub held: u64,
    /// Writes it could not deliver, each still waiting, uncounted, for the
    /// next drain.
    pub undelivered: u64,
    /// Writes it gave a verdict without sending them: refused for a write
    /// they waited on or for bytes no longer held, or settled by another
    /// write's answer.
    pub unsent: u64,
    /// Writes whose request could not be made: each is counted against its
    /// write and waits for the next drain, or is dead at the ceiling. The
    /// writes a refused credential parks are counted in `stopped`.
    pub unmade: u64,
    /// Why the drain ended before the queue was through: the server could
    /// not be reached, failed, or asked to be left alone for a while.
    pub unavailable: Option<String>,
    pub verdicts: Vec<DrainVerdict>,
    /// Why the drain stopped: the server refused the credential, and every
    /// write waits until it is replaced.
    pub stopped: Option<String>,
    /// The sources the server said this credential's key does not claim,
    /// where a create naming one was refused for it: every create naming
    /// one is blocked `credential_refused` until the key claims it.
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

impl From<marfa_core::ServerAnswer> for ServerAnswer {
    fn from(answer: marfa_core::ServerAnswer) -> Self {
        Self {
            status: answer.status,
            code: answer.code,
            details: answer.details.map(JsonValue::from),
            request_id: answer.request_id,
        }
    }
}

/// Every variant carries `message`, the core's own sentence for it, because
/// UniFFI renders an error's description by reflection otherwise.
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
    /// Something in front of the server answered `status` naming no
    /// contract: taken as the network failing, never as the server's word.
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
    /// A store another build made. Carried rather than left in the message,
    /// because a Swift caller showing this to a person has to be able to name
    /// the file, and say what it holds, without parsing prose out of it.
    WrongSchema {
        path: String,
        reason: String,
        /// Writes still waiting to be sent, which only the build that made
        /// the store can send; `None` where its queue cannot be read.
        unsent: Option<u64>,
        message: String,
    },
    ReadingHandle {
        message: String,
    },
    /// A store SQLite cannot read, or one whose set-aside stopped part way:
    /// `setAsideDamaged` keeps it and carries the writes it can read.
    StoreDamaged {
        /// Empty where the damage was met part way through a call, which
        /// does not know the store's path: `checkStore` names it.
        path: String,
        reason: String,
        /// Writes in its queue the server has not taken; `None` where the
        /// queue cannot be read whole.
        unsent: Option<u64>,
        /// True while set-aside recovery blocks removal or replacement.
        set_aside_stopped: bool,
        message: String,
    },
    /// A removal of a store was refused, leaving it as it was, because the
    /// writes it holds that the server has not taken are not those its
    /// confirmation was given with. An app reads them again with
    /// `readUnsent`, shows them to the person and asks again.
    UnsentDiffers {
        path: String,
        /// How many such writes the store holds; `None` where they cannot be
        /// read.
        unsent: Option<u64>,
        message: String,
    },
    /// The copy can no longer be kept current from its cursor: a hydration
    /// is owed, and the queue survives it.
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
    /// The volume holding the file cache has less room than a fetch still has
    /// to receive.
    NoRoom {
        hash: String,
        size: u64,
        free: u64,
        message: String,
    },
    /// The server speaks a contract this build was not made for, and its
    /// answer was not read.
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
    /// A folder's first sync waits for confirmation, so the call that would
    /// write or send for it was refused.
    FirstSyncWaiting {
        message: String,
    },
    /// A directory's sync is paused, so the call that would read the server's
    /// side or write either side was refused until `Folders.resume`.
    SyncPaused {
        message: String,
    },
    /// The app's `CredentialRenewer` threw `Refused`: the renewal failed for
    /// `reason` and the sign-in still stands, which is neither the app's own
    /// bad arguments nor a network failure. Queued writes stay queued and the
    /// next refusal asks the renewer again. `message` is the renewer's own
    /// text, for logs.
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
    /// The core panicked, or a listener it called did, and it caught the
    /// panic. A fault in the core, never the caller's input.
    Fault {
        message: String,
    },
}

impl MarfaError {
    pub fn message(&self) -> &str {
        match self {
            MarfaError::NotFound { message, .. }
            | MarfaError::Unauthorized { message, .. }
            | MarfaError::Forbidden { message, .. }
            | MarfaError::Validation { message, .. }
            | MarfaError::UnknownType { message, .. }
            | MarfaError::RateLimited { message, .. }
            | MarfaError::Server { message, .. }
            | MarfaError::Io { message }
            | MarfaError::Network { message }
            | MarfaError::Unnamed { message, .. }
            | MarfaError::Decoding { message }
            | MarfaError::Store { message }
            | MarfaError::StoreBusy { message }
            | MarfaError::Redirected { message, .. }
            | MarfaError::StorageFull { message }
            | MarfaError::SignedOut { message, .. }
            | MarfaError::NoKeychain { message }
            | MarfaError::NoServer { message }
            | MarfaError::NoCursor { message }
            | MarfaError::HydrationIncomplete { message }
            | MarfaError::NoCatalog { message }
            | MarfaError::WrongSchema { message, .. }
            | MarfaError::StoreDamaged { message, .. }
            | MarfaError::ReadingHandle { message }
            | MarfaError::UnsentDiffers { message, .. }
            | MarfaError::CopyExpired { message, .. }
            | MarfaError::StreamIncomplete { message, .. }
            | MarfaError::WrongServer { message, .. }
            | MarfaError::BytesAbsent { message, .. }
            | MarfaError::NoRoom { message, .. }
            | MarfaError::ContractMismatch { message, .. }
            | MarfaError::ServerTooOld { message, .. }
            | MarfaError::Canceled { message }
            | MarfaError::FirstSyncWaiting { message }
            | MarfaError::SyncPaused { message }
            | MarfaError::RenewalRefused { message, .. }
            | MarfaError::Invalid { message }
            | MarfaError::NotAnswerable { message }
            | MarfaError::Fault { message } => message,
        }
    }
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

impl std::fmt::Display for MarfaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

impl From<marfa_core::CoreError> for MarfaError {
    fn from(error: marfa_core::CoreError) -> Self {
        use marfa_core::CoreError as E;
        let message = error.to_string();
        let server = error.answer().map(ServerAnswer::from);
        match error {
            E::RenewalFailed(cause) => Self::from(*cause),
            E::NotFound { code, .. } => MarfaError::NotFound {
                code,
                message,
                server,
            },
            E::Unauthorized { code, .. } => MarfaError::Unauthorized {
                code,
                message,
                server,
            },
            E::Forbidden { code, .. } => MarfaError::Forbidden {
                code,
                message,
                server,
            },
            E::Validation { code, details, .. } => MarfaError::Validation {
                code,
                message,
                details: details.map(|details| JsonValue::from(*details)),
                server,
            },
            E::UnknownType { .. } => MarfaError::UnknownType { message, server },
            E::RateLimited {
                code,
                retry_after_seconds,
                ..
            } => MarfaError::RateLimited {
                code,
                message,
                retry_after_seconds,
                server,
            },
            E::Server {
                status,
                code,
                details,
                ..
            } => MarfaError::Server {
                status,
                code,
                message,
                details: details.map(|details| JsonValue::from(*details)),
                server,
            },
            E::Io(_) => MarfaError::Io { message },
            E::Network(_) | E::ConnectionRefused { .. } => MarfaError::Network { message },
            E::Unnamed { status, .. } => MarfaError::Unnamed {
                status,
                message,
                server,
            },
            E::Decoding(_) => MarfaError::Decoding { message },
            E::Store(_) => MarfaError::Store { message },
            E::StoreBusy(_) => MarfaError::StoreBusy { message },
            E::Redirected {
                origin,
                status,
                location,
            } => MarfaError::Redirected {
                origin,
                status,
                location,
                message,
                server,
            },
            E::StorageFull(_) => MarfaError::StorageFull { message },
            E::SignedOut { origin } => MarfaError::SignedOut { origin, message },
            E::NoKeychain(_) => MarfaError::NoKeychain { message },
            E::NoServer => MarfaError::NoServer { message },
            E::NoCursor => MarfaError::NoCursor { message },
            E::HydrationIncomplete => MarfaError::HydrationIncomplete { message },
            E::NoCatalog => MarfaError::NoCatalog { message },
            E::WrongSchema {
                path,
                reason,
                unsent,
                ..
            } => MarfaError::WrongSchema {
                path,
                reason,
                unsent,
                message,
            },
            E::ReadingHandle | E::OpenedToRead => MarfaError::ReadingHandle { message },
            E::StoreDamaged {
                path,
                reason,
                unsent,
                set_aside_stopped,
            } => MarfaError::StoreDamaged {
                path,
                reason,
                unsent,
                set_aside_stopped,
                message,
            },
            E::UnsentDiffers { path, unsent } => MarfaError::UnsentDiffers {
                path,
                unsent,
                message,
            },
            E::CopyExpired { reason, .. } => MarfaError::CopyExpired {
                reason,
                message,
                server,
            },
            E::StreamIncomplete { reason, .. } => MarfaError::StreamIncomplete {
                reason,
                message,
                server,
            },
            E::WrongServer { expected, got } => MarfaError::WrongServer {
                expected,
                got,
                message,
            },
            E::BytesAbsent { hash, reason } => MarfaError::BytesAbsent {
                hash,
                reason,
                message,
            },
            E::NoRoom { hash, size, free } => MarfaError::NoRoom {
                hash,
                size,
                free,
                message,
            },
            E::ContractMismatch {
                served,
                expected,
                status,
                write_sent,
                ..
            } => MarfaError::ContractMismatch {
                served,
                expected,
                status,
                write_sent,
                message,
                server,
            },
            E::ServerTooOld { served, oldest } => MarfaError::ServerTooOld {
                served,
                oldest,
                message,
            },
            E::Canceled => MarfaError::Canceled { message },
            E::FirstSyncWaiting => MarfaError::FirstSyncWaiting { message },
            E::SyncPaused => MarfaError::SyncPaused { message },
            E::RenewalRefused { reason, .. } => MarfaError::RenewalRefused {
                reason: reason.into(),
                message,
            },
            E::Invalid(_) => MarfaError::Invalid { message },
            E::NotAnswerable(_) => MarfaError::NotAnswerable { message },
            E::Fault(_) => MarfaError::Fault { message },
        }
    }
}

impl From<marfa_core::HydrateReport> for HydrateReport {
    fn from(report: marfa_core::HydrateReport) -> Self {
        HydrateReport {
            types: report.types,
            tier: report.tier.into(),
            edge_types: report.edge_types,
            items: report.items,
            edges: report.edges,
            pages: report.pages,
            pages_total: report.pages_total,
            resumed: report.resumed,
            restarted: report.restarted.map(|reason| reason.as_str().to_string()),
            in_place: report.in_place,
            cursor: report.cursor,
            registered_types: report.registered_types,
            unregistered_types: report
                .unregistered_types
                .into_iter()
                .map(|held| UnregisteredType {
                    id: held.id,
                    code: held.code,
                    message: held.message,
                })
                .collect(),
            replaced_types: report.replaced_types,
            unreplaced_types: report
                .unreplaced_types
                .into_iter()
                .map(|held| UnregisteredType {
                    id: held.id,
                    code: held.code,
                    message: held.message,
                })
                .collect(),
        }
    }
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

impl From<SliceTier> for marfa_core::SliceTier {
    fn from(tier: SliceTier) -> Self {
        match tier {
            SliceTier::Library => marfa_core::SliceTier::Library,
            SliceTier::Feed => marfa_core::SliceTier::Feed,
            SliceTier::All => marfa_core::SliceTier::All,
        }
    }
}

impl From<marfa_core::SliceTier> for SliceTier {
    fn from(tier: marfa_core::SliceTier) -> Self {
        match tier {
            marfa_core::SliceTier::Library => SliceTier::Library,
            marfa_core::SliceTier::Feed => SliceTier::Feed,
            marfa_core::SliceTier::All => SliceTier::All,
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

pub(crate) fn listing(listed: marfa_core::Rows<(marfa_core::Item, marfa_core::Shown)>) -> Listing {
    Listing {
        completeness: listed.completeness.into(),
        rows: packed::pack(&listed.rows),
    }
}

pub(crate) fn found(found: marfa_core::Rows<(marfa_core::SearchHit, marfa_core::Shown)>) -> Found {
    Found {
        completeness: found.completeness.into(),
        hits: found
            .rows
            .into_iter()
            .map(|(hit, shown)| SearchHit {
                item: item(hit.item, shown),
                score: hit.score,
                snippet: hit.snippet,
            })
            .collect(),
    }
}

/// `shown` is what the core's catalog says the item shows.
fn item(item: marfa_core::Item, shown: marfa_core::Shown) -> Item {
    Item {
        id: item.id,
        r#type: item.r#type,
        properties: item.properties.into(),
        state: item.state.into(),
        tier: item.tier.map(Into::into),
        version: item.version,
        schema_version: item.schema_version,
        source: item.source,
        source_id: item.source_id,
        occurred_at: item.occurred_at,
        created_at: item.created_at,
        updated_at: item.updated_at,
        tags: item.tags,
        capture_latitude: item.capture_latitude,
        capture_longitude: item.capture_longitude,
        trashed_at: item.trashed_at,
        read_only: item.read_only,
        title: shown.title,
        body: shown.body,
        unreadable_properties: shown.unreadable_properties,
    }
}

/// `unreadable_properties` is why the edge has none, where the read kept an
/// edge whose stored properties it could not read.
fn edge(edge: marfa_core::Edge, unreadable_properties: Option<String>) -> Edge {
    Edge {
        id: edge.id,
        from_id: edge.from_id,
        to_id: edge.to_id,
        edge_type: edge.edge_type,
        properties: edge.properties.into(),
        version: edge.version,
        created_at: edge.created_at,
        updated_at: edge.updated_at,
        unreadable_properties,
    }
}

impl From<ListFilters> for marfa_core::ListFilters {
    fn from(filters: ListFilters) -> Self {
        marfa_core::ListFilters {
            types: filters.types,
            states: filters
                .states
                .map(|states| states.into_iter().map(Into::into).collect()),
            all_states: filters.all_states,
            tier: filters.tier.map(Into::into),
            tags: filters.tags,
            occurred_after: filters.occurred_after,
            occurred_before: filters.occurred_before,
            source: filters.source,
            updated_after: filters.updated_after,
            updated_before: filters.updated_before,
            filter: filters.filter,
            beneath: filters.beneath,
            limit: filters.limit,
            offset: filters.offset,
        }
    }
}

impl Sort {
    fn named(self, filters: &marfa_core::ListFilters) -> Option<marfa_core::Sort> {
        marfa_core::Sort::named(
            self.field.map(|field| match field {
                SortField::CreatedAt => marfa_core::SortField::CreatedAt,
                SortField::UpdatedAt => marfa_core::SortField::UpdatedAt,
                SortField::OccurredAt => marfa_core::SortField::OccurredAt,
                SortField::Property { name } => marfa_core::SortField::Property(name),
            }),
            self.direction.map(|direction| match direction {
                SortDirection::Ascending => marfa_core::SortDirection::Ascending,
                SortDirection::Descending => marfa_core::SortDirection::Descending,
            }),
            filters,
        )
    }
}

impl From<marfa_core::WriteKind> for WriteKind {
    fn from(kind: marfa_core::WriteKind) -> Self {
        use marfa_core::WriteKind as K;
        match kind {
            K::CreateItem => WriteKind::CreateItem,
            K::UpdateItem => WriteKind::UpdateItem,
            K::DeleteItem => WriteKind::DeleteItem,
            K::RestoreItem => WriteKind::RestoreItem,
            K::TransitionItem => WriteKind::TransitionItem,
            K::CreateEdge => WriteKind::CreateEdge,
            K::UpdateEdge => WriteKind::UpdateEdge,
            K::DeleteEdge => WriteKind::DeleteEdge,
            K::ReplaceTags => WriteKind::ReplaceTags,
            K::AddTag => WriteKind::AddTag,
            K::RemoveTag => WriteKind::RemoveTag,
            K::WriteExtension => WriteKind::WriteExtension,
            K::DeleteExtension => WriteKind::DeleteExtension,
            K::UploadBlob => WriteKind::UploadBlob,
            K::WriteRows => WriteKind::WriteRows,
            K::UndoRows => WriteKind::UndoRows,
        }
    }
}

impl From<marfa_core::BlockedReason> for BlockedReason {
    fn from(reason: marfa_core::BlockedReason) -> Self {
        use marfa_core::BlockedReason as R;
        match reason {
            R::CredentialRefused => BlockedReason::CredentialRefused,
            R::KeySpent => BlockedReason::KeySpent,
            R::AncestorUnavailable => BlockedReason::AncestorUnavailable,
            R::ConflictUnresolved => BlockedReason::ConflictUnresolved,
            R::FailingAlone => BlockedReason::FailingAlone,
            R::InstanceChanged => BlockedReason::InstanceChanged,
            R::RecordUnread => BlockedReason::RecordUnread,
            R::ServerRestored => BlockedReason::ServerRestored,
        }
    }
}

impl From<BlockedReason> for marfa_core::BlockedReason {
    fn from(reason: BlockedReason) -> Self {
        use marfa_core::BlockedReason as R;
        match reason {
            BlockedReason::CredentialRefused => R::CredentialRefused,
            BlockedReason::KeySpent => R::KeySpent,
            BlockedReason::AncestorUnavailable => R::AncestorUnavailable,
            BlockedReason::ConflictUnresolved => R::ConflictUnresolved,
            BlockedReason::FailingAlone => R::FailingAlone,
            BlockedReason::InstanceChanged => R::InstanceChanged,
            BlockedReason::RecordUnread => R::RecordUnread,
            BlockedReason::ServerRestored => R::ServerRestored,
        }
    }
}

impl From<SearchFilters> for marfa_core::SearchFilters {
    fn from(filters: SearchFilters) -> Self {
        marfa_core::SearchFilters {
            states: filters
                .states
                .map(|states| states.into_iter().map(Into::into).collect()),
            all_states: filters.all_states,
            types: filters.types,
            tier: filters.tier.map(Into::into),
            tags: filters.tags,
            occurred_after: filters.occurred_after,
            occurred_before: filters.occurred_before,
            filter: filters.filter,
            beneath: filters.beneath,
        }
    }
}

impl From<marfa_core::Refusal> for Refusal {
    fn from(refusal: marfa_core::Refusal) -> Self {
        Refusal {
            reason: refusal.reason,
            code: refusal.code,
            message: refusal.message,
            fields: refusal
                .fields
                .into_iter()
                .map(|field| FieldRefusal {
                    field: field.field,
                    message: field.message,
                })
                .collect(),
            trashed: refusal.trashed,
            grant: refusal.grant.map(|grant| MissingGrant {
                kind: match grant.kind {
                    marfa_core::GrantKind::Type => GrantKind::Type,
                    marfa_core::GrantKind::EdgeType => GrantKind::EdgeType,
                    marfa_core::GrantKind::Extension => GrantKind::Extension,
                },
                name: grant.name,
                level: match grant.level {
                    marfa_core::GrantLevel::Read => GrantLevel::Read,
                    marfa_core::GrantLevel::Write => GrantLevel::Write,
                },
            }),
            request_limit: refusal.request_limit.map(|limit| RequestLimit {
                size: limit.size,
                limit: limit.limit,
            }),
        }
    }
}

/// The verdict, and whether the write waits behind another instead.
fn crossed(outcome: Option<marfa_core::Outcome>) -> (Option<Verdict>, bool) {
    use marfa_core::Outcome as O;
    let verdict = match outcome {
        None => return (None, false),
        Some(O::Waiting) => return (None, true),
        Some(O::Accepted) => Verdict::Accepted,
        Some(O::Merged { fields }) => Verdict::Merged { fields },
        Some(O::Conflicted {
            sibling_id,
            fields,
            conflicts,
        }) => Verdict::Conflicted {
            sibling_id,
            fields,
            conflicts: conflicts
                .into_iter()
                .map(|conflict| RowConflict {
                    row: conflict.row,
                    column: conflict.column,
                })
                .collect(),
        },
        Some(O::Refused(refusal)) => Verdict::Refused {
            refusal: refusal.into(),
        },
        Some(O::Blocked { reason, refusal }) => Verdict::Blocked {
            reason: reason.into(),
            refusal: refusal.map(Into::into),
        },
        Some(O::Dead) => Verdict::Dead,
    };
    (Some(verdict), false)
}

fn queued(write: marfa_core::QueuedWrite) -> Result<QueuedWrite, MarfaError> {
    let (verdict, waiting) = crossed(write.outcome()?);
    Ok(QueuedWrite {
        verdict,
        waiting,
        body: match write.body {
            serde_json::Value::Object(map) => map.into(),
            _ => JsonObject::default(),
        },
        id: write.id,
        kind: write.kind.into(),
        item_id: write.item_id,
        to_id: write.to_id,
        edge_id: write.edge_id,
        namespace: write.namespace,
        tag: write.tag,
        blob: write.blob,
        base_version: write.base_version,
        idempotency_key: write.idempotency_key,
        depends_on: write.depends_on,
        follows: write.follows,
        answer: write.answer.as_deref().map(json::answer),
        refusals: write.refusals,
        environmental_streak: write.environmental_streak,
        last_failure: write.last_failure.map(|failure| LastFailure {
            status: failure.status,
            text: failure.text,
        }),
        seq: write.seq,
        queued_at: write.queued_at,
        answered_at: write.answered_at,
        answered_after_seq: write.answered_after_seq,
    })
}

fn drained(report: marfa_core::DrainReport) -> Result<DrainReport, MarfaError> {
    let mut verdicts = Vec::with_capacity(report.verdicts.len());
    for entry in report.verdicts {
        verdicts.push(DrainVerdict {
            verdict: crossed(entry.outcome()?).0,
            id: entry.id,
            kind: entry.kind.into(),
            item_id: entry.item_id,
            edge_id: entry.edge_id,
            refusals: entry.refusals,
            replayed: entry.replayed,
        });
    }
    Ok(DrainReport {
        answered: report.answered as u64,
        held: report.held as u64,
        undelivered: report.undelivered as u64,
        unsent: report.unsent as u64,
        unmade: report.unmade as u64,
        unavailable: report.unavailable,
        verdicts,
        stopped: report.stopped,
        unclaimed_sources: report.unclaimed_sources,
        retry_after_seconds: report.retry_after_seconds,
    })
}

/// Where a blob's bytes are held. No trim in this process takes them while
/// this is held, so a caller that waits for it on another thread holds it
/// until it has opened the path.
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

/// A local copy of a slice of one server. Every method blocks; call from off
/// the main thread.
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

/// What a held stream changed in the copy, what became of the server, or
/// what became of the queue it drained then. `cursor` is the cursor held
/// after it.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum Change {
    /// An event the stream applied, by the event's type, with the item or
    /// edge it was about.
    Applied {
        event: String,
        item_id: Option<String>,
        edge_id: Option<String>,
        cursor: String,
    },
    /// A stream it opened read a catalog that differs from the one held.
    CatalogChanged { cursor: String },
    /// No stream can be had, told once until one is had again. `reason` is
    /// the failure, such as the network failing, a rate limit, a failing
    /// server or a refusal naming no contract.
    ServerUnreachable { reason: MarfaError, cursor: String },
    /// A stream is had again. Where a drain has work queued, the follow
    /// drains once and tells `QueueDrained` or `QueueNotDrained`.
    ServerReachable { cursor: String },
    /// The queue was drained once a stream was had again, and what that
    /// drain did, as `drain` returns it.
    QueueDrained { report: DrainReport, cursor: String },
    /// The drain started once a stream was had again ended with `error`.
    /// The answers it had recorded stay recorded.
    QueueNotDrained { error: MarfaError, cursor: String },
    /// Told by a watch of a reading handle: another process saved to the
    /// store, which now has this data version.
    Saved { data_version: i64, cursor: String },
    /// Told by a watch, once, when what feeds it fails. A follow that failed
    /// holds no stream until the next hydration or catch-up; a reading
    /// handle's reads go on, and the first that works is told as `Saved`.
    WatchFailed { reason: MarfaError, cursor: String },
    /// The follow finished filling this table or found it over the cap.
    TableFilled {
        item_id: String,
        table: String,
        cursor: String,
    },
}

impl From<&marfa_core::Change> for Change {
    fn from(change: &marfa_core::Change) -> Self {
        let cursor = change.cursor.clone();
        match &change.event {
            marfa_core::ChangeEvent::Applied(event) => Change::Applied {
                event: event.clone(),
                item_id: change.item_id.clone(),
                edge_id: change.edge_id.clone(),
                cursor,
            },
            marfa_core::ChangeEvent::CatalogChanged => Change::CatalogChanged { cursor },
            marfa_core::ChangeEvent::ServerUnreachable(reason) => Change::ServerUnreachable {
                reason: reason.clone().into(),
                cursor,
            },
            marfa_core::ChangeEvent::ServerReachable => Change::ServerReachable { cursor },
            marfa_core::ChangeEvent::QueueDrained(report) => match drained(report.clone()) {
                Ok(report) => Change::QueueDrained { report, cursor },
                // A report whose verdict cannot be read is told as a drain
                // that failed with that error.
                Err(error) => Change::QueueNotDrained { error, cursor },
            },
            marfa_core::ChangeEvent::QueueNotDrained(error) => Change::QueueNotDrained {
                error: error.clone().into(),
                cursor,
            },
            marfa_core::ChangeEvent::Saved(data_version) => Change::Saved {
                data_version: *data_version,
                cursor,
            },
            marfa_core::ChangeEvent::WatchFailed(reason) => Change::WatchFailed {
                reason: reason.clone().into(),
                cursor,
            },
            marfa_core::ChangeEvent::TableFilled(table) => Change::TableFilled {
                item_id: change.item_id.clone().unwrap_or_default(),
                table: table.clone(),
                cursor,
            },
        }
    }
}

/// What an app hands `follow` or `watch`: told of each change as it lands, on a
/// thread of the core's, and once when the stream ends, with the error that
/// ended it or none where it was stopped.
#[uniffi::export(with_foreign)]
pub trait ChangeListener: Send + Sync {
    fn changed(&self, change: Change);
    fn ended(&self, error: Option<MarfaError>);
}

/// A held stream, a folder's watch, or a place in a store's watch, stopped by
/// `stop` or by letting it go. A follow ends within a quarter second of either;
/// a folder's watch within about a second, or once the pass under way is done.
/// `ended` is called once it has.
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

/// The thread holds the core, and with it the writer's claim on the store,
/// so a subscription nobody holds any more must end it. A place in a watch
/// leaves it when dropped.
impl Drop for Subscription {
    fn drop(&mut self) {
        if let Ending::Flag(stop) = &self.ending {
            stop.store(true, Ordering::Relaxed);
        }
    }
}

/// Hands a watch's changes to an app's listener.
struct Telling(Arc<dyn ChangeListener>);

impl marfa_core::WatchListener for Telling {
    fn changed(&self, change: &marfa_core::Change) {
        self.0.changed(change.into());
    }

    fn ended(&self, error: Option<marfa_core::CoreError>) {
        self.0.ended(error.map(Into::into));
    }
}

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
    /// Holds the event stream open on a thread of its own and applies each
    /// event as it arrives, telling `listener` of each change. On a copy
    /// never hydrated, or whose hydration was interrupted, it waits, asking
    /// the server nothing, until a hydration completes; an expired copy is
    /// refused. `told_unreachable` says the app was last told
    /// `ServerUnreachable` by a follow before this one, so this one tells
    /// `ServerReachable` when a stream first takes an event or goes live.
    /// Each time it tells `ServerReachable` with work queued for a drain, it
    /// drains once, after any drain under way, and tells `QueueDrained` or
    /// `QueueNotDrained`; `ended` follows that drain's end.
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

    /// Which handle this process holds: the one that may write, or a second
    /// opener that reads and refuses every write. Not `handle`, which the
    /// generated Swift object already uses for its own pointer.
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
        /// Opens a store another process writes, to read it only: never the
        /// writer, never a write, and a path with no store is refused.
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
        /// reading handle tells `Saved` each time another process saves. A
        /// hydration or catch-up takes the stream for its duration and gives it
        /// back, and no listener is told of the gap.
        ///
        /// A listener hears what changes after it joins, and is first told the
        /// outage or failure that holds then. `told_unreachable` says the app was
        /// last told `ServerUnreachable` by an earlier watch, so it is told
        /// `ServerReachable` once the server is reached, and not
        /// `ServerUnreachable` again before. A request that reaches the server
        /// tells `ServerReachable` to a listener that was told it did not:
        /// the follow's, a hydration's or catch-up's that succeeded, or a drain's
        /// that answered a write. A follow that fails ends no listener: each is
        /// told `WatchFailed` once, and no stream is held until the next
        /// hydration or catch-up. The first stream the watch has after the server
        /// was lost, or after a drain left a write undelivered, is drained to
        /// once, and the drain is told as `follow` tells it.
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

        /// Only the writer creates a missing store. Omit both `url` and `key` for offline use.
        /// With both set, `renewer` can refresh a key the server refuses.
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

        /// Replaces the store at `path` that `open` refuses with `WrongSchema`
        /// by an empty one, and opens it, taking `url`, `key` and `renewer` as
        /// `open` does. Refuses with `ReadingHandle` while another process
        /// writes the store, with `WrongSchema` and its `unsent` count while it
        /// holds a write the server has not taken, and with `Invalid` where
        /// `open` would not refuse it, leaving the store as it is. The new store
        /// keeps only the old store's file budget, so what else only the old store
        /// held, such as pins, is lost: read it first.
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

        /// Replaces the local copy with the declared types at `tier`, one tier or
        /// `all` for both. `["*"]` alone is every type but the hidden ones (`system.*`
        /// and `app.*`), hydrated in
        /// one pass with no need to read the catalog and name its types first;
        /// beside hidden types it adds them, and beside any other type it is
        /// refused `invalid`.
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
        /// With `in_place_only`, it fills only a copy whose cursor aged out, and
        /// only in place: where the instance, the key's reach or the slice has
        /// changed, the server was restored to an earlier point, or the copy is
        /// not stale, it is refused `copy_expired` with the reason
        /// (`instance_changed`, `reach_changed`, `slice_changed`,
        /// `head_past_log` or `not_stale`) before it changes anything, and the
        /// copy, its queue and its files stay as they were. Where the server
        /// refuses the credential or the reach, the stale copy still ends,
        /// keeping its queue, which can also carry `reach_changed`: read
        /// `status().hydration` before offering to keep the copy stale, since a refused
        /// fill leaves a stale copy `stale` and an ended copy is `expired`.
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

        /// Declares the types this app saves, each an object with its `id`, its
        /// `fields` and whatever else a type carries. A copy that has never
        /// reached a server checks what it queues against them and the types
        /// Marfa ships, and a hydration registers the ones the instance lacks,
        /// where the key may. An app declares only types under `app.`. The call
        /// is the app's whole set and replaces every earlier declaration. A set
        /// that names a type outside `app.`, or one id twice, throws `Invalid`.
        pub fn declare_types(&self, types: Vec<JsonObject>) -> Result<(), MarfaError> {
            let parsed = types
                .into_iter()
                .map(|declaration| declaration.into_map().map(serde_json::Value::Object))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(self.inner.declare_types(&parsed)?)
        }

        /// The declarations this copy holds, with the empty `fields` and the
        /// `version` a registration needs filled in where the app left them out.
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

        /// Holds one row by id whatever the slice says of it, read now. An item
        /// in the bin throws `NotFound` with the code `trashed`.
        pub fn pin(&self, id: String) -> Result<PinReport, MarfaError> {
            Ok(PinReport {
                pinned: true,
                was_pinned: self.inner.pin(&id)?,
            })
        }

        /// Stops holding a row by id; one the slice does not take goes, unless
        /// writes to it still wait.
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

        /// Without a `sort` the list is newest created first, oldest changed
        /// first where `updated_after` is set, or newest binned first for the bin
        /// alone.
        pub fn list(&self, filters: ListFilters, sort: Option<Sort>) -> Result<Listing, MarfaError> {
            let filters = filters.into();
            let sort = sort.and_then(|sort| sort.named(&filters));
            Ok(listing(self.inner.list_kept(&filters, sort)?))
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

        pub fn edges_of_type(&self, edge_type: String) -> Result<Vec<Edge>, MarfaError> {
            Ok(self
                .inner
                .edges_of_type_kept(&edge_type)?
                .into_iter()
                .map(|(held, why)| edge(held, why))
                .collect())
        }

        /// The ID of the item a conflicted copy was made from, or `nil` where
        /// `id` is not a held conflicted copy outside the bin.
        pub fn original_of_conflicted_copy(&self, id: String) -> Result<Option<String>, MarfaError> {
            Ok(self.inner.original_of_conflicted_copy(&id)?)
        }

        /// The held conflicted copies made from `id` that are outside the bin,
        /// oldest link first.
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

        /// The name and preview text of each item, in order, by the copy's
        /// held catalog and rows. An unknown type is named by the fallback fields. An
        /// item given with its id is named after its host where it is a part
        /// the copy holds a host for.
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

        /// The server's item types and edge types, read from it now, so an app
        /// can choose a slice before a first hydration. Nothing in the copy
        /// changes. `NoServer` for a copy with no server.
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

        /// Changes an item in the local copy and queues the change, based on a
        /// version read before the one the copy holds now, which the server
        /// merges the change against.
        pub fn update_item_as_read(&self, id: String, edit: Edit) -> Result<QueuedWrite, MarfaError> {
            queued(self.inner.update_item_as_read(&id, &edit.core()?)?)
        }

        /// Moves an item to the bin locally and queues the delete.
        pub fn delete_item(&self, id: String) -> Result<QueuedWrite, MarfaError> {
            queued(self.inner.delete_item(&id)?)
        }

        /// Destroys an item in the bin on the server now, never queued, and
        /// takes it, its edges and its pin out of the copy once the server
        /// accepts it. Sent at `version`, the one the caller was shown, such as
        /// a bin entry's, or else the version the copy holds, and only with no
        /// write to the item waiting. Before anything is sent it throws
        /// `NotFound` with `not_held` for an item the copy does not hold where no
        /// version is named, `Validation` with `invalid_transition` for one the
        /// copy shows outside the bin, and `Invalid` while a write waits.
        /// Every error leaves the copy and the queue as they were, but
        /// `CopyExpired` for another instance at the origin. `Network` means the
        /// server was not reached or did not answer, and in the second case it
        /// may have purged the item, which its event then shows. The server
        /// refuses an item it does not hold in the bin `Validation` with
        /// `invalid_transition`, one that moved since the copy read it `Server`
        /// with the status 409 and `version_conflict`, and a key without
        /// `items.purge`, or without write on the item's type, `Forbidden`.
        pub fn purge_item(&self, id: String, version: Option<i64>) -> Result<(), MarfaError> {
            Ok(self.inner.purge_item(&id, version)?)
        }

        /// A page of the server's bin, newest binned first, read online and held
        /// nowhere in the copy. Offline it throws `Network`, and `NoServer` for a copy with
        /// none.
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

        /// Takes an item out of the bin and queues the restore: locally where the
        /// copy holds it, and by id where it does not, the item arriving once the
        /// server answers where the slice takes it.
        pub fn restore_item(&self, id: String) -> Result<QueuedWrite, MarfaError> {
            queued(self.inner.restore_item(&id)?)
        }

        /// Moves an item to another lifecycle state. With `from`, the state
        /// the person saw it in, throws `state_conflict` and queues nothing
        /// where the copy shows another.
        #[uniffi::method(default(from = None))]
        pub fn transition_item(
            &self,
            id: String,
            state: ItemState,
            from: Option<ItemState>,
        ) -> Result<QueuedWrite, MarfaError> {
            queued(self.inner.transition_item_from(&id, state.into(), from.map(Into::into))?)
        }

        /// Throws the error `create_edge` would throw for `draft` now, and
        /// queues nothing. Returning is not the server's verdict, which a queued
        /// edge still meets.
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

        /// Throws the error `update_edge` would throw for a move of edge `id`'s
        /// end now, whatever version the edit would carry, and queues nothing. A
        /// move onto the end the edge holds already changes nothing and returns.
        /// Returning is not the server's verdict, which a queued move still meets.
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

        /// Answers `nil` for an edit that names no property and no new end, which
        /// queues no write.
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

        /// Writes one extension namespace, as its own write. `read_revision`
        /// is the namespace's `revision` as a read answered it; the server
        /// then refuses the write if the namespace changed since.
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

        /// Removes one extension namespace, guarded by `read_revision` as a
        /// write is.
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

        /// Attaches a file to an item: its upload, a file item naming the bytes,
        /// and an `attached-to` edge, three queued writes.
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

        /// Adds a file as an item of its own, attached to nothing: its upload and
        /// a file item naming the bytes, and a write for each tag.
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

        /// Each link and each embed of a file in an item's body, with the item it
        /// names or why it names none yet, from the copy alone. An item the copy
        /// does not hold throws `NotFound`.
        pub fn body_links(&self, id: String) -> Result<BodyLinks, MarfaError> {
            Ok(self.inner.body_links(&id)?.into())
        }

        /// What each of `targets`, the text between a link's brackets as
        /// `link_parts` gives it, could name from the copy alone, in order. With
        /// `item`, each is read as a link in that item's body: `Bound` where
        /// saving it there would make its edge. An item the copy does not hold
        /// throws `NotFound`.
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

        /// The text that embeds the file item `file` in the body of `id`, which
        /// names that file alone; throws `Invalid` where no embed can.
        pub fn embed_text(&self, id: String, file: String) -> Result<String, MarfaError> {
            Ok(self.inner.embed_text(&id, &file)?)
        }

        /// Where a blob's bytes are held, fetching them first where this store
        /// does not hold them yet. Refused `BytesAbsent` where they can be
        /// neither read nor fetched. No trim in this process takes the bytes
        /// until the answer is released; after that a trim may, so open the path
        /// before releasing it.
        pub fn blob(&self, hash: String) -> Result<Arc<BlobPath>, MarfaError> {
            Ok(Arc::new(BlobPath {
                inner: self.inner.blob(&hash)?,
            }))
        }

        /// The cache of fetched files: its setting, the budget in force and the
        /// bytes held.
        pub fn file_cache(&self) -> Result<FileCache, MarfaError> {
            Ok(self.inner.file_cache()?.into())
        }

        /// Chooses the cache's budget, trims to it at once and answers the bytes
        /// the trim took. Refused to a reading handle.
        pub fn set_file_budget(&self, budget: FileBudget) -> Result<u64, MarfaError> {
            Ok(self.inner.set_file_budget(budget.into())?)
        }

        /// Trims the cache to its budget now and answers the bytes it took.
        /// Refused to a reading handle.
        pub fn trim_files(&self) -> Result<u64, MarfaError> {
            Ok(self.inner.trim_files()?)
        }

        /// Removes every file the cache holds that can be fetched again and
        /// answers the bytes it took, leaving the budget as it was. Keeps the
        /// files of attachments, queued uploads and reads in progress, and the
        /// part of a file a fetch is writing. Takes nothing and fails where the
        /// cache, the queue or the attachments cannot be read. Refused to a
        /// reading handle.
        pub fn remove_fetched_files(&self) -> Result<u64, MarfaError> {
            Ok(self.inner.remove_fetched_files()?)
        }

        /// Fetches the bytes of every file attached to an item the copy holds
        /// that the cache does not hold whole, smallest first, and answers what
        /// it fetched and the attachments after it, resuming the part of one an
        /// earlier fetch left. Waits out a server that asks for a wait of a
        /// minute or less, and stops at the first the disk has no room for, once
        /// the server cannot be reached, or once it asks for a longer wait; one
        /// that fails otherwise is passed over. Run after a hydration and after
        /// a catch-up. Refused to a reading handle and for a folder's copy.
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

        /// The thumbnail an item carries, from the copy with no request; none
        /// where its type declares none or it carries none. An item the copy does
        /// not hold throws `NotFound` with the code `not_held`, and a held value
        /// that is not a thumbnail throws `Decoding` naming the item.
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

        /// Sends a blocked or dead write again. It keeps its idempotency key
        /// unless it was blocked `key_spent`, `conflict_unresolved` or
        /// `ancestor_unavailable`, which go under a fresh one. Answers whether
        /// the row was one a release applies to.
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

        /// Clears the writes the server has answered, and says how many went. A
        /// refused write that carried content stays until it is discarded.
        pub fn forget_answered(&self) -> Result<u64, MarfaError> {
            Ok(self.inner.forget_answered()? as u64)
        }

        /// Clears only the named writes, under the rules `forget_answered`
        /// keeps, and says how many went. Every other answered write stays, so an
        /// app clears just the answers it has read; an id that names no write, or
        /// one not answered, is ignored.
        pub fn forget_answered_ids(&self, ids: Vec<String>) -> Result<u64, MarfaError> {
            Ok(self.inner.forget_answered_ids(&ids)? as u64)
        }

        /// Clears what `forget_answered` clears and returns each write it took,
        /// as `queue` showed it, in one step: two callers taking at once never
        /// both get one answer, and none is cleared unreturned. A refused write
        /// that carried content stays until it is discarded.
        pub fn take_answered(&self) -> Result<Vec<QueuedWrite>, MarfaError> {
            self.inner
                .take_answered()?
                .into_iter()
                .map(queued)
                .collect()
        }

        /// Takes a refused write out of the queue, with the content it carried.
        /// Answers whether the row was one a discard takes: refused, and with no
        /// write still waiting on it, or a create refused onto a row its natural
        /// key names that no read has found, whose waiting writes it refuses
        /// unsent. A create's discard first waits for a drain already running to
        /// end.
        pub fn discard(&self, id: String) -> Result<bool, MarfaError> {
            Ok(self.inner.discard(&id)?)
        }
    }
}

guarded! {
    /// Removes the store at `path`: the store, its log, the bytes it fetched and
    /// its writer lock, and nothing else beside it, unlinking a symbolic link at
    /// any of those names rather than what it leads to. A store of any schema is
    /// removed, including one `open` refuses with `WrongSchema`. Drop every `Core`
    /// on the store first.
    ///
    /// `confirmation` is the one `readUnsent` gave with the writes the person was
    /// shown and agreed to lose. Throws `UnsentDiffers`, leaving the store as it
    /// was, unless the writes it holds that the server has not taken are those,
    /// with every field `readUnsent` shows unchanged; a store whose writes cannot
    /// be read is never removed. Throws `ReadingHandle` while another process,
    /// or another `Core` in this one, writes the store, and `Invalid` for a
    /// folder's store. With nothing at `path`, `readUnsent` shows no writes, and
    /// removing with its confirmation takes what a removal stopped part way left
    /// there. A process that only reads the store does not stop the removal and
    /// keeps showing the old copy until it reopens.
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
    /// Reads every page of the store at `path`, and checks each index against its
    /// rows. Throws `StoreDamaged`, naming it and how many writes its queue holds
    /// that the server has not taken, where SQLite cannot read it, `WrongSchema` where another build made it, and
    /// `ReadingHandle` while another process, or another `Core` in this one,
    /// writes it. Changes nothing, and reads the whole file, so it takes longer
    /// the larger the store.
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

/// The writes a store holds that the server has not taken, and the
/// confirmation `removeStore` takes to lose exactly these.
#[derive(uniffi::Record)]
pub struct UnsentWrites {
    /// In queue order.
    pub writes: Vec<UnsentWrite>,
    /// Opaque; pass it to `removeStore` unchanged.
    pub confirmation: String,
}

guarded! {
    /// Lists the unsent writes of a store of any build, a refused one included,
    /// with the confirmation `removeStore` takes; see BINDINGS.md for refusals.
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
    /// Whether every write the old queue holds was found, and every record
    /// that decides how a carried write is sent, and of the bytes an earlier
    /// set-aside keeps, was read; where not, or where a write did not read,
    /// the store set aside may hold more, and every byte the cache held as
    /// it was set aside stays until that store is removed or moved from
    /// where the set-aside put it.
    pub whole: bool,
    /// The carried writes held blocked `recordUnread`, because a record that
    /// decides how each is sent could not be read; release one to send it
    /// without that record. Where the store is built from another instance
    /// than the one the write was made for, or that one cannot be told, a
    /// release holds it `instanceChanged` instead.
    pub record_unread: u64,
}

guarded! {
    /// Sets aside the store at `path`, which `open` refuses with `StoreDamaged`:
    /// moves it and its logs to `<path>.damaged-<n>` beside it (beside the file
    /// a symbolic link at `path` leads to), never deleting them, and makes a new store at `path` that carries every write its queue
    /// lets be read, under its id and idempotency key, with its body, base
    /// version and verdict, and the server and instance it was built from. Drop
    /// every `Core` on the store first. The new store holds no copy: hydrate it,
    /// then drain, to send what it carries. Throws `Invalid` for a store that
    /// opens as it is or a folder's store, `WrongSchema` for a store another
    /// build made, and `ReadingHandle` while another process writes it. One that
    /// stopped part way is finished by calling again.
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

/// Every link in `text` in order, repeats included, split as Marfa reads
/// it, with each part's place in the text. Needs no store.
// unguarded: a pure parse of the text given, with no store to fail and no error in its answer to carry a fault.
#[uniffi::export]
pub fn link_parts(text: String) -> Vec<LinkParts> {
    marfa_core::link_parts(&text)
        .into_iter()
        .map(Into::into)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_error_crosses_with_the_code_the_core_names_it_by() {
        use marfa_core::CoreError as E;
        let text = || "text".to_string();
        let all = vec![
            E::NotFound {
                server: None,
                code: text(),
                message: text(),
            },
            E::Unauthorized {
                server: None,
                code: text(),
                message: text(),
            },
            E::Forbidden {
                server: None,
                code: text(),
                message: text(),
            },
            E::Validation {
                server: None,
                code: text(),
                message: text(),
                details: None,
            },
            E::UnknownType {
                message: text(),
                server: None,
            },
            E::RateLimited {
                code: text(),
                message: text(),
                retry_after_seconds: None,
                details: None,
                request_id: None,
            },
            E::Server {
                status: 500,
                code: text(),
                message: text(),
                details: None,
                request_id: None,
            },
            E::Io(text()),
            E::Network(text()),
            E::Unnamed {
                origin: text(),
                status: 502,
                retry_after_seconds: None,
            },
            E::Decoding(text()),
            E::SignedOut { origin: text() },
            E::NoKeychain(text()),
            E::StorageFull(text()),
            E::Store(text()),
            E::StoreBusy(text()),
            E::Redirected {
                origin: text(),
                status: 302,
                location: None,
            },
            E::NoServer,
            E::NoCursor,
            E::HydrationIncomplete,
            E::NoCatalog,
            E::ReadingHandle,
            E::FirstSyncWaiting,
            E::SyncPaused,
            E::WrongSchema {
                path: text(),
                reason: text(),
                unsent: None,
                folder: None,
                release: None,
            },
            E::StoreDamaged {
                path: text(),
                reason: text(),
                unsent: None,
                set_aside_stopped: false,
            },
            E::UnsentDiffers {
                path: text(),
                unsent: None,
            },
            E::CopyExpired {
                reason: text(),
                server: None,
            },
            E::StreamIncomplete {
                reason: text(),
                server: None,
            },
            E::WrongServer {
                expected: text(),
                got: text(),
            },
            E::BytesAbsent {
                hash: text(),
                reason: text(),
            },
            E::NoRoom {
                hash: text(),
                size: 5,
                free: 3,
            },
            E::ContractMismatch {
                origin: text(),
                served: None,
                expected: 1,
                status: None,
                write_sent: false,
                refusal: marfa_core::ContractRefusal::Unread,
            },
            E::ServerTooOld {
                served: "0.0.74".into(),
                oldest: "0.0.78".into(),
            },
            E::RenewalRefused {
                reason: marfa_core::RenewalFailure::Refused,
                message: text(),
            },
            E::Invalid(text()),
            E::NotAnswerable(text()),
            E::Fault(text()),
            E::Canceled,
        ];
        for error in &all {
            assert_eq!(MarfaError::from(error.clone()).code(), error.code());
        }
        let mut named: Vec<&str> = all.iter().map(E::code).collect();
        named.sort_unstable();
        let mut listed: Vec<&str> = marfa_core::ERROR_CODES.to_vec();
        listed.sort_unstable();
        assert_eq!(named, listed, "a code of the core's has no case here");
        let wrapped = E::RenewalFailed(Box::new(E::Forbidden {
            server: None,
            code: text(),
            message: text(),
        }));
        assert_eq!(MarfaError::from(wrapped.clone()).code(), wrapped.code());
    }

    #[test]
    fn a_change_crosses_as_its_own_kind() {
        let change = |event, item: Option<&str>| {
            Change::from(&marfa_core::Change {
                event,
                item_id: item.map(str::to_string),
                edge_id: None,
                cursor: "11".into(),
            })
        };
        use marfa_core::ChangeEvent as E;
        assert_eq!(
            change(E::TableFilled("steps".into()), Some("item")),
            Change::TableFilled {
                item_id: "item".into(),
                table: "steps".into(),
                cursor: "11".into()
            }
        );
        assert_eq!(
            change(E::CatalogChanged, None),
            Change::CatalogChanged {
                cursor: "11".into()
            }
        );
        assert_eq!(
            change(E::ServerReachable, None),
            Change::ServerReachable {
                cursor: "11".into()
            }
        );
        assert_eq!(
            change(
                E::ServerUnreachable(marfa_core::CoreError::Network("refused".into())),
                None
            ),
            Change::ServerUnreachable {
                reason: MarfaError::Network {
                    message: "refused".into()
                },
                cursor: "11".into()
            }
        );
        let report = marfa_core::DrainReport {
            answered: 2,
            held: 0,
            undelivered: 0,
            unsent: 0,
            unmade: 0,
            unavailable: None,
            limited: false,
            verdicts: Vec::new(),
            stopped: None,
            refused_by: None,
            unclaimed_sources: Vec::new(),
            retry_after_seconds: None,
        };
        assert_eq!(
            change(E::QueueDrained(report.clone()), None),
            Change::QueueDrained {
                report: drained(report).unwrap(),
                cursor: "11".into()
            }
        );
        assert_eq!(
            change(
                E::QueueNotDrained(marfa_core::CoreError::Network("refused".into())),
                None
            ),
            Change::QueueNotDrained {
                error: MarfaError::Network {
                    message: "refused".into()
                },
                cursor: "11".into()
            }
        );
        // The witness: an event of the same name is an applied event.
        assert_eq!(
            change(E::Applied("catalog.changed".into()), Some("n1")),
            Change::Applied {
                event: "catalog.changed".into(),
                item_id: Some("n1".into()),
                edge_id: None,
                cursor: "11".into()
            }
        );
    }

    #[test]
    fn a_failed_catch_up_crosses_with_whether_it_changed_the_catalog() {
        for catalog_changed in [false, true] {
            let crossed = CatchUpError::from(marfa_core::CatchUpFailed {
                error: marfa_core::CoreError::Canceled,
                catalog_changed,
            });
            let CatchUpError::Failed {
                error,
                catalog_changed: told,
            } = &crossed;
            assert_eq!(
                (error.code().as_str(), *told),
                ("canceled", catalog_changed)
            );
            assert_eq!(crossed.to_string(), error.to_string());
        }
    }

    #[test]
    fn every_blocked_reason_crosses_as_itself_both_ways() {
        for reason in marfa_core::BlockedReason::ALL {
            let crossed: BlockedReason = reason.into();
            assert_eq!(marfa_core::BlockedReason::from(crossed), reason);
        }
    }

    #[test]
    fn every_outcome_crosses_with_what_it_carries() {
        use marfa_core::Outcome as O;
        let fields = vec!["title".to_string()];
        assert_eq!(crossed(None), (None, false));
        assert_eq!(crossed(Some(O::Accepted)), (Some(Verdict::Accepted), false));
        assert_eq!(
            crossed(Some(O::Merged {
                fields: fields.clone()
            })),
            (
                Some(Verdict::Merged {
                    fields: fields.clone()
                }),
                false
            )
        );
        assert_eq!(
            crossed(Some(O::Conflicted {
                sibling_id: Some("s".into()),
                fields: fields.clone(),
                conflicts: Vec::new(),
            })),
            (
                Some(Verdict::Conflicted {
                    sibling_id: Some("s".into()),
                    fields,
                    conflicts: Vec::new(),
                }),
                false
            )
        );
        let refusal = marfa_core::Refusal::read(
            "type_not_permitted",
            Some(
                r#"{"error":{"code":"type_not_permitted","message":"no","details":{"trashed":true,"errors":[{"field":"title","message":"long"}],"grant":{"kind":"extension","name":"acme","level":"read"}}}}"#,
            ),
        );
        assert_eq!(
            crossed(Some(O::Refused(refusal))),
            (
                Some(Verdict::Refused {
                    refusal: Refusal {
                        reason: "type_not_permitted".into(),
                        code: Some("type_not_permitted".into()),
                        message: Some("no".into()),
                        fields: vec![FieldRefusal {
                            field: "title".into(),
                            message: "long".into()
                        }],
                        trashed: true,
                        grant: Some(MissingGrant {
                            kind: GrantKind::Extension,
                            name: "acme".into(),
                            level: GrantLevel::Read,
                        }),
                        request_limit: None,
                    }
                }),
                false
            )
        );
        let sized = marfa_core::Refusal::read(
            "This write is 5 bytes as a request.",
            Some(
                r#"{"error":{"code":"over_request_limit","message":"This write is 5 bytes as a request."},"request_limit":{"size":5,"limit":4}}"#,
            ),
        );
        assert_eq!(
            crossed(Some(O::Refused(sized))),
            (
                Some(Verdict::Refused {
                    refusal: Refusal {
                        reason: "This write is 5 bytes as a request.".into(),
                        code: Some("over_request_limit".into()),
                        message: Some("This write is 5 bytes as a request.".into()),
                        fields: Vec::new(),
                        trashed: false,
                        grant: None,
                        request_limit: Some(RequestLimit { size: 5, limit: 4 }),
                    }
                }),
                false
            )
        );
        assert_eq!(
            crossed(Some(O::Conflicted {
                sibling_id: None,
                fields: Vec::new(),
                conflicts: vec![marfa_core::RowConflict {
                    row: "r".into(),
                    column: "c".into()
                }]
            })),
            (
                Some(Verdict::Conflicted {
                    sibling_id: None,
                    fields: Vec::new(),
                    conflicts: vec![RowConflict {
                        row: "r".into(),
                        column: "c".into()
                    }]
                }),
                false
            )
        );
        for reason in marfa_core::BlockedReason::ALL {
            assert_eq!(
                crossed(Some(O::Blocked {
                    reason,
                    refusal: None
                })),
                (
                    Some(Verdict::Blocked {
                        reason: reason.into(),
                        refusal: None,
                    }),
                    false
                )
            );
        }
        assert_eq!(
            crossed(Some(O::Waiting)),
            (None, true),
            "a write held behind another crossed as a verdict"
        );
        assert_eq!(crossed(Some(O::Dead)), (Some(Verdict::Dead), false));
    }

    #[test]
    fn blocked_grant_crosses_without_losing_the_refusal() {
        let refusal = marfa_core::Refusal::read(
            "credential_refused",
            Some(
                r#"{"error":{"code":"type_not_permitted","message":"No write access","details":{"grant":{"kind":"type","name":"core.note","level":"write"}}}}"#,
            ),
        );
        let outcome = marfa_core::Outcome::of(
            Some(marfa_core::Verdict::Blocked),
            Some("credential_refused"),
            None,
            Vec::new(),
            &[],
            Some(&refusal),
        )
        .unwrap();
        let (
            Some(Verdict::Blocked {
                refusal: Some(refusal),
                ..
            }),
            false,
        ) = crossed(outcome)
        else {
            panic!("the blocked grant lost its parsed refusal");
        };
        assert_eq!(refusal.code.as_deref(), Some("type_not_permitted"));
        assert_eq!(refusal.message.as_deref(), Some("No write access"));
        assert_eq!(
            refusal.grant,
            Some(MissingGrant {
                kind: GrantKind::Type,
                name: "core.note".into(),
                level: GrantLevel::Write
            })
        );
    }

    #[test]
    fn every_core_error_crosses_as_its_own_case() {
        use marfa_core::CoreError as E;
        let text = || "x".to_string();
        let crossed: Vec<(MarfaError, &str)> = vec![
            (
                E::NotFound {
                    server: None,
                    code: text(),
                    message: text(),
                }
                .into(),
                "NotFound",
            ),
            (
                E::Unauthorized {
                    server: None,
                    code: text(),
                    message: text(),
                }
                .into(),
                "Unauthorized",
            ),
            (
                E::Forbidden {
                    server: None,
                    code: text(),
                    message: text(),
                }
                .into(),
                "Forbidden",
            ),
            (
                E::Validation {
                    server: None,
                    code: text(),
                    message: text(),
                    details: None,
                }
                .into(),
                "Validation",
            ),
            (
                E::UnknownType {
                    message: text(),
                    server: None,
                }
                .into(),
                "UnknownType",
            ),
            (
                E::RateLimited {
                    code: text(),
                    message: text(),
                    retry_after_seconds: Some(1),
                    details: None,
                    request_id: None,
                }
                .into(),
                "RateLimited",
            ),
            (
                E::Server {
                    status: 500,
                    code: text(),
                    message: text(),
                    details: None,
                    request_id: None,
                }
                .into(),
                "Server",
            ),
            (E::Network(text()).into(), "Network"),
            (E::Io(text()).into(), "Io"),
            (
                E::RenewalFailed(Box::new(E::NoKeychain(text()))).into(),
                "NoKeychain",
            ),
            (
                E::Redirected {
                    origin: text(),
                    status: 302,
                    location: None,
                }
                .into(),
                "Redirected",
            ),
            (E::Decoding(text()).into(), "Decoding"),
            (E::Store(text()).into(), "Store"),
            (E::StoreBusy(text()).into(), "StoreBusy"),
            (E::StorageFull(text()).into(), "StorageFull"),
            (E::SignedOut { origin: text() }.into(), "SignedOut"),
            (E::NoKeychain(text()).into(), "NoKeychain"),
            (E::NoServer.into(), "NoServer"),
            (E::NoCursor.into(), "NoCursor"),
            (E::HydrationIncomplete.into(), "HydrationIncomplete"),
            (E::NoCatalog.into(), "NoCatalog"),
            (E::ReadingHandle.into(), "ReadingHandle"),
            (
                E::WrongSchema {
                    path: text(),
                    reason: text(),
                    unsent: Some(1),
                    folder: None,
                    release: None,
                }
                .into(),
                "WrongSchema",
            ),
            (
                E::StoreDamaged {
                    path: text(),
                    reason: text(),
                    unsent: Some(1),
                    set_aside_stopped: true,
                }
                .into(),
                "StoreDamaged",
            ),
            (
                E::UnsentDiffers {
                    path: text(),
                    unsent: Some(2),
                }
                .into(),
                "UnsentDiffers",
            ),
            (
                E::CopyExpired {
                    reason: text(),
                    server: None,
                }
                .into(),
                "CopyExpired",
            ),
            (
                E::StreamIncomplete {
                    reason: text(),
                    server: None,
                }
                .into(),
                "StreamIncomplete",
            ),
            (
                E::WrongServer {
                    expected: text(),
                    got: text(),
                }
                .into(),
                "WrongServer",
            ),
            (
                E::BytesAbsent {
                    hash: "sha256:h".into(),
                    reason: text(),
                }
                .into(),
                "BytesAbsent",
            ),
            (
                E::NoRoom {
                    hash: "sha256:h".into(),
                    size: 5,
                    free: 4,
                }
                .into(),
                "NoRoom",
            ),
            (
                E::ContractMismatch {
                    origin: text(),
                    served: Some("4".into()),
                    expected: 3,
                    status: Some(200),
                    write_sent: false,
                    refusal: marfa_core::ContractRefusal::Unread,
                }
                .into(),
                "ContractMismatch",
            ),
            (
                E::ServerTooOld {
                    served: "0.0.74".into(),
                    oldest: "0.0.78".into(),
                }
                .into(),
                "ServerTooOld",
            ),
            (
                E::RenewalRefused {
                    reason: marfa_core::RenewalFailure::Redirected,
                    message: text(),
                }
                .into(),
                "RenewalRefused",
            ),
            (E::Invalid(text()).into(), "Invalid"),
            (E::Fault(text()).into(), "Fault"),
            (
                E::Unnamed {
                    origin: text(),
                    status: 401,
                    retry_after_seconds: None,
                }
                .into(),
                "Unnamed",
            ),
        ];
        for (error, name) in &crossed {
            let debug = format!("{error:?}");
            assert!(
                debug.starts_with(&format!("{name} ")) || debug.starts_with(&format!("{name} {{")),
                "{name} crossed as {debug}"
            );
        }
        assert!(matches!(
            &crossed.iter().find(|(_, name)| *name == "BytesAbsent").unwrap().0,
            MarfaError::BytesAbsent { hash, .. } if hash == "sha256:h"
        ));
        assert!(matches!(
            &crossed.iter().find(|(_, name)| *name == "ContractMismatch").unwrap().0,
            MarfaError::ContractMismatch { served: Some(served), expected: 3, .. } if served == "4"
        ));
        assert!(matches!(
            &crossed.iter().find(|(_, name)| *name == "ServerTooOld").unwrap().0,
            MarfaError::ServerTooOld { served, oldest, message }
                if served == "0.0.74" && oldest == "0.0.78"
                    && message.contains("0.0.74") && message.contains("0.0.78")
        ));
        assert!(matches!(
            &crossed
                .iter()
                .find(|(_, name)| *name == "Unnamed")
                .unwrap()
                .0,
            MarfaError::Unnamed { status: 401, .. }
        ));
    }

    #[test]
    fn a_server_answer_crosses_beside_the_devices_own_code_and_only_where_one_answered() {
        use marfa_core::CoreError as E;
        let details = serde_json::json!({ "grant": { "name": "core.note" } });
        let answered = |status, code: &str| {
            Some(Box::new(marfa_core::ServerAnswer {
                status,
                code: Some(code.into()),
                details: Some(details.clone()),
                request_id: None,
            }))
        };
        let crossed = MarfaError::from(E::Forbidden {
            code: "type_not_permitted".into(),
            message: "no".into(),
            server: answered(403, "type_not_permitted"),
        });
        let MarfaError::Forbidden { code, server, .. } = crossed else {
            panic!("a Forbidden crossed as another case");
        };
        let server = server.expect("the answer crossed");
        assert_eq!(code, "type_not_permitted");
        assert_eq!(
            (server.status, server.code.as_deref()),
            (403, Some("type_not_permitted"))
        );
        assert_eq!(server.details, Some(JsonValue::from(details.clone())));

        let expired = MarfaError::from(E::CopyExpired {
            reason: "credential_ended".into(),
            server: answered(401, "unauthorized"),
        });
        assert!(matches!(
            expired,
            MarfaError::CopyExpired {
                server: Some(ServerAnswer { status: 401, .. }),
                ..
            }
        ));

        let local = MarfaError::from(E::not_held("x"));
        assert!(matches!(local, MarfaError::NotFound { server: None, .. }));

        let carried = MarfaError::from(E::Server {
            status: 500,
            code: "internal_error".into(),
            message: "no".into(),
            details: Some(Box::new(details.clone())),
            request_id: None,
        });
        assert!(matches!(
            carried,
            MarfaError::Server {
                details: Some(_),
                ..
            }
        ));
    }

    /// What a Swift error says a server sent, as an app reads it.
    fn said_by_server(error: &MarfaError) -> Option<ServerAnswer> {
        match error {
            MarfaError::NotFound { server, .. }
            | MarfaError::Unauthorized { server, .. }
            | MarfaError::Forbidden { server, .. }
            | MarfaError::Validation { server, .. }
            | MarfaError::UnknownType { server, .. }
            | MarfaError::RateLimited { server, .. }
            | MarfaError::Server { server, .. }
            | MarfaError::Unnamed { server, .. }
            | MarfaError::Redirected { server, .. }
            | MarfaError::ContractMismatch { server, .. }
            | MarfaError::CopyExpired { server, .. }
            | MarfaError::StreamIncomplete { server, .. } => server.clone(),
            _ => None,
        }
    }

    #[test]
    fn every_error_a_server_answer_reached_crosses_with_that_answer() {
        use marfa_core::CoreError as E;
        let details = || Box::new(serde_json::json!({ "current_version": 4 }));
        let server = || E::Server {
            status: 409,
            code: "version_conflict".into(),
            message: "stale".into(),
            details: Some(details()),
            request_id: None,
        };
        let answered = [
            server(),
            E::RenewalFailed(Box::new(server())),
            E::RateLimited {
                code: "rate_limited".into(),
                message: "slow".into(),
                retry_after_seconds: Some(3),
                details: Some(details()),
                request_id: None,
            },
            E::Unnamed {
                origin: "https://marfa.example".into(),
                status: 502,
                retry_after_seconds: None,
            },
            E::Redirected {
                origin: "https://marfa.example".into(),
                status: 308,
                location: Some("https://elsewhere.example".into()),
            },
            E::ContractMismatch {
                origin: "https://marfa.example".into(),
                served: Some("4".into()),
                expected: 3,
                status: Some(409),
                write_sent: true,
                refusal: marfa_core::ContractRefusal::Unread,
            },
        ];
        for error in answered {
            let said = error.answer().expect("the core says a server answered");
            let crossed = MarfaError::from(error);
            assert_eq!(
                said_by_server(&crossed),
                Some(ServerAnswer::from(said)),
                "{crossed:?}"
            );
        }
        let conflict = said_by_server(&MarfaError::from(server())).unwrap();
        assert_eq!(
            (conflict.status, conflict.code.as_deref()),
            (409, Some("version_conflict"))
        );
        assert_eq!(
            conflict.details,
            Some(JsonValue::from(serde_json::json!({ "current_version": 4 })))
        );

        // The witnesses: no answer was read where the core read none.
        for unanswered in [
            E::Network("down".into()),
            E::ContractMismatch {
                origin: "https://marfa.example".into(),
                served: None,
                expected: 3,
                status: None,
                write_sent: false,
                refusal: marfa_core::ContractRefusal::Unread,
            },
            E::Decoding("not JSON".into()),
        ] {
            assert_eq!(unanswered.answer(), None);
            assert_eq!(said_by_server(&MarfaError::from(unanswered)), None);
        }
    }

    #[test]
    fn a_damaged_store_crosses_with_whether_its_set_aside_stopped() {
        for stopped in [false, true] {
            let crossed: MarfaError = marfa_core::CoreError::StoreDamaged {
                path: "core.sqlite".into(),
                reason: "a reason".into(),
                unsent: Some(2),
                set_aside_stopped: stopped,
            }
            .into();
            assert!(
                matches!(
                    crossed,
                    MarfaError::StoreDamaged { unsent: Some(2), set_aside_stopped, .. }
                        if set_aside_stopped == stopped
                ),
                "{crossed:?}"
            );
        }
    }

    #[test]
    fn a_contract_refusal_crosses_with_its_status_and_whether_a_write_went() {
        for (status, write_sent) in [(Some(201), true), (Some(200), false), (None, false)] {
            let crossed: MarfaError = marfa_core::CoreError::ContractMismatch {
                origin: "https://marfa.example".into(),
                served: None,
                expected: 3,
                status,
                write_sent,
                refusal: marfa_core::ContractRefusal::Unread,
            }
            .into();
            assert!(
                matches!(
                    crossed,
                    MarfaError::ContractMismatch {
                        served: None,
                        expected: 3,
                        status: crossed_status,
                        write_sent: crossed_write,
                        ..
                    } if crossed_status == status && crossed_write == write_sent
                ),
                "{crossed:?}"
            );
        }
    }

    /// Swift waits for the answer on another thread, so the bytes are held
    /// until the answer is released, not until the call returns.
    #[test]
    fn a_blob_answered_stays_until_its_answer_is_released() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite");
        let core = Core::open(path.display().to_string(), None, None, None).unwrap();
        let bytes = b"held while the answer is";
        let hex = "2f63a37d2ed539e29e938b4460bed85e6e7152782affa23f1c34d273fa9c0bb5";
        let blobs = dir.path().join("core.sqlite.blobs");
        std::fs::create_dir_all(&blobs).unwrap();
        std::fs::write(blobs.join(hex), bytes).unwrap();

        let held = core.blob(format!("sha256:{hex}")).unwrap();
        core.set_file_budget(FileBudget::Bytes { bytes: 0 })
            .unwrap();
        assert_eq!(
            std::fs::read(held.path()).ok().as_deref(),
            Some(&bytes[..]),
            "a trim took the bytes of an answer still held"
        );

        // The witness: once the answer is released, a trim takes them.
        drop(held);
        assert_eq!(core.trim_files().unwrap(), bytes.len() as u64);
        assert!(!blobs.join(hex).exists());
    }

    #[test]
    fn fetched_files_are_removed_keeping_an_unsent_upload_and_the_budget() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite");
        let core = Core::open(path.display().to_string(), None, None, None).unwrap();
        core.set_file_budget(FileBudget::KeepAll).unwrap();
        let bytes = b"held while the answer is";
        let hex = "2f63a37d2ed539e29e938b4460bed85e6e7152782affa23f1c34d273fa9c0bb5";
        let blobs = dir.path().join("core.sqlite.blobs");
        std::fs::create_dir_all(&blobs).unwrap();
        std::fs::write(blobs.join(hex), bytes).unwrap();
        let source = dir.path().join("unsent.txt");
        std::fs::write(&source, b"not yet sent").unwrap();
        core.put_blob(source.display().to_string(), Some("text/plain".into()))
            .unwrap();
        let unsent = core.queue().unwrap();

        assert_eq!(core.remove_fetched_files().unwrap(), bytes.len() as u64);
        assert!(!blobs.join(hex).exists());
        assert_eq!(core.queue().unwrap().len(), unsent.len());
        assert_eq!(
            core.file_cache().unwrap().held,
            Some(b"not yet sent".len() as u64),
            "the only copy of an unsent upload was removed"
        );
        assert!(matches!(
            core.file_cache().unwrap().setting,
            FileBudget::KeepAll
        ));
    }

    /// The stamp is seeded where a pull would write it, since no server is
    /// reachable here; the device suite asserts what writes it.
    #[test]
    fn synced_at_crosses_the_swift_boundary_and_survives_a_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite").display().to_string();
        let core = Core::open(path.clone(), None, None, None).unwrap();
        assert_eq!(
            core.status().unwrap().synced_at,
            None,
            "a store that never pulled says it synced"
        );

        let stamp = "2026-10-31T09:15:02.123Z";
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute(
                "INSERT OR REPLACE INTO meta VALUES ('synced_at', ?1)",
                [stamp],
            )
            .unwrap();
        assert_eq!(core.status().unwrap().synced_at.as_deref(), Some(stamp));

        drop(core);
        let reopened = Core::open(path, None, None, None).unwrap();
        assert_eq!(
            reopened.status().unwrap().synced_at.as_deref(),
            Some(stamp),
            "the stamp was lost when the store was opened again"
        );
    }

    #[test]
    fn a_links_parts_and_candidates_cross_the_swift_boundary() {
        // An emoji is two UTF-16 units: positions count what NSString counts.
        let parts = link_parts("\u{1F600} [[Plan#Goals|the plan]]".into());
        assert_eq!(parts.len(), 1);
        assert_eq!((parts[0].start, parts[0].end), (3, 26));
        assert_eq!(parts[0].target, "Plan#Goals|the plan");
        assert_eq!(
            parts[0].name,
            LinkPart {
                text: "Plan".into(),
                start: 5,
                end: 9
            }
        );
        assert_eq!(parts[0].heading.as_ref().unwrap().text, "Goals");
        assert_eq!(parts[0].alias.as_ref().unwrap().text, "the plan");

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite").display().to_string();
        let core = Core::open(path, None, None, None).unwrap();
        let note = |title: &str| {
            core.create_item(Draft {
                state: None,
                capture_latitude: None,
                capture_longitude: None,
                edges: HashMap::new(),
                r#type: "core.note".into(),
                properties: object(serde_json::json!({ "title": title })),
                id: None,
                tags: Vec::new(),
                tier: None,
                source: None,
                source_id: None,
                occurred_at: None,
                base_version: None,
            })
            .unwrap()
            .item_id
            .unwrap()
        };
        let mut both = vec![note("Plan"), note("PLAN")];
        both.sort();
        let answers = core
            .link_candidates(None, vec!["plan".into(), both[0].clone(), "Café".into()])
            .unwrap();
        assert_eq!(answers[0].state, LinkState::Ambiguous);
        let mut listed = answers[0].candidates.clone();
        listed.sort();
        assert_eq!(listed, both);
        assert_eq!(answers[1].state, LinkState::Bound);
        assert_eq!(answers[1].item.as_ref(), Some(&both[0]));
        assert_eq!(answers[2].state, LinkState::Unresolved);
        assert!(answers[2].candidates.is_empty());
        assert!(matches!(
            core.link_candidates(Some("00000000-0000-4000-8000-000000000000".into()), vec![]),
            Err(MarfaError::NotFound { .. })
        ));
    }

    #[test]
    fn an_attached_file_crosses_with_its_embed_and_reads_back_from_the_body() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite").display().to_string();
        let core = Core::open(path, None, None, None).unwrap();
        let host = core
            .create_item(Draft {
                state: None,
                capture_latitude: None,
                capture_longitude: None,
                edges: HashMap::new(),
                r#type: "core.note".into(),
                properties: object(serde_json::json!({ "title": "Host", "body": "" })),
                id: None,
                tags: Vec::new(),
                tier: None,
                source: None,
                source_id: None,
                occurred_at: None,
                base_version: None,
            })
            .unwrap()
            .item_id
            .unwrap();
        let file = dir.path().join("clip.mov");
        std::fs::write(&file, b"not really a video").unwrap();
        let file = file.display().to_string();
        let attached = core
            .attach(host.clone(), file.clone(), Attachment::default())
            .unwrap();
        let embed = attached.embed.clone().expect("no embed text");
        assert_eq!(embed, "![[clip.mov]]");
        let file_id = attached.item.item_id.clone().unwrap();
        assert_eq!(
            core.embed_text(host.clone(), file_id.clone()).unwrap(),
            embed
        );
        let version = core.get(host.clone()).unwrap().unwrap().version;
        core.update_item(
            host.clone(),
            Edit {
                occurred_at: None,
                clear_occurred_at: false,
                properties: object(
                    serde_json::json!({ "body": format!("{embed} and [[Elsewhere]]") }),
                ),
                base_version: version,
                source_id: None,
                replace_properties: false,
                clear_properties: Vec::new(),
                r#type: None,
                tier: None,
                exact: false,
            },
        )
        .unwrap();
        let links = core.body_links(host).unwrap();
        assert_eq!(
            links.embeds,
            vec![BodyName {
                text: embed,
                name: "clip.mov".into(),
                target: BodyTarget::Item { id: file_id },
            }]
        );
        assert_eq!(links.links[0].target, BodyTarget::Pending);
        let added = core
            .add_file(file, Attachment::default(), vec!["kept".into()])
            .unwrap();
        assert!(added.item.item_id.is_some());
    }

    #[test]
    fn attachments_cross_in_the_file_cache_and_a_fetch_of_them() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite").display().to_string();
        // Nothing listens there: a fetch with nothing to fetch asks nothing.
        let core = Core::open(
            path.clone(),
            Some("http://127.0.0.1:9".into()),
            Some("k".into()),
            None,
        )
        .unwrap();
        let none = Attachments {
            held: 0,
            held_bytes: 0,
            partial_bytes: 0,
            not_held: 0,
            not_held_bytes: 0,
            not_held_by_reason: Vec::new(),
        };
        assert_eq!(core.file_cache().unwrap().attachments, Some(none));
        let host = core
            .create_item(Draft {
                state: None,
                capture_latitude: None,
                capture_longitude: None,
                edges: HashMap::new(),
                r#type: "core.note".into(),
                properties: object(serde_json::json!({ "title": "Host", "body": "" })),
                id: None,
                tags: Vec::new(),
                tier: None,
                source: None,
                source_id: None,
                occurred_at: None,
                base_version: None,
            })
            .unwrap()
            .item_id
            .unwrap();
        let file = dir.path().join("photo.png");
        std::fs::write(&file, b"a photo").unwrap();
        core.attach(host, file.display().to_string(), Attachment::default())
            .unwrap();

        let fetched = core.fetch_kept(None).unwrap();
        assert_eq!((fetched.fetched, fetched.fetched_bytes), (0, 0));
        let attachments = fetched.attachments.expect("no attachments");
        assert_eq!((attachments.held, attachments.held_bytes), (1, 7));
        assert_eq!(
            core.set_file_budget(FileBudget::Bytes { bytes: 0 })
                .unwrap(),
            0
        );

        let reader = Core::open_reader(path).unwrap();
        assert!(matches!(
            reader.fetch_kept(None),
            Err(MarfaError::ReadingHandle { .. })
        ));
    }

    #[test]
    fn a_copy_that_never_reached_a_server_holds_the_types_marfa_ships() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite").display().to_string();
        let core = Core::open(path, None, None, None).unwrap();
        assert_eq!(core.status().unwrap().catalog_version, None);
        assert!(
            core.item_types()
                .unwrap()
                .iter()
                .any(|held| held.id == "core.note")
        );
        assert_eq!(core.edge_type("parent-of".into()).unwrap().id, "parent-of");
    }

    #[test]
    fn names_and_previews_items_in_order_and_refuses_a_key_that_repeats() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite").display().to_string();
        let core = Core::open(path, None, None, None).unwrap();
        let item = |r#type: &str, properties: JsonObject| ItemDisplayInput {
            r#type: r#type.into(),
            properties,
            id: None,
        };
        let shown = core
            .item_displays(vec![
                item(
                    "core.note",
                    object(serde_json::json!({ "body": "Groceries\n- **milk**" })),
                ),
                item("acme.unknown", object(serde_json::json!({}))),
            ])
            .unwrap();
        assert_eq!(
            shown,
            vec![
                ItemDisplay {
                    name: Some("Groceries".into()),
                    preview: Some("milk".into()),
                },
                ItemDisplay {
                    name: None,
                    preview: None,
                },
            ]
        );
        let repeated = JsonObject {
            members: ["body", "body"]
                .map(|key| JsonMember {
                    key: key.into(),
                    value: JsonValue::Null,
                })
                .into(),
        };
        assert!(matches!(
            core.item_displays(vec![item("core.note", repeated)]),
            Err(MarfaError::Invalid { .. })
        ));
    }

    #[test]
    fn an_edge_type_crosses_with_its_reverse_name_and_the_end_that_writes_it() {
        let mut held = marfa_core::EdgeType {
            id: "mentor-of".into(),
            label: "Mentees".into(),
            reverse_label: "Mentors".into(),
            description: None,
            cardinality: "one-to-many".into(),
            reverse_name: Some("mentored-by".into()),
            written_from: marfa_core::WrittenFrom::To,
            from_type_constraints: vec!["*".into()],
            to_type_constraints: vec!["*".into()],
            cascade_on_delete: "orphan".into(),
            properties: vec![marfa_core::TypeField {
                name: "since".into(),
                r#type: "string".into(),
                required: false,
                label: "Since".into(),
                description: None,
                declared_by: "mentor-of".into(),
                definition: serde_json::json!({ "type": "string" }),
            }],
            shipped: false,
            acyclic: false,
            flat: false,
        };
        let crossed = EdgeType::from(held.clone());
        assert_eq!(crossed.reverse_name.as_deref(), Some("mentored-by"));
        assert_eq!(crossed.label, "Mentees");
        assert_eq!(crossed.reverse_label, "Mentors");
        assert_eq!(crossed.written_from, EdgeWrittenFrom::To);
        assert_eq!(
            text(&crossed.properties[0].definition),
            r#"{"type":"string"}"#
        );
        held.written_from = marfa_core::WrittenFrom::From;
        assert_eq!(
            EdgeType::from(held.clone()).written_from,
            EdgeWrittenFrom::From
        );
        held.written_from = marfa_core::WrittenFrom::None;
        assert_eq!(EdgeType::from(held).written_from, EdgeWrittenFrom::None);
    }

    #[test]
    fn list_filters_cross_whole() {
        let crossed: marfa_core::ListFilters = ListFilters {
            types: Some(vec!["core.note".into(), "core.task".into()]),
            states: Some(vec![ItemState::Archived, ItemState::Trashed]),
            all_states: true,
            tier: Some(Tier::Feed),
            tags: vec!["a".into()],
            occurred_after: Some("after".into()),
            occurred_before: Some("before".into()),
            source: Some("notes".into()),
            updated_after: Some("changed after".into()),
            updated_before: Some("changed before".into()),
            filter: Some("tags exists".into()),
            beneath: Some("root".into()),
            limit: Some(3),
            offset: Some(4),
        }
        .into();
        assert_eq!(
            crossed,
            marfa_core::ListFilters {
                types: Some(vec!["core.note".into(), "core.task".into()]),
                states: Some(vec![
                    marfa_core::ItemState::Archived,
                    marfa_core::ItemState::Trashed,
                ]),
                all_states: true,
                tier: Some(marfa_core::Tier::Feed),
                tags: vec!["a".into()],
                occurred_after: Some("after".into()),
                occurred_before: Some("before".into()),
                source: Some("notes".into()),
                updated_after: Some("changed after".into()),
                updated_before: Some("changed before".into()),
                filter: Some("tags exists".into()),
                beneath: Some("root".into()),
                limit: Some(3),
                offset: Some(4),
            }
        );
    }

    #[test]
    fn search_filters_cross_whole() {
        let crossed: marfa_core::SearchFilters = SearchFilters {
            states: Some(vec![ItemState::Archived, ItemState::Trashed]),
            all_states: true,
            types: Some(vec!["core.note".into(), "core.task".into()]),
            tier: Some(Tier::Feed),
            tags: vec!["a".into(), "b".into()],
            occurred_after: Some("after".into()),
            occurred_before: Some("before".into()),
            filter: Some("tags exists".into()),
            beneath: Some("root".into()),
        }
        .into();
        assert_eq!(
            crossed,
            marfa_core::SearchFilters {
                states: Some(vec![
                    marfa_core::ItemState::Archived,
                    marfa_core::ItemState::Trashed,
                ]),
                all_states: true,
                types: Some(vec!["core.note".into(), "core.task".into()]),
                tier: Some(marfa_core::Tier::Feed),
                tags: vec!["a".into(), "b".into()],
                occurred_after: Some("after".into()),
                occurred_before: Some("before".into()),
                filter: Some("tags exists".into()),
                beneath: Some("root".into()),
            }
        );
    }

    /// A request the test server answered: method, path and `Authorization`.
    type Sent = (String, String, Option<String>);

    struct Quiet {
        url: String,
        streams: Arc<std::sync::atomic::AtomicUsize>,
        expire: Arc<AtomicBool>,
        /// Each bearer in it is refused with a `401`, as an expired one is.
        refused: Arc<std::sync::Mutex<Vec<String>>>,
        /// Each request's method, path and `Authorization` header.
        seen: Arc<std::sync::Mutex<Vec<Sent>>>,
    }

    impl Quiet {
        fn refuse(&self, bearer: &str) {
            self.refused
                .lock()
                .unwrap()
                .push(format!("Bearer {bearer}"));
        }

        fn sent_since(&self, from: usize) -> Vec<Sent> {
            self.seen.lock().unwrap()[from..].to_vec()
        }

        /// The requests since `from` that carried a credential, as the
        /// instance check before a drain carries none.
        fn bearing_since(&self, from: usize) -> Vec<Sent> {
            let mut sent = self.sent_since(from);
            sent.retain(|(_, _, authorization)| authorization.is_some());
            sent
        }

        fn asked(&self) -> usize {
            self.seen.lock().unwrap().len()
        }
    }

    fn quiet() -> Quiet {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let streams = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = Arc::clone(&streams);
        let expire = Arc::new(AtomicBool::new(false));
        let changed = Arc::clone(&expire);
        let replayed = Arc::new(AtomicBool::new(false));
        let refused = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let (refusing, seeing) = (Arc::clone(&refused), Arc::clone(&seen));
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let counted = Arc::clone(&counted);
                let changed = Arc::clone(&changed);
                let replayed = Arc::clone(&replayed);
                let (refusing, seeing) = (Arc::clone(&refusing), Arc::clone(&seeing));
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let (mut head, mut line) = (String::new(), String::new());
                    while reader.read_line(&mut line).unwrap_or(0) > 2 {
                        head.push_str(&line);
                        line.clear();
                    }
                    let header = |name: &str| {
                        head.lines().find_map(|line| {
                            let (key, value) = line.split_once(':')?;
                            key.eq_ignore_ascii_case(name)
                                .then(|| value.trim().to_string())
                        })
                    };
                    // Read whole, so closing the connection cannot reset it
                    // before the client reads the answer.
                    let length = header("content-length")
                        .and_then(|length| length.parse::<usize>().ok())
                        .unwrap_or(0);
                    let _ = reader.read_exact(&mut vec![0; length]);
                    let method = head.split_whitespace().next().unwrap_or("GET").to_string();
                    let path = head.split_whitespace().nth(1).unwrap_or("/");
                    let path = path.split('?').next().unwrap_or("/").to_string();
                    let authorization = header("authorization");
                    seeing
                        .lock()
                        .unwrap()
                        .push((method, path.clone(), authorization.clone()));
                    let resumed = head.to_ascii_lowercase().contains("last-event-id");
                    let mut stream = stream;
                    let contract = marfa_core::contract::CONTRACT_VERSION;
                    if authorization.is_some_and(|sent| refusing.lock().unwrap().contains(&sent)) {
                        let body =
                            r#"{"error":{"code":"unauthorized","message":"the token expired"}}"#;
                        let _ = stream.write_all(format!(
                            "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nX-Marfa-Contract: {contract}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        ).as_bytes());
                        return;
                    }
                    let fence = "a".repeat(64);
                    let instance = "00000000-0000-7000-8000-000000000000";
                    let proof = if head.to_ascii_lowercase().contains("x-marfa-reach:") {
                        format!("X-Marfa-Reach: {fence}\r\nCache-Control: no-store\r\n")
                    } else {
                        String::new()
                    };
                    let marker = |kind: &str| {
                        format!(
                            "event: {kind}\ndata: {{\"event_type\":\"{kind}\",\"cursor\":\"10\",\"instance_id\":\"{instance}\",\"reach\":\"{fence}\"}}\n\n"
                        )
                    };
                    let json = |body: &str| {
                        format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nX-Marfa-Contract: {contract}\r\n{proof}Connection: close\r\n\r\n{body}",
                            body.len()
                        )
                    };
                    let events = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nX-Marfa-Contract: {contract}\r\nConnection: close\r\n\r\n: connected\n\n"
                    );
                    let _ = match (path.as_str(), resumed) {
                        ("/", _) => stream.write_all(json(r#"{"instance_id":"00000000-0000-7000-8000-000000000000"}"#).as_bytes()),
                        ("/types", _) => stream.write_all(json(r#"{"data":[{"id":"core.note","display_hints":{"title_field":"title"}}],"next_cursor":null}"#).as_bytes()),
                        ("/edge-types", _) => stream.write_all(json(r#"{"data":[],"next_cursor":null}"#).as_bytes()),
                        ("/keys/current", _) => stream.write_all(json(r#"{"type_permissions":{"*":"write"}}"#).as_bytes()),
                        ("/items", _) => stream.write_all(json(r#"{"data":[],"next_cursor":null}"#).as_bytes()),
                        ("/events", false) => stream.write_all(format!("{events}{}", marker("stream_cursor")).as_bytes()),
                        ("/events", true) => {
                            let live = format!("{events}{}{}", marker("stream_cursor"), marker("stream_live"));
                            let _ = stream.write_all(live.as_bytes());
                            if replayed.swap(true, Ordering::SeqCst) {
                                counted.fetch_add(1, Ordering::SeqCst);
                                while stream.write_all(b": keepalive\n\n").is_ok() {
                                    if changed.load(Ordering::SeqCst) {
                                        let _ = stream.write_all(b"event: reach_changed\ndata: {\"event_type\":\"reach_changed\"}\n\n");
                                        break;
                                    }
                                    std::thread::sleep(std::time::Duration::from_millis(50));
                                }
                            }
                            Ok(())
                        }
                        _ => stream.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
                    };
                });
            }
        });
        Quiet {
            url,
            streams,
            expire,
            refused,
            seen,
        }
    }

    /// The scenario is the contract's (`queue-and-verdicts/unclaimed-source-blocks`) and the
    /// device fixtures drive it through the core; what is this binding's own
    /// is how the report crosses.
    #[test]
    fn a_drain_report_crosses_with_what_it_answered_and_could_not_deliver() {
        let report = drained(marfa_core::DrainReport {
            answered: 2,
            held: 1,
            undelivered: 3,
            unsent: 4,
            unmade: 5,
            unavailable: Some("the server could not be reached".into()),
            limited: false,
            verdicts: Vec::new(),
            stopped: None,
            refused_by: None,
            unclaimed_sources: vec!["notes".into()],
            retry_after_seconds: Some(7),
        })
        .unwrap();
        assert_eq!(
            (
                report.answered,
                report.held,
                report.undelivered,
                report.unsent,
                report.unmade,
                report.unavailable.as_deref(),
                report.unclaimed_sources,
                report.retry_after_seconds,
            ),
            (
                2,
                1,
                3,
                4,
                5,
                Some("the server could not be reached"),
                vec!["notes".to_string()],
                Some(7)
            )
        );
    }

    struct Told(std::sync::mpsc::Sender<Option<MarfaError>>);

    impl ChangeListener for Told {
        fn changed(&self, _: Change) {}
        fn ended(&self, error: Option<MarfaError>) {
            let _ = self.0.send(error);
        }
    }

    #[test]
    fn a_raised_stop_ends_each_long_call_with_canceled() {
        let server = quiet();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite").display().to_string();
        let core = Core::open(path, Some(server.url.clone()), Some("k".into()), None).unwrap();
        let raised = || {
            let stop = Stop::new();
            stop.raise();
            Some(stop)
        };
        let canceled = |error: MarfaError| {
            assert_eq!(error.code(), "canceled");
            matches!(error, MarfaError::Canceled { .. })
        };
        assert!(canceled(
            core.hydrate(vec!["core.note".into()], SliceTier::Library, raised())
                .unwrap_err()
        ));
        assert!(canceled(core.drain(raised()).unwrap_err()));
        // The witness: given none, the same calls run to their end.
        core.hydrate(
            vec!["core.note".into()],
            SliceTier::Library,
            Some(Stop::new()),
        )
        .unwrap();
        let CatchUpError::Failed { error, .. } = core.catch_up(raised()).unwrap_err();
        assert!(canceled(error));
        core.catch_up(None).unwrap();
        core.drain(None).unwrap();
    }

    /// Answers each renewal from its list in order, and records what it was
    /// handed.
    struct Renewing {
        answers: std::sync::Mutex<Vec<Result<String, RenewalError>>>,
        refused: std::sync::Mutex<Vec<String>>,
    }

    impl Renewing {
        fn answering(answers: Vec<Result<String, RenewalError>>) -> Arc<Renewing> {
            Arc::new(Renewing {
                answers: std::sync::Mutex::new(answers),
                refused: std::sync::Mutex::default(),
            })
        }

        fn asked(&self) -> Vec<String> {
            self.refused.lock().unwrap().clone()
        }
    }

    impl CredentialRenewer for Renewing {
        fn renew(&self, refused: String) -> Result<String, RenewalError> {
            self.refused.lock().unwrap().push(refused);
            self.answers.lock().unwrap().remove(0)
        }
    }

    fn renewing_copy(server: &Quiet, renewer: &Arc<Renewing>) -> (tempfile::TempDir, Arc<Core>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite").display().to_string();
        let renewer: Arc<dyn CredentialRenewer> = renewer.clone();
        let core = Core::open(
            path,
            Some(server.url.clone()),
            Some("stale".into()),
            Some(renewer),
        )
        .unwrap();
        (dir, core)
    }

    /// A hydrated copy with two creates queued, whose token the server
    /// refuses from now on.
    fn expired_with_writes(
        server: &Quiet,
        renewer: &Arc<Renewing>,
    ) -> (tempfile::TempDir, Arc<Core>) {
        let (dir, core) = renewing_copy(server, renewer);
        core.hydrate(vec!["core.note".into()], SliceTier::Library, None)
            .unwrap();
        for title in ["first", "later"] {
            core.create_item(draft("core.note", &format!(r#"{{"title":"{title}"}}"#)))
                .unwrap();
        }
        server.refuse("stale");
        (dir, core)
    }

    #[test]
    fn a_refused_token_is_renewed_through_the_app_and_the_new_one_sent() {
        let server = quiet();
        server.refuse("stale");
        let renewer = Renewing::answering(vec![Ok("fresh".into())]);
        let (_dir, core) = renewing_copy(&server, &renewer);

        core.server_catalog(None).unwrap();
        let sent: Vec<_> = server
            .sent_since(0)
            .into_iter()
            .map(|(_, path, authorization)| (path, authorization))
            .collect();
        assert_eq!(
            sent[..2],
            [
                ("/types".to_string(), Some("Bearer stale".to_string())),
                ("/types".to_string(), Some("Bearer fresh".to_string())),
            ]
        );
        assert_eq!(renewer.asked(), vec!["stale".to_string()]);

        let from = server.asked();
        core.server_catalog(None).unwrap();
        assert!(
            server
                .sent_since(from)
                .iter()
                .all(|(_, _, authorization)| authorization.as_deref() == Some("Bearer fresh")),
            "a later call did not send the renewed token"
        );
        assert_eq!(renewer.asked().len(), 1, "a token in use was renewed again");
    }

    #[test]
    #[ignore = "needs a running server: MARFA_TEST_URL and MARFA_TEST_KEY"]
    fn a_copy_renews_a_token_the_server_refuses_and_drains_under_the_new_one() {
        let url = std::env::var("MARFA_TEST_URL").expect("MARFA_TEST_URL names the server");
        let key = std::env::var("MARFA_TEST_KEY").expect("MARFA_TEST_KEY holds a working key");
        let renewer = Renewing::answering(vec![Ok(key)]);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite").display().to_string();
        let core = Core::open(
            path,
            Some(url),
            Some("marfa_refused_by_the_server".into()),
            Some(renewer.clone() as Arc<dyn CredentialRenewer>),
        )
        .unwrap();
        core.hydrate(vec!["core.note".into()], SliceTier::Library, None)
            .unwrap();
        core.create_item(draft(
            "core.note",
            r#"{"title":"renewed","body":"sent under a renewed token"}"#,
        ))
        .unwrap();
        let report = core.drain(None).unwrap();
        assert_eq!((report.answered, report.undelivered), (1, 0), "{report:?}");
        assert_eq!(
            renewer.asked(),
            vec!["marfa_refused_by_the_server".to_string()]
        );
    }

    #[test]
    fn an_ended_sign_in_stops_the_drain_keeps_the_writes_and_is_not_renewed_again() {
        let server = quiet();
        let renewer = Renewing::answering(vec![
            Err(RenewalError::Ended {
                message: "invalid_grant".into(),
            }),
            Ok("fresh".into()),
        ]);
        let (_dir, core) = expired_with_writes(&server, &renewer);
        let before = format!("{:?}", core.queue().unwrap());

        for _ in 0..2 {
            let from = server.asked();
            let error = core.drain(None).unwrap_err();
            assert!(
                matches!(&error, MarfaError::SignedOut { origin, .. } if *origin == server.url),
                "{error:?}"
            );
            assert_eq!(error.code(), "signed_out");
            assert_eq!(
                server.bearing_since(from).len(),
                1,
                "the drain sent more once the sign-in had ended"
            );
        }
        assert_eq!(format!("{:?}", core.queue().unwrap()), before);
        // The renewer still had a token to answer, and was not asked for it.
        assert_eq!(renewer.asked(), vec!["stale".to_string()]);
    }

    #[test]
    fn a_renewal_the_network_stopped_keeps_the_writes_queued_and_renews_later() {
        let server = quiet();
        let renewer = Renewing::answering(vec![
            Err(RenewalError::Unavailable {
                message: "the token endpoint did not answer".into(),
            }),
            Ok("fresh".into()),
        ]);
        let (_dir, core) = expired_with_writes(&server, &renewer);
        let before = format!("{:?}", core.queue().unwrap());

        let from = server.asked();
        let report = core.drain(None).unwrap();
        assert!(
            report
                .unavailable
                .as_deref()
                .is_some_and(|why| why.contains("the token endpoint did not answer")),
            "{report:?}"
        );
        assert_eq!((report.answered, report.undelivered), (0, 2));
        assert_eq!(server.bearing_since(from).len(), 1);
        assert_eq!(format!("{:?}", core.queue().unwrap()), before);

        core.server_catalog(None).unwrap();
        assert_eq!(
            renewer.asked(),
            vec!["stale".to_string(), "stale".to_string()]
        );
        assert_eq!(
            server.sent_since(from).last().unwrap().2.as_deref(),
            Some("Bearer fresh")
        );
    }

    #[test]
    fn a_refused_renewal_reaches_the_app_as_its_own_error_keeps_the_writes_and_is_asked_again() {
        let server = quiet();
        let renewer = Renewing::answering(vec![
            Err(RenewalError::Refused {
                reason: RenewalFailure::Unreadable,
                message: "the answer was not a token".into(),
            }),
            Err(RenewalError::Refused {
                reason: RenewalFailure::Redirected,
                message: "the token endpoint redirected".into(),
            }),
            Ok("fresh".into()),
        ]);
        let (_dir, core) = expired_with_writes(&server, &renewer);
        let before = format!("{:?}", core.queue().unwrap());

        for reason in [RenewalFailure::Unreadable, RenewalFailure::Redirected] {
            let error = core.drain(None).unwrap_err();
            assert!(
                matches!(&error, MarfaError::RenewalRefused { reason: said, message }
                    if *said == reason && !message.is_empty()),
                "{error:?}"
            );
            assert_eq!(error.code(), "renewal_refused");
            assert_eq!(format!("{:?}", core.queue().unwrap()), before);
        }
        assert_eq!(
            renewer.asked().len(),
            2,
            "a refused renewal was not asked again"
        );

        // The witness: the renewer's next answer is a token, and the drain then sends.
        let report = core.drain(None).unwrap();
        assert_eq!(report.undelivered, 0, "{report:?}");
        assert_eq!(renewer.asked().len(), 3);
    }

    struct Heard {
        changes: std::sync::mpsc::Sender<Change>,
        ended: std::sync::mpsc::Sender<Option<MarfaError>>,
    }

    impl ChangeListener for Heard {
        fn changed(&self, change: Change) {
            let _ = self.changes.send(change);
        }
        fn ended(&self, error: Option<MarfaError>) {
            let _ = self.ended.send(error);
        }
    }

    #[test]
    fn a_follow_waits_for_a_first_hydration_then_follows() {
        let server = quiet();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite").display().to_string();
        let core = Core::open(path, Some(server.url.clone()), Some("k".into()), None).unwrap();
        let (changes, _heard) = std::sync::mpsc::channel();
        let (told, ended) = std::sync::mpsc::channel();
        let subscription = Arc::clone(&core).follow(
            false,
            Arc::new(Heard {
                changes,
                ended: told,
            }),
        );
        assert!(
            ended
                .recv_timeout(std::time::Duration::from_millis(400))
                .is_err(),
            "a follow on a copy never hydrated ended rather than waiting"
        );
        core.hydrate(vec!["core.note".into()], SliceTier::Library, None)
            .unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while server.streams.load(Ordering::SeqCst) == 0 {
            assert!(
                std::time::Instant::now() < until,
                "the follow never held a stream once the copy was hydrated"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        drop(subscription);
        assert_eq!(
            ended.recv_timeout(std::time::Duration::from_secs(2)),
            Ok(None)
        );
    }

    #[test]
    fn fill_tables_answers_nil_while_a_follow_holds_the_stream_and_a_report_once_it_ends() {
        let server = quiet();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite").display().to_string();
        let core = Core::open(path, Some(server.url.clone()), Some("k".into()), None).unwrap();
        core.hydrate(vec!["core.note".into()], SliceTier::Library, None)
            .unwrap();
        // The witness: with the stream free the call answers its report.
        assert!(core.fill_tables(None).unwrap().is_some());

        let (changes, _heard) = std::sync::mpsc::channel();
        let (told, ended) = std::sync::mpsc::channel();
        let subscription = Arc::clone(&core).follow(
            false,
            Arc::new(Heard {
                changes,
                ended: told,
            }),
        );
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while server.streams.load(Ordering::SeqCst) == 0 {
            assert!(
                std::time::Instant::now() < until,
                "the follow never held a stream"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(core.fill_tables(None).unwrap(), None);

        drop(subscription);
        assert_eq!(
            ended.recv_timeout(std::time::Duration::from_secs(2)),
            Ok(None)
        );
        assert!(core.fill_tables(None).unwrap().is_some());
    }

    #[test]
    fn a_watch_keeps_its_listener_through_a_hydration_that_takes_its_stream() {
        let server = quiet();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite").display().to_string();
        let core = Core::open(path, Some(server.url.clone()), Some("k".into()), None).unwrap();
        let (changes, _heard) = std::sync::mpsc::channel();
        let (told, ended) = std::sync::mpsc::channel();
        let subscription = Arc::clone(&core)
            .watch(
                false,
                Arc::new(Heard {
                    changes,
                    ended: told,
                }),
            )
            .unwrap();
        core.hydrate(vec!["core.note".into()], SliceTier::Library, None)
            .unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while server.streams.load(Ordering::SeqCst) == 0 {
            assert!(
                std::time::Instant::now() < until,
                "the watch never held a stream once the copy was hydrated"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        core.hydrate(vec!["core.note".into()], SliceTier::Library, None)
            .expect("a hydration was refused while a watch held the stream");
        assert!(
            ended
                .recv_timeout(std::time::Duration::from_millis(300))
                .is_err(),
            "a hydration ended the listener of a watch"
        );
        drop(subscription);
        assert_eq!(
            ended.recv_timeout(std::time::Duration::from_secs(2)),
            Ok(None)
        );
    }

    #[test]
    fn a_watch_of_a_reading_handle_tells_each_save_and_a_writer_with_no_server_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite").display().to_string();
        let writer = Core::open(path.clone(), None, None, None).unwrap();
        let (changes, _heard) = std::sync::mpsc::channel();
        let (told, _ended) = std::sync::mpsc::channel();
        assert!(matches!(
            Arc::clone(&writer).watch(
                false,
                Arc::new(Heard {
                    changes,
                    ended: told
                })
            ),
            Err(MarfaError::NoServer { .. })
        ));
        let reader = Core::open_reader(path).unwrap();
        let (changes, heard) = std::sync::mpsc::channel();
        let (told, _ended) = std::sync::mpsc::channel();
        let _subscription = Arc::clone(&reader)
            .watch(
                false,
                Arc::new(Heard {
                    changes,
                    ended: told,
                }),
            )
            .unwrap();
        let before = reader.data_version().unwrap();
        writer
            .create_item(Draft {
                state: None,
                capture_latitude: None,
                capture_longitude: None,
                edges: HashMap::new(),
                r#type: "core.note".into(),
                id: None,
                properties: parsed(r#"{"title":"saved","body":"b"}"#),
                tags: Vec::new(),
                tier: None,
                source: None,
                source_id: None,
                occurred_at: None,
                base_version: None,
            })
            .unwrap();
        match heard.recv_timeout(std::time::Duration::from_secs(5)) {
            Ok(Change::Saved { data_version, .. }) => assert_ne!(data_version, before),
            other => panic!("the writer saved and the watch told {other:?}"),
        }
    }

    /// A JSON object from its text, as the tests below write theirs.
    fn object(json: serde_json::Value) -> JsonObject {
        match json {
            serde_json::Value::Object(map) => map.into(),
            other => panic!("{other} is not an object"),
        }
    }

    fn parsed(json: &str) -> JsonObject {
        object(serde_json::from_str(json).unwrap())
    }

    /// An object as compact JSON text, keys in order.
    fn text(object: &JsonObject) -> String {
        serde_json::Value::Object(object.clone().into_map().unwrap()).to_string()
    }

    fn draft(r#type: &str, properties_json: &str) -> Draft {
        Draft {
            state: None,
            capture_latitude: None,
            capture_longitude: None,
            edges: HashMap::new(),
            r#type: r#type.into(),
            id: None,
            properties: parsed(properties_json),
            tags: Vec::new(),
            tier: None,
            source: None,
            source_id: None,
            occurred_at: None,
            base_version: None,
        }
    }

    fn edit(properties_json: &str, base_version: i64) -> Edit {
        Edit {
            occurred_at: None,
            clear_occurred_at: false,
            properties: parsed(properties_json),
            replace_properties: false,
            clear_properties: Vec::new(),
            base_version,
            source_id: None,
            r#type: None,
            tier: None,
            exact: false,
        }
    }

    #[test]
    fn an_edit_crosses_with_its_move_and_its_whole_properties() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite").display().to_string();
        let core = Core::open(path, None, None, None).unwrap();
        let note = core
            .create_item(draft(
                "core.note",
                r#"{"body":"b","title":"t","notes":"n"}"#,
            ))
            .unwrap()
            .item_id
            .unwrap();
        let body =
            |write: &QueuedWrite| serde_json::Value::Object(write.body.clone().into_map().unwrap());

        let merged = core
            .update_item(note.clone(), edit(r#"{"title":"T"}"#, 0))
            .unwrap();
        assert_eq!(body(&merged).get("properties_mode"), None);
        let held = core.get(note.clone()).unwrap().unwrap();
        assert_eq!(
            text(&held.properties),
            r#"{"body":"b","title":"T","notes":"n"}"#
        );

        let replaced = core
            .update_item(
                note.clone(),
                Edit {
                    occurred_at: None,
                    clear_occurred_at: false,
                    replace_properties: true,
                    ..edit(r#"{"body":"b2"}"#, 0)
                },
            )
            .unwrap();
        assert_eq!(body(&replaced)["properties_mode"], "replace");
        assert_eq!(
            text(&core.get(note.clone()).unwrap().unwrap().properties),
            r#"{"body":"b2"}"#,
            "a whole edit left the properties it did not name"
        );

        let moved = core
            .update_item(
                note.clone(),
                Edit {
                    occurred_at: None,
                    clear_occurred_at: false,
                    r#type: Some("core.task".into()),
                    tier: Some(Tier::Feed),
                    ..edit(r#"{"title":"a task"}"#, 0)
                },
            )
            .unwrap();
        assert_eq!(
            (
                &body(&moved)["type"],
                &body(&moved)["retype"],
                &body(&moved)["tier"]
            ),
            (
                &serde_json::json!("core.task"),
                &serde_json::json!(true),
                &serde_json::json!("feed")
            )
        );
        let held = core.get(note.clone()).unwrap().unwrap();
        assert_eq!(
            (held.r#type.as_str(), held.tier),
            ("core.task", Some(Tier::Feed))
        );

        let queued = core.queue().unwrap().len();
        assert!(matches!(
            core.update_item(
                note.clone(),
                Edit {
                    occurred_at: None,
                    clear_occurred_at: false,
                    r#type: Some("acme.nothing".into()),
                    ..edit("{}", 0)
                },
            ),
            Err(MarfaError::UnknownType { .. })
        ));
        assert_eq!(
            core.queue().unwrap().len(),
            queued,
            "a retype to a type the catalog does not hold was queued"
        );
        assert_eq!(core.get(note).unwrap().unwrap().r#type, "core.task");
    }

    #[test]
    fn an_edge_edit_crosses_with_the_one_end_it_moves() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite").display().to_string();
        let core = Core::open(path, None, None, None).unwrap();
        let note = |title: &str| {
            core.create_item(draft(
                "core.note",
                &format!(r#"{{"body":"b","title":"{title}"}}"#),
            ))
            .unwrap()
            .item_id
            .unwrap()
        };
        let (first, second, third, child) =
            (note("first"), note("second"), note("third"), note("child"));
        let edge = core
            .create_edge(EdgeDraft {
                from_id: first.clone(),
                to_id: child.clone(),
                edge_type: "parent-of".into(),
                properties: JsonObject::default(),
                id: None,
            })
            .unwrap()
            .edge_id
            .unwrap();
        let move_to = |end: EdgeEnd, to: &str| EdgeEdit {
            properties: JsonObject::default(),
            base_version: 0,
            moves: Some(EdgeMove { end, to: to.into() }),
        };

        let moved = core
            .update_edge(edge.clone(), move_to(EdgeEnd::From, &second))
            .unwrap()
            .expect("a move of an end was not queued");
        let body = serde_json::Value::Object(moved.body.clone().into_map().unwrap());
        assert_eq!(body["from_id"], serde_json::json!(second));
        assert_eq!(body.get("to_id"), None);
        let parents: Vec<String> = core
            .edges_to(child.clone())
            .unwrap()
            .into_iter()
            .map(|edge| edge.from_id)
            .collect();
        assert_eq!(parents, vec![second.clone()]);
        assert!(core.edges_from(first.clone()).unwrap().is_empty());

        let queued = core.queue().unwrap().len();
        assert!(
            core.update_edge(edge.clone(), move_to(EdgeEnd::From, &second))
                .unwrap()
                .is_none(),
            "a move to the source the edge holds was queued"
        );
        assert_eq!(core.queue().unwrap().len(), queued);
        for (end, to, code) in [
            (EdgeEnd::From, child.as_str(), "edge_cycle"),
            (EdgeEnd::To, first.as_str(), "validation_error"),
        ] {
            match core.update_edge(edge.clone(), move_to(end, to)) {
                Err(MarfaError::Validation { code: refused, .. }) => assert_eq!(refused, code),
                other => panic!("a move the server refuses was answered {other:?}"),
            }
            let moves = EdgeMove { end, to: to.into() };
            match core.check_edge_move(edge.clone(), moves) {
                Err(MarfaError::Validation { code: refused, .. }) => assert_eq!(refused, code),
                other => panic!("the check of a move the server refuses was answered {other:?}"),
            }
        }
        let parent = |source: &str| EdgeDraft {
            from_id: source.into(),
            to_id: child.clone(),
            edge_type: "parent-of".into(),
            properties: JsonObject::default(),
            id: None,
        };
        for (source, details) in [
            (
                &second,
                serde_json::json!({
                    "edge_type": "parent-of",
                    "from_id": second,
                    "to_id": child,
                    "constraint": "duplicate",
                }),
            ),
            (
                &third,
                serde_json::json!({
                    "edge_type": "parent-of",
                    "to_id": child,
                    "constraint": "cardinality",
                }),
            ),
        ] {
            match core.check_edge(parent(source)) {
                Err(MarfaError::Validation {
                    code,
                    details: Some(carried),
                    ..
                }) => {
                    assert_eq!(code, "edge_constraint_violation");
                    assert_eq!(carried, JsonValue::from(details));
                }
                other => panic!("a second parent was answered {other:?}"),
            }
        }
        for to in [&second, &third] {
            core.check_edge_move(
                edge.clone(),
                EdgeMove {
                    end: EdgeEnd::From,
                    to: to.clone(),
                },
            )
            .expect("the check refused a move the update takes");
        }
        assert_eq!(core.queue().unwrap().len(), queued);
    }

    #[test]
    fn an_item_crosses_with_the_title_and_body_its_type_names() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite").display().to_string();
        let core = Core::open(path, None, None, None).unwrap();
        let event = core
            .create_item(draft(
                "core.event",
                r#"{"title":"Standup","description":"Daily","body":"not the body","starts_at":"2026-01-01T09:00:00Z"}"#,
            ))
            .unwrap()
            .item_id
            .unwrap();
        let held = core.get(event).unwrap().unwrap();
        assert_eq!(
            (held.title.as_deref(), held.body.as_deref()),
            (Some("Standup"), Some("Daily")),
            "an event's body was read from somewhere other than its description"
        );
        let listed = core
            .list(
                ListFilters::default(),
                Some(Sort {
                    field: Some(SortField::CreatedAt),
                    direction: Some(SortDirection::Descending),
                }),
            )
            .unwrap()
            .items();
        assert_eq!(listed[0].body.as_deref(), Some("Daily"));
    }

    #[test]
    fn beside_updated_after_either_half_of_its_order_is_taken_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite").display().to_string();
        let core = Core::open(path, None, None, None).unwrap();
        core.create_item(draft("core.note", r#"{"body":"x"}"#))
            .unwrap();
        let after = || ListFilters {
            updated_after: Some("2000-01-01T00:00:00Z".into()),
            ..ListFilters::default()
        };
        for (field, direction, taken) in [
            (Some(SortField::UpdatedAt), None, true),
            (None, Some(SortDirection::Ascending), true),
            (Some(SortField::CreatedAt), None, false),
            (None, Some(SortDirection::Descending), false),
        ] {
            let name = format!("{field:?} {direction:?}");
            let listed = core.list(after(), Some(Sort { field, direction }));
            assert_eq!(listed.is_ok(), taken, "{name}: {listed:?}");
        }
    }

    /// A copy with an app type that declares one field, so a property it
    /// does not declare is one the app has never seen.
    /// The fixture's entries are `app.*`, which a listing shows only where it names the type.
    fn entries() -> ListFilters {
        ListFilters {
            types: Some(vec!["app.test.entry".into()]),
            ..ListFilters::default()
        }
    }

    fn entry_search() -> SearchFilters {
        SearchFilters {
            types: Some(vec!["app.test.entry".into()]),
            ..SearchFilters::default()
        }
    }

    fn copy_with_entries() -> (tempfile::TempDir, std::path::PathBuf, Arc<Core>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite");
        let core = Core::open(path.display().to_string(), None, None, None).unwrap();
        core.declare_types(vec![parsed(
            r#"{"id":"app.test.entry","fields":{"title":{"type":"string"}}}"#,
        )])
        .unwrap();
        (dir, path, core)
    }

    #[test]
    fn a_value_nested_past_what_the_server_reads_is_refused_invalid_whole() {
        let (_dir, _path, core) = copy_with_entries();
        let nested = |arrays: usize| {
            let deep = (0..arrays).fold(JsonValue::Null, |inner, _| JsonValue::Array(vec![inner]));
            JsonObject {
                members: vec![JsonMember {
                    key: "deep".into(),
                    value: deep,
                }],
            }
        };
        let id = core
            .create_item(draft("app.test.entry", r#"{"title":"t"}"#))
            .unwrap()
            .item_id
            .unwrap();
        let version = core.get(id.clone()).unwrap().unwrap().version;
        let queued = core.queue().unwrap().len();
        // The properties object and 63 arrays pass the binding's own limit,
        // and the body that holds them is one level too deep for the core.
        for arrays in [62 + 1, 62 + 2, 200] {
            let created = core.create_item(Draft {
                state: None,
                capture_latitude: None,
                capture_longitude: None,
                edges: HashMap::new(),
                properties: nested(arrays),
                ..draft("app.test.entry", "{}")
            });
            let updated = core.update_item(
                id.clone(),
                Edit {
                    occurred_at: None,
                    clear_occurred_at: false,
                    properties: nested(arrays),
                    ..edit("{}", version)
                },
            );
            for refusal in [created.map(|_| ()), updated.map(|_| ())] {
                assert!(
                    matches!(refusal, Err(MarfaError::Invalid { .. })),
                    "{arrays}: {refusal:?}"
                );
            }
        }
        assert_eq!(core.queue().unwrap().len(), queued);
        core.create_item(Draft {
            state: None,
            capture_latitude: None,
            capture_longitude: None,
            edges: HashMap::new(),
            properties: nested(62),
            ..draft("app.test.entry", "{}")
        })
        .unwrap();
        assert_eq!(core.queue().unwrap().len(), queued + 1);
    }

    #[test]
    fn properties_of_every_json_kind_cross_in_and_out_unchanged() {
        let (_dir, _path, core) = copy_with_entries();
        let properties = r#"{
            "title": "caf\u00e9 \ud83d\ude00 \u2028 \n \"quoted\"",
            "nothing": null, "yes": true, "no": false,
            "small": -7, "beyond": 1152921504606847000, "least": -1152921504606847000,
            "ratio": 0.1, "whole": 2.0, "tiny": 1e-300,
            "list": [1, [2, [3, {"deep": [null, "x"]}]]], "empty": {}, "none": [],
            "z": 1, "a": 2, "10": 3, "2": 4
        }"#;
        let id = core
            .create_item(draft("app.test.entry", properties))
            .unwrap()
            .item_id
            .unwrap();
        let held = core.get(id.clone()).unwrap().unwrap();
        assert_eq!(held.unreadable_properties, None);
        // The copy writes a number as the server does, so a whole float is an
        // integer, and keeps the keys in the order they were written.
        let wanted = parsed(
            r#"{
            "title": "caf\u00e9 \ud83d\ude00 \u2028 \n \"quoted\"",
            "nothing": null, "yes": true, "no": false,
            "small": -7, "beyond": 1152921504606847000, "least": -1152921504606847000,
            "ratio": 0.1, "whole": 2, "tiny": 1e-300,
            "list": [1, [2, [3, {"deep": [null, "x"]}]]], "empty": {}, "none": [],
            "z": 1, "a": 2, "10": 3, "2": 4
        }"#,
        );
        assert_eq!(held.properties, wanted);
        let member = |name: &str| {
            held.properties
                .members
                .iter()
                .find(|m| m.key == name)
                .map(|m| m.value.clone())
        };
        assert_eq!(
            member("beyond"),
            Some(JsonValue::Integer(1_152_921_504_606_847_000))
        );
        assert_eq!(
            member("least"),
            Some(JsonValue::Integer(-1_152_921_504_606_847_000))
        );
        assert_eq!(member("ratio"), Some(JsonValue::Number(0.1)));
        assert_eq!(member("whole"), Some(JsonValue::Integer(2)));
        assert_eq!(member("nothing"), Some(JsonValue::Null));
        let listed = core
            .list(
                entries(),
                Some(Sort {
                    field: Some(SortField::CreatedAt),
                    direction: Some(SortDirection::Ascending),
                }),
            )
            .unwrap()
            .items();
        assert_eq!(listed[0].properties, wanted);
        // An integer the server would serve back with other digits is refused.
        for value in ["9007199254740993", "-9223372036854775808"] {
            let refused = core.create_item(draft(
                "app.test.entry",
                &format!(r#"{{"beyond": {value}}}"#),
            ));
            assert!(
                matches!(refused, Err(MarfaError::Validation { .. })),
                "{value}: {refused:?}"
            );
        }
    }

    #[test]
    fn a_draft_and_an_edit_that_name_no_properties_cross_as_an_empty_object() {
        let (_dir, _path, core) = copy_with_entries();
        let id = core
            .create_item(Draft {
                state: None,
                capture_latitude: None,
                capture_longitude: None,
                edges: HashMap::new(),
                properties: JsonObject::default(),
                ..draft("app.test.entry", "{}")
            })
            .unwrap()
            .item_id
            .unwrap();
        let held = core.get(id.clone()).unwrap().unwrap();
        assert!(held.properties.members.is_empty());
        assert_eq!(held.unreadable_properties, None);
        let write = core
            .update_item(
                id,
                Edit {
                    occurred_at: None,
                    clear_occurred_at: false,
                    tier: Some(Tier::Feed),
                    ..edit("{}", held.version)
                },
            )
            .unwrap();
        let sent = write.body.members.iter().find(|m| m.key == "properties");
        assert_eq!(
            sent.map(|m| &m.value),
            Some(&JsonValue::Object(JsonObject::default()))
        );
    }

    #[test]
    fn an_edit_keeps_every_property_it_does_not_name_including_ones_the_type_does_not_declare() {
        let (_dir, _path, core) = copy_with_entries();
        let id = core
            .create_item(draft(
                "app.test.entry",
                r#"{"title":"t","unknown":{"nested":[1,2.5,"x"]},"also":null}"#,
            ))
            .unwrap()
            .item_id
            .unwrap();
        let version = core.get(id.clone()).unwrap().unwrap().version;
        core.update_item(id.clone(), edit(r#"{"title":"T"}"#, version))
            .unwrap();
        assert_eq!(
            text(&core.get(id.clone()).unwrap().unwrap().properties),
            r#"{"title":"T","unknown":{"nested":[1,2.5,"x"]},"also":null}"#
        );
        // A clear removes what it names and no other.
        let version = core.get(id.clone()).unwrap().unwrap().version;
        let cleared = core
            .update_item(
                id.clone(),
                Edit {
                    clear_properties: vec!["also".into()],
                    ..edit("{}", version)
                },
            )
            .unwrap();
        assert_eq!(
            text(&core.get(id.clone()).unwrap().unwrap().properties),
            r#"{"title":"T","unknown":{"nested":[1,2.5,"x"]}}"#
        );
        let sent = cleared
            .body
            .members
            .iter()
            .find(|m| m.key == "clear_properties");
        assert_eq!(
            sent.map(|m| &m.value),
            Some(&JsonValue::Array(vec![JsonValue::String("also".into())]))
        );
        // A whole edit clears what it leaves out, which is its meaning.
        core.update_item(
            id.clone(),
            Edit {
                occurred_at: None,
                clear_occurred_at: false,
                replace_properties: true,
                ..edit(r#"{"title":"U"}"#, version)
            },
        )
        .unwrap();
        assert_eq!(
            text(&core.get(id).unwrap().unwrap().properties),
            r#"{"title":"U"}"#
        );
    }

    #[test]
    fn an_exact_edit_asks_the_server_to_refuse_it_where_the_item_has_moved() {
        let (_dir, _path, core) = copy_with_entries();
        for exact in [false, true] {
            let id = core
                .create_item(draft("app.test.entry", r#"{"title":"t"}"#))
                .unwrap()
                .item_id
                .unwrap();
            let version = core.get(id.clone()).unwrap().unwrap().version;
            let queued = core
                .update_item(
                    id,
                    Edit {
                        exact,
                        ..edit(r#"{"title":"T"}"#, version)
                    },
                )
                .unwrap();
            let named = queued
                .body
                .members
                .iter()
                .find(|m| m.key == "version_match")
                .map(|m| &m.value);
            assert_eq!(
                named,
                exact.then(|| JsonValue::String("exact".into())).as_ref(),
                "exact {exact}"
            );
        }
    }

    #[test]
    fn a_value_the_core_cannot_hold_is_refused_before_anything_is_queued() {
        let (_dir, _path, core) = copy_with_entries();
        let id = core
            .create_item(draft("app.test.entry", r#"{"title":"t"}"#))
            .unwrap()
            .item_id
            .unwrap();
        let version = core.get(id.clone()).unwrap().unwrap().version;
        let queued = core.queue().unwrap().len();
        let member = |key: &str, value: JsonValue| JsonObject {
            members: vec![JsonMember {
                key: key.into(),
                value,
            }],
        };
        let twice = JsonObject {
            members: vec![
                JsonMember {
                    key: "a".into(),
                    value: JsonValue::Null,
                },
                JsonMember {
                    key: "a".into(),
                    value: JsonValue::Bool(true),
                },
            ],
        };
        for bad in [
            member("rating", JsonValue::Number(f64::NAN)),
            member(
                "rating",
                JsonValue::Array(vec![JsonValue::Number(f64::INFINITY)]),
            ),
            twice,
        ] {
            let created = core.create_item(Draft {
                state: None,
                capture_latitude: None,
                capture_longitude: None,
                edges: HashMap::new(),
                properties: bad.clone(),
                ..draft("app.test.entry", "{}")
            });
            let updated = core.update_item(
                id.clone(),
                Edit {
                    occurred_at: None,
                    clear_occurred_at: false,
                    properties: bad.clone(),
                    ..edit("{}", version)
                },
            );
            let extension = core.write_extension(id.clone(), "acme.x".into(), bad.clone(), None);
            for refusal in [
                created.map(|_| ()),
                updated.map(|_| ()),
                extension.map(|_| ()),
            ] {
                assert!(
                    matches!(refusal, Err(MarfaError::Invalid { .. })),
                    "{bad:?}"
                );
            }
        }
        assert_eq!(core.queue().unwrap().len(), queued);
    }

    #[test]
    fn a_row_nested_past_the_depth_limit_crosses_flagged_in_a_listing_as_in_a_read_of_it() {
        let (_dir, path, core) = copy_with_entries();
        let mut ids = Vec::new();
        for title in ["kept", "deep"] {
            ids.push(
                core.create_item(draft(
                    "app.test.entry",
                    &format!(r#"{{"title":"{title}"}}"#),
                ))
                .unwrap()
                .item_id
                .unwrap(),
            );
        }
        let deep = (1..70).fold("null".to_string(), |inner, _| format!("[{inner}]"));
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute(
                "UPDATE items SET properties = ?1 WHERE id = ?2",
                [format!(r#"{{"deep":{deep}}}"#).as_str(), ids[1].as_str()],
            )
            .unwrap();

        let listed = core.list(entries(), None).unwrap().items();
        assert_eq!(listed.len(), 2, "one deep row takes down the listing");
        let held = listed.iter().find(|item| item.id == ids[1]).unwrap();
        assert!(held.properties.members.is_empty());
        assert!(held.unreadable_properties.is_some());
        assert_eq!(Some(held), core.get(ids[1].clone()).unwrap().as_ref());
    }

    #[test]
    fn a_row_with_unreadable_properties_crosses_flagged_and_does_not_fail_a_list_or_a_search() {
        let (_dir, path, core) = copy_with_entries();
        let mut ids = Vec::new();
        for title in ["kept zebra", "torn zebra", "bare zebra"] {
            ids.push(
                core.create_item(draft(
                    "app.test.entry",
                    &format!(r#"{{"title":"{title}"}}"#),
                ))
                .unwrap()
                .item_id
                .unwrap(),
            );
        }
        {
            let store = rusqlite::Connection::open(&path).unwrap();
            for (id, damage) in [(&ids[1], "{\"title\":"), (&ids[2], "[1]")] {
                store
                    .execute(
                        "UPDATE items SET properties = ?1 WHERE id = ?2",
                        [damage, id.as_str()],
                    )
                    .unwrap();
            }
        }
        let by_creation = Sort {
            field: Some(SortField::CreatedAt),
            direction: Some(SortDirection::Ascending),
        };
        let listed = core.list(entries(), Some(by_creation)).unwrap().items();
        assert_eq!(listed.len(), 3);
        assert_eq!(listed[0].unreadable_properties, None);
        assert_eq!(text(&listed[0].properties), r#"{"title":"kept zebra"}"#);
        for damaged in &listed[1..] {
            assert!(damaged.properties.members.is_empty());
            assert!(damaged.unreadable_properties.is_some());
            assert_eq!(damaged.title, None);
            assert_eq!(
                damaged.state,
                ItemState::Active,
                "the rest of the row is as held"
            );
        }
        let hits = core
            .search("zebra".into(), entry_search(), 10)
            .unwrap()
            .hits;
        assert_eq!(hits.len(), 3);
        assert_eq!(
            hits.iter()
                .filter(|hit| hit.item.unreadable_properties.is_some())
                .count(),
            2
        );
        // A damaged row matches no property condition: a filtered list and a
        // filtered search leave it out and still answer.
        let filter = Some(r#"properties.title eq "kept zebra""#.to_string());
        let filtered = core
            .list(
                ListFilters {
                    filter: filter.clone(),
                    ..entries()
                },
                Some(Sort {
                    field: Some(SortField::CreatedAt),
                    direction: Some(SortDirection::Ascending),
                }),
            )
            .unwrap()
            .items();
        assert_eq!(
            filtered.iter().map(|i| i.id.clone()).collect::<Vec<_>>(),
            [ids[0].clone()]
        );
        let found = core
            .search(
                "zebra".into(),
                SearchFilters {
                    filter,
                    ..entry_search()
                },
                10,
            )
            .unwrap()
            .hits;
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].item.id, ids[0]);

        let one = core.get(ids[1].clone()).unwrap().unwrap();
        assert!(one.unreadable_properties.is_some());
        assert_eq!(core.status().unwrap().items, 3);
    }

    #[test]
    fn an_edges_properties_cross_both_ways_and_a_damaged_edge_is_flagged_not_fatal() {
        let (_dir, path, core) = copy_with_entries();
        let item = |title: &str| {
            core.create_item(draft(
                "app.test.entry",
                &format!(r#"{{"title":"{title}"}}"#),
            ))
            .unwrap()
            .item_id
            .unwrap()
        };
        let (reply, root, other) = (item("reply"), item("root"), item("other"));
        let thread = core
            .create_edge(EdgeDraft {
                from_id: reply.clone(),
                to_id: root.clone(),
                edge_type: "in-thread".into(),
                properties: parsed(r#"{"position":1}"#),
                id: None,
            })
            .unwrap()
            .edge_id
            .unwrap();
        let plain = core
            .create_edge(EdgeDraft {
                from_id: other.clone(),
                to_id: root.clone(),
                edge_type: "in-thread".into(),
                properties: JsonObject::default(),
                id: None,
            })
            .unwrap()
            .edge_id
            .unwrap();
        let from = core.edges_from(reply.clone()).unwrap();
        assert_eq!(text(&from[0].properties), r#"{"position":1}"#);
        assert_eq!(from[0].unreadable_properties, None);

        core.update_edge(
            thread.clone(),
            EdgeEdit {
                properties: parsed(r#"{"position":2}"#),
                base_version: 0,
                moves: None,
            },
        )
        .unwrap();
        assert_eq!(
            text(&core.edges_from(reply).unwrap()[0].properties),
            r#"{"position":2}"#
        );

        rusqlite::Connection::open(&path)
            .unwrap()
            .execute("UPDATE edges SET properties = '{' WHERE id = ?1", [&plain])
            .unwrap();
        let to = core.edges_to(root).unwrap();
        assert_eq!(to.len(), 2);
        let damaged = to.iter().find(|edge| edge.id == plain).unwrap();
        assert!(damaged.properties.members.is_empty());
        assert!(damaged.unreadable_properties.is_some());
        let sound = to.iter().find(|edge| edge.id == thread).unwrap();
        assert_eq!(sound.unreadable_properties, None);
        assert_eq!(core.edges_of_type("in-thread".into()).unwrap().len(), 2);
    }

    #[test]
    fn a_queued_writes_answer_crosses_as_the_value_it_holds() {
        let queued_with = |answer: Option<&str>| {
            let mut write = marfa_core::QueuedWrite {
                id: "q".into(),
                kind: marfa_core::WriteKind::UpdateItem,
                item_id: None,
                to_id: None,
                edge_id: None,
                namespace: None,
                tag: None,
                blob: None,
                base_version: None,
                idempotency_key: "k".into(),
                depends_on: Vec::new(),
                follows: None,
                verdict: None,
                reason: None,
                answer: None,
                refusal: None,
                body: serde_json::json!({ "properties": { "title": "t" } }),
                conflicted_copy_id: None,
                refusals: 0,
                table: None,
                batched_with: None,
                conflicts: Vec::new(),
                environmental_streak: 0,
                last_failure: None,
                seq: 1,
                queued_at: String::new(),
                answered_at: None,
                answered_after_seq: None,
            };
            write.answer = answer.map(str::to_string);
            super::queued(write).unwrap()
        };
        assert_eq!(queued_with(None).answer, None);
        assert_eq!(
            queued_with(Some(
                r#"{"data":{"id":"i","version":4},"flags":[1,2.5,null]}"#
            ))
            .answer,
            Some(JsonValue::from(
                serde_json::json!({ "data": { "id": "i", "version": 4 }, "flags": [1, 2.5, null] })
            ))
        );
        assert_eq!(
            queued_with(Some("<html>Bad Gateway</html>")).answer,
            Some(JsonValue::String("<html>Bad Gateway</html>".into()))
        );
        assert_eq!(
            queued_with(None).body,
            parsed(r#"{"properties":{"title":"t"}}"#)
        );
    }

    #[test]
    fn a_copy_declares_types_and_hands_them_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite").display().to_string();
        let core = Core::open(path, None, None, None).unwrap();
        core.declare_types(vec![parsed(
            r#"{"id":"app.recipe.entry","fields":{"title":{"type":"string","required":true}}}"#,
        )])
        .unwrap();
        let held = core.declared_types().unwrap();
        assert_eq!(held.len(), 1);
        assert!(text(&held[0]).contains("app.recipe.entry"));
        assert!(matches!(
            core.declare_types(vec![JsonObject {
                members: vec![JsonMember {
                    key: "id".into(),
                    value: JsonValue::Number(f64::INFINITY),
                }],
            }]),
            Err(MarfaError::Invalid { .. })
        ));
    }

    #[test]
    fn a_subscription_let_go_ends_its_follow() {
        let server = quiet();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite").display().to_string();
        let core = Core::open(path, Some(server.url.clone()), Some("k".into()), None).unwrap();
        core.hydrate(vec!["core.note".into()], SliceTier::Library, None)
            .unwrap();
        let (told, ended) = std::sync::mpsc::channel();
        let subscription = Arc::clone(&core).follow(false, Arc::new(Told(told)));
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while server.streams.load(Ordering::SeqCst) == 0 {
            assert!(
                std::time::Instant::now() < until,
                "the follow never held a stream"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        drop(subscription);
        assert_eq!(
            ended.recv_timeout(std::time::Duration::from_secs(2)),
            Ok(None),
            "a subscription let go left its follow holding the store"
        );
    }

    #[test]
    fn reach_expiry_ends_subscription_once_with_typed_error() {
        let server = quiet();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite").display().to_string();
        let core = Core::open(
            path.clone(),
            Some(server.url.clone()),
            Some("k".into()),
            None,
        )
        .unwrap();
        core.hydrate(vec!["core.note".into()], SliceTier::Library, None)
            .unwrap();
        let reader = Core::open_reader(path).unwrap();
        let (told, ended) = std::sync::mpsc::channel();
        let subscription = Arc::clone(&core).follow(false, Arc::new(Told(told)));
        server.expire.store(true, Ordering::SeqCst);
        let error = ended
            .recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        assert!(
            matches!(error, Some(MarfaError::CopyExpired { reason, .. }) if reason == "reach_changed")
        );
        assert!(matches!(
            reader.status().unwrap().hydration,
            Hydration::Expired
        ));
        assert!(matches!(
            reader.get("absent".into()),
            Err(MarfaError::HydrationIncomplete { .. })
        ));
        drop(subscription);
        assert!(
            ended
                .recv_timeout(std::time::Duration::from_millis(100))
                .is_err()
        );
    }

    struct Reopens {
        path: String,
        handle: std::sync::mpsc::Sender<Handle>,
    }

    impl ChangeListener for Reopens {
        fn changed(&self, _: Change) {}
        fn ended(&self, _: Option<MarfaError>) {
            let reopened = Core::open(self.path.clone(), None, None, None).unwrap();
            let _ = self.handle.send(reopened.held_handle());
        }
    }

    #[test]
    fn a_follow_lets_go_of_the_store_before_it_says_it_ended() {
        let server = quiet();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite").display().to_string();
        let core = Core::open(
            path.clone(),
            Some(server.url.clone()),
            Some("k".into()),
            None,
        )
        .unwrap();
        core.hydrate(vec!["core.note".into()], SliceTier::Library, None)
            .unwrap();
        let (handle, reopened) = std::sync::mpsc::channel();
        let subscription = Arc::clone(&core).follow(false, Arc::new(Reopens { path, handle }));
        let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while server.streams.load(Ordering::SeqCst) == 0 {
            assert!(
                std::time::Instant::now() < until,
                "the follow never held a stream"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        drop(core);
        subscription.stop();
        let handle = reopened
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("the follow never said it ended");
        assert!(
            matches!(handle, Handle::Writer),
            "a store opened again on being told the follow ended was still held by it"
        );
    }

    #[test]
    fn a_store_opened_to_read_is_never_made_never_the_writer_and_hears_of_saves() {
        let dir = tempfile::tempdir().unwrap();
        let absent = dir.path().join("absent.sqlite");
        assert!(Core::open_reader(absent.display().to_string()).is_err());
        assert!(
            !absent.exists(),
            "a reading open made a store where there was none"
        );

        let server = quiet();
        let path = dir.path().join("core.sqlite").display().to_string();
        let writer = Core::open(path.clone(), Some(server.url), Some("k".into()), None).unwrap();
        writer
            .hydrate(vec!["core.note".into()], SliceTier::Library, None)
            .unwrap();
        let reader = Core::open_reader(path).unwrap();
        assert!(matches!(reader.held_handle(), Handle::Reader));
        let before = reader.data_version().unwrap();
        writer
            .create_item(Draft {
                state: None,
                capture_latitude: None,
                capture_longitude: None,
                edges: HashMap::new(),
                r#type: "core.note".into(),
                id: None,
                properties: parsed(r#"{"title":"saved"}"#),
                tags: Vec::new(),
                tier: None,
                source: None,
                source_id: None,
                occurred_at: None,
                base_version: None,
            })
            .unwrap();
        assert_ne!(
            reader.data_version().unwrap(),
            before,
            "the writer saved and the reader was not told"
        );
    }

    fn queue_note(path: &str, title: &str) -> String {
        let core = Core::open(path.to_string(), None, None, None).unwrap();
        core.create_item(Draft {
            state: None,
            capture_latitude: None,
            capture_longitude: None,
            edges: HashMap::new(),
            r#type: "core.note".into(),
            properties: object(serde_json::json!({ "title": title })),
            id: None,
            tags: Vec::new(),
            tier: None,
            source: None,
            source_id: None,
            occurred_at: None,
            base_version: None,
        })
        .unwrap()
        .id
    }

    #[test]
    fn a_store_is_removed_only_with_the_confirmation_of_the_writes_it_holds() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite").display().to_string();
        let first = queue_note(&path, "first");
        let shown = read_unsent(path.clone()).unwrap();
        assert_eq!(shown.writes.len(), 1);
        assert_eq!(shown.writes[0].id, first);
        let late = queue_note(&path, "late");

        for agreed in [shown.confirmation.clone(), String::new()] {
            assert!(matches!(
                remove_store(path.clone(), agreed),
                Err(MarfaError::UnsentDiffers {
                    unsent: Some(2),
                    ..
                })
            ));
            assert_eq!(read_unsent(path.clone()).unwrap().writes.len(), 2);
        }

        let both = read_unsent(path.clone()).unwrap();
        assert!(both.writes.iter().any(|write| write.id == late));
        remove_store(path.clone(), both.confirmation).unwrap();
        assert!(!std::path::Path::new(&path).exists());
        let nothing = read_unsent(path.clone()).unwrap();
        assert!(nothing.writes.is_empty());
        remove_store(path.clone(), nothing.confirmation).unwrap();
    }
}
