use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use marfa_rules::catalog::api_name;
use marfa_rules::schema::{MAX_COLUMNS_PER_TABLE, judge_item_columns};
use serde_json::{Map, Value, json};

use crate::convert::{Convert, Formats};
use crate::error::Refusal;
use crate::link::Link;
use crate::sheet::{Cell, Sheet, is_blank, listed, shown};

#[derive(Debug, Clone)]
pub enum Target {
    Rows {
        item: String,
        table: String,
        columns: Map<String, Value>,
    },
    Items {
        type_id: String,
        fields: Map<String, Value>,
    },
    NewTable {
        title: String,
    },
}

#[derive(Debug, Clone, Default)]
pub struct Options {
    pub name: String,
    pub map: BTreeMap<String, String>,
    pub skip: Vec<String>,
    pub key: Option<String>,
    pub match_id: Option<String>,
    pub kinds: BTreeMap<String, String>,
    pub clear: bool,
    pub formats: Formats,
    pub links: Vec<Link>,
    // Set from another thread to end the import with `Refusal::Stopped`.
    pub stop: Arc<AtomicBool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    Id,
    Value,
    Tags,
    OccurredAt,
}

#[derive(Debug, Clone)]
pub(crate) struct Slot {
    pub(crate) name: String,
    pub(crate) label: String,
    pub(crate) definition: Value,
    pub(crate) role: Role,
}

impl Slot {
    // Whether a text sent here is read as JSON.
    pub(crate) fn takes_json(&self) -> bool {
        matches!(
            self.definition.get("type").and_then(Value::as_str),
            Some("array" | "object")
        )
    }
}

pub(crate) const ID: &str = "id";
pub(crate) const TAGS: &str = "tags";
pub(crate) const OCCURRED_AT: &str = "occurred_at";

pub(crate) const NEW_COLUMN_KINDS: [&str; 8] = [
    "string", "number", "integer", "boolean", "url", "email", "date", "datetime",
];

fn fillable(definition: &Value) -> bool {
    definition.get("type").and_then(Value::as_str) != Some("thumbnail")
}

fn slot(name: &str, definition: &Value) -> Slot {
    let label = definition
        .get("label")
        .and_then(Value::as_str)
        .map_or_else(|| default_label(name), str::to_string);
    Slot {
        name: name.to_string(),
        label,
        definition: definition.clone(),
        role: Role::Value,
    }
}

fn id_slot() -> Slot {
    Slot {
        name: ID.into(),
        label: "ID".into(),
        definition: json!({ "type": "string" }),
        role: Role::Id,
    }
}

