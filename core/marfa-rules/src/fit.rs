//! Whether the values one declared field holds are ones another declared field takes.

use serde_json::{Map, Value, json};

use crate::validation::takes;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fit {
    Never,
    Some,
    Every,
}

pub fn fit(source: &Value, target: &Value) -> Fit {
    if source == target {
        return Fit::Every;
    }
    let (from, to) = (kind(source), kind(target));
    if from == "status" && to == "status" {
        return Fit::Every;
    }
    if let Some(words) = words(source) {
        return match refused_words(source, target).len() {
            0 => Fit::Every,
            all if all == words.len() => Fit::Never,
            _ => Fit::Some,
        };
    }
    if let Some(words) = self::words(target) {
        return if words.iter().any(|word| accepts(source, &json!(word))) {
            Fit::Some
        } else {
            Fit::Never
        };
    }
    match (from, to) {
        ("array", "array") => entries(source, target),
        ("string", "string") if currency(target) && !currency(source) => Fit::Some,
        ("url" | "email" | "date" | "datetime" | "thumbnail", "string") if !currency(target) => {
            Fit::Every
        }
        ("integer", "number") | ("date", "datetime") | ("thumbnail", "url") => Fit::Every,
        ("number", "integer") | ("datetime", "date") | ("url", "thumbnail") => Fit::Some,
        ("string", "url" | "email" | "date" | "datetime" | "thumbnail") if !currency(source) => {
            Fit::Some
        }
        _ if from == to => Fit::Every,
        _ => Fit::Never,
    }
}

/// The words `source` declares, for its value or for each entry of its list, that `target` refuses.
pub fn refused_words(source: &Value, target: &Value) -> Vec<String> {
    match (kind(source), kind(target)) {
        ("status", "status") => return Vec::new(),
        ("array", "array") => {
            return match (element(source), element(target)) {
                (Some(from), Some(to)) => refused_words(&from, &to),
                _ => Vec::new(),
            };
        }
        _ => {}
    }
    words(source)
        .into_iter()
        .flatten()
        .filter(|word| !accepts(target, &json!(word)))
        .map(str::to_string)
        .collect()
}

