use std::collections::{BTreeSet, HashMap, VecDeque};
use std::sync::Arc;

use marfa_rules::filter::{
    FilterCondition, FilterExpression, FilterField, FilterJoin, FilterNode, FilterOperator,
    FilterValue,
};
use marfa_rules::number;
use serde_json::Value;

use crate::run::MAX_ROW_BATCH_BYTES;
use crate::sheet::{shown, written};

// The property of an edge that names the import source that wrote it. A later import changes or removes only the edges that name its own.
pub(crate) const LINK_MARK: &str = "import_source";

const MAX_FILTER_CONDITIONS: usize = 10;
const MAX_FILTER_CHARS: usize = 1500;
const MAX_TITLE_NAMES: usize = 200;
const MAX_TITLE_CHARS: usize = 1000;
const MAX_LOOKUP_KEYS: usize = 500;
const MAX_ASK_BYTES: usize = MAX_ROW_BATCH_BYTES;

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum LinkBy {
    Title,
    Field { name: String, definition: Value },
    Source { source: String },
}

#[derive(Debug, Clone)]
pub struct Link {
    pub(crate) header: String,
    pub(crate) edge_type: String,
    pub(crate) type_id: String,
    pub(crate) by: LinkBy,
    pub(crate) within: BTreeSet<String>,
    pub(crate) admitted: BTreeSet<String>,
    pub(crate) one_from: bool,
    pub(crate) one_to: bool,
}

