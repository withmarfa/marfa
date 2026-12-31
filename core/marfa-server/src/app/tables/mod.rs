//! Row writes share one transaction per batch.
pub mod archive;
mod events;
mod groups;
mod keys;
mod lifecycle;
mod read;
pub(crate) mod search;
mod sort_key;
mod store;
mod undo;

use std::collections::{BTreeSet, HashMap, HashSet};

use marfa_rules::fingerprint::Digest;
use marfa_rules::number;
use marfa_rules::pointer::token;
use marfa_rules::rows;
use marfa_rules::schema::Registry;
use marfa_rules::validation;
use rusqlite::Transaction;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::App;
use super::access::Caller;
use super::base;
use super::catalog::{self, Catalog, Snapshot};
use super::idempotency::{self, Claim, Need};
use super::items::write::Done;
use super::items::{self, Host, answered_digest};
use super::refusal::{Code, Refusal, Result};
use super::unit::Unit;
use keys::Keyed;
use search::Searched;
use sort_key::Sorted;
use store::Held;
pub(crate) use store::fill_fingerprints;

pub use events::{ROWS_CHANGED, judged as judged_event};
pub use groups::groups;
pub use lifecycle::{
    Shape, Unkept, cleanup, constraining_columns, doom, held_in_use, judge_item_change,
    refuse_moving_type, rekey_item, rekey_types, unkept_columns,
};
pub(crate) use read::row_counts;
pub use read::{Page, batches, get, list, page, totals};
pub use undo::undo;

pub use marfa_rules::rows::{MAX_OPERATIONS, MAX_ROW_BYTES, Op, Read};

pub(crate) use store::Hosted;

pub(crate) fn hosted(tx: &Transaction<'_>, seq: i64) -> Result<Vec<Hosted>> {
    store::hosted(tx, seq)
}

fn refused(refused: rows::Refused) -> Refusal {
    match refused.operation {
        Some(index) => Refusal::validation(refused.sentence())
            .with_detail("operation", index)
            .with_detail(
                "errors",
                json!([{ "path": refused.path, "message": refused.message }]),
            ),
        None => Refusal::validation(refused.message.clone())
            .with_detail("field", "operations")
            .with_detail(
                "errors",
                json!([{ "path": refused.path, "message": refused.message }]),
            ),
    }
}

fn refused_at(index: usize, path: &str, message: impl Into<String>) -> Refusal {
    refused(rows::Refused::at(index, path, message))
}

fn refuse_wide(index: usize, values: &Map<String, Value>) -> Result<()> {
    rows::refuse_wide(index, values).map_err(refused)
}

pub fn refuse_inexact_text(text: &str, root: &[&str]) -> Result<()> {
    rows::refuse_inexact_text(text, root).map_err(refused)
}

pub fn operations(sent: Option<&Value>, most: usize) -> Result<Vec<Op>> {
    rows::operations(sent, most).map_err(refused)
}

pub(crate) fn not_found_table(table: &str) -> Refusal {
    Refusal::new(
        Code::TableNotFound,
        format!("The item's type declares no table \"{table}\"."),
    )
    .with_detail("table", table)
}

// A column the row holds no value for compares as `null`, as `expect` names it.
fn expect_failed(id: &str, held: &Held, expect: &Map<String, Value>) -> Option<Value> {
    let now = |column: &str| held.values.get(column).cloned().unwrap_or(Value::Null);
    if expect
        .iter()
        .all(|(column, value)| number::same_value(&now(column), value))
    {
        return None;
    }
    let values: Map<String, Value> = expect
        .keys()
        .map(|column| (column.clone(), now(column)))
        .collect();
    Some(json!({ "id": id, "values": values }))
}

pub(crate) fn not_found_row() -> Refusal {
    Refusal::new(Code::RowNotFound, "The table holds no row with this id.")
}

pub(crate) struct Table {
    pub name: String,
    pub label: String,
    pub columns: Map<String, Value>,
    pub kept: Kept,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Kept {
    pub order: Option<Sorted>,
    pub searched: Searched,
    pub keyed: Keyed,
    pub items: BTreeSet<String>,
    pub declared: BTreeSet<String>,
}

impl Kept {
    fn of(table: &Map<String, Value>, columns: &Map<String, Value>) -> Kept {
        let order = Sorted::of(table);
        Kept {
            items: item_column_names(columns).map(str::to_string).collect(),
            declared: columns.keys().cloned().collect(),
            searched: Searched::of(columns),
            keyed: Keyed::of(columns, order.as_ref()),
            order,
        }
    }
}

impl Table {
    pub(crate) fn item_names(&self) -> Vec<&str> {
        self.item_columns().collect()
    }

