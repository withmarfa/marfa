//! An import as the file and the choices make it: each record's values, and what each would do to what Marfa holds.

use std::collections::{BTreeMap, HashMap};
use std::fmt;

use marfa_rules::rows::MAX_ROW_BYTES;
use marfa_rules::{integers, number, validation};
use serde_json::{Map, Value};

use crate::convert::{Convert, json_text, unusable};
use crate::error::Refusal;
use crate::sheet::{Cell, Position, Sheet, is_blank};
use crate::target::{ID, Options, Role, Slot, Target, propose, route, slots_of};

/// Why one cell, or one record, is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reason {
    /// The file's header of the cell, where a cell is at fault.
    pub header: Option<String>,
    /// The column or field the cell goes to.
    pub column: Option<String>,
    pub message: String,
}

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
    Refused(Vec<Reason>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Previewed {
    pub position: Position,
    pub key: Option<String>,
    pub outcome: Outcome,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Preview {
    pub records: Vec<Previewed>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub new: usize,
    pub changed: usize,
    pub unchanged: usize,
    pub refused: usize,
}

impl Preview {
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

/// A record read, converted and judged on its own.
#[derive(Debug, Clone)]
pub(crate) struct Prepared {
    pub position: Position,
    /// The id the file names for the row or item.
    pub id: Option<String>,
    pub key: Option<String>,
    pub values: Map<String, Value>,
    /// Tags the file sets; none where it says nothing.
    pub tags: Option<Vec<String>>,
    pub reasons: Vec<Reason>,
}

/// A row or item that Marfa holds.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Held {
    pub id: String,
    pub values: Map<String, Value>,
    pub tags: Vec<String>,
    pub version: Option<u64>,
    /// An item's identifier at its source.
    pub source_id: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) enum Class {
    New,
    Changed(Held, Vec<Change>),
    Unchanged,
    Refused(Vec<Reason>),
}

/// What Marfa holds that a key finds, by key.
pub(crate) type Existing = HashMap<String, Vec<Held>>;

#[derive(Debug)]
pub struct Import {
    pub(crate) target: Target,
    pub(crate) slots: Vec<Slot>,
    pub(crate) headers: Vec<String>,
    pub(crate) routes: Vec<Option<usize>>,
    pub(crate) key: Option<usize>,
    pub(crate) name: String,
    pub(crate) clear: bool,
    pub(crate) records: Vec<Prepared>,
    /// The columns of the table made for the file.
    pub(crate) new_columns: Option<Map<String, Value>>,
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

impl Import {
    /// Reads every record against the target. A choice that cannot work, or a file with no match for a column, is refused whole; a record that cannot be written is refused alone, with its reasons.
    pub fn new(sheet: Sheet, target: Target, options: Options) -> Result<Import, Refusal> {
        let convert = Convert::new(&options.formats)?;
        if matches!(target, Target::Items { .. }) && !source_name(&options.name) {
            return Err(Refusal::Choice(
                "An import of items needs a name of lowercase letters, digits, hyphens, underscores and points, at most 64 characters. Items are written under the source import:<name>.".into(),
            ));
        }
        let (slots, routes, new_columns) = match &target {
            Target::NewTable { .. } => {
                let (slots, routes) = propose(&sheet, &options, &convert)?;
                let columns = slots
                    .iter()
                    .filter(|slot| slot.role == Role::Value)
                    .map(|slot| (slot.name.clone(), slot.definition.clone()))
                    .collect();
                (slots, routes, Some(columns))
            }
            Target::Rows { table, .. } => {
                let slots = slots_of(&target);
                let routes = route(
                    &sheet.headers,
                    &slots,
                    &options,
                    &format!("the table \"{table}\""),
                )?;
                (slots, routes, None)
            }
            Target::Items { type_id, .. } => {
                let slots = slots_of(&target);
                let routes = route(
                    &sheet.headers,
                    &slots,
                    &options,
                    &format!("the type {type_id}"),
                )?;
                (slots, routes, None)
            }
        };
        let routed = |at: usize| routes.contains(&Some(at));
        let named = |name: &str| slots.iter().position(|slot| slot.name == name);
        let key = match options.key.as_deref() {
            Some(name) => {
                let at = named(name)
                    .filter(|at| slots[*at].role != Role::Tags)
                    .ok_or_else(|| {
                        Refusal::Choice(format!("\"{name}\" is not a column to match on."))
                    })?;
                if !routed(at) {
                    return Err(Refusal::Choice(format!(
                        "The file has no column for \"{name}\", so it cannot be matched on it."
                    )));
                }
                Some(at)
            }
            None => named(ID).filter(|at| routed(*at)),
        };
        if let (Target::NewTable { .. }, Some(at)) = (&target, key)
            && slots[at].role != Role::Id
        {
            return Err(Refusal::Choice(
                "A new table holds no rows yet, so there is nothing to match on. Leave the key out.".into(),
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
        };
        for record in &sheet.records {
            let prepared =
                import.prepare(record.position, &record.cells, record.overflow, &convert);
            import.records.push(prepared);
        }
        import.refuse_repeated_keys();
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

    pub(crate) fn columns(&self) -> Option<&Map<String, Value>> {
        match &self.target {
            Target::Rows { columns, .. } => Some(columns),
            Target::NewTable { .. } => self.new_columns.as_ref(),
            Target::Items { .. } => None,
        }
    }

    pub(crate) fn key_role(&self) -> Option<Role> {
        self.key.map(|at| self.slots[at].role)
    }

    fn prepare(
        &self,
        position: Position,
        cells: &[Cell],
        overflow: usize,
        convert: &Convert,
    ) -> Prepared {
        let mut prepared = Prepared {
            position,
            id: None,
            key: None,
            values: Map::new(),
            tags: None,
            reasons: Vec::new(),
        };
        let mut refuse = |header: &str, column: Option<&str>, message: String| {
            prepared.reasons.push(Reason {
                header: Some(header.to_string()),
                column: column.map(str::to_string),
                message,
            });
        };
        let mut id = None;
        let mut tags = None;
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
                        Role::Id => {}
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
                    Ok(Value::String(text)) if validation::is_id(text.trim()) => {
                        id = Some(text.trim().to_string());
                    }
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
                Role::Value => match convert.value(cell, &slot.definition) {
                    Ok(value) => {
                        values.insert(slot.name.clone(), value);
                    }
                    Err(why) => refuse(header, Some(&slot.name), why),
                },
            }
        }
        if overflow > 0 {
            prepared.reasons.push(Reason {
                header: None,
                column: None,
                message: format!(
                    "The record has {overflow} value{} past the last header, which an import would lose. Give each column a header.",
                    if overflow == 1 { "" } else { "s" }
                ),
            });
        }
        if prepared.reasons.is_empty() {
            self.judge_whole(&values, false, &mut prepared.reasons);
            if matches!(self.target, Target::Rows { .. } | Target::NewTable { .. })
                && number::to_vec(&values).is_ok_and(|bytes| bytes.len() > MAX_ROW_BYTES)
            {
                prepared.reasons.push(Reason {
                    header: None,
                    column: None,
                    message: format!("The row's values come to more than {MAX_ROW_BYTES} bytes, which a row holds at most."),
                });
            }
        }
        prepared.key = self.key.and_then(|at| match self.slots[at].role {
            Role::Id => id.clone(),
            _ => values
                .get(&self.slots[at].name)
                .filter(|v| !v.is_null())
                .map(key_text),
        });
        if let (Some(at), None) = (self.key, &prepared.key)
            && prepared.reasons.is_empty()
        {
            prepared.reasons.push(Reason {
                header: self.header_of(at),
                column: Some(self.slots[at].name.clone()),
                message: "is blank, and it is the column a record is matched on.".into(),
            });
        }
        prepared.id = id;
        prepared.tags = tags;
        prepared.values = values;
        prepared
    }

    fn header_of(&self, slot: usize) -> Option<String> {
        self.routes
            .iter()
            .position(|route| *route == Some(slot))
            .map(|index| self.headers[index].clone())
    }

    /// Judges values with Marfa's rules, adding a reason for each cell they refuse.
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
                    message: error.message,
                });
            }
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
                reasons.push(Reason {
                    header,
                    column: Some(column),
                    message: format!("{}.", field.message.trim_end_matches('.')),
                });
            }
        }
    }

    fn refuse_repeated_keys(&mut self) {
        let mut seen: HashMap<String, Vec<usize>> = HashMap::new();
        for (index, record) in self.records.iter().enumerate() {
            if let Some(key) = &record.key {
                seen.entry(key.clone()).or_default().push(index);
            }
        }
        for (key, at) in seen.into_iter().filter(|(_, at)| at.len() > 1) {
            let places: Vec<String> = at
                .iter()
                .map(|at| self.records[*at].position.to_string())
                .collect();
            for index in at {
                self.records[index].reasons.push(Reason {
                    header: None,
                    column: None,
                    message: format!(
                        "The key \"{key}\" appears in {}. Each record needs its own key.",
                        places.join(", ")
                    ),
                });
            }
        }
    }

    /// What each record would do, given what Marfa holds.
    pub(crate) fn classify(&self, existing: &Existing) -> Vec<Class> {
        self.records
            .iter()
            .map(|record| self.classify_one(record, existing))
            .collect()
    }

    fn classify_one(&self, record: &Prepared, existing: &Existing) -> Class {
        if !record.reasons.is_empty() {
            return Class::Refused(record.reasons.clone());
        }
        let found = record
            .key
            .as_ref()
            .and_then(|key| existing.get(key))
            .map_or(&[][..], Vec::as_slice);
        match found {
            [] => {
                let mut reasons = Vec::new();
                self.judge_whole(&record.values, true, &mut reasons);
                if reasons.is_empty() {
                    Class::New
                } else {
                    Class::Refused(reasons)
                }
            }
            [held] => {
                let changes = self.changes(record, held);
                if changes.is_empty() {
                    Class::Unchanged
                } else {
                    Class::Changed(held.clone(), changes)
                }
            }
            several => Class::Refused(vec![Reason {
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
                ),
            }]),
        }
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

    pub(crate) fn preview(&self, classes: &[Class]) -> Preview {
        Preview {
            records: self
                .records
                .iter()
                .zip(classes)
                .map(|(record, class)| Previewed {
                    position: record.position,
                    key: record.key.clone(),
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