fn declared(definition: &Value) -> &str {
    definition
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

fn kind(definition: &Value) -> &str {
    match declared(definition) {
        "enum" | "status" if words(definition).is_none() => "string",
        kind => kind,
    }
}

fn currency(definition: &Value) -> bool {
    definition.get("format").and_then(Value::as_str) == Some("currency")
}

fn words(definition: &Value) -> Option<Vec<&str>> {
    let listed = |key: &str| definition.get(key).and_then(Value::as_array);
    let words: Vec<&str> = match declared(definition) {
        "enum" => listed("enum_values")?
            .iter()
            .filter_map(Value::as_str)
            .collect(),
        "status" => listed("status_values")?
            .iter()
            .filter_map(|entry| entry.get("value")?.as_str())
            .collect(),
        _ => return None,
    };
    (!words.is_empty()).then_some(words)
}

fn accepts(definition: &Value, value: &Value) -> bool {
    match (kind(definition), words(definition)) {
        ("status", Some(words)) => value.as_str().is_some_and(|word| words.contains(&word)),
        ("string", _) if !currency(definition) => value.is_string(),
        _ => takes(definition, value),
    }
}

fn element(list: &Value) -> Option<Value> {
    let items = list.get("items_type").and_then(Value::as_str)?;
    Some(json!({ "type": items, "enum_values": list.get("enum_values") }))
}

// An empty list fits every list, so a list is judged by its entries alone.
fn entries(source: &Value, target: &Value) -> Fit {
    let Some(to) = element(target) else {
        return Fit::Every;
    };
    let Some(from) = element(source) else {
        return Fit::Some;
    };
    let members = |list: &Value| list.get("items_fields").and_then(Value::as_object).cloned();
    match (kind(&from), kind(&to)) {
        ("object", "object") => match (members(source), members(target)) {
            (_, None) => Fit::Every,
            (None, Some(_)) => Fit::Some,
            (Some(from), Some(to)) => entry(&from, &to),
        },
        _ => fit(&from, &to),
    }
}

fn entry(source: &Map<String, Value>, target: &Map<String, Value>) -> Fit {
    let required = |member: &Value| member.get("required").and_then(Value::as_bool) == Some(true);
    // A write refuses an entry with no member, so an only member always stands.
    let stands = |member: &Value| required(member) || source.len() == 1;
    let mut held = Fit::Every;
    let mut carries = false;
    for (name, from) in source {
        let member = target.get(name).map_or(Fit::Never, |to| fit(from, to));
        carries |= member != Fit::Never;
        held = held.min(match member {
            Fit::Never if !required(from) => Fit::Some,
            member => member,
        });
    }
    for (name, _) in target.iter().filter(|(_, to)| required(to)) {
        held = held.min(match source.get(name) {
            None => Fit::Never,
            Some(from) if fit(from, &target[name]) == Fit::Never => Fit::Never,
            Some(from) if !stands(from) => Fit::Some,
            Some(_) => Fit::Every,
        });
    }
    if carries { held } else { Fit::Never }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn samples() -> Vec<Value> {
        let png = "data:image/png;base64,iVBORw0KGgo=";
        [
            json!("Buy milk"),
            json!("GBP"),
            json!("EUR"),
            json!("https://example.com/a"),
            json!(png),
            json!("a@example.com"),
            json!("2026-03-01"),
            json!("2026-03-02"),
            json!("2026-03-01T09:00:00Z"),
            json!("completed"),
            json!("confirmed"),
            json!(3),
            json!(2.5),
            json!(true),
            json!({ "a": 1 }),
            json!(["Buy milk"]),
            json!(["https://example.com/a"]),
            json!(["high"]),
            json!([3]),
            json!([{ "name": "A" }]),
            json!([{ "name": "A", "mail": "a@example.com" }]),
            json!([{ "name": "A", "mail": "none" }]),
            json!([{ "mail": "a@example.com" }]),
            json!([{ "other": 1 }]),
        ]
        .to_vec()
    }

    fn definitions() -> Vec<Value> {
        let list = |members: Value| json!({ "type": "array", "items_type": "object", "items_fields": members });
        vec![
            json!({ "type": "string" }),
            json!({ "type": "string", "format": "currency" }),
            json!({ "type": "url" }),
            json!({ "type": "email" }),
            json!({ "type": "date" }),
            json!({ "type": "datetime" }),
            json!({ "type": "thumbnail" }),
            json!({ "type": "number" }),
            json!({ "type": "integer" }),
            json!({ "type": "boolean" }),
            json!({ "type": "object" }),
            json!({ "type": "enum", "enum_values": ["completed", "confirmed"] }),
            json!({ "type": "enum", "enum_values": ["completed"] }),
            json!({ "type": "enum", "enum_values": ["GBP", "2026-03-01"] }),
            json!({ "type": "status", "status_values": [{ "value": "completed", "group": "completed" }] }),
            json!({ "type": "array", "items_type": "string" }),
            json!({ "type": "array", "items_type": "url" }),
            json!({ "type": "array", "items_type": "integer" }),
            json!({ "type": "array", "items_type": "enum", "enum_values": ["high"] }),
            json!({ "type": "array", "items_type": "object" }),
            list(json!({ "name": { "type": "string" }, "mail": { "type": "email" } })),
            list(
                json!({ "name": { "type": "string", "required": true }, "mail": { "type": "string" } }),
            ),
            list(json!({ "mail": { "type": "email", "required": true } })),
            list(json!({ "mail": { "type": "email" } })),
            list(json!({ "other": { "type": "integer" } })),
        ]
    }

    #[test]
    fn a_verdict_agrees_with_what_a_write_takes() {
        for source in definitions() {
            for target in definitions() {
                let held: Vec<Value> = samples()
                    .into_iter()
                    .filter(|value| accepts(&source, value))
                    .collect();
                let refused = held.iter().find(|value| !accepts(&target, value));
                let taken = held.iter().find(|value| accepts(&target, value));
                match fit(&source, &target) {
                    Fit::Every => assert_eq!(refused, None, "{source} into {target}"),
                    Fit::Never => assert_eq!(taken, None, "{source} into {target}"),
                    Fit::Some => assert!(
                        refused.is_some() && taken.is_some(),
                        "{source} into {target}: {refused:?} {taken:?}"
                    ),
                }
            }
        }
    }

    #[test]
    fn a_status_fits_a_status_whatever_words_each_declares() {
        let status = |word: &str| json!({ "type": "status", "status_values": [{ "value": word, "group": "completed" }] });
        assert_eq!(fit(&status("merged"), &status("completed")), Fit::Every);
    }

    #[test]
    fn a_length_is_left_to_each_value() {
        let title = json!({ "type": "string", "max_length": 3 });
        let word = json!({ "type": "enum", "enum_values": ["high"] });
        for source in [json!({ "type": "string" }), word] {
            assert_eq!(fit(&source, &title), Fit::Every);
        }
    }
}
