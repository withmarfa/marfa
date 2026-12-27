use std::collections::{BTreeMap, HashMap, HashSet};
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
    self, HeldEdge, Link, LinkAction, LinkBy, LinkChange, LinkCounts, MAX_TITLE_CHARS, Named,
    Resolved,
};
use crate::read::{MAX_CELLS, values_in};
use crate::run::MAX_ITEM_PAGE_BYTES;
use crate::sheet::{Cell, Position, Sheet, is_blank, listed, shown};
use crate::target::{
    ColumnHint, ID, OCCURRED_AT, Options, Proposal, Role, Slot, Target, find_header, id_columns,
    propose, route, slots_of, whole_header,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Reason {
    pub(crate) header: Option<Arc<str>>,
    pub(crate) column: Option<String>,
    pub(crate) message: Arc<str>,
}

pub(crate) type Reasons = Arc<[Reason]>;

// Each list of records in a preview or a report is cut here, and its counts are whole. The reasons of a refused record past it are never shown, so they are not kept.
pub const LISTED: usize = 1000;

fn unlisted() -> Reason {
    Reason {
        header: None,
        column: None,
        message: "The record is refused, past the ones that are listed.".into(),
    }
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

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Preview {
    pub(crate) records: Vec<Previewed>,
    pub(crate) samples: Vec<Sample>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Counts {
    pub(crate) new: usize,
    pub(crate) changed: usize,
    pub(crate) unchanged: usize,
    pub(crate) refused: usize,
}

impl Preview {
    pub(crate) fn link_counts(&self) -> LinkCounts {
        let mut counts = LinkCounts::default();
        for change in self.records.iter().flat_map(|record| &record.links) {
            counts.count(&change.action);
        }
        counts
    }

    pub(crate) fn counts(&self) -> Counts {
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

    pub(crate) fn get(&self, name: &str) -> Option<&Value> {
        self.iter()
            .find_map(|(held, value)| (held == name).then_some(value))
    }

    // Without the values that clear a field, where only what is left counts.
    pub(crate) fn present(&self) -> Map<String, Value> {
        self.map(|value| !value.is_null())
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

#[derive(Debug, Clone)]
pub(crate) struct Prepared {
    pub(crate) position: Position,
    pub(crate) key: Option<String>,
    pub(crate) file_id: Option<String>,
    pub(crate) values: Values,
    pub(crate) tags: Option<Vec<String>>,
    pub(crate) occurred_at: Option<String>,
    pub(crate) links: Vec<Named>,
    pub(crate) reasons: Reasons,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Held {
    pub(crate) id: String,
    pub(crate) values: Map<String, Value>,
    pub(crate) tags: Vec<String>,
    pub(crate) version: Option<u64>,
    pub(crate) source_id: Option<String>,
    pub(crate) state: Option<String>,
    pub(crate) occurred_at: Option<String>,
    pub(crate) edges: Vec<HeldEdge>,
}

#[derive(Debug, Clone)]
pub(crate) enum Class {
    New,
    Changed(Arc<Held>, Vec<Change>),
    Unchanged,
    Refused(Reasons),
}

#[derive(Debug, Default)]
pub(crate) struct Existing {
    pub(crate) by_key: HashMap<String, Vec<Arc<Held>>>,
    pub(crate) ids: HashSet<String>,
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
    names: Vec<Arc<str>>,
    pub(crate) headers: Vec<String>,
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
    let list = match cell {
        Cell::Json(value) => Some((**value).clone()),
        Cell::Text(text) if text.trim_start().starts_with('[') => Some(json_text(text.trim())?),
        Cell::Text(_) => None,
        Cell::Integer(_) | Cell::Float(_) | Cell::Bool(_) => {
            Some(Value::Array(vec![crate::convert::text(cell)?]))
        }
        _ => return Err(NOT_TAGS.into()),
    };
    let written: Vec<&str> = match (&list, cell) {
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
                shown(&link.header)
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

    pub fn linked(&self) -> Vec<(&str, &str)> {
        self.links
            .iter()
            .zip(&self.link_headers)
            .map(|(link, at)| (&*self.shown_headers[*at], link.edge_type.as_str()))
            .collect()
    }

    pub(crate) fn type_id(&self) -> &str {
        match &self.target {
            Target::Items { type_id, .. } => type_id,
            _ => "",
        }
    }

    pub fn new(sheet: Sheet, target: Target, options: Options) -> Result<Import, Refusal> {
        let whole = |given: String| whole_header(&sheet.headers, given);
        let options = Options {
            map: options
                .map
                .into_iter()
                .map(|(header, to)| (whole(header), to))
                .collect(),
            skip: options.skip.into_iter().map(whole).collect(),
            ..options
        };
        let mut formats = options.formats.clone();
        formats.column_date_formats = formats
            .column_date_formats
            .iter()
            .map(|(name, format)| {
                let at = find_header(&sheet.headers, name).map_err(|_| {
                    Refusal::Choice(format!(
                        "A date format is given for \"{}\", which is not a column of the file. Its columns are: {}.",
                        shown(name),
                        listed(&sheet.headers)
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
        let records = sheet.records;
        let mut import = Import {
            target,
            names: slots.iter().map(|slot| slot.name.as_str().into()).collect(),
            slots,
            shown_headers: sheet
                .headers
                .iter()
                .map(|header| shown(header).into())
                .collect(),
            headers: sheet.headers,
            routes,
            key,
            name: options.name,
            clear: options.clear,
            records: Vec::with_capacity(records.len()),
            new_columns,
            hints,
            links: options.links,
            link_headers,
        };
        for (link, at) in import.links.iter_mut().zip(&import.link_headers) {
            link.header = import.shown_headers[*at].to_string();
        }
        let mut reasons = Vec::with_capacity(records.len());
        let mut room = MAX_CELLS;
        let mut refused = 0;
        for record in records {
            if options.stop.load(Ordering::Relaxed) {
                return Err(Refusal::Stopped);
            }
            let (prepared, mut found) = import.prepare(
                record.position,
                &record.cells,
                record.overflow,
                &convert,
                &mut room,
            )?;
            refused += usize::from(!found.is_empty());
            if refused > LISTED && !found.is_empty() {
                found = vec![unlisted()];
            }
            import.records.push(prepared);
            reasons.push(found);
        }
        import.refuse_repeated_keys(&mut reasons);
        for (record, found) in import.records.iter_mut().zip(reasons) {
            record.reasons = found.into();
        }
        Ok(import)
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
        room: &mut usize,
    ) -> Result<(Prepared, Vec<Reason>), Refusal> {
        let mut prepared = Prepared {
            position,
            key: None,
            file_id: None,
            values: Values::default(),
            tags: None,
            occurred_at: None,
            links: Vec::new(),
            reasons: Reasons::default(),
        };
        let mut reasons = Vec::new();
        let mut refuse = |header: &Arc<str>, column: Option<&str>, message: String| {
            reasons.push(Reason {
                header: Some(header.clone()),
                column: column.map(str::to_string),
                message: message.into(),
            });
        };
        let mut id = None;
        let mut tags = None;
        let mut occurred_at = None;
        let mut values = Values::default();
        let (most_bytes, too_large) = match self.target {
            Target::Items { .. } => (
                MAX_ITEM_PAGE_BYTES,
                "The record is too large to send.".into(),
            ),
            _ => (
                MAX_ROW_BYTES,
                format!(
                    "The row's values come to more than {MAX_ROW_BYTES} bytes, which a row holds at most."
                ),
            ),
        };
        let mut bytes = 0;
        for (index, cell) in cells.iter().enumerate() {
            let Some(at) = self.routes[index] else {
                continue;
            };
            let slot = &self.slots[at];
            let header = &self.shown_headers[index];
            let formatted_by = Some(self.headers[index].as_str());
            if is_blank(cell) {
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
            if let Some(why) = unusable(cell) {
                refuse(header, Some(&slot.name), why);
                continue;
            }
            let held = match cell {
                Cell::Text(text) if slot.takes_json() => values_in(text),
                _ => 1,
            };
            *room = room
                .checked_sub(held)
                .ok_or(Refusal::TooManyValues { limit: MAX_CELLS })?;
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
                Role::OccurredAt => match convert.occurred_at(cell, formatted_by) {
                    Ok(time) => occurred_at = Some(time),
                    Err(why) => refuse(header, Some(&slot.name), why),
                },
                Role::Value => match convert.value_in(cell, &slot.definition, formatted_by) {
                    Ok(value) => {
                        bytes += least_bytes(&value);
                        if bytes <= most_bytes {
                            values.0.push((self.names[at].clone(), value));
                        }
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
        values.0.shrink_to_fit();
        if bytes > most_bytes {
            values = Values::default();
            reasons.push(Reason {
                header: None,
                column: None,
                message: too_large.into(),
            });
        } else if reasons.is_empty() {
            let whole = values.map(|_| true);
            self.judge_whole(&whole, false, &mut reasons);
            if !matches!(self.target, Target::Items { .. })
                && number::to_vec(&whole).is_ok_and(|bytes| bytes.len() > MAX_ROW_BYTES)
            {
                reasons.push(Reason {
                    header: None,
                    column: None,
                    message: too_large.into(),
                });
            }
        }
        if let Some(key) = self.key {
            let header = self.shown_headers[key.header()].clone();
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
                        header: Some(self.shown_headers[self.link_headers[at]].clone()),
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
        Ok((prepared, reasons))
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

    fn header_of(&self, slot: usize) -> Option<Arc<str>> {
        self.routes
            .iter()
            .position(|route| *route == Some(slot))
            .map(|index| self.shown_headers[index].clone())
    }

    fn judge_whole(&self, values: &Map<String, Value>, complete: bool, reasons: &mut Vec<Reason>) {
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
            Target::Items { fields, .. } => {
                let held: BTreeMap<&str, &Value> = fields
                    .iter()
                    .map(|(name, field)| (name.as_str(), field))
                    .collect();
                validation::properties(&held, values, complete)
            }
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
                reasons.push(Reason {
                    header: None,
                    column: None,
                    message: error.message.into(),
                });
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
        &self,
        existing: &Existing,
        resolved: &Resolved,
        fresh: bool,
    ) -> Vec<(Class, Vec<LinkChange>)> {
        let past_listed: Reasons = Arc::new([unlisted()]);
        let mut refused = 0;
        let mut classed: Vec<(Class, Vec<LinkChange>)> = self
            .records
            .iter()
            .map(|record| {
                let class = self.classify_one(record, existing, fresh);
                let (class, changes) = self.link(record, existing, resolved, class);
                refused += usize::from(matches!(class, Class::Refused(_)));
                match class {
                    Class::Refused(_) if refused > LISTED && record.reasons.is_empty() => {
                        (Class::Refused(past_listed.clone()), changes)
                    }
                    class => (class, changes),
                }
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
                    header: Some(self.shown_headers[self.link_headers[at]].clone()),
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
                Class::Changed(Arc::clone(held), Vec::new())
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
                    header: Some(self.shown_headers[self.link_headers[at]].clone()),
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
                            header: self.key.map(|key| self.shown_headers[key.header()].clone()),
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
                    Class::Changed(Arc::clone(held), changes)
                }
            }
            several => Class::Refused(
                vec![Reason {
                    header: None,
                    column: None,
                    message: format!(
                        "The key \"{}\" matches {} rows or items: {}. Match on something unique.",
                        shown(record.key.as_deref().unwrap_or_default()),
                        several.len(),
                        first_few(several.iter().map(|held| held.id.clone()), several.len())
                    )
                    .into(),
                }]
                .into(),
            ),
        }
    }

    fn id_header(&self) -> Option<Arc<str>> {
        self.routes
            .iter()
            .position(|route| route.is_some_and(|at| self.slots[at].role == Role::Id))
            .map(|index| self.shown_headers[index].clone())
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
            return Class::Refused(vec![Reason {
                header: Some(header.clone()),
                column: Some(ID.into()),
                message: format!(
                    "\"{}\" {what}. An import changes what it finds under an id and makes nothing under an id of its own. To add the record as new, skip the id column. To match records by that column's own values instead, {by_values}, and send no `match_id`.",
                    shown(record.key.as_deref().unwrap_or_default())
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
        self.judge_whole(&record.values.present(), true, &mut reasons);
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
                    field: field.to_string(),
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
                    values: record.values.present(),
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
