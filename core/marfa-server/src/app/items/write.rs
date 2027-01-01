//! [`apply`] is the one way an item is written, with every access check on the committed state.

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use arc_swap::ArcSwap;
use marfa_rules::catalog::Catalog as Rules;
use marfa_rules::conflict::{
    self, Detection, ItemFields, MergePolicy, Precondition, Stale, Strategy,
};
use marfa_rules::error::RuleError;
use marfa_rules::fingerprint::Digest;
use marfa_rules::pointer::{self, pointer};
use marfa_rules::schema::{OWN_ORDER, keeps_own_table};
use marfa_rules::{number, validation};
use rusqlite::Transaction;
use serde_json::{Map, Value, json};
use uuid::Uuid;

mod enrichment;

use super::bulk::{Counts, Entered, Entry, Note, Page, rollback};
use super::file_fields;
use super::index;
use super::plan::{
    self, Act, Asked, Gate, Moving, Purging, invalid_transition, require_version, state_moved,
};
use super::rows::{self, Landed, Moved, NewRow};
use super::{
    HostNames, Item, Keys, Selected, Snapshot, Writer, check_keys, link_in, metadata_for,
    metadata_text, not_found, parsed, summary_of, title_key,
};
use crate::app::App;
use crate::app::access::{Caller, Level, Permission};
use crate::app::base::{self, Base};
use crate::app::blobs::Hash;
use crate::app::blobs::references::{self, Decided, Naming, Row as Referencing};
use crate::app::catalog::{self, Catalog, Snapshot as Reading};
use crate::app::connectors::ReadOnly;
use crate::app::edges::write::{self as edges, Inline, Writing as EdgeWriting};
use crate::app::events::Event;
use crate::app::faults::HOLD_BULK_PAGE;
use crate::app::folders::{self, FOLDER_TYPE};
use crate::app::idempotency::{self, Claim, Need};
use crate::app::instance;
use crate::app::query::VIEW_TYPE;
use crate::app::refusal::{Code, Refusal, Result};
use crate::app::sources;
use crate::app::unit::Unit;
use crate::app::views;

const COPY_TAG: &str = "conflicted-copy";
const FILE_TYPE: &str = "core.file";
const FILE_SIZE: &str = "size_bytes";

#[derive(Debug, Default)]
pub struct Put {
    pub type_id: String,
    pub properties: Option<Map<String, Value>>,
    pub id: Option<String>,
    pub state: Option<String>,
    pub occurred_at: Option<String>,
    pub source: Option<String>,
    pub source_id: Option<String>,
    pub create_only: bool,
    pub version: Option<i64>,
    pub fingerprint: Option<Digest>,
    pub tier: Option<String>,
    pub capture_latitude: Option<f64>,
    pub capture_longitude: Option<f64>,
    pub tags: Option<Vec<String>>,
    pub read_tags: Option<Vec<String>>,
    pub edges: Option<Inline>,
    pub read_only_reason: Option<Option<String>>,
}

