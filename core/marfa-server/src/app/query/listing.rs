use std::sync::Arc;

use marfa_rules::query::SortField;
use rusqlite::Transaction;
use rusqlite::types::Value;
use serde_json::{Value as Json, json};

use super::compile::{Ask, Sql, judge, judge_mapped, selection};
use super::cursor::Position;
use super::order::{Order, Sort};
use super::reach::Reach;
use super::sorted::{self, Reading};
use crate::app::App;
use crate::app::access::Caller;
use crate::app::answers::{Page, Sliced, sliced};
use crate::app::catalog::{self, Snapshot};
use crate::app::items::{self, Many, Reader, reading, sort_keys};
use crate::app::refusal::Result;
use crate::db::Write;

// A longer statement, such as one that binds thousands of names, is not kept for another read.
const MOST_KEPT_SQL: usize = 16 * 1024;

#[derive(Clone, Debug)]
pub struct Listing {
    pub ask: Ask,
    pub sort: Sort,
    pub limit: i64,
    pub cursor: Option<String>,
    pub include: Many,
    pub mapped: bool,
}

#[derive(Clone, Copy, Debug)]
pub enum By {
    State,
    Type,
    Source,
}

impl By {
    fn column(self) -> &'static str {
        match self {
            By::State => "i.state",
            By::Type => "i.type",
            By::Source => "i.source",
        }
    }
}

pub(super) struct Found {
    pub seq: i64,
    pub position: Position,
}

pub(super) fn page_sql(
    selected: &Sql,
    ask: &Ask,
    order: &Order,
    position: Option<&Position>,
    limit: i64,
) -> Sql {
    let mut sql = Sql::new("SELECT i.seq, ");
    order.columns(&mut sql);
    sql.push(&format!(" FROM {} WHERE ", order.table(ask)));
    sql.append(selected);
    if let Some(position) = position {
        sql.push(" AND ");
        order.after(&mut sql, position);
    }
    order.order_by(&mut sql);
    sql.push(" LIMIT ");
    sql.bind(limit + 1);
    sql
}

pub(super) fn found(tx: &Transaction<'_>, sql: &Sql, width: usize) -> Result<Vec<Found>> {
    let mut statement = tx.prepare_cached(&sql.text)?;
    let rows = statement.query_map(rusqlite::params_from_iter(&sql.values), |row| {
        let keys = (1..=width)
            .map(|at| row.get::<_, Value>(at))
            .collect::<rusqlite::Result<Vec<Value>>>()?;
        Ok(Found {
            seq: row.get(0)?,
            position: Position {
                keys,
                id: row.get(width + 1)?,
            },
        })
    })?;
    let rows = rows.collect::<rusqlite::Result<_>>()?;
    if sql.text.len() > MOST_KEPT_SQL {
        statement.discard();
    }
    Ok(rows)
}

pub(super) fn answered(
    read: &Reader<'_, '_>,
    rows: &[Found],
    limit: i64,
    next: impl Fn(&Position) -> Result<String>,
    shown: impl Fn(i64) -> Result<String>,
) -> Result<String> {
    read.hydrating();
    let mut page = Page::new(limit);
    let mut last = None;
    for row in rows {
        if page.is_full() {
            break;
        }
        page.push_text(shown(row.seq)?);
        last = Some(&row.position);
    }
    let next_cursor = last.filter(|_| page.more).map(next).transpose()?;
    Ok(page.answered(next_cursor))
}