    fn item_columns(&self) -> impl Iterator<Item = &str> {
        item_column_names(&self.columns)
    }
}

fn item_column_names(columns: &Map<String, Value>) -> impl Iterator<Item = &str> {
    columns
        .iter()
        .filter(|(_, definition)| {
            definition.get("type").and_then(Value::as_str) == Some(marfa_rules::schema::ITEM_KIND)
        })
        .map(|(name, _)| name.as_str())
}

fn unread_tables() -> Refusal {
    Refusal::internal("a stored item's tables do not read")
}

pub(crate) fn tables_by_name(
    types: &Registry,
    type_id: &str,
    properties: &Map<String, Value>,
) -> Result<Map<String, Value>> {
    marfa_rules::schema::item_tables(types, type_id, properties).map_err(|_| unread_tables())
}

pub(crate) fn item_tables(
    types: &Registry,
    type_id: &str,
    properties: &Map<String, Value>,
) -> Result<Vec<Table>> {
    let mut found = tables_by_name(types, type_id, properties)?
        .into_iter()
        .map(|(name, table)| {
            let table = table.as_object().ok_or_else(unread_tables)?;
            let columns = table
                .get("columns")
                .and_then(Value::as_object)
                .ok_or_else(unread_tables)?
                .clone();
            Ok(Table {
                label: table
                    .get("label")
                    .and_then(Value::as_str)
                    .ok_or_else(unread_tables)?
                    .to_string(),
                kept: Kept::of(table, &columns),
                columns,
                name,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    found.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(found)
}

pub(crate) fn tables_of_host(catalog: &Catalog, host: &Host) -> Result<Vec<Table>> {
    let properties = match serde_json::from_str(&host.properties) {
        Ok(Value::Object(properties)) => properties,
        _ => return Err(unread_tables()),
    };
    item_tables(&catalog.types, &host.type_id, &properties)
}

pub(crate) fn item_columns_of(
    catalog: &Catalog,
    type_id: &str,
    properties: &str,
    table: &str,
) -> Result<Vec<String>> {
    let Ok(Value::Object(properties)) = serde_json::from_str(properties) else {
        return Err(unread_tables());
    };
    Ok(item_tables(&catalog.types, type_id, &properties)?
        .into_iter()
        .find(|found| found.name == table)
        .map(|found| found.item_names().into_iter().map(str::to_string).collect())
        .unwrap_or_default())
}

pub(crate) fn table_of(catalog: &Catalog, host: &Host, name: &str) -> Result<Table> {
    tables_of_host(catalog, host)?
        .into_iter()
        .find(|table| table.name == name)
        .ok_or_else(|| not_found_table(name))
}

#[derive(Clone, Copy)]
enum Outcome {
    Created,
    Replaced,
    Patched,
    Unchanged,
    Deleted,
    Absent,
}

impl Outcome {
    const fn word(self) -> &'static str {
        match self {
            Outcome::Created => "created",
            Outcome::Replaced => "replaced",
            Outcome::Patched => "patched",
            Outcome::Unchanged => "unchanged",
            Outcome::Deleted => "deleted",
            Outcome::Absent => "absent",
        }
    }
}

pub(crate) type Named = (String, String);

pub(crate) enum Changed {
    Held {
        values: Map<String, Value>,
        refs: Map<String, Value>,
        version: i64,
        fingerprint: Digest,
    },
    Deleted,
}

struct Stamped {
    version: i64,
    fingerprint: Option<Digest>,
    // What a key must still read for a replay to carry the fingerprint.
    covers: Vec<String>,
    unrecorded: bool,
}

impl Stamped {
    fn answer(&self, result: &mut Value, version: &str, fingerprint: &str) {
        result[version] = json!(self.version);
        result[fingerprint] = json!(answered_digest(self.fingerprint.as_ref()));
    }

    fn disclosure(&self, pointer: String) -> Option<Need> {
        self.fingerprint
            .as_ref()
            .map(|_| self.values_disclosure(pointer))
    }

    fn values_disclosure(&self, pointer: String) -> Need {
        Need::Discloses {
            pointer,
            items: self.covers.clone(),
            every: self.unrecorded,
        }
    }
}

struct Landed {
    id: String,
    outcome: Outcome,
    stamped: Option<Stamped>,
}

impl Landed {
    fn gone(id: String, outcome: Outcome) -> Landed {
        Landed {
            id,
            outcome,
            stamped: None,
        }
    }
}

struct Found {
    version: i64,
    fingerprint: Option<Digest>,
    shown: bool,
}

impl Found {
    fn proves(&self, read: &Read) -> bool {
        read.version == self.version
            && base::proves(read.fingerprint.as_ref(), self.fingerprint.as_ref())
    }

    fn withholds(&self, read: &Read) -> bool {
        read.fingerprint.is_some() && !self.shown
    }
}

fn read_of(op: &Op) -> Option<(&str, &Read)> {
    match op {
        Op::Put { id, read, .. } => id.as_deref().zip(read.as_ref()),
        Op::Patch { id, read, .. } | Op::Delete { id, read, .. } => {
            read.as_ref().map(|read| (id.as_str(), read))
        }
    }
}

fn unproven(read: Option<&Read>, found: Option<&Found>) -> bool {
    match (read, found) {
        (None, _) => false,
        (Some(read), found) if read.version == 0 => found.is_some(),
        (Some(read), Some(found)) => !found.proves(read),
        (Some(_), None) => true,
    }
}

fn changed_row(index: usize, id: Option<&str>, held: Option<&Stamped>) -> Value {
    json!({
        "operation": index,
        "id": id,
        "version": held.map(|held| held.version),
        "fingerprint": answered_digest(held.and_then(|held| held.fingerprint.as_ref())),
    })
}

// What no later operation can make right, judged against the rows as the batch found them: a
// delete of another state, a fingerprint named for a row the key may not read whole, and a put
// naming a version of a row the table did not hold. `Some` holds the id the operation names.
fn refused_before<'o>(op: &'o Op, found: &HashMap<String, Found>) -> Option<Option<&'o str>> {
    if let Op::Put {
        id: None,
        read: Some(read),
        ..
    } = op
        && read.version != 0
    {
        return Some(None);
    }
    let (id, read) = read_of(op)?;
    let refused = match (op, found.get(id)) {
        (_, Some(found)) if found.withholds(read) => true,
        (Op::Delete { .. }, Some(found)) => !found.proves(read),
        (Op::Put { .. }, None) => read.version != 0,
        _ => false,
    };
    refused.then_some(Some(id))
}

// For a failed `expect`, `expected` holds the row's values as the operations before it left them,
// with the need a replay holds them to.
struct Refused {
    index: usize,
    id: Option<String>,
    expected: Option<(Value, Need)>,
}

fn row_changed(
    refused: &[Refused],
    before: &HashMap<String, Stamped>,
    claim: Option<&Claim>,
) -> Result<()> {
    let Some(first) = refused.first() else {
        return Ok(());
    };
    let held = |op: &Refused| op.id.as_deref().and_then(|id| before.get(id));
    if let Some(claim) = claim {
        for (at, op) in refused.iter().enumerate() {
            if let Some(need) = held(op)
                .and_then(|held| held.disclosure(format!("/error/details/rows/{at}/fingerprint")))
            {
                claim.note(need);
            }
        }
    }
    let rows: Vec<Value> = refused
        .iter()
        .map(|op| changed_row(op.index, op.id.as_deref(), held(op)))
        .collect();
    let mut refusal = Refusal::new(
        Code::RowChanged,
        "A row is not in the state an operation names as read, so nothing of the batch was written. Read the row again.",
    )
    .with_detail("operation", first.index);
    if let Some((row, need)) = first.expected.clone() {
        if let Some(claim) = claim {
            claim.note(need);
        }
        refusal = refusal.with_detail("row", row);
    }
    Err(refusal.with_detail("rows", rows))
}

pub(crate) struct Sight {
    every: bool,
    seen: HashMap<String, bool>,
}

impl Sight {
    pub(crate) fn of(caller: &Caller) -> Sight {
        Sight {
            every: caller.may_read_every_type(),
            seen: HashMap::new(),
        }
    }

    fn sees(&mut self, tx: &Transaction<'_>, caller: &Caller, id: &str) -> Result<bool> {
        if self.every {
            return Ok(true);
        }
        if let Some(known) = self.seen.get(id) {
            return Ok(*known);
        }
        let sees = items::type_and_source_of(tx, id)?
            .is_some_and(|(type_id, source)| caller.may_read_item(&type_id, &source));
        self.seen.insert(id.to_string(), sees);
        Ok(sees)
    }

    pub(crate) fn withheld(
        &mut self,
        tx: &Transaction<'_>,
        caller: &Caller,
        items: &[&str],
        values: &Map<String, Value>,
        refs: &Map<String, Value>,
    ) -> Result<Vec<String>> {
        let mut withheld = Vec::new();
        for (column, id) in refs {
            let Some(id) = id.as_str() else {
                return Err(Refusal::internal("a stored row does not read"));
            };
            if !self.sees(tx, caller, id)? {
                withheld.push(column.clone());
            }
        }
        if !self.every {
            withheld.extend(unrecorded(items, values, refs).map(str::to_string));
        }
        Ok(withheld)
    }
}

pub(super) fn unrecorded<'a>(
    items: &'a [&'a str],
    values: &'a Map<String, Value>,
    refs: &'a Map<String, Value>,
) -> impl Iterator<Item = &'a str> {
    items.iter().copied().filter(|column| {
        !refs.contains_key(*column) && values.get(*column).is_some_and(Value::is_string)
    })
}

