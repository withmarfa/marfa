//! An import as the file and the choices make it: each record's values, and what each would do to what Marfa holds.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::sync::Arc;

use marfa_rules::error::field_code;
use marfa_rules::rows::MAX_ROW_BYTES;
use marfa_rules::{integers, number, validation};
use serde_json::{Map, Value};

use crate::convert::{Convert, json_text, unusable};
use crate::error::Refusal;
use crate::link::{
    self, HeldEdge, Link, LinkAction, LinkBy, LinkChange, LinkCounts, MAX_TITLE_CHARS, Named,
    Resolved,
};
use crate::sheet::{Cell, Position, Sheet, is_blank};
use crate::target::{
    ColumnHint, ID, OCCURRED_AT, Options, Proposal, Role, Slot, Target, find_header, id_columns,
    propose, route, slots_of,
};

/// Why one cell, or one record, is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reason {
    /// The file's header of the cell, where a cell is at fault.
    pub header: Option<String>,
    /// The column or field the cell goes to.
    pub column: Option<String>,
    /// Shared by every record one fault refuses, such as each record of a repeated key.
    pub message: Arc<str>,
}

/// A record's reasons, held once and shared by its preview, its plan and its report.
pub type Reasons = Arc<[Reason]>;

impl fmt::Display for Reason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.header {
            Some(header) => write!(f, "column \"{header}\" {}", self.message),
            None => f.write_str(&self.message),
        }
    }
}

/// A value an import would change: what Marfa holds now, and what the file says.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub field: String,
    pub current: Value,
    pub file: Value,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    New,
    Changed(Vec<Change>),
    Unchanged,
    Refused(Reasons),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Previewed {
    pub position: Position,
    pub key: Option<String>,
    pub outcome: Outcome,
    /// What would happen to the record's links.
    pub links: Vec<LinkChange>,
}

/// The most new records a preview carries the values of.
pub const SAMPLES: usize = 5;

/// A new record, with the values the file gives it.
#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
    pub position: Position,
    pub key: Option<String>,
    pub values: Map<String, Value>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Preview {
    pub records: Vec<Previewed>,
    /// The first new records, up to `SAMPLES`, with their values.
    pub samples: Vec<Sample>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub new: usize,
    pub changed: usize,
    pub unchanged: usize,
    pub refused: usize,
}

impl Preview {
    pub fn link_counts(&self) -> LinkCounts {
        let mut counts = LinkCounts::default();
        for change in self.records.iter().flat_map(|record| &record.links) {
            counts.count(&change.action);
        }
        counts
    }

