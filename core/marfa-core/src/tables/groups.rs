//! Totals by group over a table the copy holds, as `POST /items/{id}/tables/{table}/groups` answers them.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use marfa_rules::filter::sql::{self, Adding, Bind, Sink};
use marfa_rules::row_groups::{
    self, Counted, Grouping, Held, KEY_FUNCTION, Keys, MAX_ROWS, Refused,
};
use rusqlite::functions::{Context, FunctionFlags};
use rusqlite::types::{Value as Bound, ValueRef};
use rusqlite::{Connection, params_from_iter};
use serde_json::{Map, Value};

use super::{
    aggregate, bound_json, columns, expression, local_table, marked, refused, total_value,
};
use crate::error::CoreError;
use crate::filter::Compiled;
use crate::{Core, Result};

const KEY_ARGUMENTS: i32 = 5;

fn refusal(refused_by: Refused) -> CoreError {
    refused(&refused_by.field, refused_by.message)
}

fn held(value: ValueRef<'_>) -> Held<'_> {
    match value {
        ValueRef::Integer(n) => Held::Integer(n),
        ValueRef::Real(r) => Held::Real(r),
        ValueRef::Text(bytes) => std::str::from_utf8(bytes).map_or(Held::Null, Held::Text),
        ValueRef::Null | ValueRef::Blob(_) => Held::Null,
    }
}

/// Numbers each row's key through [`Keys`] for as long as the read lasts.
struct Serving<'a> {
    conn: &'a Connection,
    past_limit: Arc<AtomicBool>,
}

impl<'a> Serving<'a> {
    fn start(conn: &'a Connection, keys: Arc<Mutex<Keys>>) -> Result<Self> {
        let past_limit = Arc::new(AtomicBool::new(false));
        let flag = past_limit.clone();
        conn.create_scalar_function(
            KEY_FUNCTION,
            KEY_ARGUMENTS,
            FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
            move |context: &mut Context<'_>| {
                let level = usize::try_from(context.get::<i64>(0)?).unwrap_or(usize::MAX);
                let json_type = match context.get_raw(1) {
                    ValueRef::Text(bytes) => std::str::from_utf8(bytes).ok(),
                    _ => None,
                };
                let outer = context.get::<Option<i64>>(4)?;
                let mut keys = keys.lock().map_err(|_| {
                    rusqlite::Error::UserFunctionError("group keys unavailable".into())
                })?;
                keys.number(
                    level,
                    outer,
                    json_type,
                    held(context.get_raw(2)),
                    held(context.get_raw(3)),
                )
                .map_err(|_| {
                    flag.store(true, Ordering::Relaxed);
                    rusqlite::Error::UserFunctionError("too many groups".into())
                })
            },
        )?;
        Ok(Serving { conn, past_limit })
    }

    /// Every group a query counts, or the refusal of the group past the limit.
    fn counted(&self, query: &Compiled, adding: &[Adding]) -> Result<Vec<Counted>> {
        let bound: Vec<Bound> = query.values.iter().map(bound_json).collect();
        let found: rusqlite::Result<Vec<Vec<Bound>>> =
            self.conn.prepare(&query.text).and_then(|mut statement| {
                statement
                    .query_map(params_from_iter(bound.iter()), |row| {
                        (0..=adding.len() + 1)
                            .map(|at| row.get::<_, Bound>(at))
                            .collect()
                    })?
                    .collect()
            });
        let found = match found {
            Err(_) if self.past_limit.load(Ordering::Relaxed) => {
                return Err(refusal(row_groups::too_many_groups()));
            }
            found => found?,
        };
        found
            .into_iter()
            .map(|row| {
                let mut values = row.into_iter();
                let Some(Bound::Integer(number)) = values.next() else {
                    return Err(CoreError::Decoding("a group read no key".into()));
                };
                let (row_count, totals) = totals_of(&mut values, adding);
                Ok(Counted {
                    number,
                    row_count,
                    totals,
                })
            })
            .collect()
    }
}

impl Drop for Serving<'_> {
    fn drop(&mut self) {
        let _ = self.conn.remove_function(KEY_FUNCTION, KEY_ARGUMENTS);
    }
}

/// The row count and each column's total, read in the order [`totals_sql`] writes them.
pub(super) fn totals_of(
    found: &mut impl Iterator<Item = Bound>,
    adding: &[Adding],
) -> (Value, Map<String, Value>) {
    let row_count = found.next().unwrap_or(Bound::Integer(0));
    let mut totals = Map::new();
    for Adding { name, kind, way } in adding {
        let bound = found.next().unwrap_or(Bound::Null);
        let mut total = Map::new();
        total.insert(way.clone(), total_value(kind, way, &bound));
        totals.insert(name.clone(), Value::Object(total));
    }
    (total_value("integer", "count", &row_count), totals)
}

/// `COUNT(*)` and each column's total, after `head`.
pub(super) fn totals_sql(out: &mut Compiled, head: &str, adding: &[Adding]) {
    out.push(head);
    out.push("COUNT(*)");
    for adding in adding {
        out.push(", ");
        let mut values = Vec::new();
        let text = aggregate(adding, &mut values);
        out.text.push_str(&text);
        out.values.extend(values);
    }
}

fn key_sql(out: &mut Compiled, grouping: &Grouping, level: usize) {
    let column = grouping.column.clone();
    let on_body = |function: &'static str| {
        let column = column.clone();
        move |out: &mut Compiled| {
            out.push(&format!("{function}(r.body, "));
            out.bind(Bind::Text(format!("$.{column}")));
            out.push(")");
        }
    };
    row_groups::key_sql(
        out,
        level,
        grouping,
        on_body("json_extract"),
        on_body("json_type"),
        |out| match grouping.kind.as_str() {
            // The copy holds no record of which values were written as item ids.
            marfa_rules::schema::ITEM_KIND => on_body("json_extract")(out),
            kind => out.push(&marfa_rules::schema::column_key_sql(
                kind,
                &grouping.column,
                "r.body",
            )),
        },
        |out| out.push("r.g0"),
    );
}

