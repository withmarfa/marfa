//! Only `rows` holds the SQL that writes the `items` table.

mod addresses;
mod archived;
mod body_links;
pub mod bulk;
pub mod expiry;
pub mod file_fields;
mod index;
mod plan;
mod read;
pub mod restored;
mod rows;
pub(crate) mod sort_keys;
pub mod sweep;
pub mod thinning;
pub mod write;

use std::cell::RefCell;
use std::collections::HashMap;

use arc_swap::ArcSwap;
use marfa_rules::catalog::Catalog as Rules;
use marfa_rules::conflict::ItemFields;
use marfa_rules::fingerprint::{self, Digest};
use marfa_rules::{display, names};
use rusqlite::{Connection, Transaction};
use serde::Serialize;
use serde_json::{Map, Value, json};

use super::access::Caller;
use super::catalog::{self, Catalog, Snapshot as Reading};
use super::connectors::ReadOnly;
use super::edges::{self, Reach};
use super::item_links::Links;
use super::refusal::{Code, Refusal, Result};

pub(crate) use archived::{Archived, archived, versions};
pub(crate) use body_links::copy_links;
pub(crate) use plan::{require_version, state_moved};
pub use read::{
    Address, AddressQuery, Caption, Choosing, Detail, GoesWith, Going, Listing, Many, PurgePreview,
    Selector, bin, bin_selection, bin_total, bulk_get, captions, counts_of_types, detail,
    extension, extensions, find_by_address, history, holders, holds_type_under_vendor, lookup,
    purge_preview, snapshot_at, summaries, tag_counts, titles, trash_preview, types_under_vendor,
};
pub(crate) use read::{
    Reader, first_tags, listed, listed_row, reading, reading_background, reading_under,
    walked_of_types,
};
pub(crate) use rows::{any, fill_fingerprints};
pub(crate) use write::settle_late_part;

pub(crate) fn version_of(tx: &Connection, id: &str) -> Result<Option<i64>> {
    rows::version_of(tx, id)
}

pub(crate) fn properties_of(tx: &Connection, id: &str) -> Result<Option<String>> {
    rows::properties_of(tx, id)
}

pub(crate) fn text_property_of(tx: &Connection, id: &str, name: &str) -> Result<Option<String>> {
    rows::text_property_of(tx, id, name)
}

const UNTITLED: &str = "Untitled";
const MAX_READ_ONLY_REASON: usize = 500;

pub(crate) fn holds_reason(text: &str) -> bool {
    !text.trim().is_empty() && text.chars().count() <= MAX_READ_ONLY_REASON
}

#[derive(Clone, Debug)]
pub enum Keys {
    Links(Vec<String>),
    Natural {
        source: String,
        source_ids: Vec<String>,
    },
}

impl Keys {
    fn source(&self) -> Option<&str> {
        match self {
            Keys::Natural { source, .. } => Some(source),
            Keys::Links(_) => None,
        }
    }
}

fn check_keys(catalog: &Catalog, type_id: &str, keys: Option<&Keys>) -> Result<()> {
    if !catalog.rules.known(type_id) {
        return Err(
            Refusal::new(Code::UnknownType, format!("Unknown type: {type_id}"))
                .with_detail("type", type_id),
        );
    }
    check_links(catalog, type_id, keys)
}

