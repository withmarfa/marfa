//! Totals by group over a table's rows: the groupings a read names, the key
//! each row is counted under and the order of the groups, as a working copy
//! and the server answer them.

use std::collections::HashMap;

use serde_json::{Map, Value};

use crate::filter::sql::Sink;
use crate::group::{DateBucket, bucket_start, compare_keys};
use crate::recurrence::Zone;
use crate::time::{self, civil_from_days};

/// The most rows a read groups: the most a working copy holds of one table.
pub const MAX_ROWS: i64 = 100_000;
/// The most groups one answer holds, counting both levels.
pub const MAX_GROUPS: usize = 1_000;
pub const MAX_GROUPINGS: usize = 2;
/// The SQL function a caller registers to key each row by [`Grouping::key`].
pub const KEY_FUNCTION: &str = "marfa_row_group_key";

const BODY_KEYS: [&str; 3] = ["group", "filter", "time_zone"];
const GROUPING_KEYS: [&str; 2] = ["by", "bucket"];

/// What a read names wrong, by the field at fault.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused {
    pub field: String,
    pub message: String,
}

fn refused(field: impl Into<String>, message: impl Into<String>) -> Refused {
    Refused {
        field: field.into(),
        message: message.into(),
    }
}

/// One level of grouping: a column the table declares, its type, and the bucket a date falls in.
#[derive(Clone, Debug, PartialEq)]
pub struct Grouping {
    pub column: String,
    pub kind: String,
    pub bucket: Option<DateBucket>,
}

/// A read of a table's groups, judged against the table's columns.
#[derive(Clone, Debug)]
pub struct Asked {
    pub groupings: Vec<Grouping>,
    pub filter: Option<String>,
    pub zone: Zone,
}

/// The zone a read names, or UTC.
pub fn zone_named(name: Option<&str>) -> Result<Zone, Refused> {
    match name {
        None => Ok(Zone::UTC),
        Some(name) => Zone::named(name).ok_or_else(|| {
            refused(
                "time_zone",
                format!("time_zone {name:?} is not an IANA time zone name, such as Europe/Paris."),
            )
        }),
    }
}

/// Reads a body of `group`, `filter` and `time_zone`, refusing any other key.
pub fn asked(body: &Map<String, Value>, columns: &Map<String, Value>) -> Result<Asked, Refused> {
    if let Some(key) = body.keys().find(|key| !BODY_KEYS.contains(&key.as_str())) {
        return Err(refused(
            key.clone(),
            format!("{key} is not a field of this request: it takes group, filter and time_zone."),
        ));
    }
    let filter = match body.get("filter") {
        None => None,
        Some(Value::String(text)) => Some(text.clone()),
        Some(_) => return Err(refused("filter", "filter is a text.")),
    };
    let zone = match body.get("time_zone") {
        None => zone_named(None)?,
        Some(Value::String(name)) => zone_named(Some(name))?,
        Some(_) => {
            return Err(refused(
                "time_zone",
                "time_zone is an IANA time zone name, such as Europe/Paris.",
            ));
        }
    };
    Ok(Asked {
        groupings: groupings(body.get("group"), columns)?,
        filter,
        zone,
    })
}

/// The groupings `group` names: one or two, each `by` a column the table declares and a `bucket` only on a date.
pub fn groupings(
    group: Option<&Value>,
    columns: &Map<String, Value>,
) -> Result<Vec<Grouping>, Refused> {
    let entries = match group {
        Some(Value::Array(entries)) if (1..=MAX_GROUPINGS).contains(&entries.len()) => entries,
        _ => {
            return Err(refused(
                "group",
                "group is a list of one or two groupings, each naming by.",
            ));
        }
    };
    entries
        .iter()
        .enumerate()
        .map(|(at, entry)| grouping(at, entry, columns))
        .collect()
}