pub async fn list(app: &App, caller: &Caller, listing: Listing) -> Result<String> {
    let secret = app.cursor_secret.clone();
    let (page, add) = reading(app, caller, move |read| {
        let Listing {
            mut ask,
            sort,
            limit,
            cursor,
            include,
            mapped,
        } = listing;
        let reach = if mapped {
            let reach = Reach::of_own(read)?;
            judge_mapped(read, &ask)?;
            reach
        } else {
            let reach = Reach::of(read)?;
            judge(read, &ask)?;
            reach
        };
        let order = Order::listing(&sort, &ask);
        let scope = json!([
            "items",
            read.caller.credential_handle(),
            ask.scope(),
            order.spelled
        ])
        .to_string();
        let position = cursor
            .as_deref()
            .map(|cursor| {
                let payload = ask.resume(secret.open(&scope, cursor)?)?;
                Position::from_payload(&payload, order.width())
            })
            .transpose()?;
        let ask = &ask;
        let served = match &sort.field {
            Some(SortField::Property(name)) => {
                Some((name, sorted::reading(read, &reach, ask, name)?))
            }
            _ => None,
        };
        let (rows, add) = match served {
            Some((name, Reading::Keys(type_id))) => {
                let selected = selection(&reach, ask, &read.catalog, true)?;
                let descending = order.keys.first().is_some_and(|key| key.descending);
                let pair = (type_id.as_str(), name.as_str());
                let rows = sorted::page(
                    read.tx,
                    &selected,
                    pair,
                    descending,
                    position.as_ref(),
                    limit,
                )?;
                (rows, None)
            }
            other => {
                let add = match other {
                    Some((name, Reading::Scan(Some(type_id)))) => Some((type_id, name.to_string())),
                    _ => None,
                };
                let selected = selection(&reach, ask, &read.catalog, order.walked())?;
                let sql = page_sql(&selected, ask, &order, position.as_ref(), limit);
                (found(read.tx, &sql, order.width())?, add)
            }
        };
        let page = answered(
            read,
            &rows,
            limit,
            |last| secret.issue(&scope, &ask.carried(last.payload())),
            |seq| items::listed(read, seq, &include),
        )?;
        Ok((page, add))
    })
    .await?;
    if let Some((type_id, name)) = add {
        keep_sort_keys(app, type_id, name).await;
    }
    Ok(page)
}

/// A refusal here costs a later listing its speed and nothing else, so the listing that asked does not fail.
async fn keep_sort_keys(app: &App, type_id: String, name: String) {
    let (cache, reindexing) = (app.catalog_handle(), app.reindexing.clone());
    let added = app
        .db
        .write_then(Write::own(), move |tx, after| {
            let catalog = catalog::current(&cache, tx, Snapshot::Pending)?;
            if sort_keys::add(tx, &catalog.rules, &type_id, &name)? {
                after.then(move |_| reindexing.notify_one());
            }
            Ok(())
        })
        .await;
    if let Err(refusal) = added {
        tracing::warn!(
            code = refusal.code.wire(),
            "Keys for a property sort were not added"
        );
    }
}

pub(super) fn stats_sql(
    reach: &Reach,
    ask: &Ask,
    read_catalog: &crate::app::catalog::Catalog,
    by: By,
    after: Option<&str>,
) -> Result<Sql> {
    let column = by.column();
    let mut sql = Sql::new(&format!("SELECT {column}, COUNT(*) FROM items i WHERE "));
    sql.append(&selection(reach, ask, read_catalog, false)?);
    if let Some(after) = after {
        sql.push(&format!(" AND {column} > "));
        sql.bind(after.to_string());
    }
    sql.push(" GROUP BY 1 ORDER BY 1");
    Ok(sql)
}

pub async fn stats(app: &Arc<App>, caller: &Caller, ask: Ask, by: By) -> Result<Sliced> {
    let mut after: Option<String> = None;
    sliced(app, caller, move |read, slice| {
        let reach = Reach::of_own(read)?;
        judge_mapped(read, &ask)?;
        if slice.is_first {
            slice.text.push('{');
        }
        let sql = stats_sql(&reach, &ask, &read.catalog, by, after.as_deref())?;
        let mut statement = read.tx.prepare_cached(&sql.text)?;
        let mut counts = statement.query(rusqlite::params_from_iter(&sql.values))?;
        while let Some(row) = counts.next()? {
            if slice.is_full() {
                return Ok(false);
            }
            let (bucket, count): (String, i64) = (row.get(0)?, row.get(1)?);
            let record = format!("{}:{count}", Json::from(bucket.as_str()));
            slice.record(usize::from(after.is_some()), &record);
            after = Some(bucket);
        }
        slice.text.push('}');
        Ok(true)
    })
    .await
}
