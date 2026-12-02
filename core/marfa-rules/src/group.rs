//! A saved view's `group`, as a working copy and the server both answer it.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::catalog::STATUS_GROUPS;
use crate::recurrence::{DAY, Zone, week_start};
use crate::time::{self, civil_from_days, days_from_civil};

/// A calendar bucket a date groups by, each named by the first date it holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DateBucket {
    Day,
    /// Weeks begin on Monday.
    Week,
    Month,
    Year,
}

impl DateBucket {
    pub fn named(name: &str) -> Option<DateBucket> {
        match name {
            "day" => Some(DateBucket::Day),
            "week" => Some(DateBucket::Week),
            "month" => Some(DateBucket::Month),
            "year" => Some(DateBucket::Year),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bucket {
    Date(DateBucket),
    Presence,
}

/// An `edge[<type>]` or `backref[<type>]` field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EdgeField<'a> {
    pub backref: bool,
    pub edge_type: &'a str,
}

/// A view's `group` read and judged, borrowing from its settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grouping<'a> {
    pub by: Option<&'a str>,
    pub bucket: Option<Bucket>,
}

impl<'a> Grouping<'a> {
    /// The refusal names the setting and its value.
    pub fn read(group: Option<&'a Value>) -> Result<Grouping<'a>, String> {
        let by = named_setting(group, "by")?;
        let bucket = named_setting(group, "bucket")?;
        if let Some(field) = by
            && !groups_by(field)
        {
            return Err(format!("unsupported group.by {field:?}"));
        }
        let bucket = match bucket {
            None => None,
            Some(name) => Some(match (DateBucket::named(name), name) {
                (Some(date), _) => {
                    if !by.is_some_and(|field| {
                        matches!(field, "created_at" | "updated_at" | "occurred_at")
                            || field.starts_with("properties.")
                    }) {
                        return Err(format!(
                            "group.bucket {name:?} requires a date field in group.by"
                        ));
                    }
                    Bucket::Date(date)
                }
                (None, "presence") => {
                    if !by.is_some_and(|field| {
                        field == "tags"
                            || field.starts_with("properties.")
                            || edge_field(field).is_some()
                    }) {
                        return Err(
                            "group.bucket \"presence\" requires tags, a property or an edge type in group.by"
                                .into(),
                        );
                    }
                    Bucket::Presence
                }
                (None, other) => return Err(format!("unsupported group.bucket {other:?}")),
            }),
        };
        Ok(Grouping { by, bucket })
    }

    pub fn date_bucket(&self) -> Option<DateBucket> {
        match self.bucket {
            Some(Bucket::Date(date)) => Some(date),
            _ => None,
        }
    }

    pub fn edge(&self) -> Option<EdgeField<'a>> {
        self.by.and_then(edge_field)
    }

    /// Whether the key reads an item's properties, which a copy must hold readable.
    pub fn reads_properties(&self) -> bool {
        self.by.is_some_and(|field| {
            matches!(field, "title" | "status_group") || field.starts_with("properties.")
        })
    }
}

fn named_setting<'a>(group: Option<&'a Value>, name: &str) -> Result<Option<&'a str>, String> {
    match group.and_then(|g| g.get(name)) {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text)),
        Some(other) => Err(format!("unsupported group.{name} {other}")),
    }
}

fn groups_by(field: &str) -> bool {
    matches!(
        field,
        "tags"
            | "title"
            | "created_at"
            | "updated_at"
            | "occurred_at"
            | "type"
            | "state"
            | "tier"
            | "source"
            | "status_group"
    ) || edge_field(field).is_some()
        || (field.starts_with("properties.") && property_name(field).is_ok())
}

pub fn edge_field(field: &str) -> Option<EdgeField<'_>> {
    let (backref, rest) = if let Some(rest) = field.strip_prefix("edge[") {
        (false, rest)
    } else {
        (true, field.strip_prefix("backref[")?)
    };
    let name = rest.strip_suffix(']')?;
    (!name.is_empty() && !name.contains([']', '[']) && !name.chars().any(char::is_whitespace))
        .then_some(EdgeField {
            backref,
            edge_type: name,
        })
}

/// The `<name>` of a `properties.<name>` field: a letter or underscore, then letters, digits and underscores.
pub fn property_name(field: &str) -> Result<&str, String> {
    let name = field
        .strip_prefix("properties.")
        .ok_or_else(|| "a property field starts with properties.".to_string())?;
    let mut bytes = name.bytes();
    if !bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        || !bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(format!("invalid property field {field:?}"));
    }
    Ok(name)
}

