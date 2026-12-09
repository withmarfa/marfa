//! Turns a cell into the JSON value a column or field takes, strictly: a value that would change in the conversion is refused, never guessed.

use std::collections::HashMap;

use marfa_rules::number;
use marfa_rules::recurrence::{Clash, Zone};
use marfa_rules::time;
use serde_json::{Number, Value};

use crate::error::Refusal;
use crate::sheet::{Cell, DateSystem, Serial};

/// The most a whole number may hold and stay exact, as Marfa serves it back.
const EXACT: i128 = 9_007_199_254_740_991;

/// A workbook keeps 15 significant digits of a number, so a whole number from one is trusted only below this.
const WORKBOOK_DIGITS: f64 = 1e15;

/// How the dates in a file are written. Without a format only `YYYY-MM-DD` and RFC 3339 are read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Formats {
    /// The layout of one column's dates, by the column's header, such as `DD/MM/YYYY`. It names the year as `YYYY`, the month as `MM` or `M`, the day as `DD` or `D`, and may name `HH`, `H`, `mm` and `ss`; any other character stands for itself.
    pub column_date_formats: std::collections::BTreeMap<String, String>,
    /// The IANA name of the zone that times written without an offset are in, such as `Europe/London`.
    pub time_zone: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    Year,
    Month(bool),
    Day(bool),
    Hour(bool),
    Minute,
    Second,
    Literal(char),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Layout {
    parts: Vec<Part>,
    has_time: bool,
}

#[derive(Debug, Clone, Copy)]
struct Local {
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    minute: i64,
    second: i64,
}

impl Layout {
    fn parse(format: &str) -> Result<Layout, Refusal> {
        let refuse = |why: String| Refusal::DateFormat {
            format: format.to_string(),
            why,
        };
        let mut parts = Vec::new();
        let mut rest = format;
        while let Some(first) = rest.chars().next() {
            let (part, taken) = [
                ("YYYY", Part::Year),
                ("MM", Part::Month(true)),
                ("M", Part::Month(false)),
                ("DD", Part::Day(true)),
                ("D", Part::Day(false)),
                ("HH", Part::Hour(true)),
                ("H", Part::Hour(false)),
                ("mm", Part::Minute),
                ("ss", Part::Second),
            ]
            .iter()
            .find(|(token, _)| rest.starts_with(token))
            .map_or((Part::Literal(first), first.len_utf8()), |(token, part)| {
                (*part, token.len())
            });
            if matches!(part, Part::Literal(letter) if letter.is_alphabetic()) {
                return Err(refuse(format!(
                    "uses \"{first}\", which is not a part of a date. Write the year as YYYY, the month as MM, the day as DD, and the time as HH, mm and ss."
                )));
            }
            parts.push(part);
            rest = &rest[taken..];
        }
        let count = |wanted: fn(&Part) -> bool| parts.iter().filter(|part| wanted(part)).count();
        let named = [
            (count(|p| matches!(p, Part::Year)), "the year"),
            (count(|p| matches!(p, Part::Month(_))), "the month"),
            (count(|p| matches!(p, Part::Day(_))), "the day"),
            (count(|p| matches!(p, Part::Hour(_))), "the hour"),
            (count(|p| matches!(p, Part::Minute)), "the minute"),
            (count(|p| matches!(p, Part::Second)), "the second"),
        ];
        for (found, what) in &named[..3] {
            if *found == 0 {
                return Err(refuse(format!("does not name {what}.")));
            }
        }
        for (found, what) in &named {
            if *found > 1 {
                return Err(refuse(format!("names {what} more than once.")));
            }
        }
        let has_time = named[3].0 + named[4].0 + named[5].0 > 0;
        if has_time && (named[3].0 == 0 || named[4].0 == 0) {
            return Err(refuse(
                "names a time without both the hour and the minute.".into(),
            ));
        }
        Ok(Layout { parts, has_time })
    }

