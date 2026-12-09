//! Links from each record's item to the item a column of the file names.

use std::collections::{BTreeSet, HashMap};

use marfa_rules::filter::{
    FilterCondition, FilterExpression, FilterField, FilterJoin, FilterNode, FilterOperator,
    FilterValue,
};
use marfa_rules::number;
use serde_json::Value;

/// The property of an edge that names the import source that wrote it. A later import changes or removes only the edges that name its own.
pub(crate) const LINK_MARK: &str = "import_source";

const MAX_FILTER_CONDITIONS: usize = 10;
const MAX_FILTER_CHARS: usize = 1500;
const MAX_TITLE_NAMES: usize = 200;
pub(crate) const MAX_TITLE_CHARS: usize = 1000;
const MAX_LOOKUP_KEYS: usize = 500;

/// How a cell names the item to link to.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum LinkBy {
    /// By the item's title, as `POST /items/titles` matches one.
    Title,
    /// By a property of the target type. `definition` is the field's, or its elements' for a list.
    Field { name: String, definition: Value },
    /// By the `source_id` the item has under this source.
    Source { source: String },
}

/// A column of the file that links each record's item to the item its cell names.
#[derive(Debug, Clone)]
pub struct Link {
    /// The file's header of the column.
    pub(crate) header: String,
    /// The edge type written, from the record's item to the item named.
    pub(crate) edge_type: String,
    /// The type the item named is of, or beneath.
    pub(crate) type_id: String,
    pub(crate) by: LinkBy,
    /// `type_id` and every type beneath it.
    pub(crate) within: BTreeSet<String>,
    /// The types the edge type takes at its to end, out of `within`.
    pub(crate) admitted: BTreeSet<String>,
    /// Whether an item holds at most one edge of the type, so a new link takes the old one's place.
    pub(crate) one_from: bool,
    /// Whether an item takes at most one edge of the type from others.
    pub(crate) one_to: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Named {
    Absent,
    Clear,
    Name { text: String, value: Value },
}

/// What an import would do to one record's links of one column.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum LinkAction {
    /// A new edge to the item named.
    Add { to: String },
    /// The import's own edge is moved from `from` to `to`.
    Move {
        edge: String,
        version: u64,
        from: String,
        to: String,
    },
    /// The import's own edge to `from` is removed.
    Remove {
        edge: String,
        version: u64,
        from: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LinkChange {
    pub(crate) header: String,
    pub(crate) edge_type: String,
    /// The name the link goes to; none for a removal.
    pub(crate) named: Option<String>,
    pub(crate) action: LinkAction,
}

#[derive(Debug, Clone, Default, Copy, PartialEq, Eq)]
pub(crate) struct LinkCounts {
    pub(crate) added: usize,
    pub(crate) moved: usize,
    pub(crate) removed: usize,
}

impl LinkCounts {
    pub(crate) fn count(&mut self, action: &LinkAction) {
        match action {
            LinkAction::Add { .. } => self.added += 1,
            LinkAction::Move { .. } => self.moved += 1,
            LinkAction::Remove { .. } => self.removed += 1,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct HeldEdge {
    pub(crate) id: String,
    pub(crate) edge_type: String,
    pub(crate) to: String,
    pub(crate) version: u64,
    pub(crate) mark: Option<String>,
}

pub(crate) fn held_edge(edge: &Value) -> Option<HeldEdge> {
    Some(HeldEdge {
        id: edge.get("id")?.as_str()?.into(),
        edge_type: edge.get("edge_type")?.as_str()?.into(),
        to: edge.get("to_id")?.as_str()?.into(),
        version: edge.get("version")?.as_u64()?,
        mark: edge
            .get("properties")
            .and_then(|properties| properties.get(LINK_MARK))
            .and_then(Value::as_str)
            .map(str::to_string),
    })
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Candidate {
    pub(crate) id: String,
    pub(crate) type_id: String,
    pub(crate) state: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Found {
    pub(crate) items: Vec<Candidate>,
    pub(crate) more: bool,
}

impl Found {
    pub(crate) fn add(&mut self, candidate: Candidate) {
        if !self.items.iter().any(|held| held.id == candidate.id) {
            self.items.push(candidate);
        }
    }
}

pub(crate) type Resolved = Vec<HashMap<String, Found>>;

#[derive(Debug, Clone)]
pub(crate) enum Ask {
    Titles(Vec<String>),
    Filter {
        filter: String,
        names: Vec<(String, Value)>,
    },
    Keys(Vec<String>),
}

fn literal(value: &Value) -> Option<FilterValue> {
    match value {
        Value::String(text) => Some(FilterValue::Text(text.clone())),
        Value::Bool(flag) => Some(FilterValue::Bool(*flag)),
        Value::Number(_) => value.as_f64().map(FilterValue::Number),
        _ => None,
    }
}

pub(crate) fn filter_of(field: &str, values: &[&Value]) -> Option<String> {
    let conditions = values
        .iter()
        .map(|value| {
            Some(FilterNode::Condition(FilterCondition {
                field: FilterField::Property {
                    name: field.to_string(),
                },
                operator: FilterOperator::Eq,
                value: Some(literal(value)?),
            }))
        })
        .collect::<Option<Vec<_>>>()?;
    FilterExpression {
        join: FilterJoin::Any,
        conditions,
    }
    .encode()
    .ok()
}

pub(crate) fn asks(link: &Link, names: Vec<(String, Value)>) -> Vec<Ask> {
    match &link.by {
        LinkBy::Title => names
            .chunks(MAX_TITLE_NAMES)
            .map(|chunk| Ask::Titles(chunk.iter().map(|(text, _)| text.clone()).collect()))
            .collect(),
        LinkBy::Source { .. } => names
            .chunks(MAX_LOOKUP_KEYS)
            .map(|chunk| Ask::Keys(chunk.iter().map(|(text, _)| text.clone()).collect()))
            .collect(),
        LinkBy::Field { name: field, .. } => {
            let mut asks = Vec::new();
            let mut held: Vec<(String, Value)> = Vec::new();
            let mut filter = String::new();
            for (text, value) in names {
                let mut values: Vec<&Value> = held.iter().map(|(_, value)| value).collect();
                values.push(&value);
                let wider = filter_of(field, &values)
                    .filter(|wider| wider.chars().count() <= MAX_FILTER_CHARS);
                if let Some(wider) = wider.filter(|_| held.len() < MAX_FILTER_CONDITIONS) {
                    filter = wider;
                    held.push((text, value));
                    continue;
                }
                if !held.is_empty() {
                    asks.push(Ask::Filter {
                        filter: std::mem::take(&mut filter),
                        names: std::mem::take(&mut held),
                    });
                }
                // A value alone that no filter can write finds nothing.
                if let Some(alone) = filter_of(field, &[&value]) {
                    filter = alone;
                    held.push((text, value));
                }
            }
            if !held.is_empty() {
                asks.push(Ask::Filter {
                    filter,
                    names: held,
                });
            }
            asks
        }
    }
}

pub(crate) fn holds(property: &Value, wanted: &Value, datetime: bool) -> bool {
    match property {
        Value::Array(members) => members
            .iter()
            .any(|member| !member.is_array() && holds(member, wanted, datetime)),
        _ => {
            if datetime && let (Some(a), Some(b)) = (property.as_str(), wanted.as_str()) {
                return crate::import::same_time(a, b);
            }
            number::same_value(property, wanted)
        }
    }
}

fn listed(items: &[&Candidate]) -> String {
    items
        .iter()
        .take(5)
        .map(|item| item.id.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

impl Link {
    fn describes(&self, text: &str) -> String {
        match &self.by {
            LinkBy::Title => format!("{} titled \"{text}\"", self.type_id),
            LinkBy::Field { name, .. } => format!("{} whose {name} is \"{text}\"", self.type_id),
            LinkBy::Source { source } => format!("item of {source} with the key \"{text}\""),
        }
    }

    pub(crate) fn choose(&self, text: &str, found: Option<&Found>) -> Result<String, String> {
        let none = Found::default();
        let found = found.unwrap_or(&none);
        let of_type: Vec<&Candidate> = found
            .items
            .iter()
            .filter(|item| self.within.contains(&item.type_id))
            .collect();
        let live: Vec<&Candidate> = of_type
            .iter()
            .copied()
            .filter(|item| matches!(item.state.as_str(), "active" | "archived"))
            .collect();
        match live.as_slice() {
            _ if found.more => Err(format!(
                "names more items than a title lookup lists, so the {} meant cannot be told. Match it on a field, as {}/FIELD.",
                self.type_id, self.type_id
            )),
            [] if of_type.is_empty() => Err(format!(
                "finds no {}. An import links only to an item that is already there.",
                self.describes(text)
            )),
            [] => Err(format!(
                "finds {}, which is in the bin. Restore it, then import again.",
                listed(&of_type)
            )),
            [one] if self.admitted.contains(&one.type_id) => Ok(one.id.clone()),
            [one] => Err(format!(
                "finds {}, a {}, which an edge of type {} does not link to.",
                one.id, one.type_id, self.edge_type
            )),
            several => Err(format!(
                "finds {} items ({}): a {} matches more than one. An import never chooses between them.",
                several.len(),
                listed(several),
                self.describes(text)
            )),
        }
    }
}

pub(crate) fn plan(
    link: &Link,
    mark: &str,
    named: &Named,
    target: Option<&str>,
    held: &[HeldEdge],
) -> Result<Vec<LinkChange>, String> {
    let of_type: Vec<&HeldEdge> = held
        .iter()
        .filter(|edge| edge.edge_type == link.edge_type)
        .collect();
    let mine: Vec<&HeldEdge> = of_type
        .iter()
        .copied()
        .filter(|edge| edge.mark.as_deref() == Some(mark))
        .collect();
    let change = |named: Option<&str>, action| LinkChange {
        header: link.header.clone(),
        edge_type: link.edge_type.clone(),
        named: named.map(str::to_string),
        action,
    };
    let removal = |edge: &HeldEdge| {
        change(
            None,
            LinkAction::Remove {
                edge: edge.id.clone(),
                version: edge.version,
                from: edge.to.clone(),
            },
        )
    };
    match (named, target) {
        (Named::Clear, _) => Ok(mine.into_iter().map(removal).collect()),
        (Named::Name { text, .. }, Some(target)) => {
            let text = Some(text.as_str());
            let there = of_type.iter().any(|edge| edge.to == target);
            let mut stale: Vec<&HeldEdge> = mine
                .iter()
                .copied()
                .filter(|edge| edge.to != target)
                .collect();
            let mut changes = Vec::new();
            if !there {
                let to = target.to_string();
                match stale.first().copied() {
                    Some(first) if link.one_from => {
                        stale.remove(0);
                        changes.push(change(
                            text,
                            LinkAction::Move {
                                edge: first.id.clone(),
                                version: first.version,
                                from: first.to.clone(),
                                to,
                            },
                        ));
                    }
                    None if link.one_from && !of_type.is_empty() => {
                        return Err(format!(
                            "names another item than the one this item already links to ({}) with an edge of type {} that this import did not write, and an item holds one. Remove that edge, or clear the cell.",
                            of_type[0].to, link.edge_type
                        ));
                    }
                    _ => changes.push(change(text, LinkAction::Add { to })),
                }
            }
            changes.extend(stale.into_iter().map(removal));
            Ok(changes)
        }
        _ => Ok(Vec::new()),
    }
}
