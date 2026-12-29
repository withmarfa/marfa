use marfa_rules::catalog::STATUS_GROUPS;
use marfa_rules::folder::is_hidden;
use marfa_rules::pointer::token;
use marfa_rules::query::{EVERY_TYPE, StateFault, check_states};
use marfa_rules::{filter, validation};
use serde_json::{Map, Value, json};

use super::catalog::Catalog;
use super::refusal::{Code, Refusal, Result};
use super::types::check_id;

pub const SETTINGS: [&str; 4] = ["title", "query", "sort", "group"];

pub(crate) const QUERY: [&str; 5] = ["types", "tier", "state", "filter", "beneath"];
const SORT_KEY: [&str; 2] = ["by", "direction"];
const GROUP: [&str; 4] = ["by", "bucket", "order", "hidden"];
const OWN_FIELDS: [&str; 9] = [
    "title",
    "created_at",
    "updated_at",
    "occurred_at",
    "type",
    "state",
    "tier",
    "tags",
    "source",
];
const SORT_ONLY: [&str; 1] = ["last_activity_at"];
const GROUP_ONLY: [&str; 1] = ["status_group"];
const DATE_FIELDS: [&str; 3] = ["created_at", "updated_at", "occurred_at"];
const DATE_BUCKETS: [&str; 4] = ["day", "week", "month", "year"];
const PRESENCE: &str = "presence";
const TIERS: [&str; 3] = ["library", "feed", "all"];
const MAX_TITLE: usize = 500;
const MAX_TYPES: usize = 100;
const MAX_SORT_KEYS: usize = 10;
const MAX_GROUP_VALUES: usize = 1_000;

pub(crate) fn at(path: &str, message: impl Into<String>) -> Refusal {
    let message = message.into();
    Refusal::validation(message.clone())
        .with_detail("errors", json!([{ "path": path, "message": message }]))
}

pub(crate) fn undeclared_in(
    object: &Map<String, Value>,
    allowed: &[&str],
    prefix: &str,
    out: &mut Vec<String>,
) {
    out.extend(
        object
            .keys()
            .filter(|key| !allowed.contains(&key.as_str()))
            .map(|key| format!("{prefix}{key}")),
    );
}

pub fn undeclared(body: &Map<String, Value>, allowed: &[&str]) -> Vec<String> {
    let mut paths = Vec::new();
    undeclared_in(body, allowed, "", &mut paths);
    if let Some(query) = body.get("query").and_then(Value::as_object) {
        undeclared_in(query, &QUERY, "query.", &mut paths);
    }
    if let Some(group) = body.get("group").and_then(Value::as_object) {
        undeclared_in(group, &GROUP, "group.", &mut paths);
    }
    if let Some(keys) = body.get("sort").and_then(Value::as_array) {
        for (index, key) in keys.iter().enumerate() {
            if let Some(key) = key.as_object() {
                undeclared_in(key, &SORT_KEY, &format!("sort.{index}."), &mut paths);
            }
        }
    }
    paths.sort_unstable();
    paths
}

fn is_property(field: &str) -> bool {
    let Some(name) = field.strip_prefix("properties.") else {
        return false;
    };
    let mut characters = name.chars();
    characters
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic() || first == '_')
        && characters.all(|rest| rest.is_ascii_alphanumeric() || rest == '_')
}

fn is_group_field(field: &str) -> bool {
    OWN_FIELDS.contains(&field) || is_property(field)
}

fn is_sort_field(field: &str) -> bool {
    is_group_field(field) || SORT_ONLY.contains(&field)
}

fn is_edge_field(field: &str, catalog: &Catalog) -> bool {
    ["edge[", "backref["].iter().any(|open| {
        field
            .strip_prefix(open)
            .and_then(|rest| rest.strip_suffix(']'))
            .is_some_and(|edge_type| catalog.edge_kind(edge_type).is_some())
    })
}

pub(crate) fn check_title(value: &Value) -> Result<()> {
    let Some(title) = value.as_str() else {
        return Err(at("/title", "title must be a string."));
    };
    let length = title.chars().count();
    if length == 0 || length > MAX_TITLE {
        return Err(at(
            "/title",
            format!("title holds 1 to {MAX_TITLE} characters."),
        ));
    }
    Ok(())
}