fn check_links(catalog: &Catalog, type_id: &str, keys: Option<&Keys>) -> Result<()> {
    if matches!(keys, Some(Keys::Links(_))) && catalog.link_field(type_id).is_none() {
        return Err(Refusal::validation(format!(
            "Type \"{type_id}\" names no link_field, so its rows hold no links"
        ))
        .with_detail("field", "links")
        .with_detail("type", type_id)
        .with_error(
            "/links",
            "The type names no link_field, so its items hold no links.",
        ));
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub struct Item {
    seq: i64,
    pub id: String,
    pub type_id: String,
    pub state: String,
    pub tier: String,
    pub source: String,
    pub source_id: Option<String>,
    pub properties: String,
    pub version: i64,
    pub schema_version: i64,
    pub occurred_at: String,
    pub created_at: String,
    pub updated_at: String,
    pub last_activity_at: String,
    pub trashed_at: Option<String>,
    retained_from: Option<String>,
    restored_at: Option<String>,
    pub capture_latitude: Option<f64>,
    pub capture_longitude: Option<f64>,
    link: Option<String>,
    trashed_by: Option<Writer>,
    state_writer: Option<Writer>,
    mark: Option<Mark>,
    fingerprint: Option<Digest>,
    only_source_wrote: bool,
    read_only_reason: Option<String>,
    archived_before_trash: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mark {
    with: String,
    with_type: String,
    hosts: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Writer {
    pub kind: String,
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub id: String,
    pub item_id: String,
    pub version: i64,
    pub properties: String,
    pub type_id: String,
    pub tier: String,
    pub occurred_at: String,
    pub source_id: Option<String>,
    pub writer: Option<Writer>,
    pub created_at: String,
    fingerprint: Option<Digest>,
}

#[derive(Clone, Copy)]
enum Marks<'a> {
    To(&'a Caller),
    Logged,
}

fn with_blocks(mut item: String, blocks: &str) -> String {
    item.pop();
    item.push_str(",\"edges\":");
    item.push_str(blocks);
    item.push('}');
    item
}

#[derive(Serialize)]
struct ItemHead<'a> {
    id: &'a str,
    #[serde(rename = "type")]
    type_id: &'a str,
    state: &'a str,
    tier: &'a str,
    created_at: &'a str,
    updated_at: &'a str,
    last_activity_at: &'a str,
    occurred_at: &'a str,
    source: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_id: Option<&'a str>,
    version: i64,
    // `None` leaves the member out: an archive line holds none.
    #[serde(skip_serializing_if = "Option::is_none")]
    fingerprint: Option<Option<String>>,
    schema_version: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    capture_latitude: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    capture_longitude: Option<f64>,
    trashed_at: Option<&'a str>,
    // `None` leaves the member out: an archive line carries it beside the item.
    #[serde(skip_serializing_if = "Option::is_none")]
    restored_at: Option<Option<&'a str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    trashed_by_cascade: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    trashed_with: Option<&'a str>,
    /// Kept in the event log so a frame can name `trashed_with` only to a
    /// key that may read that row's type; a frame never carries it.
    #[serde(skip_serializing_if = "Option::is_none")]
    trashed_with_type: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    trashed_by_server: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    read_only: Option<bool>,
    read_only_reason: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    web_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    app_url: Option<String>,
}

#[derive(Serialize)]
struct SnapshotHead<'a> {
    id: &'a str,
    item_id: &'a str,
    version: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    fingerprint: Option<Option<String>>,
    #[serde(rename = "type")]
    type_id: &'a str,
    tier: &'a str,
    occurred_at: &'a str,
    source_id: Option<&'a str>,
    writer: Option<&'a Writer>,
    created_at: &'a str,
}

pub(crate) fn with_properties(head: &impl Serialize, properties: &str) -> Result<String> {
    let printed = marfa_rules::number::to_vec(head)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .ok_or_else(|| Refusal::internal("an item did not print"))?;
    let open = printed
        .strip_suffix('}')
        .ok_or_else(|| Refusal::internal("an item did not print as an object"))?;
    Ok(format!("{open},\"properties\":{properties}}}"))
}

pub(crate) fn answered_digest(digest: Option<&Digest>) -> Option<String> {
    digest.map(fingerprint::text)
}

pub(crate) fn parsed(text: &str) -> Result<Map<String, Value>> {
    match serde_json::from_str(text) {
        Ok(Value::Object(object)) => Ok(object),
        _ => Err(Refusal::internal("stored properties do not read")),
    }
}

impl Item {
    // An item in the bin with no mover recorded: what the server's own `feed-expiry` job leaves.
    fn binned_without_mover(&self) -> bool {
        self.state == "trashed" && self.trashed_by.is_none()
    }

    fn head(&self, read_only: Option<bool>, links: Option<&Links>, shown: Marks) -> ItemHead<'_> {
        let mark = self.mark.as_ref();
        let named = mark.filter(|mark| match shown {
            Marks::To(caller) => caller.may_read_type(&mark.with_type),
            Marks::Logged => true,
        });
        ItemHead {
            id: &self.id,
            type_id: &self.type_id,
            state: &self.state,
            tier: &self.tier,
            created_at: &self.created_at,
            updated_at: &self.updated_at,
            last_activity_at: &self.last_activity_at,
            occurred_at: &self.occurred_at,
            source: &self.source,
            source_id: self.source_id.as_deref(),
            version: self.version,
            fingerprint: Some(answered_digest(self.fingerprint.as_ref())),
            schema_version: self.schema_version,
            capture_latitude: self.capture_latitude,
            capture_longitude: self.capture_longitude,
            trashed_at: self.trashed_at.as_deref(),
            restored_at: Some(self.restored_at.as_deref()),
            trashed_by_cascade: mark.map(|_| true),
            trashed_with: named.map(|mark| mark.with.as_str()),
            trashed_with_type: named
                .filter(|_| matches!(shown, Marks::Logged))
                .map(|mark| mark.with_type.as_str()),
            trashed_by_server: (self.state == "trashed").then(|| self.binned_without_mover()),
            read_only,
            read_only_reason: self.read_only_reason.as_deref(),
            web_url: links.map(|links| links.web_url(&self.id)),
            app_url: links.map(|links| links.app_url(&self.id)),
        }
    }

    pub fn answered(&self, read_only: &ReadOnly, caller: &Caller, links: &Links) -> Result<String> {
        let read_only = read_only.of(
            &self.source,
            &self.type_id,
            self.read_only_reason.as_deref(),
        )?;
        with_properties(
            &self.head(Some(read_only), Some(links), Marks::To(caller)),
            &self.properties,
        )
    }

    pub(crate) fn hydrated(
        &self,
        tx: &Transaction<'_>,
        read_only: &ReadOnly,
        caller: &Caller,
        catalog: &Catalog,
        cursors: &crate::app::query::Secret,
        links: &Links,
    ) -> Result<String> {
        let blocks = edges::hydrate(tx, caller, catalog, cursors, &self.id, Reach::Outbound)?;
        Ok(with_blocks(
            self.answered(read_only, caller, links)?,
            &blocks.text,
        ))
    }

    fn logged(&self) -> Result<String> {
        with_properties(&self.head(None, None, Marks::Logged), &self.properties)
    }

    fn state_named(&self) -> Result<Value> {
        Ok(json!({
            "id": self.id,
            "version": self.version,
            "fingerprint": answered_digest(self.fingerprint.as_ref()),
            "properties": Value::Object(parsed(&self.properties)?),
            "type": self.type_id,
            "tier": self.tier,
            "occurred_at": self.occurred_at,
            "source_id": self.source_id,
        }))
    }

    fn fields(&self) -> ItemFields {
        ItemFields {
            tier: Some(self.tier.clone()),
            occurred_at: Some(self.occurred_at.clone()),
            source_id: self.source_id.clone(),
        }
    }

    pub(crate) fn known_fingerprint(&self) -> Result<Digest> {
        match self.fingerprint {
            Some(digest) => Ok(digest),
            None => self.content_digest(),
        }
    }

    fn content_digest(&self) -> Result<Digest> {
        rows::content_digest(
            &self.type_id,
            &self.tier,
            &self.occurred_at,
            self.source_id.as_deref(),
            &self.properties,
        )
    }
}

impl Snapshot {
    fn answered(&self) -> Result<String> {
        self.printed(Some(answered_digest(self.fingerprint.as_ref())))
    }

    fn archive_line(&self) -> Result<String> {
        self.printed(None)
    }

    fn printed(&self, fingerprint: Option<Option<String>>) -> Result<String> {
        let head = SnapshotHead {
            id: &self.id,
            item_id: &self.item_id,
            version: self.version,
            fingerprint,
            type_id: &self.type_id,
            tier: &self.tier,
            occurred_at: &self.occurred_at,
            source_id: self.source_id.as_deref(),
            writer: self.writer.as_ref(),
            created_at: &self.created_at,
        };
        with_properties(&head, &self.properties)
    }

    fn state_named(&self) -> Result<Value> {
        Ok(json!({
            "id": self.item_id,
            "version": self.version,
            "fingerprint": answered_digest(self.fingerprint.as_ref()),
            "properties": Value::Object(parsed(&self.properties)?),
            "type": self.type_id,
            "tier": self.tier,
            "occurred_at": self.occurred_at,
            "source_id": self.source_id,
        }))
    }

    fn fields(&self) -> ItemFields {
        ItemFields {
            tier: Some(self.tier.clone()),
            occurred_at: Some(self.occurred_at.clone()),
            source_id: self.source_id.clone(),
        }
    }
}

fn not_found() -> Refusal {
    Refusal::new(Code::ItemNotFound, "Item not found")
}

#[derive(Clone, Debug)]
pub enum Door {
    Get(Option<crate::app::query::States>),
    Read,
    Write,
}

impl Door {
    pub(crate) fn in_the_bin(&self) -> Refusal {
        let text = match self {
            Door::Get(_) => "This item is in the trash. Read it with state=trashed, or restore it.",
            Door::Read => "This item is in the trash. Restore it to read this.",
            Door::Write => "This item is in the trash. Restore it to change it.",
        };
        Refusal::new(Code::ItemNotFound, text).with_detail("trashed", true)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Host {
    pub seq: i64,
    pub id: String,
    pub type_id: String,
    pub source: String,
    pub last_activity_at: String,
    pub properties: String,
}

impl Item {
    fn host(self) -> Host {
        Host {
            seq: self.seq,
            id: self.id,
            type_id: self.type_id,
            source: self.source,
            last_activity_at: self.last_activity_at,
            properties: self.properties,
        }
    }
}

/// Row writes use the item's write gate.
pub(crate) fn writable_host(
    unit: &crate::app::unit::Unit<'_, '_>,
    catalog: &Catalog,
    claim: Option<&crate::app::idempotency::Claim>,
    id: &str,
) -> Result<Host> {
    let gate = plan::Gate {
        tx: unit.tx(),
        caller: &unit.caller,
        catalog,
        claim,
        server_own: false,
    };
    Ok(gate.writable_row(id)?.host())
}

pub(crate) fn readable_host(read: &Reader<'_, '_>, id: &str) -> Result<Host> {
    Ok(read.row(id)?.host())
}

pub(crate) fn host_read(read: &Reader<'_, '_>, id: &str) -> Result<Option<Host>> {
    Ok(rows::by_id(read.tx, id)?
        .filter(|row| row.state != "trashed" && read.caller.may_read_type(&row.type_id))
        .map(Item::host))
}

pub(crate) fn host_of(tx: &Transaction<'_>, id: &str) -> Result<Option<Host>> {
    Ok(rows::by_id(tx, id)?.map(Item::host))
}

pub(crate) fn mark_activity(tx: &Transaction<'_>, seq: i64, at: &str) -> Result<()> {
    rows::mark_activity(tx, seq, at)
}

pub(crate) fn note_writer(
    tx: &Transaction<'_>,
    caller: &Caller,
    seq: i64,
    source: &str,
) -> Result<()> {
    if caller.writes_as_source(source) {
        return Ok(());
    }
    rows::others_wrote(tx, seq)
}

pub(crate) fn readable_of(
    tx: &Transaction<'_>,
    caller: &Caller,
    id: &str,
    type_id: &str,
) -> Result<Item> {
    rows::by_id(tx, id)?
        .filter(|row| {
            row.type_id == type_id && row.state != "trashed" && caller.may_read_type(type_id)
        })
        .ok_or_else(not_found)
}

pub(crate) fn newest_of(
    tx: &Transaction<'_>,
    type_id: &str,
    state: &str,
    after: Option<(&str, &str)>,
    limit: i64,
) -> Result<Vec<Item>> {
    rows::newest_of(tx, type_id, state, after, limit)
}

fn link_in<'a>(field: &str, properties: &'a Map<String, Value>) -> Option<&'a str> {
    properties
        .get(field)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
}

const MOST_HOST_NAMES: usize = 1_000;

// Held for one read transaction only: a host renamed later keeps its old name here.
#[derive(Default)]
pub(crate) struct HostNames(RefCell<HashMap<String, String>>);

impl HostNames {
    fn name(
        &self,
        tx: &Transaction<'_>,
        rules: &Rules,
        host: &edges::NamingHost,
    ) -> Result<String> {
        if let Some(name) = self.0.borrow().get(&host.id) {
            return Ok(name.clone());
        }
        let held = rows::properties_of(tx, &host.id)?
            .and_then(|text| parsed(&text).ok())
            .unwrap_or_default();
        let name = rules
            .display_name(&host.type_id, &held)
            .unwrap_or_else(|| UNTITLED.to_string());
        let mut names = self.0.borrow_mut();
        if names.len() == MOST_HOST_NAMES {
            names.clear();
        }
        names.insert(host.id.clone(), name.clone());
        Ok(name)
    }
}

fn name_of(
    tx: &Transaction<'_>,
    catalog: &Catalog,
    row: &Item,
    caller: &Caller,
    hosts: &HostNames,
) -> Result<String> {
    let properties = parsed(&row.properties)?;
    let name = match naming_host(tx, catalog, row, &properties, hosts, &|type_id| {
        caller.may_name_host(type_id)
    })? {
        Some((label, host_name)) => display::part_name(&label, &host_name),
        None => catalog.rules.display_name(&row.type_id, &properties),
    };
    Ok(name.unwrap_or_else(|| UNTITLED.to_string()))
}

pub(crate) fn shown_of(
    tx: &Transaction<'_>,
    catalog: &Catalog,
    row: &Item,
    hosts: &HostNames,
    readable: &dyn Fn(&str) -> bool,
) -> Result<display::ItemDisplay> {
    let rules = &catalog.rules;
    let properties = parsed(&row.properties)?;
    Ok(
        match naming_host(tx, catalog, row, &properties, hosts, readable)? {
            Some((label, host_name)) => display::part_display(
                &properties,
                rules.body_field(&row.type_id),
                &label,
                &host_name,
            ),
            None => rules.display(&row.type_id, &properties),
        },
    )
}

fn naming_host(
    tx: &Transaction<'_>,
    catalog: &Catalog,
    row: &Item,
    properties: &Map<String, Value>,
    hosts: &HostNames,
    readable: &dyn Fn(&str) -> bool,
) -> Result<Option<(String, String)>> {
    let rules = &catalog.rules;
    if display::title_name(properties, rules.title_field(&row.type_id)).is_some() {
        return Ok(None);
    }
    let Some(host) = edges::naming_host(tx, catalog, &row.id, readable)? else {
        return Ok(None);
    };
    if host.in_bin && rules.display_name(&row.type_id, properties).is_some() {
        return Ok(None);
    }
    let name = hosts.name(tx, rules, &host)?;
    Ok(Some((host.label, name)))
}

fn summary_of(
    tx: &Transaction<'_>,
    catalog: &Catalog,
    row: &Item,
    links: &Links,
    caller: &Caller,
    hosts: &HostNames,
) -> Result<Value> {
    Ok(json!({
        "id": row.id,
        "type": row.type_id,
        "version": row.version,
        "name": name_of(tx, catalog, row, caller, hosts)?,
        "source": row.source,
        "created_at": row.created_at,
        "web_url": links.web_url(&row.id),
        "app_url": links.app_url(&row.id),
    }))
}

pub(crate) fn is_system(type_id: &str) -> bool {
    type_id.split('.').next() == Some("system")
}

pub(crate) use marfa_rules::folder::is_hidden;

fn title_key(rules: &Rules, type_id: &str, properties: &Map<String, Value>) -> Option<String> {
    if is_system(type_id) {
        return None;
    }
    properties
        .get(rules.title_property(type_id))
        .and_then(Value::as_str)
        .and_then(names::title_key)
}

fn metadata_text(
    tx: &Transaction<'_>,
    (seq, id): (i64, &str),
    shown: impl Fn(&str) -> bool,
) -> Result<String> {
    let tags = rows::tags(tx, seq)?;
    let mut text = marfa_rules::number::to_vec(&json!({ "item_id": id, "tags": tags }))
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .ok_or_else(|| Refusal::internal("metadata did not print"))?;
    if text.pop() != Some('}') {
        return Err(Refusal::internal("metadata did not print as an object"));
    }
    text.push_str(",\"extensions\":");
    text.push_str(&extensions_text(tx, seq, shown)?);
    text.push('}');
    Ok(text)
}

fn extensions_text(tx: &Transaction<'_>, seq: i64, shown: impl Fn(&str) -> bool) -> Result<String> {
    // Written straight into one text: an item's extensions can come to many times its properties.
    let mut text = String::from("{");
    for (namespace, data) in rows::extensions(tx, seq)? {
        if !shown(&namespace) {
            continue;
        }
        if text.len() > 1 {
            text.push(',');
        }
        text.push_str(&Value::from(namespace).to_string());
        text.push(':');
        text.push_str(&data);
    }
    text.push('}');
    Ok(text)
}

fn extension_documents_text(
    tx: &Transaction<'_>,
    item: &Item,
    shown: impl Fn(&str) -> bool,
) -> Result<String> {
    let mut text = String::from("{\"data\":[");
    let mut comma = "";
    for (namespace, data) in rows::extensions(tx, item.seq)? {
        if shown(&namespace) {
            text.push_str(comma);
            text.push_str(&extension_text(&namespace, Some(&data)));
            comma = ",";
        }
    }
    text.push_str("]}");
    Ok(text)
}

const MAX_EXTENSIONS_BYTES: usize = 16 * 1024 * 1024;

/// The limit is on the answer that lists them all, so many small ones count too.
fn refuse_extensions_past_limit(
    tx: &Transaction<'_>,
    seq: i64,
    namespace: &str,
    text: &str,
) -> Result<()> {
    let entry = |namespace, data: &str| extension_text(namespace, Some(data)).len() + ",".len();
    let empty = "{\"data\":[]}".len() - ",".len();
    let before = empty + rows::extensions_bytes(tx, seq, entry("", ""))?;
    let held = rows::extension(tx, seq, namespace)?;
    let held = held.map_or(0, |data| entry(namespace, &data));
    let after = (before + entry(namespace, text)).saturating_sub(held);
    if after > MAX_EXTENSIONS_BYTES && after > before {
        return Err(Refusal::validation(
            "An item's extensions can come to at most 16 MiB together.",
        )
        .with_detail("limit_bytes", MAX_EXTENSIONS_BYTES));
    }
    Ok(())
}

fn extension_text(namespace: &str, data: Option<&str>) -> String {
    format!(
        "{{\"namespace\":{},\"document\":{},\"revision\":\"{}\"}}",
        Value::from(namespace),
        data.unwrap_or("null"),
        extension_revision(data)
    )
}

const ABSENT_REVISION: &str = "absent";
const REVISION_HEX: usize = 32;

fn extension_revision(data: Option<&str>) -> String {
    use sha2::Digest;
    match data {
        None => ABSENT_REVISION.to_string(),
        Some(text) => {
            hex::encode(sha2::Sha256::digest(text.as_bytes()))[..REVISION_HEX].to_string()
        }
    }
}

pub fn revision_form(text: &str) -> bool {
    text == ABSENT_REVISION
        || text.len() == REVISION_HEX
            && text
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn metadata_for(tx: &Transaction<'_>, item: &Item, caller: &Caller) -> Result<String> {
    metadata_of(tx, item.seq, &item.id, caller)
}

fn metadata_of(tx: &Transaction<'_>, seq: i64, id: &str, caller: &Caller) -> Result<String> {
    metadata_text(tx, (seq, id), |namespace| {
        caller.may_read_extension(namespace)
    })
}

pub(crate) fn row(tx: &Transaction<'_>, id: &str) -> Result<Option<Item>> {
    rows::by_id(tx, id)
}

pub fn count_outside_bin(tx: &Transaction<'_>, type_id: &str, source: &str) -> Result<i64> {
    rows::count_outside_bin(tx, type_id, source)
}

pub fn type_and_source_of(tx: &Transaction<'_>, id: &str) -> Result<Option<(String, String)>> {
    rows::type_and_source_by_id(tx, id)
}

pub fn type_of(tx: &Transaction<'_>, id: &str) -> Result<Option<String>> {
    Ok(rows::type_and_source_by_id(tx, id)?.map(|(type_id, _)| type_id))
}

pub fn live_type_and_source_of(tx: &Transaction<'_>, id: &str) -> Result<Option<(String, String)>> {
    rows::live_type_and_source_by_id(tx, id)
}

pub fn mark_type(tx: &Transaction<'_>, id: &str) -> Result<Option<String>> {
    Ok(rows::by_id(tx, id)?.and_then(|row| row.mark.map(|mark| mark.with_type)))
}

pub fn settings(tx: &Transaction<'_>) -> Result<Vec<Item>> {
    rows::settings(tx)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selected {
    pub id: String,
    pub version: i64,
    pub state: String,
}

pub fn selected(tx: &Transaction<'_>, ids: &[String]) -> Result<Vec<Selected>> {
    rows::selected(tx, ids)
}

pub fn takers_first(tx: &Transaction<'_>, ids: Vec<String>) -> Result<Vec<String>> {
    rows::takers_first(tx, ids)
}

pub fn types_of(tx: &Transaction<'_>, ids: &[String]) -> Result<Vec<String>> {
    rows::types_of(tx, ids)
}

pub fn count_of_type(tx: &Transaction<'_>, type_id: &str) -> Result<i64> {
    rows::count_of_type(tx, type_id)
}

pub fn held_names(tx: &Transaction<'_>, types: &[String], names: &[String]) -> Result<Vec<String>> {
    if types.is_empty() {
        return Ok(Vec::new());
    }
    rows::held_names(tx, types, names)
}

pub fn settle_write(tx: &Transaction<'_>, cache: &ArcSwap<Catalog>) -> Result<()> {
    if !index::any_pending(tx)? {
        return Ok(());
    }
    let catalog = catalog::current(cache, tx, Reading::Pending)?;
    index::settle(tx, &catalog.rules)
}

pub fn reindex_changed(tx: &Transaction<'_>, before: &Rules, after: &Rules) -> Result<()> {
    index::queue_changed(tx, before, after)?;
    addresses::queue_changed(tx, before, after)?;
    reindex_page(tx, after)?;
    sort_keys::drop_undeclared(tx, after)?;
    Ok(())
}

pub fn follow_address_rules(tx: &Transaction<'_>) -> Result<()> {
    addresses::follow_rules(tx)
}

pub fn reindex_page(tx: &Transaction<'_>, rules: &Rules) -> Result<bool> {
    let text = index::reindex_page(tx, rules, index::REINDEX_PAGE)?;
    let addressed = addresses::reindex_page(tx, rules, addresses::REINDEX_PAGE)?;
    Ok(text || addressed)
}

pub fn reindex_queued(tx: &Transaction<'_>) -> Result<bool> {
    Ok(index::queued(tx)? || addresses::queued(tx)?)
}

pub fn rekey_changed(
    tx: &Transaction<'_>,
    before: &Rules,
    after: &Rules,
    types: &[String],
) -> Result<()> {
    for type_id in types {
        if before.title_property(type_id) == after.title_property(type_id) {
            continue;
        }
        for (seq, properties) in rows::of_type(tx, type_id)? {
            let key = title_key(after, type_id, &parsed(&properties)?);
            rows::set_title_key(tx, seq, key.as_deref())?;
        }
    }
    Ok(())
}

pub fn relink_changed(
    tx: &Transaction<'_>,
    before: &Catalog,
    after: &Catalog,
    types: &[String],
) -> Result<()> {
    for type_id in types {
        let field = after.link_field(type_id);
        if before.link_field(type_id) == field {
            continue;
        }
        rows::drop_link_tombstones(tx, type_id)?;
        rows::clear_links(tx, type_id)?;
        let Some(field) = field else {
            continue;
        };
        for (seq, properties) in rows::of_type(tx, type_id)? {
            let properties = parsed(&properties)?;
            let Some(link) = link_in(field, &properties) else {
                continue;
            };
            if rows::set_link(tx, seq, link)? {
                return Err(Refusal::new(
                    Code::LinkTaken,
                    format!("Two items of type \"{type_id}\" hold one value in {field}."),
                )
                .with_detail("type", type_id.as_str())
                .with_detail("field", field));
            }
        }
    }
    Ok(())
}

pub fn drop_tombstones(tx: &Transaction<'_>, type_id: &str) -> Result<()> {
    rows::drop_tombstones(tx, type_id)
}

#[cfg(test)]
mod tests {
    use rusqlite::params;

    use super::*;

    fn held(tx: &Transaction<'_>, id: &str, type_id: &str, properties: &str) {
        tx.execute(
            "INSERT INTO items (id, type, state, tier, source, version, schema_version, \
             occurred_at, created_at, updated_at, last_activity_at, properties) \
             VALUES (?1, ?2, 'active', 'library', 'test', 1, 1, '2026-01-01T00:00:00.000Z', \
             '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z', \
             '2026-01-01T00:00:00.000Z', CAST(?3 AS BLOB))",
            params![id, type_id, properties],
        )
        .unwrap();
    }

    fn linked(tx: &Transaction<'_>, at: u32, from: &str, to: &str, edge_type: &str) {
        tx.execute(
            "INSERT INTO edges (id, from_id, to_id, edge_type, properties, version, \
             created_at, updated_at) VALUES (?1, ?2, ?3, ?4, jsonb('{}'), 1, ?5, ?5)",
            params![
                format!("edge-{at}"),
                from,
                to,
                edge_type,
                format!("2026-01-01T00:00:{at:02}.000Z")
            ],
        )
        .unwrap();
    }

    fn name(tx: &Transaction<'_>, id: &str, hosts: &HostNames, unread: &str) -> Option<String> {
        let row = rows::by_id(tx, id).unwrap().unwrap();
        shown_of(tx, &Catalog::shipped(), &row, hosts, &|type_id| {
            type_id != unread
        })
        .unwrap()
        .name
    }

    fn renamed(tx: &Transaction<'_>, id: &str, properties: &str) {
        tx.execute(
            "UPDATE items SET properties = CAST(?2 AS BLOB) WHERE id = ?1",
            params![id, properties],
        )
        .unwrap();
    }

    #[test]
    fn a_part_is_named_by_reading_only_its_oldest_host_the_caller_reads() {
        let mut db = Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&db).unwrap();
        let tx = db.transaction().unwrap();
        for (id, type_id) in [
            ("linked", "core.note"),
            ("unread", "core.task"),
            ("host", "core.note"),
            ("later", "core.note"),
        ] {
            held(&tx, id, type_id, &format!(r#"{{"title":"{id}"}}"#));
        }
        held(&tx, "part", "core.note", r#"{"body":"Its own"}"#);
        linked(&tx, 1, "part", "linked", "references");
        linked(&tx, 2, "part", "unread", "comments-on");
        linked(&tx, 3, "part", "host", "excerpt-of");
        linked(&tx, 4, "part", "later", "comments-on");
        let hosts = HostNames::default();
        let named = name(&tx, "part", &hosts, "core.task");
        assert_eq!(named.as_deref(), Some("Excerpt From host"));
        let read: Vec<String> = hosts.0.borrow().keys().cloned().collect();
        assert_eq!(read, ["host"]);
    }

    #[test]
    fn a_host_is_read_once_for_every_part_a_transaction_names() {
        let mut db = Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&db).unwrap();
        let tx = db.transaction().unwrap();
        held(&tx, "host", "core.note", r#"{"title":"Plan"}"#);
        for (at, part) in [(1, "first"), (2, "second")] {
            held(&tx, part, "core.note", r#"{"body":"Its own"}"#);
            linked(&tx, at, part, "host", "comments-on");
        }
        let hosts = HostNames::default();
        assert_eq!(
            name(&tx, "first", &hosts, "").as_deref(),
            Some("Comment On Plan")
        );
        renamed(&tx, "host", r#"{"title":"Moved"}"#);
        assert_eq!(
            name(&tx, "second", &hosts, "").as_deref(),
            Some("Comment On Plan")
        );
        assert_eq!(
            name(&tx, "second", &hosts, "core.note").as_deref(),
            Some("Its own"),
            "a held name reaches no caller that may not read the host"
        );
        assert_eq!(
            name(&tx, "second", &HostNames::default(), "").as_deref(),
            Some("Comment On Moved"),
            "a name outlives its transaction"
        );
    }
}
