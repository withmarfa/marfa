use std::collections::HashMap;
use std::fmt;

use serde::Deserialize;
use serde::de::{self, Deserializer as _, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Number, Value};

use crate::error::Refusal;
use crate::read::{Budget, MAX_HEADERS, ReadOptions};
use crate::sheet::{Cell, Position, Record, Sheet, check_headers, shown};

// A JSON value that refuses an object naming a key twice, which a plain parse would settle by keeping the last.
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
                items.shrink_to_fit();
                Ok(Strict(Value::Array(items)))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Strict, A::Error> {
                let mut object = Map::new();
                while let Some((key, Strict(value))) = map.next_entry::<String, Strict>()? {
                    if object.contains_key(&key) {
                        return Err(de::Error::custom(format!(
                            "the key \"{}\" appears twice in one object",
                            shown(&key)
                        )));
                    }
                    object.insert(key, value);
                }
                // A map made whole has no room to spare, where one that grew has up to twice what it needs.
                Ok(Strict(Value::Object(object.into_iter().collect())))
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

// How many values a JSON text holds, at least one: each but the outermost follows a bracket or a comma.
pub(crate) fn values_in(text: &str) -> usize {
    let mut quoted = false;
    let mut escaped = false;
    1 + text
        .bytes()
        .filter(|byte| {
            if quoted {
                quoted = escaped || *byte != b'"';
                escaped = !escaped && *byte == b'\\';
                return false;
            }
            quoted = *byte == b'"';
            matches!(byte, b'[' | b'{' | b',')
        })
        .count()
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
        other => Cell::Json(Box::new(other)),
    }
}

struct Rows<'a> {
    options: &'a ReadOptions,
    budget: Budget,
    headers: Vec<String>,
    columns: HashMap<String, usize>,
    rows: Vec<(Position, Vec<(usize, Cell)>)>,
    count: usize,
    too_wide: bool,
    not_an_object: Option<Refusal>,
}

impl<'a> Rows<'a> {
    fn new(options: &'a ReadOptions) -> Rows<'a> {
        Rows {
            options,
            budget: Budget::new(options),
            headers: Vec::new(),
            columns: HashMap::new(),
            rows: Vec::new(),
            count: 0,
            too_wide: false,
            not_an_object: None,
        }
    }

    // Past a limit a record is only counted, so the refusal waits for the whole file to read as it always did and the memory held stays within the limit.
    fn push(&mut self, position: Position, object: Map<String, Value>) {
        self.count += 1;
        if self.count > self.options.limits.max_records || self.too_wide {
            self.rows = Vec::new();
            return;
        }
        let mut row = Vec::with_capacity(object.len());
        for (key, value) in object {
            let at = match self.columns.get(&key) {
                Some(at) => *at,
                None if self.headers.len() == MAX_HEADERS => {
                    self.too_wide = true;
                    self.rows = Vec::new();
                    return;
                }
                None => {
                    let at = self.headers.len();
                    self.headers.push(key.clone());
                    self.columns.insert(key, at);
                    at
                }
            };
            row.push((at, cell(value)));
        }
        self.rows.push((position, row));
    }

    fn not_an_object(&mut self, position: Position) {
        self.not_an_object.get_or_insert_with(|| {
            Refusal::NotRecords(format!("The {position} is not an object."))
        });
    }

    fn finish(mut self) -> Result<Sheet, Refusal> {
        if let Some(refusal) = self.not_an_object {
            return Err(refusal);
        }
        if self.count > self.options.limits.max_records {
            return Err(Refusal::TooManyRecords {
                limit: self.options.limits.max_records,
            });
        }
        if self.too_wide {
            return Err(Refusal::TooManyColumns { limit: MAX_HEADERS });
        }
        let width = self.headers.len();
        let cells = self.count.checked_mul(width).ok_or(Refusal::TooManyCells {
            limit: self.options.limits.max_cells,
        })?;
        self.budget.cells(cells)?;
        check_headers(&self.headers)?;
        let records = self
            .rows
            .into_iter()
            .map(|(position, row)| {
                let mut cells = vec![Cell::Empty; width];
                for (at, cell) in row {
                    cells[at] = cell;
                }
                Record {
                    position,
                    cells,
                    overflow: 0,
                }
            })
            .collect();
        Ok(Sheet {
            name: None,
            headers: self.headers,
            records,
        })
    }
}

struct Entries<'r, 'a>(&'r mut Rows<'a>);

impl<'de> Visitor<'de> for Entries<'_, '_> {
    type Value = ();
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a list")
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        let mut index = 0_u64;
        while let Some(Strict(entry)) = seq.next_element()? {
            self.0.budget.running().map_err(de::Error::custom)?;
            index += 1;
            let position = Position::Record(index);
            match entry {
                Value::Object(object) if self.0.not_an_object.is_none() => {
                    self.0.push(position, object);
                }
                Value::Object(_) => {}
                _ => self.0.not_an_object(position),
            }
        }
        Ok(())
    }
}

pub(super) fn read_array(text: &str, options: &ReadOptions) -> Result<Sheet, Refusal> {
    let malformed =
        |error: String| Refusal::Malformed(format!("The file is not valid JSON: {error}."));
    if !text.trim_start().starts_with('[') {
        parse::<Strict>(text).map_err(malformed)?;
        return Err(Refusal::NotRecords(
            "This file holds one value that is not a list. Wrap the objects in [ ].".into(),
        ));
    }
    let mut rows = Rows::new(options);
    let mut reader = serde_json::Deserializer::from_str(text);
    let read = reader
        .deserialize_seq(Entries(&mut rows))
        .and_then(|()| reader.end());
    rows.budget.running()?;
    read.map_err(|error| malformed(error.to_string()))?;
    if rows.count == 0 && rows.not_an_object.is_none() {
        return Err(Refusal::NotRecords("The list is empty.".into()));
    }
    rows.finish()
}

pub(super) fn read_lines(text: &str, options: &ReadOptions) -> Result<Sheet, Refusal> {
    let mut rows = Rows::new(options);
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        rows.budget.running()?;
        let position = Position::Line(index as u64 + 1);
        let Strict(value) = parse(line).map_err(|error| Refusal::at(position, error))?;
        match value {
            Value::Object(object) => rows.push(position, object),
            _ => {
                return Err(Refusal::NotRecords(format!(
                    "The {position} is not an object."
                )));
            }
        }
        if rows.count > options.limits.max_records {
            break;
        }
    }
    if rows.count == 0 {
        return Err(Refusal::NotRecords("The file holds no records.".into()));
    }
    rows.finish()
}
