//! Logged item types let each recipient withhold references outside its reach.

use std::collections::HashMap;

use serde_json::{Map, Value, json};

use marfa_rules::fingerprint;

use super::{Changed, Named, unrecorded};
use crate::app::access::Caller;
use crate::app::events::Event;
use crate::app::items::Host;
use crate::app::refusal::{Refusal, Result};
use crate::app::unit::Unit;

pub const ROWS_CHANGED: &str = "rows.changed";

pub(super) const VALUES_CAP: usize = 65_536;
// Kept in the log beside a row's values; a frame carries neither.
const ITEM_TYPES: &str = "item_types";
const ITEM_SOURCES: &str = "item_sources";

pub(super) struct Announced<'a> {
    pub host: &'a Host,
    pub table: &'a str,
    pub batch: &'a str,
    pub undoes: Option<&'a str>,
    pub at: &'a str,
    pub changed: &'a [(String, Changed)],
    pub referenced: &'a HashMap<String, Option<Named>>,
    pub items: &'a [&'a str],
    pub ids_only: bool,
}

fn logged_rows(announced: &Announced<'_>) -> (Vec<Value>, bool) {
    let mut bytes = 0;
    for (_, change) in announced.changed {
        if let Changed::Held { values, .. } = change {
            bytes += serde_json::to_vec(values).map_or(usize::MAX, |text| text.len());
        }
    }
    let included = !announced.ids_only && bytes <= VALUES_CAP;
    let rows = announced
        .changed
        .iter()
        .map(|(id, change)| match change {
            Changed::Deleted => json!({ "id": id, "deleted": true }),
            Changed::Held { .. } if !included => json!({ "id": id }),
            Changed::Held {
                values,
                refs,
                version,
                fingerprint,
            } => {
                let mut row = Map::new();
                row.insert("id".into(), id.clone().into());
                row.insert("values".into(), Value::Object(values.clone()));
                row.insert("version".into(), (*version).into());
                row.insert("fingerprint".into(), fingerprint::text(fingerprint).into());
                let mut named = Map::new();
                let mut sources = Map::new();
                for (column, target) in refs {
                    let Some(target) = target.as_str() else {
                        continue;
                    };
                    let found = announced.referenced.get(target).cloned().flatten();
                    match found {
                        Some((type_id, source)) => {
                            named.insert(column.clone(), type_id.into());
                            sources.insert(column.clone(), source.into());
                        }
                        None => {
                            named.insert(column.clone(), Value::Null);
                        }
                    }
                }
                for column in unrecorded(announced.items, values, refs) {
                    named.insert(column.to_string(), Value::Null);
                }
                if !named.is_empty() {
                    row.insert(ITEM_TYPES.into(), Value::Object(named));
                }
                if !sources.is_empty() {
                    row.insert(ITEM_SOURCES.into(), Value::Object(sources));
                }
                Value::Object(row)
            }
        })
        .collect();
    (rows, included)
}

pub(super) fn announce(unit: &Unit<'_, '_>, announced: &Announced<'_>) -> Result<()> {
    let host = announced.host;
    let (rows, included) = logged_rows(announced);
    let mut payload = json!({
        "item": { "id": host.id, "type": host.type_id, "source": host.source },
        "table": announced.table,
        "batch": announced.batch,
        "last_activity_at": announced.at,
        "rows": rows,
    });
    if let Some(object) = payload.as_object_mut() {
        if !included {
            object.insert("values_included".into(), false.into());
        }
        if let Some(undoes) = announced.undoes {
            object.insert("undoes".into(), undoes.into());
        }
    }
    let printed = marfa_rules::number::to_vec(&payload)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .ok_or_else(|| Refusal::internal("a rows event did not print"))?;
    unit.announce(&Event {
        event_type: ROWS_CHANGED,
        item_id: &host.id,
        type_id: &host.type_id,
        source: &host.source,
        payload: printed,
    })
}

pub fn judged(
    caller: &Caller,
    own: bool,
    mut body: Map<String, Value>,
) -> Option<Map<String, Value>> {
    body.get("item")?.get("type")?.as_str()?;
    body.get("table")?.as_str()?;
    let Some(Value::Array(rows)) = body.get_mut("rows") else {
        return None;
    };
    for row in rows {
        let row = row.as_object_mut()?;
        row.get("id")?.as_str()?;
        if row.contains_key("version") {
            row.entry("fingerprint").or_insert(Value::Null);
        }
        let sources = match row.remove(ITEM_SOURCES) {
            None => Map::new(),
            Some(Value::Object(sources)) => sources,
            Some(_) => return None,
        };
        let named = match row.remove(ITEM_TYPES) {
            None => continue,
            Some(Value::Object(named)) => named,
            Some(_) => return None,
        };
        let mut withheld = Vec::new();
        if let Some(Value::Object(values)) = row.get_mut("values") {
            for (column, type_id) in named {
                let source = sources.get(&column).and_then(Value::as_str);
                let sees = match (type_id.as_str(), source) {
                    (Some(type_id), Some(source)) if own => caller.may_read_item(type_id, source),
                    (Some(type_id), _) => caller.may_read_type(type_id),
                    (None, _) => caller.may_read_every_type(),
                };
                if !sees {
                    values.shift_remove(&column);
                    withheld.push(Value::String(column));
                }
            }
        }
        if !withheld.is_empty() {
            row.insert("fingerprint".into(), Value::Null);
            row.insert("withheld".into(), Value::Array(withheld));
        }
    }
    Some(body)
}
