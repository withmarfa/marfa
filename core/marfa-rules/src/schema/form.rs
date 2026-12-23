//! The form a stored type must have for every client to read it: the JSON types and closed lists `openapi.json` gives `TypeDefinition`, and identifiers an address can hold.
//!
//! A restore asks this and no registration rule, so a rule added here would refuse the backups of every instance that broke it earlier.

use serde_json::{Map, Value};

use super::tables::{ADDS_UP, ITEM_KIND};
use super::{Issue, MERGE_STRATEGIES, Obj, TYPE_ROLES, describe, names, number, whole};
use crate::catalog::{STATUS_GROUPS, api_name};
use crate::pointer::token;

enum Form {
    Text,
    Flag,
    Number,
    Whole,
    NumberOrNull,
    Word(&'static [&'static str]),
    List(&'static Form),
    Members(&'static [Member]),
    Named(&'static Form),
    /// Named by what appears in an address and in the SQL that sorts by a column.
    ApiNamed(&'static Form),
}

struct Member {
    name: &'static str,
    form: Form,
    required: bool,
}

const fn may(name: &'static str, form: Form) -> Member {
    Member {
        name,
        form,
        required: false,
    }
}

const fn must(name: &'static str, form: Form) -> Member {
    Member {
        name,
        form,
        required: true,
    }
}

use Form::{ApiNamed, Flag, List, Members, Named, Number, NumberOrNull, Text, Whole, Word};

const KINDS: &[&str] = &crate::builtin::FIELD_TYPES;
const COLUMN_KINDS: &[&str] = &[
    "string", "email", "url", "enum", "boolean", "integer", "number", "date", "datetime", ITEM_KIND,
];
const FORMATS: &[&str] = &[
    "url",
    "email",
    "date",
    "thumbnail",
    "bcp47",
    "iso3166",
    "currency",
    "phone",
];
const COLUMN_FORMATS: &[&str] = &[
    "url", "email", "date", "bcp47", "iso3166", "currency", "phone",
];

static TYPE: Form = Members(&[
    must("id", Text),
    may("label", Text),
    may("plural", Text),
    may("description", Text),
    may("guidance", Text),
    may("parent", Text),
    may("roles", List(&Word(&TYPE_ROLES))),
    must("fields", Named(&FIELD)),
    may("tables", ApiNamed(&TABLE)),
    may("version", Whole),
    may(
        "display_hints",
        Members(&[
            may("title_field", Text),
            may("body_field", Text),
            may("name_from_body", Flag),
            may("icon", Text),
        ]),
    ),
    may("link_field", Text),
    may(
        "version_policy",
        Members(&[
            may("recent_days", Whole),
            may("daily_snapshot_days", Whole),
            may("weekly_snapshot_days", Whole),
            may("max_versions", Whole),
        ]),
    ),
    may(
        "merge_policy",
        Members(&[
            may("fields", Named(&Word(&MERGE_STRATEGIES))),
            may("default", Word(&MERGE_STRATEGIES)),
        ]),
    ),
    may(
        "retention_policy",
        Members(&[may("feed_days", NumberOrNull)]),
    ),
]);

static FIELD: Form = Members(&[
    must("type", Word(KINDS)),
    may("label", Text),
    may("description", Text),
    may("required", Flag),
    may("enum_values", List(&Text)),
    may(
        "status_values",
        List(&Members(&[
            must("value", Text),
            must("group", Word(&STATUS_GROUPS)),
            may("description", Text),
        ])),
    ),
    may("items_type", Text),
    may("items_fields", Named(&ENTRY_MEMBER)),
    may("format", Word(FORMATS)),
    may("searchable", Flag),
    may("max_length", Whole),
    may("max_items", Whole),
    may("minimum", Number),
    may("maximum", Number),
]);

static ENTRY_MEMBER: Form = Members(&[
    must("type", Word(KINDS)),
    may("label", Text),
    may("description", Text),
    may("required", Flag),
    may("enum_values", List(&Text)),
    may("format", Word(FORMATS)),
    may("max_length", Whole),
    may("minimum", Number),
    may("maximum", Number),
]);

static TABLE: Form = Members(&[
    may("label", Text),
    may("description", Text),
    must("columns", ApiNamed(&COLUMN)),
    may("order", Text),
]);

static COLUMN: Form = Members(&[
    must("type", Word(COLUMN_KINDS)),
    may("label", Text),
    may("description", Text),
    may("required", Flag),
    may("enum_values", List(&Text)),
    may("format", Word(COLUMN_FORMATS)),
    may("max_length", Whole),
    may("minimum", Number),
    may("maximum", Number),
    may("type_constraints", List(&Text)),
    may("adds_up", Word(&ADDS_UP)),
    may("searchable", Flag),
]);

/// `definition` with only the members Marfa reads, or every part of it no client could read.
pub(super) fn read(definition: &Obj) -> Result<Obj, Vec<Issue>> {
    let mut issues = Vec::new();
    let read = TYPE.read(&Value::Object(definition.clone()), "", &mut issues);
    match read {
        Value::Object(read) if issues.is_empty() => Ok(read),
        _ => Err(issues),
    }
}

impl Form {
    fn read(&self, value: &Value, path: &str, issues: &mut Vec<Issue>) -> Value {
        let reads = match (self, value) {
            (Text, Value::String(_)) | (Flag, Value::Bool(_)) => true,
            (Number, Value::Number(_)) | (NumberOrNull, Value::Number(_) | Value::Null) => true,
            (Whole, _) => number(Some(value)).is_some_and(whole),
            (Word(words), Value::String(word)) => words.contains(&word.as_str()),
            (List(each), Value::Array(entries)) => {
                let read = entries.iter().enumerate();
                return read
                    .map(|(at, entry)| each.read(entry, &format!("{path}/{}", token(at)), issues))
                    .collect();
            }
            (Members(members), Value::Object(held)) => {
                return read_members(members, held, path, issues);
            }
            (Named(each) | ApiNamed(each), Value::Object(held)) => {
                let read = held.iter().map(|(name, member)| {
                    let at = format!("{path}/{}", token(name));
                    if matches!(self, ApiNamed(_)) && !api_name(name) {
                        issues.push(Issue::new(
                            at.as_str(),
                            "a name of a lowercase letter, then up to 63 lowercase letters, digits and underscores",
                            describe(Some(&Value::String(name.clone()))),
                            "No address and no command could name it.",
                        ));
                    }
                    (name.clone(), each.read(member, &at, issues))
                });
                return Value::Object(read.collect());
            }
            _ => false,
        };
        if !reads {
            issues.push(Issue::new(
                path,
                self.expected(),
                describe(Some(value)),
                "No client could read the type with this in it.",
            ));
        }
        value.clone()
    }

    fn expected(&self) -> String {
        match self {
            Text => "a string".into(),
            Flag => "true or false".into(),
            Number => "a number".into(),
            Whole => "a whole number".into(),
            NumberOrNull => "a number, or null".into(),
            Word(words) => format!("one of: {}", names(words)),
            List(_) => "an array".into(),
            Members(_) | Named(_) | ApiNamed(_) => "an object".into(),
        }
    }
}

fn read_members(members: &[Member], held: &Obj, path: &str, issues: &mut Vec<Issue>) -> Value {
    let mut read = Map::new();
    for Member {
        name,
        form,
        required,
    } in members
    {
        let at = format!("{path}/{}", token(name));
        match held.get(*name) {
            Some(value) => {
                read.insert((*name).into(), form.read(value, &at, issues));
            }
            None if *required => issues.push(Issue::new(
                at,
                form.expected(),
                describe(None),
                "No client could read the type without it.",
            )),
            None => {}
        }
    }
    Value::Object(read)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use serde_json::json;

    use super::*;
    use crate::catalog::Catalog;
    use crate::schema::{Registry, resolve, validate_restored_type};
    use crate::wire::WireType;

    fn document() -> Value {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../openapi.json");
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    /// A schema of the document as `described` writes a form, following `$ref` and a described `allOf`.
    fn documented(document: &Value, schema: &Value) -> Value {
        if let Some(named) = schema.get("$ref").and_then(Value::as_str) {
            let pointer = named.strip_prefix('#').unwrap();
            return documented(document, document.pointer(pointer).unwrap());
        }
        if let Some(parts) = schema.get("allOf") {
            return documented(document, &parts[0]);
        }
        if let Some(words) = schema.get("enum") {
            return json!({ "word": sorted(words.as_array().unwrap()) });
        }
        match &schema["type"] {
            Value::String(kind) if kind == "array" => {
                json!({ "list": documented(document, &schema["items"]) })
            }
            Value::String(kind) if kind == "object" => match schema.get("properties") {
                None => json!({ "named": documented(document, &schema["additionalProperties"]) }),
                Some(properties) => {
                    let required = schema.get("required").and_then(Value::as_array);
                    let members: BTreeMap<&String, Value> = properties
                        .as_object()
                        .unwrap()
                        .iter()
                        .map(|(name, member)| {
                            let must = required.is_some_and(|held| held.contains(&json!(name)));
                            (name, json!([must, documented(document, member)]))
                        })
                        .collect();
                    json!({ "members": members })
                }
            },
            kind => kind.clone(),
        }
    }

    fn sorted(words: &[Value]) -> Value {
        let mut words: Vec<&str> = words.iter().map(|word| word.as_str().unwrap()).collect();
        words.sort_unstable();
        json!(words)
    }

    fn described(form: &Form) -> Value {
        match form {
            Text => json!("string"),
            Flag => json!("boolean"),
            Number => json!("number"),
            Whole => json!("integer"),
            NumberOrNull => json!(["number", "null"]),
            Word(words) => {
                let words: Vec<Value> = words.iter().map(|word| json!(word)).collect();
                json!({ "word": sorted(&words) })
            }
            List(each) => json!({ "list": described(each) }),
            Named(each) | ApiNamed(each) => json!({ "named": described(each) }),
            Members(members) => {
                let members: BTreeMap<&str, Value> = members
                    .iter()
                    .map(|held| (held.name, json!([held.required, described(&held.form)])))
                    .collect();
                json!({ "members": members })
            }
        }
    }

    #[test]
    fn the_form_is_the_type_the_api_document_describes() {
        let document = document();
        let mut wanted = documented(
            &document,
            &json!({ "$ref": "#/components/schemas/TypeDefinition" }),
        );
        // What is stored always has a version: a definition without one is stored at 0.
        assert_eq!(wanted["members"]["version"][0], json!(true));
        wanted["members"]["version"][0] = json!(false);
        assert_eq!(described(&TYPE), wanted);
    }

    /// One type that holds every member the form knows.
    fn every_member() -> Value {
        json!({
            "id": "user.every", "label": "Every", "plural": "Everies", "description": "d",
            "guidance": "g", "parent": "user.above", "roles": ["container"], "version": 3,
            "fields": {
                "read_only": { "type": "string", "label": "L", "description": "d", "required": true,
                    "enum_values": ["a"], "format": "bcp47", "searchable": false, "max_length": 4 },
                "stage": { "type": "status", "status_values": [
                    { "value": "open", "group": "not_started", "description": "d" }] },
                "rows": { "type": "array", "items_type": "object", "max_items": 2, "items_fields": {
                    "m": { "type": "number", "label": "L", "description": "d", "required": true,
                        "enum_values": ["a"], "format": "phone", "max_length": 1, "minimum": 1.5, "maximum": 2 } } },
                "n": { "type": "integer", "minimum": 1, "maximum": 0 }
            },
            "tables": { "lines": { "label": "L", "description": "d", "order": "c", "columns": {
                "c": { "type": "item", "label": "L", "description": "d", "required": true,
                    "enum_values": ["a"], "format": "url", "max_length": 1, "minimum": 1, "maximum": 2,
                    "type_constraints": ["user.gone"], "adds_up": "sum", "searchable": true } } } },
            "display_hints": { "title_field": "gone", "body_field": "gone", "name_from_body": false, "icon": "old" },
            "link_field": "gone",
            "version_policy": { "recent_days": 9, "daily_snapshot_days": 1, "weekly_snapshot_days": 0, "max_versions": 0 },
            "merge_policy": { "fields": { "gone": "keep_both_copies" }, "default": "last_writer_wins" },
            "retention_policy": { "feed_days": null }
        })
    }

    /// Every place in `value`, as a pointer.
    fn places(value: &Value, at: &str, out: &mut Vec<String>) {
        if !at.is_empty() {
            out.push(at.to_string());
        }
        match value {
            Value::Object(held) => {
                for (name, member) in held {
                    places(member, &format!("{at}/{}", token(name)), out);
                }
            }
            Value::Array(held) => {
                for (index, member) in held.iter().enumerate() {
                    places(member, &format!("{at}/{index}"), out);
                }
            }
            _ => {}
        }
    }

    fn registry() -> Registry {
        Registry::new([json!({ "id": "user.above", "version": 0, "fields": {} })
            .as_object()
            .unwrap()
            .clone()])
    }

    /// Whether `value` is one the document gives `form`, written as `documented` writes it.
    fn holds(form: &Value, value: &Value) -> bool {
        if let Some(words) = form.get("word") {
            return words.as_array().unwrap().contains(value);
        }
        if let Some(each) = form.get("list") {
            return value
                .as_array()
                .is_some_and(|held| held.iter().all(|entry| holds(each, entry)));
        }
        if let Some(each) = form.get("named") {
            return value
                .as_object()
                .is_some_and(|held| held.values().all(|entry| holds(each, entry)));
        }
        if let Some(members) = form.get("members").and_then(Value::as_object) {
            return value.as_object().is_some_and(|held| {
                members.iter().all(|(name, member)| match held.get(name) {
                    Some(entry) => holds(&member[1], entry),
                    None => member[0] == json!(false),
                })
            });
        }
        let kinds = match form {
            Value::Array(kinds) => kinds.clone(),
            kind => vec![kind.clone()],
        };
        kinds.iter().any(|kind| match kind.as_str().unwrap() {
            "string" => value.is_string(),
            "boolean" => value.is_boolean(),
            "number" => value.is_number(),
            "integer" => value.as_f64().is_some_and(|held| held.fract() == 0.0),
            "null" => value.is_null(),
            other => panic!("{other}"),
        })
    }

    #[test]
    fn every_member_changed_to_every_other_kind_is_refused_there_or_stored_as_a_client_reads_it() {
        let whole = every_member();
        let document = document();
        let stored_form = documented(
            &document,
            &json!({ "$ref": "#/components/schemas/TypeDefinition" }),
        );
        let (mut accepted, mut refused) = (0, 0);
        let mut judge = |input: &Value, at: &str| match validate_restored_type(input, &registry()) {
            Err(issues) => {
                refused += 1;
                assert!(
                    issues.iter().any(|issue| issue.field.starts_with(at)),
                    "{at}: {issues:?}"
                );
            }
            Ok(stored) => {
                accepted += 1;
                let stored = Value::Object(stored);
                assert!(holds(&stored_form, &stored), "{at}: {stored}");
                let wire: Result<WireType, _> = serde_json::from_value(stored.clone());
                assert!(wire.is_ok(), "{at}: {stored}");
                let held = registry().with(stored.as_object().unwrap().clone());
                let id = stored["id"].as_str().unwrap();
                let read = resolve(&held, id, false).unwrap().unwrap();
                assert!(
                    holds(&stored_form, &Value::Object(read)),
                    "{at}: as resolved"
                );
                let (catalog, unread) = Catalog::from_rows(held.rows().values());
                assert_eq!(unread, 0, "{at}");
                assert!(catalog.resolved(id).is_ok(), "{at}");
            }
        };
        judge(&whole, "");
        let mut at = Vec::new();
        places(&whole, "", &mut at);
        for place in &at {
            for other in [
                json!(null),
                json!(true),
                json!(7),
                json!(1.5),
                json!("a word no list holds"),
                json!([]),
                json!([3]),
                json!({}),
                json!({ "a": 3 }),
            ] {
                let mut input = whole.clone();
                *input.pointer_mut(place).unwrap() = other;
                judge(&input, place);
            }
            let mut input = whole.clone();
            let (above, name) = place.rsplit_once('/').unwrap();
            if let Some(held) = input.pointer_mut(above).and_then(Value::as_object_mut) {
                held.remove(name);
                judge(&input, place);
            }
        }
        assert!(accepted > 100 && refused > 400, "{accepted} {refused}");
    }

    #[test]
    fn a_member_marfa_does_not_read_is_left_out_wherever_it_sits() {
        let whole = every_member();
        let mut at = vec![String::new()];
        places(&whole, "", &mut at);
        let kept = validate_restored_type(&whole, &registry()).unwrap();
        let by_name = ["/fields", "/items_fields", "/tables", "/columns"];
        let mut places = 0;
        for place in at {
            let merges = place == "/merge_policy/fields";
            if merges || by_name.iter().any(|names| place.ends_with(names)) {
                continue;
            }
            let mut input = whole.clone();
            let Some(held) = input.pointer_mut(&place).and_then(Value::as_object_mut) else {
                continue;
            };
            held.insert("a_later_member".into(), json!({ "deep": [1] }));
            places += 1;
            let read = validate_restored_type(&input, &registry());
            assert_eq!(read.as_ref(), Ok(&kept), "{place}");
        }
        assert_eq!(places, 13);
    }

    #[test]
    fn a_table_or_column_no_address_can_name_is_refused() {
        for (name, at) in [
            ("Lines", "/tables/Lines"),
            ("a'b", "/tables/a'b"),
            ("", "/tables/"),
        ] {
            let input = json!({ "id": "user.t", "fields": {}, "tables": { name: {
                "columns": { "c": { "type": "string" } } } } });
            let issues = validate_restored_type(&input, &registry()).unwrap_err();
            assert_eq!(issues[0].field, at);
        }
        let input = json!({ "id": "user.t", "fields": {}, "tables": { "lines": {
            "columns": { "a')": { "type": "string" } } } } });
        let issues = validate_restored_type(&input, &registry()).unwrap_err();
        assert_eq!(issues[0].field, "/tables/lines/columns/a')");
    }
}