    pub fn counts(&self) -> Counts {
        let mut counts = Counts::default();
        for record in &self.records {
            match record.outcome {
                Outcome::New => counts.new += 1,
                Outcome::Changed(_) => counts.changed += 1,
                Outcome::Unchanged => counts.unchanged += 1,
                Outcome::Refused(_) => counts.refused += 1,
            }
        }
        counts
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Key {
    /// The row or item id the file names.
    Id { header: usize },
    /// A column of the table.
    Column { slot: usize, header: usize },
    /// The `source_id` an item has under the source `import:<type>/<name>`.
    Source { header: usize },
}

impl Key {
    fn header(self) -> usize {
        match self {
            Key::Id { header } | Key::Column { header, .. } | Key::Source { header } => header,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Prepared {
    pub position: Position,
    pub key: Option<String>,
    /// The id the file's id cell names, where it holds one.
    pub file_id: Option<String>,
    pub values: Map<String, Value>,
    /// Tags the file sets; none where it says nothing.
    pub tags: Option<Vec<String>>,
    /// The item's own time the file sets, in UTC; none where it says nothing.
    pub occurred_at: Option<String>,
    pub links: Vec<Named>,
    pub reasons: Reasons,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Held {
    pub id: String,
    pub values: Map<String, Value>,
    pub tags: Vec<String>,
    pub version: Option<u64>,
    /// An item's identifier at its source.
    pub source_id: Option<String>,
    /// An item's lifecycle state.
    pub state: Option<String>,
    /// An item's own time, as Marfa answers it.
    pub occurred_at: Option<String>,
    pub edges: Vec<HeldEdge>,
}

#[derive(Debug, Clone)]
pub(crate) enum Class {
    New,
    Changed(Box<Held>, Vec<Change>),
    Unchanged,
    Refused(Reasons),
}

#[derive(Debug, Default)]
pub(crate) struct Existing {
    pub by_key: HashMap<String, Vec<Held>>,
    pub ids: HashSet<String>,
}

impl Existing {
    pub(crate) fn new() -> Existing {
        Existing::default()
    }
}

#[derive(Debug)]
pub struct Import {
    pub(crate) target: Target,
    pub(crate) slots: Vec<Slot>,
    pub(crate) headers: Vec<String>,
    pub(crate) routes: Vec<Option<usize>>,
    pub(crate) key: Option<Key>,
    pub(crate) name: String,
    pub(crate) clear: bool,
    pub(crate) records: Vec<Prepared>,
    /// The columns of the table made for the file.
    pub(crate) new_columns: Option<Map<String, Value>>,
    /// The new columns proposed as text whose values read as dates.
    pub(crate) hints: Vec<ColumnHint>,
    pub(crate) links: Vec<Link>,
    link_headers: Vec<usize>,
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

/// A word as a shell takes it whole: bare where it holds only plain characters, else in single quotes.
fn shell_word(word: &str) -> String {
    let plain = !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_@%+=:,./-".contains(c));
    if plain {
        word.to_string()
    } else {
        format!("'{}'", word.replace('\'', r"'\''"))
    }
}

/// Whether two times name one instant, however each is written; a text that is no time is the same only as itself.
pub(crate) fn same_time(a: &str, b: &str) -> bool {
    match (
        marfa_rules::time::epoch_ms(a),
        marfa_rules::time::epoch_ms(b),
    ) {
        (Some(a), Some(b)) => a == b,
        _ => a == b,
    }
}

fn padded(text: &str) -> String {
    format!(
        "\"{text}\" has spaces around it, so it would not find the record \"{}\" holds. Remove the spaces.",
        text.trim()
    )
}

fn tag_list(cell: &Cell) -> Result<Vec<String>, String> {
    let items: Vec<Value> = match cell {
        Cell::Json(Value::Array(items)) => items.clone(),
        Cell::Text(text) if text.trim_start().starts_with('[') => match json_text(text.trim())? {
            Value::Array(items) => items,
            _ => return Err("is not a list of tags.".into()),
        },
        Cell::Text(text) => text
            .split(',')
            .map(|tag| Value::String(tag.trim().to_string()))
            .filter(|tag| tag.as_str() != Some(""))
            .collect(),
        Cell::Integer(_) | Cell::Float(_) | Cell::Bool(_) => vec![crate::convert::text(cell)?],
        _ => return Err("is not a list of tags. Write the tags separated by commas.".into()),
    };
    let mut tags: Vec<String> = Vec::new();
    for item in items {
        let Value::String(tag) = item else {
            return Err("holds a tag that is not text.".into());
        };
        if !tags.contains(&tag) {
            tags.push(tag);
        }
    }
    validation::tags(&tags).map_err(|error| format!("{}.", error.message))?;
    Ok(tags)
}

fn link_columns(sheet: &Sheet, target: &Target, options: &Options) -> Result<Vec<usize>, Refusal> {
    let mut columns = Vec::with_capacity(options.links.len());
    for (at, link) in options.links.iter().enumerate() {
        if !matches!(target, Target::Items { .. }) {
            return Err(Refusal::Choice("Only an import of items links.".into()));
        }
        let column = find_header(&sheet.headers, &link.header)?;
        if options.skip.contains(&sheet.headers[column]) {
            return Err(Refusal::Choice(format!(
                "The column \"{}\" is both skipped and linked.",
                link.header
            )));
        }
        // One edge joins two items under a type, so two columns of one type could not be told apart.
        if options.links[..at]
            .iter()
            .any(|earlier| earlier.edge_type == link.edge_type)
        {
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

    /// The columns that link, with the edge type each writes.
    pub fn linked(&self) -> Vec<(&str, &str)> {
        self.links
            .iter()
            .zip(&self.link_headers)
            .map(|(link, at)| (self.headers[*at].as_str(), link.edge_type.as_str()))
            .collect()
    }

    pub(crate) fn type_id(&self) -> &str {
        match &self.target {
            Target::Items { type_id, .. } => type_id,
            _ => "",
        }
    }

    /// Reads every record against the target. A choice that cannot work, or a file with no match for a column, is refused whole; a record that cannot be written is refused alone, with its reasons.
    pub fn new(sheet: Sheet, target: Target, options: Options) -> Result<Import, Refusal> {
        let mut formats = options.formats.clone();
        formats.column_date_formats = formats
            .column_date_formats
            .iter()
            .map(|(name, format)| {
                let at = find_header(&sheet.headers, name).map_err(|_| {
                    Refusal::Choice(format!(
                        "A date format is given for \"{name}\", which is not a column of the file. Its columns are: {}.",
                        sheet.headers.join(", ")
                    ))
                })?;
                Ok((sheet.headers[at].clone(), format.clone()))
            })
            .collect::<Result<_, Refusal>>()?;
        let convert = Convert::new(&formats)?;
        if matches!(target, Target::Items { .. }) && !source_name(&options.name) {
            return Err(Refusal::Choice(
                "An import of items needs a name of lowercase letters, digits, hyphens, underscores and points, at most 64 characters. Items are written under the source import:<type>/<name>.".into(),
            ));
        }
        let ids = id_columns(&sheet);
        let key_header = options
            .key
            .as_deref()
            .map(|name| find_header(&sheet.headers, name))
            .transpose()?;
        let match_header = options
            .match_id
            .as_deref()
            .map(|name| find_header(&sheet.headers, name))
            .transpose()?;
        if key_header.is_some() && match_header.is_some() {
            return Err(Refusal::Choice(
                "Name a key or a column of ids to match on, not both.".into(),
            ));
        }
        let link_headers = link_columns(&sheet, &target, &options)?;
        let (slots, routes, new_columns, hints) = match &target {
            Target::NewTable { .. } => {
                let Proposal {
                    slots,
                    routes,
                    hints,
                } = propose(&sheet, &options, &convert)?;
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
                    &options,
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
                    &options,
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
                        sheet.headers[header]
                    )));
                }
            },
            (Some(header), None) => Some(match (&target, routes[header]) {
                (Target::Items { .. }, _) => Key::Source { header },
                (_, Some(slot)) if slots[slot].role == Role::Value => Key::Column { slot, header },
                (_, Some(_)) => {
                    return Err(Refusal::Choice(format!(
                        "The column \"{}\" goes to the id of a row, so it cannot be the key. Use match id on it to find rows by their ids, or send it to a column of the table with a mapping to use its values as the key.",
                        sheet.headers[header]
                    )));
                }
                _ => {
                    return Err(Refusal::Choice(format!(
                        "The column \"{}\" goes to no column of the table, so it cannot be matched on. Send it to a column with a mapping.",
                        sheet.headers[header]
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
        let mut import = Import {
            target,
            slots,
            headers: sheet.headers.clone(),
            routes,
            key,
            name: options.name.clone(),
            clear: options.clear,
            records: Vec::with_capacity(sheet.records.len()),
            new_columns,
            hints,
            links: options.links.clone(),
            link_headers,
        };
        let mut reasons = Vec::with_capacity(sheet.records.len());
        for record in &sheet.records {
            let (prepared, found) =
                import.prepare(record.position, &record.cells, record.overflow, &convert);
            import.records.push(prepared);
            reasons.push(found);
        }
        import.refuse_repeated_keys(&mut reasons);
        for (record, found) in import.records.iter_mut().zip(reasons) {
            record.reasons = found.into();
        }
        Ok(import)
    }

    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// For each of the file's headers, the column, field or id it goes to, or none where it is skipped.
    pub fn routing(&self) -> Vec<(&str, Option<&str>)> {
        self.headers
            .iter()
            .zip(&self.routes)
            .map(|(header, at)| (header.as_str(), at.map(|at| self.slots[at].name.as_str())))
            .collect()
    }

    /// The columns of the table that will be made, for a new table.
    pub fn new_columns(&self) -> Option<&Map<String, Value>> {
        self.new_columns.as_ref()
    }

    /// The new table's columns proposed as text whose every value reads as a date, with the layouts that fit.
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
            Key::Id { .. } => Some(held.id.clone()),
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

    fn prepare(
        &self,
        position: Position,
        cells: &[Cell],
        overflow: usize,
        convert: &Convert,
    ) -> (Prepared, Vec<Reason>) {
        let mut prepared = Prepared {
            position,
            key: None,
            file_id: None,
            values: Map::new(),
            tags: None,
            occurred_at: None,
            links: Vec::new(),
            reasons: Reasons::default(),
        };
        let mut reasons = Vec::new();
        let mut refuse = |header: &str, column: Option<&str>, message: String| {
            reasons.push(Reason {
                header: Some(header.to_string()),
                column: column.map(str::to_string),
                message: message.into(),
            });
        };
        let mut id = None;
        let mut tags = None;
        let mut occurred_at = None;
        let mut values = Map::new();
        for (index, cell) in cells.iter().enumerate() {
            let Some(at) = self.routes[index] else {
                continue;
            };
            let slot = &self.slots[at];
            let header = &self.headers[index];
            if is_blank(cell) {
                if self.clear {
                    match slot.role {
                        Role::Value => {
                            values.insert(slot.name.clone(), Value::Null);
                        }
                        Role::Tags => tags = Some(Vec::new()),
                        Role::Id | Role::OccurredAt => {}
                    }
                }
                continue;
            }
            if let Some(why) = unusable(cell) {
                refuse(header, Some(&slot.name), why);
                continue;
            }
            match slot.role {
                Role::Id => match convert.value(cell, &slot.definition) {
                    Ok(Value::String(text)) if text != text.trim() => {
                        refuse(header, Some(ID), padded(&text));
                    }
                    Ok(Value::String(text)) if validation::is_id(&text) => id = Some(text),
                    Ok(_) => refuse(
                        header,
                        Some(ID),
                        "is not an id. A row or item id is a UUIDv7 in lowercase.".into(),
                    ),
                    Err(why) => refuse(header, Some(ID), why),
                },
                Role::Tags => match tag_list(cell) {
                    Ok(list) => tags = Some(list),
                    Err(why) => refuse(header, Some(&slot.name), why),
                },
                Role::OccurredAt => match convert.occurred_at(cell, Some(header)) {
                    Ok(time) => occurred_at = Some(time),
                    Err(why) => refuse(header, Some(&slot.name), why),
                },
                Role::Value => match convert.value_in(cell, &slot.definition, Some(header)) {
                    Ok(value) => {
                        values.insert(slot.name.clone(), value);
                    }
                    Err(why) => refuse(header, Some(&slot.name), why),
                },
            }
        }
        if overflow > 0 {
            reasons.push(Reason {
                header: None,
                column: None,
                message: format!(
                    "The record has {overflow} value{} past the last header, which an import would lose. Give each column a header.",
                    if overflow == 1 { "" } else { "s" }
                ).into(),
            });
        }
        if reasons.is_empty() {
            self.judge_whole(&values, false, &mut reasons);
            if matches!(self.target, Target::Rows { .. } | Target::NewTable { .. })
                && number::to_vec(&values).is_ok_and(|bytes| bytes.len() > MAX_ROW_BYTES)
            {
                reasons.push(Reason {
                    header: None,
                    column: None,
                    message: format!("The row's values come to more than {MAX_ROW_BYTES} bytes, which a row holds at most.").into(),
                });
            }
        }
        if let Some(key) = self.key {
            let header = self.headers[key.header()].clone();
            let column = match key {
                Key::Id { .. } => ID.to_string(),
                Key::Column { slot, .. } => self.slots[slot].name.clone(),
                Key::Source { .. } => "source_id".to_string(),
            };
            let mut found = match key {
                Key::Id { .. } => id.clone().map(|id| (id.clone(), id)),
                Key::Column { slot, .. } => values
                    .get(&self.slots[slot].name)
                    .filter(|value| !value.is_null())
                    .map(|value| (self.key_of(slot, value), key_text(value))),
                Key::Source { header: at } => {
                    let cell = &cells[at];
                    let unusable = unusable(cell).filter(|_| self.routes[at].is_none());
                    if let Some(why) = unusable {
                        reasons.push(Reason {
                            header: Some(header.clone()),
                            column: Some(column.clone()),
                            message: why.into(),
                        });
                        None
                    } else if is_blank(cell) {
                        None
                    } else {
                        match crate::convert::text(cell) {
                            Ok(Value::String(text)) => Some((text.clone(), text)),
                            Ok(_) => None,
                            Err(why) => {
                                reasons.push(Reason {
                                    header: Some(header.clone()),
                                    column: Some(column.clone()),
                                    message: why.into(),
                                });
                                None
                            }
                        }
                    }
                }
            };
            if let Some((_, raw)) = &found
                && !matches!(key, Key::Id { .. })
                && *raw != raw.trim()
                && matches!(self.key_kind(key), Some("string" | "url" | "email") | None)
            {
                reasons.push(Reason {
                    header: Some(header.clone()),
                    column: Some(column.clone()),
                    message: padded(raw).into(),
                });
                found = None;
            }
            prepared.key = found.map(|(key, _)| key);
            if prepared.key.is_none() && reasons.is_empty() {
                reasons.push(Reason {
                    header: Some(header),
                    column: Some(column),
                    message: "is blank, and it is the column a record is matched on.".into(),
                });
            }
        }
        for at in 0..self.links.len() {
            let named = match self.named(at, &cells[self.link_headers[at]], convert) {
                Ok(named) => named,
                Err(message) => {
                    reasons.push(Reason {
                        header: Some(self.headers[self.link_headers[at]].clone()),
                        column: Some(self.links[at].edge_type.clone()),
                        message: message.into(),
                    });
                    Named::Absent
                }
            };
            prepared.links.push(named);
        }
        prepared.file_id = id;
        prepared.tags = tags;
        prepared.occurred_at = occurred_at;
        prepared.values = values;
        (prepared, reasons)
    }

    fn named(&self, at: usize, cell: &Cell, convert: &Convert) -> Result<Named, String> {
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
        let header = &self.headers[self.link_headers[at]];
        let value = match &self.links[at].by {
            LinkBy::Field { definition, .. } => convert.value_in(cell, definition, Some(header))?,
            _ => crate::convert::text(cell)?,
        };
        let text = key_text(&value);
        match &self.links[at].by {
            LinkBy::Title if text.chars().count() > MAX_TITLE_CHARS => {
                return Err(format!(
                    "is longer than the {MAX_TITLE_CHARS} characters a title is matched by."
                ));
            }
            LinkBy::Title => {}
            _ if value.is_string() && text != text.trim() => return Err(padded(&text)),
            LinkBy::Field { name, .. } if link::filter_of(name, &[&value]).is_none() => {
                return Err("cannot be written in a filter, so no item can be found by it.".into());
            }
            _ => {}
        }
        Ok(Named::Name { text, value })
    }

    pub(crate) fn names(&self, at: usize) -> Vec<(String, Value)> {
        let mut seen = HashSet::new();
        self.records
            .iter()
            .filter(|record| record.reasons.is_empty())
            .filter_map(|record| match &record.links[at] {
                Named::Name { text, value } if seen.insert(text.clone()) => {
                    Some((text.clone(), value.clone()))
                }
                _ => None,
            })
            .collect()
    }

    fn key_kind(&self, key: Key) -> Option<&str> {
        match key {
            Key::Column { slot, .. } => self.slots[slot]
                .definition
                .get("type")
                .and_then(Value::as_str),
            _ => None,
        }
    }

    fn header_of(&self, slot: usize) -> Option<String> {
        self.routes
            .iter()
            .position(|route| *route == Some(slot))
            .map(|index| self.headers[index].clone())
    }

    fn judge_whole(&self, values: &Map<String, Value>, complete: bool, reasons: &mut Vec<Reason>) {
        let mut found = Vec::new();
        if let Err(error) = integers::refuse_in_value(values) {
            found.push(error);
        }
        let complete_values: Map<String, Value> = values
            .iter()
            .filter(|(_, value)| !(complete && value.is_null()))
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        let judged = match &self.target {
            Target::Items { fields, .. } => {
                let held: BTreeMap<&str, &Value> = fields
                    .iter()
                    .map(|(name, field)| (name.as_str(), field))
                    .collect();
                validation::properties(&held, &complete_values, complete)
            }
            _ => match self.columns() {
                Some(columns) => validation::row_values(columns, &complete_values, complete, &[]),
                None => Ok(()),
            },
        };
        if let Err(error) = judged {
            found.push(error);
        }
        for error in found {
            if error.fields.is_empty() {
                reasons.push(Reason {
                    header: None,
                    column: None,
                    message: error.message.into(),
                });
            }
            let noun = if matches!(self.target, Target::Items { .. }) {
                "field"
            } else {
                "column"
            };
            for field in error.fields {
                let column = field
                    .path
                    .split('.')
                    .next()
                    .unwrap_or(&field.path)
                    .to_string();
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
                reasons.push(Reason {
                    header,
                    column: Some(column),
                    message: message.into(),
                });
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
                "The key \"{key}\" appears in {} records: {}. Each record needs its own key.",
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

    /// The first few of the records at `at`, then how many more there are, so a message stays short however many records share a fault.
    fn places(&self, at: &[usize]) -> String {
        const NAMED: usize = 5;
        let mut places: Vec<String> = at
            .iter()
            .take(NAMED)
            .map(|at| self.records[*at].position.to_string())
            .collect();
        if at.len() > NAMED {
            places.push(format!("and {} more", at.len() - NAMED));
        }
        places.join(", ")
    }

    /// What each record would do, given what Marfa holds. A table made for the file holds nothing, so an id the file names is the id its row is made under.
    pub(crate) fn classify(
        &self,
        existing: &Existing,
        resolved: &Resolved,
        fresh: bool,
    ) -> Vec<(Class, Vec<LinkChange>)> {
        let mut classed: Vec<(Class, Vec<LinkChange>)> = self
            .records
            .iter()
            .map(|record| {
                let class = self.classify_one(record, existing, fresh);
                self.link(record, existing, resolved, class)
            })
            .collect();
        self.refuse_shared_targets(&mut classed);
        classed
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
        let held = record
            .key
            .as_ref()
            .and_then(|key| existing.by_key.get(key))
            .and_then(|found| found.first());
        let edges = held.map_or(&[][..], |held| held.edges.as_slice());
        let source = self.source();
        let mut changes = Vec::new();
        let mut reasons = Vec::new();
        for (at, link) in self.links.iter().enumerate() {
            let named = &record.links[at];
            let planned = match named {
                Named::Name { text, .. } => link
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
            .and_then(|target| link::plan(link, &source, named, target.as_deref(), edges));
            match planned {
                Ok(planned) => changes.extend(planned),
                Err(message) => reasons.push(Reason {
                    header: Some(self.headers[self.link_headers[at]].clone()),
                    column: Some(link.edge_type.clone()),
                    message: message.into(),
                }),
            }
        }
        if !reasons.is_empty() {
            return (Class::Refused(reasons.into()), Vec::new());
        }
        let class = match (class, held) {
            (Class::Unchanged, Some(held)) if !changes.is_empty() => {
                Class::Changed(Box::new(held.clone()), Vec::new())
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
            let mut chosen: HashMap<String, Vec<usize>> = HashMap::new();
            for (index, (_, changes)) in classed.iter().enumerate() {
                for change in changes {
                    if change.edge_type != link.edge_type {
                        continue;
                    }
                    if let LinkAction::Add { to } | LinkAction::Move { to, .. } = &change.action {
                        chosen.entry(to.clone()).or_default().push(index);
                    }
                }
            }
            for (target, records) in chosen.into_iter().filter(|(_, held)| held.len() > 1) {
                let reasons: Reasons = Arc::new([Reason {
                    header: Some(self.headers[self.link_headers[at]].clone()),
                    column: Some(link.edge_type.clone()),
                    message: format!(
                        "names {target}, as {} do, and an item takes one edge of type {} from others.",
                        self.places(&records),
                        link.edge_type
                    )
                    .into(),
                }]);
                for index in records {
                    classed[index] = (Class::Refused(reasons.clone()), Vec::new());
                }
            }
        }
    }

    fn classify_one(&self, record: &Prepared, existing: &Existing, fresh: bool) -> Class {
        if !record.reasons.is_empty() {
            return Class::Refused(record.reasons.clone());
        }
        let found = record
            .key
            .as_ref()
            .and_then(|key| existing.by_key.get(key))
            .map_or(&[][..], Vec::as_slice);
        match found {
            [] => self.unmatched(record, existing, fresh),
            [held] => {
                if let Some(why) = self.unwritable(held) {
                    return Class::Refused(
                        vec![Reason {
                            header: self.key.map(|key| self.headers[key.header()].clone()),
                            column: None,
                            message: why.into(),
                        }]
                        .into(),
                    );
                }
                if let Some(refusal) = self.other_id(record, &held.id) {
                    return refusal;
                }
                let changes = self.changes(record, held);
                if changes.is_empty() {
                    Class::Unchanged
                } else {
                    Class::Changed(Box::new(held.clone()), changes)
                }
            }
            several => Class::Refused(
                vec![Reason {
                    header: None,
                    column: None,
                    message: format!(
                        "The key \"{}\" matches {} rows or items ({}). Match on something unique.",
                        record.key.as_deref().unwrap_or_default(),
                        several.len(),
                        several
                            .iter()
                            .map(|held| held.id.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                    .into(),
                }]
                .into(),
            ),
        }
    }

    fn id_header(&self) -> Option<String> {
        self.routes
            .iter()
            .position(|route| route.is_some_and(|at| self.slots[at].role == Role::Id))
            .map(|index| self.headers[index].clone())
    }

    fn other_id(&self, record: &Prepared, id: &str) -> Option<Class> {
        let named = record.file_id.as_deref()?;
        if matches!(self.key, Some(Key::Id { .. })) || named == id {
            return None;
        }
        Some(Class::Refused(vec![Reason {
            header: self.id_header(),
            column: Some(ID.into()),
            message: format!(
                "holds the id {named}, but the key finds the record with the id {id}. Make the id cell match the key, or clear it."
            ).into(),
        }].into()))
    }

    fn unmatched(&self, record: &Prepared, existing: &Existing, fresh: bool) -> Class {
        let what = match (&self.target, self.key) {
            _ if fresh => None,
            (Target::Rows { .. }, Some(Key::Id { .. })) => Some("matches no row of the table"),
            (Target::Items { .. }, Some(Key::Id { .. })) => {
                Some("matches no item, or the item is in the bin")
            }
            _ => None,
        };
        if let (Some(what), Some(key)) = (what, self.key) {
            let header = &self.headers[key.header()];
            let word = shell_word(header);
            let by_values = match &self.target {
                Target::Items { .. } => {
                    format!(
                        "--match-key {word} --as <name> matches records by that column's own values"
                    )
                }
                _ => format!(
                    "--match-key {word} --map {}=<column> matches records by that column's own values",
                    shell_word(header)
                ),
            };
            return Class::Refused(vec![Reason {
                header: Some(header.clone()),
                column: Some(ID.into()),
                message: format!(
                    "\"{}\" {what}. An import changes what it finds under an id and makes nothing under an id of its own. To add the record as new, skip the id column; {by_values}.",
                    record.key.as_deref().unwrap_or_default()
                ).into(),
            }].into());
        }
        if let Some(named) = &record.file_id
            && !matches!(self.key, Some(Key::Id { .. }))
            && existing.ids.contains(named)
        {
            return Class::Refused(vec![Reason {
                header: self.id_header(),
                column: Some(ID.into()),
                message: format!(
                    "holds the id {named}, which belongs to a record the key does not find, so the record would be added as a copy. Make the key and the id cell name the same record, or clear the id cell."
                ).into(),
            }].into());
        }
        let mut reasons = Vec::new();
        self.judge_whole(&record.values, true, &mut reasons);
        if reasons.is_empty() {
            Class::New
        } else {
            Class::Refused(reasons.into())
        }
    }

    /// Why an item found cannot be changed: only an active or archived item can.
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

    pub(crate) fn is_own_time(&self, field: &str) -> bool {
        field == OCCURRED_AT && matches!(self.target, Target::Items { .. })
    }

    pub(crate) fn same(&self, field: &str, current: &Value, file: &Value) -> bool {
        let kind = self
            .slots
            .iter()
            .find(|slot| slot.name == field)
            .and_then(|slot| slot.definition.get("type"))
            .and_then(Value::as_str);
        if kind == Some("datetime")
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

    fn changes(&self, record: &Prepared, held: &Held) -> Vec<Change> {
        let mut changes: Vec<Change> = record
            .values
            .iter()
            .filter_map(|(field, file)| {
                let current = held.values.get(field).unwrap_or(&Value::Null);
                (!self.same(field, current, file)).then(|| Change {
                    field: field.clone(),
                    current: current.clone(),
                    file: file.clone(),
                })
            })
            .collect();
        if let Some(file) = &record.occurred_at
            && !held
                .occurred_at
                .as_deref()
                .is_some_and(|current| same_time(current, file))
        {
            changes.push(Change {
                field: OCCURRED_AT.into(),
                current: held.occurred_at.clone().map_or(Value::Null, Value::String),
                file: Value::String(file.clone()),
            });
        }
        if let Some(file) = &record.tags {
            let (mut now, mut then) = (held.tags.clone(), file.clone());
            now.sort();
            then.sort();
            if now != then {
                changes.push(Change {
                    field: "tags".into(),
                    current: Value::from(held.tags.clone()),
                    file: Value::from(file.clone()),
                });
            }
        }
        changes
    }

    /// The header of the file's column that finds each record again, where there is one.
    pub fn key_header(&self) -> Option<&str> {
        self.key.map(|key| self.headers[key.header()].as_str())
    }

    pub(crate) fn preview(&self, classes: &[Class], links: &[Vec<LinkChange>]) -> Preview {
        Preview {
            samples: self
                .records
                .iter()
                .zip(classes)
                .filter(|(_, class)| matches!(class, Class::New))
                .take(SAMPLES)
                .map(|(record, _)| Sample {
                    position: record.position,
                    key: record.key.clone(),
                    values: record
                        .values
                        .iter()
                        .filter(|(_, value)| !value.is_null())
                        .map(|(name, value)| (name.clone(), value.clone()))
                        .collect(),
                })
                .collect(),
            records: self
                .records
                .iter()
                .zip(classes)
                .zip(links)
                .map(|((record, class), links)| Previewed {
                    position: record.position,
                    key: record.key.clone(),
                    links: links.clone(),
                    outcome: match class {
                        Class::New => Outcome::New,
                        Class::Changed(_, changes) => Outcome::Changed(changes.clone()),
                        Class::Unchanged => Outcome::Unchanged,
                        Class::Refused(reasons) => Outcome::Refused(reasons.clone()),
                    },
                })
                .collect(),
        }
    }
}
