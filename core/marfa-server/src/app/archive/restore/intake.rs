//! Spools archive rows while keeping their cross-row indexes in memory.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{self, Write};
use std::sync::Arc;

use bytes::Bytes;
use flate2::write::MultiGzDecoder;
use marfa_rules::schema::icon_issue;
use marfa_rules::time;
use serde_json::{Map, Value, json};

use super::untar::{NotTar, Part, Reader};
use crate::app::access::Levers;
use crate::app::archive::{
    BLOBS, EDGES, ENTRIES, FILES, FORMAT, INSTANCE, ITEMS, MANIFEST, ROW_VERSIONS_SINCE, ROWS,
    VERSION, VERSIONS, checks,
};
use crate::app::blobs::files::{CHUNK, FolderFile};
use crate::app::blobs::references::listing;
use crate::app::blobs::restore::{Arriving, Named, Sealed, Spool};
use crate::app::blobs::{Hash, Scratch, no_working_file};
use crate::app::catalog::{Catalog, Origin};
use crate::app::clock::Stamp;
use crate::app::items::restored::restored_source;
use crate::app::refusal::{Code, Refusal, Result};
use crate::app::{connectors, edge_types, plugins, sources, stored, types};

fn invalid(message: impl Into<String>) -> Refusal {
    Refusal::validation(message.into())
}

fn registered_twice(field: &str, id: &str) -> Refusal {
    invalid(format!("The archive registers {id} more than once.")).with_detail(field, id)
}

fn damaged_schema(message: impl Into<String>) -> Refusal {
    Refusal::new(Code::InvalidSchema, message.into())
}

pub(super) fn bits(id: &str) -> Option<u128> {
    uuid::Uuid::parse_str(id)
        .ok()
        .filter(|held| held.hyphenated().to_string() == id)
        .map(|held| held.as_u128())
}

/// The source and the purged link an instance line holds, where it holds one.
pub(super) fn purged_link(line: &Value) -> Option<(String, connectors::PurgedLink)> {
    let body = line.get("connector_purged_link")?;
    let text = |key: &str| {
        body.get(key)
            .and_then(Value::as_str)
            .filter(|held| !held.is_empty())
            .map(str::to_string)
    };
    let held = connectors::PurgedLink {
        item_id: text("item_id").filter(|id| bits(id).is_some())?,
        link: connectors::link(body.get("link"), "link").ok()??,
        purged_at: Stamp::parsed(&text("purged_at")?)?.text(),
        restored_at: None,
    };
    Some((text("source")?, held))
}

fn hyphenated(bits: u128) -> String {
    uuid::Uuid::from_u128(bits).hyphenated().to_string()
}

fn too_long(file: LineFile, row: usize, cap: usize) -> Refusal {
    invalid(format!(
        "Line {row} of {} holds more than {cap} bytes, more than a restore reads.",
        file.name()
    ))
    .with_detail("entry", file.name())
    .with_detail("line", row)
}

/// An archived item's type, and the source it is restored under: empty where the line gives none.
pub(super) fn sort_of(item: &Value) -> Option<(String, String)> {
    let text = |key: &str| item.get(key).and_then(Value::as_str);
    let source = restored_source(text("source").unwrap_or_default());
    Some((text("type")?.to_string(), source))
}

#[derive(Default)]
pub struct Ids(HashSet<u128>);

impl Ids {
    fn insert(&mut self, id: &str) -> bool {
        bits(id).is_none_or(|held| self.0.insert(held))
    }

    pub fn contains(&self, id: &str) -> bool {
        bits(id).is_some_and(|held| self.0.contains(&held))
    }

    pub fn each(&self) -> impl Iterator<Item = String> + '_ {
        self.0
            .iter()
            .map(|held| uuid::Uuid::from_u128(*held).hyphenated().to_string())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Carried,
    NotCarried,
    Lost,
}

impl State {
    pub fn named(text: &str) -> Option<State> {
        match text {
            "carried" => Some(State::Carried),
            "not_carried" => Some(State::NotCarried),
            "lost" => Some(State::Lost),
            _ => None,
        }
    }

    /// Whether a file in this state, of `size_bytes`, is one a whole restore needs.
    pub fn held(self, size_bytes: Option<u64>) -> bool {
        match self {
            State::Carried => true,
            State::NotCarried => size_bytes.is_some(),
            State::Lost => false,
        }
    }
}

#[derive(Debug)]
pub struct Listed {
    pub mime_type: Option<String>,
    pub size_bytes: Option<u64>,
    pub state: State,
}

#[derive(Debug, Default)]
pub struct Manifest {
    pub files: BTreeMap<String, Listed>,
    pub counts: [u64; COUNTED.len()],
    pub instance_counts: [u64; KINDS.len()],
    pub blob_count: u64,
    pub instance_id: Option<String>,
    pub created_at: Option<String>,
    pub unreadable: Vec<String>,
    pub version: u64,
}

impl Manifest {
    pub fn held_files(&self) -> HashSet<String> {
        self.files
            .iter()
            .filter(|(_, listed)| listed.state.held(listed.size_bytes))
            .map(|(hash, _)| hash.clone())
            .collect()
    }
}

const COUNTED: [(&str, &str); 5] = [
    ("file_count", FILES),
    ("item_count", ITEMS),
    ("version_count", VERSIONS),
    ("edge_count", EDGES),
    ("row_count", ROWS),
];

/// What `instance.ndjson.gz` registers and sets; the agreements stay in the spool.
#[derive(Default)]
pub struct Registrations {
    // `None` where the manifest does not say, or says no time that reads.
    pub exported_at: Option<String>,
    pub types: Vec<types::write::Archived>,
    pub edge_types: Vec<edge_types::Archived>,
    pub icons: Vec<(String, Option<String>)>,
    pub sources: Vec<sources::Archived>,
    pub plugins: Vec<plugins::Archived>,
    pub settings: Vec<(String, String)>,
    pub secrets: Vec<String>,
    pub enforcement: Option<Map<String, Value>>,
    pub dropped_settings: Vec<String>,
    pub states: Vec<(String, Map<String, Value>)>,
    pub vendors: Vec<crate::app::vendors::Binding>,
    pub connector_settings: Vec<crate::app::connector_settings::Archived>,
    pub mappings: Vec<crate::app::mapping::Archived>,
}

impl Registrations {
    pub fn mapped(&self) -> Vec<String> {
        self.mappings
            .iter()
            .map(|held| held.plugin.clone())
            .collect()
    }
}

pub struct Received {
    pub manifest: Manifest,
    // Read back from this instance's own backup destination, each part checked, never sent.
    pub own_backup: bool,
    // The digests a line lends that `files.ndjson.gz` does not list.
    pub unlisted: BTreeSet<Hash>,
    // Each type and source an item line gives.
    pub sorts: BTreeSet<(String, String)>,
    pub registrations: Registrations,
    pub spools: [crate::app::blobs::Scratch; LINE_FILES.len()],
    pub snapshots: Ids,
    pub mark_types: HashMap<String, String>,
    pub item_ids: Ids,
    pub carried: Vec<(Sealed, String)>,
    pub skipped: Vec<String>,
    pub unknown_kinds: Vec<String>,
}

