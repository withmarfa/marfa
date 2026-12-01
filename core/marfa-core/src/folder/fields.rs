use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::edge_types::EdgeTypes;
use crate::error::CoreError;
use crate::model::{Item, ItemState, Tier};
use marfa_rules::catalog::Catalog;

pub const ID_FIELD: &str = "marfa_id";

/// The version a Markdown file was written from, which an edit from it is
/// based on.
pub const VERSION_FIELD: &str = "marfa_version";

pub const TYPE_FIELD: &str = "type";
pub const TIER_FIELD: &str = "tier";
pub const TAGS_FIELD: &str = "tags";
pub const STATE_FIELD: &str = "state";
pub const OCCURRED_AT_FIELD: &str = "occurred_at";

/// Whether a frontmatter line of this name is anything but a property: a
/// line naming the item, its version, one of its own fields, or an edge.
pub fn reserved(name: &str, edge_types: &EdgeTypes) -> bool {
    matches!(
        name,
        ID_FIELD
            | VERSION_FIELD
            | TYPE_FIELD
            | TIER_FIELD
            | TAGS_FIELD
            | STATE_FIELD
            | OCCURRED_AT_FIELD
    ) || edge_types.is_name(name)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Own {
    pub r#type: String,
    pub tier: Option<Tier>,
    pub tags: Vec<String>,
    pub state: ItemState,
    /// The item's own time as the server stores it; empty in a record kept
    /// without it, which no line equals.
    #[serde(default)]
    pub occurred_at: String,
}

impl Own {
    pub fn of(item: &Item) -> Own {
        let mut tags = item.tags.clone();
        tags.sort();
        Own {
            r#type: item.r#type.clone(),
            tier: item.tier,
            tags,
            state: item.state,
            occurred_at: marfa_rules::time::projected(&item.occurred_at),
        }
    }
}

/// What the folder last wrote or read of a file's own fields, at its version line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OwnBase {
    pub line: i64,
    pub agreed: Own,
    /// Values another machine moved away from at this line, which an old buffer
    /// may still show and a person's change cannot be told from.
    #[serde(default)]
    pub moved: Moved,
}

/// Tags and states an old buffer at one version line may still show.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Moved {
    pub tags_added: BTreeSet<String>,
    pub tags_removed: BTreeSet<String>,
    pub states: Vec<ItemState>,
}

impl OwnBase {
    /// A pull's write of `own` at `line`: what moved since the last agreement
    /// at that line is another machine's, since this folder agrees its own on reading.
    pub fn written(was: Option<&OwnBase>, line: i64, own: Own) -> OwnBase {
        let mut moved = Moved::default();
        if let Some(was) = was.filter(|was| was.line == line) {
            moved = was.moved.clone();
            let before = &was.agreed;
            moved.tags_added.extend(
                own.tags
                    .iter()
                    .filter(|tag| !before.tags.contains(tag))
                    .cloned(),
            );
            moved.tags_removed.extend(
                before
                    .tags
                    .iter()
                    .filter(|tag| !own.tags.contains(tag))
                    .cloned(),
            );
            if before.state != own.state && !moved.states.contains(&before.state) {
                moved.states.push(before.state);
            }
        }
        OwnBase {
            line,
            agreed: own,
            moved,
        }
    }
}

/// A file's own-field lines, each `None` where the file has no such line.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Lines {
    pub r#type: Option<String>,
    pub tier: Option<Tier>,
    pub tags: Option<Vec<String>>,
    pub state: Option<ItemState>,
    /// The time the line names, as the server stores it.
    pub occurred_at: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Read {
    pub lines: Lines,
    pub properties: Map<String, Value>,
}

/// Whether a `type` value is a type identifier the grammar takes. Any other
/// value, such as another app's `type: reference`, can never be a Marfa type,
/// so a file carries it as the property `type` and the item keeps its own.
pub fn names_type(value: &Value) -> Result<bool, CoreError> {
    match value {
        Value::String(named) => Ok(marfa_rules::grammar::type_id(named.trim())?),
        _ => Ok(false),
    }
}

