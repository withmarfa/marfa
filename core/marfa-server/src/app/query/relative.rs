use marfa_rules::filter::Today;
use marfa_rules::group::{DateBucket, bucket_start, date_key, day_of_text};
use marfa_rules::recurrence::{DAY, Zone};
use marfa_rules::time::{FIRST_MS, LAST_MS, date_text, epoch_ms, written};
use marfa_rules::whole_day;
use proptest::prelude::*;
use rusqlite::{Connection, params, params_from_iter};
use serde_json::{Value, json};

use super::compile::{Ask, Filter, selection};
use super::reach::Reach;
use crate::app::catalog::Catalog;

const TYPE: &str = "core.note";
// Zones whose clocks change at, just after or past midnight, skip a day, or stand off UTC by minutes or seconds.
const ZONES: [&str; 12] = [
    "UTC",
    "Europe/London",
    "America/New_York",
    "America/St_Johns",
    "America/Sao_Paulo",
    "America/Havana",
    "Asia/Kathmandu",
    "Asia/Beirut",
    "Pacific/Apia",
    "Pacific/Kiritimati",
    "Africa/Monrovia",
    "Australia/Lord_Howe",
];
const UNITS: [(DateBucket, &str); 4] = [
    (DateBucket::Day, "today"),
    (DateBucket::Week, "this_week"),
    (DateBucket::Month, "this_month"),
    (DateBucket::Year, "this_year"),
];
const OPERATORS: [&str; 7] = ["eq", "neq", "lt", "lte", "gt", "gte", "in"];

// The clock changes of `ZONES` that move a date, and the ends of what a time holds.
const NEAR: [&str; 11] = [
    "2026-03-29T01:00:00Z",
    "2026-10-25T01:00:00Z",
    "2007-10-28T02:31:00Z",
    "2018-11-04T03:00:00Z",
    "2018-02-18T02:00:00Z",
    "2011-12-30T10:00:00Z",
    "2026-12-31T23:59:59Z",
    "2027-01-01T00:00:00Z",
    "2028-02-29T12:00:00Z",
    "0000-01-01T00:00:00Z",
    "9999-12-31T23:59:59Z",
];

fn instants() -> impl Strategy<Value = i64> {
    let near = (
        proptest::sample::select(&NEAR[..]),
        -400_000_000i64..400_000_000,
    )
        .prop_map(|(text, away)| epoch_ms(text).unwrap() + away);
    let anywhere = FIRST_MS..=LAST_MS;
    prop_oneof![4 => near, 1 => anywhere].prop_map(|ms| ms.clamp(FIRST_MS, LAST_MS))
}

// A time as documents write one, and texts one character from it.
fn texts() -> impl Strategy<Value = String> {
    let zones = prop_oneof![
        Just("Z".to_string()),
        Just("z".to_string()),
        (any::<bool>(), 0..25, 0..61).prop_map(|(west, hours, minutes)| {
            format!("{}{hours:02}:{minutes:02}", if west { '-' } else { '+' })
        }),
        Just(String::new()),
        Just("+0100".to_string()),
    ];
    let forms = (instants(), 0..7usize, zones, "[0-9]{1,9}", 0..40usize);
    forms.prop_map(|(ms, form, zone, fraction, at)| {
        let whole = written(ms);
        let (date, minutes, seconds) = (&whole[..10], &whole[..16], &whole[..19]);
        match form {
            0 => date.to_string(),
            1 => whole,
            2 => format!("{minutes}{zone}"),
            3 => format!("{seconds}{zone}"),
            4 => format!("{seconds}.{fraction}{zone}"),
            5 => format!("{seconds}{zone}").replace('T', "t"),
            _ => {
                let mut text: Vec<char> = format!("{seconds}.{fraction}{zone}").chars().collect();
                let at = at % text.len();
                text[at] = ['9', ' ', 'T', ':', '-', 'é', '.', '+'][at % 8];
                text.into_iter().collect()
            }
        }
    })
}