impl Received {
    pub fn absent(&self) -> Vec<Named> {
        let carried: HashSet<&str> = self
            .carried
            .iter()
            .map(|(sealed, _)| sealed.hash.as_str())
            .collect();
        self.manifest
            .files
            .iter()
            .filter(|(hash, _)| !carried.contains(hash.as_str()))
            .filter_map(|(hash, listed)| {
                Some(Named {
                    hash: Hash::parse(hash).ok()?,
                    mime_type: listed.mime_type.clone(),
                    size_bytes: listed.size_bytes,
                })
            })
            .collect()
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LineFile {
    Files,
    Instance,
    Items,
    Versions,
    Edges,
    Rows,
}

pub const LINE_FILES: [LineFile; 6] = [
    LineFile::Files,
    LineFile::Instance,
    LineFile::Items,
    LineFile::Versions,
    LineFile::Edges,
    LineFile::Rows,
];

impl LineFile {
    fn name(self) -> &'static str {
        match self {
            LineFile::Files => FILES,
            LineFile::Instance => INSTANCE,
            LineFile::Items => ITEMS,
            LineFile::Versions => VERSIONS,
            LineFile::Edges => EDGES,
            LineFile::Rows => ROWS,
        }
    }

    pub fn slot(self) -> usize {
        self as usize
    }
}

struct HeldItem {
    type_index: u32,
    line: usize,
    version: i64,
}

struct Rows {
    committed: Arc<Catalog>,
    cap: usize,
    line_cap: usize,
    catalog: Option<Catalog>,
    registrations: Registrations,
    files: BTreeMap<String, Listed>,
    icon_types: HashSet<String>,
    items_held: HashMap<u128, HeldItem>,
    marked_with: HashSet<u128>,
    type_ids: HashSet<String>,
    edge_type_ids: HashSet<String>,
    setting_keys: HashSet<String>,
    type_names: Vec<String>,
    snapshots: Ids,
    unlisted: BTreeSet<Hash>,
    sorts: BTreeSet<(String, String)>,
    read: [usize; LINE_FILES.len()],
    kinds: [u64; KINDS.len()],
    unknown_kinds: Vec<String>,
    kinds_seen: HashSet<String>,
    /// The place of the last row line read, which the next must come after.
    last_row: Option<checks::RowKey>,
    /// The item line and version of the last version line read, which the next must come after.
    last_version: Option<(usize, i64)>,
    version: u64,
    plugin_names: HashSet<String>,
    connector_setting_names: HashSet<(String, String)>,
}

const KINDS: [(&str, &str); 13] = [
    ("type", "type_count"),
    ("edge_type", "edge_type_count"),
    ("type_icon", "type_icon_count"),
    ("source", "source_count"),
    ("setting", "setting_count"),
    ("enforcement", "enforcement_count"),
    ("connector_state", "connector_state_count"),
    ("connector_agreement", "connector_agreement_count"),
    ("plugin", "plugin_count"),
    ("app_vendor", "app_vendor_count"),
    ("connector_setting", "connector_setting_count"),
    ("connector_mapping", "connector_mapping_count"),
    ("connector_purged_link", "connector_purged_link_count"),
];

const SINCE_VERSION_2: [&str; 2] = ["plugin", "app_vendor"];

const SINCE_VERSION_3: [&str; 2] = ["connector_setting", "connector_mapping"];

/// Added within a version, so an archive whose manifest leaves out its count holds none.
const UNCOUNTED_IS_NONE: [&str; 1] = ["connector_purged_link"];

const PROVENANCE: &str = "provenance";

/// Where an archived type came from. Version 1 names a registered type `user`.
fn archived_origin(line: &Value, version: u64, type_id: Option<&str>) -> Result<Origin> {
    let refused = |message: String| invalid(message).with_detail("entry", INSTANCE);
    let origin = match line.pointer("/provenance/origin") {
        None => None,
        Some(Value::String(origin)) => Some(origin.as_str()),
        Some(_) => {
            return Err(refused(
                "The archive names a type's origin that is not text.".into(),
            ));
        }
    };
    if version >= 2
        && origin != Some("plugin")
        && line
            .pointer("/provenance/plugin")
            .is_some_and(|held| !held.is_null())
    {
        return Err(refused(
            "The archive names a plugin for a type whose origin is not plugin.".into(),
        ));
    }
    match (version, origin) {
        (1, Some("platform")) => Err(Refusal::new(
            Code::Forbidden,
            "The archive claims a type is platform-shipped, which no archive can restore.",
        )),
        (1, None | Some("user")) => Ok(Origin::Registered),
        (2.., Some("registered")) => Ok(Origin::Registered),
        (2.., Some("plugin")) => {
            let named = |key: &str| {
                line.pointer(&format!("/provenance/plugin/{key}"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
            };
            match (named("name"), named("version")) {
                (Some(name), Some(version))
                    if marfa_rules::plugin::is_name(&name)
                        && marfa_rules::plugin::Version::parse(&version).is_some() =>
                {
                    if let Some(root) = type_id.and_then(marfa_rules::plugin::reserved_root) {
                        return Err(refused(format!(
                            "The archive names a type under {root}.* from a plugin, and no plugin registers one there."
                        )));
                    }
                    Ok(Origin::Plugin { name, version })
                }
                _ => Err(refused(
                    "The archive names a type from a plugin without the plugin's name and version."
                        .into(),
                )),
            }
        }
        (_, None) => Err(refused(format!(
            "The archive names a type with no origin, which an archive at version {version} holds."
        ))),
        (_, Some(other)) => Err(refused(format!(
            "The archive names a type's origin {other}, which an archive at version {version} does not hold."
        ))),
    }
}

fn registering_plugin(line: &Value) -> Result<Option<String>> {
    match line.pointer("/provenance/plugin") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(name)) if marfa_rules::plugin::is_name(name) => Ok(Some(name.clone())),
        Some(_) => Err(invalid(
            "The archive names the plugin that registered an edge type in no form a plugin is named.",
        )
        .with_detail("entry", INSTANCE)),
    }
}

/// From version 2 a creator is `null` or a sign-in; version 1 keeps only a sign-in it holds.
fn archived_creator(line: &Value, version: u64) -> Result<Option<Value>> {
    let held = line.pointer("/provenance/created_by");
    if version == 1 {
        return Ok(held.filter(|by| plugins::is_actor(by)).cloned());
    }
    match held {
        Some(Value::Null) => Ok(None),
        Some(by) if plugins::is_actor(by) => Ok(Some(by.clone())),
        None | Some(_) => Err(invalid(
            "The archive names a type's creator as neither null nor a sign-in.",
        )
        .with_detail("entry", INSTANCE)),
    }
}

fn kind_of(line: &Value) -> Option<usize> {
    let object = line.as_object()?;
    KINDS
        .iter()
        .position(|(kind, _)| object.contains_key(*kind))
}

impl Rows {
    fn new(committed: Arc<Catalog>, cap: usize, line_cap: usize) -> Rows {
        Rows {
            committed,
            cap,
            line_cap,
            catalog: None,
            registrations: Registrations::default(),
            files: BTreeMap::new(),
            icon_types: HashSet::new(),
            items_held: HashMap::new(),
            marked_with: HashSet::new(),
            type_ids: HashSet::new(),
            edge_type_ids: HashSet::new(),
            setting_keys: HashSet::new(),
            type_names: Vec::new(),
            snapshots: Ids::default(),
            unlisted: BTreeSet::new(),
            sorts: BTreeSet::new(),
            read: [0; LINE_FILES.len()],
            kinds: [0; KINDS.len()],
            unknown_kinds: Vec::new(),
            kinds_seen: HashSet::new(),
            last_row: None,
            last_version: None,
            version: VERSION,
            plugin_names: HashSet::new(),
            connector_setting_names: HashSet::new(),
        }
    }

