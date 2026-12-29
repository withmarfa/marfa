//! Each read runs in one transaction: it authorizes and hydrates from the same snapshot, so
//! nothing it answers is newer than what it judged. An answer in slices is one read for each.

use std::cmp;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use marfa_rules::names;
use rusqlite::Transaction;
use serde_json::{Value, json};

use super::plan::{self, Act, Asked, Gate};
use super::{
    Door, HostNames, Item, Keys, Writer, addresses, check_links, extension_documents_text,
    extension_text, extensions_text, metadata_for, metadata_of, name_of, not_found, rows, shown_of,
    summary_of, with_blocks,
};
use crate::app::App;
use crate::app::access::reach::Demand;
use crate::app::access::{Caller, Level, Permission};
use crate::app::answers::{Firsts, Page, Slice, Sliced, sliced};
use crate::app::blobs::Hash;
use crate::app::catalog::{self, Catalog, Snapshot};
use crate::app::clock::Stamp;
use crate::app::connectors::{ReadOnly, read_only};
use crate::app::edges::{self, Reach};
use crate::app::enrichment::{self, Outlook};
use crate::app::faults::{Faults, HOLD_READ_HYDRATION, HOLD_READ_SNAPSHOT};
use crate::app::housekeeping::DAY_MS;
use crate::app::query::{self, Secret, States, bad_cursor, judge_type};
use crate::app::refusal::{Code, Refusal, Result};
use crate::settings::registry::TRASH_RETENTION_DAYS;

const TITLES_PER_NAME: i64 = 20;
const HOLDERS_PER_HASH: i64 = 20;
const ADDRESSED_PER_ADDRESS: usize = 20;
const FIRST_PAGE: i64 = 50;
const MAX_TAKES: usize = 100;
const MAX_NEIGHBORS: usize = 100;
const WALK_BATCH: i64 = 200;

pub(crate) struct Reader<'a, 'c> {
    pub tx: &'a Transaction<'c>,
    pub caller: Caller,
    pub at: String,
    pub catalog: Arc<Catalog>,
    pub read_only: ReadOnly,
    pub cursors: Secret,
    pub links: crate::app::item_links::Links,
    host_names: HostNames,
    faults: &'a Faults,
    certified: bool,
}

