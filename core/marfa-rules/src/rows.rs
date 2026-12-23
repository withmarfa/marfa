//! Shared grammar and limits for table row batches.

use serde_json::{Map, Value};

use crate::fingerprint::{self, Digest};
use crate::integers;
use crate::pointer::pointer;

pub const MAX_OPERATIONS: usize = 1000;
/// The most bytes a row's values hold, written as JSON.
pub const MAX_ROW_BYTES: usize = 65_536;

const OP_MEMBERS: [&str; 6] = ["op", "id", "values", "expect", "version", "fingerprint"];
/// The largest row version, which a JSON number carries exactly.
pub const MAX_VERSION: i64 = 9_007_199_254_740_991;

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    Put {
        id: Option<String>,
        values: Map<String, Value>,
        read: Option<Read>,
    },
    Patch {
        id: String,
        values: Map<String, Value>,
        expect: Option<Map<String, Value>>,
        read: Option<Read>,
    },
    Delete {
        id: String,
        expect: Option<Map<String, Value>>,
        read: Option<Read>,
    },
}

/// The row an operation's writer read: its `version`, `0` for a `put` of a row read as absent, and the `fingerprint` read with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Read {
    pub version: i64,
    pub fingerprint: Option<Digest>,
}

/// A batch refusal has no operation index and names the `operations` path.
#[derive(Clone, Debug, PartialEq)]
pub struct Refused {
    pub operation: Option<usize>,
    pub path: String,
    pub message: String,
}

impl Refused {
    fn batch(message: impl Into<String>) -> Self {
        Refused {
            operation: None,
            path: "/operations".into(),
            message: message.into(),
        }
    }

    /// `member` is the pointer, from operation `index`, to the part at fault: empty for the operation.
    pub fn at(index: usize, member: &str, message: impl Into<String>) -> Self {
        Refused {
            operation: Some(index),
            path: format!("/operations/{index}{member}"),
            message: message.into(),
        }
    }

    pub fn sentence(&self) -> String {
        format!("{}: {}", crate::pointer::dotted(&self.path), self.message)
    }
}

fn row_id(index: usize, value: Option<&Value>, required: bool) -> Result<Option<String>, Refused> {
    match value {
        None if required => Err(Refused::at(
            index,
            "/id",
            "This operation names the row by id.",
        )),
        None => Ok(None),
        Some(Value::String(id)) if crate::validation::id("id", id).is_ok() => Ok(Some(id.clone())),
        Some(_) => Err(Refused::at(
            index,
            "/id",
            "A row id is a UUIDv7 in lowercase.",
        )),
    }
}

fn values_of(index: usize, value: Option<&Value>) -> Result<Map<String, Value>, Refused> {
    match value {
        Some(Value::Object(values)) => Ok(values.clone()),
        _ => Err(Refused::at(
            index,
            "/values",
            "values is an object keyed by column.",
        )),
    }
}

/// The values the writer last read, which the row must still hold for the operation to land.
fn expect_of(index: usize, value: Option<&Value>) -> Result<Option<Map<String, Value>>, Refused> {
    match value {
        None => Ok(None),
        Some(Value::Object(expect)) => Ok(Some(expect.clone())),
        Some(_) => Err(Refused::at(
            index,
            "/expect",
            "expect is an object keyed by column.",
        )),
    }
}

fn read_of(index: usize, entry: &Map<String, Value>, put: bool) -> Result<Option<Read>, Refused> {
    let least = i64::from(!put);
    let version = match entry.get("version") {
        None => None,
        Some(value) => Some(
            value
                .as_i64()
                .filter(|version| (least..=MAX_VERSION).contains(version))
                .ok_or_else(|| {
                    let message = if put {
                        format!("version is 0 for a row read as absent, or a whole number from 1 to {MAX_VERSION}.")
                    } else {
                        format!("version is a whole number from 1 to {MAX_VERSION}.")
                    };
                    Refused::at(index, "/version", message)
                })?,
        ),
    };
    let fingerprint = match entry.get("fingerprint") {
        None => None,
        Some(value) => Some(value.as_str().and_then(fingerprint::parse).ok_or_else(|| {
            Refused::at(
                index,
                "/fingerprint",
                "fingerprint is the scheme number 1, a colon and 64 lowercase hexadecimal digits.",
            )
        })?),
    };
    match (version, fingerprint) {
        (None, Some(_)) | (Some(0), Some(_)) => Err(Refused::at(
            index,
            "/fingerprint",
            "fingerprint names the content of a row version of 1 or more beside it.",
        )),
        (None, None) => Ok(None),
        (Some(version), fingerprint) => Ok(Some(Read {
            version,
            fingerprint,
        })),
    }
}

