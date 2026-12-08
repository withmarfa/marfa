//! Readers: a file's bytes to a [`Sheet`], refusing what it cannot read exactly.

mod delimited;
mod json;
mod xlsx;

use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::error::Refusal;
use crate::sheet::Sheet;

pub(crate) use json::parse_json;
pub use xlsx::sheet_names;

/// A file format an import reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Csv,
    Tsv,
    Json,
    JsonLines,
    Xlsx,
}

impl Format {
    /// The format a file name's extension names, in any case.
    pub fn from_extension(extension: &str) -> Option<Format> {
        match extension.to_ascii_lowercase().as_str() {
            "csv" => Some(Format::Csv),
            "tsv" => Some(Format::Tsv),
            "json" => Some(Format::Json),
            "jsonl" | "ndjson" => Some(Format::JsonLines),
            "xlsx" => Some(Format::Xlsx),
            _ => None,
        }
    }

    /// The format a word names: `csv`, `tsv`, `json`, `jsonl` or `xlsx`.
    pub fn from_name(name: &str) -> Option<Format> {
        match name.to_ascii_lowercase().as_str() {
            "csv" => Some(Format::Csv),
            "tsv" => Some(Format::Tsv),
            "json" => Some(Format::Json),
            "jsonl" => Some(Format::JsonLines),
            "xlsx" => Some(Format::Xlsx),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Format::Csv => "csv",
            Format::Tsv => "tsv",
            Format::Json => "json",
            Format::JsonLines => "jsonl",
            Format::Xlsx => "xlsx",
        }
    }
}

/// What an import may read. A file past any of these is refused before it is used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub max_file_bytes: u64,
    pub max_records: usize,
    /// What a workbook may inflate to, counted before a reader opens it.
    pub max_inflated_bytes: u64,
    pub max_parts: usize,
    /// Every cell of the file, the empty ones a short record is padded with included.
    pub max_cells: usize,
}

pub const MAX_CELLS: usize = 5_000_000;
/// The most columns a file may have: as many as a workbook sheet holds, column XFD.
pub const MAX_HEADERS: usize = 16_384;
pub const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_RECORDS: usize = 100_000;
pub const MAX_INFLATED_BYTES: u64 = 256 * 1024 * 1024;
pub const MAX_PARTS: usize = 10_000;

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_file_bytes: MAX_FILE_BYTES,
            max_records: MAX_RECORDS,
            max_inflated_bytes: MAX_INFLATED_BYTES,
            max_parts: MAX_PARTS,
            max_cells: MAX_CELLS,
        }
    }
}

pub(crate) struct Budget {
    cells: usize,
    bytes: u64,
    limits: Limits,
}

impl Budget {
    pub(crate) fn new(limits: &Limits) -> Budget {
        Budget {
            cells: limits.max_cells,
            bytes: limits.max_inflated_bytes,
            limits: *limits,
        }
    }

    pub(crate) fn cells(&mut self, count: usize) -> Result<(), Refusal> {
        self.cells = self.cells.checked_sub(count).ok_or(Refusal::TooManyCells {
            limit: self.limits.max_cells,
        })?;
        Ok(())
    }

    pub(crate) fn text(&mut self, bytes: usize) -> Result<(), Refusal> {
        self.bytes = self
            .bytes
            .checked_sub(bytes as u64)
            .ok_or(Refusal::TooMuchText {
                limit: self.limits.max_inflated_bytes,
            })?;
        Ok(())
    }
}

impl Limits {
    /// Refuses a file of this many bytes before it is read into memory.
    pub fn check_size(&self, bytes: u64) -> Result<(), Refusal> {
        if bytes > self.max_file_bytes {
            return Err(Refusal::FileTooLarge {
                bytes,
                limit: self.max_file_bytes,
            });
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Default)]
pub struct ReadOptions {
    /// The text encoding of a CSV, TSV, JSON or JSON Lines file; UTF-8 when unnamed.
    pub encoding: Option<String>,
    /// The sheet of a workbook with several.
    pub sheet: Option<String>,
    pub limits: Limits,
}

/// Reads a file. A reader that panics on a hostile file is caught and the file refused.
pub fn read(bytes: &[u8], format: Format, options: &ReadOptions) -> Result<Sheet, Refusal> {
    options.limits.check_size(bytes.len() as u64)?;
    catch_unwind(AssertUnwindSafe(|| match format {
        Format::Csv => delimited::read(&text(bytes, options)?, b',', &options.limits),
        Format::Tsv => delimited::read(&text(bytes, options)?, b'\t', &options.limits),
        Format::Json => json::read_array(&text(bytes, options)?, &options.limits),
        Format::JsonLines => json::read_lines(&text(bytes, options)?, &options.limits),
        Format::Xlsx => xlsx::read(bytes, options),
    }))
    .unwrap_or(Err(Refusal::ReaderFault))
}

/// The file's text: UTF-8 unless an encoding is named, with a UTF-8 or UTF-16 byte order mark removed.
fn text(bytes: &[u8], options: &ReadOptions) -> Result<String, Refusal> {
    let (marked, skip) = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        (Some(encoding_rs::UTF_8), 3)
    } else if bytes.starts_with(&[0xFF, 0xFE]) {
        (Some(encoding_rs::UTF_16LE), 2)
    } else if bytes.starts_with(&[0xFE, 0xFF]) {
        (Some(encoding_rs::UTF_16BE), 2)
    } else {
        (None, 0)
    };
    let encoding = match &options.encoding {
        Some(label) => match encoding_rs::Encoding::for_label(label.trim().as_bytes()) {
            Some(found) if found != encoding_rs::REPLACEMENT => found,
            _ => return Err(Refusal::UnknownEncoding(label.clone())),
        },
        None => marked.unwrap_or(encoding_rs::UTF_8),
    };
    if let Some(found) = marked
        && found != encoding
    {
        return Err(Refusal::EncodingMismatch {
            found: found.name().to_ascii_lowercase(),
            named: encoding.name().to_ascii_lowercase(),
        });
    }
    let body = &bytes[skip..];
    if encoding == encoding_rs::UTF_8 {
        return match std::str::from_utf8(body) {
            Ok(text) => Ok(text.to_string()),
            Err(error) => {
                let line = body[..error.valid_up_to()]
                    .iter()
                    .filter(|byte| **byte == b'\n')
                    .count()
                    + 1;
                Err(Refusal::InvalidText {
                    encoding: "UTF-8".into(),
                    at: format!(", near line {line}"),
                })
            }
        };
    }
    encoding
        .decode_without_bom_handling_and_without_replacement(body)
        .map(|text| text.into_owned())
        .ok_or_else(|| Refusal::InvalidText {
            encoding: encoding.name().to_string(),
            at: String::new(),
        })
}