    fn line(&mut self, file: LineFile, text: &[u8]) -> Result<()> {
        let row = self.counted(file);
        *row += 1;
        let row = *row;
        if text.len() > self.line_cap {
            return Err(too_long(file, row, self.line_cap));
        }
        if let Some(pointer) = marfa_rules::json_text::ill_formed_at(text) {
            let named = named_by(file, text);
            let refusal = invalid(format!(
                "{} on line {row} of {} holds text at {pointer} with a surrogate escape that has no partner.",
                named.as_ref().map_or_else(|| "A line".to_string(), |(kind, id)| format!("{kind} {id}")),
                file.name()
            ))
            .with_detail("entry", file.name())
            .with_detail("line", row)
            .with_detail("pointer", pointer);
            return Err(match named {
                Some((kind, id)) => {
                    refusal.with_detail(&format!("{}_id", kind.to_ascii_lowercase()), id)
                }
                None => refusal,
            });
        }
        let line: Value = serde_json::from_slice(text).map_err(|_| {
            invalid(format!("Line {row} of {} is not JSON.", file.name()))
                .with_detail("entry", file.name())
                .with_detail("line", row)
        })?;
        match file {
            LineFile::Files => self.file_line(&line, row),
            LineFile::Instance => self.instance_line(&line, row),
            LineFile::Items => self.item_line(&line, row),
            LineFile::Versions => self.version_line(&line, row),
            LineFile::Edges => self.edge_line(&line, row),
            LineFile::Rows => self.row_line(&line, row),
        }
    }

    fn counted(&mut self, file: LineFile) -> &mut usize {
        &mut self.read[file.slot()]
    }

    fn file_line(&mut self, line: &Value, row: usize) -> Result<()> {
        let wrong = |field: &str, expected: &str| {
            invalid(format!(
                "Line {row} of {FILES}: {field} must be {expected}."
            ))
            .with_detail("entry", FILES)
            .with_detail("line", row)
            .with_detail("field", field)
        };
        let Some(object) = line.as_object() else {
            return Err(invalid(format!("Line {row} of {FILES} must be an object."))
                .with_detail("entry", FILES)
                .with_detail("line", row));
        };
        let Some(hash) = object
            .get("hash")
            .and_then(Value::as_str)
            .filter(|hash| Hash::parse(hash).is_ok())
        else {
            return Err(wrong("hash", "a sha256: hash"));
        };
        let Some(state) = object
            .get("state")
            .and_then(Value::as_str)
            .and_then(State::named)
        else {
            return Err(wrong("state", "carried, not_carried or lost"));
        };
        let mime_type = match object.get("mime_type") {
            Some(Value::String(mime)) => Some(served_type(mime)),
            Some(Value::Null) if state != State::Carried => None,
            _ => {
                return Err(wrong(
                    "mime_type",
                    "a string, or null for a file not carried",
                ));
            }
        };
        let size_bytes = match object.get("size_bytes") {
            Some(Value::Null) if state != State::Carried => None,
            Some(size) if size.as_u64().is_some() => size.as_u64(),
            _ => {
                return Err(wrong(
                    "size_bytes",
                    "a non-negative integer, or null for a file not carried",
                ));
            }
        };
        let listed = Listed {
            mime_type,
            size_bytes,
            state,
        };
        if self.files.insert(hash.to_string(), listed).is_some() {
            return Err(invalid(format!("{FILES} names {hash} more than once."))
                .with_detail("entry", FILES)
                .with_detail("hash", hash));
        }
        Ok(())
    }

    fn version_line(&mut self, line: &Value, row: usize) -> Result<()> {
        let named = |refusal: Refusal| refusal.with_detail("entry", VERSIONS);
        let key = checks::version(self.cap, line, row).map_err(|refused| named(refused.refusal))?;
        let refused = |message: String, field: &str| {
            named(invalid(message))
                .with_detail("line", row)
                .with_detail("item_id", key.item_id.as_str())
                .with_detail("field", field)
        };
        let Some(item) = bits(&key.item_id).and_then(|id| self.items_held.get(&id)) else {
            return Err(refused(
                format!(
                    "Version {} on line {row} of {VERSIONS} names item {}, which the archive does not hold.",
                    key.version, key.item_id
                ),
                "item_id",
            ));
        };
        if key.version >= item.version {
            return Err(refused(
                format!(
                    "Version {} on line {row} of {VERSIONS} is not below the version of item {}, {}.",
                    key.version, key.item_id, item.version
                ),
                "version",
            ));
        }
        let place = (item.line, key.version);
        if self.last_version.is_some_and(|last| last >= place) {
            return Err(refused(
                format!(
                    "Version {} of item {} on line {row} of {VERSIONS} does not come after the line before it, in the order of the items and then of their versions.",
                    key.version, key.item_id
                ),
                "version",
            ));
        }
        self.last_version = Some(place);
        if !self.snapshots.insert(&key.id) {
            return Err(refused(
                format!(
                    "Version {} of item {} on line {row} of {VERSIONS} has the id {}, which another version in the archive has.",
                    key.version, key.item_id, key.id
                ),
                "id",
            ));
        }
        Ok(())
    }

    fn row_line(&mut self, line: &Value, row: usize) -> Result<()> {
        let versioned = self.version >= ROW_VERSIONS_SINCE;
        let key = checks::row(line, row, versioned).map_err(|refused| refused.refusal)?;
        let held = bits(&key.item_id).is_some_and(|id| self.items_held.contains_key(&id));
        if !held {
            return Err(invalid(format!(
                "Row {} on line {row} of {ROWS} names item {}, which the archive does not hold.",
                key.id, key.item_id
            ))
            .with_detail("line", row)
            .with_detail("row_id", key.id.as_str())
            .with_detail("item_id", key.item_id.as_str())
            .with_detail("field", "item_id"));
        }
        if self.last_row.as_ref().is_some_and(|last| *last >= key) {
            return Err(invalid(format!(
                "Row {} on line {row} of {ROWS} does not come after the line before it in order of item_id, table and id.",
                key.id
            ))
            .with_detail("line", row)
            .with_detail("row_id", key.id.as_str())
            .with_detail("item_id", key.item_id.as_str()));
        }
        self.last_row = Some(key);
        Ok(())
    }