pub fn operations(sent: Option<&Value>, most: usize) -> Result<Vec<Op>, Refused> {
    let Some(Value::Array(sent)) = sent else {
        return Err(Refused::batch("operations is a list of operations."));
    };
    batch(sent, most)
}

pub fn batch(sent: &[Value], most: usize) -> Result<Vec<Op>, Refused> {
    if sent.is_empty() {
        return Err(Refused::batch("operations names at least one operation."));
    }
    if sent.len() > most {
        return Err(Refused::batch(format!(
            "A batch holds at most {most} operations; this holds {}.",
            sent.len()
        )));
    }
    sent.iter()
        .enumerate()
        .map(|(index, entry)| {
            let Value::Object(entry) = entry else {
                return Err(Refused::batch("Each operation is an object."));
            };
            if let Some(unknown) = entry.keys().find(|key| !OP_MEMBERS.contains(&key.as_str())) {
                return Err(Refused::at(
                    index,
                    &pointer([unknown]),
                    "An operation names op, id, values, expect, version and fingerprint.",
                ));
            }
            match entry.get("op").and_then(Value::as_str) {
                Some("put") if entry.contains_key("expect") => Err(Refused::at(
                    index,
                    "/expect",
                    "A put names no expect; a patch that names every column can.",
                )),
                Some("put") => Ok(Op::Put {
                    id: row_id(index, entry.get("id"), false)?,
                    values: values_of(index, entry.get("values"))?,
                    read: read_of(index, entry, true)?,
                }),
                Some("patch") => Ok(Op::Patch {
                    id: row_id(index, entry.get("id"), true)?.unwrap_or_default(),
                    values: values_of(index, entry.get("values"))?,
                    expect: expect_of(index, entry.get("expect"))?,
                    read: read_of(index, entry, false)?,
                }),
                Some("delete") if entry.contains_key("values") => {
                    Err(Refused::at(index, "/values", "A delete sends no values."))
                }
                Some("delete") => Ok(Op::Delete {
                    id: row_id(index, entry.get("id"), true)?.unwrap_or_default(),
                    expect: expect_of(index, entry.get("expect"))?,
                    read: read_of(index, entry, false)?,
                }),
                _ => Err(Refused::at(index, "/op", "op is put, patch or delete.")),
            }
        })
        .collect()
}

/// The first whole number a float would change in an operation's `values` or `expect`, read as written in `text`, with the batch at `root`.
pub fn refuse_inexact_text(text: &str, root: &[&str]) -> Result<(), Refused> {
    match integers::inexact_entry_under(text, root, "operations", &["values", "expect"]) {
        Some((index, bag, error)) => Err(match error.fields.into_iter().next() {
            Some(field) => Refused {
                operation: Some(index),
                path: field.path,
                message: field.message,
            },
            None => Refused::at(index, &pointer([bag]), error.message),
        }),
        None => Ok(()),
    }
}

pub fn refuse_inexact_values(index: usize, values: &Map<String, Value>) -> Result<(), Refused> {
    integers::refuse_in_value(values).map_err(|error| match error.fields.into_iter().next() {
        Some(field) => Refused::at(index, &format!("/values{}", field.path), field.message),
        None => Refused::at(index, "/values", error.message),
    })
}

pub const MAX_CHOSEN_COLUMNS: usize = crate::schema::MAX_COLUMNS_PER_TABLE;

/// The columns a read names, each once in the order first named, or the sentence that says what is wrong.
pub fn chosen_columns(
    named: &[String],
    declared: impl Fn(&str) -> bool,
) -> Result<Vec<String>, String> {
    if named.is_empty() {
        return Err("columns names at least one column.".into());
    }
    if named.len() > MAX_CHOSEN_COLUMNS {
        return Err(format!(
            "columns holds at most {MAX_CHOSEN_COLUMNS} entries; this holds {}.",
            named.len()
        ));
    }
    let mut chosen: Vec<String> = Vec::new();
    for name in named {
        if name.is_empty() {
            return Err("columns holds an empty entry.".into());
        }
        if !declared(name) {
            return Err(format!(
                "columns names \"{name}\", which the table does not declare."
            ));
        }
        if !chosen.contains(name) {
            chosen.push(name.clone());
        }
    }
    Ok(chosen)
}

pub fn printed_len(values: &Map<String, Value>) -> usize {
    serde_json::to_string(values).map_or(0, |text| text.len())
}