pub(crate) fn refs_text(refs: &Map<String, Value>) -> Option<String> {
    (!refs.is_empty()).then(|| Value::Object(refs.clone()).to_string())
}

struct Judged<'a> {
    found: &'a HashMap<String, Found>,
}

impl Judged<'_> {
    fn proven(&self, id: &str, read: Option<&Read>) -> bool {
        !unproven(read, self.found.get(id))
    }
}

enum Landing {
    Landed(Landed),
    Refused(Refused),
}

fn changed(index: usize, id: String, expected: Option<(Value, Need)>) -> Landing {
    Landing::Refused(Refused {
        index,
        id: Some(id),
        expected,
    })
}

struct Batch<'a, 'c> {
    unit: &'a Unit<'a, 'c>,
    catalog: &'a Catalog,
    host: &'a Host,
    table: &'a Table,
    table_seq: Option<i64>,
    sorts: Vec<Sorted>,
    batch_id: String,
    undoes: Option<String>,
    batch_seq: Option<i64>,
    version: Option<i64>,
    /// Capture each row only before its first change in the batch.
    logged: HashSet<String>,
    referenced: HashMap<String, Option<Named>>,
    sight: Sight,
    changed: Vec<(String, Changed)>,
    count: i64,
    bytes: i64,
}

impl Batch<'_, '_> {
    fn refuse_withheld(
        &mut self,
        index: usize,
        held: &Held,
        named: &Map<String, Value>,
    ) -> Result<Vec<String>> {
        let withheld = self.sight.withheld(
            self.unit.tx(),
            &self.unit.caller,
            &self.table.item_names(),
            &held.values,
            &held.refs,
        )?;
        match withheld.iter().find(|column| named.contains_key(column.as_str())) {
            Some(column) => Err(Refusal::new(
                Code::Forbidden,
                format!(
                    "The column \"{column}\" names an item this key may not read, so the key may not write it."
                ),
            )
            .with_detail("operation", index)
            .with_detail("column", column.as_str())),
            None => Ok(withheld),
        }
    }