    fn instance_line(&mut self, line: &Value, row: usize) -> Result<()> {
        let unnamed = || {
            invalid(format!(
                "Line {row} of {INSTANCE} must be an object that names its kind."
            ))
            .with_detail("entry", INSTANCE)
            .with_detail("line", row)
        };
        let object = line.as_object().ok_or_else(unnamed)?;
        let Some(at) = kind_of(line) else {
            let kinds: Vec<&String> = object.keys().filter(|key| *key != PROVENANCE).collect();
            if kinds.is_empty() {
                return Err(unnamed());
            }
            for kind in kinds {
                if self.kinds_seen.insert(kind.clone()) {
                    self.unknown_kinds.push(kind.clone());
                }
            }
            return Ok(());
        };
        self.kinds[at] += 1;
        let kind = KINDS[at].0;
        let body = &line[kind];
        let registrations = &mut self.registrations;
        match kind {
            "type" => {
                let id = body.get("id").and_then(Value::as_str);
                let origin = archived_origin(line, self.version, id)?;
                if let Some(id) = id
                    && !self.type_ids.insert(id.to_string())
                {
                    return Err(registered_twice("type_id", id));
                }
                registrations.types.push(types::write::Archived {
                    definition: body.clone(),
                    origin,
                    created_by: archived_creator(line, self.version)?,
                });
            }
            "plugin" => {
                let archived = plugins::archived(body, row).map_err(|why| {
                    invalid(format!(
                        "Line {row} of {INSTANCE} holds a plugin that {why}."
                    ))
                    .with_detail("entry", INSTANCE)
                    .with_detail("line", row)
                })?;
                if !self.plugin_names.insert(archived.name.clone()) {
                    return Err(registered_twice("plugin", &archived.name));
                }
                registrations.plugins.push(archived);
            }
            "connector_setting" => {
                let archived = crate::app::connector_settings::archived(body).map_err(|why| {
                    invalid(format!(
                        "Line {row} of {INSTANCE} holds a connector setting that {why}."
                    ))
                    .with_detail("entry", INSTANCE)
                    .with_detail("line", row)
                })?;
                if !self
                    .connector_setting_names
                    .insert((archived.plugin.clone(), archived.name.clone()))
                {
                    return Err(invalid(format!(
                        "The archive carries more than one value for setting {} of plugin {}.",
                        archived.name, archived.plugin
                    )));
                }
                registrations.connector_settings.push(archived);
            }
            "edge_type" => {
                let definition = body.as_object().ok_or_else(|| {
                    invalid(format!(
                        "Line {row} of {INSTANCE} holds an edge type that is not an object."
                    ))
                })?;
                if let Some(id) = definition.get("id").and_then(Value::as_str)
                    && !self.edge_type_ids.insert(id.to_string())
                {
                    return Err(registered_twice("edge_type", id));
                }
                registrations.edge_types.push(edge_types::Archived {
                    definition: definition.clone(),
                    plugin: registering_plugin(line)?,
                });
            }
            "type_icon" => {
                let type_id = body
                    .get("type_id")
                    .and_then(Value::as_str)
                    .filter(|id| marfa_rules::grammar::type_id(id).unwrap_or(false))
                    .ok_or_else(|| {
                        damaged_schema("The archive carries a type icon with an invalid type identifier.")
                            .with_detail("errors", json!([{ "path": "/type_icon/type_id", "message": "Not a type identifier." }]))
                    })?;
                let icon = body
                    .get("icon")
                    .filter(|icon| icon.is_string())
                    .ok_or_else(|| {
                        damaged_schema(format!(
                            "The archive carries an icon for {type_id} that is not a string."
                        ))
                        .with_detail(
                            "errors",
                            json!([{ "path": "/type_icon/icon", "message": "Not a string." }]),
                        )
                    })?;
                if !self.icon_types.insert(type_id.to_string()) {
                    return Err(invalid(format!(
                        "The archive carries more than one icon for {type_id}."
                    )));
                }
                let drawn = icon_issue(Some(icon), "/type_icon/icon")
                    .is_none()
                    .then(|| icon.as_str().unwrap_or_default().to_string());
                registrations.icons.push((type_id.to_string(), drawn));
            }
            "source" => registrations
                .sources
                .push(sources::archived(body, restored_source)?),
            "setting" => {
                let (key, text) = stored::archived(body)?;
                if !self.setting_keys.insert(key.clone()) {
                    return Err(invalid(format!(
                        "The archive carries more than one value for setting {key}."
                    ))
                    .with_detail("key", key.as_str()));
                }
                match text {
                    stored::Archived::Value(text) => registrations.settings.push((key, text)),
                    stored::Archived::Secret => registrations.secrets.push(key),
                    stored::Archived::Unknown => registrations.dropped_settings.push(key),
                }
            }
            "enforcement" => {
                let Value::Object(levers) = Levers::from_body_at(body, "enforcement")?.to_json()
                else {
                    return Err(Refusal::internal("checked levers read as no object"));
                };
                if registrations.enforcement.replace(levers).is_some() {
                    return Err(invalid(format!(
                        "The archive carries more than one {kind} line."
                    )));
                }
            }
            "connector_state" => {
                let source = body.get("source").and_then(Value::as_str);
                let state = body.get("state").and_then(Value::as_object);
                let (Some(source), Some(state)) = (source, state) else {
                    return Err(invalid(format!(
                        "Line {row} of {INSTANCE} holds a connector state with no source or no state object."
                    )));
                };
                registrations
                    .states
                    .push((source.to_string(), state.clone()));
            }
            "connector_mapping" => {
                let archived =
                    crate::app::mapping::archived(body, row, self.version).map_err(|why| {
                        invalid(format!(
                            "Line {row} of {INSTANCE} holds a connector mapping that {why}."
                        ))
                        .with_detail("entry", INSTANCE)
                        .with_detail("line", row)
                    })?;
                if registrations
                    .mappings
                    .iter()
                    .any(|held| held.plugin == archived.plugin)
                {
                    return Err(registered_twice("connector_mapping", &archived.plugin));
                }
                registrations.mappings.push(archived);
            }
            "app_vendor" => {
                let binding =
                    crate::app::vendors::Binding::archived(body).map_err(|(field, why)| {
                        invalid(format!(
                            "Line {row} of {INSTANCE} holds an app vendor whose {why}."
                        ))
                        .with_detail("field", field)
                    })?;
                if registrations
                    .vendors
                    .iter()
                    .any(|held| held.vendor == binding.vendor)
                {
                    return Err(registered_twice("vendor", &binding.vendor));
                }
                registrations.vendors.push(binding);
            }
            "connector_agreement" => {
                let held = body.get("source").is_some_and(Value::is_string)
                    && body.get("item_id").is_some_and(Value::is_string)
                    && body.get("waiting").is_some_and(Value::is_boolean)
                    && body.get("record").is_some_and(Value::is_object)
                    && connectors::link(body.get("link"), "link").is_ok();
                if !held {
                    return Err(invalid(format!(
                        "Line {row} of {INSTANCE} holds a connector agreement without a source, item_id, waiting and record, or with a link no agreement can hold."
                    )));
                }
            }
            "connector_purged_link" => {
                if purged_link(line).is_none() {
                    return Err(invalid(format!(
                        "Line {row} of {INSTANCE} holds a connector's purged link without a source, item_id, link and purged_at."
                    ))
                    .with_detail("entry", INSTANCE)
                    .with_detail("line", row));
                }
            }
            other => {
                return Err(Refusal::internal(&format!(
                    "an archive line kind {other} has no reader"
                )));
            }
        }
        Ok(())
    }