// Midnights, in UTC or by the clock of the offset they are written with, and times beside them.
fn midnights() -> impl Strategy<Value = String> {
    let offsets = proptest::sample::select(vec![
        (0, "Z"),
        (0, "z"),
        (0, "+00:00"),
        (0, "-00:00"),
        (-4, "-04:00"),
        (14, "+14:00"),
    ]);
    let seconds = proptest::sample::select(vec!["", ":00", ":00.000", ":00.0000000", ":00.0004"]);
    let beside = proptest::sample::select(vec![0, 0, 0, -60_000, 60_000]);
    (instants(), offsets, seconds, beside, any::<bool>()).prop_map(
        |(ms, (hours, offset), seconds, beside, in_utc)| {
            let shift = if in_utc { hours * 3_600_000 } else { 0 };
            let clock = ms - ms.rem_euclid(DAY * 1000) + shift + beside;
            let text = written(clock.clamp(FIRST_MS, LAST_MS));
            format!("{}{seconds}{offset}", &text[..16])
        },
    )
}

fn values() -> impl Strategy<Value = Value> {
    prop_oneof![
        12 => texts().prop_map(Value::from),
        6 => midnights().prop_map(Value::from),
        1 => proptest::collection::vec(texts(), 0..4).prop_map(Value::from),
        1 => proptest::sample::select(vec![
            json!(null), json!(5), json!(20_260_101), json!(true), json!({"at": "2026-01-01"}),
            json!("banana"), json!(""), json!("now"), json!("2460000.5"), json!([null, 3, ["2026-12-31"]]),
            json!("2026-02-30"), json!("2026-12-31 "), json!("-0001-01-01"),
        ]),
    ]
}

const FIELDS: [&str; 5] = [
    "starts_at",
    "ends_at",
    "original_starts_at",
    "due_at",
    "occurs_at",
];

// What an item says of its dates beside them.
fn said() -> impl Strategy<Value = Value> {
    let all_day = proptest::sample::select(vec![
        None,
        Some(json!(true)),
        Some(json!(false)),
        Some(json!("true")),
        Some(json!(1)),
    ]);
    let precision = proptest::sample::select(vec![
        None,
        None,
        Some(json!("day")),
        Some(json!("month")),
        Some(json!("year")),
        Some(json!("time")),
        Some(json!(["day"])),
        Some(json!(null)),
    ]);
    let timezone = prop_oneof![
        3 => Just(None),
        8 => proptest::sample::select(&ZONES[..]).prop_map(|name| Some(json!(name))),
        2 => proptest::sample::select(vec![json!(null), json!(5), json!(""), json!("Mars/Olympus"), json!("europe/london")]).prop_map(Some),
    ];
    let due_at = proptest::sample::select(vec![
        None,
        None,
        Some(json!("2026-12-31")),
        Some(json!("2026-12-31T00:00:00Z")),
        Some(json!("soon")),
        Some(json!(null)),
    ]);
    (all_day, precision, timezone, due_at).prop_map(|(all_day, precision, timezone, due_at)| {
        let held = [
            ("all_day", all_day),
            ("precision", precision),
            ("timezone", timezone),
            ("due_at", due_at),
        ];
        held.into_iter()
            .filter_map(|(name, value)| value.map(|value| (name.to_string(), value)))
            .collect::<serde_json::Map<_, _>>()
            .into()
    })
}

// The zone whose day `text` in `field` names, by the contract's words.
fn read_in(text: &str, field: &str, said: &Value, reader: &Zone) -> Zone {
    let whole = said["all_day"] == json!(true)
        || ["day", "month", "year"]
            .iter()
            .any(|known| said["precision"] == **known)
            && (field == "due_at" || said["due_at"].is_null());
    if !whole || field == "occurs_at" {
        return reader.clone();
    }
    let own = said["timezone"].as_str().and_then(Zone::named);
    own.unwrap_or_else(|| {
        let midnight = epoch_ms(text).is_some_and(|ms| ms.rem_euclid(DAY * 1000) == 0);
        let zero_offset = ["Z", "z", "+00:00"].iter().any(|end| text.ends_with(end));
        let below_a_millisecond = text
            .split_once('.')
            .is_some_and(|(_, fraction)| fraction.contains(|c| ('1'..='9').contains(&c)));
        if midnight && zero_offset && !below_a_millisecond {
            Zone::UTC
        } else {
            reader.clone()
        }
    })
}