    fn refuse_undeclared_expected(&self, index: usize, expect: &Map<String, Value>) -> Result<()> {
        match expect
            .keys()
            .find(|column| !self.table.columns.contains_key(column.as_str()))
        {
            Some(column) => Err(refused_at(
                index,
                &format!("/expect/{}", token(column)),
                "The table declares no such column.",
            )),
            None => Ok(()),
        }
    }

    fn refuse_values(
        &self,
        index: usize,
        values: &Map<String, Value>,
        complete: bool,
        kept: &[String],
    ) -> Result<()> {
        validation::row_values(&self.table.columns, values, complete, kept).map_err(|error| {
            match error.fields.first() {
                Some(field) => refused_at(
                    index,
                    &format!("/values{}", field.path),
                    field.message.clone(),
                ),
                None => refused_at(index, "/values", error.message),
            }
        })
    }

    /// An item column names an item the key reads, of an admitted type, outside the bin unless the row already holds it.
    fn refuse_references(
        &mut self,
        index: usize,
        values: &Map<String, Value>,
        held: Option<&Map<String, Value>>,
    ) -> Result<()> {
        let tx = self.unit.tx();
        for column in self.table.item_columns() {
            let Some(id) = values.get(column).and_then(Value::as_str) else {
                continue;
            };
            let unchanged = held
                .and_then(|refs| refs.get(column))
                .and_then(Value::as_str)
                == Some(id);
            let reads = |(type_id, source): &Named| self.unit.caller.may_read_item(type_id, source);
            let found = if unchanged {
                items::type_and_source_of(tx, id)?.filter(reads)
            } else {
                match self.referenced.get(id) {
                    Some(known) => known.clone(),
                    None => items::live_type_and_source_of(tx, id)?.filter(reads),
                }
            };
            let Some((type_id, source)) = found else {
                return Err(refused_at(
                    index,
                    &format!("/values/{}", token(column)),
                    "No item this key may read, outside the bin, has this id.",
                ));
            };
            let admitted = self
                .table
                .columns
                .get(column)
                .and_then(|definition| definition.get("type_constraints"))
                .and_then(Value::as_array)
                .is_none_or(|admits| {
                    admits
                        .iter()
                        .filter_map(Value::as_str)
                        .any(|admit| self.catalog.rules.matches(admit, &type_id))
                });
            if !admitted {
                return Err(refused_at(
                    index,
                    &format!("/values/{}", token(column)),
                    format!("The column does not take an item of type \"{type_id}\"."),
                ));
            }
            if !unchanged {
                self.referenced
                    .insert(id.to_string(), Some((type_id, source)));
            }
        }
        Ok(())
    }