    fn read(&self, text: &str) -> Result<Local, String> {
        let mut local = Local {
            year: 0,
            month: 0,
            day: 0,
            hour: 0,
            minute: 0,
            second: 0,
        };
        let mut rest = text;
        let digits = |rest: &mut &str, most: usize, least: usize| -> Option<i64> {
            let count = rest
                .bytes()
                .take(most)
                .take_while(u8::is_ascii_digit)
                .count();
            if count < least {
                return None;
            }
            let (head, tail) = rest.split_at(count);
            *rest = tail;
            head.parse().ok()
        };
        for part in &self.parts {
            let read = match part {
                Part::Literal(wanted) => {
                    let Some(tail) = rest.strip_prefix(*wanted) else {
                        return Err(format!(
                            "does not match the date format (expected \"{wanted}\")"
                        ));
                    };
                    rest = tail;
                    continue;
                }
                Part::Year => digits(&mut rest, 4, 4),
                Part::Month(two) | Part::Day(two) | Part::Hour(two) => {
                    digits(&mut rest, 2, if *two { 2 } else { 1 })
                }
                Part::Minute | Part::Second => digits(&mut rest, 2, 2),
            };
            let Some(number) = read else {
                return Err("does not match the date format".into());
            };
            match part {
                Part::Year => local.year = number,
                Part::Month(_) => local.month = number,
                Part::Day(_) => local.day = number,
                Part::Hour(_) => local.hour = number,
                Part::Minute => local.minute = number,
                Part::Second => local.second = number,
                Part::Literal(_) => {}
            }
        }
        if !rest.is_empty() {
            return Err("has text after the date format ends".into());
        }
        local.check()
    }
}

impl Local {
    fn check(self) -> Result<Local, String> {
        let real = (1..=12).contains(&self.month)
            && self.day >= 1
            && self.day <= time::days_in_month(self.year, self.month)
            && self.hour < 24
            && self.minute < 60
            && self.second < 60;
        if real {
            Ok(self)
        } else {
            Err("is not a date that exists".into())
        }
    }

    fn day_text(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    fn wall(self) -> i64 {
        time::days_from_civil(self.year, self.month, self.day) * 86_400
            + self.hour * 3600
            + self.minute * 60
            + self.second
    }
}

/// How cells become values: the date layout and the zone, read once.
#[derive(Debug, Clone)]
pub(crate) struct Convert {
    columns: HashMap<String, Layout>,
    zone: Option<Zone>,
    zone_name: String,
}

impl Convert {
    pub(crate) fn new(formats: &Formats) -> Result<Convert, Refusal> {
        let columns = formats
            .column_date_formats
            .iter()
            .map(|(header, format)| Ok((header.clone(), Layout::parse(format)?)))
            .collect::<Result<HashMap<_, _>, Refusal>>()?;
        let zone_name = formats.time_zone.as_deref().unwrap_or_default().trim();
        let zone = match formats.time_zone.as_deref() {
            Some(name) => Some(
                Zone::named(name.trim()).ok_or_else(|| Refusal::UnknownTimeZone(name.into()))?,
            ),
            None => None,
        };
        Ok(Convert {
            columns,
            zone,
            zone_name: zone_name.to_string(),
        })
    }

    /// The value of a cell that is not blank, for a column or field of this definition. The message says what is wrong and what to do.
    pub(crate) fn value(&self, cell: &Cell, definition: &Value) -> Result<Value, String> {
        self.value_in(cell, definition, None)
    }

    /// As `value`, for a cell under this header of the file, which may have a date layout of its own.
    pub(crate) fn value_in(
        &self,
        cell: &Cell,
        definition: &Value,
        header: Option<&str>,
    ) -> Result<Value, String> {
        let layout = header.and_then(|header| self.columns.get(header));
        let kind = definition
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("string");
        match kind {
            "integer" => integer(cell),
            "number" => float(cell),
            "boolean" => boolean(cell),
            "date" => self.date(cell, layout),
            "datetime" => self.datetime(cell, layout),
            "array" => nested(cell, "a list", Value::is_array),
            "object" => nested(cell, "an object", Value::is_object),
            _ => text(cell),
        }
    }

    /// The common layouts in which every cell is text that reads as a date, none where the cells are not all text or no common layout fits them all. Padded layouts (`DD/MM/YYYY`) are tried first, and the ones that do not pad (`D/M/YYYY`) only where no padded one fits.
    pub(crate) fn date_layouts(&self, cells: &[&Cell]) -> Vec<&'static str> {
        const PADDED: [&str; 6] = [
            "DD/MM/YYYY",
            "MM/DD/YYYY",
            "DD-MM-YYYY",
            "MM-DD-YYYY",
            "DD.MM.YYYY",
            "YYYY/MM/DD",
        ];
        const PLAIN: [&str; 5] = ["D/M/YYYY", "M/D/YYYY", "D-M-YYYY", "M-D-YYYY", "D.M.YYYY"];
        let texts: Vec<&str> = cells
            .iter()
            .filter_map(|cell| match cell {
                Cell::Text(text) => Some(text.trim()),
                _ => None,
            })
            .collect();
        if texts.is_empty() || texts.len() != cells.len() {
            return Vec::new();
        }
        let fitting = |layouts: &[&'static str]| -> Vec<&'static str> {
            layouts
                .iter()
                .copied()
                .filter(|format| {
                    Layout::parse(format)
                        .is_ok_and(|layout| texts.iter().all(|text| layout.read(text).is_ok()))
                })
                .collect()
        };
        let found = fitting(&PADDED);
        if found.is_empty() {
            fitting(&PLAIN)
        } else {
            found
        }
    }

