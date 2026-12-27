mod delimited;
mod json;
mod package;
mod xlsx;

use std::borrow::Cow;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::error::Refusal;
use crate::sheet::Sheet;

pub(crate) use json::parse_json;
pub use json::values_in;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Csv,
    Tsv,
    Json,
    JsonLines,
    Xlsx,
}

impl Format {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub(crate) max_file_bytes: u64,
    pub(crate) max_records: usize,
    pub(crate) max_inflated_bytes: u64,
    pub(crate) max_opened_bytes: u64,
    pub(crate) max_piece_bytes: u64,
    pub(crate) max_parts: usize,
    pub(crate) max_cells: usize,
}

pub(crate) const MAX_CELLS: usize = 5_000_000;
// The most values one record holds, with those in its lists and objects.
pub(crate) const MAX_RECORD_VALUES: usize = 1_000_000;
pub(crate) const MAX_HEADERS: usize = 16_384;
pub(crate) const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
pub(crate) const MAX_RECORDS: usize = 100_000;
pub(crate) const MAX_INFLATED_BYTES: u64 = 256 * 1024 * 1024;
pub(crate) const MAX_OPENED_BYTES: u64 = 512 * 1024 * 1024;
// A cell in Excel holds 32,767 characters.
pub(crate) const MAX_PIECE_BYTES: u64 = 2 * 1024 * 1024;
pub(crate) const MAX_PARTS: usize = 10_000;

// A vector that has just grown holds its old and its new storage, three times what it was filled with.
const fn filled<T>() -> u64 {
    3 * size_of::<T>() as u64
}

// So does a hash table, which also leaves an eighth of its room empty and keeps a byte beside each entry.
const fn hashed<T>() -> u64 {
    4 * (size_of::<T>() as u64 + 1)
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_file_bytes: MAX_FILE_BYTES,
            max_records: MAX_RECORDS,
            max_inflated_bytes: MAX_INFLATED_BYTES,
            max_opened_bytes: MAX_OPENED_BYTES,
            max_piece_bytes: MAX_PIECE_BYTES,
            max_parts: MAX_PARTS,
            max_cells: MAX_CELLS,
        }
    }
}

pub(crate) struct Budget {
    cells: usize,
    bytes: u64,
    limits: Limits,
    stop: Arc<AtomicBool>,
}

impl Budget {
    pub(crate) fn new(options: &ReadOptions) -> Budget {
        Budget {
            cells: options.limits.max_cells,
            bytes: options.limits.max_inflated_bytes,
            limits: options.limits,
            stop: options.stop.clone(),
        }
    }

    pub(crate) fn running(&self) -> Result<(), Refusal> {
        if self.stop.load(Ordering::Relaxed) {
            return Err(Refusal::Stopped);
        }
        Ok(())
    }

    pub(crate) fn cells(&mut self, count: usize) -> Result<(), Refusal> {
        self.cells = self.cells.checked_sub(count).ok_or(Refusal::TooManyCells {
            limit: self.limits.max_cells,
        })?;
        Ok(())
    }

    pub(crate) fn text(&mut self, bytes: usize) -> Result<(), Refusal> {
        self.memory(bytes as u64)
    }

    fn memory(&mut self, bytes: u64) -> Result<(), Refusal> {
        self.bytes = self.bytes.checked_sub(bytes).ok_or(Refusal::TooMuchText {
            limit: self.limits.max_inflated_bytes,
        })?;
        Ok(())
    }
}

impl Limits {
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
    pub encoding: Option<String>,
    pub sheet: Option<String>,
    pub limits: Limits,
    // Set from another thread to end the read with `Refusal::Stopped`.
    pub stop: Arc<AtomicBool>,
}

pub fn read(bytes: &[u8], format: Format, options: &ReadOptions) -> Result<Sheet, Refusal> {
    options.limits.check_size(bytes.len() as u64)?;
    catch_unwind(AssertUnwindSafe(|| match format {
        Format::Csv => delimited::read(&text(bytes, options)?, b',', options),
        Format::Tsv => delimited::read(&text(bytes, options)?, b'\t', options),
        Format::Json => json::read_array(&text(bytes, options)?, options),
        Format::JsonLines => json::read_lines(&text(bytes, options)?, options),
        Format::Xlsx => xlsx::read(bytes, options),
    }))
    .unwrap_or(Err(Refusal::ReaderFault))
}

fn text<'a>(bytes: &'a [u8], options: &ReadOptions) -> Result<Cow<'a, str>, Refusal> {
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
            Ok(text) => Ok(Cow::Borrowed(text)),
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
        .ok_or_else(|| Refusal::InvalidText {
            encoding: encoding.name().to_string(),
            at: String::new(),
        })
}