    fn mark_refs(&self, refs: &mut Map<String, Value>, values: &Map<String, Value>) {
        for (column, value) in values {
            refs.remove(column);
            let declared = self
                .table
                .item_columns()
                .any(|item_column| item_column == column);
            if declared && value.is_string() {
                refs.insert(column.clone(), value.clone());
            }
        }
    }

    fn name_referenced(&mut self) -> Result<()> {
        let tx = self.unit.tx();
        for (_, change) in &self.changed {
            let Changed::Held { refs, .. } = change else {
                continue;
            };
            for id in refs.values().filter_map(Value::as_str) {
                if !self.referenced.contains_key(id) {
                    self.referenced
                        .insert(id.to_string(), items::type_and_source_of(tx, id)?);
                }
            }
        }
        Ok(())
    }

    fn note(&mut self, id: &str, change: Changed) {
        match self.changed.iter_mut().find(|(held, _)| held == id) {
            Some((_, held)) => *held = change,
            None => self.changed.push((id.to_string(), change)),
        }
    }

    fn table_seq(&mut self) -> Result<i64> {
        if let Some(seq) = self.table_seq {
            return Ok(seq);
        }
        let seq = store::open(
            self.unit.tx(),
            self.host.seq,
            &self.table.name,
            &self.table.kept,
            &self.batch_id,
            &self.unit.at,
        )?;
        self.table_seq = Some(seq);
        Ok(seq)
    }

    fn begin(&mut self, id: &str, held: bool, mark: Option<i64>) -> Result<(i64, i64)> {
        let table = self.table_seq()?;
        let unit = self.unit;
        let batch = match self.batch_seq {
            Some(batch) => batch,
            None => {
                let batch = store::open_batch(
                    unit.tx(),
                    table,
                    &self.batch_id,
                    &unit.at,
                    self.undoes.as_deref(),
                )?;
                self.batch_seq = Some(batch);
                batch
            }
        };
        if self.logged.insert(id.to_string()) {
            store::log_before(unit.tx(), batch, table, id, held, mark.unwrap_or(batch))?;
        }
        Ok((table, batch))
    }

    fn version(&mut self) -> Result<i64> {
        if let Some(version) = self.version {
            return Ok(version);
        }
        let version = store::next_version(self.unit.tx(), self.unit.instant.ms())?;
        self.version = Some(version);
        Ok(version)
    }

    fn stamps_held(&mut self, ops: &[Op]) -> Result<HashMap<String, Stamped>> {
        let mut stamps = HashMap::new();
        let named = ops.iter().filter_map(|op| match op {
            Op::Put { id, .. } => id.as_ref(),
            Op::Patch { id, .. } | Op::Delete { id, .. } => Some(id),
        });
        for id in named {
            if let Some(held) = store::row(self.unit.tx(), self.table_seq, id)? {
                let stamped = self.stamped(&held)?;
                stamps.insert(id.clone(), stamped);
            }
        }
        Ok(stamps)
    }

    fn found(&mut self, ops: &[Op]) -> Result<HashMap<String, Found>> {
        let mut found = HashMap::new();
        for (id, _) in ops.iter().filter_map(read_of) {
            if found.contains_key(id) {
                continue;
            }
            if let Some(held) = store::row(self.unit.tx(), self.table_seq, id)? {
                let shown = self.shown(&held.values, &held.refs)?;
                found.insert(
                    id.to_string(),
                    Found {
                        version: held.version,
                        fingerprint: held.fingerprint,
                        shown,
                    },
                );
            }
        }
        Ok(found)
    }

    fn stamped(&mut self, held: &Held) -> Result<Stamped> {
        let shown = self.shown(&held.values, &held.refs)?;
        Ok(self.disclosing(
            held.version,
            held.fingerprint.filter(|_| shown),
            &held.values,
            &held.refs,
        ))
    }