    /// Whether a column of `kind` holds every cell exactly.
    pub(crate) fn fits(&self, kind: &str, cells: &[&Cell], header: &str) -> bool {
        let definition = serde_json::json!({ "type": kind });
        cells
            .iter()
            .all(|cell| self.value_in(cell, &definition, Some(header)).is_ok())
    }

    fn date(&self, cell: &Cell, layout: Option<&Layout>) -> Result<Value, String> {
        match cell {
            Cell::Date(serial) => {
                let (day, seconds) = serial_day(serial)?;
                if seconds != 0 {
                    return Err("holds a time of day, and the column holds a date only. Use a date and time column, or remove the time.".into());
                }
                Ok(Value::String(day_text(day)))
            }
            Cell::Text(source) => {
                let source = source.trim();
                match layout {
                    Some(layout) => {
                        let local = layout
                            .read(source)
                            .map_err(|why| format!("\"{source}\" {why}."))?;
                        if layout.has_time && local.wall() % 86_400 != 0 {
                            return Err(format!(
                                "\"{source}\" holds a time of day, and the column holds a date only. Use a date and time column, or remove the time."
                            ));
                        }
                        Ok(Value::String(local.day_text()))
                    }
                    None if marfa_rules::validation::of_kind(
                        "date",
                        &Value::String(source.into()),
                    ) =>
                    {
                        Ok(Value::String(source.into()))
                    }
                    None => Err(format!(
                        "\"{source}\" is not a date written as YYYY-MM-DD. To read another layout, name its date format, such as DD/MM/YYYY or MM/DD/YYYY."
                    )),
                }
            }
            other => Err(not_a(other, "a date")),
        }
    }

    /// The instant of a cell that is not blank, for an item's own time: read as a `datetime` is, and written as the server answers one, in UTC. A date alone is its midnight in the named zone, and a time with no seconds has none.
    pub(crate) fn occurred_at(&self, cell: &Cell, header: Option<&str>) -> Result<String, String> {
        let layout = header.and_then(|header| self.columns.get(header));
        if let (Cell::Text(source), None) = (cell, layout) {
            let source = source.trim();
            if marfa_rules::validation::of_kind("date", &Value::String(source.into())) {
                let local = Layout::parse("YYYY-MM-DD")
                    .ok()
                    .and_then(|layout| layout.read(source).ok())
                    .ok_or_else(|| format!("\"{source}\" is not a date that exists."))?;
                if self.zone.is_none() {
                    return Err(format!(
                        "\"{source}\" is a date alone, which is read as midnight in a time zone, and none is named. Name the zone the dates are in, such as Europe/London, or UTC."
                    ));
                }
                return self.instant(local.wall(), source).map(written_text);
            }
        }
        let value = self.datetime(cell, layout)?;
        let source = value.as_str().unwrap_or_default();
        time::stored_ms(source)
            .map(time::written)
            .map_err(|unread| match unread {
                time::Fault::Range => format!("\"{source}\" is outside the years 0000 to 9999 in UTC."),
                time::Fault::Form => format!("\"{source}\" is not a date and time written as YYYY-MM-DDTHH:MM:SS with an offset such as Z or +01:00. To read another layout, name its date format."),
            })
    }

    fn datetime(&self, cell: &Cell, layout: Option<&Layout>) -> Result<Value, String> {
        match cell {
            Cell::Date(serial) => {
                let (day, seconds) = serial_day(serial)?;
                let wall = day * 86_400 + seconds;
                let shown = format!("{} {}", day_text(day), clock_text(seconds));
                if self.zone.is_none() {
                    return Err(need_zone(&format!("\"{shown}\"")));
                }
                self.instant(wall, &shown)
            }
            Cell::Text(source) => {
                let source = source.trim();
                if layout.is_none()
                    && marfa_rules::validation::of_kind("datetime", &Value::String(source.into()))
                {
                    return Ok(Value::String(source.into()));
                }
                let local = match layout {
                    Some(layout) => layout.read(source).map_err(|why| format!("\"{source}\" {why}.")),
                    None => iso_local(source).ok_or_else(|| {
                        format!("\"{source}\" is not a date and time written as YYYY-MM-DDTHH:MM:SS with an offset such as Z or +01:00. To read another layout, name its date format.")
                    }),
                }?;
                if self.zone.is_none() {
                    return Err(need_zone(&format!("\"{source}\"")));
                }
                self.instant(local.wall(), source)
            }
            other => Err(not_a(other, "a date and time")),
        }
    }