fn grouping(at: usize, entry: &Value, columns: &Map<String, Value>) -> Result<Grouping, Refused> {
    let Value::Object(entry) = entry else {
        return Err(refused(
            format!("group.{at}"),
            "a grouping is an object naming by.",
        ));
    };
    if let Some(key) = entry
        .keys()
        .find(|key| !GROUPING_KEYS.contains(&key.as_str()))
    {
        return Err(refused(
            format!("group.{at}.{key}"),
            format!("{key} is not a field of a grouping: it takes by and bucket."),
        ));
    }
    let by_field = format!("group.{at}.by");
    let by_rule = "by is values.<column>, naming a column the table declares.";
    let column = entry
        .get("by")
        .and_then(Value::as_str)
        .and_then(|by| by.strip_prefix("values."))
        .ok_or_else(|| refused(&by_field, by_rule))?;
    let kind = columns
        .get(column)
        .and_then(|definition| definition.get("type"))
        .and_then(Value::as_str)
        .ok_or_else(|| {
            refused(
                &by_field,
                format!("The table declares no column \"{column}\". {by_rule}"),
            )
        })?;
    let bucket = match entry.get("bucket") {
        None => None,
        Some(bucket) => {
            let field = format!("group.{at}.bucket");
            let named = bucket
                .as_str()
                .and_then(DateBucket::named)
                .ok_or_else(|| refused(&field, "bucket is day, week, month or year."))?;
            if !matches!(kind, "date" | "datetime") {
                return Err(refused(
                    &field,
                    format!("bucket groups a date or datetime column, and {column} is {kind}."),
                ));
            }
            Some(named)
        }
    };
    Ok(Grouping {
        column: column.to_string(),
        kind: kind.to_string(),
        bucket,
    })
}

/// A value SQLite hands the key function.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Held<'a> {
    Null,
    Integer(i64),
    Real(f64),
    Text(&'a str),
}

/// Below 2^63, so a whole real converts to an integer exactly.
const WHOLE_BOUND: f64 = 9_223_372_036_854_775_808.0;

fn whole(real: f64) -> Option<i64> {
    (real.fract() == 0.0 && real.abs() < WHOLE_BOUND).then_some(real as i64)
}

fn number_text(value: &Value) -> Option<String> {
    if let Some(value) = value.as_i64() {
        return Some(value.to_string());
    }
    let value = value.as_f64()?;
    Some(match whole(value) {
        Some(value) => value.to_string(),
        None => crate::number::text(value),
    })
}

fn quoted(text: &str) -> String {
    Value::String(text.to_string()).to_string()
}

/// The value as `json_type` and `json_extract` read it; a whole number past 64 bits reads as a real.
fn value_of(json_type: &str, raw: Held<'_>) -> Option<Value> {
    Some(match (json_type, raw) {
        ("text", Held::Text(text)) => Value::String(text.to_string()),
        ("integer", Held::Integer(value)) => Value::from(value),
        ("integer" | "real", Held::Real(value)) => {
            Value::Number(serde_json::Number::from_f64(value)?)
        }
        ("true", _) => Value::Bool(true),
        ("false", _) => Value::Bool(false),
        _ => return None,
    })
}

impl Grouping {
    /// A `date` or `datetime` column's key reads the value's sort key, and an `item` column's the id the row records.
    pub fn reads_typed(&self) -> bool {
        matches!(
            self.kind.as_str(),
            "date" | "datetime" | crate::schema::ITEM_KIND
        )
    }

    /// The key a row is counted under, as JSON text, or `None` for the null group.
    ///
    /// `json_type` and `raw` are the value as `json_type` and `json_extract` read it. `typed` is a date's or datetime's sort key (`order_value_key_sql`), a date as itself and a datetime as UTC milliseconds, and for an `item` column the id the row records as written to a column of type `item`.
    pub fn key(
        &self,
        zone: &Zone,
        json_type: Option<&str>,
        raw: Held<'_>,
        typed: Held<'_>,
    ) -> Option<String> {
        let value = value_of(json_type?, raw)?;
        if !crate::validation::of_kind(&self.kind, &value) {
            return None;
        }
        match self.kind.as_str() {
            "integer" | "number" => number_text(&value),
            "boolean" => Some(value.to_string()),
            "date" => {
                let Held::Text(date) = typed else {
                    return None;
                };
                match self.bucket {
                    None => Some(quoted(date)),
                    Some(bucket) => bucket_start(date, bucket, zone).map(|start| quoted(&start)),
                }
            }
            "datetime" => {
                let Held::Integer(ms) = typed else {
                    return None;
                };
                let own_date = match raw {
                    Held::Text(text) if text.len() == 10 => Some(text),
                    _ => None,
                };
                match (self.bucket, own_date) {
                    (None, Some(date)) => Some(quoted(date)),
                    (None, None) => Some(quoted(&time::written(ms))),
                    (Some(bucket), Some(date)) => {
                        bucket_start(date, bucket, zone).map(|start| quoted(&start))
                    }
                    (Some(bucket), None) => {
                        let (year, month, day) = civil_from_days(zone.day_of(ms));
                        let date = format!("{}-{month:02}-{day:02}", time::year_text(year));
                        bucket_start(&date, bucket, zone).map(|start| quoted(&start))
                    }
                }
            }
            crate::schema::ITEM_KIND => match (raw, typed) {
                (Held::Text(id), Held::Text(recorded)) if id == recorded => Some(quoted(id)),
                _ => None,
            },
            _ => value.as_str().map(quoted),
        }
    }
}

