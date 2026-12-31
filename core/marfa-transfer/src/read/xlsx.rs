use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::ControlFlow;
use std::sync::Arc;

use calamine::{
    DataRef, Reader, SheetType, Style, Xlsx, XlsxError, XlsxFormulaMetadata, expand_shared_formula,
};
use quick_xml::events::Event;

use crate::error::Refusal;
use crate::number_format::{self, Shown};
use crate::read::package::{Gated, Package, attribute};
use crate::read::{Budget, MAX_HEADERS, ReadOptions, filled, hashed};
use crate::sheet::{
    Cell, DateSystem, Position, Record, SHOWN, Serial, Sheet, check_headers, is_blank, listed,
    shown,
};

const MAX_ROWS: u32 = 1_048_576;
const UNKNOWN_FORMULA: &str = "…";

type Book<'a> = Xlsx<Gated<'a>>;

fn open<'a>(package: &Package<'a>) -> Result<Book<'a>, Refusal> {
    Xlsx::new(package.reader()).map_err(|error| match error {
        XlsxError::Password => Refusal::Encrypted,
        other => Refusal::Malformed(format!(
            "The workbook could not be read ({}). Save it again as .xlsx or CSV.",
            shown(&other.to_string())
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
        Cell::Formatted(number, code) => match number_format::shown(*number, code) {
            Shown::Text(shown) => Ok(shown),
            Shown::Plain | Shown::Unknown => Ok(marfa_rules::number::text(*number)),
        },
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
    // calamine's formula metadata leaves out that a formula is an array, which cells it covers and the style of a cell. The second answer names each cell whose format can show leading zeros, by its place in the sheet's order and its style.
    fn of_sheet(
        package: &mut Package<'_>,
        part: usize,
        formats: &Formats,
        budget: &mut Budget,
    ) -> Result<(Arrays, Vec<(u32, u32)>), Refusal> {
        let any_format = formats.iter().any(Option::is_some);
        let mut styled: Vec<(u32, u32)> = Vec::new();
        let mut cells = 0;
        let mut inside = false;
        let held = |ranges: &Vec<Range>, styled: &Vec<(u32, u32)>| {
            ranges.len() as u64 * filled::<Range>() + styled.len() as u64 * filled::<(u32, u32)>()
        };
        let most = budget.bytes;
        let mut ranges = Vec::new();
        let mut outcome = Ok(());
        package.walk(part, "c", budget, |event, in_cell| {
            let was_inside = std::mem::replace(&mut inside, in_cell);
            match event {
                Event::Start(tag) if in_cell && !was_inside => {
                    if any_format {
                        let style = attribute(tag, "s")
                            .and_then(|style| style.trim().parse().ok())
                            .unwrap_or(0);
                        if matches!(formats.get(style as usize), Some(Some(_))) {
                            styled.push((cells, style));
                        }
                    }
                    cells += 1;
                }
                Event::End(tag) if !in_cell && tag.local_name().as_ref() == "sheetData" => {
                    return ControlFlow::Break(());
                }
                Event::Start(tag)
                    if tag.local_name().as_ref() == "f"
                        && attribute(tag, "t").as_deref() == Some("array") =>
                {
                    match attribute(tag, "ref").map(|cells| range_of(&cells)) {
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
            if outcome.is_ok() && held(&ranges, &styled) <= most {
                ControlFlow::Continue(())
            } else {
                ControlFlow::Break(())
            }
        })?;
        outcome?;
        budget.memory(held(&ranges, &styled))?;
        ranges.sort_by_key(|range| range.start);
        let limit = budget.limits.max_cells;
        let arrays = Arrays {
            ranges,
            begun: 0,
            covered: Vec::new(),
            work: limit,
            limit,
        };
        Ok((arrays, styled))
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

    // openpyxl saves no results, and writes an array formula's first cell alone. XlsxWriter does the same with `constant_memory`, and gives that cell a result.
    fn fill(
        &mut self,
        rows: &mut Rows,
        saved_blank: &HashSet<(u32, u32)>,
        budget: &mut Budget,
    ) -> Result<usize, Refusal> {
        self.work = self.limit;
        let unknown = Cell::UnsavedFormula(UNKNOWN_FORMULA.into());
        let mut filled = 0;
        for at in 0..self.ranges.len() {
            let range = self.ranges[at];
            let columns = range.start.1..=range.end.1;
            let mut alone = true;
            for (row, cells) in rows.range(range.start.0..=range.end.0) {
                self.spend(range)?;
                alone = alone
                    && columns.clone().all(|column| {
                        (*row, column) == range.start
                            || !cells.contains_key(&column)
                                && !saved_blank.contains(&(*row, column))
                    });
            }
            let first = rows
                .get(&range.start.0)
                .and_then(|row| row.get(&range.start.1));
            let unsaved = match first {
                Some(first @ Cell::UnsavedFormula(_)) => first.clone(),
                _ if alone => unknown.clone(),
                _ => continue,
            };
            for (row, cells) in rows.range_mut(range.start.0..=range.end.0) {
                for column in columns.clone() {
                    let place = (*row, column);
                    if place != range.start
                        && !cells.contains_key(&column)
                        && !saved_blank.contains(&place)
                    {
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

// The code of each style's number format that can show leading zeros, by the style's place.
type Formats = Vec<Option<Arc<str>>>;

fn formats_of(styles: &[Style], budget: &mut Budget) -> Result<Formats, Refusal> {
    let mut known: HashMap<&str, Option<Arc<str>>> = HashMap::new();
    budget.memory(styles.len() as u64 * size_of::<Option<Arc<str>>>() as u64)?;
    styles
        .iter()
        .map(|style| {
            let Some(format) = &style.number_format else {
                return Ok(None);
            };
            let code = format.format_code.as_str();
            if let Some(found) = known.get(code) {
                return Ok(found.clone());
            }
            let kept = number_format::can_show_leading_zeros(code).then(|| Arc::from(code));
            budget.memory(
                hashed::<(&str, Option<Arc<str>>)>()
                    + kept.as_ref().map_or(0, |_| code.len() as u64),
            )?;
            known.insert(code, kept.clone());
            Ok(kept)
        })
        .collect()
}

type Rows = BTreeMap<u32, BTreeMap<u32, Cell>>;

// The start of a formula, with no reference cut in two: its other cells move each reference, and would move half of one to the wrong cell.
fn whole_references(formula: &str) -> String {
    let in_reference = |c: char| c.is_ascii_alphanumeric() || "\\._$:".contains(c);
    match formula.char_indices().nth(SHOWN) {
        Some((end, next)) if in_reference(next) || next == '(' => {
            format!("{}…", formula[..end].trim_end_matches(in_reference))
        }
        _ => shown(formula),
    }
}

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
            let formula = whole_references(formula);
            budget.memory(hashed::<(usize, ((u32, u32), String))>() + formula.len() as u64)?;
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
    let mut budget = Budget::new(options);
    let mut package = Package::check(bytes, &budget)?;
    let mut book = open(&package)?;
    let names = worksheets(&book);
    let name = match (&options.sheet, names.as_slice()) {
        (Some(wanted), _) => names
            .iter()
            .find(|name| *name == wanted)
            .cloned()
            .ok_or_else(|| Refusal::NoSuchSheet {
                name: wanted.clone(),
                names: listed(&names),
            })?,
        (None, []) => return Err(Refusal::NoSheets),
        (None, [only]) => only.clone(),
        (None, _) => {
            return Err(Refusal::SheetNeeded {
                names: listed(&names),
            });
        }
    };
    let system = if book.has_1904_epoch() {
        DateSystem::Year1904
    } else {
        DateSystem::Year1900
    };
    let mut rows = Rows::new();
    let mut held = 0_usize;
    {
        let malformed = |error: XlsxError| match error {
            XlsxError::ColumnNumberOverflow => Refusal::TooManyColumns { limit: MAX_HEADERS },
            error => Refusal::Malformed(format!(
                "The sheet \"{}\" could not be read ({}). Save the workbook again, or as CSV.",
                shown(&name),
                shown(&error.to_string())
            )),
        };
        // The first try is kept from the sheet's part, which says which part that is.
        let kept_out = book.worksheet_cells_reader(&name).err();
        let Some(part) = package.asked_for() else {
            return Err(kept_out.map_or(Refusal::ReaderFault, malformed));
        };
        // calamine reads as far as the cells when it opens the sheet, so that much is measured first.
        package.walk(part, "", &budget, |event, _| match event {
            Event::Start(tag) if tag.local_name().as_ref() == "sheetData" => ControlFlow::Break(()),
            _ => ControlFlow::Continue(()),
        })?;
        let mut reader = book.worksheet_cells_reader(&name).map_err(malformed)?;
        let formats = formats_of(reader.styles(), &mut budget)?;
        let (mut arrays, styled) = Arrays::of_sheet(&mut package, part, &formats, &mut budget)?;
        let mut styled = styled.into_iter().peekable();
        let mut shared = SharedFormulas::default();
        let mut saved_blank = HashSet::new();
        let unknown: Arc<str> = UNKNOWN_FORMULA.into();
        let mut place = 0;
        while let Some(found) = reader
            .next_cell_with_formula_metadata()
            .map_err(malformed)?
        {
            budget.running()?;
            let format = styled
                .next_if(|(at, _)| *at == place)
                .and_then(|(_, style)| formats[style as usize].as_ref());
            place += 1;
            let (row, column) = found.pos;
            if column as usize >= MAX_HEADERS {
                return Err(Refusal::TooManyColumns { limit: MAX_HEADERS });
            }
            if let Some(formula) = &found.formula {
                shared.keep(formula, &mut budget)?;
            }
            let mut cell = match (&found.value, &found.formula) {
                (DataRef::Empty, Some(formula)) => {
                    Cell::UnsavedFormula(shared.text(formula, found.pos).into())
                }
                (value, _) => cell_of(value, system),
            };
            if let (Cell::Float(number), Some(code)) = (&cell, format)
                && number_format::shown(*number, code) != Shown::Plain
            {
                cell = Cell::Formatted(*number, code.clone());
            }
            match &cell {
                Cell::Text(text) | Cell::Error(text) => budget.text(text.len())?,
                Cell::UnsavedFormula(formula) => budget.text(formula.len())?,
                _ => {}
            }
            let array = if is_blank(&cell) {
                match arrays.covering(row, column)? {
                    None => continue,
                    covering => covering,
                }
            } else {
                None
            };
            budget.cells(1)?;
            held += 1;
            if let Some(start) = array {
                if cell != Cell::Empty {
                    saved_blank.insert(found.pos);
                    continue;
                }
                cell = match rows.get(&start.0).and_then(|row| row.get(&start.1)) {
                    Some(first @ Cell::UnsavedFormula(_)) => first.clone(),
                    _ => Cell::UnsavedFormula(unknown.clone()),
                };
            }
            rows.entry(row).or_default().insert(column, cell);
            if rows.len() > limits.max_records + 1 {
                return Err(Refusal::TooManyRecords {
                    limit: limits.max_records,
                });
            }
        }
        held += arrays.fill(&mut rows, &saved_blank, &mut budget)?;
    }
    drop(book);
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