/// Lines naming the item, its version or an edge are neither own fields nor
/// properties.
pub fn read(front: &Map<String, Value>, edge_types: &EdgeTypes) -> Result<Read, String> {
    let mut read = Read::default();
    for (name, value) in front {
        match name.as_str() {
            TYPE_FIELD => {
                if names_type(value).map_err(|error| error.to_string())? {
                    read.lines.r#type = value.as_str().map(|named| named.trim().to_string());
                } else {
                    read.properties.insert(name.clone(), value.clone());
                }
            }
            TIER_FIELD => {
                read.lines.tier = Some(
                    value
                        .as_str()
                        .and_then(|tier| tier.parse().ok())
                        .ok_or_else(|| format!("{TIER_FIELD} is feed or library, not {value}"))?,
                );
            }
            TAGS_FIELD => read.lines.tags = Some(tags_of(value)?),
            STATE_FIELD => {
                read.lines.state = Some(match value {
                    Value::Null => ItemState::Active,
                    Value::String(state) if state == "active" => ItemState::Active,
                    Value::String(state) if state == "archived" => ItemState::Archived,
                    _ => {
                        return Err(format!(
                            "{STATE_FIELD} is active or archived in a file, not {value}"
                        ));
                    }
                });
            }
            // A template's empty date names no time.
            OCCURRED_AT_FIELD if value.is_null() => {}
            OCCURRED_AT_FIELD => {
                read.lines.occurred_at = Some(
                    value
                        .as_str()
                        .and_then(|time| marfa_rules::time::normalize_bound(time, OCCURRED_AT_FIELD).ok())
                        .ok_or_else(|| {
                            format!(
                                "{OCCURRED_AT_FIELD} is a date or a date and time with a zone, not {value}"
                            )
                        })?,
                );
            }
            name if reserved(name, edge_types) => {}
            _ => {
                read.properties.insert(name.clone(), value.clone());
            }
        }
    }
    Ok(read)
}

/// A `tags` line: a list of tags, tags separated by commas, or nothing.
pub(super) fn tags_of(value: &Value) -> Result<Vec<String>, String> {
    let split: Vec<Value>;
    let named: Vec<&Value> = match value {
        Value::Null => Vec::new(),
        Value::Array(tags) => tags.iter().collect(),
        // Obsidian's older style, `tags: a, b`.
        Value::String(tags) => {
            split = tags
                .split(',')
                .map(|tag| Value::String(tag.to_string()))
                .collect();
            split.iter().collect()
        }
        other => return Err(format!("{TAGS_FIELD} is a list of tags, not {other}")),
    };
    let mut tags = Vec::new();
    for tag in named {
        match tag.as_str().map(str::trim) {
            Some(tag) if !tag.is_empty() => {
                if !tags.iter().any(|held| held == tag) {
                    tags.push(tag.to_string());
                }
            }
            _ => return Err(format!("{TAGS_FIELD} holds {tag}, which is not a tag")),
        }
    }
    Ok(tags)
}

/// The item's own fields as frontmatter lines: the type and tier always,
/// the tags where it has any, the state where it is archived and the time
/// where it is not the moment the item was made.
///
/// The type line shows a `type` property that names no type in place of the
/// item's type, and an empty type line in `file` stays empty, so a file
/// another app typed is written back as it was.
pub fn lines_of(
    item: &Item,
    file: Option<&Map<String, Value>>,
) -> Result<Map<String, Value>, CoreError> {
    let mut lines = Map::new();
    let shown = match item.properties.get(TYPE_FIELD) {
        Some(value) if !names_type(value)? => value.clone(),
        _ if file
            .and_then(|front| front.get(TYPE_FIELD))
            .is_some_and(Value::is_null) =>
        {
            Value::Null
        }
        _ => Value::String(item.r#type.clone()),
    };
    lines.insert(TYPE_FIELD.into(), shown);
    if let Some(tier) = item.tier {
        lines.insert(TIER_FIELD.into(), Value::String(tier.as_str().into()));
    }
    if !item.tags.is_empty() {
        let mut tags = item.tags.clone();
        tags.sort();
        lines.insert(
            TAGS_FIELD.into(),
            Value::Array(tags.into_iter().map(Value::String).collect()),
        );
    }
    if item.state == ItemState::Archived {
        lines.insert(STATE_FIELD.into(), Value::String("archived".into()));
    }
    if marfa_rules::time::projected(&item.occurred_at)
        != marfa_rules::time::projected(&item.created_at)
    {
        lines.insert(
            OCCURRED_AT_FIELD.into(),
            Value::String(item.occurred_at.clone()),
        );
    }
    Ok(lines)
}

/// Whether a file carries this item property: one under a name the file
/// keeps for something else is carried only where it is a `type` that names
/// no type, which the type line shows.
pub fn carried(name: &str, value: &Value, edge_types: &EdgeTypes) -> Result<bool, CoreError> {
    Ok(!reserved(name, edge_types) || (name == TYPE_FIELD && !names_type(value)?))
}

pub fn body_field<'a>(catalog: &'a Catalog, r#type: &str) -> &'a str {
    catalog.body_property(r#type)
}

pub fn title_field<'a>(catalog: &'a Catalog, r#type: &str) -> &'a str {
    catalog.title_property(r#type)
}

/// A property a type declares under a name a file cannot carry as one.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Uncarried {
    pub r#type: String,
    pub property: String,
}