    /// The catalog rows are judged against: the instance's, with the archive's registrations.
    fn begin_rows(&mut self) -> Result<()> {
        let (types, edges) = super::plan_registered(
            &self.committed,
            &self.registrations.types,
            &self.registrations.edge_types,
        )?;
        let catalog = self
            .committed
            .with_registered(&types.rows(), &edges.rows())?;
        for (type_id, _) in &self.registrations.icons {
            if !catalog.holds(type_id) && !catalog.types.contains(type_id) {
                return Err(damaged_schema(format!(
                    "The archive carries an icon for {type_id}, which neither the archive nor this instance registers."
                )));
            }
        }
        self.catalog = Some(catalog);
        Ok(())
    }

    fn type_index(&mut self, type_id: &str) -> u32 {
        match self.type_names.iter().position(|held| held == type_id) {
            Some(at) => at as u32,
            None => {
                self.type_names.push(type_id.to_string());
                (self.type_names.len() - 1) as u32
            }
        }
    }

    fn item_line(&mut self, line: &Value, row: usize) -> Result<()> {
        let Some(catalog) = &self.catalog else {
            return Ok(());
        };
        checks::item(catalog, self.cap, line, row).map_err(|refused| refused.refusal)?;
        let item = &line["item"];
        let id = item.get("id").and_then(Value::as_str);
        let version = item.get("version").and_then(Value::as_i64).unwrap_or(0);
        self.lending(line);
        self.sorts.extend(sort_of(item));
        if let (Some(held), Some(type_id)) =
            (id.and_then(bits), item.get("type").and_then(Value::as_str))
        {
            let type_index = self.type_index(type_id);
            let item = HeldItem {
                type_index,
                line: row,
                version,
            };
            if self.items_held.insert(held, item).is_some() {
                let id = id.unwrap_or_default();
                return Err(invalid(format!(
                    "Line {row} of {ITEMS} holds item {id}, which an earlier line holds."
                ))
                .with_detail("entry", ITEMS)
                .with_detail("line", row)
                .with_detail("item_id", id)
                .with_detail("field", "id"));
            }
        }
        if let Some(named) = item
            .get("trashed_with")
            .and_then(Value::as_str)
            .and_then(bits)
        {
            self.marked_with.insert(named);
        }
        Ok(())
    }

    fn lending(&mut self, line: &Value) {
        let extensions = line
            .get("lending_extensions")
            .and_then(Value::as_object)
            .into_iter()
            .flat_map(Map::values);
        for listed in line.get("lending_blobs").into_iter().chain(extensions) {
            let unlisted = listing(Some(listed))
                .filter(|digest| !self.files.contains_key(*digest))
                .filter_map(|digest| Hash::parse(digest).ok());
            self.unlisted.extend(unlisted);
        }
    }

    fn mark_types(&self) -> HashMap<String, String> {
        self.marked_with
            .iter()
            .filter_map(|named| {
                let held = self.items_held.get(named)?;
                let type_id = self.type_names.get(held.type_index as usize)?;
                Some((hyphenated(*named), type_id.clone()))
            })
            .collect()
    }

