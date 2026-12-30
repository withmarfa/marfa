//! Dates named from the day the reader calls today, and the days and instants they cover.

use std::fmt;

use serde::{Deserialize, Serialize};

use super::{Expression, Term};
use crate::group::DateBucket;
use crate::recurrence::{DAY, Zone};
use crate::time::{FIRST_MS, LAST_MS, date_text, written};

/// The most days, weeks, months or years a relative date is from today.
pub const MAX_AWAY: i32 = 9999;

pub(super) const FORM: &str = "A date relative to today is today, this_week, this_month or this_year, with a whole number up to 9999 joined to it where you need one, such as today-7 or this_week+1.";

const UNITS: [DateBucket; 4] = [
    DateBucket::Day,
    DateBucket::Week,
    DateBucket::Month,
    DateBucket::Year,
];

fn word_of(unit: DateBucket) -> &'static str {
    match unit {
        DateBucket::Day => "today",
        DateBucket::Week => "this_week",
        DateBucket::Month => "this_month",
        DateBucket::Year => "this_year",
    }
}

/// A calendar day, week, month or year counted from the reader's today: `today-7` is `{ unit: Day, offset: -7 }`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelativeDate {
    pub unit: DateBucket,
    /// From -9999 to 9999, in units.
    pub offset: i32,
}

impl RelativeDate {
    pub(super) fn is_word(word: &str) -> bool {
        UNITS.iter().any(|unit| word_of(*unit) == word)
    }

    pub(super) fn read(text: &str) -> Option<RelativeDate> {
        let sign = text.find(['+', '-']).unwrap_or(text.len());
        let (word, away) = text.split_at(sign);
        let unit = UNITS.into_iter().find(|unit| word_of(*unit) == word)?;
        if away.is_empty() {
            return Some(RelativeDate { unit, offset: 0 });
        }
        let digits = &away[1..];
        let one_spelling = digits == "0" || !digits.starts_with('0');
        let offset = away.parse::<i32>().ok()?;
        (one_spelling && digits.len() <= 4 && digits.bytes().all(|b| b.is_ascii_digit()))
            .then_some(RelativeDate { unit, offset })
    }
}

impl fmt::Display for RelativeDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(word_of(self.unit))?;
        match self.offset {
            0 => Ok(()),
            away => write!(f, "{away:+}"),
        }
    }
}

/// The date the reader calls today, and the zone their days turn in.
#[derive(Clone, Debug)]
pub struct Today {
    day: i64,
    zone: Zone,
}

impl Today {
    pub fn at(ms: i64, zone: Zone) -> Today {
        Today {
            day: zone.day_of(ms),
            zone,
        }
    }

    /// `day` counts from 1970-01-01.
    pub fn on(day: i64, zone: Zone) -> Today {
        Today { day, zone }
    }

    pub fn day(&self) -> i64 {
        self.day
    }

    pub fn zone(&self) -> &Zone {
        &self.zone
    }

    pub(super) fn days(&self, relative: &RelativeDate) -> Days {
        let first = |away: i64| {
            let day = relative.unit.first_day(self.day, away);
            Edge {
                day,
                date: date_bound(day),
                turns: self.zone.turns(day),
            }
        };
        let away = i64::from(relative.offset);
        Days {
            start: first(away),
            end: first(away + 1),
        }
    }
}

pub(super) struct Days {
    pub start: Edge,
    pub end: Edge,
}

impl Days {
    /// The dates from and before which a date-time is written that one zone can put on these days and another not: an offset moves a date by a day at most, once as the text is written and once as a clock reads it.
    pub fn near(&self) -> [String; 2] {
        [self.start.day - 2, self.end.day + 2].map(date_bound)
    }
}

pub(super) struct Edge {
    pub day: i64,
    // The day, as a date alone is stored.
    pub date: String,
    pub turns: Vec<i64>,
}

// Sorts after every stored date and time, which end at the year 9999, however the time is written.
const PAST_EVERY: &str = "9999-12-32";

fn date_bound(day: i64) -> String {
    match day.saturating_mul(DAY * 1000) {
        ms if ms > LAST_MS => PAST_EVERY.into(),
        ms => date_text(ms.max(FIRST_MS)),
    }
}

// A stored time in UTC to compare with, where an instant outside the years 0000 to 9999 is before or after every one.
pub(super) fn instant_bound(ms: i64) -> String {
    if ms > LAST_MS {
        PAST_EVERY.into()
    } else {
        written(ms.max(FIRST_MS))
    }
}

/// An expression whose relative dates count from one today, which is what compiles to SQL.
#[derive(Clone, Debug)]
pub struct Settled {
    expression: Expression,
    today: Today,
}

impl Settled {
    pub fn expression(&self) -> &Expression {
        &self.expression
    }

    pub fn terms(&self) -> Vec<&Term> {
        self.expression.terms()
    }

    /// None where no part of the expression is relative, so no date changes what it selects.
    pub fn today(&self) -> Option<&Today> {
        self.expression.is_relative().then_some(&self.today)
    }

    /// Counts from `day` in the zone already settled on.
    pub fn count_from(&mut self, day: i64) {
        self.today.day = day;
    }

    pub(super) fn days(&self, relative: &RelativeDate) -> Days {
        self.today.days(relative)
    }
}

impl Expression {
    /// Asks for `today` only where the expression holds a relative date.
    pub fn settled(self, today: impl FnOnce() -> Today) -> Settled {
        let today = if self.is_relative() {
            today()
        } else {
            Today::on(0, Zone::UTC)
        };
        Settled {
            expression: self,
            today,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::time::days_from_civil;

    #[test]
    fn a_relative_date_covers_the_calendar_unit_it_names() {
        let named = |text: &str, day: i64| {
            let days = Today::on(day, Zone::UTC).days(&RelativeDate::read(text).unwrap());
            (days.start.date, days.end.date)
        };
        let new_year = days_from_civil(2027, 1, 1);
        for (text, start, end) in [
            ("today", "2027-01-01", "2027-01-02"),
            ("today-1", "2026-12-31", "2027-01-01"),
            ("this_week", "2026-12-28", "2027-01-04"),
            ("this_week+1", "2027-01-04", "2027-01-11"),
            ("this_month-1", "2026-12-01", "2027-01-01"),
            ("this_month+14", "2028-03-01", "2028-04-01"),
            ("this_year", "2027-01-01", "2028-01-01"),
            ("this_year-9999", "0000-01-01", "0000-01-01"),
            ("this_year+9999", PAST_EVERY, PAST_EVERY),
            ("today-9999", "1999-08-17", "1999-08-18"),
        ] {
            assert_eq!(named(text, new_year), (start.into(), end.into()), "{text}");
        }
        let leap = days_from_civil(2028, 3, 31);
        assert_eq!(
            named("this_month-1", leap),
            ("2028-02-01".into(), "2028-03-01".into())
        );
    }
}
