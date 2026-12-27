use std::borrow::Cow;
use std::cell::OnceCell;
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
    // What the previews that are open hold already of `MAX_KEPT_BYTES`.
    pub held_by_others: u64,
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

#[derive(Clone, Copy)]
enum Hit {
    One(usize),
    Several,
}

type Hits<'a> = HashMap<Cow<'a, str>, Hit>;

// A caller can name a header as it is, as a preview shows it, without the spaces around it, or in other letters and marks. It can name as many as a file has, so each way is looked up in a table.
pub(crate) struct Headers<'a> {
    pub(crate) all: &'a [String],
    tiers: [OnceCell<Hits<'a>>; 4],
}

impl<'a> Headers<'a> {
    pub(crate) fn of(all: &'a [String]) -> Headers<'a> {
        Headers {
            all,
            tiers: Default::default(),
        }
    }

    fn tier(&self, tier: usize) -> &Hits<'a> {
        self.tiers[tier].get_or_init(|| {
            let mut hits = Hits::new();
            for (at, header) in self.all.iter().enumerate() {
                let name = match tier {
                    0 => Cow::Borrowed(header.as_str()),
                    1 => Cow::Owned(shown(header)),
                    2 => Cow::Borrowed(header.trim()),
                    _ => Cow::Owned(fold(header.trim())),
                };
                hits.entry(name)
                    .and_modify(|hit| *hit = Hit::Several)
                    .or_insert(Hit::One(at));
            }
            hits
        })
    }

    pub(crate) fn find(&self, name: &str) -> Result<usize, Refusal> {
        for tier in 0..self.tiers.len() {
            let wanted = match tier {
                0 | 1 => Cow::Borrowed(name),
                2 => Cow::Borrowed(name.trim()),
                _ => Cow::Owned(fold(name.trim())),
            };
            if tier == 3 && wanted.is_empty() {
                break;
            }
            match self.tier(tier).get(&wanted) {
                None => {}
                Some(Hit::One(at)) => return Ok(*at),
                Some(Hit::Several) => {
                    return Err(Refusal::Choice(format!(
                        "\"{}\" names more than one column of the file. Its columns are: {}.",
                        shown(name),
                        listed(self.all)
                    )));
                }
            }
        }
        Err(Refusal::Choice(format!(
            "The file has no column \"{}\" to match on. Its columns are: {}.",
            shown(name),
            listed(self.all)
        )))
    }

    // A mapping and a skip name a header as it is or as a preview shows it.
    fn whole(&self, name: &str) -> Result<usize, Refusal> {
        for tier in 0..2 {
            if let Some(Hit::One(at)) = self.tier(tier).get(name) {
                return Ok(*at);
            }
        }
        Err(Refusal::Choice(format!(
            "The file has no column \"{}\". Its columns are: {}.",
            shown(name),
            listed(self.all)
        )))
    }
}

// The columns that an import's `skip` and `map` name.
pub(crate) struct Chosen<'a> {
    pub(crate) skip: HashSet<usize>,
    map: HashMap<usize, &'a str>,
    unknown: Option<Refusal>,
}

impl<'a> Chosen<'a> {
    pub(crate) fn of(headers: &Headers<'_>, options: &'a Options) -> Chosen<'a> {
        let mut chosen = Chosen {
            skip: HashSet::new(),
            map: HashMap::new(),
            unknown: None,
        };
        for name in &options.skip {
            match headers.whole(name) {
                Ok(at) => {
                    chosen.skip.insert(at);
                }
                Err(refusal) => {
                    chosen.unknown = Some(refusal);
                    return chosen;
                }
            }
        }
        for (name, to) in &options.map {
            match headers.whole(name) {
                Ok(at) => {
                    chosen.map.insert(at, to);
                }
                Err(refusal) => {
                    chosen.unknown = Some(refusal);
                    return chosen;
                }
            }
        }
        chosen
    }

    fn known(&self) -> Result<(), Refusal> {
        self.unknown.clone().map_or(Ok(()), Err)
    }
}