    fn edge_line(&mut self, line: &Value, row: usize) -> Result<()> {
        self.lending(line);
        let Some(catalog) = &self.catalog else {
            return Ok(());
        };
        let (names, items) = (&self.type_names, &self.items_held);
        let ends = |id: &str| {
            let held = items.get(&bits(id)?)?;
            Some(checks::End {
                type_id: names.get(held.type_index as usize)?.as_str(),
            })
        };
        match checks::edge(catalog, self.cap, line, row, ends) {
            Ok(()) => Ok(()),
            Err(refused) if refused.skip.is_some() => Ok(()),
            Err(refused) => Err(refused.refusal),
        }
    }
}

/// The line with each unpaired surrogate escape read as U+FFFD, so the row it holds can be named.
fn mended(text: &[u8]) -> Vec<u8> {
    let surrogate = |at: usize| -> Option<u16> {
        let hex = text.get(at + 2..at + 6)?;
        let code = u16::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?;
        (text.get(at..at + 2) == Some(b"\\u") && (0xD800..=0xDFFF).contains(&code)).then_some(code)
    };
    let mut out = Vec::with_capacity(text.len());
    let (mut at, mut in_string) = (0, false);
    while at < text.len() {
        let byte = text[at];
        if !in_string {
            in_string = byte == b'"';
            out.push(byte);
            at += 1;
            continue;
        }
        match byte {
            b'"' => {
                in_string = false;
                out.push(byte);
                at += 1;
            }
            b'\\' => match surrogate(at) {
                Some(high)
                    if (0xD800..0xDC00).contains(&high)
                        && surrogate(at + 6).is_some_and(|low| low >= 0xDC00) =>
                {
                    out.extend_from_slice(&text[at..at + 12]);
                    at += 12;
                }
                Some(_) => {
                    out.extend_from_slice(b"\\ufffd");
                    at += 6;
                }
                None => {
                    out.extend_from_slice(&text[at..(at + 2).min(text.len())]);
                    at += 2;
                }
            },
            _ => {
                out.push(byte);
                at += 1;
            }
        }
    }
    out
}

fn named_by(file: LineFile, text: &[u8]) -> Option<(&'static str, String)> {
    let line: Value = serde_json::from_slice(&mended(text)).ok()?;
    let named = |pointer: &str| {
        line.pointer(pointer)
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    match file {
        LineFile::Files => None,
        LineFile::Versions => Some(("Item", named("/item_id")?)),
        LineFile::Items => Some(("Item", named("/item/id")?)),
        LineFile::Edges => Some(("Edge", named("/edge/id")?)),
        LineFile::Rows => Some(("Row", named("/id")?)),
        LineFile::Instance => named("/type/id")
            .or_else(|| named("/edge_type/id"))
            .or_else(|| named("/type_icon/type_id"))
            .map(|id| ("Type", id)),
    }
}

struct Splitter {
    file: LineFile,
    rows: Rows,
    pending: Vec<u8>,
    failed: Option<Refusal>,
}

impl Splitter {
    fn new(file: LineFile, rows: Rows) -> Splitter {
        Splitter {
            file,
            rows,
            pending: Vec::new(),
            failed: None,
        }
    }

    fn take(&mut self, line: &[u8]) -> io::Result<()> {
        if line.is_empty() {
            return Ok(());
        }
        self.rows.line(self.file, line).map_err(|refusal| {
            self.failed = Some(refusal);
            io::Error::other("a line was refused")
        })
    }
}

impl Write for Splitter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let mut rest = bytes;
        while let Some(at) = rest.iter().position(|byte| *byte == b'\n') {
            if self.pending.is_empty() {
                self.take(&rest[..at])?;
            } else {
                self.pending.extend_from_slice(&rest[..at]);
                let line = std::mem::take(&mut self.pending);
                self.take(&line)?;
            }
            rest = &rest[at + 1..];
        }
        if self.pending.len() + rest.len() > self.rows.line_cap {
            let row = *self.rows.counted(self.file) + 1;
            self.failed = Some(too_long(self.file, row, self.rows.line_cap));
            return Err(io::Error::other("a line is too long"));
        }
        self.pending.extend_from_slice(rest);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

enum Entry {
    None,
    Skip,
    Manifest(Vec<u8>),
    Lines {
        decoder: Box<MultiGzDecoder<Splitter>>,
        spool: FolderFile,
        unwritten: Vec<u8>,
    },
    Blob {
        name: String,
        hash: Hash,
        mime_type: String,
        arriving: Box<Arriving>,
    },
}

pub struct Intake {
    spool: Spool,
    tar: Reader,
    entry: Entry,
    started: bool,
    seen: BTreeSet<String>,
    stage: usize,
    disorder: Option<String>,
    manifest: Option<Manifest>,
    rows: Option<Rows>,
    spools: [Option<Scratch>; LINE_FILES.len()],
    carried: Vec<(Sealed, String)>,
    blob_entries: u64,
    skipped: Vec<String>,
}

fn not_tar(_: NotTar) -> Refusal {
    invalid("The body is not an archive: it does not read as a tar.")
}

fn not_gzip(file: LineFile) -> Refusal {
    invalid(format!(
        "{} is not a gzip stream, or its compressed stream breaks partway.",
        file.name()
    ))
    .with_detail("entry", file.name())
}

impl Intake {
    pub fn new(
        spool: Spool,
        committed: Arc<Catalog>,
        cap: usize,
        line_cap: usize,
    ) -> Result<Intake> {
        let mut spools = [None, None, None, None, None, None];
        for held in &mut spools {
            *held = Some(spool.scratch()?);
        }
        Ok(Intake {
            spool,
            tar: Reader::default(),
            entry: Entry::None,
            started: false,
            seen: BTreeSet::new(),
            stage: 0,
            disorder: None,
            manifest: None,
            rows: Some(Rows::new(committed, cap, line_cap)),
            spools,
            carried: Vec::new(),
            blob_entries: 0,
            skipped: Vec::new(),
        })
    }

    /// Reads one part of the body. It blocks.
    pub fn push(&mut self, bytes: &[u8]) -> Result<()> {
        if !bytes.is_empty() {
            self.started = true;
        }
        let mut tar = std::mem::take(&mut self.tar);
        let fed = tar.feed(bytes, |part| self.part(part), not_tar);
        self.tar = tar;
        fed
    }

    fn part(&mut self, part: Part<'_>) -> Result<()> {
        match part {
            Part::Begins { name, .. } => self.begin(name),
            Part::Bytes(bytes) => self.bytes(bytes),
            Part::Ends => self.end(),
            Part::Closed => Ok(()),
        }
    }

    fn out_of_order(&mut self, name: &str) {
        self.disorder.get_or_insert_with(|| name.to_string());
        self.entry = Entry::Skip;
    }

    fn begin(&mut self, name: String) -> Result<()> {
        let tracked = ENTRIES.contains(&name.as_str()) || name.starts_with(BLOBS);
        if tracked && !self.seen.insert(name.clone()) {
            return Err(
                invalid(format!("The archive carries {name} more than once."))
                    .with_detail("entry", name),
            );
        }
        if let Some(rank) = ENTRIES.iter().position(|held| *held == name) {
            if rank != self.stage || self.disorder.is_some() {
                self.out_of_order(&name);
                return Ok(());
            }
            self.stage += 1;
            if rank == 0 {
                self.entry = Entry::Manifest(Vec::new());
                return Ok(());
            }
            let file = LINE_FILES[rank - 1];
            let mut rows = self
                .rows
                .take()
                .ok_or_else(|| Refusal::internal("a restore's row checks were lost"))?;
            if file == LineFile::Items {
                rows.begin_rows()?;
            }
            let scratch = self.spools[file.slot()]
                .as_ref()
                .ok_or_else(|| Refusal::internal("a restore's spool was lost"))?;
            self.entry = Entry::Lines {
                decoder: Box::new(MultiGzDecoder::new(Splitter::new(file, rows))),
                spool: scratch.file(),
                unwritten: Vec::new(),
            };
            return Ok(());
        }
        if let Some(rest) = name.strip_prefix(BLOBS) {
            self.blob_entries += 1;
            if self.stage < ENTRIES.len() {
                self.out_of_order(&name);
                return Ok(());
            }
            let named = Hash::parse(&format!("sha256:{rest}")).ok();
            let listed = self
                .rows
                .as_ref()
                .zip(named.as_ref())
                .and_then(|(rows, hash)| rows.files.get(hash.as_str()))
                .filter(|listed| listed.state == State::Carried)
                .and_then(|listed| listed.mime_type.clone());
            match (named, listed) {
                (Some(hash), Some(mime_type)) => {
                    self.entry = Entry::Blob {
                        name: name.clone(),
                        hash,
                        mime_type,
                        arriving: Box::new(self.spool.stage()?),
                    };
                }
                _ => {
                    self.skipped.push(name);
                    self.entry = Entry::Skip;
                }
            }
            return Ok(());
        }
        self.skipped.push(name);
        self.entry = Entry::Skip;
        Ok(())
    }

    fn bytes(&mut self, bytes: &[u8]) -> Result<()> {
        match &mut self.entry {
            Entry::None | Entry::Skip => Ok(()),
            Entry::Manifest(held) => {
                let cap = self.rows.as_ref().map_or(0, |rows| rows.line_cap);
                if held.len() + bytes.len() > cap {
                    return Err(invalid(format!(
                        "{MANIFEST} holds more than {cap} bytes, more than a restore reads."
                    ))
                    .with_detail("entry", MANIFEST));
                }
                held.extend_from_slice(bytes);
                Ok(())
            }
            Entry::Lines {
                decoder,
                spool,
                unwritten,
            } => {
                unwritten.extend_from_slice(bytes);
                if unwritten.len() >= CHUNK {
                    self.spool.room(unwritten.len() as u64)?;
                    spool
                        .append(std::mem::take(unwritten))
                        .map_err(no_working_file)?;
                }
                decode(decoder, bytes)
            }
            Entry::Blob { arriving, .. } => arriving.append(&self.spool, bytes),
        }
    }

    fn end(&mut self) -> Result<()> {
        match std::mem::replace(&mut self.entry, Entry::None) {
            Entry::None | Entry::Skip => Ok(()),
            Entry::Manifest(held) => {
                let read = manifest(&held)?;
                if let Some(rows) = self.rows.as_mut() {
                    rows.version = read.version;
                }
                self.manifest = Some(read);
                Ok(())
            }
            Entry::Lines {
                decoder,
                mut spool,
                unwritten,
            } => {
                self.spool.room(unwritten.len() as u64)?;
                spool.append(unwritten).map_err(no_working_file)?;
                self.rows = Some(decoded(*decoder)?);
                Ok(())
            }
            Entry::Blob {
                name,
                hash,
                mime_type,
                arriving,
            } => {
                let sealed = arriving.seal(&self.spool)?;
                if sealed.hash == hash {
                    self.carried.push((sealed, mime_type));
                } else {
                    tracing::warn!(entry = %name, "An archive's blob entry does not hash to its name");
                }
                Ok(())
            }
        }
    }

    pub fn finish(mut self) -> Result<Received> {
        if !self.started {
            return Err(invalid("The body is empty; send an archive.").with_detail("field", "body"));
        }
        if !self.tar.closed() && !self.tar.between() {
            return Err(invalid("The archive ends partway through an entry."));
        }
        let lacking: Vec<&str> = ENTRIES
            .iter()
            .copied()
            .filter(|name| !self.seen.contains(*name))
            .collect();
        if !lacking.is_empty() {
            return Err(invalid(format!(
                "The archive lacks {}, which every archive carries.",
                lacking.join(", ")
            ))
            .with_detail("entries", lacking));
        }
        if let Some(name) = self.disorder.take() {
            return Err(invalid(format!(
                "The archive carries {name} out of order: an archive holds {} in that order.",
                ENTRIES.join(", ")
            ))
            .with_detail("entry", name));
        }
        let rows = self
            .rows
            .take()
            .ok_or_else(|| Refusal::internal("a restore's row checks were lost"))?;
        let mut manifest = self.manifest.take().unwrap_or_default();
        let held = [
            rows.read[LineFile::Files.slot()],
            rows.read[LineFile::Items.slot()],
            rows.read[LineFile::Versions.slot()],
            rows.read[LineFile::Edges.slot()],
            rows.read[LineFile::Rows.slot()],
        ];
        for (((count, file), lines), counted) in COUNTED.into_iter().zip(held).zip(manifest.counts)
        {
            if lines as u64 != counted {
                return Err(invalid(format!(
                    "{MANIFEST} counts {counted} in {count}, and {file} holds {lines} lines."
                ))
                .with_detail("field", count));
            }
        }
        for (((_, count), lines), counted) in
            KINDS.iter().zip(rows.kinds).zip(manifest.instance_counts)
        {
            if lines != counted {
                return Err(invalid(format!(
                    "{MANIFEST} counts {counted} in {count}, and {INSTANCE} holds {lines} of them."
                ))
                .with_detail("field", *count));
            }
        }
        let mark_types = rows.mark_types();
        if self.blob_entries != manifest.blob_count {
            return Err(invalid(format!(
                "{MANIFEST} counts {} in blob_count, and the archive carries {} blobs/ entries.",
                manifest.blob_count, self.blob_entries
            ))
            .with_detail("field", "blob_count"));
        }
        let [
            Some(files),
            Some(instance),
            Some(items),
            Some(versions),
            Some(edges),
            Some(row_lines),
        ] = std::mem::take(&mut self.spools)
        else {
            return Err(Refusal::internal("a restore's spool was lost"));
        };
        manifest.files = rows.files;
        let registrations = Registrations {
            exported_at: manifest.created_at.take(),
            ..rows.registrations
        };
        Ok(Received {
            manifest,
            own_backup: false,
            unlisted: rows.unlisted,
            sorts: rows.sorts,
            registrations,
            spools: [files, instance, items, versions, edges, row_lines],
            snapshots: rows.snapshots,
            mark_types,
            item_ids: Ids(rows.items_held.into_keys().collect()),
            carried: std::mem::take(&mut self.carried),
            skipped: std::mem::take(&mut self.skipped),
            unknown_kinds: rows.unknown_kinds,
        })
    }
}

fn decode(decoder: &mut MultiGzDecoder<Splitter>, bytes: &[u8]) -> Result<()> {
    decoder.write_all(bytes).map_err(|_| why_undecoded(decoder))
}

fn decoded(mut decoder: MultiGzDecoder<Splitter>) -> Result<Rows> {
    if decoder.try_finish().is_err() {
        return Err(why_undecoded(&mut decoder));
    }
    let mut splitter = decoder
        .finish()
        .map_err(|_| Refusal::internal("a line file did not finish"))?;
    let last = std::mem::take(&mut splitter.pending);
    if splitter.take(&last).is_err() {
        return Err(splitter
            .failed
            .take()
            .unwrap_or_else(|| Refusal::internal("a line was refused")));
    }
    Ok(splitter.rows)
}

fn why_undecoded(decoder: &mut MultiGzDecoder<Splitter>) -> Refusal {
    let file = decoder.get_ref().file;
    let failed = decoder.get_mut().failed.take();
    failed.unwrap_or_else(|| not_gzip(file))
}

pub fn definitions_kept(
    committed: Arc<Catalog>,
    line_cap: usize,
    archive: &[u8],
    instance: &[Bytes],
) -> Result<(Vec<String>, Vec<String>)> {
    let mut rows = Rows::new(committed, 0, line_cap);
    rows.version = manifest(archive)?.version;
    let mut decoder = MultiGzDecoder::new(Splitter::new(LineFile::Instance, rows));
    for part in instance {
        decode(&mut decoder, part)?;
    }
    let rows = decoded(decoder)?;
    let (types, edge_types) = super::plan_registered(
        &rows.committed,
        &rows.registrations.types,
        &rows.registrations.edge_types,
    )?;
    Ok((types.kept, edge_types.kept))
}

/// A type that is not printable ASCII becomes no named type, as an upload naming none does.
fn served_type(mime: &str) -> String {
    if !mime.is_empty() && mime.bytes().all(|byte| (0x20..0x7f).contains(&byte)) {
        mime.to_string()
    } else {
        crate::app::blobs::DEFAULT_TYPE.to_string()
    }
}

fn manifest(bytes: &[u8]) -> Result<Manifest> {
    if let Some(pointer) = marfa_rules::json_text::ill_formed_at(bytes) {
        return Err(invalid(format!(
            "{MANIFEST} holds text at {pointer} with a surrogate escape that has no partner."
        ))
        .with_detail("entry", MANIFEST)
        .with_detail("pointer", pointer));
    }
    let Ok(Value::Object(held)) = serde_json::from_slice::<Value>(bytes) else {
        return Err(
            invalid(format!("{MANIFEST} is not a JSON object.")).with_detail("entry", MANIFEST)
        );
    };
    let written_by = held.get("written_by").and_then(Value::as_str);
    let writer = written_by.unwrap_or("a build that does not say");
    match held.get("format") {
        None => {
            return Err(invalid(format!(
                "This archive was written by {writer}, and its {MANIFEST} names no format, which only releases before 0.0.72 left out, so this build cannot read it."
            ))
            .with_detail("entry", MANIFEST)
            .with_detail("written_by", written_by));
        }
        Some(format) if format.as_str() != Some(FORMAT) => {
            return Err(invalid(format!(
                "{MANIFEST} names the format {format}, and this build reads only {FORMAT} archives."
            ))
            .with_detail("entry", MANIFEST)
            .with_detail("field", "format"));
        }
        Some(_) => {}
    }
    match held.get("version").and_then(Value::as_u64) {
        Some(version) if version > VERSION => Err(invalid(format!(
            "The archive is at version {version}, written by {writer}; this build reads archives up to version {VERSION}."
        ))
        .with_detail("entry", MANIFEST)
        .with_detail("version", version)
        .with_detail("written_by", written_by)),
        Some(version @ 1..=VERSION) => manifest_fields(&held, version),
        _ => Err(invalid(format!(
            "{MANIFEST} is missing or mistypes version, a whole number from 1 to {VERSION}."
        ))
        .with_detail("entry", MANIFEST)
        .with_detail(
            "errors",
            json!([{ "path": "/version", "message": "Must be a whole number from 1." }]),
        )),
    }
}

fn manifest_fields(held: &Map<String, Value>, version: u64) -> Result<Manifest> {
    let mut errors = Vec::new();
    let mut named: Vec<String> = Vec::new();
    let mut wrong = |name: String, message: &str| {
        errors.push(json!({ "path": format!("/{name}"), "message": message }));
        named.push(name);
    };
    if !held.get("written_by").is_some_and(Value::is_string) {
        wrong("written_by".into(), "Must be a string.");
    }
    let mut manifest = Manifest {
        version,
        ..Manifest::default()
    };
    for (at, (count, _)) in COUNTED.iter().enumerate() {
        match held.get(*count).and_then(Value::as_u64) {
            Some(counted) => manifest.counts[at] = counted,
            None => wrong((*count).into(), "Must be a non-negative integer."),
        }
    }
    for (at, (kind, count)) in KINDS.iter().enumerate() {
        if (version == 1 && SINCE_VERSION_2.contains(kind))
            || (version < 3 && SINCE_VERSION_3.contains(kind))
        {
            continue;
        }
        if UNCOUNTED_IS_NONE.contains(kind) && !held.contains_key(*count) {
            continue;
        }
        match held.get(*count).and_then(Value::as_u64) {
            Some(counted) => manifest.instance_counts[at] = counted,
            None => wrong((*count).into(), "Must be a non-negative integer."),
        }
    }
    match held.get("blob_count").and_then(Value::as_u64) {
        Some(counted) => manifest.blob_count = counted,
        None => wrong("blob_count".into(), "Must be a non-negative integer."),
    }
    manifest.instance_id = held
        .get("instance_id")
        .and_then(Value::as_str)
        .filter(|id| {
            uuid::Uuid::try_parse(id).is_ok_and(|parsed| parsed.hyphenated().to_string() == *id)
        })
        .map(str::to_string);
    manifest.created_at = held
        .get("created_at")
        .and_then(Value::as_str)
        .and_then(|text| time::rfc3339(text, "created_at").ok());
    match held.get("unreadable") {
        None => {}
        Some(Value::Array(named)) if named.iter().all(Value::is_string) => {
            manifest.unreadable = named
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect();
        }
        Some(_) => wrong("unreadable".into(), "Must be a list of strings."),
    }
    if !errors.is_empty() {
        return Err(invalid(format!(
            "{MANIFEST} is missing or mistypes {}.",
            named.join(", ")
        ))
        .with_detail("entry", MANIFEST)
        .with_detail("errors", errors));
    }
    Ok(manifest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unpaired_surrogate_is_mended_and_a_pair_is_kept() {
        let line = br#"{"item":{"id":"a","b":"x\ud83d y","c":"\ud83d\ude00","d":"\\ud83d"}}"#;
        let mended = String::from_utf8(mended(line)).unwrap();
        assert!(mended.contains(r#""x\ufffd y""#), "{mended}");
        assert!(mended.contains(r#""\ud83d\ude00""#), "{mended}");
        assert!(mended.contains(r#""\\ud83d""#), "{mended}");
        assert_eq!(
            named_by(LineFile::Items, line),
            Some(("Item", "a".to_string()))
        );
    }

    const COUNTS: &str = r#""file_count":0,"item_count":0,"version_count":0,"edge_count":0,"row_count":0,"blob_count":0,"type_count":0,"edge_type_count":0,"type_icon_count":0,"source_count":0,"setting_count":0,"enforcement_count":0,"connector_state_count":0,"connector_agreement_count":0"#;

    #[test]
    fn a_manifest_with_no_format_is_refused_naming_the_build_that_wrote_it() {
        let refused = manifest(br#"{"version":1,"written_by":"marfa-server 0.0.70","blobs":{}}"#)
            .unwrap_err();
        assert_eq!(
            refused.message,
            "This archive was written by marfa-server 0.0.70, and its manifest.json names no format, which only releases before 0.0.72 left out, so this build cannot read it."
        );
        let refused = manifest(br#"{"version":1}"#).unwrap_err();
        assert!(refused.message.contains("a build that does not say"));
        let other = manifest(br#"{"format":"tar","version":1}"#).unwrap_err();
        assert_eq!(other.details.unwrap()["field"], "format");
    }

    #[test]
    fn a_manifest_at_a_later_version_is_refused_and_one_at_none_is_mistyped() {
        let text = r#"{"format":"marfa-archive","version":7,"written_by":"marfa-server 9.0.0"}"#;
        let refused = manifest(text.as_bytes()).unwrap_err();
        assert!(
            refused.message.contains("up to version 6"),
            "{}",
            refused.message
        );
        let details = refused.details.unwrap();
        assert_eq!(details["version"], 7);
        assert_eq!(details["written_by"], "marfa-server 9.0.0");
        for version in ["0", "1.5", "\"1\"", "null"] {
            let text = format!(r#"{{"format":"marfa-archive","version":{version}}}"#);
            let refused = manifest(text.as_bytes()).unwrap_err();
            assert_eq!(refused.details.unwrap()["errors"][0]["path"], "/version");
        }
    }

    #[test]
    fn a_manifest_lacking_a_field_it_relies_on_is_refused_naming_each() {
        let bare = manifest(br#"{"format":"marfa-archive","version":1}"#).unwrap_err();
        let message = bare.message.to_string();
        for field in [
            "written_by",
            "file_count",
            "version_count",
            "setting_count",
            "enforcement_count",
            "blob_count",
        ] {
            assert!(message.contains(field), "{message}");
        }
        let whole =
            format!(r#"{{"format":"marfa-archive","version":1,"written_by":"x",{COUNTS}}}"#);
        assert!(manifest(whole.as_bytes()).is_ok());
        let second =
            format!(r#"{{"format":"marfa-archive","version":2,"written_by":"x",{COUNTS}}}"#);
        let refused = manifest(second.as_bytes()).unwrap_err();
        for field in ["plugin_count", "app_vendor_count"] {
            assert!(refused.message.contains(field), "{}", refused.message);
        }
        let second = format!(
            r#"{{"format":"marfa-archive","version":2,"written_by":"x",{COUNTS},"plugin_count":0,"app_vendor_count":0}}"#
        );
        assert!(manifest(second.as_bytes()).is_ok());
    }

    #[test]
    fn a_type_no_header_carries_is_kept_as_bytes_of_no_named_type() {
        assert_eq!(served_type("text/plain"), "text/plain");
        assert_eq!(
            served_type("text/caf\u{e9}"),
            crate::app::blobs::DEFAULT_TYPE
        );
        assert_eq!(served_type(""), crate::app::blobs::DEFAULT_TYPE);
    }

    #[test]
    fn ids_hold_lowercase_uuids_and_find_no_other_id() {
        let mut ids = Ids::default();
        assert!(ids.insert("01a1bdba-8640-72ba-b7d6-9e27d94e7540"));
        assert!(!ids.insert("01a1bdba-8640-72ba-b7d6-9e27d94e7540"));
        assert!(ids.contains("01a1bdba-8640-72ba-b7d6-9e27d94e7540"));
        assert!(!ids.contains("not-a-uuid"));
        assert!(!ids.contains("01A1BDBA-8640-72BA-B7D6-9E27D94E7540"));
        assert_eq!(
            ids.each().collect::<Vec<_>>(),
            ["01a1bdba-8640-72ba-b7d6-9e27d94e7540"]
        );
    }
}