impl Put {
    pub fn allow_reverse_names(&mut self) {
        if let Some(edges) = &mut self.edges {
            edges.reverse_names = true;
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Settle {
    #[default]
    Refuse,
    Automatically,
}

#[derive(Debug, Default)]
pub struct Update {
    pub id: String,
    pub properties: Option<Map<String, Value>>,
    pub clear: Vec<String>,
    pub replace: bool,
    pub type_id: Option<String>,
    pub retype: bool,
    pub version: i64,
    pub fingerprint: Option<Digest>,
    pub exact: bool,
    pub tier: Option<String>,
    pub occurred_at: Option<String>,
    pub source_id: Option<String>,
    pub settle: Settle,
    pub edges: Option<Inline>,
    pub read_only_reason: Option<Option<String>>,
}

#[derive(Debug)]
pub enum ViewChange {
    Create {
        settings: Map<String, Value>,
    },
    Update {
        id: String,
        settings: Map<String, Value>,
        clear: Vec<String>,
        version: i64,
        fingerprint: Option<Digest>,
    },
    Delete {
        id: String,
    },
}

#[derive(Debug)]
pub enum FolderChange {
    Create {
        settings: Map<String, Value>,
        patterns: folders::Patterns,
    },
    Update {
        id: String,
        settings: Map<String, Value>,
        patterns: folders::Patterns,
        version: i64,
        fingerprint: Option<Digest>,
    },
    Revoke {
        id: String,
    },
}

#[derive(Debug)]
pub enum Change {
    View(ViewChange),
    Folder(FolderChange),
    Put(Box<Put>),
    Copy {
        original: String,
        id: String,
        put: Box<Put>,
    },
    Update(Box<Update>),
    SetTags {
        id: String,
        tags: Vec<String>,
        read_tags: Option<Vec<String>>,
    },
    AddTags {
        id: String,
        tags: Vec<String>,
        base: Option<Base>,
    },
    RemoveTag {
        id: String,
        tag: String,
        base: Option<Base>,
    },
    SetExtension {
        id: String,
        namespace: String,
        data: Map<String, Value>,
        read_revision: Option<String>,
    },
    ClearExtension {
        id: String,
        namespace: String,
        read_revision: Option<String>,
    },
    Transition {
        id: String,
        state: String,
        from: Option<String>,
        base: Option<Base>,
    },
    Delete {
        id: String,
        base: Option<Base>,
    },
    Trash {
        ids: Vec<String>,
        digest: Option<String>,
    },
    TrashNamed {
        named: Vec<TrashEntry>,
    },
    Restore {
        id: String,
        base: Option<Base>,
    },
    Purge {
        id: String,
        base: Option<Base>,
    },
    Owner {
        act: OwnerAct,
        id: String,
        version: i64,
    },
    Settle {
        type_id: String,
        keys: Keys,
        settled_at: String,
    },
    Page(Box<Page>),
    Entry {
        entry: Box<Entry>,
        note: Note,
    },
    Retarget {
        id: String,
        settings: Map<String, Value>,
    },
}

#[derive(Debug)]
pub struct TrashEntry {
    pub id: String,
    pub base: Option<Base>,
    pub from: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnerAct {
    Trash,
    Restore,
    Purge,
}

impl Change {
    pub(crate) fn action(&self) -> &'static str {
        match self {
            Change::View(ViewChange::Create { .. }) => "view.create",
            Change::View(ViewChange::Update { .. }) => "view.update",
            Change::View(ViewChange::Delete { .. }) => "view.delete",
            Change::Folder(FolderChange::Create { .. }) => "folder.create",
            Change::Folder(FolderChange::Update { .. }) => "folder.update",
            Change::Folder(FolderChange::Revoke { .. }) => "folder.revoke",
            Change::Put(_) | Change::Copy { .. } => "item.create",
            Change::Update(_) => "item.update",
            Change::SetTags { .. } => "item.tags.replace",
            Change::AddTags { .. } => "item.tag",
            Change::RemoveTag { .. } => "item.untag",
            Change::SetExtension { .. } => "extension.set",
            Change::ClearExtension { .. } => "extension.delete",
            Change::Transition { .. } => "item.transition",
            Change::Delete { .. }
            | Change::Owner {
                act: OwnerAct::Trash,
                ..
            } => "item.delete",
            Change::Trash { .. } => "items.trash",
            Change::TrashNamed { .. } => "items.trash_named",
            Change::Restore { .. }
            | Change::Owner {
                act: OwnerAct::Restore,
                ..
            } => "item.restore",
            Change::Purge { .. }
            | Change::Owner {
                act: OwnerAct::Purge,
                ..
            } => "item.purge",
            Change::Settle { .. } => "items.tombstones",
            Change::Page(_) | Change::Entry { .. } => "items.bulk",
            Change::Retarget { .. } => "item.update",
        }
    }

    fn fans_out(&self) -> bool {
        match self {
            Change::Page(page) => page.fanout,
            Change::Entry { note, .. } => note.fanout,
            _ => true,
        }
    }
}

type Outcome = (Map<String, Value>, Option<Value>, Option<Item>);

enum Landing {
    Unchanged(Option<Value>),
    Edges(Item, Option<Value>),
    Written(Item, Option<Value>),
}

struct Prepared {
    resulting: String,
    settled: Settled,
    decided: Decided,
}

fn resolution_note(resolution: Option<Value>) -> String {
    match resolution {
        Some(resolution) => format!(",\"conflict_resolution\":{resolution}"),
        None => String::new(),
    }
}

#[derive(Debug)]
pub struct Done {
    pub status: u16,
    pub body: String,
}

fn done_ok() -> Done {
    Done {
        status: 200,
        body: "{\"ok\":true}".to_string(),
    }
}

pub async fn purge_owned(
    app: &App,
    caller: &Caller,
    id: String,
    version: i64,
) -> Result<(Done, Vec<String>)> {
    let cache = app.catalog_handle();
    app.write(caller, "item.purge", move |unit| {
        unit.fanning(true, |unit| {
            let job = Job {
                unit,
                catalog: catalog::current(&cache, unit.tx(), Reading::Pending)?,
                read_only: unit.read_only()?,
                claim: None,
                server_own: false,
            };
            job.owner(OwnerAct::Purge, id, version)
        })
    })
    .await
}

#[derive(Debug, PartialEq, Eq)]
pub enum Chosen {
    Purged(usize),
    Changed,
}

pub fn purge_chosen(
    unit: &Unit<'_, '_>,
    cache: &ArcSwap<Catalog>,
    ids: &[String],
    agree: impl FnOnce(&str) -> Result<bool>,
) -> Result<Chosen> {
    unit.fanning(true, |unit| {
        let job = Job {
            unit,
            catalog: catalog::current(cache, unit.tx(), Reading::Pending)?,
            read_only: unit.read_only()?,
            claim: None,
            server_own: false,
        };
        job.chosen(ids, agree)
    })
}

pub(crate) fn purge_of_types(
    unit: &Unit<'_, '_>,
    cache: &ArcSwap<Catalog>,
    types: &[String],
    limit: usize,
) -> Result<usize> {
    let unit = unit.under("item.purge");
    unit.fanning(true, |unit| {
        let job = Job {
            unit,
            catalog: catalog::current(cache, unit.tx(), Reading::Pending)?,
            read_only: unit.read_only()?,
            claim: None,
            server_own: false,
        };
        let walk = super::read::types_walk(unit.tx(), types, limit, &mut HashSet::new())?;
        let done = job.purged_walk(&walk)?;
        index::settle(unit.tx(), &job.catalog.rules)?;
        Ok(done.carried.len())
    })
}

/// With a `claim`, the answer is recorded under it in the same transaction.
pub async fn run(app: &App, caller: &Caller, claim: Option<Claim>, change: Change) -> Result<Done> {
    let cache = app.catalog_handle();
    let action = change.action();
    app.write(caller, action, move |unit| {
        let done = apply(unit, &cache, claim.as_ref(), change)?;
        if let Some(claim) = &claim {
            idempotency::complete(unit, claim, done.status, done.body.as_bytes())?;
        }
        Ok(done)
    })
    .await
}

pub fn apply(
    unit: &Unit<'_, '_>,
    cache: &ArcSwap<Catalog>,
    claim: Option<&Claim>,
    change: Change,
) -> Result<Done> {
    unit.fanning(change.fans_out(), |unit| {
        let job = Job {
            unit,
            catalog: catalog::current(cache, unit.tx(), Reading::Pending)?,
            read_only: unit.read_only()?,
            claim,
            server_own: false,
        };
        job.run(change)
    })
}

pub(crate) use enrichment::{
    Enriched, Offer, Offered, Standing, Written, apply_enrichment, offer, own_bytes, own_mime,
    standing,
};

/// No door that takes a caller's item may lead here.
pub(crate) fn apply_server_own(
    unit: &Unit<'_, '_>,
    cache: &ArcSwap<Catalog>,
    change: Change,
) -> Result<Done> {
    let job = Job {
        unit,
        catalog: catalog::current(cache, unit.tx(), Reading::Pending)?,
        read_only: unit.read_only()?,
        claim: None,
        server_own: true,
    };
    job.run(change)
}

#[derive(Clone, Debug)]
pub enum RowAct {
    Transition(String),
    Purge,
    Tags {
        add: Vec<String>,
        remove: Vec<String>,
    },
    Tier(String),
    Properties(Map<String, Value>),
    OccurredAt(String),
    Retype {
        to: String,
        properties: Option<Map<String, Value>>,
    },
}

#[derive(Debug, Default)]
pub struct RowDone {
    pub carried: Vec<String>,
    pub blobs: Vec<String>,
    pub bytes: i64,
}

/// A source filter hides the same items from a job as from a listing.
pub fn apply_row(
    unit: &Unit<'_, '_>,
    catalog: &Arc<Catalog>,
    read_only: &ReadOnly,
    selected: &Selected,
    act: &RowAct,
) -> Result<RowDone> {
    let id = selected.id.as_str();
    let job = Job {
        unit,
        catalog: catalog.clone(),
        read_only: read_only.clone(),
        claim: None,
        server_own: false,
    };
    let row = rows::by_id(unit.tx(), id)?.ok_or_else(not_found)?;
    if !unit
        .caller
        .levers()?
        .lists(&catalog.rules, &row.type_id, &row.source)
    {
        return Err(not_found());
    }
    let mut done = job.row_act(selected, act)?;
    if !matches!(act, RowAct::Purge) {
        for touched in std::iter::once(id).chain(done.carried.iter().map(String::as_str)) {
            done.bytes = done
                .bytes
                .saturating_add(rows::weight(unit.tx(), touched, false)?);
        }
    }
    index::settle(unit.tx(), &catalog.rules)?;
    Ok(done)
}

// `restoring` names an archived item and, where the instance kept its own definition of one of the archive's types, the types as the archive holds them.
pub(super) fn refuse_undeclared(
    caller: &Caller,
    catalog: &Catalog,
    type_id: &str,
    properties: &Map<String, Value>,
    restoring: Option<(&str, Option<&Rules>)>,
) -> Result<()> {
    let rules = &catalog.rules;
    if !caller.levers()?.strict_on(type_id) || !rules.known(type_id) {
        return Ok(());
    }
    let mut declared = rules.resolved(type_id).map_err(ruled)?;
    if let Some((_, Some(archived))) = restoring {
        declared.extend(archived.resolved(type_id).unwrap_or_default());
    }
    let own_order = rules.reads_own_order(type_id);
    let errors: Vec<Value> = properties
        .keys()
        .filter(|name| !declared.contains_key(*name) && !(own_order && *name == OWN_ORDER))
        .map(|name| json!({ "path": pointer(["properties", name]), "message": format!("Unrecognized key: \"{name}\"") }))
        .collect();
    if errors.is_empty() {
        return Ok(());
    }
    let refusal = match restoring {
        None => Refusal::new(
            Code::InvalidProperties,
            "Unknown property: strict mode rejects properties not declared in the type schema",
        ),
        Some((id, _)) => Refusal::new(
            Code::InvalidProperties,
            format!(
                "Item {id} sets a property no type declares, which strict mode refuses for {type_id}. \
                 To restore this archive, turn strict mode off for {type_id}, restore it, then turn \
                 strict mode on again."
            ),
        )
        .with_detail("item_id", id),
    };
    Err(refusal
        .with_detail("errors", errors)
        .with_detail("code", "unknown_property"))
}

fn file_bytes(properties: &Map<String, Value>) -> Option<Hash> {
    properties
        .get(file_fields::BLOB_REF)
        .and_then(Value::as_str)
        .and_then(|text| Hash::parse(text).ok())
}

pub(super) fn stamp_file_size(
    catalog: &Catalog,
    type_id: &str,
    properties: &mut Map<String, Value>,
    lent_size: impl FnOnce(&Hash) -> Result<Option<u64>>,
) -> Result<()> {
    if !catalog.rules.matches(FILE_TYPE, type_id) {
        return Ok(());
    }
    match file_bytes(properties)
        .map(|hash| lent_size(&hash))
        .transpose()?
        .flatten()
    {
        Some(size) => properties.insert(FILE_SIZE.to_string(), Value::from(size)),
        None => properties.shift_remove(FILE_SIZE),
    };
    Ok(())
}

pub fn ruled(error: RuleError) -> Refusal {
    use marfa_rules::error::Code as Rule;
    let code = match error.code {
        Rule::InvalidProperties => Code::InvalidProperties,
        Rule::InvalidId => Code::InvalidId,
        Rule::UnknownType => Code::UnknownType,
        _ => Code::ValidationError,
    };
    let errors: Vec<Value> = error
        .fields
        .iter()
        .map(|field| json!({ "path": field.path, "message": field.message }))
        .collect();
    let refusal = Refusal::new(code, error.message);
    if errors.is_empty() {
        refusal
    } else {
        refusal.with_detail("errors", errors)
    }
}

// The limit a restore holds an archived item or edge to: an export and a backup refuse whole where
// one is past it.
pub(crate) fn refuse_past_limit(
    record: &str,
    properties: &str,
    held: Option<&str>,
    limit: usize,
) -> Result<()> {
    if properties.len() <= limit {
        return Ok(());
    }
    if let Some(held) = held
        && properties.len() <= number::object(&parsed(held)?).len()
    {
        return Ok(());
    }
    Err(Refusal::new(
        Code::RequestTooLarge,
        format!(
            "The {record}'s properties would come to {} bytes, more than the {limit} it can hold, \
             which `max_bulk_request_bytes` sets.",
            properties.len()
        ),
    )
    .with_detail("field", "properties")
    .with_detail("limit_bytes", limit))
}

pub(crate) fn property_named(path: &str) -> String {
    pointer::dotted(path.strip_prefix("/properties").unwrap_or(path))
}

fn distinct(tags: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    tags.iter()
        .filter(|tag| seen.insert(tag.as_str()))
        .cloned()
        .collect()
}

fn id_reused(row: &Item, declared: &str) -> Refusal {
    Refusal::new(
        Code::IdReused,
        format!(
            "Item id {} already names an item of type \"{}\", not \"{declared}\"",
            row.id, row.type_id
        ),
    )
    .with_detail("existing_id", row.id.as_str())
    .with_detail("differs", json!(["type"]))
    .with_detail("declared_type", declared)
    .with_detail("actual_type", row.type_id.as_str())
}

fn require_declared(declared: &str, row: &Item) -> Result<()> {
    if declared == row.type_id {
        return Ok(());
    }
    Err(Refusal::new(
        Code::TypeMismatch,
        format!(
            "Request declares type \"{declared}\" but resolves an item of type \"{}\"; a write \
             does not re-type the row it resolves.",
            row.type_id
        ),
    )
    .with_detail("item_id", row.id.as_str())
    .with_detail("declared_type", declared)
    .with_detail("actual_type", row.type_id.as_str()))
}

pub(crate) fn unknown_type(type_id: &str) -> Refusal {
    Refusal::new(
        Code::UnknownType,
        format!("Unknown type: {type_id}. Register it via POST /types before writing items of it."),
    )
    .with_detail("type", type_id)
}

fn refuse_other_type(row: &Item, declared: &str, named_by_id: bool) -> Result<()> {
    if named_by_id && declared != row.type_id {
        return Err(id_reused(row, declared));
    }
    require_declared(declared, row)
}

fn refuse_uncreatable(put: &Put) -> Result<()> {
    match put.state.as_deref() {
        None | Some("active" | "archived" | "trashed") => Ok(()),
        Some(state) => Err(Refusal::validation(format!(
            "An item cannot be created in the state \"{state}\"."
        ))),
    }
}

fn item_exists(row: &Item, by_id: bool) -> Refusal {
    Refusal::new(
        Code::ItemExists,
        format!(
            "An item already holds this {}",
            if by_id { "id" } else { "source and source id" }
        ),
    )
    .with_detail("existing_id", row.id.as_str())
    .with_detail("matched_by", if by_id { "id" } else { "source_id" })
}

pub(super) fn stale_bare(row: &Item, named: i64) -> Result<Refusal> {
    Ok(Refusal::new(
        Code::VersionConflict,
        format!(
            "Version {named} is stale; current version is {0}. Re-read the item and send again \
             at version {0}.",
            row.version
        ),
    )
    .with_member("current", row.state_named()?))
}

pub(super) fn stale_base(row: &Item, named: Base) -> Result<Refusal> {
    if named.version != row.version {
        return stale_bare(row, named.version);
    }
    Ok(Refusal::new(
        Code::VersionConflict,
        format!(
            "The item holds other content at version {} than the fingerprint names. Re-read the \
             item and send again.",
            row.version
        ),
    )
    .with_member("current", row.state_named()?))
}

fn refuse_version_missing(put: &Put) -> Result<()> {
    if put.version.is_some_and(|version| version != 0) {
        return Err(Refusal::new(
            Code::ItemNotFound,
            "No item holds this id or natural key, so there is nothing at the version named. \
             Name version 0, or none, to create it.",
        ));
    }
    Ok(())
}

fn stale_read_tags(tx: &Transaction<'_>, row: Option<&Item>, read: &[String]) -> Result<()> {
    let held = match row {
        Some(row) => rows::tags(tx, row.seq)?,
        None => Vec::new(),
    };
    let read: std::collections::HashSet<&String> = read.iter().collect();
    if read == held.iter().collect() {
        return Ok(());
    }
    Err(match row {
        Some(row) => stale_tags(row)?,
        None => Refusal::new(
            Code::VersionConflict,
            "No item holds this id or natural key, so it holds none of the tags named as read. \
             Name no tags as read to create it.",
        ),
    })
}

fn id_mismatch(id: &str, row: &Item, source: &str, source_id: Option<&str>) -> Refusal {
    Refusal::validation("Request `id` does not match the item resolved by (source, source_id)")
        .with_detail("field", "id")
        .with_error(
            "/id",
            "Names another item than the one source and source_id resolve to.",
        )
        .with_detail("requested_id", id)
        .with_detail("existing_id", row.id.as_str())
        .with_detail("source", source)
        .with_detail("source_id", source_id)
}

fn source_forbidden(source: &str, import: bool) -> Refusal {
    let kinds = if import {
        "its credential's own source, one that credential claims, or an import source no key \
         or connector holds"
    } else {
        "its credential's own source or one that credential claims"
    };
    Refusal::new(
        Code::Forbidden,
        format!(
            "This credential may not write under the source \"{source}\". A write may name {kinds}."
        ),
    )
    .with_detail("source", source)
}

fn stale_tags(row: &Item) -> Result<Refusal> {
    Ok(Refusal::new(
        Code::VersionConflict,
        "The item's tags differ from the tags named as read. Re-read the item and send again with \
         the tags it holds."
            .to_string(),
    )
    .with_member("current", row.state_named()?))
}

fn stale_edges(row: &Item) -> Result<Refusal> {
    Ok(Refusal::new(
        Code::VersionConflict,
        "The item's edges differ from the edges named as read. Re-read the item's edges and send \
         again with the edges it holds."
            .to_string(),
    )
    .with_member("current", row.state_named()?))
}

fn stale_edges_of_new() -> Refusal {
    Refusal::new(
        Code::VersionConflict,
        "No item holds this id or natural key, so it holds none of the edges named as read. Name \
         no edges as read to create it.",
    )
}

fn stale_extension(namespace: &str, held: Option<&str>) -> Result<Refusal> {
    let current: Value = serde_json::from_str(&super::extension_text(namespace, held))
        .map_err(|_| Refusal::unread("a stored extension does not read"))?;
    Ok(Refusal::new(
        Code::VersionConflict,
        "The namespace changed since the revision named as read. Re-read it and send again with \
         the revision it answers."
            .to_string(),
    )
    .with_member("current", current))
}

/// A state change writes no version, so a job checks the state it matched as well.
fn left_state(matched: &str, now: &str) -> Refusal {
    Refusal::new(
        Code::InvalidTransition,
        format!(
            "The item moved from {matched} to {now} after the job selected it, so the job left it."
        ),
    )
}

fn no_ancestor(row: &Item, named: i64) -> Result<Refusal> {
    ancestor_refusal(
        row,
        named,
        format!(
            "No snapshot of version {named} is available to this write, so it cannot be merged."
        ),
    )
}

fn other_fingerprint(row: &Item) -> Result<Refusal> {
    ancestor_refusal(
        row,
        row.version,
        format!(
            "The fingerprint this write names is not the one version {} holds, so it cannot be merged.",
            row.version
        ),
    )
}

fn ancestor_refusal(row: &Item, named: i64, reason: String) -> Result<Refusal> {
    Ok(Refusal::new(
        Code::AncestorUnavailable,
        format!(
            "{reason} Re-read the item at version {} and re-apply the change.",
            row.version
        ),
    )
    .with_member("current", row.state_named()?)
    .with_member("requested_version", named))
}

fn collision(
    row: &Item,
    named: i64,
    ancestor: &Snapshot,
    conflicting: &[String],
    policy: &MergePolicy,
) -> Result<Refusal> {
    let listed = if conflicting.is_empty() {
        "none".to_string()
    } else {
        conflicting.join(", ")
    };
    Ok(Refusal::new(
        Code::VersionConflict,
        format!(
            "Version {named} is stale; current version is {}. Conflicting fields: {listed}.",
            row.version
        ),
    )
    .with_member("current", row.state_named()?)
    .with_member("ancestor", ancestor.state_named()?)
    .with_member("conflicting_fields", conflicting)
    .with_member("merge_policy", policy.to_json()))
}

#[derive(Default)]
struct Writing {
    properties: Option<Map<String, Value>>,
    clear: Vec<String>,
    replace: bool,
    destination: Option<String>,
    version: Option<i64>,
    fingerprint: Option<Digest>,
    exact: bool,
    tier: Option<String>,
    occurred_at: Option<String>,
    source_id: Option<String>,
    settle: Settle,
    tags: Option<Vec<String>>,
    edges: Option<Inline>,
    upsert: bool,
    read_only_reason: Option<Option<String>>,
}

impl Writing {
    fn base(&self) -> Option<Base> {
        self.version.map(|version| Base {
            version,
            fingerprint: self.fingerprint,
        })
    }

    fn writes_row(&self) -> bool {
        self.upsert
            || self.properties.is_some()
            || !self.clear.is_empty()
            || self.tier.is_some()
            || self.occurred_at.is_some()
            || self.source_id.is_some()
            || self.destination.is_some()
            || self.read_only_reason.is_some()
    }

    fn read_only_reason<'a>(&'a self, row: &'a Item) -> Option<&'a str> {
        match &self.read_only_reason {
            Some(named) => named.as_deref(),
            None => row.read_only_reason.as_deref(),
        }
    }

    fn judged(&self) -> bool {
        self.properties.is_some() || !self.clear.is_empty() || self.destination.is_some()
    }

    fn fields(&self) -> ItemFields {
        ItemFields {
            tier: self.tier.clone(),
            occurred_at: self.occurred_at.clone(),
            source_id: self.source_id.clone(),
        }
    }
}

struct Kept<'a> {
    type_id: &'a str,
    properties: Map<String, Value>,
    over: &'a Map<String, Value>,
    set: Map<String, Value>,
}

struct Settled {
    properties: Map<String, Value>,
    base: Option<BTreeSet<String>>,
    base_body: Option<String>,
    fields: ItemFields,
    resolution: Option<Value>,
    copy: Option<Item>,
}

pub(super) fn announce(unit: &Unit<'_, '_>, event_type: &'static str, item: &Item) -> Result<()> {
    announce_held(
        unit,
        event_type,
        item,
        &metadata_text(unit.tx(), (item.seq, &item.id), |_| true)?,
    )
}

fn announce_held(
    unit: &Unit<'_, '_>,
    event_type: &'static str,
    item: &Item,
    metadata: &str,
) -> Result<()> {
    unit.announce(&Event {
        event_type,
        item_id: &item.id,
        type_id: &item.type_id,
        source: &item.source,
        payload: format!("{{\"item\":{},\"metadata\":{metadata}}}", item.logged()?),
    })
}

pub(super) fn purge(unit: &Unit<'_, '_>, item: &Item) -> Result<()> {
    let metadata = metadata_text(unit.tx(), (item.seq, &item.id), |_| true)?;
    crate::app::connectors::keep_purged_links(unit, &item.id)?;
    rows::purge(unit.tx(), item, &unit.at)?;
    announce_held(unit, "item.purged", item, &metadata)
}

pub(super) fn moved_to_bin(unit: &Unit<'_, '_>, moving: &[Moving]) -> Result<Vec<Item>> {
    let (at, writer) = (unit.at.as_str(), unit.caller.writer());
    moving
        .iter()
        .map(|moving| {
            rows::move_state(
                unit.tx(),
                &moving.item,
                &Moved {
                    state: moving.state,
                    trashed_at: Some(at),
                    trashed_by: writer.as_ref(),
                    moved_by: writer.as_ref(),
                    by_source: unit.caller.writes_as_source(&moving.item.source),
                    at,
                    mark: moving.mark.as_ref(),
                },
            )
        })
        .collect()
}

pub(crate) fn settle_late_part(
    unit: &Unit<'_, '_>,
    catalog: &Catalog,
    from_id: &str,
    to_id: &str,
) -> Result<()> {
    let tx = unit.tx();
    let (Some(source), Some(host)) = (rows::by_id(tx, from_id)?, rows::by_id(tx, to_id)?) else {
        return Ok(());
    };
    let gate = Gate {
        tx,
        caller: &unit.caller,
        catalog,
        claim: None,
        server_own: false,
    };
    for item in moved_to_bin(unit, &plan::late_part(&gate, &source, &host)?)? {
        unit.audit("item", &item.id, None)?;
        announce(unit, "item.trashed", &item)?;
    }
    index::settle(tx, &catalog.rules)
}

struct Job<'a, 't, 'c> {
    unit: &'a Unit<'t, 'c>,
    catalog: Arc<Catalog>,
    read_only: ReadOnly,
    claim: Option<&'a Claim>,
    server_own: bool,
}

impl<'t, 'c> Job<'_, 't, 'c> {
    fn run(self, change: Change) -> Result<Done> {
        let done = match change {
            Change::View(change) => self.view(change),
            Change::Folder(change) => self.folder(change),
            Change::Put(put) => self.put(*put),
            Change::Copy { original, id, put } => self.asked_copy(&original, id, *put),
            Change::Update(update) => self.update(*update),
            Change::SetTags {
                id,
                tags,
                read_tags,
            } => self.set_tags(&id, tags, read_tags),
            Change::AddTags { id, tags, base } => self.add_tags(&id, tags, base),
            Change::RemoveTag { id, tag, base } => self.remove_tag(&id, &tag, base),
            Change::SetExtension {
                id,
                namespace,
                data,
                read_revision,
            } => self.set_extension(&id, &namespace, &data, read_revision.as_deref()),
            Change::ClearExtension {
                id,
                namespace,
                read_revision,
            } => self.clear_extension(&id, &namespace, read_revision.as_deref()),
            Change::Transition {
                id,
                state,
                from,
                base,
            } => self.transition(&id, &state, from.as_deref(), base),
            Change::Delete { id, base } => self.delete(id, base),
            Change::Trash { ids, digest } => self.trash(ids, digest.as_deref()),
            Change::TrashNamed { named } => self.trash_named(named),
            Change::Restore { id, base } => self.restore(&id, base),
            Change::Purge { id, base } => self.purge(id, base),
            Change::Owner { act, id, version } => {
                self.owner(act, id, version).map(|(done, _)| done)
            }
            Change::Settle {
                type_id,
                keys,
                settled_at,
            } => self.settle(&type_id, &keys, &settled_at),
            Change::Page(page) => self.page(*page),
            Change::Entry { entry, note } => self.lone_entry(*entry, &note),
            Change::Retarget { id, settings } => self.retarget(&id, settings),
        }?;
        index::settle(self.unit.tx(), &self.catalog.rules)?;
        Ok(done)
    }

