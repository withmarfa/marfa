use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use marfa_rules::error::field_code;
use marfa_rules::rows::MAX_ROW_BYTES;
use marfa_rules::{integers, number, validation};
use serde_json::{Map, Value};

use crate::convert::{Convert, json_text, unusable};
use crate::error::Refusal;
use crate::link::{
    self, HeldEdge, Link, LinkAction, LinkBy, LinkChange, LinkCounts, Name, Named, Resolved,
};
use crate::read::{MAX_CELLS, MAX_RECORD_VALUES, values_in};
use crate::room::{self, Room};
use crate::run::{MAX_ITEM_PAGE_BYTES, too_large_to_send};
use crate::sheet::{
    Cell, NOTE, Position, Record, Sheet, cut, is_blank, listed, shown, shown_value, written,
};
use crate::target::{
    Chosen, ColumnHint, Headers, ID, OCCURRED_AT, Options, Proposal, Role, Slot, TAGS, Target,
    id_columns, propose, route, slots_of,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Reason {
    pub(crate) header: Option<Arc<str>>,
    pub(crate) column: Option<String>,
    pub(crate) message: Arc<str>,
}

pub(crate) type Reasons = Arc<[Reason]>;

// Each list of records in a preview or a report is cut here, and its counts are whole. The reasons of a refused record past it are never shown, so they are not kept.
pub(crate) const LISTED: usize = 1000;

// The lists end sooner where their texts come to this in JSON.
pub(crate) const LISTED_BYTES: usize = 8 * 1024 * 1024;

impl Reason {
    pub(crate) fn new(header: Option<&Arc<str>>, column: Option<&str>, message: &str) -> Reason {
        Reason {
            header: header.cloned(),
            column: column.map(str::to_string),
            message: cut(message, NOTE).into(),
        }
    }

    pub(crate) fn bytes(&self) -> usize {
        self.header.as_deref().map_or(0, written) + written(&self.message)
    }
}

fn unlisted() -> Reason {
    Reason::new(
        None,
        None,
        "The record is refused, past the ones that are listed.",
    )
}

// What a list of records still has room for.
#[derive(Debug)]
pub(crate) struct Listing {
    records: usize,
    bytes: usize,
}

impl Listing {
    pub(crate) fn new() -> Listing {
        Listing {
            records: LISTED,
            bytes: LISTED_BYTES,
        }
    }

    fn is_full(&self) -> bool {
        self.records == 0
    }

    // Once a record does not fit, none after it does, and none is measured.
    pub(crate) fn takes(&mut self, bytes: impl FnOnce() -> usize) -> bool {
        if self.is_full() {
            return false;
        }
        let left = self.bytes.checked_sub(bytes());
        self.records = left.map_or(0, |_| self.records - 1);
        self.bytes = left.unwrap_or(0);
        left.is_some()
    }
}

fn bytes_of(reasons: &[Reason]) -> usize {
    reasons.iter().map(Reason::bytes).sum()
}

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.header {
            Some(header) => write!(f, "column \"{header}\" {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Change {
    pub(crate) field: String,
    pub(crate) current: Value,
    pub(crate) file: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Outcome {
    New,
    Changed(Vec<Change>),
    Unchanged,
    Refused(Reasons),
}

fn json_bytes(value: &Value) -> usize {
    number::to_vec(value).map_or(0, |bytes| bytes.len())
}

impl Previewed {
    // About what its texts come to in JSON.
    fn bytes(&self) -> usize {
        let outcome = match &self.outcome {
            Outcome::Changed(changes) => changes
                .iter()
                .map(|change| {
                    change.field.len() + json_bytes(&change.current) + json_bytes(&change.file)
                })
                .sum(),
            Outcome::Refused(reasons) => bytes_of(reasons),
            _ => 0,
        };
        let links: usize = self
            .links
            .iter()
            .map(|change| {
                change
                    .named
                    .as_deref()
                    .map_or(0, |name| written(&shown(name)))
            })
            .sum();
        self.key.as_deref().map_or(0, written) + outcome + links
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Previewed {
    pub(crate) position: Position,
    pub(crate) key: Option<String>,
    pub(crate) outcome: Outcome,
    pub(crate) links: Vec<LinkChange>,
}

pub(crate) const SAMPLES: usize = 5;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Sample {
    pub(crate) position: Position,
    pub(crate) key: Option<String>,
    pub(crate) values: Map<String, Value>,
}

impl Sample {
    fn bytes(&self) -> usize {
        self.values
            .iter()
            .map(|(name, value)| name.len() + json_bytes(value))
            .sum()
    }
}

// Its texts are cut, and its records end where a list of them does. Its counts are of every record.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Preview {
    pub(crate) records: Vec<Previewed>,
    pub(crate) samples: Vec<Sample>,
    pub(crate) counts: Counts,
    pub(crate) link_counts: LinkCounts,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    pub(crate) new: usize,
    pub(crate) changed: usize,
    pub(crate) unchanged: usize,
    pub(crate) refused: usize,
}

impl Counts {
    pub(crate) fn all(self) -> usize {
        self.new + self.changed + self.unchanged + self.refused
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Key {
    Id { header: usize },
    Column { slot: usize, header: usize },
    Source { header: usize },
}

impl Key {
    fn header(self) -> usize {
        match self {
            Key::Id { header } | Key::Column { header, .. } | Key::Source { header } => header,
        }
    }
}

// A record's values by the name of their field or column, which every record shares. A map would hold each name again.
#[derive(Debug, Clone, Default)]
pub(crate) struct Values(Vec<(Arc<str>, Value)>);

impl Values {
    pub(crate) fn iter(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.0.iter().map(|(name, value)| (&**name, value))
    }

    pub(crate) fn at(&self, at: u32) -> (&str, &Value) {
        let (name, value) = &self.0[at as usize];
        (name, value)
    }

    // Without the values that clear a field, where only what is left counts.
    pub(crate) fn present(&self) -> Map<String, Value> {
        self.map(|value| !value.is_null())
    }

    // Reads them as one object without holding them twice. `complete` leaves out the values that clear a field.
    fn judged<T>(&mut self, complete: bool, judge: impl FnOnce(&Map<String, Value>) -> T) -> T {
        let mut whole = Map::with_capacity(self.0.len());
        for (name, value) in &mut self.0 {
            if !(complete && value.is_null()) {
                whole.insert(name.to_string(), value.take());
            }
        }
        let answer = judge(&whole);
        for (name, value) in &mut self.0 {
            if let Some(held) = whole.get_mut(&**name) {
                *value = held.take();
            }
        }
        answer
    }

    fn map(&self, kept: impl Fn(&Value) -> bool) -> Map<String, Value> {
        self.iter()
            .filter(|(_, value)| kept(value))
            .map(|(name, value)| (name.to_string(), value.clone()))
            .collect()
    }
}

#[cfg(test)]
impl std::ops::Index<&str> for Values {
    type Output = Value;

    fn index(&self, name: &str) -> &Value {
        self.get(name).expect("the record holds the value")
    }
}

#[cfg(test)]
impl Values {
    pub(crate) fn get(&self, name: &str) -> Option<&Value> {
        self.iter()
            .find_map(|(held, value)| (held == name).then_some(value))
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Prepared {
    pub(crate) position: Position,
    pub(crate) key: Option<Arc<str>>,
    pub(crate) file_id: Option<Arc<str>>,
    pub(crate) values: Values,
    pub(crate) tags: Option<Vec<String>>,
    pub(crate) occurred_at: Option<String>,
    pub(crate) links: Vec<Named>,
    pub(crate) reasons: Reasons,
}

// An item or a row as Marfa holds it, with the values the import may change.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Held {
    pub(crate) id: Arc<str>,
    pub(crate) values: Map<String, Value>,
    pub(crate) tags: Vec<String>,
    pub(crate) version: Option<u64>,
    pub(crate) source_id: Option<String>,
    pub(crate) state: Option<String>,
    pub(crate) occurred_at: Option<String>,
    pub(crate) edges: Vec<HeldEdge>,
    // Whether an answer that holds it whole is too large to read, so that its values and its edges are not known.
    pub(crate) too_large: bool,
}

// A field that a record would change, by its place among the record's values where it is one of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Field {
    Value(u32),
    OccurredAt,
    Tags,
}

#[derive(Debug, Clone)]
pub(crate) enum Class {
    New,
    Changed(Arc<Held>, Box<[Field]>),
    Unchanged,
    Refused(Reasons),
}

const MATCHES_NAMED: usize = 5;

// What Marfa holds under one key: the first of them, and how many there are.
#[derive(Debug)]
pub(crate) struct Matches {
    pub(crate) first: Arc<Held>,
    ids: Vec<Arc<str>>,
    count: usize,
}

// What Marfa holds of the records a file names, and nothing of any other.
#[derive(Debug, Default)]
pub(crate) struct Existing {
    wanted: HashSet<Arc<str>>,
    pub(crate) by_key: HashMap<Arc<str>, Matches>,
    named: HashSet<Arc<str>>,
    pub(crate) ids: HashSet<Arc<str>>,
}

impl Existing {
    pub(crate) fn of(import: &Import) -> Existing {
        let mut existing = Existing::default();
        for record in import.to_write() {
            existing.wanted.extend(record.key.clone());
            existing.named.extend(record.file_id.clone());
        }
        existing
    }

    // Whether an item or a row was kept, as the one its key finds.
    pub(crate) fn add(
        &mut self,
        import: &mut Import,
        mut held: Held,
    ) -> Result<Option<Arc<str>>, Refusal> {
        self.see(&held.id);
        let key = import.held_key(&held);
        let Some(key) = key.and_then(|key| self.wanted.get(key.as_str()).cloned()) else {
            return Ok(None);
        };
        if let Some(matches) = self.by_key.get_mut(&key) {
            matches.count += 1;
            if matches.ids.len() < MATCHES_NAMED {
                matches.ids.push(held.id);
            }
            return Ok(None);
        }
        import.trim(&mut held);
        import.room.spend(held.bytes())?;
        let matches = Matches {
            ids: vec![held.id.clone()],
            count: 1,
            first: Arc::new(held),
        };
        self.by_key.insert(key.clone(), matches);
        Ok(Some(key))
    }

    pub(crate) fn see(&mut self, id: &str) {
        if let Some(id) = self.named.get(id) {
            self.ids.insert(id.clone());
        }
    }

    pub(crate) fn add_edges(
        &mut self,
        import: &mut Import,
        key: &str,
        edges: Vec<HeldEdge>,
    ) -> Result<(), Refusal> {
        import.room.spend(edges.len() as u64 * room::EDGE)?;
        if let Some(held) = self
            .by_key
            .get_mut(key)
            .and_then(|matches| Arc::get_mut(&mut matches.first))
        {
            held.edges.extend(edges);
            held.edges.shrink_to_fit();
        }
        Ok(())
    }

    // The edges of the item that this key finds are too many to read.
    pub(crate) fn pass_over(&mut self, key: &str) {
        if let Some(held) = self
            .by_key
            .get_mut(key)
            .and_then(|matches| Arc::get_mut(&mut matches.first))
        {
            held.too_large = true;
        }
    }

    // The ids of items that the file names and no item read so far has.
    pub(crate) fn unseen(&self) -> Vec<Arc<str>> {
        self.named.difference(&self.ids).cloned().collect()
    }
}

impl Prepared {
    fn bytes(&self) -> u64 {
        let values: u64 = self
            .values
            .0
            .iter()
            .map(|(_, value)| room::VALUE + room::heap(value))
            .sum();
        room::RECORD
            + values
            + tag_bytes(self.tags.as_deref().unwrap_or_default())
            + (self.links.len() * size_of::<Named>()) as u64
    }

    fn shown_change(&self, field: Field, held: &Held) -> Change {
        match field {
            Field::Value(at) => {
                let (name, file) = self.values.at(at);
                Change {
                    field: name.to_string(),
                    current: shown_value(held.value(name)),
                    file: shown_value(file),
                }
            }
            Field::OccurredAt => Change {
                field: OCCURRED_AT.into(),
                current: held.occurred_at.clone().into(),
                file: self.occurred_at.clone().into(),
            },
            Field::Tags => Change {
                field: TAGS.into(),
                current: shown_value(&held.tags.clone().into()),
                file: shown_value(&self.tags.clone().into()),
            },
        }
    }
}

fn tag_bytes(tags: &[String]) -> u64 {
    tags.iter()
        .map(|tag| size_of::<String>() as u64 + room::text(tag.len()))
        .sum()
}

impl Held {
    pub(crate) fn value(&self, field: &str) -> &Value {
        self.values.get(field).unwrap_or(&Value::Null)
    }

    fn bytes(&self) -> u64 {
        const OWN: u64 = 512;
        let values: u64 = self
            .values
            .iter()
            .map(|(name, value)| room::VALUE + room::text(name.len()) + room::heap(value))
            .sum();
        OWN + values
            + tag_bytes(&self.tags)
            + self.edges.len() as u64 * room::EDGE
            + room::text(self.source_id.as_deref().map_or(0, str::len))
    }
}

type Fields<'a> = BTreeMap<&'a str, &'a Value>;

// The texts one record is matched and linked by. Its key and its links can read one cell, whose text they share.
#[derive(Default)]
struct Texts {
    held: Vec<Arc<str>>,
    bytes: u64,
}

impl Texts {
    fn shared(&mut self, text: String) -> Arc<str> {
        if let Some(held) = self.held.iter().find(|held| ***held == *text) {
            return held.clone();
        }
        let made: Arc<str> = text.into();
        self.bytes += room::text(made.len() + 2 * size_of::<usize>());
        self.held.push(made.clone());
        made
    }
}

#[derive(Debug)]
pub struct Import {
    pub(crate) target: Target,
    pub(crate) slots: Vec<Slot>,
    names: Vec<Arc<str>>,
    // The names of the slots that a column goes to.
    routed: HashSet<Arc<str>>,
    // The names of the slots that hold a date and time, which are compared as times.
    times: HashSet<Arc<str>>,
    // What a reason names a column by. A header is as long as the file makes it, and each refused record names one.
    shown_headers: Vec<Arc<str>>,
    pub(crate) routes: Vec<Option<usize>>,
    pub(crate) key: Option<Key>,
    pub(crate) name: String,
    pub(crate) clear: bool,
    pub(crate) records: Vec<Prepared>,
    pub(crate) new_columns: Option<Map<String, Value>>,
    pub(crate) hints: Vec<ColumnHint>,
    pub(crate) links: Vec<Link>,
    link_headers: Vec<usize>,
    pub(crate) room: Room,
}

fn source_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"-_.".contains(&byte)
        })
}

pub(crate) fn key_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => number::json(other),
    }
}

pub(crate) fn same_time(a: &str, b: &str) -> bool {
    match (
        marfa_rules::time::epoch_ms(a),
        marfa_rules::time::epoch_ms(b),
    ) {
        (Some(a), Some(b)) => a == b,
        _ => a == b,
    }
}

fn first_few(names: impl Iterator<Item = String>, count: usize) -> String {
    const NAMED: usize = 5;
    let mut shown: Vec<String> = names.take(NAMED).collect();
    if count > NAMED {
        shown.push(format!("and {} more", count - NAMED));
    }
    shown.join(", ")
}

fn padded(text: &str) -> String {
    format!(
        "\"{}\" has spaces around it, so it would not find the record \"{}\" holds. Remove the spaces.",
        shown(text),
        shown(text.trim())
    )
}

// The fewest bytes a value takes when it is written.
fn least_bytes(value: &Value) -> usize {
    match value {
        Value::String(text) => text.len(),
        Value::Array(values) => values.iter().map(least_bytes).sum::<usize>() + values.len(),
        Value::Object(values) => values
            .iter()
            .map(|(name, value)| name.len() + least_bytes(value))
            .sum(),
        _ => 1,
    }
}

fn tag_list(cell: &Cell) -> Result<Vec<String>, String> {
    const NOT_TAGS: &str = "is not a list of tags. Write the tags separated by commas.";
    let read = match cell {
        Cell::Text(text) if text.trim_start().starts_with('[') => Some(json_text(text.trim())?),
        Cell::Integer(_) | Cell::Float(_) | Cell::Formatted(..) | Cell::Bool(_) => {
            Some(Value::Array(vec![crate::convert::text(cell)?]))
        }
        Cell::Json(_) | Cell::Text(_) => None,
        _ => return Err(NOT_TAGS.into()),
    };
    let list = match cell {
        Cell::Json(value) => Some(&**value),
        _ => read.as_ref(),
    };
    let written: Vec<&str> = match (list, cell) {
        (Some(Value::Array(items)), _) => items
            .iter()
            .map(|item| item.as_str().ok_or("holds a tag that is not text."))
            .collect::<Result<_, _>>()?,
        (None, Cell::Text(text)) => text
            .split(',')
            .map(str::trim)
            .filter(|tag| !tag.is_empty())
            .collect(),
        _ => return Err(NOT_TAGS.into()),
    };
    let mut tags: Vec<String> = Vec::new();
    for tag in written {
        // One tag past the most an item takes is enough to refuse them all.
        if tags.len() > validation::MAX_TAGS_PER_ITEM {
            break;
        }
        if !tags.iter().any(|held| held == tag) {
            tags.push(tag.to_string());
        }
    }
    validation::tags(&tags).map_err(|error| format!("{}.", error.message))?;
    Ok(tags)
}

fn link_columns(
    headers: &Headers<'_>,
    chosen: &Chosen<'_>,
    target: &Target,
    options: &Options,
) -> Result<Vec<usize>, Refusal> {
    let mut edge_types = HashSet::new();
    let mut columns = Vec::with_capacity(options.links.len());
    for link in &options.links {
        if !matches!(target, Target::Items { .. }) {
            return Err(Refusal::Choice("Only an import of items links.".into()));
        }
        let column = headers.find(&link.header)?;
        if chosen.skip.contains(&column) {
            return Err(Refusal::Choice(format!(
                "The column \"{}\" is both skipped and linked.",
                shown(&link.header)
            )));
        }
        // One edge joins two items under a type, so two columns of one type could not be told apart.
        if !edge_types.insert(&link.edge_type) {
            return Err(Refusal::Choice(format!(
                "Two columns link with the edge type {}. Give each column an edge type of its own.",
                link.edge_type
            )));
        }
        columns.push(column);
    }
    Ok(columns)
}

impl Import {
    pub(crate) fn source(&self) -> String {
        format!("import:{}/{}", self.type_id(), self.name)
    }

    pub fn linked(&self) -> Vec<(&str, &str)> {
        self.links
            .iter()
            .zip(&self.link_headers)
            .map(|(link, at)| (&*self.shown_headers[*at], link.edge_type.as_str()))
            .collect()
    }

    // The records that nothing about them alone refuses.
    pub(crate) fn to_write(&self) -> impl Iterator<Item = &Prepared> {
        self.records
            .iter()
            .filter(|record| record.reasons.is_empty())
    }

    pub(crate) fn link_header(&self, at: usize) -> &Arc<str> {
        &self.shown_headers[self.link_headers[at]]
    }

    pub(crate) fn type_id(&self) -> &str {
        match &self.target {
            Target::Items { type_id, .. } => type_id,
            _ => "",
        }
    }

    pub fn new(sheet: Sheet, target: Target, options: Options) -> Result<Import, Refusal> {
        let headers = Headers::of(&sheet.headers);
        let chosen = Chosen::of(&headers, &options);
        let formats = options
            .formats
            .column_date_formats
            .iter()
            .map(|(name, format)| {
                let at = headers.find(name).map_err(|_| {
                    Refusal::Choice(format!(
                        "A date format is given for \"{}\", which is not a column of the file. Its columns are: {}.",
                        shown(name),
                        listed(&sheet.headers)
                    ))
                })?;
                Ok((at, format.as_str()))
            })
            .collect::<Result<Vec<_>, Refusal>>()?;
        let convert = Convert::new(formats, options.formats.time_zone.as_deref())?;
        if matches!(target, Target::Items { .. }) && !source_name(&options.name) {
            return Err(Refusal::Choice(
                "An import of items needs a name of lowercase letters, digits, hyphens, underscores and points, at most 64 characters. Items are written under the source import:<type>/<name>.".into(),
            ));
        }
        let ids = id_columns(&sheet);
        let find =
            |name: &Option<String>| name.as_deref().map(|name| headers.find(name)).transpose();
        let key_header = find(&options.key)?;
        let match_header = find(&options.match_id)?;
        if key_header.is_some() && match_header.is_some() {
            return Err(Refusal::Choice(
                "Name a key or a column of ids to match on, not both.".into(),
            ));
        }
        let link_headers = link_columns(&headers, &chosen, &target, &options)?;
        let (slots, routes, new_columns, hints) = match &target {
            Target::NewTable { .. } => {
                let Proposal {
                    slots,
                    routes,
                    hints,
                } = propose(&sheet, &options, (&headers, &chosen), &convert)?;
                let columns = slots
                    .iter()
                    .filter(|slot| slot.role == Role::Value)
                    .map(|slot| (slot.name.clone(), slot.definition.clone()))
                    .collect();
                (slots, routes, Some(columns), hints)
            }
            Target::Rows { table, .. } => {
                let slots = slots_of(&target);
                let routes = route(
                    &sheet.headers,
                    &slots,
                    &chosen,
                    &format!("the table \"{table}\""),
                    &ids,
                    (None, match_header),
                    &[],
                )?;
                (slots, routes, None, Vec::new())
            }
            Target::Items { type_id, .. } => {
                let slots = slots_of(&target);
                let routes = route(
                    &sheet.headers,
                    &slots,
                    &chosen,
                    &format!("the type {type_id}"),
                    &ids,
                    (key_header, match_header),
                    &link_headers,
                )?;
                (slots, routes, None, Vec::new())
            }
        };
        let role_at = |header: usize| routes[header].map(|at| slots[at].role);
        let key = match (key_header, match_header) {
            (_, Some(header)) => match role_at(header) {
                Some(Role::Id) => Some(Key::Id { header }),
                _ => {
                    return Err(Refusal::Choice(format!(
                        "The column \"{}\" holds values that are not Marfa ids, so it cannot be matched on as ids. A Marfa id is a UUIDv7 in lowercase. To match on the column's own values, name it as the key instead.",
                        shown(&sheet.headers[header])
                    )));
                }
            },
            (Some(header), None) => Some(match (&target, routes[header]) {
                (Target::Items { .. }, _) => Key::Source { header },
                (_, Some(slot)) if slots[slot].role == Role::Value => Key::Column { slot, header },
                (_, Some(_)) => {
                    return Err(Refusal::Choice(format!(
                        "The column \"{}\" goes to the id of a row, so it cannot be the key. Use match id on it to find rows by their ids, or send it to a column of the table with a mapping to use its values as the key.",
                        shown(&sheet.headers[header])
                    )));
                }
                _ => {
                    return Err(Refusal::Choice(format!(
                        "The column \"{}\" goes to no column of the table, so it cannot be matched on. Send it to a column with a mapping.",
                        shown(&sheet.headers[header])
                    )));
                }
            }),
            (None, None) => (0..routes.len())
                .find(|header| role_at(*header) == Some(Role::Id))
                .map(|header| Key::Id { header }),
        };
        if matches!(target, Target::Items { .. }) && key.is_none() {
            return Err(Refusal::Choice(
                "An import of items needs a key, the file's column that finds each item again on a later import. Name it as the key, or add a column of Marfa ids and match on it.".into(),
            ));
        }
        let shown_headers: Vec<Arc<str>> = sheet
            .headers
            .iter()
            .map(|header| shown(header).into())
            .collect();
        drop(sheet.headers);
        let names: Vec<Arc<str>> = slots.iter().map(|slot| slot.name.as_str().into()).collect();
        let times = slots
            .iter()
            .zip(&names)
            .filter(|(slot, _)| slot.definition.get("type") == Some(&"datetime".into()))
            .map(|(_, name)| name.clone())
            .collect();
        let routed = routes.iter().flatten().map(|at| names[*at].clone());
        let mut import = Import {
            target,
            routed: routed.collect(),
            names,
            times,
            slots,
            shown_headers,
            routes,
            key,
            name: options.name,
            clear: options.clear,
            records: Vec::new(),
            new_columns,
            hints,
            links: options.links,
            link_headers,
            room: Room::beside(options.held_by_others),
        };
        let mut records = Vec::with_capacity(sheet.records.len());
        let mut reasons = Vec::with_capacity(sheet.records.len());
        let mut room = Room::beside(options.held_by_others);
        let mut cells = MAX_CELLS;
        let mut listing = Listing::new();
        let fields = import.fields();
        for record in sheet.records {
            if options.stop.load(Ordering::Relaxed) {
                return Err(Refusal::Stopped);
            }
            let (prepared, mut found, held) =
                import.prepare(record, &fields, &convert, &mut cells)?;
            room.spend(held)?;
            if !found.is_empty() && !listing.takes(|| bytes_of(&found)) {
                found = vec![unlisted()];
            }
            records.push(prepared);
            reasons.push(found);
        }
        import.records = records;
        import.room = room;
        import.refuse_repeated_keys(&mut reasons);
        for (record, found) in import.records.iter_mut().zip(reasons) {
            record.reasons = found.into();
        }
        Ok(import)
    }

    // The fields of the type, as the rules that judge a record read them.
    fn fields(&self) -> Fields<'_> {
        match &self.target {
            Target::Items { fields, .. } => fields
                .iter()
                .map(|(name, field)| (name.as_str(), field))
                .collect(),
            _ => Fields::new(),
        }
    }

    // Whether a second import of the file finds what the first one saved.
    pub(crate) fn finds_again(&self) -> bool {
        self.key.is_some() && !matches!(self.target, Target::NewTable { .. })
    }

    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        self.records.len()
    }

    // Each header as it is shown, and what it goes to.
    pub fn routing(&self) -> Vec<(&str, Option<&str>)> {
        self.shown_headers
            .iter()
            .zip(&self.routes)
            .map(|(header, at)| (&**header, at.map(|at| self.slots[at].name.as_str())))
            .collect()
    }

    pub fn new_columns(&self) -> Option<&Map<String, Value>> {
        self.new_columns.as_ref()
    }

    pub fn column_hints(&self) -> &[ColumnHint] {
        &self.hints
    }

    pub(crate) fn columns(&self) -> Option<&Map<String, Value>> {
        match &self.target {
            Target::Rows { columns, .. } => Some(columns),
            Target::NewTable { .. } => self.new_columns.as_ref(),
            Target::Items { .. } => None,
        }
    }

    pub(crate) fn held_key(&self, held: &Held) -> Option<String> {
        match self.key? {
            Key::Id { .. } => Some(held.id.to_string()),
            Key::Source { .. } => held.source_id.clone(),
            Key::Column { slot, .. } => held
                .values
                .get(&self.slots[slot].name)
                .filter(|value| !value.is_null())
                .map(|value| self.key_of(slot, value)),
        }
    }

    fn key_of(&self, slot: usize, value: &Value) -> String {
        let kind = self.slots[slot]
            .definition
            .get("type")
            .and_then(Value::as_str);
        if kind == Some("datetime")
            && let Some(ms) = value.as_str().and_then(marfa_rules::time::epoch_ms)
        {
            return marfa_rules::time::written(ms);
        }
        key_text(value)
    }

    // Leaves an item or a row only what a record can change of it, in the room that takes. An item whose fields are cleared is written whole.
    fn trim(&self, held: &mut Held) {
        let whole = self.clear && matches!(self.target, Target::Items { .. });
        if !whole {
            held.values
                .retain(|name, _| self.routed.contains(name.as_str()));
        }
        held.values = std::mem::take(&mut held.values)
            .into_iter()
            .map(|(name, value)| (name, room::fitted(value)))
            .collect();
        held.tags.shrink_to_fit();
        held.edges.shrink_to_fit();
    }

    // A record as it is written, why it is refused, and what it holds.
    fn prepare(
        &self,
        record: Record,
        fields: &Fields<'_>,
        convert: &Convert,
        room: &mut usize,
    ) -> Result<(Prepared, Vec<Reason>, u64), Refusal> {
        let Record {
            position,
            cells,
            overflow,
        } = record;
        let mut count = 0;
        for (cell, at) in cells.iter().zip(&self.routes) {
            let Some(at) = at.filter(|_| !is_blank(cell)) else {
                continue;
            };
            // The values of a JSON file are counted as it is read.
            let read = match cell {
                Cell::Text(text) if self.slots[at].takes_json() => values_in(text.as_bytes()),
                _ => 1,
            };
            *room = room
                .checked_sub(read)
                .ok_or(Refusal::TooManyValues { limit: MAX_CELLS })?;
            count += match cell {
                Cell::Json(value) => room::count(value),
                _ => read,
            };
        }
        let too_many = count > MAX_RECORD_VALUES;
        // The cells are let go as their values are made, so what else reads one comes first. A refused record keeps its key, which another may repeat.
        let mut texts = Texts::default();
        let read_key = match self.key {
            Some(Key::Source { header }) => self.source_key(header, &cells[header]),
            Some(Key::Column { slot, header }) => {
                self.column_key(slot, header, &cells[header], convert)
            }
            Some(Key::Id { .. }) | None => Ok(None),
        }
        .map(|key| key.map(|key| texts.shared(key)));
        let named: Vec<Result<Named, String>> = (0..self.links.len())
            .map(|at| self.named(at, &cells[self.link_headers[at]], convert, &mut texts))
            .collect();

        let mut reasons = Vec::new();
        let mut refuse = |header: &Arc<str>, column: &str, message: &str| {
            reasons.push(Reason::new(Some(header), Some(column), message));
        };
        let mut id = None;
        let mut tags = None;
        let mut occurred_at = None;
        let mut values = Values::default();
        let (most_bytes, too_large) = match self.target {
            Target::Items { .. } => (MAX_ITEM_PAGE_BYTES, too_large_to_send(MAX_ITEM_PAGE_BYTES)),
            _ => (
                MAX_ROW_BYTES,
                format!(
                    "The row's values come to more than {MAX_ROW_BYTES} bytes, which a row holds at most."
                ),
            ),
        };
        let mut bytes = 0;
        for (index, cell) in cells.into_iter().enumerate() {
            let Some(at) = self.routes[index] else {
                continue;
            };
            let slot = &self.slots[at];
            let header = &self.shown_headers[index];
            if is_blank(&cell) {
                if self.clear {
                    match slot.role {
                        Role::Value => {
                            values.0.push((self.names[at].clone(), Value::Null));
                        }
                        Role::Tags => tags = Some(Vec::new()),
                        Role::Id | Role::OccurredAt => {}
                    }
                }
                continue;
            }
            if let Some(why) = unusable(&cell) {
                refuse(header, &slot.name, &why);
                continue;
            }
            if too_many && slot.role != Role::Id {
                continue;
            }
            match slot.role {
                Role::Id => match convert.value(&cell, &slot.definition) {
                    Ok(Value::String(text)) if text != text.trim() => {
                        refuse(header, ID, &padded(&text));
                    }
                    Ok(Value::String(text)) if validation::is_id(&text) => {
                        id = Some(texts.shared(text));
                    }
                    Ok(_) => refuse(
                        header,
                        ID,
                        "is not an id. A row or item id is a UUIDv7 in lowercase.",
                    ),
                    Err(why) => refuse(header, ID, &why),
                },
                Role::Tags => match tag_list(&cell) {
                    Ok(list) => tags = Some(list),
                    Err(why) => refuse(header, &slot.name, &why),
                },
                Role::OccurredAt => match convert.occurred_at(&cell, index) {
                    Ok(time) => occurred_at = Some(time),
                    Err(why) => refuse(header, &slot.name, &why),
                },
                Role::Value => match convert.taken(cell, &slot.definition, Some(index)) {
                    Ok(value) => {
                        bytes += least_bytes(&value);
                        values.0.push((self.names[at].clone(), value));
                    }
                    Err(why) => refuse(header, &slot.name, &why),
                },
            }
        }
        if too_many {
            reasons.push(Reason::new(
                None,
                None,
                &format!(
                    "The record is too large for one row of an import, which takes at most {MAX_RECORD_VALUES} values, counting each one in its lists and objects."
                ),
            ));
        }
        if overflow > 0 {
            reasons.push(Reason::new(
                None,
                None,
                &format!(
                    "The record has {overflow} value{} past the last header, which an import would lose. Give each column a header.",
                    if overflow == 1 { "" } else { "s" }
                ),
            ));
        }
        values.0.shrink_to_fit();
        if reasons.is_empty() {
            let rows = !matches!(self.target, Target::Items { .. });
            values.judged(false, |whole| {
                self.judge_whole(fields, whole, false, &mut reasons);
                if bytes > most_bytes
                    || rows && number::to_vec(whole).is_ok_and(|bytes| bytes.len() > MAX_ROW_BYTES)
                {
                    reasons.push(Reason::new(None, None, &too_large));
                }
            });
        }
        let key = self.key.and_then(|key| {
            let read = match key {
                Key::Id { .. } => Ok(id.clone()),
                Key::Source { .. } | Key::Column { .. } => read_key,
            };
            let why = match read {
                Ok(None) if reasons.is_empty() => {
                    "is blank, and it is the column a record is matched on.".into()
                }
                Ok(found) => return found,
                Err(why) => why,
            };
            reasons.push(self.key_reason(key, &why));
            None
        });
        let links = named
            .into_iter()
            .enumerate()
            .map(|(at, named)| {
                named.unwrap_or_else(|why| {
                    let edge_type = &self.links[at].edge_type;
                    reasons.push(Reason::new(
                        Some(self.link_header(at)),
                        Some(edge_type),
                        &why,
                    ));
                    Named::Absent
                })
            })
            .collect::<Vec<_>>();
        let named = links
            .iter()
            .filter(|named| !matches!(named, Named::Absent))
            .count();
        // Nothing of a refused record is written or shown but its key.
        if !reasons.is_empty() {
            values = Values::default();
        }
        let prepared = Prepared {
            position,
            key,
            file_id: id,
            values,
            tags,
            occurred_at,
            links,
            reasons: Reasons::default(),
        };
        let held = prepared.bytes() + texts.bytes + named as u64 * room::LINK;
        Ok((prepared, reasons, held))
    }

    fn source_key(&self, header: usize, cell: &Cell) -> Result<Option<String>, String> {
        // A cell that also goes to a field is refused there.
        if let Some(why) = unusable(cell).filter(|_| self.routes[header].is_none()) {
            return Err(why);
        }
        if is_blank(cell) {
            return Ok(None);
        }
        match crate::convert::text(cell)? {
            Value::String(text) if text != text.trim() => Err(padded(&text)),
            Value::String(text) => Ok(Some(text)),
            _ => Ok(None),
        }
    }

    fn column_key(
        &self,
        slot: usize,
        header: usize,
        cell: &Cell,
        convert: &Convert,
    ) -> Result<Option<String>, String> {
        let definition = &self.slots[slot].definition;
        // A cell that its column does not take is refused where its value is made.
        let value = match convert.value_in(cell, definition, Some(header)) {
            Ok(value) if !is_blank(cell) => value,
            _ => return Ok(None),
        };
        let raw = key_text(&value);
        let kind = definition.get("type").and_then(Value::as_str);
        if raw != raw.trim() && matches!(kind, Some("string" | "url" | "email") | None) {
            return Err(padded(&raw));
        }
        Ok(Some(self.key_of(slot, &value)))
    }

    fn key_reason(&self, key: Key, why: &str) -> Reason {
        let column = match key {
            Key::Id { .. } => ID,
            Key::Column { slot, .. } => &self.slots[slot].name,
            Key::Source { .. } => "source_id",
        };
        Reason::new(Some(&self.shown_headers[key.header()]), Some(column), why)
    }

    fn named(
        &self,
        at: usize,
        cell: &Cell,
        convert: &Convert,
        texts: &mut Texts,
    ) -> Result<Named, String> {
        if is_blank(cell) {
            return Ok(if self.clear {
                Named::Clear
            } else {
                Named::Absent
            });
        }
        if let Some(why) = unusable(cell) {
            return Err(why);
        }
        let link = &self.links[at];
        let value = match &link.by {
            LinkBy::Field { definition, .. } => {
                convert.value_in(cell, definition, Some(self.link_headers[at]))?
            }
            _ => crate::convert::text(cell)?,
        };
        let (text, value) = match value {
            Value::String(text) => (text, None),
            other => (key_text(&other), Some(Box::new(other))),
        };
        if value.is_none() && !matches!(link.by, LinkBy::Title) && text != text.trim() {
            return Err(padded(&text));
        }
        let name = Name {
            text: texts.shared(text),
            value,
        };
        match name.unasked(link) {
            Some(why) => Err(why),
            None => Ok(Named::Name(name)),
        }
    }

    // Each name a link has to look up, once.
    pub(crate) fn names(&self, at: usize) -> VecDeque<Name> {
        let mut seen = HashSet::new();
        self.to_write()
            .filter_map(|record| match &record.links[at] {
                Named::Name(name) if seen.insert(&*name.text) => Some(name.clone()),
                _ => None,
            })
            .collect()
    }

    fn header_of(&self, slot: usize) -> Option<Arc<str>> {
        self.routes
            .iter()
            .position(|route| *route == Some(slot))
            .map(|index| self.shown_headers[index].clone())
    }

    fn judge_whole(
        &self,
        fields: &Fields<'_>,
        values: &Map<String, Value>,
        complete: bool,
        reasons: &mut Vec<Reason>,
    ) {
        let mut found = Vec::new();
        let items = matches!(self.target, Target::Items { .. });
        if let Err(mut error) = integers::refuse_in_value(values) {
            if items {
                for field in &mut error.fields {
                    field.path.insert_str(0, "/properties");
                }
            }
            found.push(error);
        }
        let judged = match &self.target {
            Target::Items { .. } => validation::properties(fields, values, complete),
            _ => match self.columns() {
                Some(columns) => validation::row_values(columns, values, complete, &[]),
                None => Ok(()),
            },
        };
        if let Err(error) = judged {
            found.push(error);
        }
        for error in found {
            if error.fields.is_empty() {
                reasons.push(Reason::new(None, None, &error.message));
            }
            let noun = if items { "field" } else { "column" };
            for field in error.fields {
                let column = marfa_rules::pointer::steps(&field.path)
                    .into_iter()
                    .nth(usize::from(items))
                    .unwrap_or_else(|| field.path.clone());
                let header = self
                    .slots
                    .iter()
                    .position(|slot| slot.name == column)
                    .and_then(|at| self.header_of(at));
                let message = match (&header, field.code == field_code::REQUIRED) {
                    (None, true) => {
                        format!(
                            "The {noun} \"{column}\" is required, and no column of the file goes to it."
                        )
                    }
                    (Some(_), true) => {
                        format!("is blank, and the {noun} \"{column}\" is required.")
                    }
                    (None, false) => format!(
                        "The {noun} \"{column}\": {}.",
                        field.message.trim_end_matches('.')
                    ),
                    (Some(_), false) => format!("{}.", field.message.trim_end_matches('.')),
                };
                reasons.push(Reason::new(header.as_ref(), Some(&column), &message));
            }
        }
    }

    fn refuse_repeated_keys(&self, reasons: &mut [Vec<Reason>]) {
        let mut seen: HashMap<&str, Vec<usize>> = HashMap::new();
        for (index, record) in self.records.iter().enumerate() {
            if let Some(key) = &record.key {
                seen.entry(key).or_default().push(index);
            }
        }
        for (key, at) in seen.into_iter().filter(|(_, at)| at.len() > 1) {
            let message: Arc<str> = format!(
                "The key \"{}\" appears in {} records: {}. Each record needs its own key.",
                shown(key),
                at.len(),
                self.places(&at)
            )
            .into();
            for index in at {
                reasons[index].push(Reason {
                    header: None,
                    column: None,
                    message: message.clone(),
                });
            }
        }
    }

    fn places(&self, at: &[usize]) -> String {
        first_few(
            at.iter().map(|at| self.records[*at].position.to_string()),
            at.len(),
        )
    }

    // What each record would do, given what Marfa holds. A table made for the file holds nothing, so an id the file names is the id its row is made under.
    pub(crate) fn classify(
        &mut self,
        existing: &Existing,
        resolved: &Resolved,
        fresh: bool,
    ) -> Vec<(Class, Vec<LinkChange>)> {
        let past_listed: Reasons = Arc::new([unlisted()]);
        let mut listing = Listing::new();
        let mut records = std::mem::take(&mut self.records);
        let fields = self.fields();
        let mut classed: Vec<(Class, Vec<LinkChange>)> = records
            .iter_mut()
            .map(|record| {
                let class = self.classify_one(record, &fields, existing, fresh);
                let (class, changes) = self.link(record, existing, resolved, class);
                match class {
                    Class::Refused(reasons) if !listing.takes(|| bytes_of(&reasons)) => {
                        (Class::Refused(past_listed.clone()), changes)
                    }
                    class => (class, changes),
                }
            })
            .collect();
        self.records = records;
        self.refuse_shared_targets(&mut classed);
        classed
    }

    fn held_by<'a>(record: &Prepared, existing: &'a Existing) -> Option<&'a Matches> {
        existing.by_key.get(record.key.as_ref()?)
    }

    fn link(
        &self,
        record: &Prepared,
        existing: &Existing,
        resolved: &Resolved,
        class: Class,
    ) -> (Class, Vec<LinkChange>) {
        if self.links.is_empty() || matches!(class, Class::Refused(_)) {
            return (class, Vec::new());
        }
        let held = Import::held_by(record, existing).map(|found| &found.first);
        let edges = held.map_or(&[][..], |held| held.edges.as_slice());
        let source = self.source();
        let mut changes = Vec::new();
        let mut reasons = Vec::new();
        for (at, link) in self.links.iter().enumerate() {
            let named = &record.links[at];
            let planned = match named {
                Named::Name(Name { text, .. }) => link
                    .choose(text, resolved.get(at).and_then(|found| found.get(text)))
                    .and_then(|target| {
                        if held.is_some_and(|held| held.id == target) {
                            Err("names the item itself, which no edge links to.".into())
                        } else {
                            Ok(Some(target))
                        }
                    }),
                _ => Ok(None),
            }
            .and_then(|target| link::plan((at, link), &source, named, target.as_ref(), edges));
            match planned {
                Ok(planned) => changes.extend(planned),
                Err(message) => reasons.push(Reason::new(
                    Some(self.link_header(at)),
                    Some(&link.edge_type),
                    &message,
                )),
            }
        }
        if !reasons.is_empty() {
            return (Class::Refused(reasons.into()), Vec::new());
        }
        changes.shrink_to_fit();
        let class = match (class, held) {
            (Class::Unchanged, Some(held)) if !changes.is_empty() => {
                Class::Changed(Arc::clone(held), Box::default())
            }
            (class, _) => class,
        };
        (class, changes)
    }

    fn refuse_shared_targets(&self, classed: &mut [(Class, Vec<LinkChange>)]) {
        for (at, link) in self.links.iter().enumerate() {
            if !link.one_to {
                continue;
            }
            let mut chosen: HashMap<Arc<str>, Vec<usize>> = HashMap::new();
            for (index, (_, changes)) in classed.iter().enumerate() {
                for change in changes {
                    if change.link != at {
                        continue;
                    }
                    if let LinkAction::Add { to } | LinkAction::Move { to, .. } = &change.action {
                        chosen.entry(to.clone()).or_default().push(index);
                    }
                }
            }
            for (target, records) in chosen.into_iter().filter(|(_, held)| held.len() > 1) {
                let reasons: Reasons = Arc::new([Reason::new(
                    Some(self.link_header(at)),
                    Some(&link.edge_type),
                    &format!(
                        "names {target}, as {} do, and an item takes one edge of type {} from others.",
                        self.places(&records),
                        link.edge_type
                    ),
                )]);
                for index in records {
                    classed[index] = (Class::Refused(reasons.clone()), Vec::new());
                }
            }
        }
    }

    fn classify_one(
        &self,
        record: &mut Prepared,
        fields: &Fields<'_>,
        existing: &Existing,
        fresh: bool,
    ) -> Class {
        if !record.reasons.is_empty() {
            return Class::Refused(record.reasons.clone());
        }
        let refused = |reason: Reason| Class::Refused(Arc::new([reason]));
        let Some(found) = Import::held_by(record, existing) else {
            return self.unmatched(record, fields, existing, fresh);
        };
        if found.count > 1 {
            return refused(Reason::new(
                None,
                None,
                &format!(
                    "The key \"{}\" matches {} rows or items: {}. Match on something unique.",
                    shown(record.key.as_deref().unwrap_or_default()),
                    found.count,
                    first_few(found.ids.iter().map(|id| id.to_string()), found.count)
                ),
            ));
        }
        let held = &found.first;
        if let Some(why) = self.unwritable(held) {
            let header = self.key.map(|key| &self.shown_headers[key.header()]);
            return refused(Reason::new(header, None, &why));
        }
        if let Some(why) = self.other_id(record, &held.id) {
            return refused(Reason::new(self.id_header(), Some(ID), &why));
        }
        if held.too_large {
            return refused(Reason::new(
                None,
                None,
                &format!(
                    "The item that Marfa holds under the key \"{}\" is too large to compare with the file, so an import leaves it as it is.",
                    shown(record.key.as_deref().unwrap_or_default())
                ),
            ));
        }
        let changes = self.changes(record, held);
        if changes.is_empty() {
            Class::Unchanged
        } else {
            Class::Changed(Arc::clone(held), changes)
        }
    }

    fn id_header(&self) -> Option<&Arc<str>> {
        self.routes
            .iter()
            .position(|route| route.is_some_and(|at| self.slots[at].role == Role::Id))
            .map(|index| &self.shown_headers[index])
    }

    fn other_id(&self, record: &Prepared, id: &str) -> Option<String> {
        let named = record.file_id.as_deref()?;
        if matches!(self.key, Some(Key::Id { .. })) || named == id {
            return None;
        }
        Some(format!(
            "holds the id {named}, but the key finds the record with the id {id}. Make the id cell match the key, or clear it."
        ))
    }

    fn unmatched(
        &self,
        record: &mut Prepared,
        fields: &Fields<'_>,
        existing: &Existing,
        fresh: bool,
    ) -> Class {
        let refused = |reason: Reason| Class::Refused(Arc::new([reason]));
        let what = match (&self.target, self.key) {
            _ if fresh => None,
            (Target::Rows { .. }, Some(Key::Id { .. })) => Some("matches no row of the table"),
            (Target::Items { .. }, Some(Key::Id { .. })) => {
                Some("matches no item, or the item is in the bin")
            }
            _ => None,
        };
        if let (Some(what), Some(key)) = (what, self.key) {
            // A caller can name a column by the header as it is shown.
            let header = &self.shown_headers[key.header()];
            let by_values = match &self.target {
                Target::Items { .. } => {
                    format!("set the import's `match_key` to \"{header}\" and give it a `name`")
                }
                _ => format!(
                    "set the import's `match_key` to \"{header}\" and map \"{header}\" to a column of the table in the import's `map`"
                ),
            };
            return refused(Reason::new(
                Some(header),
                Some(ID),
                &format!(
                    "\"{}\" {what}. An import changes what it finds under an id and makes nothing under an id of its own. To add the record as new, skip the id column. To match records by that column's own values instead, {by_values}, and send no `match_id`.",
                    shown(record.key.as_deref().unwrap_or_default())
                ),
            ));
        }
        if let Some(named) = &record.file_id
            && !matches!(self.key, Some(Key::Id { .. }))
            && existing.ids.contains(named)
        {
            return refused(Reason::new(
                self.id_header(),
                Some(ID),
                &format!(
                    "holds the id {named}, which belongs to a record the key does not find, so the record would be added as a copy. Make the key and the id cell name the same record, or clear the id cell."
                ),
            ));
        }
        let mut reasons = Vec::new();
        record.values.judged(true, |present| {
            self.judge_whole(fields, present, true, &mut reasons);
        });
        if reasons.is_empty() {
            Class::New
        } else {
            Class::Refused(reasons.into())
        }
    }

    fn unwritable(&self, held: &Held) -> Option<String> {
        match held.state.as_deref() {
            None | Some("active" | "archived") => None,
            Some("trashed") => Some(format!(
                "The item {} is in the bin, so an import leaves it alone. Restore it in Marfa, then import again.",
                held.id
            )),
            Some(other) => Some(format!(
                "The item {} is {other}, so an import cannot change it.",
                held.id
            )),
        }
    }

    pub(crate) fn same(&self, field: &str, current: &Value, file: &Value) -> bool {
        if self.times.contains(field)
            && let (Some(a), Some(b)) = (current.as_str(), file.as_str())
            && let (Some(a), Some(b)) = (
                marfa_rules::time::epoch_ms(a),
                marfa_rules::time::epoch_ms(b),
            )
        {
            return a == b;
        }
        number::same_value(current, file)
    }

    fn changes(&self, record: &Prepared, held: &Held) -> Box<[Field]> {
        let changed = record
            .values
            .iter()
            .enumerate()
            .filter(|(_, (field, file))| !self.same(field, held.value(field), file))
            .map(|(at, _)| Field::Value(at as u32));
        let time = record.occurred_at.as_deref().filter(|file| {
            !held
                .occurred_at
                .as_deref()
                .is_some_and(|current| same_time(current, file))
        });
        let tags = record
            .tags
            .as_ref()
            .filter(|file| !same_tags(&held.tags, file));
        changed
            .chain(time.map(|_| Field::OccurredAt))
            .chain(tags.map(|_| Field::Tags))
            .collect()
    }

    // Whether an item or a row holds what it held when it was read, in each field a record would change.
    pub(crate) fn still(
        &self,
        record: &Prepared,
        changes: &[Field],
        before: &Held,
        now: &Held,
    ) -> bool {
        changes.iter().all(|change| match change {
            Field::Value(at) => {
                let (field, _) = record.values.at(*at);
                self.same(field, now.value(field), before.value(field))
            }
            Field::OccurredAt => match (&now.occurred_at, &before.occurred_at) {
                (Some(a), Some(b)) => same_time(a, b),
                (a, b) => a.is_none() && b.is_none(),
            },
            Field::Tags => same_tags(&now.tags, &before.tags),
        })
    }

    pub(crate) fn preview(&self, classed: &[(Class, Vec<LinkChange>)]) -> Preview {
        let mut preview = Preview::default();
        let mut listing = Listing::new();
        let mut sampling = Listing::new();
        for (record, (class, links)) in self.records.iter().zip(classed) {
            let counts = &mut preview.counts;
            *match class {
                Class::New => &mut counts.new,
                Class::Changed(..) => &mut counts.changed,
                Class::Unchanged => &mut counts.unchanged,
                Class::Refused(_) => &mut counts.refused,
            } += 1;
            for change in links {
                preview.link_counts.count(&change.action);
            }
            let sampled = matches!(class, Class::New) && preview.samples.len() < SAMPLES;
            if listing.is_full() && !(sampled && !sampling.is_full()) {
                continue;
            }
            let key = record.key.as_deref().map(shown);
            if sampled && !sampling.is_full() {
                let sample = Sample {
                    position: record.position,
                    key: key.clone(),
                    values: record
                        .values
                        .iter()
                        .filter(|(_, value)| !value.is_null())
                        .map(|(name, value)| (name.to_string(), shown_value(value)))
                        .collect(),
                };
                if sampling.takes(|| sample.bytes()) {
                    preview.samples.push(sample);
                }
            }
            let shown = Previewed {
                position: record.position,
                key,
                links: links.clone(),
                outcome: match class {
                    Class::New => Outcome::New,
                    Class::Changed(held, changes) => Outcome::Changed(
                        changes
                            .iter()
                            .map(|field| record.shown_change(*field, held))
                            .collect(),
                    ),
                    Class::Unchanged => Outcome::Unchanged,
                    Class::Refused(reasons) => Outcome::Refused(reasons.clone()),
                },
            };
            if listing.takes(|| shown.bytes()) {
                preview.records.push(shown);
            }
        }
        preview
    }
}

fn same_tags(a: &[String], b: &[String]) -> bool {
    let sorted = |tags: &[String]| {
        let mut tags = tags.to_vec();
        tags.sort();
        tags
    };
    sorted(a) == sorted(b)
}