pub fn refuse_wide(index: usize, values: &Map<String, Value>) -> Result<(), Refused> {
    let bytes = printed_len(values);
    if bytes > MAX_ROW_BYTES {
        return Err(Refused::at(
            index,
            "/values",
            format!(
                "A row holds at most {MAX_ROW_BYTES} bytes of values as JSON; this operation leaves {bytes}. Keep a long text in a file item and name that item in an item column of the row."
            ),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ID: &str = "01a1b75e-2d9d-775a-930a-6b3d1207edae";

    #[test]
    fn a_batch_is_read_into_its_three_operations_and_a_fault_names_where_it_is() {
        let sent = json!([
            { "op": "put", "values": { "a": 1 } },
            { "op": "patch", "id": ID, "values": {} },
            { "op": "delete", "id": ID },
        ]);
        let ops = operations(Some(&sent), MAX_OPERATIONS).unwrap();
        assert!(matches!(&ops[0], Op::Put { id: None, .. }));
        assert!(matches!(&ops[2], Op::Delete { .. }));
        let many = json!(vec![json!({ "op": "delete", "id": ID }); 3]);
        for (sent, path) in [
            (None, "/operations"),
            (Some(json!([])), "/operations"),
            (Some(many), "/operations"),
            (Some(json!(["put"])), "/operations"),
            (Some(json!([{ "op": "move" }])), "/operations/0/op"),
            (
                Some(json!([{ "op": "patch", "values": {} }])),
                "/operations/0/id",
            ),
            (
                Some(json!([{ "op": "put", "id": 7, "values": {} }])),
                "/operations/0/id",
            ),
            (Some(json!([{ "op": "put" }])), "/operations/0/values"),
            (
                Some(json!([{ "op": "put", "values": {}, "x": 1 }])),
                "/operations/0/x",
            ),
            (
                Some(json!([{ "op": "delete", "id": ID, "values": {} }])),
                "/operations/0/values",
            ),
        ] {
            let refused = operations(sent.as_ref(), 2).unwrap_err();
            assert_eq!(refused.path, path, "{refused:?}");
            assert_eq!(refused.operation.is_none(), path == "/operations");
        }
    }

    #[test]
    fn expect_is_read_on_a_patch_and_a_delete_and_refused_on_a_put_or_as_anything_but_an_object() {
        let sent = json!([
            { "op": "patch", "id": ID, "values": { "a": 2 }, "expect": { "a": 1 } },
            { "op": "delete", "id": ID, "expect": { "a": null } },
            { "op": "delete", "id": ID },
        ]);
        let ops = operations(Some(&sent), MAX_OPERATIONS).unwrap();
        let read = |op: &Op| match op {
            Op::Patch { expect, .. } | Op::Delete { expect, .. } => expect.clone(),

            Op::Put { .. } => None,
        };
        assert_eq!(
            read(&ops[0]),
            Some(json!({ "a": 1 }).as_object().unwrap().clone())
        );
        assert_eq!(
            read(&ops[1]),
            Some(json!({ "a": null }).as_object().unwrap().clone())
        );
        assert_eq!(read(&ops[2]), None);
        for sent in [
            json!([{ "op": "put", "values": {}, "expect": {} }]),
            json!([{ "op": "put", "id": ID, "values": {}, "expect": { "a": 1 } }]),
            json!([{ "op": "patch", "id": ID, "values": {}, "expect": null }]),
            json!([{ "op": "delete", "id": ID, "expect": ["a"] }]),
        ] {
            let refused = operations(Some(&sent), MAX_OPERATIONS).unwrap_err();
            assert_eq!(refused.path, "/operations/0/expect", "{sent}");
        }
    }

    #[test]
    fn each_operation_names_the_row_it_read_by_version_and_fingerprint() {
        let print = format!("1:{}", "ab".repeat(32));
        let sent = json!([
            { "op": "delete", "id": ID, "version": 7, "fingerprint": print },
            { "op": "delete", "id": ID },
            { "op": "put", "values": {}, "version": 0 },
            { "op": "patch", "id": ID, "values": {}, "version": 3 },
        ]);
        let ops = operations(Some(&sent), MAX_OPERATIONS).unwrap();
        let read = |op: &Op| match op {
            Op::Put { read, .. } | Op::Patch { read, .. } | Op::Delete { read, .. } => *read,
        };
        assert_eq!(
            read(&ops[0]),
            Some(Read {
                version: 7,
                fingerprint: Some([0xab; 32]),
            })
        );
        assert_eq!(read(&ops[1]), None);
        assert_eq!(read(&ops[2]).map(|read| read.version), Some(0));
        assert_eq!(read(&ops[3]).map(|read| read.version), Some(3));
        for (sent, member) in [
            (json!({ "op": "delete", "id": ID, "version": 0 }), "version"),
            (
                json!({ "op": "patch", "id": ID, "values": {}, "version": 0 }),
                "version",
            ),
            (
                json!({ "op": "delete", "id": ID, "version": "7" }),
                "version",
            ),
            (
                json!({ "op": "delete", "id": ID, "version": 1.5 }),
                "version",
            ),
            (
                json!({ "op": "delete", "id": ID, "version": null }),
                "version",
            ),
            (
                json!({ "op": "put", "values": {}, "version": -1 }),
                "version",
            ),
            (
                json!({ "op": "delete", "id": ID, "version": MAX_VERSION + 1 }),
                "version",
            ),
            (
                json!({ "op": "delete", "id": ID, "fingerprint": print }),
                "fingerprint",
            ),
            (
                json!({ "op": "put", "values": {}, "version": 0, "fingerprint": print }),
                "fingerprint",
            ),
            (
                json!({ "op": "patch", "id": ID, "values": {}, "version": 2, "fingerprint": "2:00" }),
                "fingerprint",
            ),
        ] {
            let refused = operations(Some(&json!([sent])), MAX_OPERATIONS).unwrap_err();
            assert_eq!(refused.path, format!("/operations/0/{member}"), "{sent}");
        }
    }

    #[test]
    fn a_row_is_wide_by_the_bytes_of_its_values_as_compact_json() {
        let mut values = Map::new();
        values.insert("a".into(), json!("x".repeat(MAX_ROW_BYTES - 8)));
        assert_eq!(printed_len(&values), MAX_ROW_BYTES);
        refuse_wide(3, &values).unwrap();
        values.insert("a".into(), json!("x".repeat(MAX_ROW_BYTES - 7)));
        let refused = refuse_wide(3, &values).unwrap_err();
        assert_eq!(refused.path, "/operations/3/values");
        assert!(refused.message.contains("leaves 65537"), "{refused:?}");
        assert!(
            refused.message.contains("file item") && refused.message.contains("item column"),
            "{refused:?}"
        );
    }

    #[test]
    fn a_list_of_columns_is_taken_once_each_and_refused_when_empty_unknown_or_long() {
        let named = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let declared = |name: &str| matches!(name, "a" | "b");
        assert_eq!(
            chosen_columns(&named(&["b", "a", "b"]), declared).unwrap(),
            vec!["b", "a"]
        );
        for refused in [
            named(&[]),
            named(&["a", "", "b"]),
            named(&["a", "c"]),
            vec!["a".to_string(); MAX_CHOSEN_COLUMNS + 1],
        ] {
            assert!(chosen_columns(&refused, declared).is_err(), "{refused:?}");
        }
        assert!(chosen_columns(&vec!["a".to_string(); MAX_CHOSEN_COLUMNS], declared).is_ok());
    }

    #[test]
    fn the_written_digits_of_a_batch_are_judged_in_the_values_of_each_operation_where_it_sits() {
        let batch = r#"{"operations":[{"op":"put","id":9007199254740993,"values":{"a":1}},{"op":"patch","values":{"a":{"b":[0,1500000000000000001]}}}]}"#;
        let refused = refuse_inexact_text(batch, &[]).unwrap_err();
        assert_eq!(refused.operation, Some(1));
        assert_eq!(refused.path, "/operations/1/values/a/b/1");

        let nested = format!(r#"{{"params":{{"arguments":{batch}}}}}"#);
        let refused = refuse_inexact_text(&nested, &["params", "arguments"]).unwrap_err();
        assert_eq!(refused.path, "/operations/1/values/a/b/1");
        assert!(refuse_inexact_text(&nested, &[]).is_ok());

        let kept = r#"{"operations":[{"op":"put","values":{"a":9007199254740992,"b":1.5,"c":"1500000000000000001"}}]}"#;
        assert!(refuse_inexact_text(kept, &[]).is_ok());
    }

    #[test]
    fn the_values_of_an_operation_already_parsed_are_judged_with_the_same_message() {
        let mut values = Map::new();
        values.insert("a".into(), json!([1_500_000_000_000_000_001_i64]));
        let refused = refuse_inexact_values(2, &values).unwrap_err();
        assert_eq!(refused.operation, Some(2));
        assert_eq!(refused.path, "/operations/2/values/a/0");
    }
}