/// The rows of `table` that `filter` selects, as a `FROM` clause.
pub(super) fn selection(
    out: &mut Compiled,
    item: &str,
    table: &str,
    filter: Option<&marfa_rules::filter::Expression>,
) -> Result<()> {
    out.push(" FROM table_rows r WHERE r.item_id = ");
    out.bind(Bind::Text(item.into()));
    out.push(" AND r.name = ");
    out.bind(Bind::Text(table.into()));
    if let Some(expression) = filter {
        out.push(" AND ");
        let clause = crate::filter::row_clause(expression, &mut out.values)?;
        out.text.push_str(&clause);
    }
    Ok(())
}

pub(super) fn single(conn: &Connection, query: &Compiled, width: usize) -> Result<Vec<Bound>> {
    let bound: Vec<Bound> = query.values.iter().map(bound_json).collect();
    Ok(
        conn.query_row(&query.text, params_from_iter(bound.iter()), |row| {
            (0..width).map(|at| row.get::<_, Bound>(at)).collect()
        })?,
    )
}

/// Read in one snapshot, which the caller holds open from its check that the copy holds the table whole.
pub(super) fn groups_from_copy(
    tx: &Connection,
    item: &str,
    table: &str,
    definition: &Map<String, Value>,
    body: &Map<String, Value>,
) -> Result<Value> {
    let columns = columns(definition);
    let asked = row_groups::asked(body, &columns).map_err(refusal)?;
    let filter = asked
        .filter
        .as_deref()
        .map(|text| expression(text, &columns))
        .transpose()?;

    let mut count = Compiled::default();
    count.push("SELECT COUNT(*) FROM (SELECT 1");
    selection(&mut count, item, table, filter.as_ref())?;
    count.push(&format!(" LIMIT {})", MAX_ROWS + 1));
    if let Some(Bound::Integer(rows)) = single(tx, &count, 1)?.first()
        && *rows > MAX_ROWS
    {
        return Err(refusal(row_groups::too_many_rows()));
    }

    let adding = sql::adding(&columns);
    let mut whole = Compiled::default();
    totals_sql(&mut whole, "SELECT ", &adding);
    selection(&mut whole, item, table, filter.as_ref())?;
    let (row_count, totals) = totals_of(
        &mut single(tx, &whole, adding.len() + 1)?.into_iter(),
        &adding,
    );

    let groupings = asked.groupings;
    let keys = Arc::new(Mutex::new(Keys::new(groupings.clone(), asked.zone)));
    let serving = Serving::start(tx, keys.clone())?;
    let first = groupings
        .first()
        .ok_or_else(|| CoreError::Decoding("a read named no grouping".into()))?;
    let inner = match groupings.get(1) {
        None => Vec::new(),
        Some(grouping) => {
            let mut query = Compiled::default();
            query.push("SELECT ");
            key_sql(&mut query, grouping, 1);
            totals_sql(&mut query, " AS g, ", &adding);
            // The LIMIT keeps SQLite from flattening the subquery, which would key each row's outer group twice.
            query.push(" FROM (SELECT ");
            key_sql(&mut query, first, 0);
            query.push(" AS g0, r.body AS body");
            selection(&mut query, item, table, filter.as_ref())?;
            query.push(" LIMIT -1) r GROUP BY g");
            serving.counted(&query, &adding)?
        }
    };
    let mut query = Compiled::default();
    query.push("SELECT ");
    key_sql(&mut query, first, 0);
    totals_sql(&mut query, " AS g, ", &adding);
    selection(&mut query, item, table, filter.as_ref())?;
    query.push(" GROUP BY g");
    let outer = serving.counted(&query, &adding)?;
    drop(serving);
    let keys = keys.lock().map_err(|_| CoreError::poisoned())?;
    Ok(row_groups::answer(&keys, row_count, totals, &outer, &inner))
}

/// The zone a device is in, by its IANA name, where the system names one.
fn device_zone_name() -> Option<String> {
    jiff::tz::reset_system_time_zone_cache();
    jiff::tz::TimeZone::try_system()
        .ok()
        .and_then(|zone| zone.iana_name().map(str::to_string))
        .or_else(|| iana_time_zone::get_timezone().ok())
        .filter(|name| marfa_rules::recurrence::Zone::named(name).is_some())
}

pub(crate) fn groups(
    core: &Core,
    item: &str,
    table: &str,
    body: &Map<String, Value>,
) -> Result<Value> {
    let mut body = body.clone();
    if !body.contains_key("time_zone")
        && let Some(name) = device_zone_name()
    {
        body.insert("time_zone".into(), Value::String(name));
    }
    core.lay_rows()?;
    {
        let conn = core.conn()?;
        let tx = conn.unchecked_transaction()?;
        if let Some(definition) = local_table(&tx, item, table)? {
            #[cfg(debug_assertions)]
            crate::fault::hold(|| format!("groups-held:{:p}", core));
            return Ok(marked(
                groups_from_copy(&tx, item, table, &definition, &body)?,
                true,
            ));
        }
    }
    let http = core.http()?;
    let confirm = crate::catch_up::confirm_each_attempt(core, http);
    Ok(marked(
        http.table_groups(item, table, &Value::Object(body), Some(&confirm))?,
        false,
    ))
}
