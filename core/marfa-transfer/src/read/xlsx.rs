//! `.xlsx` workbooks, opened only within a size budget checked on the zip itself, because `calamine` has none.

use std::collections::BTreeMap;
use std::io::{Cursor, Read};

use calamine::{DataRef, Reader, SheetType, Xlsx, XlsxError};
use zip::ZipArchive;
use zip::result::ZipError;

use crate::error::Refusal;
use crate::read::{Budget, Limits, MAX_HEADERS, ReadOptions};
use crate::sheet::{Cell, DateSystem, Position, Record, Serial, Sheet, check_headers, is_blank};

fn from_zip(error: ZipError, bytes: &[u8]) -> Refusal {
    match error {
        ZipError::UnsupportedArchive(reason) if reason == ZipError::PASSWORD_REQUIRED => {
            Refusal::Encrypted
        }
        ZipError::InvalidPassword => Refusal::Encrypted,
        _ if bytes.starts_with(&[0xD0, 0xCF, 0x11, 0xE0]) => Refusal::Malformed(
            "The file is an older Excel format or a protected workbook. Save it as .xlsx without a password."
                .into(),
        ),
        other => Refusal::Malformed(format!(
            "The file is not a workbook Marfa can read ({other}). Save it as .xlsx or CSV."
        )),
    }
}

/// Refuses a package past the part and size budgets, before a reader opens it.
fn check_package(bytes: &[u8], limits: &Limits) -> Result<(), Refusal> {
    let mut zip = ZipArchive::new(Cursor::new(bytes)).map_err(|error| from_zip(error, bytes))?;
    if zip.len() > limits.max_parts {
        return Err(Refusal::WorkbookTooManyParts {
            limit: limits.max_parts,
        });
    }
    let too_big = Refusal::WorkbookTooBig {
        limit: limits.max_inflated_bytes,
    };
    match zip.decompressed_size() {
        Some(total) if total > u128::from(limits.max_inflated_bytes) => Err(too_big),
        Some(_) => Ok(()),
        // Parts that state no size are counted by inflating them.
        None => {
            let mut left = limits.max_inflated_bytes;
            for index in 0..zip.len() {
                let part = zip
                    .by_index(index)
                    .map_err(|error| from_zip(error, bytes))?;
                let counted = std::io::copy(&mut part.take(left + 1), &mut std::io::sink())
                    .map_err(|error| Refusal::Malformed(error.to_string()))?;
                if counted > left {
                    return Err(too_big);
                }
                left -= counted;
            }
            Ok(())
        }
    }
}

fn open<'a>(bytes: &'a [u8], limits: &Limits) -> Result<Xlsx<Cursor<&'a [u8]>>, Refusal> {
    check_package(bytes, limits)?;
    Xlsx::new(Cursor::new(bytes)).map_err(|error| match error {
        XlsxError::Password => Refusal::Encrypted,
        other => Refusal::Malformed(format!(
            "The workbook could not be read ({other}). Save it again as .xlsx or CSV."
        )),
    })
}

fn worksheets(book: &Xlsx<Cursor<&[u8]>>) -> Vec<String> {
    book.sheets_metadata()
        .iter()
        .filter(|sheet| sheet.typ == SheetType::WorkSheet)
        .map(|sheet| sheet.name.clone())
        .collect()
}

/// The names of a workbook's sheets, so a caller can ask which one to import.
pub fn sheet_names(bytes: &[u8], limits: &Limits) -> Result<Vec<String>, Refusal> {
    limits.check_size(bytes.len() as u64)?;
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        open(bytes, limits).map(|book| worksheets(&book))
    }))
    .unwrap_or(Err(Refusal::ReaderFault))
}

fn cell_of(value: &DataRef<'_>, system: DateSystem) -> Cell {
    match value {
        DataRef::String(text) => Cell::Text(text.clone()),
        DataRef::SharedString(text) => Cell::Text((*text).to_string()),
        DataRef::Int(whole) => Cell::Float(*whole as f64),
        DataRef::Float(number) => Cell::Float(*number),
        DataRef::Bool(flag) => Cell::Bool(*flag),
        DataRef::DateTime(date) => Cell::Date(Serial {
            value: date.as_f64(),
            system,
            duration: date.is_duration(),
        }),
        DataRef::DateTimeIso(text) | DataRef::DurationIso(text) => Cell::Text(text.clone()),
        DataRef::Error(error) => Cell::Error(format!("the error {error}")),
        DataRef::Empty => Cell::Empty,
    }
}

