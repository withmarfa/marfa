//! What a reader makes of a file: a header row and records of cells.

use std::collections::HashMap;
use std::fmt;

use serde_json::Value;

use crate::read::MAX_HEADERS;

/// How an Excel workbook counts its dates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DateSystem {
    /// Serial 1 is 1900-01-01, and serial 60 is a 29 February 1900 that never existed.
    Year1900,
    /// Serial 0 is 1904-01-01.
    Year1904,
}

/// An Excel date, time or duration as the workbook stores it.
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
    /// A whole number written without a fraction or exponent, kept exactly as written.
    Integer(i128),
    /// A number with a fraction or exponent, or any number in a workbook.
    Float(f64),
    Bool(bool),
    Date(Serial),
    /// A list or an object from a JSON file.
    Json(Value),
    /// What a cell holds that cannot be a value, such as the error `#DIV/0!` of a workbook cell.
    Error(String),
    /// A workbook formula whose result the file never saved, with its text.
    UnsavedFormula(String),
}

/// Where a record sits in its file, as a person finds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Position {
    /// A line of a CSV, TSV or JSON Lines file, counting from 1.
    Line(u64),
    /// A row of a sheet, as the sheet numbers it.
    Row(u64),
    /// The place of an object in a JSON list, counting from 1.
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
    /// One cell for each header; a short record is padded with empty cells.
    pub(crate) cells: Vec<Cell>,
    /// How many cells past the last header hold something. Such a record is refused, because its data would be lost.
    pub(crate) overflow: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sheet {
    /// The sheet's name, for a workbook.
    pub(crate) name: Option<String>,
    pub(crate) headers: Vec<String>,
    pub(crate) records: Vec<Record>,
}

/// Whether a cell holds nothing: no value, or text of blanks only.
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
