//! Files of a table's rows or of items, written in the forms an import reads back as the same data.

use marfa_rules::number;
use serde_json::{Map, Value};

use crate::error::Refusal;
use crate::read::Format;
use crate::target::{ID, TAGS};

/// Writes rows or items one at a time, so a large export is never held whole.
pub struct Exporter {
    format: Format,
    /// The columns or fields, in the order they are written after the id.
    names: Vec<String>,
    items: bool,
    bom: bool,
    started: bool,
    written: u64,
}

fn thumbnail(definition: &Value) -> bool {
    definition.get("type").and_then(Value::as_str) == Some("thumbnail")
}

impl Exporter {
    /// For the rows of a table with these columns. Each row is written with its id first.
    pub fn rows(format: Format, columns: &Map<String, Value>) -> Result<Exporter, Refusal> {
        Exporter::new(format, columns, false)
    }

    /// For items of a type with these fields, each written with its id first and its tags last.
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
            .any(|name| name == ID || (items && name == TAGS))
        {
            return Err(Refusal::Export(format!(
                "A column named \"{ID}\"{} would collide with the {}. Rename it before exporting.",
                if items { " or \"tags\"" } else { "" },
                if items { "id or tags" } else { "row's id" }
            )));
        }
        Ok(Exporter {
            format,
            names,
            items,
            bom: false,
            started: false,
            written: 0,
        })
    }

    /// Starts a delimited file with a UTF-8 byte order mark, which Excel needs to read accents. An import reads past it.
    pub fn with_byte_order_mark(mut self) -> Exporter {
        self.bom = true;
        self
    }

    fn headers(&self) -> Vec<&str> {
        let mut headers = vec![ID];
        headers.extend(self.names.iter().map(String::as_str));
        if self.items {
            headers.push(TAGS);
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

    /// An item, with its properties and tags.
    pub fn item(
        &mut self,
        id: &str,
        properties: &Map<String, Value>,
        tags: &[String],
    ) -> Result<Vec<u8>, Refusal> {
        self.record(id, properties, Some(tags))
    }

    fn record(
        &mut self,
        id: &str,
        values: &Map<String, Value>,
        tags: Option<&[String]>,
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
            cells.extend(
                self.names
                    .iter()
                    .map(|name| values.get(name).map_or_else(String::new, cell_text)),
            );
            if let Some(tags) = tags {
                cells.push(if tags.is_empty() {
                    String::new()
                } else {
                    number::json(&Value::from(tags.to_vec()))
                });
            }
            return self.line(&cells);
        }
        let mut object = Map::new();
        object.insert(ID.into(), Value::String(id.into()));
        for name in &self.names {
            if let Some(value) = values.get(name).filter(|value| !value.is_null()) {
                object.insert(name.clone(), value.clone());
            }
        }
        if let Some(tags) = tags {
            object.insert(TAGS.into(), Value::from(tags.to_vec()));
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