/// The day since 1970-01-01 a stored date or timestamp falls on in `zone`; a date alone names its own day.
pub fn day_of_text(text: &str, zone: &Zone) -> Option<i64> {
    if text.len() == 10 {
        return time::epoch_ms(text).map(|ms| ms.div_euclid(DAY * 1000));
    }
    time::epoch_ms(text).map(|ms| zone.day_of(ms))
}

/// The first date of the bucket `text` falls in, as `YYYY-MM-DD`, or `None` where it is no date.
pub fn bucket_start(text: &str, bucket: DateBucket, zone: &Zone) -> Option<String> {
    let day = day_of_text(text, zone)?;
    let (year, month, day_of_month) = civil_from_days(match bucket {
        DateBucket::Week => week_start(day, 0),
        DateBucket::Month => {
            let (year, month, _) = civil_from_days(day);
            days_from_civil(year, month, 1)
        }
        DateBucket::Year => days_from_civil(civil_from_days(day).0, 1, 1),
        DateBucket::Day => day,
    });
    Some(format!(
        "{}-{month:02}-{day_of_month:02}",
        time::year_text(year)
    ))
}

/// A group key for a date value: its bucket's first date, or `null` for a missing or invalid date.
pub fn date_key(value: &Value, bucket: DateBucket, zone: &Zone) -> Value {
    value
        .as_str()
        .and_then(|text| bucket_start(text, bucket, zone))
        .map_or(Value::Null, Value::String)
}

/// Equal numbers name one group whether stored as an integer or a real.
pub fn group_identity(value: &Value) -> String {
    match value {
        Value::Number(number) => match number.as_f64().filter(|_| number.is_f64()) {
            Some(real) => format!("number:{}", if real == 0.0 { 0.0 } else { real }),
            None => format!("number:{number}"),
        },
        _ => value.to_string(),
    }
}

/// Booleans and numbers first by value with `false` before `true`, then text by its bytes, then `null`.
pub fn compare_keys(a: &Value, b: &Value) -> Ordering {
    let rank = |v: &Value| match v {
        Value::Bool(_) | Value::Number(_) => 0,
        Value::String(_) => 1,
        _ => 2,
    };
    let number = |v: &Value| {
        v.as_f64()
            .unwrap_or_else(|| if v == &Value::Bool(true) { 1.0 } else { 0.0 })
    };
    rank(a).cmp(&rank(b)).then_with(|| match (a, b) {
        (Value::String(a), Value::String(b)) => a.cmp(b),
        _ => number(a)
            .total_cmp(&number(b))
            .then_with(|| a.to_string().cmp(&b.to_string())),
    })
}

/// `not_started`, `in_progress`, `completed`, `canceled`, then no status.
pub fn status_rank(key: &Value) -> usize {
    key.as_str()
        .and_then(|group| STATUS_GROUPS.iter().position(|named| *named == group))
        .unwrap_or(STATUS_GROUPS.len())
}

/// The values a `group` setting lists under `name`, such as `order` or `hidden`.
fn listed<'a>(group: Option<&'a Value>, name: &str) -> impl Iterator<Item = &'a Value> {
    group
        .and_then(|g| g.get(name))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

/// The groups `group.hidden` leaves, counted so far, each under the key it was first counted with.
#[derive(Debug, Default)]
pub struct Tally {
    hidden: HashSet<String>,
    groups: HashMap<String, (Value, u64)>,
}

impl Tally {
    pub fn new(group: Option<&Value>) -> Tally {
        Tally {
            hidden: listed(group, "hidden").map(group_identity).collect(),
            groups: HashMap::new(),
        }
    }

    /// `None` where a count would pass its range; a hidden key is not counted.
    pub fn add(&mut self, key: Value, count: u64) -> Option<()> {
        let identity = group_identity(&key);
        if self.hidden.contains(&identity) {
            return Some(());
        }
        let entry = self.groups.entry(identity).or_insert((key, 0));
        entry.1 = entry.1.checked_add(count)?;
        Some(())
    }