#[derive(Clone, Copy)]
struct Asked<'a> {
    unit: DateBucket,
    away: i64,
    operator: &'a str,
    day: i64,
    zone_of: &'a dyn Fn(&str) -> Zone,
}

impl Asked<'_> {
    fn judges(&self, text: &str) -> bool {
        let zone = (self.zone_of)(text);
        let Some(day) = day_of_text(text, &zone) else {
            return false;
        };
        let first = self.unit.first_day(self.day, self.away);
        let named = Some(date_text(first * DAY * 1000));
        let same = bucket_start(text, self.unit, &zone) == named;
        assert_eq!(
            same,
            named_days(self.unit, first).contains(&day),
            "the day of {text} and its group"
        );
        match self.operator {
            "eq" | "in" | "neq" => same,
            "lt" => day < first,
            "gte" => day >= first,
            "lte" => day < first || same,
            _ => day > first && !same,
        }
    }

    fn selects(&self, value: &Value) -> bool {
        let whole = matches!(self.operator, "eq" | "in" | "neq");
        let judged = match value {
            Value::String(text) => self.judges(text),
            Value::Array(members) if whole => members
                .iter()
                .filter_map(Value::as_str)
                .any(|member| self.judges(member)),
            _ => false,
        };
        match self.operator {
            "neq" => !value.is_null() && !judged,
            _ => judged,
        }
    }
}

fn named_days(unit: DateBucket, first: i64) -> std::ops::Range<i64> {
    first..unit.first_day(first, 1)
}

fn held(field: &str, values: &[(Value, Value)], times: &[i64]) -> Connection {
    let db = Connection::open_in_memory().unwrap();
    crate::db::migrate::make_all(&db).unwrap();
    crate::db::register_functions(&db).unwrap();
    for (seq, (value, said)) in values.iter().enumerate() {
        let mut properties = said.clone();
        properties[field] = value.clone();
        let at = written(times[seq % times.len()]);
        db.execute(
            "INSERT INTO items (seq, id, type, state, tier, source, version, schema_version, \
             occurred_at, created_at, updated_at, last_activity_at, properties) \
             VALUES (?1, ?2, ?3, 'active', 'library', 'test', 1, 1, ?4, ?4, ?4, ?4, jsonb(?5))",
            params![
                seq as i64,
                seq.to_string(),
                TYPE,
                at,
                properties.to_string()
            ],
        )
        .unwrap();
    }
    db
}