    /// The instant a reading of the wall clock names in the zone, refused when a clock change skips or repeats it.
    fn instant(&self, wall: i64, shown: &str) -> Result<Value, String> {
        let zone = self.zone.as_ref().ok_or("The time has no time zone.")?;
        let zone_name = &self.zone_name;
        let ms = zone.instant_of_exact(wall).map_err(|clash| match clash {
            Clash::Skipped => format!(
                "\"{shown}\" never happened in {zone_name}: a clock change skips it. Write the time with an offset such as +01:00, or correct it."
            ),
            Clash::Repeated => format!(
                "\"{shown}\" happened twice in {zone_name}: a clock change repeats it. Write the time with an offset such as +00:00 or +01:00 to say which."
            ),
        })?;
        if !(0..=9999).contains(&time::civil_date(ms).0) {
            return Err(format!(
                "\"{shown}\" is outside the years 0000 to 9999 in UTC."
            ));
        }
        Ok(Value::String(time::written(ms)))
    }
}

fn need_zone(what: &str) -> String {
    format!(
        "{what} has no time zone. Name the zone the times are in, such as Europe/London, or UTC."
    )
}

fn written_text(value: Value) -> String {
    value.as_str().unwrap_or_default().to_string()
}

fn clock_text(seconds: i64) -> String {
    format!(
        "{:02}:{:02}:{:02}",
        seconds / 3600,
        seconds / 60 % 60,
        seconds % 60
    )
}

fn iso_local(source: &str) -> Option<Local> {
    let (day, clock) = source.split_once(['T', ' '])?;
    let mut day = day.split('-');
    let (year, month, date) = (day.next()?, day.next()?, day.next()?);
    let clock = clock.split_once('.').map_or(clock, |(whole, fraction)| {
        if fraction.bytes().all(|byte| byte == b'0') {
            whole
        } else {
            "?"
        }
    });
    let mut clock = clock.split(':');
    let (hour, minute) = (clock.next()?, clock.next()?);
    let second = clock.next().unwrap_or("0");
    let number = |text: &str, width: usize| {
        (text.len() == width && text.bytes().all(|byte| byte.is_ascii_digit()))
            .then(|| text.parse::<i64>().ok())
            .flatten()
    };
    let second = if second.len() == 1 {
        number(&format!("0{second}"), 2)
    } else {
        number(second, 2)
    };
    if day.next().is_some() || clock.next().is_some() {
        return None;
    }
    Local {
        year: number(year, 4)?,
        month: number(month, 2)?,
        day: number(date, 2)?,
        hour: number(hour, 2)?,
        minute: number(minute, 2)?,
        second: second?,
    }
    .check()
    .ok()
}

fn day_text(days: i64) -> String {
    let (year, month, day) = time::civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}")
}

/// The latest serial of a workbook: 31 December 9999.
const LAST_SERIAL: f64 = 2_958_465.999_99;

fn serial_day(serial: &Serial) -> Result<(i64, i64), String> {
    if serial.duration {
        return Err("holds a length of time, not a date.".into());
    }
    let out_of_range =
        || "is not a date or time a workbook can hold, which ends on 31 December 9999.".to_string();
    if !serial.value.is_finite() || serial.value > LAST_SERIAL {
        return Err(out_of_range());
    }
    let whole = serial.value.floor();
    let seconds = ((serial.value - whole) * 86_400.0).round() as i64;
    let held = whole as i64;
    let days = match serial.system {
        DateSystem::Year1900 => match held {
            ..=0 => return Err("holds a time with no date.".into()),
            60 => {
                return Err(
                    "holds 29 February 1900, a day Excel counts that never existed.".into(),
                );
            }
            1..=59 => time::days_from_civil(1899, 12, 31) + held,
            _ => time::days_from_civil(1899, 12, 30) + held,
        },
        DateSystem::Year1904 if held < 0 => return Err("holds a date before 1904.".into()),
        DateSystem::Year1904 => time::days_from_civil(1904, 1, 1) + held,
    };
    let days = days + seconds.div_euclid(86_400);
    if time::civil_from_days(days).0 > 9999 {
        return Err(out_of_range());
    }
    Ok((days, seconds.rem_euclid(86_400)))
}

