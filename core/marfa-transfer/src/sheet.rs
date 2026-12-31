use std::collections::HashMap;
use std::sync::Arc;
use std::{fmt, io};

use marfa_rules::number;
use serde_json::Value;

use crate::read::MAX_HEADERS;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DateSystem {
    // Serial 1 is 1900-01-01, and serial 60 is a 29 February 1900 that never existed.
    Year1900,
    Year1904,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Serial {
    pub(crate) value: f64,
    pub(crate) system: DateSystem,
    pub(crate) duration: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Cell {
    Empty,
    Text(String),
    Integer(i128),
    Float(f64),
    // A number and its format's code, where the format shows it as other than its digits.
    Formatted(f64, Arc<str>),
    Bool(bool),
    Date(Serial),
    // Boxed, so that a cell of any other kind takes less than half the room.
    Json(Box<Value>),
    Error(String),
    UnsavedFormula(Arc<str>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Position {
    Line(u64),
    Row(u64),
    Record(u64),
}

impl fmt::Display for Position {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Position::Line(n) => write!(f, "line {n}"),
            Position::Row(n) => write!(f, "row {n}"),
            Position::Record(n) => write!(f, "record {n}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Record {
    pub(crate) position: Position,
    pub(crate) cells: Vec<Cell>,
    // How many cells past the last header hold something. Such a record is refused, because its data would be lost.
    pub(crate) overflow: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sheet {
    pub(crate) name: Option<String>,
    pub(crate) headers: Vec<String>,
    pub(crate) records: Vec<Record>,
}

pub(crate) const SHOWN: usize = 200;

// The longest reason or note about one record.
pub(crate) const NOTE: usize = 1000;

pub(crate) fn shown(text: &str) -> String {
    cut(text, SHOWN)
}

pub(crate) fn cut(text: &str, most: usize) -> String {
    // No text has more characters than bytes.
    if text.len() <= most {
        return text.to_string();
    }
    match text.char_indices().nth(most) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_string(),
    }
}

// A text that grew holds up to twice the room it needs. The least an allocation takes is not worth another.
pub(crate) fn fitted(mut text: String) -> String {
    const LEAST: usize = 16;
    if text.capacity() > text.len() + LEAST {
        text.shrink_to_fit();
    }
    text
}

// The bytes a text takes in JSON, beside its quotes.
pub(crate) fn written(text: &str) -> usize {
    text.bytes()
        .map(|byte| match byte {
            b'"' | b'\\' | b'\n' | b'\r' | b'\t' | 0x08 | 0x0c => 2,
            0..0x20 => 6,
            _ => 1,
        })
        .sum()
}

// A value as a preview shows it: a long text by its start, and a long list or object by the start of its JSON.
pub(crate) fn shown_value(value: &Value) -> Value {
    struct Start(Vec<u8>);
    impl io::Write for Start {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            // One character more than is shown, at four bytes each.
            let room = 4 * (SHOWN + 1) - self.0.len();
            let taken = bytes.len().min(room);
            self.0.extend_from_slice(&bytes[..taken]);
            Ok(taken)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    match value {
        Value::String(text) => Value::String(shown(text)),
        Value::Array(_) | Value::Object(_) => {
            let mut start = Start(Vec::new());
            let whole = number::write(value, &mut start).is_ok();
            let text = String::from_utf8_lossy(&start.0);
            if whole && text.chars().nth(SHOWN).is_none() {
                value.clone()
            } else {
                Value::String(shown(&text))
            }
        }
        other => other.clone(),
    }
}

// Names as a message lists them. A file has as many as it likes.
pub(crate) fn listed(names: impl IntoIterator<Item = impl AsRef<str>>) -> String {
    const ROOM: usize = 2000;
    let mut names = names.into_iter();
    let mut list = String::new();
    while let Some(name) = names.next() {
        if !list.is_empty() {
            list += ", ";
        }
        if list.len() > ROOM {
            return format!("{list}and {} more", names.count() + 1);
        }
        list += &format!("\"{}\"", shown(name.as_ref()));
    }
    list
}

pub(crate) fn is_blank(cell: &Cell) -> bool {
    match cell {
        Cell::Empty => true,
        Cell::Text(text) => text.trim().is_empty(),
        _ => false,
    }
}

pub(crate) fn check_headers(headers: &[String]) -> Result<(), crate::Refusal> {
    if headers.len() > MAX_HEADERS {
        return Err(crate::Refusal::TooManyColumns { limit: MAX_HEADERS });
    }
    let mut first = HashMap::with_capacity(headers.len());
    for (index, header) in headers.iter().enumerate() {
        if header.trim().is_empty() {
            return Err(crate::Refusal::EmptyHeader { column: index + 1 });
        }
        if let Some(first) = first.insert(header.as_str(), index) {
            return Err(crate::Refusal::RepeatedHeader {
                header: header.clone(),
                first: first + 1,
                second: index + 1,
            });
        }
    }
    Ok(())
}