/// `KEY_FUNCTION(level, json_type, raw, typed, outer)` for grouping `level`, the caller writing each value of the column and, for the inner grouping, the outer key's number.
pub fn key_sql<S: Sink>(
    out: &mut S,
    level: usize,
    grouping: &Grouping,
    held: impl Fn(&mut S),
    kind: impl Fn(&mut S),
    typed: impl Fn(&mut S),
    outer: impl Fn(&mut S),
) {
    out.push(&format!("{KEY_FUNCTION}({level}, "));
    kind(out);
    out.push(", ");
    held(out);
    out.push(", ");
    if grouping.reads_typed() {
        typed(out);
    } else {
        out.push("NULL");
    }
    out.push(", ");
    if level == 0 {
        out.push("NULL");
    } else {
        outer(out);
    }
    out.push(")");
}

/// A read met more than [`MAX_GROUPS`] groups.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TooMany;

/// The groups a read meets, each numbered as it first appears so SQL groups by a small integer, and refused at the first group past [`MAX_GROUPS`].
#[derive(Debug)]
pub struct Keys {
    groupings: Vec<Grouping>,
    zone: Zone,
    numbers: HashMap<(Option<i64>, String), i64>,
    placed: Vec<(Option<i64>, String)>,
}

impl Keys {
    pub fn new(groupings: Vec<Grouping>, zone: Zone) -> Self {
        Keys {
            groupings,
            zone,
            numbers: HashMap::new(),
            placed: Vec::new(),
        }
    }

    /// The number of the group a value falls in at `level`, within the outer group numbered `outer` for the inner level; the null group is a group too.
    pub fn number(
        &mut self,
        level: usize,
        outer: Option<i64>,
        json_type: Option<&str>,
        raw: Held<'_>,
        typed: Held<'_>,
    ) -> Result<i64, TooMany> {
        let grouping = self.groupings.get(level).ok_or(TooMany)?;
        let text = grouping
            .key(&self.zone, json_type, raw, typed)
            .unwrap_or_else(|| "null".into());
        let place = (if level == 0 { None } else { outer }, text);
        if let Some(number) = self.numbers.get(&place) {
            return Ok(*number);
        }
        if self.placed.len() >= MAX_GROUPS {
            return Err(TooMany);
        }
        let number = self.placed.len() as i64;
        self.placed.push(place.clone());
        self.numbers.insert(place, number);
        Ok(number)
    }

    fn key(&self, number: i64) -> Value {
        usize::try_from(number)
            .ok()
            .and_then(|at| self.placed.get(at))
            .and_then(|(_, text)| serde_json::from_str(text).ok())
            .unwrap_or(Value::Null)
    }

    fn outer_of(&self, number: i64) -> Option<i64> {
        usize::try_from(number)
            .ok()
            .and_then(|at| self.placed.get(at))
            .and_then(|(outer, _)| *outer)
    }
}

/// One group as SQL counted it: the number [`Keys::number`] gave its key, its count and its totals as answered.
#[derive(Clone, Debug)]
pub struct Counted {
    pub number: i64,
    pub row_count: Value,
    pub totals: Map<String, Value>,
}

fn arranged(mut groups: Vec<(Value, Value)>) -> Vec<Value> {
    groups.sort_by(|(a, _), (b, _)| compare_keys(a, b));
    groups.into_iter().map(|(_, group)| group).collect()
}

fn group_of(key: &Value, counted: &Counted) -> Value {
    let mut group = Map::new();
    group.insert("key".into(), key.clone());
    group.insert("row_count".into(), counted.row_count.clone());
    group.insert("totals".into(), Value::Object(counted.totals.clone()));
    Value::Object(group)
}

