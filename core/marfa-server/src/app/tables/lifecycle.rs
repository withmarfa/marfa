use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use marfa_rules::schema::{
    OWN_COLUMNS, OWN_TABLE, Registry, item_table_changes, judge_item_columns, judge_item_order,
    keeps_own_table, reads_own_order,
};
use rusqlite::Transaction;
use serde_json::{Map, Value, json};

use super::keys::{self, Filled, Keeping, Keyed};
use super::search::{self, Indexing, Searched};
use super::sort_key::Sorted;
use super::store::{self, Ordering};
use super::{Kept, item_tables, tables_by_name};
use crate::app::App;
use crate::app::access::{Caller, Permission};
use crate::app::catalog::Catalog;
use crate::app::housekeeping::{self, DAY_MS, Report, Run, cutoff, report_kept};
use crate::app::refusal::{Code, Refusal, Result};
use crate::db::Write;
use crate::settings::registry::ROW_LOG_RETENTION_DAYS;

pub const CLEANUP_JOB: &str = "table-row-cleanup";
/// About 2 ms of the writer on the reference machine, so other writes wait little behind a page.
pub(super) const CLEANUP_PAGE: i64 = 1_000;

pub fn doom(tx: &Transaction<'_>, seq: i64, at: &str) -> Result<()> {
    if store::doom(tx, seq)? {
        housekeeping::bring_forward(tx, CLEANUP_JOB, at)?;
    }
    Ok(())
}

#[derive(Default)]
struct Tally {
    rows: i64,
    batches: i64,
    changes: i64,
    reordered: i64,
    reindexed: i64,
    recorded: i64,
    keyed: i64,
    keys_removed: i64,
    largest_key_page: i64,
    pages: i64,
}

impl Tally {
    fn add(&mut self, page: &Page) {
        match page {
            Page::Removed(removed) => {
                self.keys_removed += removed.keys;
                self.largest_key_page = self.largest_key_page.max(removed.keys);
                self.rows += removed.rows;
                self.batches += removed.batches;
                self.changes += removed.changes;
            }
            Page::Reordered(rows) => self.reordered += rows,
            Page::Reindexed(rows) => self.reindexed += rows,
            Page::Recorded(rows) => self.recorded += rows,
            Page::Filled(Filled::Keyed(rows)) => {
                self.keyed += rows;
                self.largest_key_page = self.largest_key_page.max(*rows);
            }
            Page::Filled(Filled::Removed(keys)) => {
                self.keys_removed += keys;
                self.largest_key_page = self.largest_key_page.max(*keys);
            }
        }
        self.pages += 1;
    }

    fn report(&self, again: bool) -> Report {
        Report {
            result: json!({
                "removed": self.rows,
                "batches_removed": self.batches,
                "changes_removed": self.changes,
                "reordered": self.reordered,
                "reindexed": self.reindexed,
                "recorded": self.recorded,
                "keyed": self.keyed,
                "keys_removed": self.keys_removed,
                "largest_key_page": self.largest_key_page,
                "pages": self.pages,
            }),
            again,
            next_at: None,
            failure: None,
        }
    }
}

enum Page {
    Removed(store::Removed),
    Reordered(i64),
    Reindexed(i64),
    Recorded(i64),
    Filled(Filled),
}

#[derive(Clone, Copy)]
enum Stage {
    Purged,
    Reordered,
    Reindexed,
    Recorded,
    Keyed,
    Orphaned,
    Expired,
}