pub(crate) fn default_label(name: &str) -> String {
    name.split('_')
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            chars
                .next()
                .map(|first| first.to_uppercase().chain(chars).collect::<String>())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn fold(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars().flat_map(char::to_lowercase) {
        if ch.is_alphanumeric() {
            out.push(ch);
        } else if !out.ends_with('_') && !out.is_empty() {
            out.push('_');
        }
    }
    out.trim_end_matches('_').to_string()
}

pub(crate) fn fit_name(header: &str) -> String {
    let ascii: String = fold(header)
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || ch == '_' {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let mut name = ascii.trim_matches('_').to_string();
    while name.contains("__") {
        name = name.replace("__", "_");
    }
    if !name
        .chars()
        .next()
        .is_some_and(|first| first.is_ascii_lowercase())
    {
        name = if name.is_empty() {
            "column".into()
        } else {
            format!("c_{name}")
        };
    }
    name.truncate(64);
    name.trim_end_matches('_').to_string()
}

pub(crate) fn slots_of(target: &Target) -> Vec<Slot> {
    let mut slots = vec![id_slot()];
    match target {
        Target::Rows { columns, .. } => slots.extend(
            columns
                .iter()
                .filter(|(_, definition)| fillable(definition))
                .map(|(name, definition)| slot(name, definition)),
        ),
        Target::Items { fields, .. } => {
            slots.extend(
                fields
                    .iter()
                    .filter(|(_, definition)| fillable(definition))
                    .map(|(name, definition)| slot(name, definition)),
            );
            slots.push(Slot {
                name: TAGS.into(),
                label: "Tags".into(),
                definition: json!({ "type": "array" }),
                role: Role::Tags,
            });
            slots.push(Slot {
                name: OCCURRED_AT.into(),
                label: "Occurred At".into(),
                definition: json!({ "type": "datetime" }),
                role: Role::OccurredAt,
            });
        }
        Target::NewTable { .. } => {}
    }
    // A column named `id` is the row's value, and the row's own id is not offered.
    if slots.iter().skip(1).any(|other| other.name == ID) {
        slots.remove(0);
    }
    slots
}

pub(crate) fn id_columns(sheet: &Sheet) -> Vec<bool> {
    (0..sheet.headers.len())
        .map(|index| {
            let mut found = false;
            for record in &sheet.records {
                match &record.cells[index] {
                    cell if is_blank(cell) => {}
                    Cell::Text(text) if marfa_rules::validation::is_id(text.trim()) => {
                        found = true;
                    }
                    _ => return false,
                }
            }
            found
        })
        .collect()
}

pub(crate) fn find_header(headers: &[String], name: &str) -> Result<usize, Refusal> {
    let folded = fold(name.trim());
    let tiers: [&dyn Fn(&String) -> bool; 4] = [
        &|header| header == name,
        &|header| shown(header) == name,
        &|header| header.trim() == name.trim(),
        &|header| !folded.is_empty() && fold(header.trim()) == folded,
    ];
    for tier in tiers {
        let hits: Vec<usize> = (0..headers.len())
            .filter(|at| tier(&headers[*at]))
            .collect();
        match hits.as_slice() {
            [] => continue,
            [only] => return Ok(*only),
            _ => {
                return Err(Refusal::Choice(format!(
                    "\"{}\" names more than one column of the file. Its columns are: {}.",
                    shown(name),
                    listed(headers)
                )));
            }
        }
    }
    Err(Refusal::Choice(format!(
        "The file has no column \"{}\" to match on. Its columns are: {}.",
        shown(name),
        listed(headers)
    )))
}

fn chosen_headers<'a>(
    headers: &[String],
    options: &'a Options,
) -> Result<HashSet<&'a str>, Refusal> {
    let held: HashSet<&str> = headers.iter().map(String::as_str).collect();
    for header in options.skip.iter().chain(options.map.keys()) {
        if !held.contains(header.as_str()) {
            return Err(Refusal::Choice(format!(
                "The file has no column \"{}\". Its columns are: {}.",
                shown(header),
                listed(headers)
            )));
        }
    }
    Ok(options.skip.iter().map(String::as_str).collect())
}

// The whole header that a preview shows the start of, so that a caller can name a column by what it was shown.
pub(crate) fn whole_header(headers: &[String], given: String) -> String {
    if headers.contains(&given) {
        return given;
    }
    let mut cut = headers.iter().filter(|header| shown(header) == given);
    match (cut.next(), cut.next()) {
        (Some(only), None) => only.clone(),
        _ => given,
    }
}