fn check_types(value: &Value, catalog: &Catalog, every_type: bool) -> Result<()> {
    let Some(types) = value.as_array() else {
        return Err(at("/query/types", "query.types must be a list."));
    };
    if types.len() > MAX_TYPES {
        return Err(at(
            "/query/types",
            format!("query.types holds at most {MAX_TYPES} types."),
        ));
    }
    for (index, entry) in types.iter().enumerate() {
        let path = format!("/query/types/{index}");
        let Some(type_id) = entry.as_str() else {
            return Err(at(&path, "A type is a string."));
        };
        if every_type && type_id == EVERY_TYPE {
            continue;
        }
        check_id(type_id, &path)?;
        if type_id == "system" || is_hidden(type_id) {
            return Err(at(&path, "A query lists no hidden type."));
        }
        if !catalog.rules.known(type_id) {
            return Err(
                Refusal::new(Code::UnknownType, format!("Unknown type: {type_id}")).with_detail(
                    "errors",
                    json!([{ "path": path, "message": "Unknown type" }]),
                ),
            );
        }
    }
    Ok(())
}

pub(crate) fn check_query(value: &Value, catalog: &Catalog, folder: bool) -> Result<()> {
    let Some(query) = value.as_object() else {
        return Err(at("/query", "query must be an object."));
    };
    if let Some(types) = query.get("types") {
        check_types(types, catalog, folder)?;
    }
    if let Some(tier) = query.get("tier")
        && !tier.as_str().is_some_and(|tier| TIERS.contains(&tier))
    {
        return Err(at("/query/tier", "query.tier is library, feed or all."));
    }
    if let Some(states) = query.get("state") {
        let Some(states) = states.as_array() else {
            return Err(at("/query/state", "query.state is a list of states."));
        };
        let named: Vec<&str> = states
            .iter()
            .map(|state| state.as_str().unwrap_or_default())
            .collect();
        check_states(&named).map_err(|fault| match fault {
            StateFault::Empty => at("/query/state", "query.state is a list of states."),
            StateFault::Unknown(index) => at(
                &format!("/query/state/{index}"),
                "A query lists the active and archived states.",
            ),
        })?;
    }
    if let Some(text) = query.get("filter") {
        let Some(text) = text.as_str() else {
            return Err(at(
                "/query/filter",
                "query.filter must be a filter expression as text, such as properties.status eq \"open\".",
            ));
        };
        filter::parse(text).map_err(|error| at("/query/filter", error.message))?;
    }
    if let Some(beneath) = query.get("beneath") {
        let named = beneath.as_str().filter(|named| !named.is_empty());
        match named {
            // The rules judge a path with the rest of a folder's settings.
            Some(_) if folder => {}
            Some(id) if validation::id("query.beneath", id).is_ok() => {}
            _ if folder => {
                return Err(at(
                    "/query/beneath",
                    "query.beneath must be an item ID or the path of a file inside the folder.",
                ));
            }
            _ => return Err(at("/query/beneath", "query.beneath must be an item ID.")),
        }
    }
    Ok(())
}

fn check_sort(value: &Value) -> Result<()> {
    let Some(keys) = value.as_array() else {
        return Err(at("/sort", "sort must be a list."));
    };
    if keys.len() > MAX_SORT_KEYS {
        return Err(at(
            "/sort",
            format!("sort holds at most {MAX_SORT_KEYS} keys."),
        ));
    }
    for (index, key) in keys.iter().enumerate() {
        let Some(key) = key.as_object() else {
            return Err(at(&format!("/sort/{index}"), "A sort key is an object."));
        };
        if !key
            .get("by")
            .and_then(Value::as_str)
            .is_some_and(is_sort_field)
        {
            return Err(at(
                &format!("/sort/{index}/by"),
                "A view sorts by an own field, last_activity_at or properties.<name>.",
            ));
        }
        if !matches!(
            key.get("direction").and_then(Value::as_str),
            Some("asc" | "desc")
        ) {
            return Err(at(
                &format!("/sort/{index}/direction"),
                "direction is asc or desc.",
            ));
        }
    }
    Ok(())
}

fn check_scalars(group: &Map<String, Value>, name: &str) -> Result<()> {
    let Some(value) = group.get(name) else {
        return Ok(());
    };
    let path = format!("group.{name}");
    let Some(values) = value.as_array() else {
        return Err(at(
            &format!("/group/{name}"),
            format!("{path} must be a list."),
        ));
    };
    if values.len() > MAX_GROUP_VALUES {
        return Err(at(
            &format!("/group/{name}"),
            format!("{path} holds at most {MAX_GROUP_VALUES} values."),
        ));
    }
    if let Some(index) = values
        .iter()
        .position(|value| value.is_array() || value.is_object())
    {
        return Err(at(
            &format!("/group/{name}/{index}"),
            "A group value is a scalar.",
        ));
    }
    Ok(())
}

