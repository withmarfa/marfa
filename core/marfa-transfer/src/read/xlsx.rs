use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufReader, Cursor, Read, Seek, SeekFrom};
use std::ops::ControlFlow;
use std::rc::Rc;

use calamine::{
    DataRef, Reader, SheetType, Xlsx, XlsxError, XlsxFormulaMetadata, expand_shared_formula,
};
use quick_xml::escape::unescape;
use quick_xml::events::{BytesStart, Event};
use zip::ZipArchive;
use zip::result::ZipError;

use crate::error::Refusal;
use crate::read::{Budget, Limits, MAX_HEADERS, ReadOptions};
use crate::sheet::{
    Cell, DateSystem, Position, Record, Serial, Sheet, check_headers, is_blank, shown,
};

const MAX_ROWS: u32 = 1_048_576;
const UNKNOWN_FORMULA: &str = "…";

type Book<'a> = Xlsx<Watched<'a>>;

// Notes where the last seek went. calamine 0.39 keeps a sheet's part to itself, and opening a part ends with a seek to its data.
struct Watched<'a> {
    bytes: Cursor<&'a [u8]>,
    sought: Rc<std::cell::Cell<u64>>,
}

impl Read for Watched<'_> {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        self.bytes.read(into)
    }
}

impl Seek for Watched<'_> {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        let at = self.bytes.seek(to)?;
        self.sought.set(at);
        Ok(at)
    }
}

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
        Some(total) if total > u128::from(limits.max_inflated_bytes) => return Err(too_big),
        Some(_) => {}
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
        }
    }
    if copied_by_opening(&mut zip) > limits.max_inflated_bytes {
        return Err(too_big);
    }
    Ok(())
}

// XML that does not parse ends the walk: calamine reads the part with the same parser, and says what is wrong with it.
fn walk(
    zip: &mut ZipArchive<Cursor<&[u8]>>,
    index: usize,
    mut each: impl FnMut(&Event<'_>) -> ControlFlow<()>,
) {
    let Ok(part) = zip.by_index(index) else {
        return;
    };
    let mut xml = quick_xml::Reader::from_reader(BufReader::new(part));
    let config = xml.config_mut();
    config.check_end_names = false;
    config.expand_empty_elements = true;
    let mut held = Vec::new();
    while let Ok(event) = xml.read_event_into(&mut held) {
        if matches!(event, Event::Eof) || each(&event).is_break() {
            return;
        }
        held.clear();
    }
}

fn attributes<'a>(tag: &'a BytesStart<'_>, name: &str) -> impl Iterator<Item = Cow<'a, str>> {
    let mut all = tag.attributes();
    all.with_checks(false);
    all.flatten()
        .filter(move |attribute| attribute.key.as_ref() == name)
        .map(|attribute| attribute.value)
}

// calamine 0.39 gives each style its own copy of its number format and font name, and each sheet its own copy of its path. A tag is at least as long as the text it holds.
fn copied_by_opening(zip: &mut ZipArchive<Cursor<&[u8]>>) -> u64 {
    let path = |text: &str| text.to_ascii_lowercase().replace('\\', "/");
    let names: Vec<String> = zip
        .file_names_raw()
        .map(|name| path(&String::from_utf8_lossy(name)))
        .collect();
    let mut longest_path = 0;
    let mut from_root = HashSet::new();
    for (index, name) in names.iter().enumerate() {
        if name.ends_with(".rels") {
            walk(zip, index, |event| {
                if let Event::Start(tag) = event
                    && tag.local_name().as_ref() == "Relationship"
                {
                    longest_path = longest_path.max(tag.len() as u64);
                    if name == "_rels/.rels" {
                        from_root.extend(
                            attributes(tag, "Target")
                                .filter_map(|target| unescape(&target).ok().map(|text| path(&text)))
                                .map(|target| target.trim_start_matches('/').to_string()),
                        );
                    }
                }
                ControlFlow::Continue(())
            });
        }
    }
    let mut copied = 0_u64;
    for (index, name) in names.iter().enumerate() {
        let (mut sheets, mut styles, mut longest_name) = (0_u64, 0_u64, 0);
        if name.ends_with("styles.xml") || from_root.contains(name) {
            walk(zip, index, |event| {
                if let Event::Start(tag) = event {
                    match tag.local_name().as_ref() {
                        "sheet" => sheets += 1,
                        "xf" => styles += 1,
                        "numFmt" | "name" => longest_name = longest_name.max(tag.len() as u64),
                        _ => {}
                    }
                }
                ControlFlow::Continue(())
            });
        }
        copied = copied
            .saturating_add(sheets.saturating_mul(longest_path))
            .saturating_add(styles.saturating_mul(longest_name));
    }
    copied
}

fn open<'a>(
    bytes: &'a [u8],
    limits: &Limits,
    sought: &Rc<std::cell::Cell<u64>>,
) -> Result<Book<'a>, Refusal> {
    check_package(bytes, limits)?;
    let watched = Watched {
        bytes: Cursor::new(bytes),
        sought: sought.clone(),
    };
    Xlsx::new(watched).map_err(|error| match error {
        XlsxError::Password => Refusal::Encrypted,
        other => Refusal::Malformed(format!(
            "The workbook could not be read ({other}). Save it again as .xlsx or CSV."
        )),
    })
}