// The slots by each way a header can name one: its name, its label, and either in other letters and marks.
struct SlotNames([HashMap<String, Vec<usize>>; 3]);

impl SlotNames {
    fn of(slots: &[Slot]) -> SlotNames {
        let mut names = SlotNames(Default::default());
        for (at, slot) in slots.iter().enumerate() {
            for (tier, name) in [
                (0, slot.name.clone()),
                (1, slot.label.clone()),
                (2, fold(&slot.name)),
                (2, fold(&slot.label)),
            ] {
                let held = names.0[tier].entry(name).or_default();
                if held.last() != Some(&at) {
                    held.push(at);
                }
            }
        }
        names
    }

    // The slots that the first way to name one finds, among those that may be named.
    fn hits(&self, header: &str, open: impl Fn(usize) -> bool) -> Vec<usize> {
        let folded = fold(header);
        for (tier, name) in [header, header, folded.as_str()].into_iter().enumerate() {
            if tier == 2 && name.is_empty() {
                break;
            }
            let hits: Vec<usize> = self.0[tier]
                .get(name)
                .into_iter()
                .flatten()
                .copied()
                .filter(|at| open(*at))
                .collect();
            if !hits.is_empty() {
                return hits;
            }
        }
        Vec::new()
    }
}

pub(crate) fn route(
    headers: &[String],
    slots: &[Slot],
    chosen: &Chosen<'_>,
    what: &str,
    ids: &[bool],
    (key, match_id): (Option<usize>, Option<usize>),
    links: &[usize],
) -> Result<Vec<Option<usize>>, Refusal> {
    chosen.known()?;
    let names = SlotNames::of(slots);
    let links: HashSet<usize> = links.iter().copied().collect();
    let mut routes = Vec::with_capacity(headers.len());
    let mut unmatched = Vec::new();
    for (index, header) in headers.iter().enumerate() {
        if chosen.skip.contains(&index) {
            routes.push(None);
            continue;
        }
        if let Some(to) = chosen.map.get(&index) {
            let Some(at) = names.0[0].get(*to).and_then(|at| at.first()) else {
                return Err(Refusal::Choice(format!(
                    "The mapping sends \"{}\" to \"{}\", but {what} has no such column. Its columns are: {}.",
                    shown(header),
                    shown(to),
                    listed(slots.iter().map(|slot| &slot.name))
                )));
            };
            routes.push(Some(*at));
            continue;
        }
        if key == Some(index) || links.contains(&index) {
            routes.push(None);
            continue;
        }
        let only_ids = match_id == Some(index);
        let hits = names.hits(header.trim(), |at| {
            if slots[at].role == Role::Id {
                ids[index]
            } else {
                !only_ids
            }
        });
        match hits.as_slice() {
            [only] => routes.push(Some(*only)),
            [] => {
                if !only_ids {
                    unmatched.push(header);
                }
                routes.push(None);
            }
            _ => {
                return Err(Refusal::Choice(format!(
                    "The column \"{}\" matches {}. Say which one with a mapping.",
                    shown(header),
                    listed(hits.iter().map(|at| &slots[*at].name))
                )));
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
    (named, chosen): (&Headers<'_>, &Chosen<'_>),
    convert: &Convert,
) -> Result<Proposal, Refusal> {
    let headers = &sheet.headers;
    let ids = id_columns(sheet);
    chosen.known()?;
    let mut taken: HashSet<String> = options.map.values().cloned().collect();
    taken.insert(ID.into());
    // The last count tried for each base name, so headers that clean to one name are numbered without starting again from 1.
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut slots = vec![id_slot()];
    let mut routes = Vec::with_capacity(headers.len());
    let mut names: Vec<(usize, String)> = Vec::new();
    let mut id_header = None;
    for (index, header) in headers.iter().enumerate() {
        if chosen.skip.contains(&index) {
            routes.push(None);
            continue;
        }
        let name = match chosen.map.get(&index) {
            Some(name) => (*name).to_string(),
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
            let by_header = named
                .find(given)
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
                .find(|kind| !cells.is_empty() && convert.fits(kind, &cells, *index))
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