fn selected(db: &Connection, text: &str, today: &Today) -> Vec<usize> {
    let reach = Reach::testing(&[TYPE], &[], &[]);
    let ask = Ask {
        filter: Some(Filter::read(text.to_string(), today).unwrap()),
        ..Ask::default()
    };
    let sql = selection(&reach, &ask, &Catalog::shipped(), false).unwrap();
    let mut statement = db
        .prepare(&format!(
            "SELECT i.seq FROM items i WHERE {} ORDER BY i.seq",
            sql.text
        ))
        .unwrap();
    statement
        .query_map(params_from_iter(sql.values.iter()), |row| {
            row.get::<_, i64>(0).map(|seq| seq as usize)
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn own_zones(db: &Connection, field: &str) -> Vec<Option<String>> {
    let own = whole_day::zone_sql("i.properties", field).unwrap_or("NULL".into());
    db.prepare(&format!("SELECT {own} FROM items i ORDER BY i.seq"))
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 32, ..ProptestConfig::default() })]

    #[test]
    fn a_relative_date_selects_the_values_whose_day_the_groups_name(
        field in proptest::sample::select(&FIELDS[..]),
        values in proptest::collection::vec((values(), said()), 60),
        times in proptest::collection::vec(instants(), 60),
        now in instants(),
        zone in proptest::sample::select(&ZONES[..]),
        near in -3i64..=3,
        far in prop_oneof![Just(0), Just(-9999), Just(9999), -400i64..400],
    ) {
        // The index on an event's start refuses a write of the text SQLite reads as the present.
        let values: Vec<_> = values
            .into_iter()
            .filter(|(value, _)| field != "starts_at" || *value != json!("now"))
            .collect();
        let db = held(field, &values, &times);
        let zone = Zone::named(zone).unwrap();
        let today = Today::at(now, zone.clone());
        for (at, own) in own_zones(&db, field).into_iter().enumerate() {
            let (value, said) = &values[at];
            let wanted = value
                .as_str()
                .and_then(|text| bucket_start(text, DateBucket::Day, &read_in(text, field, said, &zone)));
            let key = date_key(value, DateBucket::Day, own.as_deref(), &zone);
            prop_assert_eq!(key.as_str(), wanted.as_deref(), "the group of {} with {}", value, said);
        }
        for (unit, word) in UNITS {
            for away in [near, far] {
                let name = if away == 0 { word.to_string() } else { format!("{word}{away:+}") };
                for operator in OPERATORS {
                    let asked = Asked { unit, away, operator, day: today.day(), zone_of: &|_| zone.clone() };
                    let value = if operator == "in" { format!("[{name}]") } else { name.clone() };
                    let text = format!("properties.{field} {operator} {value}");
                    let wanted: Vec<usize> = (0..values.len())
                        .filter(|at| {
                            let (value, said) = &values[*at];
                            let zone_of = |text: &str| read_in(text, field, said, &zone);
                            Asked { zone_of: &zone_of, ..asked }.selects(value)
                        })
                        .collect();
                    prop_assert_eq!(selected(&db, &text, &today), wanted, "{} {:?}", text, zone.name());
                    let text = format!("occurred_at {operator} {value}");
                    let wanted: Vec<usize> = (0..values.len())
                        .filter(|at| asked.selects(&Value::from(written(times[at % times.len()]))))
                        .collect();
                    prop_assert_eq!(selected(&db, &text, &today), wanted, "{} {:?}", text, zone.name());
                }
            }
        }
    }
}

#[test]
fn a_relative_date_on_a_time_reads_a_range_of_its_index() {
    let db = held("at", &[(json!("2026-12-31"), json!({}))], &[0]);
    let reach = Reach::testing(&[TYPE], &[], &[]);
    let today = Today::at(0, Zone::named("Europe/London").unwrap());
    let ask = Ask {
        filter: Some(Filter::read("updated_at gt today-7".into(), &today).unwrap()),
        ..Ask::default()
    };
    let sql = selection(&reach, &ask, &Catalog::shipped(), true).unwrap();
    let plan: String = db
        .query_row(
            &format!(
                "EXPLAIN QUERY PLAN SELECT i.seq FROM items i WHERE {} ORDER BY i.updated_at DESC, i.id DESC",
                sql.text
            ),
            params_from_iter(sql.values.iter()),
            |row| row.get(3),
        )
        .unwrap();
    assert!(plan.contains("updated_at>?"), "{plan}");
}

#[test]
fn a_whole_day_item_is_on_its_own_day_for_every_reader() {
    let london = |said: Value| {
        let mut said = said;
        said["timezone"] = json!("Europe/London");
        (json!("2026-06-30T23:00:00Z"), said)
    };
    let items = [
        london(json!({"all_day": true})),
        london(json!({"precision": "day"})),
        london(json!({})),
    ];
    let db = held("starts_at", &items, &[0]);
    let first_of_july = epoch_ms("2026-07-01").unwrap() / (DAY * 1000);
    for (reader, timed_is_on_the_first) in [
        ("UTC", false),
        ("America/New_York", false),
        ("Asia/Tokyo", true),
        ("Europe/London", true),
    ] {
        let today = Today::on(first_of_july, Zone::named(reader).unwrap());
        for (condition, whole, timed) in [
            ("eq today", true, timed_is_on_the_first),
            ("lt today", false, !timed_is_on_the_first),
            ("neq today", false, !timed_is_on_the_first),
            ("gt today-1", true, timed_is_on_the_first),
            ("eq this_month", true, timed_is_on_the_first),
            ("eq this_week", true, true),
        ] {
            let wanted: Vec<usize> = [whole, whole, timed]
                .iter()
                .enumerate()
                .filter_map(|(at, selected)| selected.then_some(at))
                .collect();
            let text = format!("properties.starts_at {condition}");
            assert_eq!(selected(&db, &text, &today), wanted, "{text} in {reader}");
        }
    }
}