fn not_a(cell: &Cell, wanted: &str) -> String {
    let held = match cell {
        Cell::Text(_) => "text",
        Cell::Integer(_) | Cell::Float(_) => "a number",
        Cell::Bool(_) => "a true or false",
        Cell::Date(_) => "a date",
        Cell::Json(Value::Array(_)) => "a list",
        Cell::Json(_) => "an object",
        Cell::Error(_) => "an error",
        Cell::UnsavedFormula(_) => "a formula",
        Cell::Empty => "nothing",
    };
    format!("holds {held}, and the column holds {wanted}.")
}

/// Why a cell cannot be read, whatever the column: an error or an unsaved formula.
pub(crate) fn unusable(cell: &Cell) -> Option<String> {
    match cell {
        Cell::Error(error) => Some(format!("holds {error}. Fix the cell, or clear it.")),
        Cell::UnsavedFormula(formula) => Some(format!(
            "holds the formula ={formula}, and the file never saved its result. Open the workbook, save it so the results are stored, and try again."
        )),
        _ => None,
    }
}

pub(crate) fn text(cell: &Cell) -> Result<Value, String> {
    match cell {
        Cell::Text(text) => Ok(Value::String(text.clone())),
        Cell::Integer(whole) => Ok(Value::String(whole.to_string())),
        Cell::Float(value) if value.is_finite() && value.fract() == 0.0 => {
            digits_trusted(*value).map(|()| Value::String(number::text(*value)))
        }
        Cell::Float(value) if value.is_finite() => Ok(Value::String(number::text(*value))),
        Cell::Bool(flag) => Ok(Value::String(flag.to_string())),
        Cell::Date(_) => Err("holds a date, and the column holds text. Format the cell as text, or use a date column.".into()),
        other => Err(not_a(other, "text")),
    }
}

/// A whole number held as a float, as every workbook number is, keeps only its first 15 digits.
fn digits_trusted(value: f64) -> Result<(), String> {
    if value.abs() >= WORKBOOK_DIGITS {
        return Err(format!(
            "{} has more than 15 digits, and a spreadsheet keeps only 15 significant digits of a number, so the rest may already be lost. Format the column as text in the spreadsheet so its digits are kept, and try again.",
            number::text(value)
        ));
    }
    Ok(())
}

fn leading_zero(digits: &str) -> bool {
    let whole = digits.split('.').next().unwrap_or(digits);
    whole.len() > 1 && whole.starts_with('0')
}

fn whole(source: &str) -> Result<i128, String> {
    let (negative, digits) = source
        .strip_prefix('-')
        .map_or((false, source), |d| (true, d));
    let (units, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    if units.is_empty()
        || !units.bytes().all(|byte| byte.is_ascii_digit())
        || !fraction.bytes().all(|byte| byte == b'0')
    {
        return Err(format!(
            "\"{source}\" is not a whole number written with digits only."
        ));
    }
    if leading_zero(digits) {
        return Err(format!(
            "\"{source}\" starts with a zero that a number would drop. Keep it as text in a string column."
        ));
    }
    let magnitude: i128 = units.parse().map_err(|_| too_big(source))?;
    Ok(if negative { -magnitude } else { magnitude })
}

fn too_big(source: &str) -> String {
    format!(
        "{source} is beyond 9007199254740991, the most a whole number keeps exactly. Keep it as text in a string column."
    )
}

fn exact(held: i128, source: &str) -> Result<Value, String> {
    if held.unsigned_abs() > EXACT as u128 {
        return Err(too_big(source));
    }
    Ok(Value::from(held as i64))
}

fn integer(cell: &Cell) -> Result<Value, String> {
    match cell {
        Cell::Text(source) => {
            let source = source.trim();
            exact(whole(source)?, source)
        }
        Cell::Integer(held) => exact(*held, &held.to_string()),
        Cell::Float(value) if value.fract() == 0.0 && value.is_finite() => {
            digits_trusted(*value)?;
            exact(*value as i128, &number::text(*value))
        }
        Cell::Float(value) => Err(format!("{} is not a whole number.", number::text(*value))),
        other => Err(not_a(other, "a whole number")),
    }
}

fn float_text(source: &str) -> Result<Value, String> {
    let bad = || {
        format!(
            "\"{source}\" is not a number. Write digits, an optional minus sign, a decimal point and an optional exponent, with no thousands separators."
        )
    };
    let body = source.strip_prefix('-').unwrap_or(source);
    let (mantissa, exponent) = body
        .split_once(['e', 'E'])
        .map_or((body, None), |(m, e)| (m, Some(e)));
    let (units, fraction) = mantissa
        .split_once('.')
        .map_or((mantissa, None), |(u, f)| (u, Some(f)));
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit());
    let exponent_ok = exponent.is_none_or(|e| digits(e.strip_prefix(['+', '-']).unwrap_or(e)));
    let shaped = exponent_ok
        && (digits(units) || (units.is_empty() && fraction.is_some()))
        && fraction.is_none_or(|f| f.is_empty() || digits(f))
        && (!units.is_empty() || fraction.is_some_and(|f| !f.is_empty()));
    if !shaped {
        return Err(bad());
    }
    if leading_zero(units) {
        return Err(format!(
            "\"{source}\" starts with a zero that a number would drop. Keep it as text in a string column."
        ));
    }
    if fraction.is_none() && exponent.is_none() {
        return exact(whole(source)?, source);
    }
    let value: f64 = source.parse().map_err(|_| bad())?;
    if !value.is_finite() {
        return Err(format!("\"{source}\" is too large for a number."));
    }
    Number::from_f64(value).map(Value::Number).ok_or_else(bad)
}

