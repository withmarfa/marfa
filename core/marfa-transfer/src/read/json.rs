use std::cell::{Cell as Counter, RefCell};
use std::collections::{HashMap, HashSet};
use std::fmt;

use serde::de::{
    self, DeserializeSeed, Deserializer as _, IgnoredAny, MapAccess, SeqAccess, Visitor,
};
use serde_json::{Map, Number, Value};

use crate::error::Refusal;
use crate::read::{Budget, MAX_HEADERS, MAX_RECORD_VALUES, ReadOptions};
use crate::sheet::{Cell, Position, Record, Sheet, check_headers, shown};

// What one record of a file may still hold in its lists and objects, and the fields that did not fit.
struct Room {
    left: Counter<usize>,
    passed: Counter<bool>,
    over: RefCell<HashSet<String>>,
}

impl Room {
    fn new(values: usize) -> Room {
        Room {
            left: Counter::new(values),
            passed: Counter::new(false),
            over: RefCell::default(),
        }
    }
}

// Reads a JSON value, and refuses an object naming a key twice, which a plain parse would settle by keeping the last. Past its room it reads on and keeps nothing more.
#[derive(Clone, Copy)]
struct Strict<'a> {
    room: &'a Room,
    // Whether the value is a whole record, whose own fields are held to the columns a file may have.
    record: bool,
}

impl Strict<'_> {
    // Takes room for one more value, which is given back where there is none.
    fn takes(self) -> bool {
        let left = self.room.left.get().checked_sub(1);
        self.room.left.set(left.unwrap_or(0));
        left.is_some()
    }

    fn give_back(self) {
        self.room.left.set(self.room.left.get() + 1);
    }
}

impl<'de> DeserializeSeed<'de> for Strict<'_> {
    type Value = Value;

    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<Value, D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Strict<'_> {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value")
    }
    fn visit_bool<E>(self, v: bool) -> Result<Value, E> {
        Ok(Value::Bool(v))
    }
    fn visit_i64<E>(self, v: i64) -> Result<Value, E> {
        Ok(Value::Number(v.into()))
    }
    fn visit_u64<E>(self, v: u64) -> Result<Value, E> {
        Ok(Value::Number(v.into()))
    }
    fn visit_f64<E>(self, v: f64) -> Result<Value, E> {
        Ok(Number::from_f64(v).map_or(Value::Null, Value::Number))
    }
    fn visit_str<E>(self, v: &str) -> Result<Value, E> {
        Ok(Value::String(v.to_string()))
    }
    fn visit_string<E>(self, v: String) -> Result<Value, E> {
        Ok(Value::String(v))
    }
    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_none<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Value, A::Error> {
        let within = Strict {
            record: false,
            ..self
        };
        let mut items = Vec::new();
        while self.takes() {
            let Some(item) = seq.next_element_seed(within)? else {
                self.give_back();
                items.shrink_to_fit();
                return Ok(Value::Array(items));
            };
            items.push(item);
        }
        while seq.next_element::<IgnoredAny>()?.is_some() {
            self.room.passed.set(true);
        }
        Ok(Value::Array(items))
    }
    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let within = Strict {
            record: false,
            ..self
        };
        let mut object = Map::new();
        while if self.record {
            object.len() <= MAX_HEADERS
        } else {
            self.takes()
        } {
            let Some(key) = map.next_key::<String>()? else {
                if !self.record {
                    self.give_back();
                }
                break;
            };
            if object.contains_key(&key) {
                return Err(de::Error::custom(format!(
                    "the key \"{}\" appears twice in one object",
                    shown(&key)
                )));
            }
            let value = map.next_value_seed(within)?;
            if self.record && self.room.passed.replace(false) {
                self.room.over.borrow_mut().insert(key.clone());
            }
            object.insert(key, value);
        }
        while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {
            self.room.passed.set(true);
        }
        // A map made whole has no room to spare, where one that grew has up to twice what it needs.
        Ok(Value::Object(object.into_iter().collect()))
    }
}

fn parse(text: &str, seed: Strict<'_>) -> Result<Value, String> {
    let mut reader = serde_json::Deserializer::from_str(text);
    seed.deserialize(&mut reader)
        .and_then(|value| reader.end().map(|()| value))
        .map_err(|error| error.to_string())
}

