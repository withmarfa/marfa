//! JSON (a list of objects) and JSON Lines, with a repeated key in an object refused.

use std::collections::HashSet;
use std::fmt;

use serde::Deserialize;
use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};

use crate::error::Refusal;
use crate::read::{Budget, Limits, MAX_HEADERS};
use crate::sheet::{Cell, Position, Record, Sheet, check_headers};

/// A JSON value that refuses an object naming a key twice, which a plain parse would settle by keeping the last.
struct Strict(Value);

impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: de::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Reader;
        impl<'de> Visitor<'de> for Reader {
            type Value = Strict;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON value")
            }
            fn visit_bool<E>(self, v: bool) -> Result<Strict, E> {
                Ok(Strict(Value::Bool(v)))
            }
            fn visit_i64<E>(self, v: i64) -> Result<Strict, E> {
                Ok(Strict(Value::Number(v.into())))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Strict, E> {
                Ok(Strict(Value::Number(v.into())))
            }
            fn visit_f64<E>(self, v: f64) -> Result<Strict, E> {
                Ok(Strict(
                    Number::from_f64(v).map_or(Value::Null, Value::Number),
                ))
            }
            fn visit_str<E>(self, v: &str) -> Result<Strict, E> {
                Ok(Strict(Value::String(v.to_string())))
            }
            fn visit_string<E>(self, v: String) -> Result<Strict, E> {
                Ok(Strict(Value::String(v)))
            }
            fn visit_unit<E>(self) -> Result<Strict, E> {
                Ok(Strict(Value::Null))
            }
            fn visit_none<E>(self) -> Result<Strict, E> {
                Ok(Strict(Value::Null))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Strict, A::Error> {
                let mut items = Vec::new();
                while let Some(Strict(item)) = seq.next_element()? {
                    items.push(item);
                }
                Ok(Strict(Value::Array(items)))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Strict, A::Error> {
                let mut object = Map::new();
                while let Some((key, Strict(value))) = map.next_entry::<String, Strict>()? {
                    if object.contains_key(&key) {
                        return Err(de::Error::custom(format!(
                            "the key \"{key}\" appears twice in one object"
                        )));
                    }
                    object.insert(key, value);
                }
                Ok(Strict(Value::Object(object)))
            }
        }
        deserializer.deserialize_any(Reader)
    }
}

fn parse<T: de::DeserializeOwned>(text: &str) -> Result<T, String> {
    serde_json::from_str(text).map_err(|error| error.to_string())
}

pub(crate) fn parse_json(text: &str) -> Result<Value, String> {
    parse::<Strict>(text).map(|Strict(value)| value)
}

fn cell(value: Value) -> Cell {
    match value {
        Value::Null => Cell::Empty,
        Value::Bool(flag) => Cell::Bool(flag),
        Value::String(text) => Cell::Text(text),
        Value::Number(number) => match (number.as_i64(), number.as_u64()) {
            (Some(whole), _) => Cell::Integer(whole.into()),
            (_, Some(whole)) => Cell::Integer(whole.into()),
            _ => match number.as_f64() {
                Some(float) if float.fract() == 0.0 && float.abs() > 9_007_199_254_740_991.0 => {
                    Cell::Error("a whole number too large to keep its digits".into())
                }
                Some(float) => Cell::Float(float),
                None => Cell::Empty,
            },
        },
        other => Cell::Json(other),
    }
}

fn sheet(objects: Vec<(Position, Map<String, Value>)>, limits: &Limits) -> Result<Sheet, Refusal> {
    if objects.len() > limits.max_records {
        return Err(Refusal::TooManyRecords {
            limit: limits.max_records,
        });
    }
    let mut headers: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    for (_, object) in &objects {
        for key in object.keys() {
            if seen.insert(key.as_str()) {
                if headers.len() == MAX_HEADERS {
                    return Err(Refusal::TooManyColumns { limit: MAX_HEADERS });
                }
                headers.push(key.clone());
            }
        }
    }
    let cells = objects
        .len()
        .checked_mul(headers.len())
        .ok_or(Refusal::TooManyCells {
            limit: limits.max_cells,
        })?;
    Budget::new(limits).cells(cells)?;
    check_headers(&headers)?;
    let records = objects
        .into_iter()
        .map(|(position, mut object)| Record {
            position,
            cells: headers
                .iter()
                .map(|key| object.remove(key).map_or(Cell::Empty, cell))
                .collect(),
            overflow: 0,
        })
        .collect();
    Ok(Sheet {
        name: None,
        headers,
        records,
    })
}

pub(super) fn read_array(text: &str, limits: &Limits) -> Result<Sheet, Refusal> {
    let Strict(value) = parse(text)
        .map_err(|error| Refusal::Malformed(format!("The file is not valid JSON: {error}.")))?;
    let Value::Array(list) = value else {
        return Err(Refusal::NotRecords(
            "This file holds one value that is not a list. Wrap the objects in [ ].".into(),
        ));
    };
    if list.is_empty() {
        return Err(Refusal::NotRecords("The list is empty.".into()));
    }
    let mut objects = Vec::with_capacity(list.len());
    for (index, entry) in list.into_iter().enumerate() {
        let position = Position::Record(index as u64 + 1);
        match entry {
            Value::Object(object) => objects.push((position, object)),
            _ => {
                return Err(Refusal::NotRecords(format!(
                    "The {position} is not an object."
                )));
            }
        }
    }
    sheet(objects, limits)
}

pub(super) fn read_lines(text: &str, limits: &Limits) -> Result<Sheet, Refusal> {
    let mut objects = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let position = Position::Line(index as u64 + 1);
        let Strict(value) = parse(line).map_err(|error| Refusal::at(position, error))?;
        match value {
            Value::Object(object) => objects.push((position, object)),
            _ => {
                return Err(Refusal::NotRecords(format!(
                    "The {position} is not an object."
                )));
            }
        }
        if objects.len() > limits.max_records {
            break;
        }
    }
    if objects.is_empty() {
        return Err(Refusal::NotRecords("The file holds no records.".into()));
    }
    sheet(objects, limits)
}