fn worksheets(book: &Book<'_>) -> Vec<String> {
    book.sheets_metadata()
        .iter()
        .filter(|sheet| sheet.typ == SheetType::WorkSheet)
        .map(|sheet| sheet.name.clone())
        .collect()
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
        DataRef::Error(error) => Cell::Error(shown(&format!("the error {error}"))),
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

#[derive(Clone, Copy)]
struct Range {
    start: (u32, u32),
    end: (u32, u32),
}

fn corner(text: &str) -> Option<(u32, u32)> {
    let split = text.find(|c: char| !c.is_ascii_alphabetic())?;
    let (letters, digits) = text.split_at(split);
    let row: u32 = digits.parse().ok()?;
    let column = letters.bytes().try_fold(0_usize, |column, letter| {
        let column = column * 26 + usize::from(letter.to_ascii_uppercase() - b'A') + 1;
        (column <= MAX_HEADERS).then_some(column)
    })?;
    ((1..=MAX_ROWS).contains(&row) && column > 0).then(|| (row - 1, column as u32 - 1))
}

fn range_of(text: &str) -> Option<Range> {
    let (a, b) = text.split_once(':').unwrap_or((text, text));
    let (a, b) = (corner(a)?, corner(b)?);
    Some(Range {
        start: (a.0.min(b.0), a.1.min(b.1)),
        end: (a.0.max(b.0), a.1.max(b.1)),
    })
}

// The array formulas of a sheet that reach past their own cell, in the order they start.
struct Arrays {
    ranges: Vec<Range>,
    begun: usize,
    // For each column, the row after the last one a formula begun so far covers, and where that formula starts.
    covered: Vec<(u32, (u32, u32))>,
    work: usize,
    limit: usize,
}

impl Arrays {
    // calamine's formula metadata leaves out that a formula is an array and which cells it covers.
    fn of_part(bytes: &[u8], data_start: u64, budget: &Budget) -> Result<Arrays, Refusal> {
        let mut zip =
            ZipArchive::new(Cursor::new(bytes)).map_err(|error| from_zip(error, bytes))?;
        let index = (0..zip.len())
            .find(|index| {
                zip.by_index_raw(*index)
                    .is_ok_and(|part| part.data_start() == Some(data_start))
            })
            .ok_or(Refusal::ReaderFault)?;
        let mut ranges = Vec::new();
        let mut outcome = Ok(());
        walk(&mut zip, index, |event| {
            outcome = budget.running();
            match event {
                Event::End(tag) if tag.local_name().as_ref() == "sheetData" => {
                    return ControlFlow::Break(());
                }
                Event::Start(tag)
                    if tag.local_name().as_ref() == "f"
                        && attributes(tag, "t").next().as_deref() == Some("array") =>
                {
                    match attributes(tag, "ref").next().map(|cells| range_of(&cells)) {
                        Some(Some(range)) if range.start != range.end => ranges.push(range),
                        Some(None) => {
                            outcome = Err(Refusal::Malformed(
                                "An array formula in the sheet names cells that do not exist. Save the workbook again, or as CSV.".into(),
                            ));
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
            if outcome.is_ok() {
                ControlFlow::Continue(())
            } else {
                ControlFlow::Break(())
            }
        });
        outcome?;
        ranges.sort_by_key(|range| range.start);
        let limit = budget.limits.max_cells;
        Ok(Arrays {
            ranges,
            begun: 0,
            covered: Vec::new(),
            work: limit,
            limit,
        })
    }

    fn spend(&mut self, range: Range) -> Result<(), Refusal> {
        self.work = self
            .work
            .checked_sub((range.end.1 - range.start.1) as usize + 1)
            .ok_or(Refusal::TooManyArrayCells { limit: self.limit })?;
        Ok(())
    }

    // The first cell of an array formula that covers this one.
    fn covering(&mut self, row: u32, column: u32) -> Result<Option<(u32, u32)>, Refusal> {
        while let Some(&range) = self.ranges.get(self.begun)
            && range.start.0 <= row
        {
            self.spend(range)?;
            self.covered.resize(MAX_HEADERS, (0, (0, 0)));
            for covered in &mut self.covered[range.start.1 as usize..=range.end.1 as usize] {
                *covered = (*covered).max((range.end.0 + 1, range.start));
            }
            self.begun += 1;
        }
        Ok(self
            .covered
            .get(column as usize)
            .filter(|(until, _)| *until > row)
            .map(|(_, start)| *start))
    }

    // A program that saves no results writes an array formula's first cell and leaves out the rest.
    fn fill(
        &mut self,
        rows: &mut Rows,
        saved_blank: &HashSet<(u32, u32)>,
        budget: &mut Budget,
    ) -> Result<usize, Refusal> {
        self.work = self.limit;
        let mut filled = 0;
        for at in 0..self.ranges.len() {
            let range = self.ranges[at];
            let first = rows
                .get(&range.start.0)
                .and_then(|row| row.get(&range.start.1));
            let Some(unsaved @ Cell::UnsavedFormula(_)) = first.cloned() else {
                continue;
            };
            for (row, cells) in rows.range_mut(range.start.0..=range.end.0) {
                self.spend(range)?;
                for column in range.start.1..=range.end.1 {
                    if !cells.contains_key(&column) && !saved_blank.contains(&(*row, column)) {
                        budget.cells(1)?;
                        filled += 1;
                        cells.insert(column, unsaved.clone());
                    }
                }
            }
        }
        Ok(filled)
    }
}

type Rows = BTreeMap<u32, BTreeMap<u32, Cell>>;

// The start of each shared formula's text, which its other cells repeat by number.
#[derive(Default)]
struct SharedFormulas(HashMap<usize, ((u32, u32), String)>);

impl SharedFormulas {
    fn keep(&mut self, formula: &XlsxFormulaMetadata, budget: &mut Budget) -> Result<(), Refusal> {
        if let XlsxFormulaMetadata::Shared {
            shared_index,
            range: Some(range),
            formula,
        } = formula
        {
            let formula = shown(formula);
            budget.text(formula.len())?;
            self.0.insert(*shared_index, (range.start, formula));
        }
        Ok(())
    }

    fn text(&self, formula: &XlsxFormulaMetadata, at: (u32, u32)) -> String {
        match formula {
            XlsxFormulaMetadata::Normal { formula }
            | XlsxFormulaMetadata::Shared { formula, .. } => shown(formula),
            XlsxFormulaMetadata::SharedDerived { shared_index } => self
                .0
                .get(shared_index)
                .and_then(|(start, formula)| expand_shared_formula(formula, *start, at).ok())
                .map_or_else(|| UNKNOWN_FORMULA.into(), |formula| shown(&formula)),
            _ => UNKNOWN_FORMULA.into(),
        }
    }
}

pub(super) fn read(bytes: &[u8], options: &ReadOptions) -> Result<Sheet, Refusal> {
    let limits = &options.limits;
    let sought = Rc::default();
    let mut book = open(bytes, limits, &sought)?;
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
    let mut rows = Rows::new();
    let mut budget = Budget::new(options);
    let mut held = 0_usize;
    {
        let malformed = |error: XlsxError| match error {
            XlsxError::ColumnNumberOverflow => Refusal::TooManyColumns { limit: MAX_HEADERS },
            error => Refusal::Malformed(format!(
                "The sheet \"{name}\" could not be read ({error}). Save the workbook again, or as CSV."
            )),
        };
        let mut reader = book.worksheet_cells_reader(&name).map_err(malformed)?;
        let data_start = sought.get();
        let mut shared = SharedFormulas::default();
        let mut arrays: Option<Arrays> = None;
        let mut saved_blank = HashSet::new();
        while let Some(found) = reader
            .next_cell_with_formula_metadata()
            .map_err(malformed)?
        {
            budget.running()?;
            let (row, column) = found.pos;
            if column as usize >= MAX_HEADERS {
                return Err(Refusal::TooManyColumns { limit: MAX_HEADERS });
            }
            if let Some(formula) = &found.formula {
                shared.keep(formula, &mut budget)?;
                // calamine reports an array formula as a normal one, so a sheet with none is not walked again.
                if arrays.is_none() && matches!(formula, XlsxFormulaMetadata::Normal { .. }) {
                    arrays = Some(Arrays::of_part(bytes, data_start, &budget)?);
                }
            }
            let mut cell = match (&found.value, &found.formula) {
                (DataRef::Empty, Some(formula)) => {
                    Cell::UnsavedFormula(shared.text(formula, found.pos).into())
                }
                (value, _) => cell_of(value, system),
            };
            match &cell {
                Cell::Text(text) | Cell::Error(text) => budget.text(text.len())?,
                Cell::UnsavedFormula(formula) => budget.text(formula.len())?,
                _ => {}
            }
            let array = match &mut arrays {
                Some(arrays) if is_blank(&cell) => arrays.covering(row, column)?,
                _ => None,
            };
            if is_blank(&cell) && array.is_none() {
                continue;
            }
            budget.cells(1)?;
            held += 1;
            if let Some(start) = array {
                if cell != Cell::Empty {
                    saved_blank.insert(found.pos);
                    continue;
                }
                cell = match rows.get(&start.0).and_then(|row| row.get(&start.1)) {
                    Some(first @ Cell::UnsavedFormula(_)) => first.clone(),
                    _ => Cell::UnsavedFormula(UNKNOWN_FORMULA.into()),
                };
            }
            rows.entry(row).or_default().insert(column, cell);
            if rows.len() > limits.max_records + 1 {
                return Err(Refusal::TooManyRecords {
                    limit: limits.max_records,
                });
            }
        }
        if let Some(arrays) = &mut arrays {
            held += arrays.fill(&mut rows, &saved_blank, &mut budget)?;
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
        .into_iter()
        .skip(1)
        .map(|(row, cells)| {
            let mut record = vec![Cell::Empty; width];
            let mut overflow = 0;
            for (column, cell) in cells {
                match record.get_mut((column - origin) as usize) {
                    Some(slot) => *slot = cell,
                    None => overflow += 1,
                }
            }
            Record {
                position: Position::Row(u64::from(row) + 1),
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
