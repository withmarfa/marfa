use std::sync::{Arc, Mutex, OnceLock};

use marfa_rules::filter::sql;
use marfa_rules::row_groups::{
    self, Counted, Grouping, Held, KEY_FUNCTION, Keys, MAX_ROWS, Refused,
};
use rusqlite::Transaction;
use rusqlite::functions::{Context, FunctionFlags};
use rusqlite::types::{Value as Bound, ValueRef};
use serde_json::{Map, Value};

use super::read::{Withholding, invalid, printed, selection, totals_of, totals_sql};
use super::{store, table_of};
use crate::app::App;
use crate::app::access::Caller;
use crate::app::answers::ANSWER_BYTES;
use crate::app::items::{self, Reader, reading};
use crate::app::query::Sql;
use crate::app::refusal::{Refusal, Result};

const KEY_ARGUMENTS: i32 = 5;

fn refusal(refused: Refused) -> Refusal {
    invalid(&refused.field, refused.message)
}

fn past_key_bytes() -> Refusal {
    invalid(
        "/group",
        "The names of these groups come to more than 4 MiB, too much to answer. Filter the rows, or \
         group them by another column.",
    )
    .with_detail("limit_bytes", ANSWER_BYTES)
}

fn held(value: ValueRef<'_>) -> Held<'_> {
    match value {
        ValueRef::Integer(n) => Held::Integer(n),
        ValueRef::Real(r) => Held::Real(r),
        ValueRef::Text(bytes) => std::str::from_utf8(bytes).map_or(Held::Null, Held::Text),
        ValueRef::Null | ValueRef::Blob(_) => Held::Null,
    }
}

struct Serving<'a, 'c> {
    tx: &'a Transaction<'c>,
    past_limit: Arc<OnceLock<Refusal>>,
}

impl<'a, 'c> Serving<'a, 'c> {
    fn start(tx: &'a Transaction<'c>, keys: Arc<Mutex<Keys>>) -> Result<Self> {
        let past_limit = Arc::new(OnceLock::new());
        let refusing = past_limit.clone();
        tx.create_scalar_function(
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
                .map_err(|_| refusal(row_groups::too_many_groups()))
                .and_then(|number| {
                    if keys.bytes() > ANSWER_BYTES {
                        return Err(past_key_bytes());
                    }
                    Ok(number)
                })
                .map_err(|refused| {
                    let _ = refusing.set(refused);
                    rusqlite::Error::UserFunctionError("groups past a limit".into())
                })
            },
        )?;
        Ok(Serving { tx, past_limit })
    }

    fn counted(&self, sql: &Sql, adding: &[sql::Adding]) -> Result<Vec<Counted>> {
        store::every_row(self.tx, sql)
            .map_err(|error| self.past_limit.get().cloned().unwrap_or(error))?
            .into_iter()
            .map(|row| {
                let mut values = row.into_iter();
                let Some(Bound::Integer(number)) = values.next() else {
                    return Err(Refusal::internal("a group read no key"));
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

impl Drop for Serving<'_, '_> {
    fn drop(&mut self) {
        let _ = self.tx.remove_function(KEY_FUNCTION, KEY_ARGUMENTS);
    }
}

fn key_sql(withholding: &Withholding, grouping: &Grouping, level: usize) -> Sql {
    let mut out = Sql::new("");
    let column = &grouping.column;
    row_groups::key_sql(
        &mut out,
        level,
        grouping,
        |sql| sql.append(&withholding.held(column)),
        |sql| sql.append(&withholding.kind(column)),
        |sql| match grouping.kind.as_str() {
            marfa_rules::schema::ITEM_KIND => sql.append(&withholding.recorded(column)),
            kind => sql.append(&withholding.typed(column, kind)),
        },
        |sql| sql.push("r.g0"),
    );
    out
}

fn answered_groups(
    read: &Reader<'_, '_>,
    item_id: &str,
    table: &str,
    body: &Map<String, Value>,
) -> Result<String> {
    let host = items::readable_host(read, item_id)?;
    let table = table_of(&read.catalog, &host, table)?;
    let withholding = Withholding::of(read, &table)?;
    let seq = store::table_seq(read.tx, host.seq, &table.name)?;
    printed(&grouped(read.tx, seq, &table.columns, &withholding, body)?)
}

pub(super) fn grouped(
    tx: &Transaction<'_>,
    seq: Option<i64>,
    columns: &Map<String, Value>,
    withholding: &Withholding,
    body: &Map<String, Value>,
) -> Result<Value> {
    let asked = row_groups::asked(body, columns).map_err(refusal)?;
    let filter = asked
        .filter
        .as_deref()
        .map(|text| {
            sql::table_filter(text, |name| columns.contains_key(name))
                .map_err(|error| invalid("/filter", error.message))
        })
        .transpose()?;
    let selected = selection(seq, filter.as_ref(), withholding, None)?;

    let mut count = Sql::new("SELECT COUNT(*) FROM (SELECT 1");
    count.append(&selected);
    count.push(&format!(" LIMIT {})", MAX_ROWS + 1));
    if let Some(Bound::Integer(rows)) = store::single(tx, &withholding.query(count)?)?.first()
        && *rows > MAX_ROWS
    {
        return Err(refusal(row_groups::too_many_rows()));
    }

    let adding = sql::adding(columns);
    let mut whole = totals_sql("SELECT ", withholding, &adding);
    whole.append(&selected);
    let whole = withholding.query(whole)?;
    let (row_count, totals) = totals_of(&mut store::single(tx, &whole)?.into_iter(), &adding);

    let groupings = asked.groupings;
    let keys = Arc::new(Mutex::new(Keys::new(groupings.clone(), asked.zone)));
    let serving = Serving::start(tx, keys.clone())?;
    let first = groupings
        .first()
        .ok_or_else(|| Refusal::internal("a read named no grouping"))?;
    let outer_key = key_sql(withholding, first, 0);
    let inner = match groupings.get(1) {
        None => Vec::new(),
        Some(grouping) => {
            let mut sql = Sql::new("SELECT ");
            sql.append(&key_sql(withholding, grouping, 1));
            sql.append(&totals_sql(" AS g, ", withholding, &adding));
            // The LIMIT keeps SQLite from flattening the subquery, which would key each row's outer group twice.
            sql.push(" FROM (SELECT ");
            sql.append(&outer_key);
            sql.push(" AS g0, r.body AS body, r.refs AS refs");
            sql.append(&selected);
            sql.push(" LIMIT -1) r GROUP BY g");
            serving.counted(&withholding.query(sql)?, &adding)?
        }
    };
    let mut sql = Sql::new("SELECT ");
    sql.append(&outer_key);
    sql.append(&totals_sql(" AS g, ", withholding, &adding));
    sql.append(&selected);
    sql.push(" GROUP BY g");
    let outer = serving.counted(&withholding.query(sql)?, &adding)?;
    drop(serving);
    let keys = keys
        .lock()
        .map_err(|_| Refusal::internal("group keys unavailable"))?;
    Ok(row_groups::answer(&keys, row_count, totals, &outer, &inner))
}

pub async fn groups(
    app: &App,
    caller: &Caller,
    item_id: String,
    table: String,
    body: Map<String, Value>,
) -> Result<String> {
    reading(app, caller, move |read| {
        answered_groups(read, &item_id, &table, &body)
    })
    .await
}