    /// The number of groups counted, leaving out hidden ones.
    pub fn len(&self) -> usize {
        self.groups.len()
    }

    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    /// The groups, those `group.order` names first in its order, then the rest in key order.
    pub fn arranged(self, group: Option<&Value>, by: Option<&str>) -> Vec<(Value, u64)> {
        let mut order = HashMap::new();
        for (index, key) in listed(group, "order").enumerate() {
            order.entry(group_identity(key)).or_insert(index);
        }
        let mut rows: Vec<(String, Value, u64)> = self
            .groups
            .into_iter()
            .map(|(identity, (key, count))| (identity, key, count))
            .collect();
        let rank = |identity: &str| order.get(identity).copied().unwrap_or(usize::MAX);
        rows.sort_by(|a, b| {
            rank(&a.0).cmp(&rank(&b.0)).then_with(|| match by {
                Some("status_group") => status_rank(&a.1).cmp(&status_rank(&b.1)),
                _ => compare_keys(&a.1, &b.1),
            })
        });
        rows.into_iter()
            .map(|(_, key, count)| (key, count))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_bucket_names_its_first_date_and_a_week_begins_on_monday() {
        let london = Zone::named("Europe/London").unwrap();
        for (bucket, expected) in [
            (DateBucket::Day, "2026-03-29"),
            (DateBucket::Week, "2026-03-23"),
            (DateBucket::Month, "2026-03-01"),
            (DateBucket::Year, "2026-01-01"),
        ] {
            assert_eq!(
                bucket_start("2026-03-29T00:30:00Z", bucket, &london).as_deref(),
                Some(expected)
            );
        }
        assert_eq!(
            bucket_start("2026-03-29T23:30:00Z", DateBucket::Day, &london).as_deref(),
            Some("2026-03-30")
        );
        assert_eq!(
            bucket_start("2026-03-29T23:30:00Z", DateBucket::Day, &Zone::UTC).as_deref(),
            Some("2026-03-29")
        );
        assert_eq!(
            date_key(&json!("not a date"), DateBucket::Day, &london),
            Value::Null
        );
        assert_eq!(date_key(&json!(5), DateBucket::Day, &london), Value::Null);
    }

    #[test]
    fn equal_numbers_share_a_group_and_a_boolean_does_not() {
        let mut tally = Tally::default();
        tally.add(json!(1), 1).unwrap();
        tally.add(json!(1.0), 2).unwrap();
        tally.add(json!(true), 1).unwrap();
        tally.add(Value::Null, 1).unwrap();
        tally.add(json!("a"), 1).unwrap();
        assert_eq!(
            tally.arranged(None, None),
            vec![
                (json!(1), 3),
                (json!(true), 1),
                (json!("a"), 1),
                (Value::Null, 1)
            ]
        );
        let mut full = Tally::default();
        full.add(json!(1), u64::MAX).unwrap();
        assert!(full.add(json!(1), 1).is_none());
    }

    #[test]
    fn order_comes_first_hidden_leaves_and_status_groups_follow_their_words() {
        let group = json!({"order": ["completed", null], "hidden": ["canceled"]});
        let mut tally = Tally::new(Some(&group));
        for key in [
            json!("canceled"),
            json!("not_started"),
            json!("completed"),
            Value::Null,
        ] {
            tally.add(key, 1).unwrap();
        }
        assert_eq!(tally.len(), 3, "a hidden key is not counted");
        let keys: Vec<Value> = tally
            .arranged(Some(&group), Some("status_group"))
            .into_iter()
            .map(|(key, _)| key)
            .collect();
        assert_eq!(
            keys,
            [json!("completed"), Value::Null, json!("not_started")]
        );
    }

    #[test]
    fn a_group_setting_is_read_or_refused_by_name() {
        let read = |group: Value| {
            Grouping::read(Some(&group)).map(|g| (g.by.map(str::to_string), g.bucket))
        };
        assert_eq!(
            read(json!({"by": "occurred_at", "bucket": "week"})),
            Ok((
                Some("occurred_at".into()),
                Some(Bucket::Date(DateBucket::Week))
            ))
        );
        assert_eq!(
            read(json!({"by": "edge[about]", "bucket": "presence"})),
            Ok((Some("edge[about]".into()), Some(Bucket::Presence)))
        );
        assert_eq!(
            read(json!({"by": "layout"})),
            Err("unsupported group.by \"layout\"".into())
        );
        assert_eq!(
            read(json!({"by": "title", "bucket": "day"})),
            Err("group.bucket \"day\" requires a date field in group.by".into())
        );
        assert_eq!(read(json!({"by": 3})), Err("unsupported group.by 3".into()));
        assert_eq!(
            edge_field("backref[parent-of]"),
            Some(EdgeField {
                backref: true,
                edge_type: "parent-of"
            })
        );
        assert_eq!(edge_field("edge[]"), None);
    }
}
