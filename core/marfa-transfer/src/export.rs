//! Files of a table's rows or of items, written in the forms an import reads back as the same data.

use marfa_rules::number;
use serde_json::{Map, Value};

use crate::error::Refusal;
use crate::read::Format;
use crate::target::{ID, OCCURRED_AT, TAGS};

/// Writes rows or items one at a time, so a large export is never held whole.
pub struct Exporter {
    format: Format,
    /// The columns or fields, in the order they are written after the id.
    names: Vec<String>,
    items: bool,
    bom: bool,
    started: bool,
    guard: bool,
    written: u64,
    formula_cells: u64,
    guarded: u64,
}

/// What an export wrote, and the cells a spreadsheet would read as formulas.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Written {
    pub records: u64,
    /// Text values that start with `=`, `+`, `-`, `@`, a tab or a carriage return, which a spreadsheet may run as a formula when it opens the file.
    pub formula_cells: u64,
    /// The cells the formula guard changed, by putting `'` in front of them.
    pub guarded: u64,
}

/// Whether a spreadsheet may read a text value as a formula.
fn formula_like(text: &str) -> bool {
    text.starts_with(['=', '+', '-', '@', '\t', '\r'])
}

fn thumbnail(definition: &Value) -> bool {
    definition.get("type").and_then(Value::as_str) == Some("thumbnail")
}

impl Exporter {
    /// For the rows of a table with these columns. Each row is written with its id first.
    pub fn rows(format: Format, columns: &Map<String, Value>) -> Result<Exporter, Refusal> {
        Exporter::new(format, columns, false)
    }

    /// For items of a type with these fields, each written with its id first, then its tags and its own time.
    pub fn items(format: Format, fields: &Map<String, Value>) -> Result<Exporter, Refusal> {
        Exporter::new(format, fields, true)
    }

    fn new(format: Format, members: &Map<String, Value>, items: bool) -> Result<Exporter, Refusal> {
        if format == Format::Xlsx {
            return Err(Refusal::Export(
                "A workbook cannot be written. Export CSV, TSV, JSON or JSON Lines; a spreadsheet opens a CSV.".into(),
            ));
        }
        let names: Vec<String> = members
            .iter()
            .filter(|(_, definition)| !thumbnail(definition))
            .map(|(name, _)| name.clone())
            .collect();
        if names
            .iter()
            .any(|name| name == ID || (items && (name == TAGS || name == OCCURRED_AT)))
        {
            return Err(Refusal::Export(format!(
                "A column named \"{ID}\"{} would collide with the {}. Rename it before exporting.",
                if items {
                    ", \"tags\" or \"occurred_at\""
                } else {
                    ""
                },
                if items {
                    "id, tags or own time"
                } else {
                    "row's id"
                }
            )));
        }
        Ok(Exporter {
            format,
            names,
            items,
            bom: false,
            started: false,
            guard: false,
            written: 0,
            formula_cells: 0,
            guarded: 0,
        })
    }

    /// Puts `'` in front of each text cell a spreadsheet may run as a formula, in CSV and TSV only. An import reads the guarded text as it stands.
    pub fn with_formula_guard(mut self) -> Result<Exporter, Refusal> {
        if self.delimiter().is_none() {
            return Err(Refusal::Export(
                "A formula guard is for CSV and TSV files, which a spreadsheet opens. JSON is written as it is.".into(),
            ));
        }
        self.guard = true;
        Ok(self)
    }

    /// What has been written so far.
    pub fn written(&self) -> Written {
        Written {
            records: self.written,
            formula_cells: self.formula_cells,
            guarded: self.guarded,
        }
    }

    /// Starts a delimited file with a UTF-8 byte order mark, which Excel needs to read accents. An import reads past it.
    pub fn with_byte_order_mark(mut self) -> Result<Exporter, Refusal> {
        if self.delimiter().is_none() {
            return Err(Refusal::Export(
                "A byte order mark is for CSV and TSV files, which a spreadsheet opens. JSON is written as it is.".into(),
            ));
        }
        self.bom = true;
        Ok(self)
    }

    fn headers(&self) -> Vec<&str> {
        let mut headers = vec![ID];
        headers.extend(self.names.iter().map(String::as_str));
        if self.items {
            headers.push(TAGS);
            headers.push(OCCURRED_AT);
        }
        headers
    }