    fn disclosing(
        &self,
        version: i64,
        fingerprint: Option<Digest>,
        values: &Map<String, Value>,
        refs: &Map<String, Value>,
    ) -> Stamped {
        let items = self.table.item_names();
        Stamped {
            version,
            fingerprint,
            covers: refs
                .values()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect(),
            unrecorded: unrecorded(&items, values, refs).next().is_some(),
        }
    }

    // The answer holds only the columns `expect` names, so a replay holds the key to those.
    fn expect_changed(
        &self,
        index: usize,
        id: String,
        row: Value,
        held: &Held,
        expect: &Map<String, Value>,
    ) -> Landing {
        let named = |map: &Map<String, Value>| -> Map<String, Value> {
            map.iter()
                .filter(|(column, _)| expect.contains_key(column.as_str()))
                .map(|(column, value)| (column.clone(), value.clone()))
                .collect()
        };
        let need = self
            .disclosing(held.version, None, &named(&held.values), &named(&held.refs))
            .values_disclosure("/error/details/row/values".to_string());
        changed(index, id, Some((row, need)))
    }

    fn shown(&mut self, values: &Map<String, Value>, refs: &Map<String, Value>) -> Result<bool> {
        let withheld = self.sight.withheld(
            self.unit.tx(),
            &self.unit.caller,
            &self.table.item_names(),
            values,
            refs,
        )?;
        Ok(withheld.is_empty())
    }

    fn store_row(
        &mut self,
        id: &str,
        held: Option<i64>,
        values: Map<String, Value>,
        refs: Map<String, Value>,
        mark: Option<i64>,
    ) -> Result<Stamped> {
        let (table, own) = self.begin(id, held.is_some(), mark)?;
        let batch = mark.unwrap_or(own);
        let version = self.version()?;
        let shown = self.shown(&values, &refs)?;
        let unit = self.unit;
        let body = Value::Object(values.clone()).to_string();
        let fingerprint = store::put(
            unit.tx(),
            &store::Written {
                table,
                id,
                at: &unit.at,
                batch,
                body: &body,
                refs: refs_text(&refs).as_deref(),
                order: self.table.kept.order.as_ref(),
                version,
            },
        )?;
        let stamped = self.disclosing(version, shown.then_some(fingerprint), &values, &refs);
        keys::keep(unit.tx(), table, id, &self.sorts)?;
        search::index(
            unit.tx(),
            table,
            id,
            &self.table.kept.searched,
            &values,
            &refs,
        )?;
        let printed = store::printed_len(&values);
        match held {
            Some(bytes) => self.bytes += printed - bytes,
            None => {
                self.count += 1;
                self.bytes += printed;
            }
        }
        self.note(
            id,
            Changed::Held {
                values,
                refs,
                version,
                fingerprint,
            },
        );
        Ok(stamped)
    }

    fn remove_row(&mut self, id: &str) -> Result<bool> {
        let unit = self.unit;
        let Some(table) = self.table_seq else {
            return Ok(false);
        };
        if store::marker(unit.tx(), table, id)?.is_none() {
            return Ok(false);
        }
        self.begin(id, true, None)?;
        search::forget(unit.tx(), table, id)?;
        keys::forget(unit.tx(), table, id, &self.sorts)?;
        let bytes = store::delete(unit.tx(), table, id)?
            .ok_or_else(|| Refusal::internal("a held row did not delete"))?;
        self.count -= 1;
        self.bytes -= bytes;
        self.note(id, Changed::Deleted);
        Ok(true)
    }

