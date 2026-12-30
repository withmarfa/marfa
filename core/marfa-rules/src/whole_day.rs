//! A date-time that names a day of the item's own time zone (`search-and-filters/whole-day`).

use std::borrow::Cow;

use crate::group::day_of_text;
use crate::recurrence::Zone;

/// The SQL function of [`own_day`], which a caller registers on each connection that runs [`day_sql`].
pub const OWN_DAY: &str = "marfa_own_day";

const FIELDS: [&str; 4] = ["starts_at", "ends_at", "original_starts_at", "due_at"];

fn where_whole(
    properties: &str,
    field: &str,
    answer: impl FnOnce(&str) -> String,
) -> Option<String> {
    FIELDS.contains(&field).then(|| {
        let zone = format!(
            "CASE json_type({properties}, '$.timezone') WHEN 'text' \
             THEN json_extract({properties}, '$.timezone') ELSE '' END"
        );
        let speaks_of_it = match field {
            "due_at" => String::new(),
            _ => format!(" AND json_extract({properties}, '$.due_at') IS NULL"),
        };
        format!(
            "CASE WHEN json_type({properties}, '$.all_day') = 'true' \
             OR json_extract({properties}, '$.precision') IN ('day', 'month', 'year'){speaks_of_it} \
             THEN {} END",
            answer(&zone)
        )
    })
}

/// Where the item says that a date-time in `field` is a whole day, the text of its `timezone`, empty where it holds none, else NULL. None for a field that never names one.
pub fn zone_sql(properties: &str, field: &str) -> Option<String> {
    where_whole(properties, field, str::to_string)
}

/// The SQL of [`own_day`] for the SQL `text`, NULL where `text` is no whole day.
pub fn day_sql(properties: &str, field: &str, text: &str) -> Option<String> {
    where_whole(properties, field, |zone| {
        format!("{OWN_DAY}({text}, {zone})")
    })
}

/// The zone to read `text` in, with `own` as [`zone_sql`] answers it.
pub fn read_in<'a>(text: &str, own: Option<&str>, reader: &'a Zone) -> Cow<'a, Zone> {
    own.and_then(|own| own_zone(text, own))
        .map_or(Cow::Borrowed(reader), Cow::Owned)
}

/// The day since 1970-01-01 that `text` is on for every reader, where the item's `timezone` is `own`. None where it depends on the reader.
pub fn own_day(text: &str, own: &str) -> Option<i64> {
    day_of_text(text, &own_zone(text, own)?)
}

fn own_zone(text: &str, own: &str) -> Option<Zone> {
    Zone::named(own).or_else(|| is_midnight_in_utc(text).then_some(Zone::UTC))
}

// By how it is written: the same instant with another offset can be an evening the day before (`search-and-filters/whole-day-utc`).
fn is_midnight_in_utc(text: &str) -> bool {
    text.get(10..)
        .and_then(|rest| rest.strip_prefix(['T', 't']))
        .and_then(|rest| {
            rest.strip_suffix(['Z', 'z'])
                .or_else(|| rest.strip_suffix("+00:00"))
        })
        .is_some_and(|clock| clock.bytes().all(|b| matches!(b, b'0' | b':' | b'.')))
}