    fn delimiter(&self) -> Option<u8> {
        match self.format {
            Format::Csv => Some(b','),
            Format::Tsv => Some(b'\t'),
            _ => None,
        }
    }

    fn line(&self, cells: &[String]) -> Result<Vec<u8>, Refusal> {
        let mut writer = csv::WriterBuilder::new()
            .delimiter(self.delimiter().unwrap_or(b','))
            .terminator(if self.format == Format::Csv {
                csv::Terminator::CRLF
            } else {
                csv::Terminator::Any(b'\n')
            })
            .from_writer(Vec::new());
        writer
            .write_record(cells)
            .map_err(|error| Refusal::Export(error.to_string()))?;
        writer
            .into_inner()
            .map_err(|error| Refusal::Export(error.to_string()))
    }

    /// What starts the file: the header row of a delimited file, or the opening of a JSON list. Call it once before the first record.
    pub fn start(&mut self) -> Result<Vec<u8>, Refusal> {
        self.started = true;
        match self.format {
            Format::Json => Ok(b"[".to_vec()),
            Format::JsonLines => Ok(Vec::new()),
            _ => {
                let cells: Vec<String> = self.headers().into_iter().map(str::to_string).collect();
                let mut bytes = if self.bom {
                    vec![0xEF, 0xBB, 0xBF]
                } else {
                    Vec::new()
                };
                bytes.extend(self.line(&cells)?);
                Ok(bytes)
            }
        }
    }

    /// A row of a table.
    pub fn row(&mut self, id: &str, values: &Map<String, Value>) -> Result<Vec<u8>, Refusal> {
        self.record(id, values, None)
    }

    /// An item, with its properties, its tags and its own time as Marfa answers it.
    pub fn item(
        &mut self,
        id: &str,
        properties: &Map<String, Value>,
        tags: &[String],
        occurred_at: &str,
    ) -> Result<Vec<u8>, Refusal> {
        self.record(id, properties, Some((tags, occurred_at)))
    }

    fn record(
        &mut self,
        id: &str,
        values: &Map<String, Value>,
        item: Option<(&[String], &str)>,
    ) -> Result<Vec<u8>, Refusal> {
        if !self.started {
            return Err(Refusal::Export(
                "Start the file before writing a record.".into(),
            ));
        }
        let first = self.written == 0;
        self.written += 1;
        if self.delimiter().is_some() {
            let mut cells = vec![id.to_string()];
            for name in &self.names {
                let Some(value) = values.get(name) else {
                    cells.push(String::new());
                    continue;
                };
                match value {
                    Value::String(text) if formula_like(text) => {
                        self.formula_cells += 1;
                        if self.guard {
                            self.guarded += 1;
                            cells.push(format!("'{text}"));
                        } else {
                            cells.push(text.clone());
                        }
                    }
                    other => cells.push(cell_text(other)),
                }
            }
            if let Some((tags, occurred_at)) = item {
                cells.push(if tags.is_empty() {
                    String::new()
                } else {
                    number::json(&Value::from(tags.to_vec()))
                });
                cells.push(occurred_at.to_string());
            }
            return self.line(&cells);
        }
        let mut object = Map::new();
        object.insert(ID.into(), Value::String(id.into()));
        for name in &self.names {
            if let Some(value) = values.get(name).filter(|value| !value.is_null()) {
                if value.as_str().is_some_and(formula_like) {
                    self.formula_cells += 1;
                }
                object.insert(name.clone(), value.clone());
            }
        }
        if let Some((tags, occurred_at)) = item {
            object.insert(TAGS.into(), Value::from(tags.to_vec()));
            object.insert(OCCURRED_AT.into(), Value::String(occurred_at.into()));
        }
        let text = number::object(&object);
        Ok(match self.format {
            Format::Json => format!("{}\n{text}", if first { "" } else { "," }).into_bytes(),
            _ => format!("{text}\n").into_bytes(),
        })
    }

    /// What ends the file.
    pub fn finish(&mut self) -> Vec<u8> {
        match self.format {
            Format::Json if self.written == 0 => b"]\n".to_vec(),
            Format::Json => b"\n]\n".to_vec(),
            _ => Vec::new(),
        }
    }
}

fn cell_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => number::json(other),
    }
}