/// Every such property among the types a folder holds, sorted.
pub fn uncarried(
    catalog: &Catalog,
    edge_types: &EdgeTypes,
    holds: impl Fn(&str) -> bool,
) -> Vec<Uncarried> {
    let mut found: Vec<Uncarried> = catalog
        .declared()
        .filter(|(r#type, _)| !marfa_rules::folder::is_hidden(r#type) && holds(r#type))
        .flat_map(|(r#type, fields)| {
            fields
                .iter()
                .filter(|property| reserved(property, edge_types))
                .map(move |property| Uncarried {
                    r#type: r#type.to_string(),
                    property: property.clone(),
                })
        })
        .collect();
    found.sort();
    found
}

/// The presentation's meaning, independent of spellings the folder accepts.
pub(super) fn presentation(
    front: &Map<String, Value>,
    edge_types: &EdgeTypes,
) -> Map<String, Value> {
    let mut normalized = front.clone();
    for (name, value) in front {
        let replacement = match name.as_str() {
            // A value that names no type is a property, which is compared as written.
            TYPE_FIELD if matches!(names_type(value), Ok(true)) => {
                value.as_str().map(|s| Value::String(s.trim().into()))
            }
            VERSION_FIELD => super::version_named(value).map(Value::from),
            OCCURRED_AT_FIELD => value
                .as_str()
                .and_then(|time| marfa_rules::time::normalize_bound(time, OCCURRED_AT_FIELD).ok())
                .map(Value::String),
            TAGS_FIELD => tags_of(value).ok().map(|mut tags| {
                tags.sort();
                Value::Array(tags.into_iter().map(Value::String).collect())
            }),
            STATE_FIELD if value.is_null() || value.as_str() == Some("active") => {
                normalized.remove(name);
                continue;
            }
            _ if edge_types.is_name(name) => super::edge_types::typed(value).ok().map(|targets| {
                let mut names: Vec<_> = targets
                    .into_iter()
                    .map(|target| marfa_rules::names::folded(&target.raw))
                    .collect();
                names.sort();
                names.dedup();
                Value::Array(names.into_iter().map(Value::String).collect())
            }),
            _ => None,
        };
        if let Some(value) = replacement {
            if value.as_array().is_some_and(Vec::is_empty)
                && (name == TAGS_FIELD || edge_types.is_name(name))
            {
                normalized.remove(name);
            } else {
                normalized.insert(name.clone(), value);
            }
        }
    }
    normalized
}

pub(super) fn keep_equivalent(
    front: &mut Map<String, Value>,
    before: &Map<String, Value>,
    edge_types: &EdgeTypes,
) {
    let wanted = presentation(front, edge_types);
    let existing = presentation(before, edge_types);
    for (name, value) in before {
        if match (wanted.get(name), existing.get(name)) {
            (Some(a), Some(b)) => marfa_rules::number::same_value(a, b),
            (None, None) => true,
            _ => false,
        } {
            front.insert(name.clone(), value.clone());
        }
    }
}

pub(super) fn keep_empty_properties(
    front: &mut Map<String, Value>,
    before: &Map<String, Value>,
    edge_types: &EdgeTypes,
    body_field: &str,
) {
    for (name, value) in before {
        if value.is_null()
            && name != body_field
            && !reserved(name, edge_types)
            && !front.contains_key(name)
        {
            front.insert(name.clone(), Value::Null);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn edge_types() -> EdgeTypes {
        use marfa_rules::catalog::End;
        EdgeTypes::of(vec![
            crate::catalog::edge_type_for_tests(
                "parent-of",
                Some("child-of"),
                End::To,
                "one-to-many",
            ),
            crate::catalog::edge_type_for_tests(
                "cites",
                Some("cited-by"),
                End::From,
                "many-to-many",
            ),
        ])
    }

    fn front(value: Value) -> Map<String, Value> {
        let Value::Object(map) = value else {
            unreachable!()
        };
        map
    }

    #[test]
    fn presentation_keeps_each_equivalent_field_form() {
        for (before, wanted) in [
            (json!({"tags": "b, a"}), json!({"tags": ["a", "b"]})),
            (json!({"tags": null, "state": "active"}), json!({})),
            (json!({"tags": [], "state": null}), json!({})),
            (
                json!({"marfa_version": "3", "count": 1.0}),
                json!({"marfa_version": 3, "count": 1}),
            ),
            (json!({"marfa_version": 3.0}), json!({"marfa_version": 3})),
            (json!({"type": " core.note "}), json!({"type": "core.note"})),
            (json!({"cites": "[[One]]"}), json!({"cites": ["[[One]]"]})),
            (
                json!({"cites": ["[[Two]]", "[[One]]"]}),
                json!({"cites": ["[[One]]", "[[Two]]"]}),
            ),
            (
                json!({"child-of": [["One"]]}),
                json!({"child-of": "[[One]]"}),
            ),
            (
                json!({"occurred_at": "2026-10-06"}),
                json!({"occurred_at": "2026-10-06T00:00:00.000Z"}),
            ),
            (
                json!({"occurred_at": "2026-10-06T01:00:00+01:00"}),
                json!({"occurred_at": "2026-10-06T00:00:00.000Z"}),
            ),
        ] {
            let before = front(before);
            let mut wanted = front(wanted);
            keep_equivalent(&mut wanted, &before, &edge_types());
            assert_eq!(wanted, before);
        }
    }

    #[test]
    fn empty_property_lines_survive_only_without_a_carried_value() {
        let before = front(json!({"blank": null, "filled": null, "removed": "old",
            "body": null, "type": null, "cites": null}));
        let mut wanted = front(json!({"filled": "new"}));
        keep_empty_properties(&mut wanted, &before, &edge_types(), "body");
        assert_eq!(wanted, front(json!({"filled": "new", "blank": null})));
    }

    #[test]
    fn own_fields_are_read_apart_from_properties() {
        let read = read(
            &front(json!({
                "title": "A",
                "type": "core.task",
                "tier": "feed",
                "tags": ["b", "a", "b"],
                "state": "archived",
                "marfa_id": "x",
                "marfa_version": 3,
                "child-of": "[[P]]",
                "cites": "[[Q]]",
                "cited-by": "[[R]]",
                "status": "not_started",
            })),
            &edge_types(),
        )
        .unwrap();
        assert_eq!(read.lines.r#type.as_deref(), Some("core.task"));
        assert_eq!(read.lines.tier, Some(Tier::Feed));
        assert_eq!(read.lines.tags, Some(vec!["b".into(), "a".into()]));
        assert_eq!(read.lines.state, Some(ItemState::Archived));
        assert_eq!(
            read.properties.keys().collect::<Vec<_>>(),
            ["title", "status"],
            "a line naming the item, its version, an own field or an edge was read as a property"
        );
        assert_eq!(
            super::read(&front(json!({ "tags": "solo" })), &edge_types())
                .unwrap()
                .lines
                .tags,
            Some(vec!["solo".into()])
        );
        assert_eq!(
            super::read(&front(json!({ "tags": "x, y" })), &edge_types())
                .unwrap()
                .lines
                .tags,
            Some(vec!["x".into(), "y".into()])
        );
    }

    #[test]
    fn an_occurred_at_line_is_the_items_own_time_in_any_form_the_server_reads() {
        for (line, stored) in [
            ("2026-10-06", "2026-10-06T00:00:00.000Z"),
            ("2026-10-06T09:30:00+01:00", "2026-10-06T08:30:00.000Z"),
            ("2026-10-06T09:30:00.123456Z", "2026-10-06T09:30:00.123Z"),
        ] {
            let read = read(
                &front(json!({ "occurred_at": line, "status": "open" })),
                &edge_types(),
            )
            .unwrap();
            assert_eq!(read.lines.occurred_at.as_deref(), Some(stored), "{line}");
            assert_eq!(
                read.properties.keys().collect::<Vec<_>>(),
                ["status"],
                "the line {line} was also read as a property"
            );
        }
    }

    #[test]
    fn an_occurred_at_line_with_no_zone_or_a_partial_date_is_not_a_time() {
        for line in [
            "2026-10",
            "2026",
            "2026-10-06T09:30:00",
            "2026-10-06T09:30+0100",
        ] {
            assert!(
                read(&front(json!({ "occurred_at": line })), &edge_types()).is_err(),
                "{line}"
            );
        }
    }

    #[test]
    fn a_blank_occurred_at_line_names_no_time() {
        let read = read(
            &front(json!({ "occurred_at": null, "status": "open" })),
            &edge_types(),
        )
        .unwrap();
        assert_eq!(read.lines.occurred_at, None);
        assert_eq!(read.properties.keys().collect::<Vec<_>>(), ["status"]);
    }

    fn item(occurred_at: &str, created_at: &str) -> Item {
        Item {
            id: "item".into(),
            r#type: "core.note".into(),
            properties: Map::new(),
            state: ItemState::Active,
            tier: Some(Tier::Library),
            version: 1,
            schema_version: 1,
            source: "test".into(),
            source_id: None,
            occurred_at: occurred_at.into(),
            created_at: created_at.into(),
            updated_at: created_at.into(),
            capture_latitude: None,
            capture_longitude: None,
            trashed_at: None,
            read_only: false,
            tags: Vec::new(),
        }
    }

    #[test]
    fn a_time_is_written_only_where_it_is_not_the_moment_the_item_was_made() {
        let made = "2026-09-01T10:00:00.000Z";
        assert!(
            !lines_of(&item(made, made), None)
                .unwrap()
                .contains_key("occurred_at")
        );
        assert!(
            !lines_of(&item("2026-09-01T10:00:00Z", made), None)
                .unwrap()
                .contains_key("occurred_at")
        );
        let set = lines_of(&item("2026-10-06T00:00:00.000Z", made), None).unwrap();
        assert_eq!(set["occurred_at"], "2026-10-06T00:00:00.000Z");
    }

    #[test]
    fn a_file_shows_the_tags_in_byte_order_whatever_order_the_item_holds_them() {
        let made = "2026-09-01T10:00:00.000Z";
        let mut tagged = item(made, made);
        tagged.tags = ["zeta", "alpha", "mid"].map(String::from).into();
        let lines = lines_of(&tagged, None).unwrap();
        assert_eq!(lines["tags"], json!(["alpha", "mid", "zeta"]));
    }

    #[test]
    fn an_own_field_no_item_can_hold_is_refused() {
        for bad in [
            json!({ "occurred_at": "yesterday" }),
            json!({ "occurred_at": "2026-13-45" }),
            json!({ "occurred_at": "10000-01-01" }),
            json!({ "occurred_at": 20261006 }),
            json!({ "occurred_at": ["2026-10-06"] }),
            json!({ "occurred_at": "" }),
            json!({ "tier": "attic" }),
            json!({ "tags": { "a": 1 } }),
            json!({ "tags": [1] }),
            json!({ "state": "trashed" }),
        ] {
            assert!(read(&front(bad.clone()), &edge_types()).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_type_line_that_names_no_type_is_compared_as_written() {
        let mut wanted = front(json!({"type": "  "}));
        keep_equivalent(&mut wanted, &front(json!({"type": ""})), &edge_types());
        assert_eq!(wanted["type"], "  ");
    }

    #[test]
    fn a_type_line_that_names_no_type_is_a_property_shown_back_as_it_was() {
        let named = read(&front(json!({ "type": " core.task " })), &edge_types()).unwrap();
        assert_eq!(named.lines.r#type.as_deref(), Some("core.task"));
        assert!(named.properties.is_empty());
        for foreign in [
            json!("reference"),
            json!("Core.Note"),
            json!("a."),
            json!(".b"),
            json!("core.*"),
            json!("app.example"),
            json!("schema.thing"),
            json!(""),
            json!(" "),
            json!(3),
            json!(["a", "b"]),
            json!(null),
        ] {
            let read = read(&front(json!({ "type": foreign })), &edge_types()).unwrap();
            assert_eq!(read.lines.r#type, None, "{foreign}");
            assert_eq!(read.properties.get("type"), Some(&foreign), "{foreign}");
            let mut held = item("2026-09-01T10:00:00.000Z", "2026-09-01T10:00:00.000Z");
            held.properties.insert("type".into(), foreign.clone());
            assert_eq!(lines_of(&held, None).unwrap()["type"], foreign, "{foreign}");
            assert!(
                carried("type", &foreign, &edge_types()).unwrap(),
                "{foreign}"
            );
        }
        let mut held = item("2026-09-01T10:00:00.000Z", "2026-09-01T10:00:00.000Z");
        held.properties.insert("type".into(), json!("core.task"));
        assert_eq!(
            lines_of(&held, None).unwrap()["type"],
            "core.note",
            "a type property that names a type was shown over the item's type"
        );
        assert!(!carried("type", &json!("core.task"), &edge_types()).unwrap());
        held.properties.clear();
        assert_eq!(
            lines_of(&held, Some(&front(json!({ "type": null })))).unwrap()["type"],
            Value::Null,
            "an empty type line was filled in"
        );
        assert_eq!(
            lines_of(&held, Some(&front(json!({ "type": "reference" })))).unwrap()["type"],
            "core.note",
            "a word the item no longer holds was kept over its type"
        );
    }
}