pub(crate) fn parse_json(text: &str) -> Result<Value, String> {
    let room = Room::new(usize::MAX);
    parse(
        text,
        Strict {
            room: &room,
            record: false,
        },
    )
}

// How many values a JSON text holds, at least one: each but the outermost follows a bracket or a comma.
pub fn values_in(text: &[u8]) -> usize {
    let mut quoted = false;
    let mut escaped = false;
    1 + text
        .iter()
        .filter(|byte| {
            if quoted {
                quoted = escaped || **byte != b'"';
                escaped = !escaped && **byte == b'\\';
                return false;
            }
            quoted = **byte == b'"';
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
    fn push(&mut self, position: Position, object: Map<String, Value>, over: &HashSet<String>) {
        self.count += 1;
        if self.count > self.options.limits.max_records || self.too_wide {
            self.rows = Vec::new();
            return;
        }
        let mut row = Vec::with_capacity(object.len());
        for (key, value) in object {
            let cell = if over.contains(&key) {
                Cell::Error(format!(
                    "more than {MAX_RECORD_VALUES} values in lists and objects, with the rest of its record"
                ))
            } else {
                cell(value)
            };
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
            row.push((at, cell));
        }
        self.rows.push((position, row));
    }

    fn not_an_object(&mut self, position: Position) {
        self.not_an_object.get_or_insert_with(|| {
            Refusal::NotRecords(format!("The {position} is not an object."))
        });
    }

    // The file's values are counted with each record itself, which is no cell.
    fn check_values(&self, counted: usize) -> Result<(), Refusal> {
        let limit = self.options.limits.max_cells;
        if counted.saturating_sub(self.count) > limit {
            return Err(Refusal::TooManyValues { limit });
        }
        Ok(())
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
        loop {
            let room = Room::new(MAX_RECORD_VALUES);
            let seed = Strict {
                room: &room,
                record: true,
            };
            let Some(entry) = seq.next_element_seed(seed)? else {
                break;
            };
            self.0.budget.running().map_err(de::Error::custom)?;
            index += 1;
            let position = Position::Record(index);
            match entry {
                Value::Object(object) if self.0.not_an_object.is_none() => {
                    self.0.push(position, object, &room.over.borrow());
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
        let room = Room::new(MAX_RECORD_VALUES);
        let seed = Strict {
            room: &room,
            record: false,
        };
        parse(text, seed).map_err(malformed)?;
        return Err(Refusal::NotRecords(
            "This file holds one value that is not a list. Wrap the objects in [ ].".into(),
        ));
    }
    let mut rows = Rows::new(options);
    // Counted before it is read, with the list and as many records as a file may have.
    let counted = values_in(text.as_bytes()) - 1;
    let limits = &options.limits;
    if counted > limits.max_cells.saturating_add(limits.max_records) {
        return Err(Refusal::TooManyValues {
            limit: limits.max_cells,
        });
    }
    let mut reader = serde_json::Deserializer::from_str(text);
    let read = reader
        .deserialize_seq(Entries(&mut rows))
        .and_then(|()| reader.end());
    rows.budget.running()?;
    read.map_err(|error| malformed(error.to_string()))?;
    if rows.count == 0 && rows.not_an_object.is_none() {
        return Err(Refusal::NotRecords("The list is empty.".into()));
    }
    rows.check_values(counted)?;
    rows.finish()
}

pub(super) fn read_lines(text: &str, options: &ReadOptions) -> Result<Sheet, Refusal> {
    let mut rows = Rows::new(options);
    let mut counted = 0;
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        rows.budget.running()?;
        let position = Position::Line(index as u64 + 1);
        counted += values_in(line.as_bytes());
        rows.check_values(counted.saturating_sub(1))?;
        let room = Room::new(MAX_RECORD_VALUES);
        let seed = Strict {
            room: &room,
            record: true,
        };
        match parse(line, seed).map_err(|error| Refusal::at(position, error))? {
            Value::Object(object) => rows.push(position, object, &room.over.borrow()),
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