    fn land(&mut self, index: usize, op: Op, read: &Judged<'_>) -> Result<Landing> {
        let tx = self.unit.tx();
        match op {
            Op::Put {
                id,
                values: sent,
                read: named,
            } => {
                let id = id.unwrap_or_else(|| Uuid::now_v7().to_string());
                let held = store::row(tx, self.table_seq, &id)?;
                let kept = match &held {
                    Some(held) => self.refuse_withheld(index, held, &sent)?,
                    None => Vec::new(),
                };
                self.refuse_references(index, &sent, held.as_ref().map(|held| &held.refs))?;
                self.refuse_values(index, &sent, true, &kept)?;
                let mut refs = Map::new();
                self.mark_refs(&mut refs, &sent);
                let mut values = sent;
                values.retain(|_, value| !value.is_null());
                if let Some(held) = &held {
                    for column in &kept {
                        if let Some(value) = held.values.get(column) {
                            values.insert(column.clone(), value.clone());
                        }
                        if let Some(target) = held.refs.get(column) {
                            refs.insert(column.clone(), target.clone());
                        }
                    }
                }
                refuse_wide(index, &values)?;
                let same = held
                    .as_ref()
                    .filter(|held| number::same_object(&held.values, &values));
                if same.is_none() && !read.proven(&id, named.as_ref()) {
                    return Ok(changed(index, id, None));
                }
                if let Some(held) = same {
                    let fingerprint = held.fingerprint.filter(|_| kept.is_empty());
                    return Ok(Landing::Landed(Landed {
                        id,
                        outcome: Outcome::Unchanged,
                        stamped: Some(self.disclosing(
                            held.version,
                            fingerprint,
                            &held.values,
                            &held.refs,
                        )),
                    }));
                }
                let held = held.map(|held| held.bytes);
                let stamped = self.store_row(&id, held, values, refs, None)?;
                let outcome = match held {
                    Some(_) => Outcome::Replaced,
                    None => Outcome::Created,
                };
                Ok(Landing::Landed(Landed {
                    id,
                    outcome,
                    stamped: Some(stamped),
                }))
            }
            Op::Patch {
                id,
                values,
                expect,
                read: named,
            } => {
                if let Some(expect) = &expect {
                    self.refuse_undeclared_expected(index, expect)?;
                }
                let Some(held) = store::row(tx, self.table_seq, &id)? else {
                    return Err(not_found_row()
                        .with_detail("operation", index)
                        .with_detail("id", id.as_str()));
                };
                let withheld = self.refuse_withheld(index, &held, &values)?;
                if let Some(expect) = &expect {
                    self.refuse_withheld(index, &held, expect)?;
                    if let Some(row) = expect_failed(&id, &held, expect) {
                        return Ok(self.expect_changed(index, id, row, &held, expect));
                    }
                }
                self.refuse_references(index, &values, Some(&held.refs))?;
                self.refuse_values(index, &values, false, &[])?;
                let mut refs = held.refs.clone();
                self.mark_refs(&mut refs, &values);
                let mut next = held.values.clone();
                for (column, value) in values {
                    if value.is_null() {
                        next.shift_remove(&column);
                    } else {
                        next.insert(column, value);
                    }
                }
                let same = number::same_object(&next, &held.values);
                if !same && !read.proven(&id, named.as_ref()) {
                    return Ok(changed(index, id, None));
                }
                if same {
                    let fingerprint = held.fingerprint.filter(|_| withheld.is_empty());
                    return Ok(Landing::Landed(Landed {
                        id,
                        outcome: Outcome::Unchanged,
                        stamped: Some(self.disclosing(
                            held.version,
                            fingerprint,
                            &held.values,
                            &held.refs,
                        )),
                    }));
                }
                refuse_wide(index, &next)?;
                let stamped = self.store_row(&id, Some(held.bytes), next, refs, None)?;
                Ok(Landing::Landed(Landed {
                    id,
                    outcome: Outcome::Patched,
                    stamped: Some(stamped),
                }))
            }
            Op::Delete { id, expect, .. } => {
                if let Some(expect) = &expect {
                    self.refuse_undeclared_expected(index, expect)?;
                    if let Some(held) = store::row(tx, self.table_seq, &id)? {
                        self.refuse_withheld(index, &held, expect)?;
                        if let Some(row) = expect_failed(&id, &held, expect) {
                            return Ok(self.expect_changed(index, id, row, &held, expect));
                        }
                    }
                }
                let outcome = match self.remove_row(&id)? {
                    true => Outcome::Deleted,
                    false => Outcome::Absent,
                };
                Ok(Landing::Landed(Landed::gone(id, outcome)))
            }
        }
    }

    fn settle(mut self, host: &Host) -> Result<Option<String>> {
        self.name_referenced()?;
        let unit = self.unit;
        let (Some(table), Some(batch), false) =
            (self.table_seq, self.batch_seq, self.changed.is_empty())
        else {
            return Ok(None);
        };
        let tx = unit.tx();
        store::close_batch(tx, batch, self.changed.len() as i64)?;
        for (id, change) in &self.changed {
            match change {
                Changed::Deleted => store::log_removed(tx, batch, id)?,
                Changed::Held { refs, .. } => {
                    if let Some(refs) = refs_text(refs) {
                        store::log_after_refs(tx, batch, id, &refs)?;
                    }
                }
            }
        }
        let at = unit.at.as_str();
        store::summarize(tx, table, self.count, self.bytes, &self.batch_id, at)?;
        // The item's own write moves the backup counter, once for the batch.
        items::mark_activity(tx, host.seq, at)?;
        items::note_writer(tx, &unit.caller, host.seq, &host.source)?;
        events::announce(
            unit,
            &events::Announced {
                host,
                table: &self.table.name,
                batch: &self.batch_id,
                undoes: self.undoes.as_deref(),
                at,
                changed: &self.changed,
                referenced: &self.referenced,
                items: &self.table.item_names(),
                ids_only: false,
            },
        )?;
        let mut audited = json!({
            "table": self.table.name,
            "batch": self.batch_id,
            "rows": self.changed.len(),
        });
        if let Some(undoes) = &self.undoes {
            audited["undoes"] = json!(undoes);
        }
        unit.audit("item", &host.id, Some(audited))?;
        Ok(Some(at.to_string()))
    }
}