pub async fn cleanup(app: Arc<App>, run: Run) -> Result<Report> {
    let mut tally = Tally::default();
    for stage in [
        Stage::Purged,
        Stage::Reordered,
        Stage::Reindexed,
        Stage::Recorded,
        Stage::Keyed,
        Stage::Orphaned,
        Stage::Expired,
    ] {
        loop {
            let live = app.clone();
            let page = app
                .db
                .write(Write::own(), move |tx| {
                    Ok(match stage {
                        Stage::Purged => store::remove_page(tx, CLEANUP_PAGE)?.map(Page::Removed),
                        Stage::Reordered => {
                            store::reorder_page(tx, CLEANUP_PAGE)?.map(Page::Reordered)
                        }
                        Stage::Reindexed => {
                            search::reindex_page(tx, CLEANUP_PAGE)?.map(Page::Reindexed)
                        }
                        Stage::Recorded => {
                            store::record_page(tx, CLEANUP_PAGE)?.map(Page::Recorded)
                        }
                        Stage::Keyed => keys::fill_page(tx, CLEANUP_PAGE)?.map(Page::Filled),
                        Stage::Orphaned => store::orphan_page(tx, CLEANUP_PAGE)?.map(Page::Removed),
                        Stage::Expired => {
                            match cutoff(tx, &live, ROW_LOG_RETENTION_DAYS, DAY_MS)? {
                                Some(before) => store::expire_page(tx, &before, CLEANUP_PAGE)?
                                    .map(Page::Removed),
                                None => None,
                            }
                        }
                    })
                })
                .await?;
            let Some(page) = page else {
                break;
            };
            tally.add(&page);
            if !run.go_on().await {
                return Ok(tally.report(true));
            }
        }
    }
    report_kept(&app, &run, ROW_LOG_RETENTION_DAYS, DAY_MS, &store::UNREAD).await?;
    Ok(tally.report(false))
}

type Declared = BTreeMap<String, Kept>;

fn declared(catalog: &Catalog, type_id: &str, properties: &Map<String, Value>) -> Result<Declared> {
    if !catalog.types.contains(type_id) {
        return Ok(BTreeMap::new());
    }
    Ok(item_tables(&catalog.types, type_id, properties)?
        .into_iter()
        .map(|table| (table.name, table.kept))
        .collect())
}

pub(super) fn keyable(catalog: &Catalog, tx: &Transaction<'_>, table_seq: i64) -> Result<Keyed> {
    let Some((type_id, properties, table)) = store::host_of_table(tx, table_seq)? else {
        return Ok(Keyed::default());
    };
    Ok(declared(catalog, &type_id, &parsed(&properties)?)?
        .remove(&table)
        .map(|kept| kept.keyed)
        .unwrap_or_default())
}

// The inline budget spans every table affected by the change.
fn settle_order(
    tx: &Transaction<'_>,
    held: &Ordering,
    order: Option<&Sorted>,
    at: &str,
    rewritten: &mut i64,
) -> Result<()> {
    let wanted = order.map(Sorted::signature);
    let settled = match &held.rebuilding {
        Some(target) => *target == wanted,
        None => held.ordered_by == wanted,
    };
    if settled {
        return Ok(());
    }
    if *rewritten + held.row_count <= CLEANUP_PAGE {
        *rewritten += held.row_count;
        return store::reorder_whole(tx, held.table_seq, order);
    }
    store::reorder_later(tx, held.table_seq, order)?;
    housekeeping::bring_forward(tx, CLEANUP_JOB, at)
}

fn settle_index(
    tx: &Transaction<'_>,
    held: &Indexing,
    searched: &Searched,
    at: &str,
    rewritten: &mut i64,
) -> Result<()> {
    let wanted = searched.signature();
    let settled = match &held.rebuilding {
        Some(target) => *target == wanted,
        None => held.searched_by.as_deref() == Some(wanted.as_str()),
    };
    if settled {
        return Ok(());
    }
    if *rewritten + held.row_count <= CLEANUP_PAGE {
        *rewritten += held.row_count;
        return search::reindex_whole(tx, held.table_seq, searched);
    }
    search::reindex_later(tx, held.table_seq, searched)?;
    housekeeping::bring_forward(tx, CLEANUP_JOB, at)
}

#[derive(Default)]
struct Rewritten {
    ordered: i64,
    indexed: i64,
}

struct Held {
    orderings: Vec<Ordering>,
    indexings: Vec<Indexing>,
    keepings: Vec<Keeping>,
}

impl Held {
    fn of_item(tx: &Transaction<'_>, seq: i64) -> Result<Held> {
        Ok(Held {
            orderings: store::orderings_of_item(tx, seq)?,
            indexings: search::indexings_of_item(tx, seq)?,
            keepings: keys::keepings_of_item(tx, seq)?,
        })
    }