fn header_text(cell: &Cell, row: u64, column: usize) -> Result<String, Refusal> {
    match cell {
        Cell::Text(text) => Ok(text.clone()),
        Cell::Float(number) => Ok(marfa_rules::number::text(*number)),
        Cell::Bool(flag) => Ok(flag.to_string()),
        _ => Err(Refusal::Malformed(format!(
            "The header in column {column} of row {row} is not text. Write each header as text."
        ))),
    }
}

pub(super) fn read(bytes: &[u8], options: &ReadOptions) -> Result<Sheet, Refusal> {
    let limits = &options.limits;
    let mut book = open(bytes, limits)?;
    let names = worksheets(&book);
    let name = match (&options.sheet, names.as_slice()) {
        (Some(wanted), _) => names
            .iter()
            .find(|name| *name == wanted)
            .cloned()
            .ok_or_else(|| Refusal::NoSuchSheet {
                name: wanted.clone(),
                names: quoted(&names),
            })?,
        (None, []) => return Err(Refusal::NoSheets),
        (None, [only]) => only.clone(),
        (None, _) => {
            return Err(Refusal::SheetNeeded {
                names: quoted(&names),
            });
        }
    };
    let system = if book.has_1904_epoch() {
        DateSystem::Year1904
    } else {
        DateSystem::Year1900
    };
    let mut rows: BTreeMap<u32, BTreeMap<u32, Cell>> = BTreeMap::new();
    let mut budget = Budget::new(limits);
    let mut held = 0_usize;
    {
        let malformed = |error: XlsxError| match error {
            XlsxError::ColumnNumberOverflow => Refusal::TooManyColumns { limit: MAX_HEADERS },
            error => Refusal::Malformed(format!(
                "The sheet \"{name}\" could not be read ({error}). Save the workbook again, or as CSV."
            )),
        };
        let mut reader = book.worksheet_cells_reader(&name).map_err(malformed)?;
        while let Some(found) = reader.next_cell_with_formula().map_err(malformed)? {
            let (row, column) = found.pos;
            if column as usize >= MAX_HEADERS {
                return Err(Refusal::TooManyColumns { limit: MAX_HEADERS });
            }
            let cell = match (&found.formula, cell_of(&found.value, system)) {
                (Some(formula), Cell::Empty) => Cell::UnsavedFormula(formula.clone()),
                (_, cell) => cell,
            };
            if is_blank(&cell) {
                continue;
            }
            budget.cells(1)?;
            held += 1;
            if let Cell::Text(text) = &cell {
                budget.text(text.len())?;
            }
            rows.entry(row).or_default().insert(column, cell);
            if rows.len() > limits.max_records + 1 {
                return Err(Refusal::TooManyRecords {
                    limit: limits.max_records,
                });
            }
        }
    }
    let Some((&header_row, header_cells)) = rows.iter().next() else {
        return Err(Refusal::NoHeader);
    };
    let origin = rows
        .values()
        .filter_map(|cells| cells.keys().next())
        .min()
        .copied()
        .unwrap_or(0);
    let width = header_cells
        .keys()
        .next_back()
        .map_or(0, |last| (last - origin + 1) as usize);
    let headers = (0..width)
        .map(|index| match header_cells.get(&(origin + index as u32)) {
            Some(cell) => header_text(cell, u64::from(header_row) + 1, index + 1),
            None => Ok(String::new()),
        })
        .collect::<Result<Vec<_>, _>>()?;
    check_headers(&headers)?;
    // A held cell is already counted, so only the padding that makes every row as wide as the header is added.
    budget.cells(rows.len().saturating_mul(width).saturating_sub(held))?;
    let records = rows
        .iter()
        .skip(1)
        .map(|(row, cells)| {
            let mut record = vec![Cell::Empty; width];
            let mut overflow = 0;
            for (column, cell) in cells {
                match record.get_mut((column - origin) as usize) {
                    Some(slot) => *slot = cell.clone(),
                    None => overflow += 1,
                }
            }
            Record {
                position: Position::Row(u64::from(*row) + 1),
                cells: record,
                overflow,
            }
        })
        .collect();
    Ok(Sheet {
        name: Some(name),
        headers,
        records,
    })
}

fn quoted(names: &[String]) -> String {
    names
        .iter()
        .map(|name| format!("\"{name}\""))
        .collect::<Vec<_>>()
        .join(", ")
}