impl<'a, 'c> Batch<'a, 'c> {
    fn new(
        unit: &'a Unit<'a, 'c>,
        catalog: &'a Catalog,
        host: &'a Host,
        table: &'a Table,
        undoes: Option<String>,
    ) -> Result<Batch<'a, 'c>> {
        let table_seq = store::table_seq(unit.tx(), host.seq, &table.name)?;
        let sorts = match table_seq {
            Some(seq) => keys::kept(unit.tx(), seq)?,
            None => Vec::new(),
        };
        Ok(Batch {
            unit,
            catalog,
            host,
            table,
            table_seq,
            sorts,
            batch_id: Uuid::now_v7().to_string(),
            undoes,
            batch_seq: None,
            version: None,
            logged: HashSet::new(),
            referenced: HashMap::new(),
            sight: Sight::of(&unit.caller),
            changed: Vec::new(),
            count: 0,
            bytes: 0,
        })
    }
}

pub async fn write(
    app: &App,
    caller: &Caller,
    claim: Option<Claim>,
    item_id: String,
    table: String,
    ops: Vec<Op>,
) -> Result<Done> {
    let cache = app.catalog_handle();
    app.write(caller, "rows.write", move |unit| {
        let catalog = catalog::current(&cache, unit.tx(), Snapshot::Pending)?;
        let host = items::writable_host(unit, &catalog, claim.as_ref(), &item_id)?;
        let table = table_of(&catalog, &host, &table)?;
        let mut batch = Batch::new(unit, &catalog, &host, &table, None)?;
        let before = batch.stamps_held(&ops)?;
        let found = batch.found(&ops)?;
        let judged = Judged { found: &found };
        let mut refusals: Vec<Refused> = Vec::new();
        let mut results = Vec::with_capacity(ops.len());
        // Noted only once every operation has landed: a refused batch keeps no `/results` answer to withhold from.
        let mut disclosed = Vec::new();
        // One pass in order, so every refused precondition is named; a refused operation leaves
        // the rows as the operations before it left them.
        for (index, op) in ops.into_iter().enumerate() {
            if let Some(id) = refused_before(&op, &found) {
                refusals.push(Refused {
                    index,
                    id: id.map(str::to_string),
                    expected: None,
                });
                continue;
            }
            let landed = match batch.land(index, op, &judged) {
                Ok(Landing::Landed(landed)) => landed,
                Ok(Landing::Refused(refused)) => {
                    refusals.push(refused);
                    continue;
                }
                Err(refusal) if refusals.is_empty() || refusal.code.status() >= 500 => {
                    return Err(refusal);
                }
                Err(_) => break,
            };
            let mut result = json!({ "id": landed.id, "outcome": landed.outcome.word() });
            if let Some(stamped) = landed.stamped {
                stamped.answer(&mut result, "version", "fingerprint");
                let previous = before.get(&landed.id);
                if let Some(previous) = previous {
                    previous.answer(&mut result, "previous_version", "previous_fingerprint");
                }
                disclosed.extend(stamped.disclosure(format!("/results/{index}/fingerprint")));
                if let Some(previous) = previous {
                    disclosed.extend(
                        previous.disclosure(format!("/results/{index}/previous_fingerprint")),
                    );
                }
            }
            results.push(result);
        }
        row_changed(&refusals, &before, claim.as_ref())?;
        let batch_id = batch.batch_id.clone();
        let answer = match batch.settle(&host)? {
            Some(at) => json!({ "batch": batch_id, "last_activity_at": at, "results": results }),
            None => json!({
                "batch": null,
                "last_activity_at": host.last_activity_at,
                "results": results,
            }),
        };
        if let Some(claim) = &claim {
            for need in disclosed {
                claim.note(need);
            }
        }
        completed(unit, claim.as_ref(), answer.to_string())
    })
    .await
}

fn completed(unit: &Unit<'_, '_>, claim: Option<&Claim>, body: String) -> Result<Done> {
    if let Some(claim) = claim {
        idempotency::complete(unit, claim, 200, body.as_bytes())?;
    }
    Ok(Done { status: 200, body })
}