    fn of_type(tx: &Transaction<'_>, type_id: &str) -> Result<Held> {
        Ok(Held {
            orderings: store::orderings_of_type(tx, type_id)?,
            indexings: search::indexings_of_type(tx, type_id)?,
            keepings: keys::keepings_of_type(tx, type_id)?,
        })
    }
}

fn settle_recording(
    tx: &Transaction<'_>,
    held: &Ordering,
    was: &Kept,
    now: &Kept,
    at: &str,
) -> Result<()> {
    store::record_never(tx, held.table_seq, was.items.difference(&now.items))?;
    // A column new to the table holds no value, so only one declared under another kind has any.
    let forced: Vec<&String> = now
        .items
        .difference(&was.items)
        .filter(|column| was.declared.contains(*column))
        .collect();
    if held.row_count == 0 || forced.is_empty() {
        return Ok(());
    }
    store::record_later(tx, held.table_seq, forced)?;
    housekeeping::bring_forward(tx, CLEANUP_JOB, at)
}

fn settle(
    tx: &Transaction<'_>,
    was: &Declared,
    declared: &Declared,
    held: Held,
    at: &str,
    rewritten: &mut Rewritten,
) -> Result<()> {
    let none = Kept::default();
    for ordering in held.orderings {
        let kept = declared.get(&ordering.table).unwrap_or(&none);
        let before = was.get(&ordering.table).unwrap_or(&none);
        settle_recording(tx, &ordering, before, kept, at)?;
        settle_order(
            tx,
            &ordering,
            kept.order.as_ref(),
            at,
            &mut rewritten.ordered,
        )?;
    }
    for indexing in held.indexings {
        let kept = declared.get(&indexing.table).unwrap_or(&none);
        settle_index(tx, &indexing, &kept.searched, at, &mut rewritten.indexed)?;
    }
    for keeping in held.keepings {
        let kept = declared.get(&keeping.table).unwrap_or(&none);
        if keys::drop_unkept(tx, keeping.table_seq, &kept.keyed)? {
            housekeeping::bring_forward(tx, CLEANUP_JOB, at)?;
        }
    }
    Ok(())
}

pub fn rekey_types(
    tx: &Transaction<'_>,
    before: &Catalog,
    after: &Catalog,
    types: &[String],
    at: &str,
) -> Result<()> {
    let mut rewritten = Rewritten::default();
    let none = Map::new();
    for type_id in types {
        if keeps_own_table(&before.types, type_id) || keeps_own_table(&after.types, type_id) {
            for (seq, properties) in store::holders_of_type(tx, type_id)? {
                let properties = parsed(&properties)?;
                let wanted = declared(after, type_id, &properties)?;
                let was = declared(before, type_id, &properties)?;
                if was == wanted {
                    continue;
                }
                settle(
                    tx,
                    &was,
                    &wanted,
                    Held::of_item(tx, seq)?,
                    at,
                    &mut rewritten,
                )?;
            }
            continue;
        }
        let wanted = declared(after, type_id, &none)?;
        let was = declared(before, type_id, &none)?;
        if was == wanted {
            continue;
        }
        settle(
            tx,
            &was,
            &wanted,
            Held::of_type(tx, type_id)?,
            at,
            &mut rewritten,
        )?;
    }
    Ok(())
}

pub fn rekey_item(
    tx: &Transaction<'_>,
    catalog: &Catalog,
    seq: i64,
    was: Shape<'_>,
    type_id: &str,
    properties: &Map<String, Value>,
    at: &str,
) -> Result<()> {
    let wanted = declared(catalog, type_id, properties)?;
    let was = declared(catalog, was.0, was.1)?;
    settle(
        tx,
        &was,
        &wanted,
        Held::of_item(tx, seq)?,
        at,
        &mut Rewritten::default(),
    )
}

fn blocked(tables: Vec<String>) -> Refusal {
    Refusal::new(
        Code::TypeMoveBlocked,
        format!(
            "The target type does not declare {}, which items hold rows in. Declare them on the target first.",
            tables.join(", ")
        ),
    )
    .with_detail("tables", tables)
}

