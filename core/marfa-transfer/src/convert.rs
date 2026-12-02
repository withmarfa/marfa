//! Turns a cell into the JSON value a column or field takes, strictly: a value that would change in the conversion is refused, never guessed.

use marfa_rules::number;
use marfa_rules::recurrence::Zone;
use marfa_rules::time;
use serde_json::{Number, Value};

use crate::error::Refusal;
use crate::sheet::{Cell, DateSystem, Serial};

/// The most a whole number may hold and stay exact, as Marfa serves it back.
const EXACT: i128 = 9_007_199_254_740_991;

/// How the dates in a file are written. Without a format only `YYYY-MM-DD` and RFC 3339 are read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Formats {
    /// The layout of dates in text, such as `DD/MM/YYYY`. It names the year as `YYYY`, the month as `MM` or `M`, the day as `DD` or `D`, and may name `HH`, `H`, `mm` and `ss`; any other character stands for itself.
    pub date_format: Option<String>,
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
pub struct Convert {
    layout: Option<Layout>,
    zone: Option<Zone>,
}

impl Convert {
    pub fn new(formats: &Formats) -> Result<Convert, Refusal> {
        let layout = formats
            .date_format
            .as_deref()
            .map(Layout::parse)
            .transpose()?;
        let zone = match formats.time_zone.as_deref() {
            Some(name) => Some(
                Zone::named(name.trim()).ok_or_else(|| Refusal::UnknownTimeZone(name.into()))?,
            ),
            None => None,
        };
        Ok(Convert { layout, zone })
    }

    /// The value of a cell that is not blank, for a column or field of this definition. The message says what is wrong and what to do.
    pub fn value(&self, cell: &Cell, definition: &Value) -> Result<Value, String> {
        let kind = definition
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or("string");
        match kind {
            "integer" => integer(cell),
            "number" => float(cell),
            "boolean" => boolean(cell),
            "date" => self.date(cell),
            "datetime" => self.datetime(cell),
            "array" => nested(cell, "a list", Value::is_array),
            "object" => nested(cell, "an object", Value::is_object),
            _ => text(cell),
        }
    }

    /// Whether a column of `kind` holds every cell exactly.
    pub fn fits(&self, kind: &str, cells: &[&Cell]) -> bool {
        let definition = serde_json::json!({ "type": kind });
        cells
            .iter()
            .all(|cell| self.value(cell, &definition).is_ok())
    }

    fn date(&self, cell: &Cell) -> Result<Value, String> {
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
                match &self.layout {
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

    fn datetime(&self, cell: &Cell) -> Result<Value, String> {
        let need_zone = |what: &str| {
            format!(
                "{what} has no time zone. Name the zone the times are in, such as Europe/London, or UTC."
            )
        };
        match cell {
            Cell::Date(serial) => {
                let (day, seconds) = serial_day(serial)?;
                if seconds == 0 {
                    return Ok(Value::String(day_text(day)));
                }
                let zone = self.zone.as_ref().ok_or_else(|| need_zone("The time"))?;
                Ok(Value::String(time::written(
                    zone.instant_of(day * 86_400 + seconds),
                )))
            }
            Cell::Text(source) => {
                let source = source.trim();
                if self.layout.is_none()
                    && marfa_rules::validation::of_kind("datetime", &Value::String(source.into()))
                {
                    return Ok(Value::String(source.into()));
                }
                let local = match &self.layout {
                    Some(layout) => layout.read(source).map_err(|why| format!("\"{source}\" {why}.")),
                    None => iso_local(source).ok_or_else(|| {
                        format!("\"{source}\" is not a date and time written as YYYY-MM-DDTHH:MM:SS with an offset such as Z or +01:00. To read another layout, name its date format.")
                    }),
                }?;
                let zone = self
                    .zone
                    .as_ref()
                    .ok_or_else(|| need_zone(&format!("\"{source}\"")))?;
                Ok(Value::String(time::written(zone.instant_of(local.wall()))))
            }
            other => Err(not_a(other, "a date and time")),
        }
    }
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

/// The day (days since 1970-01-01) and the seconds into it that a workbook date holds.
fn serial_day(serial: &Serial) -> Result<(i64, i64), String> {
    if serial.duration {
        return Err("holds a length of time, not a date.".into());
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
    Ok((
        days + seconds.div_euclid(86_400),
        seconds.rem_euclid(86_400),
    ))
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
pub fn unusable(cell: &Cell) -> Option<String> {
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
        Cell::Float(value) if value.is_finite() => Ok(Value::String(number::text(*value))),
        Cell::Bool(flag) => Ok(Value::String(flag.to_string())),
        Cell::Date(_) => Err("holds a date, and the column holds text. Format the cell as text, or use a date column.".into()),
        other => Err(not_a(other, "text")),
    }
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
    if held.abs() > EXACT {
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
        Cell::Integer(1) => Ok(Value::Bool(true)),
        Cell::Integer(0) => Ok(Value::Bool(false)),
        Cell::Float(value) if *value == 1.0 => Ok(Value::Bool(true)),
        Cell::Float(value) if *value == 0.0 => Ok(Value::Bool(false)),
        Cell::Text(source) => match source.trim().to_ascii_lowercase().as_str() {
            "true" | "yes" | "1" => Ok(Value::Bool(true)),
            "false" | "no" | "0" => Ok(Value::Bool(false)),
            _ => Err(format!(
                "\"{}\" is not true or false. Write true, false, yes, no, 1 or 0.",
                source.trim()
            )),
        },
        other => Err(not_a(other, "true or false")),
    }
}

/// Reads JSON text that names each member once, as a list or an object.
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

    fn convert(format: Option<&str>, zone: Option<&str>) -> Convert {
        Convert::new(&Formats {
            date_format: format.map(Into::into),
            time_zone: zone.map(Into::into),
        })
        .expect("a valid format")
    }

    fn text(source: &str) -> Cell {
        Cell::Text(source.into())
    }

    #[test]
    fn day_first_dates_need_a_format() {
        let date = serde_json::json!({ "type": "date" });
        let refused = convert(None, None).value(&text("03/04/2026"), &date);
        assert!(refused.is_err_and(|why| why.contains("name its date format")));
        let read = convert(Some("DD/MM/YYYY"), None).value(&text("03/04/2026"), &date);
        assert_eq!(read, Ok(Value::String("2026-04-03".into())));
        let read = convert(Some("MM/DD/YYYY"), None).value(&text("03/04/2026"), &date);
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
        let read = london.value(&text("03/07/2026 09:30"), &kind);
        assert_eq!(read, Ok(Value::String("2026-07-03T08:30:00.000Z".into())));
        assert!(
            convert(Some("DD/MM/YYYY HH:mm"), None)
                .value(&text("03/07/2026 09:30"), &kind)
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
                    date_format: Some(format.into()),
                    time_zone: None
                })
                .is_err(),
                "{format}"
            );
        }
    }
}
