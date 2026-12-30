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
             THEN json_extract({properties}, '$.timezone') ELSE 'UTC' END"
        );
        format!(
            "CASE WHEN json_type({properties}, '$.all_day') = 'true' \
             OR json_extract({properties}, '$.precision') IN ('day', 'month', 'year') THEN {} END",
            answer(&zone)
        )
    })
}

/// The name of the zone that a date-time in `field` is read in where the item says it is a whole day, else NULL. None for a field that never names one.
pub fn zone_sql(properties: &str, field: &str) -> Option<String> {
    where_whole(properties, field, str::to_string)
}

/// As [`zone_sql`], the day that the SQL `text` names in that zone.
pub fn day_sql(properties: &str, field: &str, text: &str) -> Option<String> {
    where_whole(properties, field, |zone| {
        format!("{OWN_DAY}({text}, {zone})")
    })
}

/// The zone to read a value in: `own` as [`zone_sql`] answers it, or UTC where no zone has that name, or the reader's where it is None.
pub fn read_in<'a>(own: Option<&str>, reader: &'a Zone) -> Cow<'a, Zone> {
    match own {
        Some(name) => Cow::Owned(Zone::named(name).unwrap_or(Zone::UTC)),
        None => Cow::Borrowed(reader),
    }
}

/// The day since 1970-01-01 that `text` names in the zone named `own`.
pub fn own_day(text: &str, own: &str) -> Option<i64> {
    day_of_text(text, &read_in(Some(own), &Zone::UTC))
}
