use std::collections::{BTreeSet, HashMap};

use rusqlite::Transaction;
use serde_json::{Map, Value, json};
use uuid::Uuid;

use super::events::{self, Announced};
use super::lifecycle::CLEANUP_JOB;
use super::search;
use super::sort_key::Sorted;
use super::store::{self, Held};
use super::{
    Changed, Kept, MAX_OPERATIONS, Named, Sight, item_columns_of, keys, refs_text, tables_of_host,
};
use crate::app::access::Caller;
use crate::app::archive::checks::RowKey;
use crate::app::catalog::Catalog;
use crate::app::housekeeping;
use crate::app::items::{self, Host, Reader};
use crate::app::refusal::{Refusal, Result};
use crate::app::unit::Unit;

const PAGE: i64 = 1000;

pub(crate) struct ArchivedRow {
    pub line: Value,
    pub host: (String, String),
    pub types: BTreeSet<String>,
    pub unheld: bool,
}

#[derive(Default)]
struct Types(HashMap<String, Option<Named>>);

impl Types {
    fn of(&mut self, tx: &Transaction<'_>, id: &str) -> Result<Option<Named>> {
        if let Some(known) = self.0.get(id) {
            return Ok(known.clone());
        }
        let found = items::type_and_source_of(tx, id)?;
        self.0.insert(id.to_string(), found.clone());
        Ok(found)
    }
}

pub(crate) struct CarriedTable {
    seq: i64,
    pub item_id: String,
    pub table: String,
    pub last_batch: String,
    pub bytes: i64,
    host: (String, String),
    items: Vec<String>,
}

pub(crate) fn carried(
    read: &Reader<'_, '_>,
    carried: impl Fn(i64) -> bool,
) -> Result<Vec<CarriedTable>> {
    let mut tables = Vec::new();
    store::carried_tables(read.tx, |table| {
        if carried(table.item_seq) {
            let items = item_columns_of(
                &read.catalog,
                &table.type_id,
                &table.properties,
                &table.table,
            )?;
            tables.push(CarriedTable {
                items,
                seq: table.table_seq,
                item_id: table.item_id,
                table: table.table,
                last_batch: table.last_batch,
                bytes: table.bytes,
                host: (table.type_id, table.source),
            });
        }
        Ok(())
    })?;
    Ok(tables)
}

pub(crate) struct Rows {
    // An export answers by the type map, whatever a connector key's mapping holds.
    caller: Caller,
    sight: Sight,
    types: Types,
}

impl Rows {
    pub fn of(read: &Reader<'_, '_>) -> Rows {
        let caller = read.caller.by_type_map();
        Rows {
            sight: Sight::of(&caller),
            caller,
            types: Types::default(),
        }
    }

    pub fn read(
        &mut self,
        read: &Reader<'_, '_>,
        table: &CarriedTable,
        mut each: impl FnMut(ArchivedRow) -> Result<()>,
    ) -> Result<()> {
        let tx = read.tx;
        let mut after = String::new();
        loop {
            let page = store::rows_after(tx, table.seq, &after, PAGE)?;
            let Some(last) = page.last() else {
                return Ok(());
            };
            after = last.id.clone();
            for Held {
                id,
                updated_at,
                mut values,
                mut refs,
                version,
                ..
            } in page
            {
                let items: Vec<&str> = table.items.iter().map(String::as_str).collect();
                for column in self
                    .sight
                    .withheld(tx, &self.caller, &items, &values, &refs)?
                {
                    values.remove(&column);
                    refs.remove(&column);
                }
                let mut row = ArchivedRow {
                    line: Value::Null,
                    host: table.host.clone(),
                    types: BTreeSet::new(),
                    unheld: false,
                };
                let mut marked: Vec<&String> = refs.keys().collect();
                marked.sort();
                for target in refs.values().filter_map(Value::as_str) {
                    match self.types.of(tx, target)? {
                        Some((type_id, _)) => {
                            row.types.insert(type_id);
                        }
                        None => row.unheld = true,
                    }
                }
                let mut line = json!({
                    "item_id": table.item_id,
                    "table": table.table,
                    "id": id,
                    "values": values,
                    "updated_at": updated_at,
                    "version": version,
                });
                if !marked.is_empty() {
                    line["refs"] = json!(marked);
                }
                row.line = line;
                each(row)?;
            }
        }
    }
}

struct Run {
    host: Host,
    table: String,
    table_seq: i64,
    kept: Kept,
    sorts: Vec<Sorted>,
    batch: String,
    announced: Option<String>,
    changed: Vec<(String, Changed)>,
    held: usize,
    over: bool,
    count: i64,
    bytes: i64,
    changed_at: String,
    unrecorded: bool,
}

pub(crate) struct Restoring<'a, 'u, 'c> {
    unit: &'a Unit<'u, 'c>,
    catalog: &'a Catalog,
    run: Option<Run>,
    types: Types,
    /// The highest version a row of the archive carried, which later versions go above.
    highest: i64,
    /// The one version given to rows whose archive carries none.
    given: Option<i64>,
    pub imported: usize,
    pub skipped: usize,
}

impl<'a, 'u, 'c> Restoring<'a, 'u, 'c> {
    pub fn new(unit: &'a Unit<'u, 'c>, catalog: &'a Catalog) -> Self {
        Restoring {
            unit,
            catalog,
            run: None,
            types: Types::default(),
            highest: 0,
            given: None,
            imported: 0,
            skipped: 0,
        }
    }