fn parsed(text: &str) -> Result<Map<String, Value>> {
    match serde_json::from_str(text) {
        Ok(Value::Object(properties)) => Ok(properties),
        _ => Err(Refusal::internal("a stored item's properties do not read")),
    }
}

pub type Shape<'a> = (&'a str, &'a Map<String, Value>);

pub fn judge_item_change(
    tx: &Transaction<'_>,
    catalog: &Catalog,
    caller: &Caller,
    seq: i64,
    (was_type, was): Shape<'_>,
    (is_type, is): Shape<'_>,
) -> Result<()> {
    let moved = was_type != is_type;
    if !moved && !keeps_own_table(&catalog.types, is_type) {
        return Ok(());
    }
    let before = tables_by_name(&catalog.types, was_type, was)?;
    let after = tables_by_name(&catalog.types, is_type, is)?;
    if moved {
        let left: Vec<String> = store::held_tables(tx, seq)?
            .into_iter()
            .filter(|name| !after.contains_key(name))
            .collect();
        if !left.is_empty() {
            return Err(blocked(left));
        }
    }
    if caller.holds(Permission::SchemaWrite) {
        return Ok(());
    }
    let changes = item_table_changes(&before, &after, keeps_own_table(&catalog.types, is_type));
    if changes.is_empty() {
        return Ok(());
    }
    Err(Refusal::new(
        Code::Forbidden,
        format!(
            "Changing {} requires schema.write. A credential without it may add optional columns and change a column's label and description.",
            changes.join(", ")
        ),
    )
    .with_detail("required_scope", Permission::SchemaWrite.word())
    .with_detail("changes", changes))
}

pub fn refuse_moving_type(
    tx: &Transaction<'_>,
    catalog: &Catalog,
    from: &str,
    to: &str,
) -> Result<()> {
    let mut left = BTreeSet::new();
    for (seq, properties) in store::holders_of_type(tx, from)? {
        let after = tables_by_name(&catalog.types, to, &parsed(&properties)?)?;
        left.extend(
            store::held_tables(tx, seq)?
                .into_iter()
                .filter(|name| !after.contains_key(name)),
        );
    }
    if left.is_empty() {
        Ok(())
    } else {
        Err(blocked(left.into_iter().collect()))
    }
}

fn lost(
    before: &Map<String, Value>,
    after: &Map<String, Value>,
    held: &[String],
    column_held: &mut dyn FnMut(&str, &str) -> Result<bool>,
    found: &mut BTreeSet<String>,
) -> Result<()> {
    for (name, table) in before {
        if !held.contains(name) {
            continue;
        }
        let Some(next) = after
            .get(name)
            .and_then(|table| table.get("columns"))
            .and_then(Value::as_object)
        else {
            found.insert(name.clone());
            continue;
        };
        for (column, definition) in table
            .get("columns")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
        {
            let same = next
                .get(column)
                .is_some_and(|now| now.get("type") == definition.get("type"));
            if !same && column_held(name, column)? {
                found.insert(format!("{name}.{column}"));
            }
        }
    }
    Ok(())
}

pub fn held_in_use(
    tx: &Transaction<'_>,
    before: &Registry,
    after: &Registry,
    family: &[String],
) -> Result<Vec<String>> {
    let mut found = BTreeSet::new();
    let none = Map::new();
    for type_id in family {
        if keeps_own_table(before, type_id) || keeps_own_table(after, type_id) {
            for (seq, properties) in store::holders_of_type(tx, type_id)? {
                let properties = parsed(&properties)?;
                lost(
                    &tables_by_name(before, type_id, &properties)?,
                    &tables_by_name(after, type_id, &properties)?,
                    &store::held_tables(tx, seq)?,
                    &mut |table, column| store::item_column_held(tx, seq, table, column),
                    &mut found,
                )?;
            }
        } else {
            lost(
                &tables_by_name(before, type_id, &none)?,
                &tables_by_name(after, type_id, &none)?,
                &store::held_tables_of_type(tx, type_id)?,
                &mut |table, column| store::column_held(tx, type_id, table, column),
                &mut found,
            )?;
        }
    }
    Ok(found.into_iter().collect())
}

pub struct Unkept {
    pub type_id: String,
    pub items: usize,
    /// Whether the change brings the type under `core.table`.
    pub placed: bool,
}