// What a link's cell names. The text is shared with the record's key and its other links that read the same.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Named {
    Absent,
    Clear,
    Name(Name),
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Name {
    pub(crate) text: Arc<str>,
    // What the text reads as, where that is not a text.
    pub(crate) value: Option<Box<Value>>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum LinkAction {
    Add {
        to: Arc<str>,
    },
    Move {
        edge: Arc<str>,
        version: u64,
        from: Arc<str>,
        to: Arc<str>,
    },
    Remove {
        edge: Arc<str>,
        version: u64,
        from: Arc<str>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LinkChange {
    // Its place among the import's links.
    pub(crate) link: usize,
    pub(crate) named: Option<Arc<str>>,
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
    pub(crate) id: Arc<str>,
    pub(crate) edge_type: Arc<str>,
    pub(crate) to: Arc<str>,
    pub(crate) version: u64,
    pub(crate) mark: Option<String>,
}

// An edge as Marfa answers it. One of a type no link writes is left out.
pub(crate) fn held_edge(edge: &Value, edge_types: &[Arc<str>]) -> Option<Option<HeldEdge>> {
    let edge_type = edge.get("edge_type")?.as_str()?;
    let Some(edge_type) = edge_types.iter().find(|held| ***held == *edge_type) else {
        return Some(None);
    };
    Some(Some(HeldEdge {
        id: edge.get("id")?.as_str()?.into(),
        edge_type: edge_type.clone(),
        to: edge.get("to_id")?.as_str()?.into(),
        version: edge.get("version")?.as_u64()?,
        mark: edge
            .get("properties")
            .and_then(|properties| properties.get(LINK_MARK))
            .and_then(Value::as_str)
            .map(str::to_string),
    }))
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Candidate {
    pub(crate) id: Arc<str>,
    pub(crate) type_id: String,
    pub(crate) state: String,
}

const CANDIDATES_NAMED: usize = 5;

// The items a name finds: how many, and the first few, which a refusal names.
#[derive(Debug, Clone, Default, PartialEq)]
struct Candidates {
    first: Vec<Candidate>,
    count: usize,
}

impl Candidates {
    // Whether the candidate was kept, and not only counted.
    fn add(&mut self, candidate: Candidate) -> bool {
        if self.first.iter().any(|held| held.id == candidate.id) {
            return false;
        }
        self.count += 1;
        let kept = self.first.len() < CANDIDATES_NAMED;
        if kept {
            self.first.push(candidate);
        }
        kept
    }

    fn listed(&self) -> String {
        self.first
            .iter()
            .map(|item| &*item.id)
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Found {
    live: Candidates,
    gone: Candidates,
    pub(crate) more: bool,
    // Why Marfa was not asked for it.
    pub(crate) unasked: Option<String>,
}

pub(crate) type Resolved = Vec<HashMap<Arc<str>, Found>>;

#[derive(Debug, Clone)]
pub(crate) enum Ask {
    Titles(Vec<Arc<str>>),
    Filter {
        filter: String,
        names: Vec<(Arc<str>, Value)>,
    },
    Keys(Vec<Arc<str>>),
}

fn literal(value: &Value) -> Option<FilterValue> {
    match value {
        Value::String(text) => Some(FilterValue::Text(text.clone())),
        Value::Bool(flag) => Some(FilterValue::Bool(*flag)),
        Value::Number(_) => value.as_f64().map(FilterValue::Number),
        _ => None,
    }
}

fn filter_of(field: &str, values: &[(Arc<str>, Value)]) -> Option<String> {
    let conditions = values
        .iter()
        .map(|(_, value)| {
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

impl Name {
    // A name as `of` gave it.
    pub(crate) fn asked(text: &Arc<str>, value: &Value) -> Name {
        Name {
            text: text.clone(),
            value: (!value.is_string()).then(|| Box::new(value.clone())),
        }
    }

    fn of(&self) -> (Arc<str>, Value) {
        let value = match &self.value {
            Some(value) => (**value).clone(),
            None => Value::String(self.text.to_string()),
        };
        (self.text.clone(), value)
    }

    // Why no request can ask for it.
    pub(crate) fn unasked(&self, link: &Link) -> Option<String> {
        match &link.by {
            LinkBy::Title => (self.text.chars().count() > MAX_TITLE_CHARS).then(|| {
                format!("is longer than the {MAX_TITLE_CHARS} characters a title is matched by.")
            }),
            LinkBy::Source { .. } => (written(&self.text) > MAX_ASK_BYTES)
                .then(|| "is too long to look an item up by.".into()),
            LinkBy::Field { name, .. } => filter_of(name, &[self.of()])
                .is_none()
                .then(|| "cannot be written in a filter, so no item can be found by it.".into()),
        }
    }
}

// How many of the names go in one request of `most` bytes, `beside` of them for the rest of its body. The first always goes.
pub(crate) fn fitting<'a>(
    names: impl Iterator<Item = &'a Arc<str>>,
    beside: usize,
    most: usize,
) -> usize {
    let mut bytes = beside;
    names
        .take_while(|name| {
            bytes += written(name) + "\"\",".len();
            bytes <= most
        })
        .count()
        .max(1)
}

// The next names to look up, as many as a request of `most_bytes` takes, or the next one alone.
pub(crate) fn next_ask(
    link: &Link,
    names: &mut VecDeque<Name>,
    alone: bool,
    most_bytes: usize,
) -> Option<Ask> {
    names.front()?;
    let mut fitting = |most: usize| {
        let source = match &link.by {
            LinkBy::Source { source } => source.len(),
            _ => 0,
        };
        let beside = 64 + link.type_id.len() + source;
        let texts = names.iter().take(most).map(|name| &name.text);
        let count = fitting(texts, beside, most_bytes);
        names
            .drain(..count)
            .map(|name| name.text)
            .collect::<Vec<_>>()
    };
    match &link.by {
        LinkBy::Title => Some(Ask::Titles(fitting(MAX_TITLE_NAMES))),
        LinkBy::Source { .. } => Some(Ask::Keys(fitting(MAX_LOOKUP_KEYS))),
        LinkBy::Field { name: field, .. } => {
            let most = if alone { 1 } else { MAX_FILTER_CONDITIONS };
            let mut held = Vec::new();
            let mut filter = String::new();
            while let Some(name) = names.front() {
                held.push(name.of());
                let wider = filter_of(field, &held).filter(|wider| {
                    held.len() == 1
                        || held.len() <= most && wider.chars().count() <= MAX_FILTER_CHARS
                });
                let Some(wider) = wider else {
                    held.pop();
                    break;
                };
                filter = wider;
                names.pop_front();
            }
            Some(Ask::Filter {
                filter,
                names: held,
            })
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

impl Link {
    fn describes(&self, text: &str) -> String {
        let text = shown(text);
        match &self.by {
            LinkBy::Title => format!("{} titled \"{text}\"", self.type_id),
            LinkBy::Field { name, .. } => format!("{} whose {name} is \"{text}\"", self.type_id),
            LinkBy::Source { source } => format!("item of {source} with the key \"{text}\""),
        }
    }

    // Whether the candidate was kept.
    pub(crate) fn find(&self, found: &mut Found, candidate: Candidate) -> bool {
        if !self.within.contains(&candidate.type_id) {
            return false;
        }
        match candidate.state.as_str() {
            "active" | "archived" => found.live.add(candidate),
            _ => found.gone.add(candidate),
        }
    }

    pub(crate) fn choose(&self, text: &str, found: Option<&Found>) -> Result<Arc<str>, String> {
        let none = Found::default();
        let found = found.unwrap_or(&none);
        if let Some(why) = &found.unasked {
            return Err(why.clone());
        }
        match found.live.first.as_slice() {
            _ if found.more => Err(format!(
                "names more items than a title lookup lists, so the {} meant cannot be told. Match it on a field, as {}/FIELD.",
                self.type_id, self.type_id
            )),
            [] if found.gone.count == 0 => Err(format!(
                "finds no {}. An import links only to an item that is already there.",
                self.describes(text)
            )),
            [] => Err(format!(
                "finds {}, which is in the bin. Restore it, then import again.",
                found.gone.listed()
            )),
            [one] if self.admitted.contains(&one.type_id) => Ok(one.id.clone()),
            [one] => Err(format!(
                "finds {}, a {}, which an edge of type {} does not link to.",
                one.id, one.type_id, self.edge_type
            )),
            _ => Err(format!(
                "finds {} items ({}): a {} matches more than one. An import never chooses between them.",
                found.live.count,
                found.live.listed(),
                self.describes(text)
            )),
        }
    }
}

pub(crate) fn plan(
    (at, link): (usize, &Link),
    mark: &str,
    named: &Named,
    target: Option<&Arc<str>>,
    held: &[HeldEdge],
) -> Result<Vec<LinkChange>, String> {
    let of_type: Vec<&HeldEdge> = held
        .iter()
        .filter(|edge| *edge.edge_type == *link.edge_type)
        .collect();
    let mine: Vec<&HeldEdge> = of_type
        .iter()
        .copied()
        .filter(|edge| edge.mark.as_deref() == Some(mark))
        .collect();
    let change = |named: Option<&Arc<str>>, action| LinkChange {
        link: at,
        named: named.cloned(),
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
        (Named::Name(name), Some(target)) => {
            let text = Some(&name.text);
            let there = of_type.iter().any(|edge| edge.to == *target);
            let mut stale: Vec<&HeldEdge> = mine
                .iter()
                .copied()
                .filter(|edge| edge.to != *target)
                .collect();
            let mut changes = Vec::new();
            if !there {
                let to = target.clone();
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