#[derive(Clone, Copy)]
enum Closed {
    StatusGroup,
    Presence,
}

impl Closed {
    fn takes(self, value: &Value) -> bool {
        match self {
            Self::StatusGroup => {
                value.is_null()
                    || value
                        .as_str()
                        .is_some_and(|name| STATUS_GROUPS.contains(&name))
            }
            Self::Presence => value.is_boolean(),
        }
    }

    fn message(self) -> String {
        match self {
            Self::StatusGroup => format!(
                "A status group value is {} or null.",
                STATUS_GROUPS.join(", ")
            ),
            Self::Presence => "A presence value is true or false.".to_string(),
        }
    }
}

fn check_closed(group: &Map<String, Value>, name: &str, closed: Closed) -> Result<()> {
    let values = group
        .get(name)
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    match values.iter().position(|value| !closed.takes(value)) {
        Some(index) => Err(at(&format!("/group/{name}/{index}"), closed.message())),
        None => Ok(()),
    }
}

fn check_bucket(bucket: &Value, by: &str, catalog: &Catalog) -> Result<Option<Closed>> {
    let Some(bucket) = bucket
        .as_str()
        .filter(|bucket| *bucket == PRESENCE || DATE_BUCKETS.contains(bucket))
    else {
        return Err(at(
            "/group/bucket",
            "group.bucket is day, week, month, year or presence.",
        ));
    };
    if bucket == PRESENCE {
        if by != "tags" && !is_property(by) && !is_edge_field(by, catalog) {
            return Err(at(
                "/group/bucket",
                "A presence bucket groups tags, a property or an edge type.",
            ));
        }
        return Ok(Some(Closed::Presence));
    }
    if !DATE_FIELDS.contains(&by) && !is_property(by) {
        return Err(at("/group/bucket", "A date bucket groups a date field."));
    }
    Ok(None)
}

fn check_group(value: &Value, catalog: &Catalog) -> Result<()> {
    let Some(group) = value.as_object() else {
        return Err(at("/group", "group must be an object."));
    };
    let by = group.get("by").and_then(Value::as_str).unwrap_or_default();
    if !is_group_field(by) && !GROUP_ONLY.contains(&by) && !is_edge_field(by, catalog) {
        return Err(at(
            "/group/by",
            "A view groups by an own field, status_group, properties.<name>, or a registered edge type.",
        ));
    }
    let mut closed = match group.get("bucket") {
        Some(bucket) => check_bucket(bucket, by, catalog)?,
        None => None,
    };
    if by == "status_group" {
        closed = Some(Closed::StatusGroup);
    }
    check_scalars(group, "order")?;
    check_scalars(group, "hidden")?;
    if let Some(closed) = closed {
        check_closed(group, "order", closed)?;
        check_closed(group, "hidden", closed)?;
    }
    Ok(())
}

// A stored filter can hold what the grammar now refuses, and a write that leaves it must still land.
pub(crate) fn without_kept_filter(
    mut settings: Map<String, Value>,
    held: &Map<String, Value>,
) -> Map<String, Value> {
    let filter = |settings: &Map<String, Value>| settings.get("query")?.get("filter").cloned();
    if filter(&settings) == filter(held)
        && let Some(Value::Object(query)) = settings.get_mut("query")
    {
        query.shift_remove("filter");
    }
    settings
}

pub fn check(settings: &Map<String, Value>, catalog: &Catalog) -> Result<()> {
    if let Some(title) = settings.get("title") {
        check_title(title)?;
    }
    if let Some(query) = settings.get("query") {
        check_query(query, catalog, false)?;
    }
    if let Some(sort) = settings.get("sort") {
        check_sort(sort)?;
    }
    match settings.get("group") {
        Some(group) => check_group(group, catalog),
        None => Ok(()),
    }
}

pub fn refuse_null(settings: &Map<String, Value>) -> Result<()> {
    match settings.iter().find(|(_, value)| value.is_null()) {
        Some((name, _)) => Err(at(
            &format!("/{}", token(name)),
            format!("{name} cannot be null."),
        )),
        None => Ok(()),
    }
}