    /// The server's own write answers to the door that decided it, not to what the person asking may touch.
    fn caller(&self) -> &Caller {
        if self.server_own {
            &Caller::Server
        } else {
            &self.unit.caller
        }
    }

    fn gate(&self) -> Gate<'_, 'c> {
        Gate {
            tx: self.unit.tx(),
            caller: self.caller(),
            catalog: &self.catalog,
            claim: self.claim,
            server_own: self.server_own,
        }
    }

    fn edge_writing(&self) -> EdgeWriting<'_, 't, 'c> {
        EdgeWriting::of(self.unit, &self.catalog, self.claim)
    }

    fn with_inline(&self, item: Item, inline: Option<&Inline>) -> Result<Item> {
        let Some(inline) = inline else {
            return Ok(item);
        };
        edges::inline_replace(&self.edge_writing(), &item, inline)?;
        rows::by_id(self.unit.tx(), &item.id)?.ok_or_else(not_found)
    }

    fn writer(&self) -> Option<Writer> {
        self.unit.caller.writer()
    }

    fn source_of(&self, type_id: &str, named: Option<&str>) -> Result<String> {
        let Some(name) = named else {
            return Ok(self.caller().own_source().to_string());
        };
        let caller = self.caller();
        let import = !caller.holds_source(name) && sources::names_import(name);
        if import {
            sources::check_import(name, type_id)?;
        }
        self.gate().note(Need::Source {
            name: name.to_string(),
            disclosed: true,
            import,
        });
        if caller.may_name_source(self.unit.tx(), name, &self.unit.at)? {
            return Ok(name.to_string());
        }
        Err(source_forbidden(name, true))
    }

    fn may_own(&self, source: &str, disclosed: bool) -> Result<()> {
        self.gate().note(Need::Source {
            name: source.to_string(),
            disclosed,
            import: false,
        });
        if self.caller().holds_source(source) {
            Ok(())
        } else {
            Err(source_forbidden(source, false))
        }
    }

    fn refuse_unlisted_source(&self, type_id: &str, source: &str) -> Result<()> {
        let holding = self.caller().levers()?;
        if holding.admits(type_id, source) {
            return Ok(());
        }
        let allowed = holding.allowed_sources(type_id).unwrap_or_default();
        Err(Refusal::new(
            Code::Forbidden,
            format!("Source \"{source}\" is not in the allow-list for type {type_id}"),
        )
        .with_detail("type", type_id)
        .with_detail("source", source)
        .with_detail("allowed", allowed))
    }

    fn policy_of(&self, type_id: &str) -> MergePolicy {
        let mut chain = Vec::new();
        let mut at = Some(type_id);
        while let Some(id) = at {
            if chain.contains(&id) {
                break;
            }
            chain.push(id);
            at = self.catalog.types.parent_of(id);
        }
        chain
            .into_iter()
            .rev()
            .filter_map(|id| self.catalog.types.get(id)?.get("merge_policy"))
            .fold(MergePolicy::default(), MergePolicy::laid_over_by)
    }

    fn answer(&self, status: u16, item: &Item, also: &str) -> Result<Done> {
        self.answer_with(
            status,
            item.answered(&self.read_only, self.caller(), &self.unit.links)?,
            item,
            also,
        )
    }

    fn answer_edges(&self, status: u16, item: &Item, also: &str) -> Result<Done> {
        let shown = item.hydrated(
            self.unit.tx(),
            &self.read_only,
            self.caller(),
            &self.catalog,
            &self.unit.cursors,
            &self.unit.links,
        )?;
        self.answer_with(status, shown, item, also)
    }

    fn answer_with(&self, status: u16, shown: String, item: &Item, also: &str) -> Result<Done> {
        Ok(Done {
            status,
            body: format!(
                "{{\"item\":{shown},\"metadata\":{}{also}}}",
                metadata_for(self.unit.tx(), item, self.caller())?
            ),
        })
    }

    fn acknowledge(&self, row: &Item) -> Result<Done> {
        self.answer(200, row, ",\"acknowledged\":true")
    }

    fn announce(&self, event_type: &'static str, item: &Item) -> Result<()> {
        announce(self.unit, event_type, item)
    }

    fn announce_metadata(&self, item: &Item) -> Result<()> {
        announce(self.unit, "metadata.changed", item)
    }

    /// Item doors fence `system.*` off from every key, so view doors ask write on `system.view`.
    fn view(&self, change: ViewChange) -> Result<Done> {
        self.caller().require_view_write()?;
        match change {
            ViewChange::Create { settings } => {
                views::check(&settings, &self.catalog)?;
                let source = self.caller().own_source().to_string();
                let item = self.created(
                    Put {
                        type_id: VIEW_TYPE.to_string(),
                        properties: Some(settings),
                        ..Put::default()
                    },
                    &source,
                )?;
                self.unit.audit("item", &item.id, None)?;
                self.answer(201, &item, "")
            }
            ViewChange::Update {
                id,
                settings,
                clear,
                version,
                fingerprint,
            } => {
                let row = self.view_row(&id)?;
                views::check(&settings, &self.catalog)?;
                if row.state == "revoked" {
                    return Err(Refusal::new(
                        Code::InvalidTransition,
                        format!("View {id} is revoked, and a revoked view does not change"),
                    ));
                }
                let (item, resolution) = self.landed(
                    &row,
                    &Writing {
                        properties: Some(settings),
                        clear,
                        version: Some(version),
                        fingerprint,
                        ..Writing::default()
                    },
                )?;
                self.unit.audit("item", &item.id, None)?;
                let also = match resolution {
                    Some(resolution) => format!(",\"conflict_resolution\":{resolution}"),
                    None => String::new(),
                };
                self.answer(200, &item, &also)
            }
            ViewChange::Delete { id } => {
                let row = self.view_row(&id)?;
                for purging in plan::walked_purge(&self.gate(), row)? {
                    let item = &purging.item;
                    for (edge, source) in &purging.edges {
                        edges::purge_edge(self.unit, edge, source, &item.id)?;
                    }
                    purge(self.unit, item)?;
                    self.unit.audit("item", &item.id, None)?;
                }
                Ok(done_ok())
            }
        }
    }

    /// Item doors fence `system.*` off from every key, so folder doors ask write on `system.folder`.
    fn folder(&self, change: FolderChange) -> Result<Done> {
        self.caller().require_folder_write()?;
        match change {
            FolderChange::Create { settings, patterns } => {
                folders::check(&settings, &self.catalog, &patterns)?;
                folders::judge(&settings, &self.catalog)?;
                let source = self.caller().own_source().to_string();
                let item = self.created(
                    Put {
                        type_id: FOLDER_TYPE.to_string(),
                        properties: Some(settings),
                        ..Put::default()
                    },
                    &source,
                )?;
                self.unit.audit("item", &item.id, None)?;
                self.answer(201, &item, "")
            }
            FolderChange::Update {
                id,
                settings,
                patterns,
                version,
                fingerprint,
            } => {
                let row = self.folder_row(&id)?;
                folders::check(&settings, &self.catalog, &patterns)?;
                self.refuse_revoked(&row)?;
                let (item, resolution) = self.landed(
                    &row,
                    &Writing {
                        properties: Some(settings),
                        version: Some(version),
                        fingerprint,
                        ..Writing::default()
                    },
                )?;
                self.unit.audit("item", &item.id, None)?;
                let also = match resolution {
                    Some(resolution) => format!(",\"conflict_resolution\":{resolution}"),
                    None => String::new(),
                };
                self.answer(200, &item, &also)
            }
            FolderChange::Revoke { id } => {
                let row = self.folder_row(&id)?;
                self.refuse_revoked(&row)?;
                let tx = self.unit.tx();
                let at = self.unit.at.as_str();
                let mut properties = parsed(&row.properties)?;
                properties.insert("revoked_at".to_string(), Value::from(at));
                let stamped = self.land(
                    &row,
                    &row.type_id,
                    &Settled {
                        properties,
                        base: None,
                        base_body: None,
                        fields: ItemFields::default(),
                        resolution: None,
                        copy: None,
                    },
                    row.read_only_reason.as_deref(),
                    true,
                )?;
                let writer = self.writer();
                let item = rows::move_state(
                    tx,
                    &stamped,
                    &Moved {
                        state: "revoked",
                        trashed_at: Some(at),
                        trashed_by: writer.as_ref(),
                        moved_by: writer.as_ref(),
                        by_source: self.unit.caller.writes_as_source(&stamped.source),
                        mark: None,
                        at,
                    },
                )?;
                self.unit.audit("item", &item.id, None)?;
                self.announce("item.state_changed", &item)?;
                self.answer(200, &item, "")
            }
        }
    }

    fn folder_row(&self, id: &str) -> Result<Item> {
        rows::by_id(self.unit.tx(), id)?
            .filter(|row| row.type_id == FOLDER_TYPE)
            .ok_or_else(|| Refusal::new(Code::ItemNotFound, format!("Folder {id} not found")))
    }

    fn refuse_revoked(&self, row: &Item) -> Result<()> {
        if row.state != "revoked" {
            return Ok(());
        }
        Err(Refusal::new(
            Code::InvalidTransition,
            format!(
                "Folder {} is revoked, and a revoked folder does not change",
                row.id
            ),
        ))
    }

    fn view_row(&self, id: &str) -> Result<Item> {
        rows::by_id(self.unit.tx(), id)?
            .filter(|row| row.type_id == VIEW_TYPE)
            .ok_or_else(|| Refusal::new(Code::ItemNotFound, format!("View {id} not found")))
    }

    fn put(&self, put: Put) -> Result<Done> {
        let tx = self.unit.tx();
        refuse_uncreatable(&put)?;
        let source = self.put_gates(&put)?;
        if put.create_only {
            self.refuse_unlisted_source(&put.type_id, &source)?;
        }
        if let Some(tags) = &put.tags {
            validation::tag_count(0, tags.len()).map_err(ruled)?;
        }
        if let Some(source_id) = put.source_id.as_deref()
            && let Some(row) = rows::by_natural_key(tx, &source, source_id)?
        {
            return self.on_natural_key(row, put, &source);
        }
        if let Some(id) = put.id.as_deref()
            && let Some(row) = rows::by_id(tx, id)?
        {
            if !self.caller().may_read_item(&row.type_id, &row.source) {
                return Err(Refusal::new(
                    Code::IdReused,
                    format!("Item with id={id} already exists"),
                )
                .with_detail("existing_id", id));
            }
            if put.create_only {
                return Err(item_exists(&row, true));
            }
            if row.type_id != put.type_id {
                return Err(id_reused(&row, &put.type_id));
            }
            return self.acknowledge(&row);
        }
        self.caller().require_item_creation(&put.type_id, &source)?;
        self.refuse_unlisted_source(&put.type_id, &source)?;
        refuse_version_missing(&put)?;
        self.create(put, &source)
    }

    fn put_gates(&self, put: &Put) -> Result<String> {
        let named = put.source.as_deref().unwrap_or(self.caller().own_source());
        self.gate().type_gate_under(&put.type_id, Some(named))?;
        self.source_of(&put.type_id, put.source.as_deref())
    }

    fn on_natural_key(&self, row: Item, put: Put, source: &str) -> Result<Done> {
        if !self.caller().may_read_item(&row.type_id, &row.source) {
            return Err(Refusal::new(
                Code::TypeNotPermitted,
                "The natural key resolves an item of a type this credential may not reach",
            ));
        }
        if put.create_only {
            return Err(item_exists(&row, false));
        }
        self.gate().row_gate(&row)?;
        if row.state == "trashed" {
            require_declared(&put.type_id, &row)?;
            if !row.binned_without_mover() || put.id.as_deref() == Some(row.id.as_str()) {
                return self.acknowledge(&row);
            }
            let put = self.over_expired(&row, put, source)?;
            return self.create(put, source);
        }
        if let Some(id) = put.id.as_deref()
            && id != row.id
        {
            return Err(id_mismatch(id, &row, source, put.source_id.as_deref()));
        }
        require_declared(&put.type_id, &row)?;
        self.change_row(
            row,
            Writing {
                properties: put.properties,
                version: put.version,
                fingerprint: put.fingerprint,
                tier: put.tier,
                occurred_at: put.occurred_at,
                source_id: put.source_id,
                tags: put.tags,
                edges: put.edges,
                upsert: true,
                read_only_reason: put.read_only_reason,
                ..Writing::default()
            },
        )
    }

    fn over_expired(&self, row: &Item, mut put: Put, source: &str) -> Result<Put> {
        if let Some(id) = put.id.as_deref()
            && rows::by_id(self.unit.tx(), id)?.is_some()
        {
            return Err(id_mismatch(id, row, source, put.source_id.as_deref()));
        }
        refuse_uncreatable(&put)?;
        self.caller().require_item_creation(&put.type_id, source)?;
        self.refuse_unlisted_source(&put.type_id, source)?;
        self.release_key(row)?;
        // What the writer read was the binned item, which the new one is not.
        if let Some(edges) = &mut put.edges {
            edges.read.clear();
        }
        Ok(put)
    }

    fn insert(&self, row: &NewRow<'_>) -> Result<Item> {
        refuse_past_limit("item", row.properties, None, self.unit.bulk_cap)?;
        rows::insert(self.unit.tx(), row)
    }

    fn advance(&self, row: &Item, next: &Landed<'_>) -> Result<Item> {
        let held = Some(row.properties.as_str());
        refuse_past_limit("item", next.properties, held, self.unit.bulk_cap)?;
        rows::advance(self.unit.tx(), row, &Uuid::now_v7().to_string(), next)
    }

    fn release_key(&self, row: &Item) -> Result<()> {
        let mut properties = parsed(&row.properties)?;
        if let Some(field) = self.catalog.link_field(&row.type_id) {
            properties.shift_remove(field);
        }
        let key = title_key(&self.catalog.rules, &row.type_id, &properties);
        let item = self.advance(
            row,
            &Landed {
                type_id: &row.type_id,
                tier: &row.tier,
                source_id: None,
                link: None,
                properties: &number::object(&properties),
                title_key: key.as_deref(),
                schema_version: row.schema_version,
                occurred_at: &row.occurred_at,
                at: &self.unit.at,
                writer: self.writer().as_ref(),
                by_source: self.unit.caller.writes_as_source(&row.source),
                read_only_reason: row.read_only_reason.as_deref(),
                moves_activity: false,
            },
        )?;
        self.unit.audit_also(
            "item.update",
            "item",
            &item.id,
            Some(json!({ "type": item.type_id })),
        )?;
        self.announce("item.updated", &item)
    }

    fn create(&self, put: Put, source: &str) -> Result<Done> {
        let item = self.created(put, source)?;
        self.unit
            .audit("item", &item.id, Some(json!({ "type": item.type_id })))?;
        self.answer_edges(201, &item, "")
    }

    fn created(&self, put: Put, source: &str) -> Result<Item> {
        let tx = self.unit.tx();
        let rules = &self.catalog.rules;
        if put.read_only_reason.is_some() {
            self.may_own(source, false)?;
        }
        let id = put.id.unwrap_or_else(|| Uuid::now_v7().to_string());
        if let Some(inline) = &put.edges {
            let item = edges::Endpoint {
                id: &id,
                type_id: &put.type_id,
                source,
                state: put.state.as_deref().unwrap_or("active"),
            };
            edges::inline_gates(&self.edge_writing(), item, inline)?;
        }
        if let Some(properties) = &put.properties {
            refuse_undeclared(self.caller(), &self.catalog, &put.type_id, properties, None)?;
        }
        if !rules.known(&put.type_id) {
            return Err(unknown_type(&put.type_id));
        }
        // Each step copies all that was sent, so the copy before it goes before the next is made.
        let sent = put.properties.unwrap_or_default();
        let created = rules.created_properties(&put.type_id, &sent);
        drop(sent);
        rules
            .validate_properties(&put.type_id, &created, true)
            .map_err(ruled)?;
        let mut coerced = rules.coerced_properties(&put.type_id, &created);
        drop(created);
        let decided = self.referenced(None, &put.type_id, &mut coerced, Naming::default())?;
        let properties = rules.in_answer_order(&put.type_id, &coerced);
        drop(coerced);
        let state = put.state.as_deref().unwrap_or("active");
        let at = self.unit.at.as_str();
        let tier = put
            .tier
            .as_deref()
            .or(self.caller().tier_for(&put.type_id))
            .unwrap_or("library");
        let writer = self.writer();
        let key = title_key(rules, &put.type_id, &properties);
        let link = self.held_link(&put.type_id, &properties, None)?;
        let text = number::object(&properties);
        drop(properties);
        if let Some(inline) = &put.edges
            && edges::read_stale(&self.edge_writing(), &id, inline)?
        {
            return Err(stale_edges_of_new());
        }
        let item = self.insert(&NewRow {
            id: &id,
            type_id: &put.type_id,
            state,
            tier,
            source,
            source_id: put.source_id.as_deref(),
            properties: &text,
            title_key: key.as_deref(),
            schema_version: self.catalog.version_of(&put.type_id),
            occurred_at: put.occurred_at.as_deref().unwrap_or(at),
            at,
            trashed_at: (state == "trashed").then_some(at),
            trashed_by: writer.as_ref().filter(|_| state == "trashed"),
            link: link.as_deref(),
            capture_latitude: put.capture_latitude,
            capture_longitude: put.capture_longitude,
            writer: writer.as_ref(),
            by_source: self.unit.caller.writes_as_source(source),
            read_only_reason: put.read_only_reason.as_ref().and_then(Option::as_deref),
        })?;
        decided.apply(tx, Referencing::Item(item.seq))?;
        if let Some(tags) = &put.tags {
            rows::set_tags(tx, item.seq, &distinct(tags))?;
        }
        self.announce("item.created", &item)?;
        self.with_inline(item, put.edges.as_ref())
    }

    // Judged as giving the original the copy's type under its source: no `row_gate`, no bin check.
    fn asked_copy(&self, original_id: &str, id: String, put: Put) -> Result<Done> {
        let tx = self.unit.tx();
        let original = self.gate().readable_row(original_id)?;
        self.gate().note(Need::Item {
            id: original.id.clone(),
            type_id: original.type_id.clone(),
            write: false,
            source: Some(original.source.clone()),
        });
        self.copy_gates(&put.type_id, &original.source)?;
        let caller = self.caller();
        if let Some(held) = rows::by_id(tx, &id)? {
            if !caller.may_read_item(&held.type_id, &held.source) {
                return Err(Refusal::new(
                    Code::IdReused,
                    format!("Item with id={id} already exists"),
                )
                .with_detail("existing_id", id));
            }
            if rows::asked_copy_of(tx, &held)?.as_deref() == Some(original.id.as_str()) {
                return self.acknowledge(&held);
            }
            return Err(Refusal::new(
                Code::IdReused,
                format!("Item id {id} already names an item that is not a copy asked for of {original_id}"),
            )
            .with_detail("existing_id", id));
        }
        let held = rows::tags(tx, original.seq)?;
        let mut tags = held.clone();
        tags.extend(put.tags.iter().flatten().cloned());
        tags.push(COPY_TAG.to_string());
        let tags = distinct(&tags);
        let mut inherited = held;
        inherited.push(COPY_TAG.to_string());
        validation::tag_count(distinct(&inherited).len(), tags.len()).map_err(ruled)?;
        let copy = self.copy_created(&original, put, &id)?;
        rows::record_asked_copy(tx, &copy, &original.id)?;
        rows::set_tags(tx, copy.seq, &tags)?;
        self.announce("item.created", &copy)?;
        let links = super::copy_links(self.unit, &self.catalog, &copy, &original, None)?;
        edges::copy_edges(&self.edge_writing(), &original, &copy, &links.dropped)?;
        edges::copy_references(&self.edge_writing(), &copy, &links.named)?;
        self.unit.audit(
            "item",
            &copy.id,
            Some(json!({ "type": copy.type_id, "conflicted_copy_of": original.id })),
        )?;
        let copy = rows::by_id(tx, &copy.id)?.ok_or_else(not_found)?;
        self.answer_edges(201, &copy, "")
    }

    fn copy_gates(&self, type_id: &str, source: &str) -> Result<()> {
        self.gate().type_gate_under(type_id, Some(source))?;
        self.refuse_unlisted_source(type_id, source)?;
        let caller = self.caller();
        if caller.is_plugin_connector() && source != caller.own_source() {
            caller.require_type(type_id, Level::Write)?;
        }
        Ok(())
    }

    fn copy_created(&self, original: &Item, put: Put, id: &str) -> Result<Item> {
        let rules = &self.catalog.rules;
        if put.read_only_reason.is_some() {
            self.may_own(&original.source, false)?;
        }
        let mut sent = put.properties.unwrap_or_default();
        refuse_undeclared(self.caller(), &self.catalog, &put.type_id, &sent, None)?;
        if !rules.known(&put.type_id) {
            return Err(unknown_type(&put.type_id));
        }
        if let Some(field) = self.catalog.link_field(&put.type_id)
            && original.link.is_some()
            && link_in(field, &sent) == original.link.as_deref()
        {
            sent.shift_remove(field);
        }
        let properties = rules.created_properties(&put.type_id, &sent);
        rules
            .validate_properties(&put.type_id, &properties, true)
            .map_err(ruled)?;
        let mut properties = rules.coerced_properties(&put.type_id, &properties);
        let decided = self.referenced(None, &put.type_id, &mut properties, Naming::default())?;
        let properties = rules.in_answer_order(&put.type_id, &properties);
        let link = self.held_link(&put.type_id, &properties, None)?;
        let at = self.unit.at.as_str();
        let tier = put
            .tier
            .as_deref()
            .or(self.caller().tier_for(&put.type_id))
            .unwrap_or("library");
        let writer = self.writer();
        let key = title_key(rules, &put.type_id, &properties);
        let copy = self.insert(&NewRow {
            id,
            type_id: &put.type_id,
            state: "active",
            tier,
            source: &original.source,
            source_id: None,
            properties: &number::object(&properties),
            title_key: key.as_deref(),
            schema_version: self.catalog.version_of(&put.type_id),
            occurred_at: put.occurred_at.as_deref().unwrap_or(at),
            at,
            trashed_at: None,
            trashed_by: None,
            link: link.as_deref(),
            capture_latitude: put.capture_latitude,
            capture_longitude: put.capture_longitude,
            writer: writer.as_ref(),
            by_source: false,
            read_only_reason: put.read_only_reason.as_ref().and_then(Option::as_deref),
        })?;
        decided.apply(self.unit.tx(), Referencing::Item(copy.seq))?;
        Ok(copy)
    }

    fn update(&self, update: Update) -> Result<Done> {
        let to = update.type_id.as_deref().filter(|_| update.retype);
        let row = self.gate().writable_row_moving(&update.id, to)?;
        let moving = to.is_some_and(|declared| declared != row.type_id);
        if moving {
            if let Some(destination) = update.type_id.as_deref() {
                self.gate().moving_to(&row, destination)?;
            }
        } else if let Some(declared) = update.type_id.as_deref() {
            require_declared(declared, &row)?;
        }
        self.change_row(
            row,
            Writing {
                properties: update.properties,
                clear: update.clear,
                replace: update.replace,
                destination: update.type_id.filter(|_| moving),
                version: Some(update.version),
                fingerprint: update.fingerprint,
                exact: update.exact,
                tier: update.tier,
                occurred_at: update.occurred_at,
                source_id: update.source_id,
                settle: update.settle,
                edges: update.edges,
                read_only_reason: update.read_only_reason,
                ..Writing::default()
            },
        )
    }

    fn change_row(&self, row: Item, writing: Writing) -> Result<Done> {
        match self.landing(&row, &writing)? {
            Landing::Unchanged(resolution) => {
                let also = format!(",\"acknowledged\":true{}", resolution_note(resolution));
                self.answer_edges(200, &row, &also)
            }
            Landing::Edges(item, resolution) => {
                self.answer_edges(200, &item, &resolution_note(resolution))
            }
            Landing::Written(item, resolution) => {
                let details = if writing.upsert {
                    json!({
                        "type": item.type_id,
                        "idempotent": true,
                        "source": item.source,
                        "source_id": item.source_id,
                    })
                } else {
                    json!({ "type": item.type_id })
                };
                self.unit
                    .audit_also("item.update", "item", &item.id, Some(details))?;
                self.answer_edges(200, &item, &resolution_note(resolution))
            }
        }
    }

    fn landing(&self, row: &Item, writing: &Writing) -> Result<Landing> {
        self.judge_change(row, writing)?;
        if !writing.writes_row() {
            if let Some(named) = writing.base()
                && !named.holds(row.version, row.fingerprint.as_ref())
            {
                return Err(stale_base(row, named)?);
            }
            return self.edges_landing(row, writing, None);
        }
        let prepared = self.prepared(row, writing)?;
        let stands = self.stands_as_stored(row, writing, &prepared)?;
        if stands && writing.read_only_reason(row) == row.read_only_reason.as_deref() {
            return self.edges_landing(row, writing, prepared.settled.resolution);
        }
        let (item, resolution) = self.land_prepared(row, writing, prepared, !stands)?;
        Ok(Landing::Written(item, resolution))
    }

    /// The item stands as stored, so a write that names the edges it holds stores nothing.
    fn edges_landing(
        &self,
        row: &Item,
        writing: &Writing,
        resolution: Option<Value>,
    ) -> Result<Landing> {
        let Some(inline) = &writing.edges else {
            return Ok(Landing::Unchanged(resolution));
        };
        let (outbound, inbound) = edges::inline_differs(&self.edge_writing(), &row.id, inline)?;
        if !outbound && !inbound {
            return Ok(Landing::Unchanged(resolution));
        }
        // An edge to the item is its from item's, so adding one leaves the item as it was.
        if outbound {
            self.announce("item.updated", row)?;
        }
        let item = self.with_inline(row.clone(), Some(inline))?;
        Ok(Landing::Edges(item, resolution))
    }

    fn judge_edges(&self, row: &Item, writing: &Writing) -> Result<()> {
        let Some(inline) = &writing.edges else {
            return Ok(());
        };
        let item = edges::Endpoint {
            type_id: writing.destination.as_deref().unwrap_or(&row.type_id),
            ..row.into()
        };
        edges::inline_gates(&self.edge_writing(), item, inline)
    }

    fn judge_change(&self, row: &Item, writing: &Writing) -> Result<()> {
        // A hidden from item answers as a missing one whatever else the write breaks.
        let edges_first = writing
            .edges
            .as_ref()
            .is_some_and(|edges| edges.reverse_names);
        if edges_first {
            self.judge_edges(row, writing)?;
        }
        let resulting = writing.destination.as_deref().unwrap_or(&row.type_id);
        self.refuse_unlisted_source(resulting, &row.source)?;
        let tx = self.unit.tx();
        let rules = &self.catalog.rules;
        if let Some(destination) = writing.destination.as_deref()
            && !rules.known(destination)
        {
            return Err(Refusal::new(
                Code::UnknownType,
                format!(
                    "Unknown type: {destination}. Register it via POST /types before moving \
                     items into it."
                ),
            )
            .with_detail("type", destination));
        }
        if (writing.writes_row() || writing.exact) && !rules.known(&row.type_id) {
            return Err(unknown_type(&row.type_id));
        }
        if let Some(source_id) = writing.source_id.as_deref()
            && Some(source_id) != row.source_id.as_deref()
        {
            self.may_own(&row.source, false)?;
            if rows::by_natural_key(tx, &row.source, source_id)?
                .is_some_and(|holder| holder.id != row.id)
            {
                return Err(Refusal::new(
                    Code::SourceIdConflict,
                    format!(
                        "source_id \"{source_id}\" is already in use under source \"{}\"",
                        row.source
                    ),
                )
                .with_detail("source", row.source.as_str())
                .with_detail("source_id", source_id));
            }
        }
        if writing.read_only_reason.is_some() {
            self.may_own(&row.source, false)?;
        }
        if let Some(properties) = &writing.properties {
            refuse_undeclared(self.caller(), &self.catalog, resulting, properties, None)?;
        }
        if !edges_first {
            self.judge_edges(row, writing)?;
        }
        if writing.exact {
            if conflict::precondition(row.version, writing.version, true) == Precondition::Refused {
                return Err(stale_bare(row, writing.version.unwrap_or(0))?);
            }
            if let Some(named) = writing.base()
                && !named.proves(row.fingerprint.as_ref())
            {
                return Err(stale_base(row, named)?);
            }
        }
        if let Some(inline) = &writing.edges
            && edges::read_stale(&self.edge_writing(), &row.id, inline)?
        {
            return Err(stale_edges(row)?);
        }
        Ok(())
    }

    fn landed(&self, row: &Item, writing: &Writing) -> Result<(Item, Option<Value>)> {
        let prepared = self.prepared(row, writing)?;
        self.land_prepared(row, writing, prepared, true)
    }

    fn prepared(&self, row: &Item, writing: &Writing) -> Result<Prepared> {
        let resulting = writing
            .destination
            .clone()
            .unwrap_or_else(|| row.type_id.clone());
        let mut settled = self.settled(row, &resulting, writing)?;
        if resulting == FOLDER_TYPE && writing.judged() {
            let held = parsed(&row.properties)?;
            let judged = views::without_kept_filter(settled.properties.clone(), &held);
            folders::judge(&judged, &self.catalog)?;
        }
        if resulting != row.type_id {
            let replaced = writing
                .edges
                .as_ref()
                .map(|edges| edges.listed.as_slice())
                .unwrap_or_default();
            edges::judge_retype(&self.edge_writing(), row, &resulting, replaced)?;
            instance::count_type_move(self.unit.tx(), &row.type_id, &resulting)?;
            rows::retype_marks(self.unit.tx(), &row.id, &resulting)?;
        }
        let decided = self.referenced(
            Some(Referencing::Item(row.seq)),
            &resulting,
            &mut settled.properties,
            Naming {
                base: settled.base.as_ref(),
                ..Naming::default()
            },
        )?;
        Ok(Prepared {
            resulting,
            settled,
            decided,
        })
    }

    fn land_prepared(
        &self,
        row: &Item,
        writing: &Writing,
        prepared: Prepared,
        moves_activity: bool,
    ) -> Result<(Item, Option<Value>)> {
        let Prepared {
            resulting,
            settled,
            decided,
        } = prepared;
        if resulting != row.type_id || keeps_own_table(&self.catalog.types, &resulting) {
            let was = parsed(&row.properties)?;
            crate::app::tables::rekey_item(
                self.unit.tx(),
                &self.catalog,
                row.seq,
                (&row.type_id, &was),
                &resulting,
                &settled.properties,
                &self.unit.at,
            )?;
        }
        let item = self.land(
            row,
            &resulting,
            &settled,
            writing.read_only_reason(row),
            moves_activity,
        )?;
        decided.apply(self.unit.tx(), Referencing::Item(item.seq))?;
        if let Some(tags) = &writing.tags {
            rows::set_tags(self.unit.tx(), item.seq, &distinct(tags))?;
        }
        if let Some(copy) = &settled.copy {
            self.announce("item.created", copy)?;
            let links = super::copy_links(
                self.unit,
                &self.catalog,
                copy,
                row,
                settled.base_body.as_deref(),
            )?;
            edges::copy_edges(&self.edge_writing(), row, copy, &links.dropped)?;
            edges::copy_references(&self.edge_writing(), copy, &links.named)?;
        }
        self.announce("item.updated", &item)?;
        let item = self.with_inline(item, writing.edges.as_ref())?;
        Ok((item, settled.resolution))
    }

    fn stands_as_stored(&self, row: &Item, writing: &Writing, prepared: &Prepared) -> Result<bool> {
        let Prepared {
            resulting, settled, ..
        } = prepared;
        let fields = &settled.fields;
        let current = parsed(&row.properties)?;
        let same_properties = current.len() == settled.properties.len()
            && settled.properties.iter().all(|(name, value)| {
                current
                    .get(name)
                    .is_some_and(|held| conflict::same(value, held))
            });
        let same_tags = match &writing.tags {
            Some(tags) => distinct(tags) == rows::tags(self.unit.tx(), row.seq)?,
            None => true,
        };
        Ok(*resulting == row.type_id
            && settled.copy.is_none()
            && same_properties
            && same_tags
            && fields.tier.as_deref().is_none_or(|tier| tier == row.tier)
            && fields
                .source_id
                .as_deref()
                .is_none_or(|key| Some(key) == row.source_id.as_deref())
            && fields
                .occurred_at
                .as_deref()
                .is_none_or(|at| at == row.occurred_at)
            && self.catalog.version_of(resulting) == row.schema_version)
    }

    fn settled(&self, row: &Item, resulting: &str, writing: &Writing) -> Result<Settled> {
        let rules = &self.catalog.rules;
        let current = parsed(&row.properties)?;
        let sent = writing
            .properties
            .as_ref()
            .map(|sent| rules.projected_properties(resulting, sent, writing.replace));
        if conflict::precondition(row.version, writing.version, false) == Precondition::Current {
            if !base::proves(writing.fingerprint.as_ref(), row.fingerprint.as_ref()) {
                return Err(other_fingerprint(row)?);
            }
            let mut result = match &sent {
                Some(sent) => conflict::laid_over(&current, sent, writing.replace),
                None => current.clone(),
            };
            for name in &writing.clear {
                result.shift_remove(name);
            }
            return Ok(Settled {
                properties: self.judged(row, resulting, writing, &current, result)?,
                base: None,
                base_body: None,
                fields: writing.fields(),
                resolution: None,
                copy: None,
            });
        }
        let named = writing.version.unwrap_or(0);
        let ancestor = rows::snapshot_at(self.unit.tx(), row.seq, named)?
            .filter(|snapshot| self.caller().may_read_item(&snapshot.type_id, &row.source))
            .filter(|snapshot| {
                base::proves(writing.fingerprint.as_ref(), snapshot.fingerprint.as_ref())
            });
        let Some(ancestor) = ancestor else {
            return Err(no_ancestor(row, named)?);
        };
        let held = parsed(&ancestor.properties)?;
        let sized = [row.type_id.as_str(), resulting]
            .iter()
            .any(|type_id| self.is_file(type_id));
        let mut sent_now = sent.unwrap_or_default();
        if sized
            && sent_now
                .get(FILE_SIZE)
                .is_some_and(|size| size.is_null() || size.is_i64() || size.is_u64())
        {
            sent_now.shift_remove(FILE_SIZE);
        }
        let mut cleared: Vec<String> = Vec::new();
        if writing.replace && writing.properties.is_some() {
            cleared.extend(
                held.keys()
                    .filter(|name| !sent_now.contains_key(*name))
                    .cloned(),
            );
        }
        cleared.extend(writing.clear.iter().cloned());
        if sized {
            cleared.retain(|name| name != FILE_SIZE);
        }
        let fields = writing.fields();
        let (current_fields, ancestor_fields) = (row.fields(), ancestor.fields());
        let stale = Stale {
            sent: &sent_now,
            cleared: &cleared,
            fields: &fields,
            current: &current,
            current_fields: &current_fields,
            ancestor: &held,
            ancestor_fields: &ancestor_fields,
        };
        let left_behind = rules
            .text_left_behind(&ancestor.type_id, &row.type_id, stale.sets())
            .map_err(ruled)?;
        let detection = conflict::detect(&stale).colliding_on(&left_behind);
        let policy = self.policy_of(&row.type_id);
        if writing.destination.is_some() && row.type_id != ancestor.type_id {
            let mut conflicting = detection.conflicting.clone();
            conflicting.push("type".to_string());
            conflicting.sort();
            return Err(collision(row, named, &ancestor, &conflicting, &policy)?);
        }
        let (properties, resolution, copy) = match &detection.merged {
            Some(merged) => (merged.clone(), None, None),
            None => {
                if writing.settle != Settle::Automatically || writing.destination.is_some() {
                    return Err(collision(
                        row,
                        named,
                        &ancestor,
                        &detection.conflicting,
                        &policy,
                    )?);
                }
                match self.resolved(row, named, &ancestor, &stale, &detection, &left_behind) {
                    // The copy is refused, not the edit, and only the edit's writer can keep its text.
                    Err(refusal) if !left_behind.is_empty() && refusal.code.status() < 500 => {
                        return Err(collision(
                            row,
                            named,
                            &ancestor,
                            &detection.conflicting,
                            &policy,
                        )?);
                    }
                    resolved => resolved?,
                }
            }
        };
        Ok(Settled {
            properties: self.judged(row, resulting, writing, &current, properties)?,
            base: Some(references::digests(&held)),
            base_body: copy.is_some().then(|| {
                held.get(self.catalog.rules.body_property(&ancestor.type_id))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            }),
            fields: detection.changed_fields,
            resolution,
            copy,
        })
    }

    fn resolved(
        &self,
        row: &Item,
        named: i64,
        ancestor: &Snapshot,
        stale: &Stale<'_>,
        detection: &Detection,
        left_behind: &[String],
    ) -> Result<Outcome> {
        let policy = self.policy_of(&row.type_id).keeping_both(left_behind);
        let plan = conflict::plan(stale, detection, &policy);
        let edited = stale.edited();
        let type_id = if left_behind.is_empty() {
            &row.type_id
        } else {
            &ancestor.type_id
        };
        // The copy holds no link, so neither a link kept both ways nor a required one can go on it.
        let copy_lacks_link = self.catalog.link_field(type_id).is_some_and(|field| {
            (stale.changed_names().any(|changed| changed == field)
                && !conflict::same(
                    edited.get(field).unwrap_or(&Value::Null),
                    plan.merged.get(field).unwrap_or(&Value::Null),
                ))
                || self.catalog.rules.requires(type_id, field)
        });
        if !plan.keep_both.is_empty() && copy_lacks_link {
            return Err(collision(
                row,
                named,
                ancestor,
                &detection.conflicting,
                &policy,
            )?);
        }
        let strategies: Map<String, Value> = plan
            .strategies
            .iter()
            .map(|(field, strategy): (&String, &Strategy)| {
                (field.clone(), Value::from(strategy.word()))
            })
            .collect();
        let mut resolution = json!({ "fields": detection.conflicting, "strategy": strategies });
        let copy = if plan.keep_both.is_empty() {
            None
        } else {
            let kept = if left_behind.is_empty() {
                Kept {
                    type_id,
                    properties: conflict::copy_properties(stale, &plan.keep_both),
                    over: stale.current,
                    set: stale
                        .sent
                        .iter()
                        .filter(|(name, _)| plan.keep_both.contains(name))
                        .map(|(name, value)| (name.clone(), value.clone()))
                        .collect(),
                }
            } else {
                self.copy_gates(type_id, &row.source)?;
                Kept {
                    type_id,
                    properties: edited,
                    over: stale.ancestor,
                    set: stale.sent.clone(),
                }
            };
            let copy = self.conflicted_copy(row, named, stale.ancestor, kept)?;
            resolution["conflicted_copy_id"] = Value::from(copy.1.id.as_str());
            copy.0.then_some(copy.1)
        };
        Ok((plan.merged, Some(resolution), copy))
    }

    fn conflicted_copy(
        &self,
        row: &Item,
        named: i64,
        ancestor: &Map<String, Value>,
        kept: Kept<'_>,
    ) -> Result<(bool, Item)> {
        let tx = self.unit.tx();
        let rules = &self.catalog.rules;
        let Kept {
            type_id,
            mut properties,
            over,
            set,
        } = kept;
        if self.is_file(type_id) {
            conflict::forget_reading_of_old_bytes(over, &mut properties, &set);
        }
        if let Some(field) = self.catalog.link_field(type_id) {
            properties.shift_remove(field);
        }
        let written = conflict::changed(&properties, over);
        rules
            .validate_merged(type_id, &properties, true, &written, over)
            .map_err(|error| self.invalid(error, None))?;
        let mut properties = rules.coerced_properties(type_id, &properties);
        let id = match self.claim {
            // A caller may mint any id, so the id must be one it cannot work
            // out, or a row it placed there would pass for this attempt's copy.
            Some(claim) => {
                let attempt = instance::secret(tx)?.keyed("conflicted-copy", &claim.attempt())?;
                conflict::copy_id(&row.id, named, &attempt)
            }
            None => Uuid::now_v7().to_string(),
        };
        if let Some(held) = rows::by_id(tx, &id)? {
            return Ok((false, held));
        }
        let base = references::digests(ancestor);
        let inherited = references::held(tx, Referencing::Item(row.seq))?;
        let decided = self.referenced(
            None,
            type_id,
            &mut properties,
            Naming {
                base: Some(&base),
                inherited: Some(&inherited),
                ..Naming::default()
            },
        )?;
        let at = self.unit.at.as_str();
        let writer = self.writer();
        let key = title_key(rules, type_id, &properties);
        let copy = self.insert(&NewRow {
            id: &id,
            type_id,
            state: "active",
            tier: &row.tier,
            source: &row.source,
            source_id: None,
            properties: &number::object(&properties),
            title_key: key.as_deref(),
            schema_version: self.catalog.version_of(type_id),
            occurred_at: at,
            at,
            trashed_at: None,
            trashed_by: None,
            link: None,
            capture_latitude: None,
            capture_longitude: None,
            writer: writer.as_ref(),
            by_source: false,
            read_only_reason: None,
        })?;
        decided.apply(tx, Referencing::Item(copy.seq))?;
        let mut tags = rows::tags(tx, row.seq)?;
        tags.push(COPY_TAG.to_string());
        rows::set_tags(tx, copy.seq, &distinct(&tags))?;
        Ok((true, copy))
    }

    fn invalid(&self, error: RuleError, moved_to: Option<&str>) -> Refusal {
        if error.fields.is_empty() {
            return ruled(error);
        }
        let detail = error
            .fields
            .iter()
            .map(|field| format!("{}: {}", property_named(&field.path), field.message))
            .collect::<Vec<_>>()
            .join("; ");
        let message = match moved_to {
            Some(destination) => format!("Cannot move item to \"{destination}\": {detail}"),
            None => format!("Invalid properties: {detail}"),
        };
        let mut refusal = ruled(error);
        refusal.code = Code::InvalidProperties;
        refusal.message = message.into();
        refusal
    }

    /// A write with no property and no move need not satisfy a type that gained a field.
    fn judged(
        &self,
        row: &Item,
        resulting: &str,
        writing: &Writing,
        current: &Map<String, Value>,
        mut result: Map<String, Value>,
    ) -> Result<Map<String, Value>> {
        if self.is_file(resulting) {
            conflict::forget_reading_of_old_bytes(
                current,
                &mut result,
                writing.properties.as_ref().unwrap_or(&Map::new()),
            );
        }
        if !writing.judged() {
            return Ok(result);
        }
        let rules = &self.catalog.rules;
        let moved = resulting != row.type_id;
        let written: Map<String, Value> = if moved {
            result.clone()
        } else {
            conflict::changed(&result, current)
        };
        rules
            .validate_merged(resulting, &result, true, &written, current)
            .map_err(|error| self.invalid(error, moved.then_some(resulting)))?;
        crate::app::tables::judge_item_change(
            self.unit.tx(),
            &self.catalog,
            self.caller(),
            row.seq,
            (&row.type_id, current),
            (resulting, &result),
        )?;
        Ok(rules.coerced_properties(resulting, &result))
    }

    fn is_file(&self, type_id: &str) -> bool {
        self.catalog.rules.matches(FILE_TYPE, type_id)
    }

    fn referenced(
        &self,
        row: Option<Referencing<'_>>,
        type_id: &str,
        properties: &mut Map<String, Value>,
        naming: Naming<'_>,
    ) -> Result<Decided> {
        let tx = self.unit.tx();
        let bytes = file_bytes(properties).filter(|_| self.is_file(type_id));
        let decided = references::decide(
            tx,
            self.caller(),
            row,
            properties,
            Naming {
                bytes: bytes.as_ref(),
                ..naming
            },
        )?;
        stamp_file_size(&self.catalog, type_id, properties, |hash| {
            decided.lent_size(tx, hash)
        })?;
        Ok(decided)
    }

    /// Each row-writing path comes through here, so the link rule cannot differ by door.
    fn held_link(
        &self,
        type_id: &str,
        properties: &Map<String, Value>,
        own: Option<&str>,
    ) -> Result<Option<String>> {
        let Some(field) = self.catalog.link_field(type_id) else {
            return Ok(None);
        };
        let Some(link) = link_in(field, properties) else {
            return Ok(None);
        };
        if let Some((holder, source)) = rows::link_holder(self.unit.tx(), type_id, link)?
            && Some(holder.as_str()) != own
        {
            let mut taken = Refusal::new(
                Code::LinkTaken,
                format!("Another item of type \"{type_id}\" already holds this link."),
            );
            if self.caller().may_read_item(type_id, &source) {
                taken = taken.with_detail("existing_id", holder);
            }
            return Err(taken
                .with_detail("field", field)
                .with_detail("value", link)
                .with_error(
                    &pointer(["properties", field]),
                    "Another item of this type already holds this link.",
                ));
        }
        Ok(Some(link.to_string()))
    }

    fn land(
        &self,
        row: &Item,
        resulting: &str,
        settled: &Settled,
        read_only_reason: Option<&str>,
        moves_activity: bool,
    ) -> Result<Item> {
        let rules = &self.catalog.rules;
        let at = self.unit.at.as_str();
        let writer = self.writer();
        let key = title_key(rules, resulting, &settled.properties);
        let link = self.held_link(resulting, &settled.properties, Some(&row.id))?;
        let fields = &settled.fields;
        self.advance(
            row,
            &Landed {
                type_id: resulting,
                tier: fields.tier.as_deref().unwrap_or(&row.tier),
                source_id: fields.source_id.as_deref().or(row.source_id.as_deref()),
                link: link.as_deref(),
                properties: &number::object(&settled.properties),
                title_key: key.as_deref(),
                schema_version: self.catalog.version_of(resulting),
                occurred_at: fields.occurred_at.as_deref().unwrap_or(&row.occurred_at),
                at,
                writer: writer.as_ref(),
                by_source: self.unit.caller.writes_as_source(&row.source),
                read_only_reason,
                moves_activity,
            },
        )
    }

    fn tag_row(&self, id: &str, base: Option<Base>) -> Result<Item> {
        let row = self.gate().writable_row(id)?;
        require_version(&row, base)?;
        Ok(row)
    }

    fn tags_touched(&self, row: &Item, details: Value) -> Result<Item> {
        super::note_writer(self.unit.tx(), self.caller(), row.seq, &row.source)?;
        let item = rows::touch(self.unit.tx(), row, &self.unit.at)?;
        self.unit.audit("item", &item.id, Some(details))?;
        self.announce_metadata(&item)?;
        Ok(item)
    }

    fn tags_landed(&self, row: &Item, details: Value) -> Result<Done> {
        let tx = self.unit.tx();
        let item = self.tags_touched(row, details)?;
        Ok(Done {
            status: 200,
            body: json!({ "tags": rows::tags(tx, item.seq)? }).to_string(),
        })
    }

    fn set_tags(
        &self,
        id: &str,
        tags: Vec<String>,
        read_tags: Option<Vec<String>>,
    ) -> Result<Done> {
        let tx = self.unit.tx();
        let row = self.tag_row(id, None)?;
        let tags = distinct(&tags);
        let held = rows::tags(tx, row.seq)?;
        if let Some(read) = read_tags {
            let read: std::collections::HashSet<&String> = read.iter().collect();
            if read != held.iter().collect() {
                return Err(stale_tags(&row)?);
            }
        }
        validation::tag_count(held.len(), tags.len()).map_err(ruled)?;
        rows::set_tags(tx, row.seq, &tags)?;
        self.tags_landed(&row, json!({ "tags": tags }))
    }

    fn add_tags(&self, id: &str, tags: Vec<String>, base: Option<Base>) -> Result<Done> {
        let tx = self.unit.tx();
        let row = self.tag_row(id, base)?;
        let tags = distinct(&tags);
        let held = rows::tags(tx, row.seq)?;
        let after = held.len() + tags.iter().filter(|tag| !held.contains(tag)).count();
        validation::tag_count(held.len(), after).map_err(ruled)?;
        rows::add_tags(tx, row.seq, &tags)?;
        self.tags_landed(&row, json!({ "tags": tags }))
    }

    fn remove_tag(&self, id: &str, tag: &str, base: Option<Base>) -> Result<Done> {
        let row = self.tag_row(id, base)?;
        rows::remove_tag(self.unit.tx(), row.seq, tag)?;
        self.tags_landed(&row, json!({ "tag": tag }))
    }

    fn extension_row(&self, id: &str, namespace: &str, read: Option<&str>) -> Result<Item> {
        let row = self.gate().writable_row(id)?;
        if validation::extension_reserved(namespace) {
            return Err(Refusal::new(
                Code::Forbidden,
                format!("Namespace \"{namespace}\" is reserved"),
            ));
        }
        self.gate().note(Need::Extension {
            namespace: namespace.to_string(),
            write: true,
        });
        self.caller().require_extension(namespace, Level::Write)?;
        if let Some(read) = read {
            let held = rows::extension(self.unit.tx(), row.seq, namespace)?;
            if super::extension_revision(held.as_deref()) != read {
                return Err(stale_extension(namespace, held.as_deref())?);
            }
        }
        Ok(row)
    }

    fn extensions_landed(&self, row: &Item, namespace: &str) -> Result<Done> {
        let tx = self.unit.tx();
        super::note_writer(tx, self.caller(), row.seq, &row.source)?;
        let item = rows::stamp_updated(tx, row, &self.unit.at)?;
        self.unit
            .audit("item", &item.id, Some(json!({ "namespace": namespace })))?;
        self.announce_metadata(&item)?;
        Ok(Done {
            status: 200,
            body: super::extension_documents_text(tx, &item, |held| {
                self.caller().may_read_extension(held)
            })?,
        })
    }

    fn set_extension(
        &self,
        id: &str,
        namespace: &str,
        data: &Map<String, Value>,
        read: Option<&str>,
    ) -> Result<Done> {
        let row = self.extension_row(id, namespace, read)?;
        let text = number::object(data);
        if validation::extension_too_long(&text) {
            return Err(Refusal::validation(
                "Extension data exceeds maximum size of 100KB",
            ));
        }
        super::refuse_extensions_past_limit(self.unit.tx(), row.seq, namespace, &text)?;
        let held = Referencing::Extension(row.seq, namespace);
        let decided = references::decide(
            self.unit.tx(),
            self.caller(),
            Some(held),
            data,
            Naming::default(),
        )?;
        rows::put_extension(self.unit.tx(), row.seq, namespace, &text)?;
        decided.apply(self.unit.tx(), held)?;
        self.extensions_landed(&row, namespace)
    }

    fn clear_extension(&self, id: &str, namespace: &str, read: Option<&str>) -> Result<Done> {
        let row = self.extension_row(id, namespace, read)?;
        rows::remove_extension(self.unit.tx(), row.seq, namespace)?;
        self.extensions_landed(&row, namespace)
    }

    /// One transaction, so any refusal undoes all of it.
    fn page(&self, page: Page) -> Result<Done> {
        let Page {
            entries,
            mode,
            retype,
            operation,
            pulse,
            faults,
            fanout: _,
        } = page;
        for (index, entry) in entries.iter().enumerate() {
            entry
                .as_ref()
                .map_err(Refusal::clone)
                .and_then(|entry| self.entry_gates(&entry.put))
                .map_err(|refusal| rollback(index, &refusal))?;
        }
        let total = entries.len();
        let mut counts = Counts::default();
        let mut results = Vec::with_capacity(total);
        for (index, entry) in entries.into_iter().enumerate() {
            faults.hold_beating(HOLD_BULK_PAGE, &pulse);
            let entered = entry
                .and_then(|entry| self.entry(entry, retype))
                .map_err(|refusal| rollback(index, &refusal))?;
            pulse.tick();
            counts.add(entered.outcome());
            results.push(entered.answered(index));
        }
        self.unit.audit_set(
            "items.bulk",
            Some(json!({
                "operation_id": operation,
                "mode": mode,
                "atomic": true,
                "total": total,
                "created": counts.created,
                "updated": counts.updated,
                "skipped": counts.skipped,
                "errored": counts.errored,
            })),
        )?;
        Ok(Done {
            status: 200,
            body: json!({ "counts": counts, "results": results }).to_string(),
        })
    }

    fn entry_gates(&self, put: &Put) -> Result<()> {
        if put.id.is_none() && put.source_id.is_none() {
            refuse_uncreatable(put)?;
        }
        self.put_gates(put).map(|_| ())
    }

    fn lone_entry(&self, entry: Entry, note: &Note) -> Result<Done> {
        let entered = self.entry(entry, note.retype)?;
        if let Some(id) = entered.written() {
            self.unit.audit(
                "items.bulk",
                id,
                Some(json!({
                    "operation_id": note.operation,
                    "mode": note.mode,
                    "atomic": false,
                    "total": note.total,
                    "index": note.index,
                    "outcome": entered.outcome(),
                })),
            )?;
        }
        Ok(Done {
            status: 200,
            body: entered.answered(note.index).to_string(),
        })
    }

    fn entry(&self, entry: Entry, retype: bool) -> Result<Entered> {
        let tx = self.unit.tx();
        let Entry { put, replace } = entry;
        let source = self.put_gates(&put)?;
        if let Some(tags) = &put.tags {
            validation::tag_count(0, tags.len()).map_err(ruled)?;
        }
        let by_key = match put.source_id.as_deref() {
            Some(source_id) => rows::by_natural_key(tx, &source, source_id)?,
            None => None,
        };
        let by_id = match (&by_key, put.id.as_deref()) {
            (None, Some(id)) => rows::by_id(tx, id)?,
            _ => None,
        };
        if put.create_only {
            self.refuse_unlisted_source(&put.type_id, &source)?;
            return self.entry_once(put, &source, by_key, by_id);
        }
        let named_by_id = by_id.is_some();
        let Some(row) = by_key.or(by_id) else {
            self.refuse_unlisted_source(&put.type_id, &source)?;
            return self.new_entry(put, &source);
        };
        if !self.caller().may_read_item(&row.type_id, &row.source) {
            return Err(if named_by_id {
                Refusal::new(
                    Code::IdReused,
                    format!("Item with id={} already exists", row.id),
                )
                .with_detail("existing_id", row.id.as_str())
            } else {
                Refusal::new(
                    Code::TypeNotPermitted,
                    "The natural key resolves an item of a type this credential may not reach",
                )
            });
        }
        let expired = !named_by_id
            && row.binned_without_mover()
            && row.type_id == put.type_id
            && put.id.as_deref() != Some(row.id.as_str());
        if !expired
            && let Some(id) = put.id.as_deref()
            && id != row.id
            && put.version.is_some_and(|version| version != 0)
        {
            return Err(id_mismatch(id, &row, &source, put.source_id.as_deref()));
        }
        if retype {
            self.gate().moving_gate(&row, &put.type_id)?;
        } else {
            self.gate().row_gate(&row)?;
        }
        if row.state == "trashed" {
            if !retype {
                refuse_other_type(&row, &put.type_id, named_by_id)?;
            }
            if expired {
                let put = self.over_expired(&row, put, &source)?;
                return Ok(Entered::Created(self.created(put, &source)?.id));
            }
            return Ok(Entered::Skipped {
                id: Some(row.id),
                reason: "trashed",
            });
        }
        if let Some(read) = &put.read_tags {
            stale_read_tags(tx, Some(&row), read)?;
        }
        let id = row.id.clone();
        match self.entry_row(row, put, replace, retype, named_by_id) {
            Ok(Landing::Unchanged(_)) => Ok(Entered::Skipped {
                id: Some(id),
                reason: "unchanged",
            }),
            Ok(_) => Ok(Entered::Updated(id)),
            Err(refusal) => Err(refusal.naming_row(&id)),
        }
    }

    fn entry_once(
        &self,
        put: Put,
        source: &str,
        by_key: Option<Item>,
        by_id: Option<Item>,
    ) -> Result<Entered> {
        if let Some(row) = by_key {
            return Ok(Entered::Skipped {
                id: self
                    .caller()
                    .may_read_item(&row.type_id, &row.source)
                    .then_some(row.id),
                reason: "duplicate_source",
            });
        }
        if let Some(row) = by_id {
            return Ok(Entered::Skipped {
                id: Some(row.id),
                reason: "duplicate_id",
            });
        }
        self.new_entry(put, source)
    }

    fn new_entry(&self, put: Put, source: &str) -> Result<Entered> {
        refuse_version_missing(&put)?;
        if let Some(read) = &put.read_tags {
            stale_read_tags(self.unit.tx(), None, read)?;
        }
        refuse_uncreatable(&put)?;
        self.caller().require_item_creation(&put.type_id, source)?;
        Ok(Entered::Created(self.created(put, source)?.id))
    }

    fn entry_row(
        &self,
        row: Item,
        put: Put,
        replace: bool,
        retype: bool,
        named_by_id: bool,
    ) -> Result<Landing> {
        let moving = retype && put.type_id != row.type_id;
        if moving {
            self.gate().moving_to(&row, &put.type_id)?;
        } else {
            refuse_other_type(&row, &put.type_id, named_by_id)?;
        }
        let writing = Writing {
            properties: put.properties,
            replace,
            destination: moving.then_some(put.type_id),
            version: put.version,
            fingerprint: put.fingerprint,
            tier: put.tier,
            occurred_at: put.occurred_at,
            source_id: put.source_id,
            tags: put.tags,
            edges: put.edges,
            upsert: true,
            read_only_reason: put.read_only_reason,
            ..Writing::default()
        };
        self.landing(&row, &writing)
    }

    fn moved_to_bin(&self, moving: &[Moving]) -> Result<Vec<Item>> {
        moved_to_bin(self.unit, moving)
    }

    fn moved_out(&self, item: &Item, state: &str) -> Result<Item> {
        rows::move_state(
            self.unit.tx(),
            item,
            &Moved {
                state,
                trashed_at: None,
                trashed_by: None,
                moved_by: self.writer().as_ref(),
                by_source: self.caller().writes_as_source(&item.source),
                at: &self.unit.at,
                mark: None,
            },
        )
    }

    fn brought_back(&self, row: &Item) -> Result<Vec<String>> {
        let mut carried = Vec::new();
        for back in plan::returning(&self.gate(), row)? {
            let state = if back.item.archived_before_trash {
                "archived"
            } else {
                "active"
            };
            let item = self.moved_out(&back.item, state)?;
            self.unit.audit(
                "item",
                &item.id,
                Some(json!({ "from_state": back.item.state, "to_state": state })),
            )?;
            self.unit.announce(&Event {
                event_type: "item.restored",
                item_id: &item.id,
                type_id: &item.type_id,
                source: &item.source,
                payload: format!(
                    "{{\"item\":{},\"metadata\":{},\"restored_with\":{},\
                     \"restored_with_type\":{}}}",
                    item.logged()?,
                    metadata_text(self.unit.tx(), (item.seq, &item.id), |_| true)?,
                    Value::from(back.with),
                    Value::from(back.with_type)
                ),
            })?;
            carried.push(item.id);
        }
        Ok(carried)
    }

    fn lifecycle_row(&self, id: &str, base: Option<Base>) -> Result<Item> {
        let gate = self.gate();
        let row = gate.readable_row(id)?;
        gate.row_gate(&row)?;
        require_version(&row, base)?;
        Ok(row)
    }

    fn transition(
        &self,
        id: &str,
        state: &str,
        from: Option<&str>,
        base: Option<Base>,
    ) -> Result<Done> {
        if let Some(from) = from {
            let row = self.lifecycle_row(id, base)?;
            if row.state != from {
                return Err(state_moved(from, &row.state));
            }
        }
        let (item, _) = self.transitioned(id, state, base)?;
        self.answer(200, &item, "")
    }

    fn transitioned(
        &self,
        id: &str,
        state: &str,
        base: Option<Base>,
    ) -> Result<(Item, Vec<String>)> {
        let row = self.lifecycle_row(id, base)?;
        let to_bin = state == "trashed";
        let from_bin = row.state == "trashed";
        if !marfa_rules::lifecycle::moves(&row.state, state) {
            return Err(invalid_transition(&row.state, state));
        }
        let mut taken = if to_bin {
            let asked = [Asked {
                id: row.id.clone(),
                base,
                from: None,
            }];
            let plan = plan::plan(&self.gate(), Act::Bin, &asked)?;
            self.moved_to_bin(&plan.moving)?
        } else {
            vec![self.moved_out(&row, state)?]
        };
        let item = taken
            .pop()
            .ok_or_else(|| Refusal::internal("a plan lost the row it was asked about"))?;
        self.unit.audit(
            "item",
            &item.id,
            Some(json!({ "from_state": row.state, "to_state": state })),
        )?;
        self.announce("item.state_changed", &item)?;
        let mut carried = Vec::new();
        if to_bin {
            for row in &taken {
                self.unit.audit("item", &row.id, None)?;
                self.announce("item.trashed", row)?;
                carried.push(row.id.clone());
            }
            self.announce("item.trashed", &item)?;
        } else if from_bin {
            self.announce("item.restored", &item)?;
            carried = self.brought_back(&row)?;
        }
        Ok((item, carried))
    }

    fn delete(&self, id: String, base: Option<Base>) -> Result<Done> {
        let plan = plan::plan(&self.gate(), Act::Bin, &[Asked::of(id, base)])?;
        for item in self.moved_to_bin(&plan.moving)? {
            self.unit.audit("item", &item.id, None)?;
            self.announce("item.trashed", &item)?;
        }
        Ok(done_ok())
    }

    fn trash(&self, ids: Vec<String>, digest: Option<&str>) -> Result<Done> {
        let asked: Vec<Asked> = ids.iter().map(|id| Asked::of(id.clone(), None)).collect();
        let plan = plan::plan(&self.gate(), Act::Bin, &asked)?;
        if digest.is_some_and(|digest| digest != plan.digest) {
            return Err(Refusal::new(
                Code::TrashPlanChanged,
                "What this trash would take has changed since the preview.",
            )
            .with_detail("digest", plan.digest));
        }
        let moved = self.moved_to_bin(&plan.moving)?;
        for item in &moved {
            self.announce("item.trashed", item)?;
        }
        self.unit.audit_set(
            "items.trash",
            Some(json!({ "ids": ids, "trashed": moved.len() })),
        )?;
        Ok(done_ok())
    }

    fn trash_named(&self, named: Vec<TrashEntry>) -> Result<Done> {
        let asked: Vec<Asked> = named
            .into_iter()
            .map(|entry| Asked {
                id: entry.id,
                base: entry.base,
                from: entry.from,
            })
            .collect();
        let plan = plan::plan(&self.gate(), Act::BinAlone, &asked)?;
        let moved = self.moved_to_bin(&plan.moving)?;
        for item in &moved {
            self.announce("item.trashed", item)?;
        }
        let ids: Vec<&str> = asked.iter().map(|asked| asked.id.as_str()).collect();
        self.unit.audit_set(
            "items.trash_named",
            Some(json!({ "ids": ids, "trashed": moved.len() })),
        )?;
        Ok(done_ok())
    }

    fn restore(&self, id: &str, base: Option<Base>) -> Result<Done> {
        let row = self.lifecycle_row(id, base)?;
        if row.state != "trashed" {
            return Err(invalid_transition(&row.state, "active"));
        }
        let item = self.moved_out(&row, "active")?;
        self.unit.audit("item", &item.id, None)?;
        self.announce("item.restored", &item)?;
        self.brought_back(&row)?;
        self.answer(200, &item, "")
    }

    fn purge(&self, id: String, base: Option<Base>) -> Result<Done> {
        self.purged(id, base)?;
        Ok(done_ok())
    }

    fn purged(&self, id: String, base: Option<Base>) -> Result<RowDone> {
        let plan = plan::plan(&self.gate(), Act::Purge, &[Asked::of(id.clone(), base)])?;
        let mut done = self.purged_walk(&plan.purging)?;
        done.carried.retain(|carried| *carried != id);
        Ok(done)
    }

    fn purged_walk(&self, walk: &[Purging]) -> Result<RowDone> {
        let mut done = RowDone::default();
        for purging in walk {
            let item = &purging.item;
            done.bytes = done
                .bytes
                .saturating_add(rows::weight(self.unit.tx(), &item.id, true)?);
            done.blobs
                .extend(references::held(self.unit.tx(), Referencing::Item(item.seq))?.into_keys());
            for (edge, source) in &purging.edges {
                edges::purge_edge(self.unit, edge, source, &item.id)?;
            }
            purge(self.unit, item)?;
            self.unit.audit("item", &item.id, None)?;
            done.carried.push(item.id.clone());
        }
        Ok(done)
    }

    fn chosen(&self, ids: &[String], agree: impl FnOnce(&str) -> Result<bool>) -> Result<Chosen> {
        let plan = match plan::chosen(&self.gate(), ids) {
            Ok(plan) => plan,
            Err(refusal)
                if matches!(
                    refusal.code,
                    Code::ItemNotFound | Code::InvalidTransition | Code::BulkCapExceeded
                ) =>
            {
                return Ok(Chosen::Changed);
            }
            Err(refusal) => return Err(refusal),
        };
        let (digest, _) = plan::walk_held(self.unit.tx(), &plan.purging)?;
        if !agree(&digest)? {
            return Ok(Chosen::Changed);
        }
        let done = self.purged_walk(&plan.purging)?;
        index::settle(self.unit.tx(), &self.catalog.rules)?;
        Ok(Chosen::Purged(done.carried.len()))
    }

    fn retarget(&self, id: &str, settings: Map<String, Value>) -> Result<Done> {
        let row = rows::by_id(self.unit.tx(), id)?.ok_or_else(not_found)?;
        let judged = views::without_kept_filter(settings.clone(), &parsed(&row.properties)?);
        match row.type_id.as_str() {
            VIEW_TYPE => views::check(&judged, &self.catalog)?,
            FOLDER_TYPE => folders::check_stored(&judged, &self.catalog)?,
            _ => {}
        }
        let (item, _) = self.landed(
            &row,
            &Writing {
                properties: Some(settings),
                replace: true,
                version: Some(row.version),
                ..Writing::default()
            },
        )?;
        self.unit.audit_also(
            "item.update",
            "item",
            &item.id,
            Some(json!({ "type": item.type_id })),
        )?;
        self.answer(200, &item, "")
    }

    /// A job writes each item only as it stood when the job was queued, so it never undoes a
    /// later edit: a changed item meets the conflict rules of a write naming that version.
    fn row_act(&self, selected: &Selected, act: &RowAct) -> Result<RowDone> {
        let (id, version) = (selected.id.as_str(), Some(Base::at(selected.version)));
        match act {
            RowAct::Transition(state) => {
                let row = self.lifecycle_row(id, version)?;
                if row.state != selected.state {
                    return Err(left_state(&selected.state, &row.state));
                }
                let (_, carried) = self.transitioned(id, state, version)?;
                Ok(RowDone {
                    carried,
                    ..RowDone::default()
                })
            }
            RowAct::Purge => self.purged(id.to_string(), version),
            RowAct::Tags { add, remove } => {
                let tx = self.unit.tx();
                let row = self.tag_row(id, version)?;
                let held = rows::tags(tx, row.seq)?;
                let mut tags: Vec<String> = held
                    .iter()
                    .filter(|tag| !remove.contains(tag))
                    .cloned()
                    .collect();
                for tag in distinct(add) {
                    if !tags.contains(&tag) {
                        tags.push(tag);
                    }
                }
                validation::tag_count(held.len(), tags.len()).map_err(ruled)?;
                rows::set_tags(tx, row.seq, &tags)?;
                self.tags_landed(&row, json!({ "tags": tags }))?;
                Ok(RowDone::default())
            }
            RowAct::Tier(tier) => {
                self.row_update(selected, |update| update.tier = Some(tier.clone()))
            }
            RowAct::Properties(patch) => {
                self.row_update(selected, |update| update.properties = Some(patch.clone()))
            }
            RowAct::OccurredAt(at) => {
                self.row_update(selected, |update| update.occurred_at = Some(at.clone()))
            }
            RowAct::Retype { to, properties } => self.retyped(selected, to, properties.clone()),
        }
    }

    fn retyped(
        &self,
        selected: &Selected,
        to: &str,
        properties: Option<Map<String, Value>>,
    ) -> Result<RowDone> {
        let gate = self.gate();
        let row = gate.readable_row(&selected.id)?;
        gate.row_gate(&row)?;
        gate.moving_to(&row, to)?;
        self.change_row(
            row,
            Writing {
                properties,
                destination: Some(to.to_string()),
                version: Some(selected.version),
                ..Writing::default()
            },
        )?;
        Ok(RowDone::default())
    }

    fn row_update(&self, selected: &Selected, fill: impl FnOnce(&mut Update)) -> Result<RowDone> {
        let mut update = Update {
            id: selected.id.clone(),
            version: selected.version,
            ..Update::default()
        };
        fill(&mut update);
        self.update(update)?;
        Ok(RowDone::default())
    }

    /// Summary alone, so nothing of the item's content leaves through this door.
    fn owner(&self, act: OwnerAct, id: String, version: i64) -> Result<(Done, Vec<String>)> {
        match act {
            OwnerAct::Purge => self.caller().require(Permission::ItemsPurge)?,
            OwnerAct::Trash | OwnerAct::Restore => self.caller().require_local()?,
        }
        let row = self.gate().owner_row(&id)?;
        let summary = summary_of(
            self.unit.tx(),
            &self.catalog,
            &row,
            &self.unit.links,
            self.caller(),
            &HostNames::default(),
        )?;
        if row.version != version {
            let conflict = Done {
                status: 409,
                body: json!({
                    "error": {
                        "code": "version_conflict",
                        "message": "This item changed. Read it again before trying again.",
                    },
                    "current": summary,
                })
                .to_string(),
            };
            return Ok((conflict, Vec::new()));
        }
        let mut removed = Vec::new();
        match act {
            OwnerAct::Trash => {
                self.delete(id, None)?;
            }
            OwnerAct::Restore => {
                self.restore(&id, None)?;
            }
            OwnerAct::Purge => {
                let done = self.purged(id.clone(), None)?;
                removed.push(id);
                removed.extend(done.carried);
            }
        };
        let done = Done {
            status: 200,
            body: summary.to_string(),
        };
        Ok((done, removed))
    }

    fn settle(&self, type_id: &str, keys: &Keys, settled_at: &str) -> Result<Done> {
        check_keys(&self.catalog, type_id, Some(keys))?;
        // A tombstone is settled under the key's own source, so only that source takes the mapping.
        let under = keys
            .source()
            .filter(|source| *source == self.caller().own_source());
        self.gate().type_gate_under(type_id, under)?;
        let tx = self.unit.tx();
        match keys {
            Keys::Links(links) => {
                for link in links {
                    rows::settle_link(tx, type_id, link, settled_at)?;
                }
            }
            Keys::Natural { source, source_ids } => {
                self.may_own(source, true)?;
                for source_id in source_ids {
                    rows::settle_key(tx, type_id, source, source_id, settled_at)?;
                }
            }
        }
        let tombstones = rows::tombstones(tx, type_id, keys)?;
        self.unit.audit(
            "type",
            type_id,
            Some(json!({ "settled_at": settled_at, "count": tombstones.len() })),
        )?;
        Ok(Done {
            status: 200,
            body: json!({ "data": tombstones }).to_string(),
        })
    }
}