pub(crate) async fn reading<T, F>(app: &App, caller: &Caller, job: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce(&Reader<'_, '_>) -> Result<T> + Send + 'static,
{
    let demand = Demand::pending();
    let held = demand.is_some();
    read_in(app, caller, demand, held, false, job).await
}

pub(crate) async fn reading_background<T, F>(app: &App, caller: &Caller, job: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce(&Reader<'_, '_>) -> Result<T> + Send + 'static,
{
    read_in(app, caller, None, false, true, job).await
}

pub(crate) async fn reading_under<T, F>(
    app: &App,
    caller: &Caller,
    demand: Option<Demand>,
    job: F,
) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce(&Reader<'_, '_>) -> Result<T> + Send + 'static,
{
    read_in(app, caller, demand, false, false, job).await
}

async fn read_in<T, F>(
    app: &App,
    caller: &Caller,
    demand: Option<Demand>,
    held: bool,
    background: bool,
    job: F,
) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce(&Reader<'_, '_>) -> Result<T> + Send + 'static,
{
    let caller = caller.clone();
    let cache = app.catalog_handle();
    let marked = app.read_only_handle();
    let clock = app.clock.clone();
    let faults = app.faults.clone();
    let cursors = app.cursor_secret.clone();
    let links = app.item_links();
    let read = move |tx: &rusqlite::Transaction<'_>| {
        let at = clock.stamp();
        let caller = caller.current(tx, &at)?;
        if let Some(demand) = &demand {
            demand.verify(tx, &caller)?;
            if held {
                faults.hold_blocking(HOLD_READ_SNAPSHOT);
            }
        }
        let catalog = catalog::current(&cache, tx, Snapshot::Committed)?;
        let read_only = read_only::current(&marked, tx, &at, Snapshot::Committed)?;
        job(&Reader {
            tx,
            caller,
            at,
            catalog,
            read_only,
            cursors,
            links,
            host_names: HostNames::default(),
            faults: &faults,
            certified: demand.is_some(),
        })
    };
    if background {
        app.db.read_background(read).await
    } else {
        app.db.read(read).await
    }
}

impl<'a, 'c> Reader<'a, 'c> {
    fn lists(&self, row: &Item) -> Result<bool> {
        Ok(self
            .caller
            .levers()?
            .lists(&self.catalog.rules, &row.type_id, &row.source))
    }

    pub(super) fn row(&self, id: &str) -> Result<Item> {
        self.row_in(id, None, &Door::Read)
    }

    fn row_in(&self, id: &str, states: Option<&States>, door: &Door) -> Result<Item> {
        self.caller.require_reach()?;
        let row = rows::by_id(self.tx, id)?
            .filter(|row| self.caller.may_read_item(&row.type_id, &row.source))
            .ok_or_else(not_found)?;
        let reached = match states {
            None => row.state != "trashed",
            Some(States::Every) => true,
            Some(States::Named(named)) => named.contains(&row.state),
        };
        if reached {
            Ok(row)
        } else if row.state == "trashed" {
            Err(door.in_the_bin())
        } else {
            Err(not_found())
        }
    }

    pub(crate) fn hydrating(&self) {
        self.faults.hold_blocking(HOLD_READ_HYDRATION);
    }

    pub(crate) fn as_caller(&self, caller: Caller) -> Reader<'a, 'c> {
        Reader {
            tx: self.tx,
            caller,
            at: self.at.clone(),
            catalog: self.catalog.clone(),
            read_only: self.read_only.clone(),
            cursors: self.cursors.clone(),
            links: self.links.clone(),
            host_names: HostNames::default(),
            faults: self.faults,
            certified: false,
        }
    }

    pub(crate) fn faults(&self) -> &Faults {
        self.faults
    }

    // Use the same reach as a version snapshot.
    fn with_writer(&self, mut text: String, row: &Item) -> Result<String> {
        if !self.caller.may_read_item(&row.type_id, &row.source) {
            return Ok(text);
        }
        let writer = rows::current_writer(self.tx, row.seq)?;
        let printed = |writer: &Option<Writer>| {
            marfa_rules::number::to_vec(writer)
                .ok()
                .and_then(|bytes| String::from_utf8(bytes).ok())
                .ok_or_else(|| Refusal::internal("a writer did not print"))
        };
        text.pop();
        text.push_str(&format!(
            ",\"writer\":{},\"state_writer\":{}}}",
            printed(&writer)?,
            printed(&row.state_writer)?
        ));
        Ok(text)
    }

    fn with_display(&self, mut text: String, row: &Item) -> Result<String> {
        let shown = shown_of(self.tx, &self.catalog, row, &self.host_names, &|type_id| {
            self.caller.may_name_host(type_id)
        })?;
        let display = json!({ "name": shown.name, "preview": shown.preview });
        text.pop();
        text.push_str(&format!(",\"display\":{display}}}"));
        Ok(text)
    }

    fn history_page(&self, row: &Item, after: i64, limit: i64) -> Result<String> {
        let mut page = Page::new(limit);
        let mut last = after;
        rows::snapshots_after(self.tx, row.seq, after, |snapshot| {
            if !self.caller.may_read_item(&snapshot.type_id, &row.source) {
                return Ok(true);
            }
            if page.is_full() {
                return Ok(false);
            }
            page.push_text(snapshot.answered()?);
            last = snapshot.version;
            Ok(true)
        })?;
        let next = page
            .more
            .then(|| self.cursors.issue(VERSIONS, &Value::from(last)))
            .transpose()?;
        Ok(page.answered(next))
    }
}

const VERSIONS: &str = "versions";

fn version_at(cursors: &Secret, cursor: &str) -> Result<i64> {
    cursors
        .open(VERSIONS, cursor)?
        .as_i64()
        .filter(|version| *version >= 0)
        .ok_or_else(bad_cursor)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Detail {
    pub versions: bool,
    pub backrefs: bool,
    pub neighbors: bool,
    pub writer: bool,
    pub reading: bool,
    pub display: bool,
}

#[derive(Default)]
struct Neighbors {
    far_ends: Vec<String>,
    at: usize,
    held: usize,
    omitted: usize,
    truncated: bool,
}

impl Neighbors {
    fn fill(&mut self, read: &Reader<'_, '_>, slice: &mut Slice, display: bool) -> Result<bool> {
        if slice.is_first {
            slice.text.push_str(",\"neighbors\":[");
        }
        while let Some(id) = self.far_ends.get(self.at) {
            if slice.is_full() {
                return Ok(false);
            }
            self.at += 1;
            let Some(row) = rows::by_id(read.tx, id)?
                .filter(|row| row.state != "trashed" && !super::is_hidden(&row.type_id))
            else {
                continue;
            };
            if !read.caller.may_read_type(&row.type_id) {
                self.omitted += 1;
                continue;
            }
            if self.held == MAX_NEIGHBORS {
                self.truncated = true;
                continue;
            }
            let listed = if read.certified {
                format!(",\"listed\":{}", read.lists(&row)?)
            } else {
                String::new()
            };
            let mut item = row.answered(&read.read_only, &read.caller, &read.links)?;
            if display {
                item = read.with_display(item, &row)?;
            }
            slice.record(
                self.held,
                &format!(
                    "{{\"item\":{item},\"metadata\":{}{listed}}}",
                    metadata_for(read.tx, &row, &read.caller)?
                ),
            );
            self.held += 1;
        }
        slice.text.push_str(&format!(
            "],\"neighbors_omitted\":{},\"neighbors_truncated\":{}",
            self.omitted, self.truncated
        ));
        Ok(true)
    }
}

/// What the answer to a read of one item holds before its neighbors, and after them.
struct Around {
    head: String,
    tail: String,
    far_ends: Vec<String>,
}

fn around(
    read: &Reader<'_, '_>,
    row: &Item,
    include: Detail,
    outlook: Option<&Outlook>,
) -> Result<Around> {
    let versions = if include.versions {
        format!(",\"versions\":{}", read.history_page(row, 0, FIRST_PAGE)?)
    } else {
        String::new()
    };
    let outbound = edges::hydrate(
        read.tx,
        &read.caller,
        &read.catalog,
        &read.cursors,
        &row.id,
        Reach::Outbound,
    )?;
    let mut far_ends = outbound.far_ends;
    let backrefs = if include.backrefs {
        let inbound = edges::hydrate(
            read.tx,
            &read.caller,
            &read.catalog,
            &read.cursors,
            &row.id,
            Reach::Inbound,
        )?;
        for id in inbound.far_ends {
            if !far_ends.contains(&id) {
                far_ends.push(id);
            }
        }
        format!(",\"backrefs\":{}", inbound.text)
    } else {
        String::new()
    };
    let listed = if read.certified {
        format!(",\"listed\":{}", read.lists(row)?)
    } else {
        String::new()
    };
    let mut item = with_blocks(
        row.answered(&read.read_only, &read.caller, &read.links)?,
        &outbound.text,
    );
    if include.writer {
        item = read.with_writer(item, row)?;
    }
    if include.display {
        item = read.with_display(item, row)?;
    }
    let became = match outlook {
        Some(outlook) => enrichment::reading_of(read.tx, &read.catalog, row, outlook)?,
        None => None,
    };
    let became = became.map_or_else(String::new, |became| format!(",\"reading\":{became}"));
    Ok(Around {
        head: format!(
            "{{\"item\":{item},\"metadata\":{}{listed}{versions}{backrefs}",
            metadata_for(read.tx, row, &read.caller)?
        ),
        tail: format!("{became}}}"),
        far_ends,
    })
}

pub async fn detail(
    app: &Arc<App>,
    caller: &Caller,
    id: String,
    include: Detail,
    door: Door,
) -> Result<Sliced> {
    let outlook = include.reading.then(|| Outlook::of(app));
    let mut neighbors = Neighbors::default();
    let mut tail = String::new();
    sliced(app, caller, move |read, slice| {
        if slice.is_first {
            let states = match &door {
                Door::Get(states) => states.as_ref(),
                _ => None,
            };
            let row = read.row_in(&id, states, &door)?;
            read.hydrating();
            let around = around(read, &row, include, outlook.as_ref())?;
            slice.text = around.head;
            tail = around.tail;
            neighbors.far_ends = around.far_ends;
        }
        if include.neighbors && !neighbors.fill(read, slice, include.display)? {
            return Ok(false);
        }
        slice.text.push_str(&tail);
        Ok(true)
    })
    .await
}

pub async fn history(
    app: &App,
    caller: &Caller,
    id: String,
    limit: i64,
    cursor: Option<String>,
) -> Result<String> {
    reading(app, caller, move |read| {
        let row = read.row(&id)?;
        read.hydrating();
        let after = match cursor.as_deref() {
            Some(cursor) => version_at(&read.cursors, cursor)?,
            None => 0,
        };
        read.history_page(&row, after, limit)
    })
    .await
}

pub async fn snapshot_at(
    app: &App,
    caller: &Caller,
    id: String,
    version: i64,
) -> Result<Option<String>> {
    reading(app, caller, move |read| {
        let row = read.row(&id)?;
        rows::snapshot_at(read.tx, row.seq, version)?
            .filter(|snapshot| read.caller.may_read_item(&snapshot.type_id, &row.source))
            .map(|snapshot| snapshot.answered())
            .transpose()
    })
    .await
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Many {
    pub metadata: bool,
    pub tags: bool,
    pub extensions: bool,
    pub edges: bool,
    pub hidden: bool,
    pub writer: bool,
    pub reading: bool,
    pub display: bool,
}

fn answered(read: &Reader<'_, '_>, row: &Item, include: &Many) -> Result<String> {
    let text = if include.edges {
        row.hydrated(
            read.tx,
            &read.read_only,
            &read.caller,
            &read.catalog,
            &read.cursors,
            &read.links,
        )?
    } else {
        row.answered(&read.read_only, &read.caller, &read.links)?
    };
    if include.display {
        return read.with_display(text, row);
    }
    Ok(text)
}

struct Got {
    ids: Vec<String>,
    at: usize,
    seen: HashSet<String>,
    include: Many,
    outlook: Option<Outlook>,
    held: Vec<String>,
    listed: Vec<bool>,
    /// How many of `held` have their metadata answered; `None` while items are left.
    described: Option<usize>,
}

impl Got {
    fn record(&self, read: &Reader<'_, '_>, row: &Item) -> Result<String> {
        let mut text = answered(read, row, &self.include)?;
        text.pop();
        if self.include.extensions {
            let held = extensions_text(read.tx, row.seq, |name| {
                read.caller.may_read_extension(name)
            })?;
            text.push_str(&format!(",\"extensions\":{held}"));
        }
        if let Some(outlook) = &self.outlook
            && let Some(became) = enrichment::reading_of(read.tx, &read.catalog, row, outlook)?
        {
            text.push_str(&format!(",\"reading\":{became}"));
        }
        if self.include.tags {
            let tags = json!(rows::tags(read.tx, row.seq)?);
            text.push_str(&format!(",\"tags\":{tags}"));
        }
        text.push('}');
        if self.include.writer {
            text = read.with_writer(text, row)?;
        }
        Ok(text)
    }

    fn items(&mut self, read: &Reader<'_, '_>, slice: &mut Slice) -> Result<bool> {
        while let Some(id) = self.ids.get(self.at) {
            if slice.is_full() {
                return Ok(false);
            }
            self.at += 1;
            if !self.seen.insert(id.clone()) {
                continue;
            }
            let Some(row) = rows::by_id(read.tx, id)? else {
                continue;
            };
            if row.state == "trashed"
                || (!self.include.hidden && super::is_hidden(&row.type_id))
                || !read.caller.may_read_item(&row.type_id, &row.source)
            {
                continue;
            }
            slice.record(self.held.len(), &self.record(read, &row)?);
            if read.certified {
                self.listed.push(read.lists(&row)?);
            }
            self.held.push(row.id);
        }
        Ok(true)
    }

    fn fill(&mut self, read: &Reader<'_, '_>, slice: &mut Slice) -> Result<bool> {
        if slice.is_first {
            read.caller.require_reach()?;
            read.hydrating();
            slice.text.push_str("{\"data\":[");
        }
        if self.described.is_none() {
            if !self.items(read, slice)? {
                return Ok(false);
            }
            slice.text.push(']');
            if self.include.metadata {
                slice.text.push_str(",\"metadata\":[");
            }
            self.described = Some(0);
        }
        if self.include.metadata {
            let mut at = self.described.unwrap_or_default();
            while let Some(id) = self.held.get(at) {
                if slice.is_full() {
                    self.described = Some(at);
                    return Ok(false);
                }
                // Looked up again, since an item purged and restored since has another `seq`.
                let (seq, _, _) = rows::seq_type_and_source_by_id(read.tx, id)?
                    .filter(|(_, type_id, source)| read.caller.may_read_item(type_id, source))
                    .ok_or_else(not_found)?;
                slice.record(at, &metadata_of(read.tx, seq, id, &read.caller)?);
                at += 1;
            }
            slice.text.push(']');
        }
        if read.certified {
            slice
                .text
                .push_str(&format!(",\"listed\":{}", json!(self.listed)));
        }
        slice.text.push('}');
        Ok(true)
    }
}

pub async fn bulk_get(
    app: &Arc<App>,
    caller: &Caller,
    ids: Vec<String>,
    include: Many,
) -> Result<Sliced> {
    let mut got = Got {
        outlook: include.reading.then(|| Outlook::of(app)),
        ids,
        include,
        at: 0,
        seen: HashSet::new(),
        held: Vec::new(),
        listed: Vec::new(),
        described: None,
    };
    sliced(app, caller, move |read, slice| got.fill(read, slice)).await
}

pub(crate) fn listed_row(
    read: &Reader<'_, '_>,
    seq: i64,
    include: &Many,
) -> Result<(String, Option<String>)> {
    let row = rows::by_seq(read.tx, seq)?
        .ok_or_else(|| Refusal::internal("a listed item did not read"))?;
    let mut text = answered(read, &row, include)?;
    if include.extensions {
        let held = extensions_text(read.tx, row.seq, |name| {
            read.caller.may_read_extension(name)
        })?;
        text.pop();
        text.push_str(&format!(",\"extensions\":{held}}}"));
    }
    let metadata = include
        .metadata
        .then(|| metadata_for(read.tx, &row, &read.caller))
        .transpose()?;
    Ok((text, metadata))
}

pub(crate) fn listed(read: &Reader<'_, '_>, seq: i64, include: &Many) -> Result<String> {
    let (item, metadata) = listed_row(read, seq, include)?;
    Ok(match metadata {
        Some(metadata) if read.certified => {
            format!("{{\"item\":{item},\"metadata\":{metadata},\"listed\":true}}")
        }
        Some(metadata) => format!("{{\"item\":{item},\"metadata\":{metadata}}}"),
        None => item,
    })
}

fn listable(read: &Reader<'_, '_>) -> Result<query::Reach> {
    Ok(query::Reach::of_own(read)?.narrowed(|type_id| !super::is_hidden(type_id)))
}

fn title_text<'a>(
    rules: &marfa_rules::catalog::Catalog,
    type_id: &str,
    properties: &'a serde_json::Map<String, Value>,
) -> Option<&'a str> {
    properties
        .get(rules.title_property(type_id))
        .and_then(Value::as_str)
}

pub async fn titles(app: &Arc<App>, caller: &Caller, names: Vec<String>) -> Result<Sliced> {
    let mut at = 0;
    sliced(app, caller, move |read, slice| {
        let reach = listable(read)?;
        let rules = &read.catalog.rules;
        let mut lookup = (!reach.is_empty())
            .then(|| rows::Titles::new(read.tx, &reach, TITLES_PER_NAME + 1))
            .transpose()?;
        if slice.is_first {
            slice.text.push_str("{\"data\":[");
        }
        while let Some(name) = names.get(at) {
            if slice.is_full() {
                return Ok(false);
            }
            let mut found = Vec::new();
            let mut more = false;
            if let (Some(key), Some(lookup)) = (names::title_key(name), lookup.as_mut()) {
                let mut rows = lookup.of(&key)?;
                more = rows.len() as i64 > TITLES_PER_NAME;
                rows.truncate(TITLES_PER_NAME as usize);
                for row in rows {
                    let properties = super::parsed(&row.properties)?;
                    found.push(json!({
                        "id": row.id,
                        "type": row.type_id,
                        "title": title_text(rules, &row.type_id, &properties),
                        "has_blob": row.has_blob,
                    }));
                }
            }
            let entry = json!({ "name": name, "items": found, "more": more });
            slice.record(at, &entry.to_string());
            at += 1;
        }
        slice.text.push_str("]}");
        Ok(true)
    })
    .await
}

pub async fn holders(app: &Arc<App>, caller: &Caller, hashes: Vec<Hash>) -> Result<Sliced> {
    let mut at = 0;
    sliced(app, caller, move |read, slice| {
        let reach = listable(read)?;
        let rules = &read.catalog.rules;
        let mut lookup = (!reach.is_empty())
            .then(|| rows::Holders::new(read.tx, &reach, HOLDERS_PER_HASH + 1))
            .transpose()?;
        let mut answered: HashMap<&str, String> = HashMap::new();
        if slice.is_first {
            slice.text.push_str("{\"data\":[");
        }
        while let Some(hash) = hashes.get(at) {
            if slice.is_full() {
                return Ok(false);
            }
            if let Some(held) = answered.get(hash.as_str()) {
                slice.record(at, held);
                at += 1;
                continue;
            }
            let mut found = Vec::new();
            let mut more = false;
            if let Some(lookup) = lookup.as_mut() {
                let mut rows = lookup.of(hash.as_str())?;
                more = rows.len() as i64 > HOLDERS_PER_HASH;
                rows.truncate(HOLDERS_PER_HASH as usize);
                for row in rows {
                    let properties = super::parsed(&lookup.properties(row.seq)?)?;
                    found.push(json!({
                        "id": row.id,
                        "type": row.type_id,
                        "title": title_text(rules, &row.type_id, &properties),
                    }));
                }
            }
            let entry = json!({ "hash": hash.as_str(), "items": found, "more": more }).to_string();
            slice.record(at, &entry);
            answered.insert(hash.as_str(), entry);
            at += 1;
        }
        slice.text.push_str("]}");
        Ok(true)
    })
    .await
}

#[derive(Clone, Debug)]
pub struct Address {
    pub sent: String,
    pub normalized: String,
}

#[derive(Clone, Debug)]
pub struct AddressQuery {
    pub addresses: Vec<Address>,
    pub states: Vec<String>,
    pub fields: Option<Vec<String>>,
    pub types: Option<Vec<String>>,
    pub hidden: bool,
}

fn addressed(
    read: &Reader<'_, '_>,
    address: &Address,
    (held, more): (&[addresses::Found], bool),
    whole: bool,
) -> Result<String> {
    let mut properties = read
        .tx
        .prepare_cached("SELECT json(properties) FROM items WHERE seq = ?1")?;
    let mut items = Vec::with_capacity(held.len());
    for item in held {
        if whole {
            let row = rows::by_id(read.tx, &item.id)?.ok_or_else(not_found)?;
            let mut text = row.answered(&read.read_only, &read.caller, &read.links)?;
            text.pop();
            items.push(format!("{text},\"fields\":{}}}", json!(item.fields)));
            continue;
        }
        let text: String = properties.query_row([item.seq], |row| row.get(0))?;
        let parsed = super::parsed(&text)?;
        items.push(
            json!({
                "id": item.id,
                "type": item.type_id,
                "title": title_text(&read.catalog.rules, &item.type_id, &parsed),
                "state": item.state,
                "fields": item.fields,
            })
            .to_string(),
        );
    }
    Ok(format!(
        "{{\"address\":{},\"normalized\":{},\"items\":[{}],\"more\":{more}}}",
        json!(address.sent),
        json!(address.normalized),
        items.join(",")
    ))
}

pub async fn find_by_address(
    app: &Arc<App>,
    caller: &Caller,
    query: AddressQuery,
    whole: bool,
) -> Result<Sliced> {
    let mut at = 0;
    sliced(app, caller, move |read, slice| {
        let rules = &read.catalog.rules;
        let reach = query::Reach::of_own(read)?;
        for entry in query.types.iter().flatten() {
            query::judge_type_within(read, entry, &|type_id| read.caller.reads_mapped(type_id))?;
        }
        let reach = reach.narrowed(|type_id| {
            (query.hidden || !super::is_hidden(type_id))
                && query.types.as_ref().is_none_or(|types| {
                    types
                        .iter()
                        .any(|declared| rules.matches(declared, type_id))
                })
        });
        let mut wanted: Vec<String> = query
            .addresses
            .iter()
            .skip(at)
            .map(|address| address.normalized.clone())
            .collect();
        wanted.sort();
        wanted.dedup();
        let found = if reach.is_empty() {
            HashMap::new()
        } else {
            let wanting = addresses::Wanted {
                states: &query.states,
                fields: query.fields.as_deref(),
            };
            addresses::lookup(
                read.tx,
                rules,
                &reach,
                &wanting,
                &wanted,
                ADDRESSED_PER_ADDRESS,
            )?
        };
        if slice.is_first {
            slice.text.push_str("{\"data\":[");
        }
        while let Some(address) = query.addresses.get(at) {
            if slice.is_full() {
                return Ok(false);
            }
            let held = found
                .get(&address.normalized)
                .map_or((&[][..], false), |(held, more)| (held.as_slice(), *more));
            slice.record(at, &addressed(read, address, held, whole)?);
            at += 1;
        }
        slice.text.push_str("]}");
        Ok(true)
    })
    .await
}

#[derive(Clone, Debug)]
pub struct Caption {
    pub name: String,
    pub preview: Option<String>,
}

/// Captions and host-derived names include only types the caller may read.
pub async fn captions(
    app: &App,
    caller: &Caller,
    ids: Vec<String>,
) -> Result<HashMap<String, Caption>> {
    reading(app, caller, move |read| {
        let mut found = HashMap::new();
        for id in ids {
            let Some(row) = rows::by_id(read.tx, &id)? else {
                continue;
            };
            if super::is_hidden(&row.type_id) || !read.caller.may_read_type(&row.type_id) {
                continue;
            }
            let shown =
                super::shown_of(read.tx, &read.catalog, &row, &read.host_names, &|type_id| {
                    read.caller.may_read_type(type_id)
                })?;
            found.insert(
                id,
                Caption {
                    name: shown.name.unwrap_or_else(|| super::UNTITLED.to_string()),
                    preview: shown.preview,
                },
            );
        }
        Ok(found)
    })
    .await
}

/// The most carried first, then by tag.
pub(crate) type TagPlace = (cmp::Reverse<i64>, String);

/// The tags after `after`, at most `most` of them and as many as a page holds.
pub(crate) fn first_tags(
    read: &Reader<'_, '_>,
    after: Option<&TagPlace>,
    most: usize,
) -> Result<Firsts<TagPlace>> {
    let rules = &read.catalog.rules;
    let levers = read.caller.levers()?;
    let mut first = Firsts::new(most);
    let mut offer = |tag: String, count: i64| -> Result<()> {
        let place = (cmp::Reverse(count), tag);
        if after.is_none_or(|after| *after < place) {
            first.offer(place, |(cmp::Reverse(count), tag)| {
                let tag = Value::from(tag.as_str());
                Ok(format!("{{\"tag\":{tag},\"count\":{count}}}"))
            })?;
        }
        Ok(())
    };
    let mut held: Option<(String, i64)> = None;
    rows::active_tags(read.tx, |tag, type_id, source, count| {
        if super::is_hidden(type_id)
            || !read.caller.may_read_type(type_id)
            || !levers.lists(rules, type_id, source)
        {
            return Ok(());
        }
        match &mut held {
            Some((last, total)) if last == tag => *total += count,
            _ => {
                if let Some((tag, count)) = held.replace((tag.to_string(), count)) {
                    offer(tag, count)?;
                }
            }
        }
        Ok(())
    })?;
    if let Some((tag, count)) = held {
        offer(tag, count)?;
    }
    Ok(first)
}

const TAGS: &str = "tags";

pub async fn tag_counts(app: &App, caller: &Caller, cursor: Option<String>) -> Result<String> {
    reading(app, caller, move |read| {
        read.caller.require_reach()?;
        let after = cursor
            .map(|cursor| {
                let (count, tag) = read.cursors.open_at(TAGS, &cursor)?;
                let count = count.parse().map_err(|_| bad_cursor())?;
                Ok::<TagPlace, Refusal>((cmp::Reverse(count), tag))
            })
            .transpose()?;
        let first = first_tags(read, after.as_ref(), usize::MAX)?;
        let more = first.left_out > 0;
        let (mut page, mut last) = (Page::new(i64::MAX), None);
        for (place, text) in first.in_order() {
            page.push_text(text);
            last = Some(place);
        }
        let next = last
            .filter(|_| more)
            .map(|(count, tag)| read.cursors.issue_at(TAGS, &count.0.to_string(), &tag))
            .transpose()?;
        Ok(page.answered(next))
    })
    .await
}

pub async fn extensions(app: &App, caller: &Caller, id: String) -> Result<String> {
    reading(app, caller, move |read| {
        let row = read.row(&id)?;
        read.hydrating();
        extension_documents_text(read.tx, &row, |name| read.caller.may_read_extension(name))
    })
    .await
}

pub async fn extension(
    app: &App,
    caller: &Caller,
    id: String,
    namespace: String,
) -> Result<String> {
    reading(app, caller, move |read| {
        let row = read.row(&id)?;
        read.caller.require_extension(&namespace, Level::Read)?;
        read.hydrating();
        let data = rows::extension(read.tx, row.seq, &namespace)?;
        Ok(extension_text(&namespace, data.as_deref()))
    })
    .await
}

pub async fn trash_preview(app: &App, caller: &Caller, ids: Vec<String>) -> Result<String> {
    reading(app, caller, move |read| {
        let gate = Gate {
            tx: read.tx,
            caller: &read.caller,
            catalog: &read.catalog,
            claim: None,
            server_own: false,
        };
        let asked: Vec<Asked> = ids.into_iter().map(|id| Asked::of(id, None)).collect();
        let plan = plan::plan(&gate, Act::Bin, &asked)?;
        let shown: HashMap<&str, &Item> = plan
            .moving
            .iter()
            .map(|moving| &moving.item)
            .filter(|item| read.caller.may_read_item(&item.type_id, &item.source))
            .map(|item| (item.id.as_str(), item))
            .collect();
        let fingerprint = |item: &Item| {
            let reads = read.caller.may_read_item(&item.type_id, &item.source);
            super::answered_digest(item.fingerprint.as_ref().filter(|_| reads))
        };
        let items: Vec<Value> = plan
            .named
            .iter()
            .map(|item| {
                let beneath: Vec<&Item> = plan
                    .beneath
                    .get(&item.id)
                    .into_iter()
                    .flatten()
                    .filter_map(|id| shown.get(id.as_str()).copied())
                    .collect();
                let mut entry = json!({
                    "id": item.id,
                    "type": item.type_id,
                    "version": item.version,
                    "fingerprint": fingerprint(item),
                    "takes": beneath
                        .iter()
                        .take(MAX_TAKES)
                        .map(|row| {
                            json!({
                                "id": row.id,
                                "type": row.type_id,
                                "version": row.version,
                                "fingerprint": fingerprint(row),
                            })
                        })
                        .collect::<Vec<Value>>(),
                    "count": beneath.len() + 1,
                });
                if beneath.len() > MAX_TAKES {
                    entry["truncated"] = Value::Bool(true);
                }
                entry
            })
            .collect();
        Ok(json!({ "items": items, "count": shown.len(), "digest": plan.digest }).to_string())
    })
    .await
}

#[derive(Clone, Debug)]
pub struct Listing {
    pub type_id: Option<String>,
    pub ids: Option<BTreeSet<String>>,
    pub q: String,
    pub limit: i64,
    pub cursor: Option<String>,
}

fn batch_size(limit: i64, passes_over: bool) -> i64 {
    if passes_over { WALK_BATCH } else { limit + 1 }
}

impl<'a, 'c> Reader<'a, 'c> {
    /// A name exists only once worked out from the row, so a search walks the rows.
    fn named_page<T>(
        &self,
        listing: Listing,
        trashed: bool,
        shown: impl Fn(&Item) -> Result<T>,
    ) -> Result<(Vec<T>, Option<String>)> {
        let q = listing.q.trim().to_lowercase();
        let named = json!(["summaries", listing.type_id, q, trashed]);
        let scope = match &listing.ids {
            Some(ids) => json!([named, ids]).to_string(),
            None => named.to_string(),
        };
        let mut after = listing
            .cursor
            .as_deref()
            .map(|cursor| self.cursors.open_at(&scope, cursor))
            .transpose()?;
        // The bin lists what the caller may purge, which takes write on the type.
        let (selects, every): (fn(&Caller, &str) -> bool, bool) = if trashed {
            (Caller::may_write_type, self.caller.may_write_every_type())
        } else {
            (Caller::may_read_type, self.caller.may_read_every_type())
        };
        let batch_size = batch_size(
            listing.limit,
            !q.is_empty() || self.caller.levers()?.filters_sources() || !every,
        );
        let mut page = Page::new(listing.limit);
        let mut last = None;
        loop {
            let mut walked = 0;
            let from = after.take();
            rows::newest(
                self.tx,
                trashed,
                listing.type_id.as_deref(),
                listing.ids.as_ref(),
                from.as_ref(),
                batch_size,
                |row| {
                    walked += 1;
                    after = Some((row.created_at.clone(), row.id.clone()));
                    let listed = selects(&self.caller, &row.type_id)
                        && self.caller.levers()?.lists(
                            &self.catalog.rules,
                            &row.type_id,
                            &row.source,
                        )
                        && (q.is_empty()
                            || name_of(
                                self.tx,
                                &self.catalog,
                                &row,
                                &self.caller,
                                &self.host_names,
                            )?
                            .to_lowercase()
                            .contains(&q));
                    if !listed {
                        return Ok(true);
                    }
                    if page.is_full() {
                        return Ok(false);
                    }
                    page.push(shown(&row)?, 0);
                    last = after.clone();
                    Ok(true)
                },
            )?;
            if page.more || walked < batch_size {
                break;
            }
        }
        let next = match last.filter(|_| page.more) {
            Some((at, id)) => Some(self.cursors.issue_at(&scope, &at, &id)?),
            None => None,
        };
        Ok((page.records, next))
    }
}

impl Reader<'_, '_> {
    pub(crate) fn of_types_page(
        &self,
        types: &[String],
        cursor: Option<&str>,
        limit: i64,
    ) -> Result<(Vec<Value>, Option<String>)> {
        let scope = json!(["of_types", types]).to_string();
        let after = cursor
            .map(|cursor| self.cursors.open_at(&scope, cursor))
            .transpose()?;
        let mut page = rows::of_types(self.tx, types, after.as_ref(), limit.saturating_add(1))?;
        let more = page.len() as i64 > limit;
        page.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
        let next = match page.last().filter(|_| more) {
            Some(row) => Some(self.cursors.issue_at(&scope, &row.created_at, &row.id)?),
            None => None,
        };
        let data = page
            .iter()
            .map(|row| {
                let mut summary = summary_of(
                    self.tx,
                    &self.catalog,
                    row,
                    &self.links,
                    &self.caller,
                    &self.host_names,
                )?;
                summary["state"] = json!(row.state);
                Ok(summary)
            })
            .collect::<Result<Vec<Value>>>()?;
        Ok((data, next))
    }
}

/// The first `limit` items of `types` that a removal takes, each with the links it deletes. Links in `taken` are not listed again.
pub(super) fn types_walk(
    tx: &Transaction<'_>,
    types: &[String],
    limit: usize,
    taken: &mut HashSet<String>,
) -> Result<Vec<plan::Purging>> {
    let rows = rows::of_types(tx, types, None, i64::try_from(limit).unwrap_or(i64::MAX))?;
    plan::rows_walk(tx, rows, taken)
}

pub(crate) struct Walked {
    pub items: Vec<(String, i64)>,
    pub links: Vec<WalkedLink>,
}

pub(crate) struct WalkedLink {
    pub id: String,
    pub from: String,
    pub to: String,
    pub version: i64,
    pub fingerprint: String,
}

pub(crate) fn walked_of_types(
    tx: &Transaction<'_>,
    types: &[String],
    limit: usize,
    taken: &mut HashSet<String>,
) -> Result<Walked> {
    let mut going = Walked {
        items: Vec::new(),
        links: Vec::new(),
    };
    for purging in types_walk(tx, types, limit, taken)? {
        going.items.push((purging.item.id, purging.item.version));
        for (edge, _) in purging.edges {
            going.links.push(WalkedLink {
                fingerprint: hex::encode(edge.known_fingerprint()?),
                id: edge.id,
                from: edge.from_id,
                to: edge.to_id,
                version: edge.version,
            });
        }
    }
    Ok(going)
}

pub fn types_under_vendor(tx: &Transaction<'_>, vendor: &str) -> Result<Vec<String>> {
    Ok(rows::types_under(tx, vendor)?
        .into_iter()
        .filter(|type_id| crate::app::vendors::vendor_of(type_id) == Some(vendor))
        .collect())
}

pub fn holds_type_under_vendor(tx: &Transaction<'_>, vendor: &str) -> Result<bool> {
    rows::holds_type_under(tx, vendor, |type_id| {
        crate::app::vendors::vendor_of(type_id) == Some(vendor)
    })
}

pub fn counts_of_types(
    tx: &Transaction<'_>,
    types: &[String],
) -> Result<Vec<(String, String, i64)>> {
    rows::counts_of_types(tx, types)
}

pub async fn summaries(app: &App, caller: &Caller, listing: Listing) -> Result<String> {
    reading(app, caller, move |read| {
        let (data, next) = read.named_page(listing, false, |row| {
            summary_of(
                read.tx,
                &read.catalog,
                row,
                &read.links,
                &read.caller,
                &read.host_names,
            )
        })?;
        Ok(json!({ "data": data, "next_cursor": next }).to_string())
    })
    .await
}

fn eligible_at(retained_from: Option<&str>, retention_days: u64) -> Result<Option<String>> {
    let (Some(retained_from), true) = (retained_from, retention_days > 0) else {
        return Ok(None);
    };
    let kept = i64::try_from(retention_days)
        .unwrap_or(i64::MAX)
        .saturating_mul(DAY_MS);
    Ok(Some(Stamp::read(retained_from)?.plus_ms(kept)?.text()))
}

pub async fn bin(app: &App, caller: &Caller, listing: Listing) -> Result<String> {
    let retention_days = app.settings.live().get(TRASH_RETENTION_DAYS);
    reading(app, caller, move |read| {
        let (data, next) = read.named_page(listing, true, |row| {
            let mut summary = summary_of(
                read.tx,
                &read.catalog,
                row,
                &read.links,
                &read.caller,
                &read.host_names,
            )?;
            summary["trashed_at"] = json!(row.trashed_at);
            summary["trashed_by"] = json!(row.trashed_by);
            summary["eligible_for_deletion_at"] =
                json!(eligible_at(row.retained_from.as_deref(), retention_days)?);
            Ok(summary)
        })?;
        Ok(
            json!({ "data": data, "next_cursor": next, "retention_days": retention_days })
                .to_string(),
        )
    })
    .await
}

pub async fn bin_selection(
    app: &App,
    caller: &Caller,
    listing: Listing,
) -> Result<(Vec<(String, i64)>, Option<String>)> {
    reading(app, caller, move |read| {
        read.named_page(listing, true, |row| Ok((row.id.clone(), row.version)))
    })
    .await
}

pub async fn bin_total(app: &App, caller: &Caller) -> Result<i64> {
    reading(app, caller, move |read| {
        let levers = read.caller.levers()?;
        let rules = &read.catalog.rules;
        Ok(rows::binned_counts(read.tx)?
            .into_iter()
            .filter(|(type_id, source, _)| {
                read.caller.may_write_type(type_id) && levers.lists(rules, type_id, source)
            })
            .map(|(_, _, count)| count)
            .sum())
    })
    .await
}

#[derive(Clone, Debug)]
pub enum Choosing {
    Ids(Vec<String>),
    Page { cursor: Option<String>, limit: i64 },
}

#[derive(Clone, Debug)]
pub struct Going {
    pub id: String,
    pub type_id: String,
    pub name: String,
    pub version: i64,
    pub fingerprint: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct GoesWith {
    pub versions: i64,
    pub tags: i64,
    pub extensions: i64,
    pub table_rows: i64,
    pub connector_agreements: i64,
}

#[derive(Clone, Debug)]
pub struct PurgePreview {
    pub ids: Vec<String>,
    pub next_cursor: Option<String>,
    pub items: Vec<Going>,
    pub hidden_items: usize,
    pub edges: usize,
    pub hidden_edges: usize,
    pub goes_with: GoesWith,
    pub digest: String,
}

pub async fn purge_preview(app: &App, caller: &Caller, choosing: Choosing) -> Result<PurgePreview> {
    reading(app, caller, move |read| {
        read.caller.require(Permission::ItemsPurge)?;
        let gate = Gate {
            tx: read.tx,
            caller: &read.caller,
            catalog: &read.catalog,
            claim: None,
            server_own: false,
        };
        let page = |cursor: Option<String>, limit: i64| -> Result<(Vec<String>, Option<String>)> {
            let listing = Listing {
                type_id: None,
                ids: None,
                q: String::new(),
                limit,
                cursor,
            };
            read.named_page(listing, true, |row| Ok(row.id.clone()))
        };
        let (ids, next_cursor, plan) = match choosing {
            Choosing::Ids(asked) => {
                let mut seen = HashSet::new();
                let ids: Vec<String> = asked
                    .into_iter()
                    .filter(|id| seen.insert(id.clone()))
                    .collect();
                let plan = plan::chosen(&gate, &ids)?;
                (ids, None, plan)
            }
            Choosing::Page { cursor, limit } => {
                let (ids, next) = page(cursor.clone(), limit)?;
                match plan::chosen(&gate, &ids) {
                    Ok(plan) => (ids, next, plan),
                    Err(refusal) if refusal.code == Code::BulkCapExceeded => {
                        let fits = plan::fitting(&gate, &ids)?;
                        let (ids, next) = page(cursor, fits as i64)?;
                        let plan = plan::chosen(&gate, &ids)?;
                        (ids, next, plan)
                    }
                    Err(refusal) => return Err(refusal),
                }
            }
        };
        let (digest, holdings) = plan::walk_held(read.tx, &plan.purging)?;
        let levers = read.caller.levers()?;
        let rules = &read.catalog.rules;
        let shows = |row: &Item| {
            !super::is_system(&row.type_id)
                && read.caller.may_read_type(&row.type_id)
                && levers.lists(rules, &row.type_id, &row.source)
        };
        let readable = |type_id: &str| read.caller.may_read_type(type_id);
        let mut preview = PurgePreview {
            ids,
            next_cursor,
            items: Vec::new(),
            hidden_items: 0,
            edges: 0,
            hidden_edges: 0,
            goes_with: GoesWith::default(),
            digest,
        };
        for (going, holding) in plan.purging.iter().zip(&holdings) {
            let item = &going.item;
            if shows(item) {
                let shown =
                    super::shown_of(read.tx, &read.catalog, item, &read.host_names, &readable)?;
                preview.items.push(Going {
                    id: item.id.clone(),
                    type_id: item.type_id.clone(),
                    name: shown.name.unwrap_or_else(|| super::UNTITLED.to_string()),
                    version: item.version,
                    fingerprint: super::answered_digest(
                        item.fingerprint
                            .as_ref()
                            .filter(|_| read.caller.may_read_item(&item.type_id, &item.source)),
                    ),
                });
                let held = &mut preview.goes_with;
                held.versions += holding.versions;
                held.tags += holding.tags;
                held.extensions += holding.extensions;
                held.table_rows += holding.table_rows;
                held.connector_agreements += holding.agreements;
            } else {
                preview.hidden_items += 1;
            }
            for (edge, source) in &going.edges {
                let target_shows = if edge.to_id == item.id {
                    shows(item)
                } else {
                    rows::by_id(read.tx, &edge.to_id)?.is_some_and(|row| shows(&row))
                };
                if shows(source)
                    && target_shows
                    && read.caller.may_read_edge(&edge.edge_type, &source.type_id)
                {
                    preview.edges += 1;
                } else {
                    preview.hidden_edges += 1;
                }
            }
        }
        Ok(preview)
    })
    .await
}

#[derive(Clone, Debug)]
pub enum Selector {
    Keys(Keys),
    Ids(Vec<String>),
}

impl Selector {
    fn value(&self, at: usize) -> Option<&str> {
        let (Selector::Keys(Keys::Links(values))
        | Selector::Keys(Keys::Natural {
            source_ids: values, ..
        })
        | Selector::Ids(values)) = self;
        values.get(at).map(String::as_str)
    }

    fn found(&self, tx: &Transaction<'_>, type_id: &str, value: &str) -> Result<Option<Item>> {
        match self {
            Selector::Keys(Keys::Links(_)) => rows::by_link(tx, type_id, value),
            Selector::Keys(Keys::Natural { source, .. }) => rows::by_natural_key(tx, source, value),
            Selector::Ids(_) => rows::by_id(tx, value),
        }
    }
}

pub async fn lookup(
    app: &Arc<App>,
    caller: &Caller,
    type_id: String,
    selector: Selector,
    include: Many,
) -> Result<Sliced> {
    let mut at = 0;
    let mut seen = HashSet::new();
    sliced(app, caller, move |read, slice| {
        let keys = match &selector {
            Selector::Keys(keys) => Some(keys),
            Selector::Ids(_) => None,
        };
        if slice.is_first {
            read.caller.require_reach()?;
            if read.caller.reads_mapped(&type_id) {
                marfa_rules::query::refuse_unknown_type(&read.catalog.rules, Some(&type_id))
                    .map_err(crate::app::items::write::ruled)?;
            } else {
                judge_type(read, &type_id)?;
            }
            check_links(&read.catalog, &type_id, keys)?;
            read.hydrating();
            slice.text.push_str("{\"data\":[");
        }
        while let Some(value) = selector.value(at) {
            if slice.is_full() {
                return Ok(false);
            }
            at += 1;
            let found = selector.found(read.tx, &type_id, value)?;
            let Some(row) = found.filter(|row| {
                !super::is_hidden(&row.type_id)
                    && read.caller.may_read_item(&row.type_id, &row.source)
            }) else {
                continue;
            };
            if !seen.insert(row.id.clone()) {
                continue;
            }
            slice.record(seen.len() - 1, &answered(read, &row, &include)?);
        }
        let tombstones =
            match keys.filter(|keys| read.caller.may_read_tombstones(&type_id, keys.source())) {
                Some(keys) => rows::tombstones(read.tx, &type_id, keys)?,
                None => Vec::new(),
            };
        slice
            .text
            .push_str(&format!("],\"tombstones\":{}}}", json!(tombstones)));
        Ok(true)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_that_can_pass_over_rows_reads_a_whole_batch_at_a_time() {
        assert_eq!(batch_size(10, false), 11);
        assert_eq!(batch_size(10, true), WALK_BATCH);
    }
}
