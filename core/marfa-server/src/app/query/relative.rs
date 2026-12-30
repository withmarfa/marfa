use marfa_rules::filter::Today;
use marfa_rules::group::{DateBucket, bucket_start, day_of_text};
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

fn values() -> impl Strategy<Value = Value> {
    prop_oneof![
        12 => texts().prop_map(Value::from),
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
        1 => Just(None),
        8 => proptest::sample::select(&ZONES[..]).prop_map(|name| Some(json!(name))),
        2 => proptest::sample::select(vec![json!(null), json!(5), json!(""), json!("Mars/Olympus"), json!("europe/london")]).prop_map(Some),
    ];
    (all_day, precision, timezone).prop_map(|(all_day, precision, timezone)| {
        let held = [
            ("all_day", all_day),
            ("precision", precision),
            ("timezone", timezone),
        ];
        held.into_iter()
            .filter_map(|(name, value)| value.map(|value| (name.to_string(), value)))
            .collect::<serde_json::Map<_, _>>()
            .into()
    })
}

// The zone whose day the date-time in `field` names, by the contract's words.
fn read_in(field: &str, said: &Value, reader: &Zone) -> Zone {
    let whole = said["all_day"] == json!(true)
        || ["day", "month", "year"]
            .iter()
            .any(|known| said["precision"] == **known);
    if !whole || field == "occurs_at" {
        return reader.clone();
    }
    said["timezone"]
        .as_str()
        .and_then(Zone::named)
        .unwrap_or(Zone::UTC)
}

#[derive(Clone, Copy)]
struct Asked<'a> {
    unit: DateBucket,
    away: i64,
    operator: &'a str,
    day: i64,
    zone: &'a Zone,
}

impl Asked<'_> {
    fn judges(&self, text: &str) -> bool {
        let Some(day) = day_of_text(text, self.zone) else {
            return false;
        };
        let first = self.unit.first_day(self.day, self.away);
        let named = Some(date_text(first * DAY * 1000));
        let same = bucket_start(text, self.unit, self.zone) == named;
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
            let grouped_in = whole_day::read_in(own.as_deref(), &zone);
            let own_zone = read_in(field, &values[at].1, &zone);
            prop_assert_eq!(grouped_in.name(), own_zone.name());
        }
        for (unit, word) in UNITS {
            for away in [near, far] {
                let name = if away == 0 { word.to_string() } else { format!("{word}{away:+}") };
                for operator in OPERATORS {
                    let asked = Asked { unit, away, operator, day: today.day(), zone: &zone };
                    let value = if operator == "in" { format!("[{name}]") } else { name.clone() };
                    let text = format!("properties.{field} {operator} {value}");
                    let wanted: Vec<usize> = (0..values.len())
                        .filter(|at| {
                            let (value, said) = &values[*at];
                            let zone = read_in(field, said, &zone);
                            Asked { zone: &zone, ..asked }.selects(value)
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