    /// `versioned` where the archive's version carries each row's own.
    pub fn row(&mut self, line: &Value, key: RowKey, written: bool, versioned: bool) -> Result<()> {
        if !written {
            self.skipped += 1;
            return Ok(());
        }
        let tx = self.unit.tx();
        let version = match (versioned, self.given) {
            (true, _) => {
                let version = line
                    .get("version")
                    .and_then(Value::as_i64)
                    .ok_or_else(|| Refusal::internal("a checked row has no version"))?;
                self.highest = self.highest.max(version);
                version
            }
            (false, Some(given)) => given,
            (false, None) => {
                let given = store::next_version(tx, self.unit.instant.ms())?;
                self.given = Some(given);
                given
            }
        };
        let same = self
            .run
            .as_ref()
            .is_some_and(|run| run.host.id == key.item_id && run.table == key.table);
        if !same {
            self.close()?;
            let host = items::host_of(tx, &key.item_id)?
                .ok_or_else(|| Refusal::internal("a restored row's item is gone"))?;
            let batch = Uuid::now_v7().to_string();
            let declared = tables_of_host(self.catalog, &host)?
                .into_iter()
                .find(|table| table.name == key.table);
            let kept = declared.map(|table| table.kept).unwrap_or_default();
            let table_seq = store::open(tx, host.seq, &key.table, &kept, &batch, &self.unit.at)?;
            let sorts = keys::kept(tx, table_seq)?;
            self.run = Some(Run {
                host,
                table: key.table.clone(),
                table_seq,
                kept,
                sorts,
                batch,
                announced: None,
                changed: Vec::new(),
                held: 0,
                over: false,
                count: 0,
                bytes: 0,
                changed_at: String::new(),
                unrecorded: false,
            });
        }
        let run = self
            .run
            .as_mut()
            .ok_or_else(|| Refusal::internal("a restore's table was lost"))?;
        let values = line
            .get("values")
            .and_then(Value::as_object)
            .cloned()
            .ok_or_else(|| Refusal::internal("a checked row holds no values"))?;
        let updated_at = line
            .get("updated_at")
            .and_then(Value::as_str)
            .map(|text| marfa_rules::time::rfc3339(text, "updated_at"))
            .transpose()
            .map_err(|_| Refusal::internal("a checked row's updated_at does not read"))?
            .ok_or_else(|| Refusal::internal("a checked row has no updated_at"))?;
        let mut refs = Map::new();
        for column in line
            .get("refs")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if let Some(target) = values.get(column) {
                refs.insert(column.to_string(), target.clone());
            }
        }
        run.unrecorded |= run.kept.items.iter().any(|column| {
            values.get(column).is_some_and(Value::is_string) && !refs.contains_key(column)
        });
        let body = Value::Object(values.clone()).to_string();
        store::insert(
            tx,
            &store::Written {
                table: run.table_seq,
                id: &key.id,
                at: &updated_at,
                batch: store::UNLOGGED,
                body: &body,
                refs: refs_text(&refs).as_deref(),
                order: run.kept.order.as_ref(),
                version,
            },
        )?;
        keys::keep(tx, run.table_seq, &key.id, &run.sorts)?;
        search::index(
            tx,
            run.table_seq,
            &key.id,
            &run.kept.searched,
            &values,
            &refs,
        )?;
        run.count += 1;
        run.bytes += body.len() as i64;
        if updated_at > run.changed_at {
            run.changed_at = updated_at;
        }
        run.held += body.len();
        if run.held > events::VALUES_CAP && !run.over {
            run.over = true;
            for (_, change) in &mut run.changed {
                if let Changed::Held { values, refs, .. } = change {
                    values.clear();
                    refs.clear();
                }
            }
        }
        let change = match run.over {
            true => Changed::Held {
                values: Map::new(),
                refs: Map::new(),
                version,
            },
            false => Changed::Held {
                values,
                refs,
                version,
            },
        };
        run.changed.push((key.id, change));
        self.imported += 1;
        if run.changed.len() == MAX_OPERATIONS {
            self.announce()?;
        }
        Ok(())
    }

    fn announce(&mut self) -> Result<()> {
        let tx = self.unit.tx();
        let Some(run) = self.run.as_mut() else {
            return Ok(());
        };
        if run.changed.is_empty() {
            return Ok(());
        }
        let mut referenced = HashMap::new();
        for (_, change) in &run.changed {
            if let Changed::Held { refs, .. } = change {
                for id in refs.values().filter_map(Value::as_str) {
                    referenced.insert(id.to_string(), self.types.of(tx, id)?);
                }
            }
        }
        events::announce(
            self.unit,
            &Announced {
                host: &run.host,
                table: &run.table,
                batch: &run.batch,
                undoes: None,
                at: &run.host.last_activity_at,
                changed: &run.changed,
                referenced: &referenced,
                items: &run
                    .kept
                    .items
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>(),
                ids_only: run.over,
            },
        )?;
        run.changed.clear();
        run.held = 0;
        run.over = false;
        let next = Uuid::now_v7().to_string();
        run.announced = Some(std::mem::replace(&mut run.batch, next));
        Ok(())
    }

    fn close(&mut self) -> Result<()> {
        self.announce()?;
        let Some(run) = self.run.take() else {
            return Ok(());
        };
        let batch = run
            .announced
            .ok_or_else(|| Refusal::internal("a restored table announced no batch"))?;
        store::summarize(
            self.unit.tx(),
            run.table_seq,
            run.count,
            run.bytes,
            &batch,
            &run.changed_at,
        )?;
        if run.unrecorded {
            store::record_later(self.unit.tx(), run.table_seq, &run.kept.items)?;
            housekeeping::bring_forward(self.unit.tx(), CLEANUP_JOB, &self.unit.at)?;
        }
        Ok(())
    }

    pub fn finish(mut self) -> Result<(usize, usize)> {
        self.close()?;
        if self.highest > 0 {
            store::raise_version(self.unit.tx(), self.highest)?;
        }
        Ok((self.imported, self.skipped))
    }
}