/// The answer: `row_count` and `totals` over every row selected, and the groups in key order, the null group last, each outer group holding its inner ones where the read names two groupings.
pub fn answer(
    keys: &Keys,
    row_count: Value,
    totals: Map<String, Value>,
    outer: &[Counted],
    inner: &[Counted],
) -> Value {
    let nested = keys.groupings.len() > 1;
    let mut within: HashMap<i64, Vec<(Value, Value)>> = HashMap::new();
    for counted in inner {
        let key = keys.key(counted.number);
        if let Some(outer) = keys.outer_of(counted.number) {
            within
                .entry(outer)
                .or_default()
                .push((key.clone(), group_of(&key, counted)));
        }
    }
    let groups: Vec<(Value, Value)> = outer
        .iter()
        .map(|counted| {
            let key = keys.key(counted.number);
            let mut group = group_of(&key, counted);
            if nested {
                group["groups"] =
                    Value::Array(arranged(within.remove(&counted.number).unwrap_or_default()));
            }
            (key, group)
        })
        .collect();
    let mut answer = Map::new();
    answer.insert("row_count".into(), row_count);
    answer.insert("totals".into(), Value::Object(totals));
    answer.insert("groups".into(), Value::Array(arranged(groups)));
    Value::Object(answer)
}

pub fn too_many_rows() -> Refused {
    refused(
        "filter",
        format!(
            "The filter selects more than {MAX_ROWS} rows, too many to group. Name a narrower filter."
        ),
    )
}