fn float(cell: &Cell) -> Result<Value, String> {
    match cell {
        Cell::Text(source) => float_text(source.trim()),
        Cell::Integer(held) => exact(*held, &held.to_string()),
        Cell::Float(value) => Number::from_f64(*value)
            .map(Value::Number)
            .ok_or_else(|| "is not a finite number.".to_string()),
        other => Err(not_a(other, "a number")),
    }
}

fn boolean(cell: &Cell) -> Result<Value, String> {
    match cell {
        Cell::Bool(flag) => Ok(Value::Bool(*flag)),
        Cell::Text(source) => match source.trim().to_ascii_lowercase().as_str() {
            "true" => Ok(Value::Bool(true)),
            "false" => Ok(Value::Bool(false)),
            _ => Err(format!(
                "\"{}\" is not true or false. Write true or false.",
                source.trim()
            )),
        },
        other => Err(not_a(other, "true or false")),
    }
}

pub(crate) fn json_text(source: &str) -> Result<Value, String> {
    if marfa_rules::json_text::too_deep(source.as_bytes()) {
        return Err("is nested too deeply.".into());
    }
    crate::read::parse_json(source).map_err(|why| format!("is not valid JSON ({why})."))
}

fn nested(cell: &Cell, wanted: &str, shape: fn(&Value) -> bool) -> Result<Value, String> {
    let value = match cell {
        Cell::Json(value) => value.clone(),
        Cell::Text(source) => json_text(source.trim())?,
        other => return Err(not_a(other, wanted)),
    };
    if !shape(&value) {
        return Err(format!("is not {wanted}. Write {wanted} as JSON."));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DATES: &str = "dates";

    fn convert(format: Option<&str>, zone: Option<&str>) -> Convert {
        Convert::new(&Formats {
            column_date_formats: format
                .map(|format| (DATES.to_string(), format.to_string()))
                .into_iter()
                .collect(),
            time_zone: zone.map(Into::into),
        })
        .expect("a valid format")
    }

    fn in_dates(convert: &Convert, cell: &Cell, definition: &Value) -> Result<Value, String> {
        convert.value_in(cell, definition, Some(DATES))
    }

    fn text(source: &str) -> Cell {
        Cell::Text(source.into())
    }

    #[test]
    fn day_first_dates_need_a_format() {
        let date = serde_json::json!({ "type": "date" });
        let refused = in_dates(&convert(None, None), &text("03/04/2026"), &date);
        assert!(refused.is_err_and(|why| why.contains("name its date format")));
        let read = in_dates(
            &convert(Some("DD/MM/YYYY"), None),
            &text("03/04/2026"),
            &date,
        );
        assert_eq!(read, Ok(Value::String("2026-04-03".into())));
        let read = in_dates(
            &convert(Some("MM/DD/YYYY"), None),
            &text("03/04/2026"),
            &date,
        );
        assert_eq!(read, Ok(Value::String("2026-03-04".into())));
    }

    #[test]
    fn whole_numbers_stay_exact() {
        let kind = serde_json::json!({ "type": "integer" });
        let convert = convert(None, None);
        assert_eq!(
            convert.value(&text("9007199254740991"), &kind),
            Ok(Value::from(9_007_199_254_740_991_i64))
        );
        assert!(convert.value(&text("9007199254740993"), &kind).is_err());
        assert!(
            convert
                .value(&Cell::Integer(9_007_199_254_740_993), &kind)
                .is_err()
        );
        assert!(
            convert
                .value(&text("007"), &kind)
                .is_err_and(|why| why.contains("zero"))
        );
        assert!(convert.value(&text("1,200"), &kind).is_err());
    }

    #[test]
    fn local_times_use_the_named_zone() {
        let kind = serde_json::json!({ "type": "datetime" });
        let london = convert(Some("DD/MM/YYYY HH:mm"), Some("Europe/London"));
        let read = in_dates(&london, &text("03/07/2026 09:30"), &kind);
        assert_eq!(read, Ok(Value::String("2026-07-03T08:30:00.000Z".into())));
        assert!(
            in_dates(
                &convert(Some("DD/MM/YYYY HH:mm"), None),
                &text("03/07/2026 09:30"),
                &kind
            )
            .is_err_and(|why| why.contains("time zone"))
        );
    }

    #[test]
    fn workbook_dates_follow_their_system() {
        let kind = serde_json::json!({ "type": "date" });
        let at = |value, system| {
            Cell::Date(Serial {
                value,
                system,
                duration: false,
            })
        };
        let convert = convert(None, None);
        assert_eq!(
            convert.value(&at(46115.0, DateSystem::Year1900), &kind),
            Ok(Value::String("2026-04-03".into()))
        );
        assert_eq!(
            convert.value(&at(44653.0, DateSystem::Year1904), &kind),
            Ok(Value::String("2026-04-03".into()))
        );
        assert!(
            convert
                .value(&at(60.0, DateSystem::Year1900), &kind)
                .is_err()
        );
    }

    #[test]
    fn a_bad_format_is_refused() {
        for format in ["YY-MM-DD", "DD/MM", "YYYY-MM-DD YYYY"] {
            assert!(
                Convert::new(&Formats {
                    column_date_formats: [(DATES.to_string(), format.to_string())].into(),
                    ..Formats::default()
                })
                .is_err(),
                "{format}"
            );
        }
    }

    fn at(value: f64, system: DateSystem) -> Cell {
        Cell::Date(Serial {
            value,
            system,
            duration: false,
        })
    }

    #[test]
    fn a_serial_out_of_range_is_refused_before_any_arithmetic() {
        let kinds = ["date", "datetime"].map(|kind| serde_json::json!({ "type": kind }));
        let convert = convert(None, Some("UTC"));
        for system in [DateSystem::Year1900, DateSystem::Year1904] {
            for value in [
                f64::NAN,
                f64::INFINITY,
                f64::NEG_INFINITY,
                -1.0,
                3_000_000.0,
                1e300,
                -1e300,
                2_958_466.0,
            ] {
                for kind in &kinds {
                    assert!(
                        convert.value(&at(value, system), kind).is_err(),
                        "{value} {system:?}"
                    );
                }
            }
        }
        let date = &kinds[0];
        assert_eq!(
            convert.value(&at(2_958_465.0, DateSystem::Year1900), date),
            Ok(Value::String("9999-12-31".into()))
        );
        assert!(
            convert
                .value(&at(2_958_465.0, DateSystem::Year1904), date)
                .is_err()
        );
    }

    #[test]
    fn every_kind_takes_extreme_cells_without_a_panic() {
        let cells = [
            Cell::Integer(i128::MIN),
            Cell::Integer(i128::MAX),
            Cell::Float(f64::NAN),
            Cell::Float(f64::INFINITY),
            Cell::Float(f64::MAX),
            Cell::Float(f64::MIN),
            Cell::Float(-0.0),
            text("0000-01-01"),
            text("9999-12-31T23:59:59"),
            text("99999999999999999999999999"),
        ];
        let convert = convert(Some("YYYY-MM-DD HH:mm"), Some("Europe/London"));
        for kind in [
            "string", "integer", "number", "boolean", "date", "datetime", "array", "object",
        ] {
            let definition = serde_json::json!({ "type": kind });
            for cell in &cells {
                let _ = in_dates(&convert, cell, &definition);
            }
        }
    }

    #[test]
    fn a_json_integer_keeps_its_digits_as_text_and_a_workbook_number_past_15_digits_is_refused() {
        let kind = serde_json::json!({ "type": "string" });
        let convert = convert(None, None);
        assert_eq!(
            convert.value(&Cell::Integer(9_007_199_254_740_993), &kind),
            Ok(Value::String("9007199254740993".into()))
        );
        assert_eq!(
            convert.value(&Cell::Integer(-12_345_678_901_234_567_890), &kind),
            Ok(Value::String("-12345678901234567890".into()))
        );
        for value in [
            1e15,
            -1e15,
            1.234_567_890_123_456_7e19,
            9_007_199_254_740_991.0,
        ] {
            let refused = convert.value(&Cell::Float(value), &kind);
            assert!(
                refused.is_err_and(|why| why.contains("as text") && why.contains("15")),
                "{value}"
            );
        }
        assert_eq!(
            convert.value(&Cell::Float(999_999_999_999_999.0), &kind),
            Ok(Value::String("999999999999999".into()))
        );
        assert_eq!(
            convert.value(&Cell::Float(0.25), &kind),
            Ok(Value::String("0.25".into()))
        );
    }

    #[test]
    fn a_workbook_number_past_15_digits_is_refused_for_an_integer_field() {
        let kind = serde_json::json!({ "type": "integer" });
        let convert = convert(None, None);
        for value in [1e15, -1e15, 9_007_199_254_740_991.0] {
            let refused = convert.value(&Cell::Float(value), &kind);
            assert!(
                refused.is_err_and(|why| why.contains("as text") && why.contains("15")),
                "{value}"
            );
        }
        assert_eq!(
            convert.value(&Cell::Float(999_999_999_999_999.0), &kind),
            Ok(Value::from(999_999_999_999_999_i64))
        );
        assert_eq!(
            convert.value(&Cell::Integer(9_007_199_254_740_991), &kind),
            Ok(Value::from(9_007_199_254_740_991_i64))
        );
        assert_eq!(
            convert.value(&text("9007199254740991"), &kind),
            Ok(Value::from(9_007_199_254_740_991_i64))
        );
    }

    #[test]
    fn only_true_and_false_are_booleans() {
        let kind = serde_json::json!({ "type": "boolean" });
        let convert = convert(None, None);
        for source in ["true", "TRUE", " False ", "false"] {
            assert!(convert.value(&text(source), &kind).is_ok(), "{source}");
        }
        for source in ["yes", "no", "1", "0", "y", ""] {
            assert!(convert.value(&text(source), &kind).is_err(), "{source}");
        }
        for cell in [Cell::Integer(1), Cell::Integer(0), Cell::Float(1.0)] {
            assert!(convert.value(&cell, &kind).is_err());
        }
        assert_eq!(
            convert.value(&Cell::Bool(true), &kind),
            Ok(Value::Bool(true))
        );
    }

    #[test]
    fn a_local_time_a_clock_change_skips_or_repeats_is_refused() {
        let kind = serde_json::json!({ "type": "datetime" });
        let london = convert(Some("DD/MM/YYYY HH:mm"), Some("Europe/London"));
        let skipped = in_dates(&london, &text("29/03/2026 01:30"), &kind);
        assert!(skipped.is_err_and(|why| why.contains("skips") && why.contains("Europe/London")));
        let repeated = in_dates(&london, &text("25/10/2026 01:30"), &kind);
        assert!(repeated.is_err_and(|why| why.contains("twice")));
        assert_eq!(
            in_dates(&london, &text("25/10/2026 02:30"), &kind),
            Ok(Value::String("2026-10-25T02:30:00.000Z".into()))
        );
        let iso = convert(None, Some("Europe/London"));
        assert!(iso.value(&text("2026-03-29 01:30:00"), &kind).is_err());
        let skipped_in_workbook = iso.value(&at(46110.0 + 1.5 / 24.0, DateSystem::Year1900), &kind);
        assert!(skipped_in_workbook.is_err_and(|why| why.contains("skips")));
    }

    #[test]
    fn a_workbook_datetime_at_midnight_still_needs_the_zone() {
        let kind = serde_json::json!({ "type": "datetime" });
        let cell = at(46115.0, DateSystem::Year1900);
        assert!(
            convert(None, None)
                .value(&cell, &kind)
                .is_err_and(|why| why.contains("time zone"))
        );
        assert_eq!(
            convert(None, Some("Europe/London")).value(&cell, &kind),
            Ok(Value::String("2026-04-02T23:00:00.000Z".into()))
        );
    }
}