#[test]
fn the_last_instant_of_9999_is_on_its_own_day_however_it_is_written() {
    let said = json!({"precision": "day", "timezone": "Asia/Kathmandu"});
    let items =
        ["9999-12-31T23:59:59Z", "9999-12-31t23:59:59z"].map(|at| (json!(at), said.clone()));
    let db = held("due_at", &items, &[0]);
    let last = epoch_ms("9999-12-31").unwrap() / (DAY * 1000);
    let today = Today::on(last, Zone::named("America/New_York").unwrap());
    assert!(selected(&db, "properties.due_at eq today", &today).is_empty());
    assert_eq!(
        selected(&db, "properties.due_at eq today+1", &today),
        [0, 1]
    );
}

#[test]
fn a_planned_start_stays_a_time_beside_a_due_day() {
    let start = json!("2026-07-01T01:00:00Z");
    let said = [
        json!({"precision": "day", "due_at": "2026-07-03"}),
        json!({"precision": "day", "due_at": null}),
        json!({"precision": "day"}),
        json!({"precision": "day", "all_day": true, "due_at": "2026-07-03"}),
    ];
    let items = said.map(|mut said| {
        said["timezone"] = json!("Europe/London");
        (start.clone(), said)
    });
    let db = held("starts_at", &items, &[0]);
    let first_of_july = epoch_ms("2026-07-01").unwrap() / (DAY * 1000);
    let today = Today::on(first_of_july, Zone::named("America/Los_Angeles").unwrap());
    assert_eq!(selected(&db, "properties.starts_at lt today", &today), [0]);
    assert_eq!(
        selected(&db, "properties.starts_at eq today", &today),
        [1, 2, 3]
    );
}

#[test]
fn a_time_written_two_days_from_its_own_day_is_selected_on_its_own_day() {
    let said = |zone: &str| json!({"precision": "day", "timezone": zone});
    let items = [
        (
            json!("2026-06-29T23:00:00-12:00"),
            said("Pacific/Kiritimati"),
        ),
        (
            json!("2026-07-03T00:00:00+14:00"),
            said("Pacific/Pago_Pago"),
        ),
    ];
    let db = held("due_at", &items, &[0]);
    let first_of_july = epoch_ms("2026-07-01").unwrap() / (DAY * 1000);
    let today = Today::on(first_of_july, Zone::UTC);
    assert_eq!(selected(&db, "properties.due_at eq today", &today), [0, 1]);
}

#[test]
fn with_no_zone_only_a_date_written_as_midnight_in_utc_is_on_one_day_for_every_reader() {
    let written = [
        "2026-07-01T00:00:00Z",
        "2026-07-01T00:00+00:00",
        "2026-07-01t00:00:00.000000z",
        "2026-06-30T20:00:00-04:00",
        "2026-06-30T23:00:00Z",
        "2026-07-01T00:00:00.0004Z",
    ];
    let first_of_july = epoch_ms("2026-07-01").unwrap() / (DAY * 1000);
    for said in [
        json!({"precision": "day"}),
        json!({"all_day": true, "timezone": "Mars/Olympus"}),
    ] {
        let items = written.map(|text| (json!(text), said.clone()));
        let db = held("due_at", &items, &[0]);
        for (reader, wanted) in [
            ("America/New_York", vec![0, 1, 2]),
            ("Europe/London", vec![0, 1, 2, 3, 4, 5]),
        ] {
            let today = Today::on(first_of_july, Zone::named(reader).unwrap());
            assert_eq!(
                selected(&db, "properties.due_at eq today", &today),
                wanted,
                "{said} in {reader}"
            );
        }
    }
}
