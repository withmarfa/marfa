//! A plugin connector's section and the owner's mapping of what each of its kinds brings.

use crate::pointer::token;
use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

use crate::catalog::Catalog;
use crate::fit::{Fit, fit, refused_words};
use crate::schema::Problem;

pub const TIERS: [&str; 2] = ["feed", "library"];
pub const DEFAULT_TIER: &str = "feed";
const DIRECTIONS: [&str; 3] = ["in", "out", "both"];
const ENTRY_MEMBERS: [&str; 8] = [
    "enabled",
    "target_type",
    "tier",
    "status_overrides",
    "fields",
    "tags",
    "favorite",
    "owner_items",
];
/// A plugin's `default_mapping` leaves out `target_type`, which the type map alone decides, and the owner's `tags`, `favorite` and `owner_items`.
const DEFAULT_MEMBERS: [&str; 4] = ["enabled", "tier", "status_overrides", "fields"];
const TEXT_FIELD: &str = "string";

#[derive(Clone, Debug, PartialEq)]
pub struct Kind {
    pub name: String,
    pub own_type: String,
    pub direction: String,
    pub tags: bool,
    pub favorite: bool,
    default: Entry,
    default_fields: bool,
}

impl Kind {
    pub fn two_way(&self) -> bool {
        self.direction == "both"
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Connector {
    pub source: String,
    pub kinds: Vec<Kind>,
}

impl Connector {
    pub fn kind(&self, name: &str) -> Option<&Kind> {
        self.kinds.iter().find(|kind| kind.name == name)
    }

    pub fn owns(&self, type_id: &str) -> bool {
        self.kinds.iter().any(|kind| kind.own_type == type_id)
    }
}

fn own_entry(own_type: &str) -> Entry {
    Entry {
        enabled: true,
        target_type: own_type.to_string(),
        tier: DEFAULT_TIER.to_string(),
        status_overrides: BTreeMap::new(),
        fields: BTreeMap::new(),
        tags: None,
        favorite: None,
        owner_items: None,
    }
}

pub(crate) fn read_default(
    value: Option<&Value>,
    own_type: &str,
    at: &str,
    problems: &mut Vec<Problem>,
) -> Option<(Entry, bool)> {
    match value {
        None | Some(Value::Null) => Some((own_entry(own_type), false)),
        Some(value) => {
            let fields = value.get("fields").is_some();
            let allowed = Declared::NONE;
            read_entry(
                value,
                own_entry(own_type),
                at,
                &DEFAULT_MEMBERS,
                allowed,
                problems,
            )
            .map(|entry| (entry, fields))
        }
    }
}

/// The connector a bundle's `connector` object names, or none where it does not read as one.
pub fn connector_of(bundle: &Map<String, Value>) -> Option<Connector> {
    let section = bundle.get("connector")?.as_object()?;
    let source = section.get("source")?.as_str()?;
    if source.is_empty() {
        return None;
    }
    let mut kinds: Vec<Kind> = Vec::new();
    for held in section.get("kinds")?.as_array()? {
        let held = held.as_object()?;
        let name = held.get("name")?.as_str()?;
        let own_type = held.get("type")?.as_str()?;
        let direction = held.get("direction")?.as_str()?;
        if name.is_empty() || !DIRECTIONS.contains(&direction) {
            return None;
        }
        if kinds.iter().any(|kind| kind.name == name) {
            return None;
        }
        let (default, default_fields) =
            read_default(held.get("default_mapping"), own_type, "", &mut Vec::new())?;
        let declares = |key: &str| match held.get(key) {
            None => Some(false),
            Some(value) => value.as_bool(),
        };
        kinds.push(Kind {
            name: name.to_string(),
            own_type: own_type.to_string(),
            direction: direction.to_string(),
            tags: declares("tags")?,
            favorite: declares("favorite")?,
            default,
            default_fields,
        });
    }
    Some(Connector {
        source: source.to_string(),
        kinds,
    })
}

#[derive(Clone, Debug, PartialEq)]
pub enum Field {
    From(String),
    Fixed(Value),
    Template(String),
}

impl Field {
    fn to_json(&self) -> Value {
        match self {
            Field::From(name) => json!({ "from": name }),
            Field::Fixed(value) => json!({ "fixed": value }),
            Field::Template(text) => json!({ "template": text }),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Tags {
    Marfa,
    Dropped,
    Field(String),
}

impl Tags {
    fn to_json(&self) -> Value {
        match self {
            Tags::Marfa => json!("marfa"),
            Tags::Dropped => json!("none"),
            Tags::Field(name) => json!({ "field": name }),
        }
    }

    fn of(value: &Value) -> Option<Tags> {
        match value {
            Value::String(word) if word == "marfa" => Some(Tags::Marfa),
            Value::String(word) if word == "none" => Some(Tags::Dropped),
            Value::Object(held) if held.len() == 1 => held
                .get("field")?
                .as_str()
                .map(|name| Tags::Field(name.to_string())),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
struct Declared {
    tags: bool,
    favorite: bool,
    owner_items: bool,
}

impl Declared {
    const NONE: Declared = Declared {
        tags: false,
        favorite: false,
        owner_items: false,
    };
    const ALL: Declared = Declared {
        tags: true,
        favorite: true,
        owner_items: true,
    };
}

/// `tags` and `favorite` are `Some` only for a kind that declares them, `owner_items` only for a two-way kind.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub enabled: bool,
    pub target_type: String,
    pub tier: String,
    pub status_overrides: BTreeMap<String, String>,
    pub fields: BTreeMap<String, Field>,
    pub tags: Option<Tags>,
    pub favorite: Option<bool>,
    pub owner_items: Option<bool>,
}

impl Entry {
    pub fn to_json(&self) -> Value {
        let fields: Map<String, Value> = self
            .fields
            .iter()
            .map(|(name, field)| (name.clone(), field.to_json()))
            .collect();
        let mut held = json!({
            "enabled": self.enabled,
            "target_type": self.target_type,
            "tier": self.tier,
            "status_overrides": self.status_overrides,
            "fields": fields,
        });
        if let Some(tags) = &self.tags {
            held["tags"] = tags.to_json();
        }
        if let Some(favorite) = self.favorite {
            held["favorite"] = json!(favorite);
        }
        if let Some(owner_items) = self.owner_items {
            held["owner_items"] = json!(owner_items);
        }
        held
    }
}

pub type Kinds = BTreeMap<String, Entry>;

pub fn kinds_json(kinds: &Kinds) -> Value {
    Value::Object(
        kinds
            .iter()
            .map(|(name, entry)| (name.clone(), entry.to_json()))
            .collect(),
    )
}

fn problem(path: &str, message: impl Into<String>) -> Problem {
    Problem {
        path: path.to_string(),
        code: "invalid",
        message: message.into(),
        hint: None,
    }
}

pub(crate) fn identity(
    own_type: &str,
    target_type: &str,
    catalog: &Catalog,
) -> BTreeMap<String, Field> {
    let own = catalog.resolved(own_type).unwrap_or_default();
    catalog
        .resolved(target_type)
        .unwrap_or_default()
        .iter()
        .filter(|(name, taking)| {
            own.get(*name)
                .is_some_and(|held| fit(held, taking) == Fit::Every)
        })
        .map(|(name, _)| (name.clone(), Field::From(name.clone())))
        .collect()
}

/// What a kind holds where no mapping names it. Fields it does not name are those both types declare alike enough to fill, which only `catalog` knows; without one they are left empty.
pub fn default_entry(kind: &Kind, catalog: Option<&Catalog>) -> Entry {
    let mut entry = kind.default.clone();
    entry.tags = kind.tags.then_some(Tags::Marfa);
    entry.favorite = kind.favorite.then_some(true);
    entry.owner_items = kind.two_way().then_some(false);
    if !kind.default_fields {
        entry.fields = catalog
            .map(|catalog| identity(&kind.own_type, &entry.target_type, catalog))
            .unwrap_or_default();
    }
    entry
}

fn read_entry(
    value: &Value,
    base: Entry,
    at: &str,
    members: &[&str],
    declared: Declared,
    problems: &mut Vec<Problem>,
) -> Option<Entry> {
    let path = |member: &str| format!("{at}{member}");
    let Some(held) = value.as_object() else {
        problems.push(problem(at, "Must be an object."));
        return None;
    };
    let before = problems.len();
    let takes = |member: &str| {
        members.contains(&member)
            && match member {
                "tags" => declared.tags,
                "favorite" => declared.favorite,
                "owner_items" => declared.owner_items,
                _ => true,
            }
    };
    for member in held.keys() {
        if !takes(member) {
            let named_by_mapping = matches!(member.as_str(), "tags" | "favorite")
                && members.contains(&member.as_str());
            let one_way = member == "owner_items" && members.contains(&member.as_str());
            problems.push(problem(
                &path(&format!("/{}", token(member))),
                if one_way {
                    "Is set only on a kind whose direction is both."
                } else if named_by_mapping {
                    "Is not declared by this kind."
                } else if ENTRY_MEMBERS.contains(&member.as_str()) {
                    "Is not set by a plugin's default mapping."
                } else {
                    "Is not a member of a kind's mapping."
                },
            ));
        }
    }
    let held: Map<String, Value> = held
        .iter()
        .filter(|(member, _)| takes(member))
        .map(|(member, value)| (member.clone(), value.clone()))
        .collect();
    let mut entry = base;
    match held.get("enabled") {
        None => {}
        Some(Value::Bool(enabled)) => entry.enabled = *enabled,
        Some(_) => problems.push(problem(&path("/enabled"), "Must be true or false.")),
    }
    match held.get("target_type") {
        None => {}
        Some(Value::String(target)) => entry.target_type = target.clone(),
        Some(_) => problems.push(problem(&path("/target_type"), "Must be a type identifier.")),
    }
    match held.get("tier").map(Value::as_str) {
        None => {}
        Some(Some(tier)) if TIERS.contains(&tier) => entry.tier = tier.to_string(),
        Some(_) => problems.push(problem(&path("/tier"), "Must be feed or library.")),
    }
    match held.get("status_overrides") {
        None => {}
        Some(Value::Object(overrides)) => {
            let mut read = BTreeMap::new();
            for (word, to) in overrides {
                match to.as_str() {
                    Some(to) => {
                        read.insert(word.clone(), to.to_string());
                    }
                    None => problems.push(problem(
                        &path(&format!("/status_overrides/{}", token(word))),
                        "Must be a status word.",
                    )),
                }
            }
            entry.status_overrides = read;
        }
        Some(_) => problems.push(problem(
            &path("/status_overrides"),
            "Must be an object of status words.",
        )),
    }
    match held.get("tags") {
        None => {}
        Some(value) => match Tags::of(value) {
            Some(tags) => entry.tags = Some(tags),
            None => problems.push(problem(
                &path("/tags"),
                "Must be marfa, none, or an object holding field as text.",
            )),
        },
    }
    match held.get("favorite") {
        None => {}
        Some(Value::Bool(favorite)) => entry.favorite = Some(*favorite),
        Some(_) => problems.push(problem(&path("/favorite"), "Must be true or false.")),
    }
    match held.get("owner_items") {
        None => {}
        Some(Value::Bool(owner_items)) => entry.owner_items = Some(*owner_items),
        Some(_) => problems.push(problem(&path("/owner_items"), "Must be true or false.")),
    }
    match held.get("fields") {
        None => {}
        Some(Value::Object(fields)) => {
            let mut read = BTreeMap::new();
            for (name, field) in fields {
                match field_of(field) {
                    Some(field) => {
                        read.insert(name.clone(), field);
                    }
                    None => problems.push(problem(
                        &path(&format!("/fields/{}", token(name))),
                        "Must be an object holding exactly one of from, fixed or template.",
                    )),
                }
            }
            entry.fields = read;
        }
        Some(_) => problems.push(problem(&path("/fields"), "Must be an object.")),
    }
    (problems.len() == before).then_some(entry)
}

fn field_of(value: &Value) -> Option<Field> {
    let held = value.as_object()?;
    if held.len() != 1 {
        return None;
    }
    let (key, value) = held.iter().next()?;
    match (key.as_str(), value) {
        ("from", Value::String(name)) => Some(Field::From(name.clone())),
        ("fixed", value) => Some(Field::Fixed(value.clone())),
        ("template", Value::String(text)) => Some(Field::Template(text.clone())),
        _ => None,
    }
}

/// A saved entry over its default. On a new target, the default's `fields` and
/// `status_overrides` were made for the kind's own type: left out, they are the fields
/// `identity` fills and no overrides.
fn read_named(
    value: &Value,
    default: Entry,
    kind: &Kind,
    catalog: &Catalog,
    at: &str,
    problems: &mut Vec<Problem>,
) -> Option<Entry> {
    let declared = Declared {
        tags: kind.tags,
        favorite: kind.favorite,
        owner_items: kind.two_way(),
    };
    let mut entry = read_entry(value, default, at, &ENTRY_MEMBERS, declared, problems)?;
    let own_target = entry.target_type == kind.own_type;
    if !own_target {
        if value.get("fields").is_none() {
            entry.fields = identity(&kind.own_type, &entry.target_type, catalog);
        }
        if value.get("status_overrides").is_none() {
            entry.status_overrides.clear();
        }
    }
    if let Some(Tags::Field(name)) = &entry.tags
        && value.get("fields").is_none()
    {
        entry.fields.remove(name);
    }
    Some(entry)
}

/// A mapping as `PUT` sends it: its `version` and an entry for every kind, a kind or member it leaves out taken from the default. Judged only for its shape.
pub fn read_body(
    body: &Value,
    connector: &Connector,
    catalog: &Catalog,
) -> Result<(i64, Kinds), Vec<Problem>> {
    let mut problems = Vec::new();
    let Some(held) = body.as_object() else {
        return Err(vec![problem(
            "",
            "Must be an object holding version and kinds.",
        )]);
    };
    for member in held.keys() {
        if member != "version" && member != "kinds" {
            problems.push(problem(
                &format!("/{}", token(member)),
                "Is not a member of a mapping.",
            ));
        }
    }
    let version = held.get("version").and_then(Value::as_i64);
    if version.is_none_or(|version| version < 0) {
        problems.push(problem(
            "/version",
            "Must be the version of the mapping read.",
        ));
    }
    let empty = Map::new();
    let named = match held.get("kinds") {
        Some(Value::Object(named)) => named,
        _ => {
            problems.push(problem("/kinds", "Must be an object keyed by kind."));
            &empty
        }
    };
    for name in named.keys() {
        if connector.kind(name).is_none() {
            problems.push(problem(
                &format!("/kinds/{}", token(name)),
                "Is not a kind this connector brings.",
            ));
        }
    }
    let mut kinds = Kinds::new();
    for kind in &connector.kinds {
        let default = default_entry(kind, Some(catalog));
        let entry = match named.get(&kind.name) {
            None => Some(default),
            Some(value) => read_named(
                value,
                default,
                kind,
                catalog,
                &format!("/kinds/{}", token(&kind.name)),
                &mut problems,
            ),
        };
        if let Some(entry) = entry {
            kinds.insert(kind.name.clone(), entry);
        }
    }
    match version {
        Some(version) if problems.is_empty() => Ok((version, kinds)),
        _ => Err(problems),
    }
}

/// A stored mapping's entries, by kind. `None` where it does not read.
pub fn stored(value: &Value) -> Option<Kinds> {
    let held = value.as_object()?;
    let mut kinds = Kinds::new();
    for (name, value) in held {
        let mut problems = Vec::new();
        let entry = read_entry(
            value,
            own_entry(""),
            name,
            &ENTRY_MEMBERS,
            Declared::ALL,
            &mut problems,
        )?;
        if entry.target_type.is_empty() {
            return None;
        }
        kinds.insert(name.clone(), entry);
    }
    Some(kinds)
}

/// An archived mapping's `kinds` as `connector` now declares them, without the kinds it no longer names or the choices a kind no longer offers.
pub fn declared_kinds(kinds: &Value, connector: &Connector) -> Value {
    let Some(held) = kinds.as_object() else {
        return kinds.clone();
    };
    Value::Object(
        held.iter()
            .filter_map(|(name, entry)| {
                let kind = connector.kind(name)?;
                let mut entry = entry.clone();
                if let Some(members) = entry.as_object_mut() {
                    if !kind.tags {
                        members.remove("tags");
                    }
                    if !kind.favorite {
                        members.remove("favorite");
                    }
                    if !kind.two_way() {
                        members.remove("owner_items");
                    }
                }
                Some((name.clone(), entry))
            })
            .collect(),
    )
}

/// The mapping in force: the stored entry of each kind the connector brings, else its default.
pub fn in_force(stored: Option<&Kinds>, connector: &Connector, catalog: Option<&Catalog>) -> Kinds {
    connector
        .kinds
        .iter()
        .map(|kind| {
            let default = default_entry(kind, catalog);
            let entry = match stored.and_then(|stored| stored.get(&kind.name)) {
                None => default,
                Some(held) => Entry {
                    tags: default
                        .tags
                        .map(|_| held.tags.clone().unwrap_or(Tags::Marfa)),
                    favorite: default.favorite.map(|_| held.favorite.unwrap_or(true)),
                    owner_items: default
                        .owner_items
                        .map(|_| held.owner_items.unwrap_or(false)),
                    ..held.clone()
                },
            };
            (kind.name.clone(), entry)
        })
        .collect()
}

fn field_type(definition: &Value) -> Option<&str> {
    definition.get("type").and_then(Value::as_str)
}

/// Each enabled kind judged against the types as `catalog` holds them. A `from` that `stored`, the
/// mapping saved before, already holds is not judged for its fit. `may_write` says whether the
/// caller saving the mapping may write a type.
pub fn judge(
    kinds: &Kinds,
    stored: Option<&Kinds>,
    connector: &Connector,
    catalog: &Catalog,
    may_write: impl Fn(&str) -> bool,
) -> Vec<Problem> {
    let mut problems = Vec::new();
    for kind in &connector.kinds {
        if let Some(entry) = kinds.get(&kind.name).filter(|entry| entry.enabled) {
            let at = format!("/kinds/{}", token(&kind.name));
            judge_entry(
                &kind.own_type,
                entry,
                stored.and_then(|stored| stored.get(&kind.name)),
                &at,
                catalog,
                &may_write,
                &mut problems,
            );
            judge_owner_items(connector, entry, &at, &mut problems);
        }
    }
    problems
}

/// What `judge` refuses because it decides what the connector's key may write, whatever the types now declare.
pub fn judge_reach(
    kinds: &Kinds,
    connector: &Connector,
    may_write: impl Fn(&str) -> bool,
) -> Vec<Problem> {
    let mut problems = Vec::new();
    for (name, entry) in kinds.iter().filter(|(_, entry)| entry.enabled) {
        let at = format!("/kinds/{}", token(name));
        if !within_reach(&entry.target_type, &may_write) {
            problems.push(target_refused(&at));
        }
        judge_owner_items(connector, entry, &at, &mut problems);
    }
    problems
}

fn within_reach(target: &str, may_write: &impl Fn(&str) -> bool) -> bool {
    target.split('.').next() != Some("system") && may_write(target)
}

fn target_refused(at: &str) -> Problem {
    problem(
        &format!("{at}/target_type"),
        "Must be a registered type you may write, outside system.",
    )
}

// The key's type map alone decides a connector's own types, so the choice could neither open nor close them.
fn judge_owner_items(connector: &Connector, entry: &Entry, at: &str, problems: &mut Vec<Problem>) {
    if entry.owner_items == Some(true) && connector.owns(&entry.target_type) {
        problems.push(problem(
            &format!("{at}/owner_items"),
            "Is set only where the target type is none of the connector's own types.",
        ));
    }
}

pub fn read_draft(
    value: &Value,
    stored: Option<&Kinds>,
    connector: &Connector,
    kind: &Kind,
    catalog: &Catalog,
    at: &str,
    may_write: impl Fn(&str) -> bool,
) -> Result<Entry, Vec<Problem>> {
    let mut problems = Vec::new();
    let base = default_entry(kind, Some(catalog));
    let Some(entry) = read_named(value, base, kind, catalog, at, &mut problems) else {
        return Err(problems);
    };
    if entry.enabled {
        judge_entry(
            &kind.own_type,
            &entry,
            stored.and_then(|stored| stored.get(&kind.name)),
            at,
            catalog,
            &may_write,
            &mut problems,
        );
        judge_owner_items(connector, &entry, at, &mut problems);
    }
    if problems.is_empty() {
        Ok(entry)
    } else {
        Err(problems)
    }
}

fn listed(words: &[String]) -> String {
    const NAMED: usize = 3;
    let named = words[..words.len().min(NAMED)].join(", ");
    match words.len().saturating_sub(NAMED) {
        0 => named,
        more => format!("{named} and {more} more"),
    }
}

fn misfit(held: &Value, definition: &Value, from: &str, to: &str) -> Option<String> {
    let refused = refused_words(held, definition);
    let fault = if !refused.is_empty() {
        format!(
            "{to} refuses words that {from} can hold: {}.",
            listed(&refused)
        )
    } else if fit(held, definition) == Fit::Never {
        format!("{to} takes no value that {from} holds.")
    } else {
        return None;
    };
    Some(format!(
        "{fault} Choose another field or a fixed value, or leave it out."
    ))
}

pub(crate) fn judge_entry(
    own_type: &str,
    entry: &Entry,
    stored: Option<&Entry>,
    at: &str,
    catalog: &Catalog,
    may_write: &impl Fn(&str) -> bool,
    problems: &mut Vec<Problem>,
) {
    let target = entry.target_type.as_str();
    if !catalog.known(target) || !within_reach(target, may_write) {
        problems.push(target_refused(at));
        return;
    }
    let own = catalog.resolved(own_type).unwrap_or_default();
    let fields = catalog.resolved(target).unwrap_or_default();
    // A kind that is off was stored unjudged, so turning it on judges it whole.
    let stored = stored.filter(|held| held.enabled && held.target_type == target);
    for (name, field) in &entry.fields {
        let path = format!("{at}/fields/{}", token(name));
        let Some(definition) = fields.get(name) else {
            problems.push(problem(
                &path,
                format!("{target} declares no field {name}."),
            ));
            continue;
        };
        match field {
            Field::From(from) => {
                let refused = match own.get(from) {
                    None => Some(format!("{own_type} declares no field {from}.")),
                    Some(_) if stored.is_some_and(|held| held.fields.get(name) == Some(field)) => {
                        None
                    }
                    Some(held) => misfit(
                        held,
                        definition,
                        &format!("{from} of {own_type}"),
                        &format!("{name} of {target}"),
                    ),
                };
                problems.extend(refused.map(|message| problem(&format!("{path}/from"), message)));
            }
            Field::Fixed(value) => {
                let mut single = Map::new();
                single.insert(name.clone(), value.clone());
                if let Err(refused) = catalog.validate_properties(target, &single, false) {
                    problems.push(problem(&format!("{path}/fixed"), refused.message));
                }
            }
            Field::Template(_) if field_type(definition) != Some(TEXT_FIELD) => {
                problems.push(problem(
                    &format!("{path}/template"),
                    "A template fills only a field of type string.",
                ));
            }
            _ => {}
        }
    }
    let tags_field = match &entry.tags {
        Some(Tags::Field(name)) => Some(name),
        _ => None,
    };
    if let Some(name) = tags_field {
        let holds_text_list = fields.get(name).is_some_and(|definition| {
            field_type(definition) == Some("array")
                && definition.get("items_type").and_then(Value::as_str) == Some(TEXT_FIELD)
        });
        if !holds_text_list {
            problems.push(problem(
                &format!("{at}/tags/field"),
                format!("{target} declares no list of text named {name}."),
            ));
        }
        if entry.fields.contains_key(name) {
            problems.push(problem(
                &format!("{at}/fields/{}", token(name)),
                "Is filled by tags; a field has one writer.",
            ));
        }
    }
    for (name, definition) in &fields {
        let required = definition.get("required").and_then(Value::as_bool) == Some(true);
        let path = format!("{at}/fields/{}", token(name));
        let filled = tags_field == Some(name)
            || match entry.fields.get(name) {
                Some(Field::From(_) | Field::Fixed(_)) => true,
                Some(Field::Template(_)) => field_type(definition) == Some(TEXT_FIELD),
                None => false,
            };
        if required
            && !filled
            && !problems.iter().any(|held| {
                held.path
                    .strip_prefix(&path)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
            })
        {
            problems.push(problem(
                &path,
                format!("{target} requires {name}; give it a field or a fixed value."),
            ));
        }
    }
    let own_status = catalog.status_field(own_type);
    let target_status = catalog.status_field(target);
    for (word, to) in &entry.status_overrides {
        let declares = |status: &Option<crate::catalog::StatusField>, word: &str| {
            status
                .as_ref()
                .is_some_and(|status| status.group_of(&json!(word)).is_some())
        };
        if !declares(&own_status, word) || !declares(&target_status, to) {
            problems.push(problem(
                &format!("{at}/status_overrides/{}", token(word)),
                format!(
                    "Maps a status word of {own_type} to one of {target}; one of them declares no such word."
                ),
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connector() -> Connector {
        connector_of(
            json!({ "connector": { "source": "trk", "kinds": [
                { "name": "issue", "type": "trk.issue", "direction": "in" },
                { "name": "note", "type": "trk.note", "direction": "both",
                  "default_mapping": { "tier": "library" } },
            ] } })
            .as_object()
            .unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn a_connector_section_reads_only_whole() {
        assert_eq!(connector().kinds.len(), 2);
        let section =
            |connector: Value| connector_of(json!({ "connector": connector }).as_object().unwrap());
        assert!(section(json!({ "source": "", "kinds": [] })).is_none());
        assert!(section(json!({ "source": "s", "kinds": [{ "name": "a", "type": "t", "direction": "sideways" }] })).is_none());
        assert!(
            section(json!({ "source": "s", "kinds": [
            { "name": "a", "type": "t", "direction": "in" },
            { "name": "a", "type": "u", "direction": "in" },
        ] }))
            .is_none()
        );
        assert!(section(json!({ "anything": [1] })).is_none());
    }

    #[test]
    fn a_kind_no_mapping_names_takes_its_default_mapping_over_its_own_type_at_the_feed() {
        let kinds = in_force(None, &connector(), None);
        let issue = &kinds["issue"];
        assert_eq!(
            (
                issue.enabled,
                issue.target_type.as_str(),
                issue.tier.as_str()
            ),
            (true, "trk.issue", "feed")
        );
        let note = &kinds["note"];
        assert_eq!(
            (note.enabled, note.target_type.as_str(), note.tier.as_str()),
            (true, "trk.note", "library")
        );
    }

    #[test]
    fn a_body_names_each_fault_of_its_shape() {
        let catalog = Catalog::empty();
        let faults = read_body(
            &json!({ "version": 0, "kinds": {
                "issue": { "tier": "archive", "fields": { "a": { "from": "x", "fixed": 1 } } },
                "ghost": {},
            } }),
            &connector(),
            &catalog,
        )
        .unwrap_err();
        let mut paths: Vec<&str> = faults.iter().map(|fault| fault.path.as_str()).collect();
        paths.sort_unstable();
        assert_eq!(
            paths,
            ["/kinds/ghost", "/kinds/issue/fields/a", "/kinds/issue/tier"]
        );
    }

    #[test]
    fn a_refusal_names_three_words_then_counts_the_rest() {
        let words = |count: usize| (0..count).map(|at| format!("w{at}")).collect::<Vec<_>>();
        assert_eq!(listed(&words(3)), "w0, w1, w2");
        assert_eq!(listed(&words(7)), "w0, w1, w2 and 4 more");
    }

    #[test]
    fn a_stored_mapping_reads_back_as_written() {
        let catalog = Catalog::empty();
        let (_, kinds) = read_body(
            &json!({ "version": 3, "kinds": { "issue": { "target_type": "core.task", "fields": { "title": { "template": "{{ title }}" } } } } }),
            &connector(),
            &catalog,
        )
        .unwrap();
        assert_eq!(stored(&kinds_json(&kinds)), Some(kinds));
        assert_eq!(stored(&json!({ "issue": { "tier": "x" } })), None);
    }

    #[test]
    fn a_kind_saved_on_a_new_target_drops_its_own_status_overrides_unless_it_names_them() {
        let connector = connector_of(
            json!({ "connector": { "source": "trk", "kinds": [
                { "name": "issue", "type": "trk.issue", "direction": "in",
                  "default_mapping": { "status_overrides": { "open": "todo" } } },
            ] } })
            .as_object()
            .unwrap(),
        )
        .unwrap();
        let catalog = Catalog::empty();
        let issue = |entry: Value| {
            read_body(
                &json!({ "version": 0, "kinds": { "issue": entry } }),
                &connector,
                &catalog,
            )
            .unwrap()
            .1["issue"]
                .status_overrides
                .clone()
        };
        let open = BTreeMap::from([("open".to_string(), "todo".to_string())]);
        assert_eq!(issue(json!({ "tier": "library" })), open);
        assert!(issue(json!({ "target_type": "core.task" })).is_empty());
        assert_eq!(
            issue(json!({ "target_type": "core.task", "status_overrides": { "open": "todo" } })),
            open
        );
    }

    fn tagging() -> Connector {
        connector_of(
            json!({ "connector": { "source": "trk", "kinds": [
                { "name": "mark", "type": "trk.mark", "direction": "both", "tags": true, "favorite": true },
                { "name": "page", "type": "trk.page", "direction": "in", "tags": true },
                { "name": "plain", "type": "trk.plain", "direction": "in" },
                { "name": "off", "type": "trk.off", "direction": "in", "tags": true,
                  "default_mapping": { "enabled": false } },
            ] } })
            .as_object()
            .unwrap(),
        )
        .unwrap()
    }

    #[test]
    fn a_kind_answers_tags_and_favorite_only_where_it_declares_them() {
        let kinds = kinds_json(&in_force(None, &tagging(), None));
        assert_eq!(kinds["mark"]["tags"], json!("marfa"));
        assert_eq!(kinds["mark"]["favorite"], json!(true));
        assert_eq!(kinds["page"]["tags"], json!("marfa"));
        assert!(kinds["page"].get("favorite").is_none());
        assert!(kinds["plain"].get("tags").is_none());
        assert!(kinds["plain"].get("favorite").is_none());
        assert_eq!(kinds["off"]["enabled"], json!(false));
        assert_eq!(kinds["mark"]["enabled"], json!(true));
    }

    #[test]
    fn a_save_names_where_tags_land_and_leaves_out_what_it_does_not_change() {
        let catalog = Catalog::empty();
        let read = |entry: Value| {
            read_body(
                &json!({ "version": 0, "kinds": { "mark": entry } }),
                &tagging(),
                &catalog,
            )
        };
        let kind = |entry: Value| read(entry).unwrap().1.remove("mark").unwrap();
        let held = kind(json!({ "tags": { "field": "keywords" }, "favorite": false }));
        assert_eq!(held.tags, Some(Tags::Field("keywords".into())));
        assert_eq!(held.favorite, Some(false));
        assert_eq!(kind(json!({ "tags": "none" })).favorite, Some(true));
        assert_eq!(kind(json!({})).tags, Some(Tags::Marfa));
        let mut bad: Vec<String> = Vec::new();
        for entry in [
            json!({ "tags": true }),
            json!({ "tags": "elsewhere" }),
            json!({ "tags": { "field": 4 } }),
            json!({ "tags": { "field": "a", "also": "b" } }),
            json!({ "tags": {} }),
            json!({ "favorite": "yes" }),
        ] {
            let faults = read(entry.clone()).unwrap_err();
            assert_eq!(faults.len(), 1, "{entry}");
            bad.push(faults[0].path.clone());
        }
        assert_eq!(
            bad,
            [
                "/kinds/mark/tags",
                "/kinds/mark/tags",
                "/kinds/mark/tags",
                "/kinds/mark/tags",
                "/kinds/mark/tags",
                "/kinds/mark/favorite",
            ]
        );
    }

    #[test]
    fn a_save_that_leaves_fields_out_drops_the_tags_field_from_a_plugins_default_fields() {
        let connector = connector_of(
            json!({ "connector": { "source": "trk", "kinds": [
                { "name": "mark", "type": "trk.mark", "direction": "both", "tags": true,
                  "default_mapping": { "fields": {
                    "title": { "from": "title" },
                    "keywords": { "from": "keywords" },
                } } },
            ] } })
            .as_object()
            .unwrap(),
        )
        .unwrap();
        let catalog = Catalog::empty();
        let fields = |entry: Value| {
            let kinds = read_body(
                &json!({ "version": 0, "kinds": { "mark": entry } }),
                &connector,
                &catalog,
            )
            .unwrap()
            .1;
            kinds["mark"].fields.keys().cloned().collect::<Vec<_>>()
        };
        assert_eq!(
            fields(json!({ "tags": { "field": "keywords" } })),
            ["title"]
        );
        assert_eq!(
            fields(json!({ "tags": { "field": "keywords" }, "fields": {
                "keywords": { "from": "keywords" } } })),
            ["keywords"],
            "a field the save names is left for the judge to refuse"
        );
        assert_eq!(fields(json!({ "tags": "none" })), ["keywords", "title"]);
    }

    #[test]
    fn an_archived_mapping_keeps_only_the_kinds_and_members_the_connector_declares() {
        let kinds = json!({
            "mark": { "tags": "none", "favorite": false, "tier": "library" },
            "page": { "tags": "none", "favorite": false },
            "gone": { "tier": "library" },
            "plain": "not an entry",
        });
        assert_eq!(
            declared_kinds(&kinds, &tagging()),
            json!({
                "mark": { "tags": "none", "favorite": false, "tier": "library" },
                "page": { "tags": "none" },
                "plain": "not an entry",
            })
        );
        assert_eq!(declared_kinds(&json!([1]), &tagging()), json!([1]));
    }

    #[test]
    fn only_a_two_way_kind_holds_the_owner_items_choice_off_until_a_save_names_it() {
        let catalog = Catalog::empty();
        let kinds = kinds_json(&in_force(None, &tagging(), None));
        assert_eq!(kinds["mark"]["owner_items"], json!(false));
        assert!(kinds["page"].get("owner_items").is_none());

        let read = |kinds: Value| {
            read_body(
                &json!({ "version": 0, "kinds": kinds }),
                &tagging(),
                &catalog,
            )
        };
        let (_, saved) = read(json!({ "mark": { "owner_items": true } })).unwrap();
        assert_eq!(saved["mark"].owner_items, Some(true));
        let stored = stored(&kinds_json(&saved)).unwrap();
        assert_eq!(
            in_force(Some(&stored), &tagging(), None)["mark"].owner_items,
            Some(true)
        );
        let refused = read(json!({ "page": { "owner_items": false } })).unwrap_err();
        assert_eq!(refused[0].path, "/kinds/page/owner_items");

        let one_way = connector_of(
            json!({ "connector": { "source": "trk", "kinds": [
                { "name": "mark", "type": "trk.mark", "direction": "in" },
            ] } })
            .as_object()
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            in_force(Some(&stored), &one_way, None)["mark"].owner_items,
            None
        );
        assert!(
            declared_kinds(&kinds_json(&saved), &one_way)["mark"]
                .get("owner_items")
                .is_none()
        );

        let mut problems = Vec::new();
        judge_owner_items(&tagging(), &saved["mark"], "/kinds/mark", &mut problems);
        assert_eq!(problems[0].path, "/kinds/mark/owner_items");
    }

    #[test]
    fn a_save_refuses_tags_and_favorite_on_a_kind_that_does_not_declare_them() {
        let catalog = Catalog::empty();
        let faults = read_body(
            &json!({ "version": 0, "kinds": {
                "page": { "tags": "none", "favorite": true },
                "plain": { "tags": "marfa" },
            } }),
            &tagging(),
            &catalog,
        )
        .unwrap_err();
        let mut paths: Vec<&str> = faults.iter().map(|fault| fault.path.as_str()).collect();
        paths.sort_unstable();
        assert_eq!(paths, ["/kinds/page/favorite", "/kinds/plain/tags"]);
    }

    #[test]
    fn a_stored_choice_a_newer_plugin_no_longer_declares_is_not_answered() {
        let catalog = Catalog::empty();
        let (_, saved) = read_body(
            &json!({ "version": 1, "kinds": { "mark": { "tags": "none", "favorite": false } } }),
            &tagging(),
            &catalog,
        )
        .unwrap();
        let stored = stored(&kinds_json(&saved)).unwrap();
        let newer = connector_of(
            json!({ "connector": { "source": "trk", "kinds": [
                { "name": "mark", "type": "trk.mark", "direction": "both", "favorite": true },
            ] } })
            .as_object()
            .unwrap(),
        )
        .unwrap();
        let held = &in_force(Some(&stored), &newer, None)["mark"];
        assert_eq!((held.tags.clone(), held.favorite), (None, Some(false)));
    }
}