pub fn too_many_groups() -> Refused {
    refused(
        "group",
        format!(
            "The rows fall in more than {MAX_GROUPS} groups, too many to answer. Group by fewer columns, a larger bucket or a narrower filter."
        ),
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn columns() -> Map<String, Value> {
        json!({
            "on": { "type": "date" },
            "at": { "type": "datetime" },
            "amount": { "type": "number" },
            "count": { "type": "integer" },
            "paid": { "type": "boolean" },
            "category": { "type": "enum", "enum_values": ["food"] },
            "who": { "type": "item" },
        })
        .as_object()
        .cloned()
        .unwrap()
    }

    fn one(by: &str, bucket: Option<&str>) -> Grouping {
        let mut entry = json!({ "by": by });
        if let Some(bucket) = bucket {
            entry["bucket"] = json!(bucket);
        }
        groupings(Some(&json!([entry])), &columns())
            .unwrap()
            .remove(0)
    }

    #[test]
    fn a_body_is_read_or_refused_naming_the_field_at_fault() {
        let refuse = |body: Value| {
            asked(body.as_object().unwrap(), &columns())
                .map(|_| ())
                .unwrap_err()
                .field
        };
        assert_eq!(refuse(json!({ "group": [] })), "group");
        assert_eq!(
            refuse(
                json!({ "group": [{"by": "values.on"}, {"by": "values.at"}, {"by": "values.amount"}] })
            ),
            "group"
        );
        assert_eq!(refuse(json!({ "group": ["values.on"] })), "group.0");
        assert_eq!(
            refuse(json!({ "group": [{"by": "values.nope"}] })),
            "group.0.by"
        );
        assert_eq!(
            refuse(json!({ "group": [{"by": "values.on"}, {"by": "title"}] })),
            "group.1.by"
        );
        assert_eq!(
            refuse(json!({ "group": [{"by": "values.amount", "bucket": "month"}] })),
            "group.0.bucket"
        );
        assert_eq!(
            refuse(json!({ "group": [{"by": "values.on", "bucket": "quarter"}] })),
            "group.0.bucket"
        );
        assert_eq!(
            refuse(json!({ "group": [{"by": "values.on", "order": []}] })),
            "group.0.order"
        );
        assert_eq!(
            refuse(json!({ "group": [{"by": "values.on"}], "hidden": [] })),
            "hidden"
        );
        assert_eq!(
            refuse(json!({ "group": [{"by": "values.on"}], "time_zone": "Mars/Base" })),
            "time_zone"
        );
        let read = asked(
            json!({ "group": [{"by": "values.at", "bucket": "week"}, {"by": "values.category"}], "filter": "values.amount gt 1", "time_zone": "Europe/London" })
                .as_object()
                .unwrap(),
            &columns(),
        )
        .unwrap();
        assert_eq!(read.groupings[0].bucket, Some(DateBucket::Week));
        assert_eq!(read.groupings[1].kind, "enum");
        assert_eq!(read.filter.as_deref(), Some("values.amount gt 1"));
    }

    #[test]
    fn equal_numbers_share_a_key_and_an_integer_column_keys_only_whole_numbers() {
        let utc = Zone::UTC;
        let number = one("values.amount", None);
        let integer = one("values.count", None);
        let key =
            |g: &Grouping, kind: &str, raw: Held<'_>| g.key(&utc, Some(kind), raw, Held::Null);
        assert_eq!(
            key(&number, "integer", Held::Integer(1)).as_deref(),
            Some("1")
        );
        assert_eq!(key(&number, "real", Held::Real(1.0)).as_deref(), Some("1"));
        assert_eq!(key(&number, "real", Held::Real(-0.0)).as_deref(), Some("0"));
        assert_eq!(
            key(&number, "real", Held::Real(0.1)).as_deref(),
            Some("0.1")
        );
        assert_eq!(
            key(&number, "real", Held::Real(1e300)).as_deref(),
            Some("1e+300")
        );
        assert_eq!(key(&number, "text", Held::Text("1")), None);
        assert_eq!(key(&integer, "real", Held::Real(2.5)), None);
        assert_eq!(key(&integer, "real", Held::Real(2.0)).as_deref(), Some("2"));
        assert_eq!(key(&integer, "true", Held::Integer(1)), None);
        let paid = one("values.paid", None);
        assert_eq!(
            key(&paid, "false", Held::Integer(0)).as_deref(),
            Some("false")
        );
        assert_eq!(key(&paid, "integer", Held::Integer(0)), None);
        let category = one("values.category", None);
        assert_eq!(
            key(&category, "text", Held::Text("a \"b\"")).as_deref(),
            Some("\"a \\\"b\\\"\"")
        );
        assert_eq!(key(&category, "integer", Held::Integer(3)), None);
    }

    #[test]
    fn a_datetime_buckets_by_its_local_date_and_a_date_by_its_own() {
        let london = Zone::named("Europe/London").unwrap();
        let new_york = Zone::named("America/New_York").unwrap();
        let ms = |text: &str| time::epoch_ms(text).unwrap();
        let at = |bucket: &str, zone: &Zone, raw: &str| {
            one("values.at", Some(bucket)).key(
                zone,
                Some("text"),
                Held::Text(raw),
                Held::Integer(ms(raw)),
            )
        };
        assert_eq!(
            at("day", &london, "2026-03-28T23:30:00Z").as_deref(),
            Some("\"2026-03-28\"")
        );
        assert_eq!(
            at("day", &london, "2026-06-28T23:30:00Z").as_deref(),
            Some("\"2026-06-29\"")
        );
        assert_eq!(
            at("day", &new_york, "2026-03-01T02:00:00Z").as_deref(),
            Some("\"2026-02-28\"")
        );
        assert_eq!(
            at("month", &new_york, "2026-03-01T02:00:00Z").as_deref(),
            Some("\"2026-02-01\"")
        );
        assert_eq!(
            at("week", &Zone::UTC, "2026-03-29T12:00:00Z").as_deref(),
            Some("\"2026-03-23\"")
        );
        assert_eq!(
            at("day", &new_york, "2026-03-01").as_deref(),
            Some("\"2026-03-01\"")
        );
        let exact = one("values.at", None);
        let instant = |raw: &str| {
            exact.key(
                &london,
                Some("text"),
                Held::Text(raw),
                Held::Integer(ms(raw)),
            )
        };
        assert_eq!(
            instant("2026-01-01T10:00:00+05:00"),
            instant("2026-01-01T05:00:00Z")
        );
        assert_eq!(
            exact.key(&london, Some("text"), Held::Text("later"), Held::Null),
            None
        );
        let on = one("values.on", Some("year"));
        assert_eq!(
            on.key(
                &new_york,
                Some("text"),
                Held::Text("2026-05-05"),
                Held::Text("2026-05-05")
            )
            .as_deref(),
            Some("\"2026-01-01\"")
        );
        assert_eq!(
            on.key(
                &new_york,
                Some("text"),
                Held::Text("2026-02-30"),
                Held::Null
            ),
            None
        );
    }

    #[test]
    fn a_key_is_only_a_value_the_column_takes_and_an_item_id_only_as_recorded() {
        let utc = Zone::UTC;
        let key = |by: &str, kind: &str, raw: Held<'_>, typed: Held<'_>| {
            one(by, None).key(&utc, Some(kind), raw, typed)
        };
        assert_eq!(
            key("values.amount", "integer", Held::Real(1e19), Held::Null).as_deref(),
            Some("10000000000000000000")
        );
        assert_eq!(
            key(
                "values.count",
                "integer",
                Held::Integer(9_007_199_254_740_992),
                Held::Null
            ),
            None
        );
        assert_eq!(
            key(
                "values.count",
                "integer",
                Held::Integer(9_007_199_254_740_991),
                Held::Null
            )
            .as_deref(),
            Some("9007199254740991")
        );
        let late = "2026-04-01T24:00:00Z";
        assert_eq!(
            key("values.at", "text", Held::Text(late), Held::Integer(0)),
            None
        );
        let id = "01890a5d-ac96-774b-bcce-b302099a8057";
        assert_eq!(
            key("values.who", "text", Held::Text(id), Held::Text(id)),
            Some(quoted(id))
        );
        assert_eq!(key("values.who", "text", Held::Text(id), Held::Null), None);
        assert_eq!(
            key(
                "values.who",
                "text",
                Held::Text("plain text"),
                Held::Text("plain text")
            ),
            None
        );
        assert_eq!(
            key(
                "values.at",
                "text",
                Held::Text("2026-03-01"),
                Held::Integer(time::epoch_ms("2026-03-01").unwrap())
            )
            .as_deref(),
            Some("\"2026-03-01\"")
        );
    }

    fn two() -> Vec<Grouping> {
        groupings(
            Some(&json!([{ "by": "values.category" }, { "by": "values.count" }])),
            &columns(),
        )
        .unwrap()
    }

    #[test]
    fn groups_answer_in_key_order_the_null_group_last_each_holding_its_own() {
        let mut keys = Keys::new(two(), Zone::UTC);
        let mut row = |category: Option<&str>, count: Option<i64>| {
            let outer = match category {
                Some(text) => keys.number(0, None, Some("text"), Held::Text(text), Held::Null),
                None => keys.number(0, None, None, Held::Null, Held::Null),
            }
            .unwrap();
            let inner = match count {
                Some(n) => keys.number(
                    1,
                    Some(outer),
                    Some("integer"),
                    Held::Integer(n),
                    Held::Null,
                ),
                None => keys.number(1, Some(outer), None, Held::Null, Held::Null),
            }
            .unwrap();
            (outer, inner)
        };
        let rows = [
            row(None, Some(1)),
            row(Some("b"), None),
            row(Some("a"), Some(10)),
            row(Some("a"), Some(2)),
            row(Some("a"), Some(10)),
        ];
        assert_eq!(rows[2], rows[4]);
        assert_ne!(rows[0].1, row(Some("b"), Some(1)).1);
        let counted = |number: i64| Counted {
            number,
            row_count: json!(1),
            totals: Map::new(),
        };
        let outer: Vec<Counted> = [rows[0].0, rows[1].0, rows[2].0].map(counted).into();
        let inner: Vec<Counted> = rows
            .iter()
            .take(4)
            .map(|(_, inner)| counted(*inner))
            .collect();
        let answered = answer(&keys, json!(5), Map::new(), &outer, &inner);
        let keys_of = |groups: &Value| -> Vec<Value> {
            groups
                .as_array()
                .unwrap()
                .iter()
                .map(|g| g["key"].clone())
                .collect()
        };
        assert_eq!(
            keys_of(&answered["groups"]),
            [json!("a"), json!("b"), Value::Null]
        );
        assert_eq!(
            keys_of(&answered["groups"][0]["groups"]),
            [json!(2), json!(10)]
        );
        assert_eq!(keys_of(&answered["groups"][1]["groups"]), [Value::Null]);
        assert_eq!(keys_of(&answered["groups"][2]["groups"]), [json!(1)]);
        let flat = Keys::new(two()[..1].to_vec(), Zone::UTC);
        let answered = answer(&flat, json!(0), Map::new(), &[], &[]);
        assert_eq!(answered["groups"], json!([]));
    }

    #[test]
    fn the_group_past_the_limit_is_refused_as_it_appears_counting_both_levels() {
        let mut keys = Keys::new(two(), Zone::UTC);
        let outer = keys
            .number(0, None, Some("text"), Held::Text("food"), Held::Null)
            .unwrap();
        for n in 0..(MAX_GROUPS as i64 - 1) {
            keys.number(
                1,
                Some(outer),
                Some("integer"),
                Held::Integer(n),
                Held::Null,
            )
            .unwrap();
        }
        assert!(
            keys.number(
                1,
                Some(outer),
                Some("integer"),
                Held::Integer(0),
                Held::Null
            )
            .is_ok()
        );
        assert_eq!(
            keys.number(
                1,
                Some(outer),
                Some("integer"),
                Held::Integer(-1),
                Held::Null
            ),
            Err(TooMany)
        );
        assert_eq!(
            keys.number(0, None, Some("text"), Held::Text("rent"), Held::Null),
            Err(TooMany)
        );
    }
}