/// The items whose `columns` or `order` the type would start reading and could not keep.
pub fn unkept_columns(
    tx: &Transaction<'_>,
    before: &Registry,
    after: &Registry,
    family: &[String],
) -> Result<Vec<Unkept>> {
    let mut found = Vec::new();
    for type_id in family {
        let placed = !keeps_own_table(before, type_id) && keeps_own_table(after, type_id);
        let ordering = !reads_own_order(before, type_id) && reads_own_order(after, type_id);
        if !placed && !ordering {
            continue;
        }
        let mut items = 0;
        for (_, properties) in store::naming_own_table(tx, type_id)? {
            let properties = parsed(&properties)?;
            let columns = placed
                && properties.get(OWN_COLUMNS).is_some_and(|columns| {
                    judge_item_columns(Some(columns), Some(&properties), &|_| true).is_err()
                });
            if columns || (ordering && judge_item_order(&properties).is_err()) {
                items += 1;
            }
        }
        if items > 0 {
            found.push(Unkept {
                type_id: type_id.clone(),
                items,
                placed,
            });
        }
    }
    Ok(found)
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Constraining {
    pub label: String,
    pub owner: String,
}

/// Hidden holders are named by type, never by item ID.
pub fn constraining_columns(
    tx: &Transaction<'_>,
    catalog: &Catalog,
    caller: &Caller,
    type_id: &str,
) -> Result<Vec<Constraining>> {
    let mut found = Vec::new();
    for (owner, definition) in catalog.types.rows() {
        if owner == type_id {
            continue;
        }
        let Some(Value::Object(tables)) = definition.get("tables") else {
            continue;
        };
        for (table, declared) in tables {
            let Some(Value::Object(columns)) = declared.get("columns") else {
                continue;
            };
            for (column, definition) in columns {
                let names = definition
                    .get("type_constraints")
                    .and_then(Value::as_array)
                    .is_some_and(|admits| {
                        admits.iter().any(|admit| admit.as_str() == Some(type_id))
                    });
                if names {
                    found.push(Constraining {
                        label: format!("{owner}.{table}.{column}"),
                        owner: owner.to_string(),
                    });
                }
            }
        }
    }
    let keepers: Vec<&str> = catalog
        .types
        .ids()
        .into_iter()
        .filter(|id| keeps_own_table(&catalog.types, id))
        .collect();
    for (id, item_type, column) in store::own_columns_naming(tx, &keepers, type_id)? {
        let holder = if caller.may_read_type(&item_type) {
            id
        } else {
            item_type.clone()
        };
        found.push(Constraining {
            label: format!("{holder}.{OWN_TABLE}.{column}"),
            owner: item_type,
        });
    }
    found.sort();
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept(items: &[&str], others: &[&str]) -> Kept {
        let set = |names: &[&str]| -> BTreeSet<String> {
            names.iter().map(|name| name.to_string()).collect()
        };
        Kept {
            items: set(items),
            declared: set(&[items, others].concat()),
            ..Kept::default()
        }
    }

    fn queued(was: &Kept, now: &Kept, rows: i64) -> i64 {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&db).unwrap();
        let tx = db.unchecked_transaction().unwrap();
        let held = Ordering {
            table_seq: 1,
            table: "lines".into(),
            row_count: rows,
            ordered_by: None,
            rebuilding: None,
        };
        settle_recording(&tx, &held, was, now, "then").unwrap();
        tx.query_row("SELECT count(*) FROM table_rows_recording", [], |row| {
            row.get(0)
        })
        .unwrap()
    }

    #[test]
    fn a_column_forced_to_item_is_queued_and_a_new_item_column_is_not() {
        let was = kept(&[], &["about"]);
        assert_eq!(queued(&was, &kept(&["about"], &[]), 5), 1);
        // The witnesses: a column the table never declared, and a table with no rows.
        assert_eq!(queued(&was, &kept(&["about", "extra"], &[]), 5), 1);
        assert_eq!(queued(&was, &kept(&["extra"], &["about"]), 5), 0);
        assert_eq!(queued(&was, &kept(&["about"], &[]), 0), 0);
    }
}