pub(crate) fn route(
    headers: &[String],
    slots: &[Slot],
    options: &Options,
    what: &str,
    ids: &[bool],
    (key, match_id): (Option<usize>, Option<usize>),
    links: &[usize],
) -> Result<Vec<Option<usize>>, Refusal> {
    let skip = chosen_headers(headers, options)?;
    let mut routes = Vec::with_capacity(headers.len());
    let mut unmatched = Vec::new();
    for (index, header) in headers.iter().enumerate() {
        if skip.contains(header.as_str()) {
            routes.push(None);
            continue;
        }
        let mapped = options.map.contains_key(header);
        if (key == Some(index) || links.contains(&index)) && !mapped {
            routes.push(None);
            continue;
        }
        let only_ids = match_id == Some(index) && !mapped;
        let wanted = header.trim();
        if let Some(chosen) = options.map.get(header) {
            let Some(at) = slots.iter().position(|slot| slot.name == *chosen) else {
                return Err(Refusal::Choice(format!(
                    "The mapping sends \"{}\" to \"{chosen}\", but {what} has no such column. Its columns are: {}.",
                    shown(header),
                    listed(slots.iter().map(|slot| &slot.name))
                )));
            };
            routes.push(Some(at));
            continue;
        }
        let folded = fold(wanted);
        let matches = |tier: usize, slot: &Slot| {
            if (slot.role == Role::Id && !ids[index]) || (only_ids && slot.role != Role::Id) {
                return false;
            }
            match tier {
                0 => slot.name == wanted,
                1 => slot.label == wanted,
                _ => {
                    !folded.is_empty()
                        && (fold(&slot.name) == folded || fold(&slot.label) == folded)
                }
            }
        };
        let mut found = None;
        for tier in 0..3 {
            let hits: Vec<usize> = (0..slots.len())
                .filter(|at| matches(tier, &slots[*at]))
                .collect();
            match hits.as_slice() {
                [] => continue,
                [only] => found = Some(*only),
                _ => {
                    return Err(Refusal::Choice(format!(
                        "The column \"{}\" matches {}. Say which one with a mapping.",
                        shown(header),
                        listed(hits.iter().map(|at| &slots[*at].name))
                    )));
                }
            }
            break;
        }
        match found {
            Some(at) => routes.push(Some(at)),
            None if only_ids => routes.push(None),
            None => {
                unmatched.push(header);
                routes.push(None);
            }
        }
    }
    if !unmatched.is_empty() {
        return Err(Refusal::Choice(format!(
            "The file's columns {} match no column of {what}. Send each to a column with a mapping, or skip it. A column named ID goes to the id only when every value in it is a Marfa id. The columns are: {}.",
            listed(unmatched),
            listed(slots.iter().map(|slot| &slot.name))
        )));
    }
    let mut first = HashMap::new();
    for (index, at) in routes.iter().enumerate() {
        let Some(at) = at else { continue };
        if let Some(earlier) = first.insert(*at, index) {
            return Err(Refusal::Choice(format!(
                "The file's columns \"{}\" and \"{}\" both go to \"{}\". Skip one, or send it somewhere else.",
                shown(&headers[earlier]),
                shown(&headers[index]),
                slots[*at].name
            )));
        }
    }
    Ok(routes)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnHint {
    pub(crate) header: String,
    pub(crate) column: String,
    pub(crate) layouts: Vec<String>,
}

pub(crate) struct Proposal {
    pub(crate) slots: Vec<Slot>,
    pub(crate) routes: Vec<Option<usize>>,
    pub(crate) hints: Vec<ColumnHint>,
}

pub(crate) fn propose(
    sheet: &Sheet,
    options: &Options,
    convert: &Convert,
) -> Result<Proposal, Refusal> {
    let headers = &sheet.headers;
    let ids = id_columns(sheet);
    let skip = chosen_headers(headers, options)?;
    let mut taken: HashSet<String> = options.map.values().cloned().collect();
    taken.insert(ID.into());
    // The last count tried for each base name, so headers that clean to one name are numbered without starting again from 1.
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut slots = vec![id_slot()];
    let mut routes = Vec::with_capacity(headers.len());
    let mut names: Vec<(usize, String)> = Vec::new();
    let mut id_header = None;
    for (index, header) in headers.iter().enumerate() {
        if skip.contains(header.as_str()) {
            routes.push(None);
            continue;
        }
        let name = match options.map.get(header) {
            Some(name) => name.clone(),
            None if header.trim().eq_ignore_ascii_case(ID) && !ids[index] => {
                return Err(Refusal::Choice(format!(
                    "The column \"{}\" holds values that are not Marfa ids, and a table has no column named id. Send it to a column of its own with a mapping, or skip it.",
                    shown(header)
                )));
            }
            None if header.trim().eq_ignore_ascii_case(ID) => {
                if id_header.is_some() {
                    return Err(Refusal::Choice(format!(
                        "Two columns of the file go to the id, and \"{}\" is the second. Skip one.",
                        shown(header)
                    )));
                }
                id_header = Some(index);
                routes.push(Some(0));
                continue;
            }
            None => {
                let base = fit_name(header);
                let mut name = base.clone();
                let count = counts.entry(base.clone()).or_insert(1);
                while taken.contains(&name) {
                    *count += 1;
                    let tail = format!("_{count}");
                    let mut head = base.clone();
                    head.truncate(64 - tail.len());
                    name = format!("{}{tail}", head.trim_end_matches('_'));
                }
                taken.insert(name.clone());
                name
            }
        };
        if name == ID {
            if id_header.is_some() {
                return Err(Refusal::Choice(format!(
                    "Two columns of the file go to the id, and \"{}\" is the second. Skip one.",
                    shown(header)
                )));
            }
            id_header = Some(index);
            routes.push(Some(0));
            continue;
        }
        names.push((index, name));
        routes.push(Some(0));
    }
    if names.len() > MAX_COLUMNS_PER_TABLE {
        return Err(Refusal::Choice(format!(
            "The file has {} columns, and a table holds at most {MAX_COLUMNS_PER_TABLE}. Skip some, or split the file.",
            names.len()
        )));
    }
    let kinds: BTreeMap<String, String> = options
        .kinds
        .iter()
        .map(|(given, kind)| {
            let by_header = find_header(headers, given)
                .ok()
                .and_then(|at| names.iter().find(|(index, _)| *index == at));
            (
                by_header.map_or_else(|| given.clone(), |(_, name)| name.clone()),
                kind.clone(),
            )
        })
        .collect();
    let mut columns = Map::new();
    let mut hints = Vec::new();
    for (index, name) in &names {
        if !api_name(name) {
            return Err(Refusal::Choice(format!(
                "\"{name}\" is not a column name. A name is a lowercase letter, then up to 63 lowercase letters, digits and underscores."
            )));
        }
        if columns.contains_key(name) {
            return Err(Refusal::Choice(format!(
                "Two columns of the file would be named \"{name}\". Name them apart with a mapping."
            )));
        }
        let cells: Vec<_> = sheet
            .records
            .iter()
            .map(|record| &record.cells[*index])
            .filter(|cell| !is_blank(cell))
            .collect();
        let kind = match kinds.get(name) {
            Some(kind) if NEW_COLUMN_KINDS.contains(&kind.as_str()) => kind.clone(),
            Some(kind) => {
                return Err(Refusal::Choice(format!(
                    "\"{kind}\" is not a kind for a new column. Use one of: {}.",
                    NEW_COLUMN_KINDS.join(", ")
                )));
            }
            None => match ["integer", "number", "boolean", "date", "datetime"]
                .into_iter()
                .find(|kind| !cells.is_empty() && convert.fits(kind, &cells, &headers[*index]))
            {
                Some(kind) => kind.to_string(),
                None => {
                    let layouts = convert.date_layouts(&cells);
                    if !layouts.is_empty() {
                        hints.push(ColumnHint {
                            header: shown(&headers[*index]),
                            column: name.clone(),
                            layouts: layouts.into_iter().map(str::to_string).collect(),
                        });
                    }
                    "string".to_string()
                }
            },
        };
        let label: String = headers[*index].trim().chars().take(100).collect();
        columns.insert(name.clone(), json!({ "type": kind, "label": label }));
    }
    for name in kinds.keys() {
        if !columns.contains_key(name) {
            return Err(Refusal::Choice(format!(
                "A kind is given for \"{name}\", which is not a column of the new table. The columns are: {}.",
                listed(columns.keys())
            )));
        }
    }
    if columns.is_empty() {
        return Err(Refusal::Choice(
            "No column is left to import. Skip fewer columns.".into(),
        ));
    }
    if let Err(issues) = judge_item_columns(Some(&Value::Object(columns.clone())), None, &|_| false)
    {
        let first = issues
            .first()
            .map(|issue| format!("{}: {}", issue.field, issue.hint));
        return Err(Refusal::Choice(
            first.unwrap_or_else(|| "The columns are not valid.".into()),
        ));
    }
    for (index, name) in &names {
        slots.push(slot(name, &columns[name]));
        routes[*index] = Some(slots.len() - 1);
    }
    Ok(Proposal {
        slots,
        routes,
        hints,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers_become_column_names() {
        assert_eq!(fit_name("Wine Name"), "wine_name");
        assert_eq!(fit_name("  Price (£) "), "price");
        assert_eq!(fit_name("2026 total"), "c_2026_total");
        assert_eq!(fit_name("???"), "column");
        assert!(api_name(&fit_name(&"x".repeat(200))));
    }

    #[test]
    fn labels_read_like_names() {
        assert_eq!(default_label("due_at"), "Due At");
    }
}
