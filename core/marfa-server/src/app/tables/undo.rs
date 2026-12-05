use std::collections::BTreeSet;

use marfa_rules::number;
use serde_json::{Map, Value, json};

use super::store::{self, Before, Change, Held};
use super::{Batch, completed, table_of};
use crate::app::App;
use crate::app::access::Caller;
use crate::app::catalog::{self, Snapshot};
use crate::app::idempotency::Claim;
use crate::app::items;
use crate::app::items::write::Done;
use crate::app::refusal::{Code, Refusal, Result};

pub(crate) fn not_found_batch() -> Refusal {
    Refusal::new(
        Code::BatchNotFound,
        "The table's change log holds no batch with this id.",
    )
}

enum Step {
    Unchanged(Option<i64>),
    Remove,
    PutBack(Before),
}

fn as_before(held: Option<&Held>, before: Option<&Before>) -> bool {
    match (held, before) {
        (None, None) => true,
        (Some(held), Some(before)) => {
            number::same_object(&held.values, &before.values) && held.refs == before.refs
        }
        _ => false,
    }
}

impl Batch<'_, '_> {
    /// Gives each item column's text that names an item the reference the log did not keep, so the put-back leaves no value for the cleanup job to find.
    fn record_named(
        &self,
        values: &Map<String, Value>,
        mut refs: Map<String, Value>,
    ) -> Result<Map<String, Value>> {
        for column in self.table.item_names() {
            let Some(id) = values.get(column).and_then(Value::as_str) else {
                continue;
            };
            if !refs.contains_key(column) && items::type_of(self.unit.tx(), id)?.is_some() {
                refs.insert(column.to_string(), Value::String(id.to_string()));
            }
        }
        Ok(refs)
    }

    /// Refuses before any comparison, so the answer never turns on a withheld value. A row the
    /// batch created is removed or left by whether it is there, which compares no value.
    fn refuse_withheld_undo(&mut self, change: &Change, held: Option<&Held>) -> Result<()> {
        let Some(before) = &change.before else {
            return Ok(());
        };
        let unit = self.unit;
        let mut withheld = BTreeSet::new();
        let none = Map::new();
        let items = self.table.item_names();
        for (values, refs) in [
            Some((&before.values, &before.refs)),
            Some((&none, &change.after_refs)),
            held.map(|held| (&held.values, &held.refs)),
        ]
        .into_iter()
        .flatten()
        {
            withheld.extend(
                self.sight
                    .withheld(unit.tx(), &unit.caller, &items, values, refs)?,
            );
        }
        match withheld.first() {
            Some(column) => Err(Refusal::new(
                Code::Forbidden,
                format!(
                    "The column \"{column}\" of row {} holds or held an item this key may not read, so the key may not undo the batch.",
                    change.id
                ),
            )
            .with_detail("row", change.id.as_str())
            .with_detail("column", column.as_str())),
            None => Ok(()),
        }
    }

    fn plan(
        &self,
        table: i64,
        change: Change,
        held: Option<Held>,
    ) -> Result<Option<(String, Option<Held>, Step)>> {
        let tx = self.unit.tx();
        if as_before(held.as_ref(), change.before.as_ref()) {
            // A batch that left a row as it found it still marks it until undone.
            let restore = match (&change.before, change.after) {
                (Some(before), Some(mark))
                    if store::marker(tx, table, &change.id)? == Some(mark) =>
                {
                    Some(before.batch)
                }
                _ => None,
            };
            return Ok(Some((change.id, held, Step::Unchanged(restore))));
        }
        let standing = match change.after {
            Some(mark) => held.is_some() && store::marker(tx, table, &change.id)? == Some(mark),
            None => held.is_none(),
        };
        if !standing {
            return Ok(None);
        }
        let step = match change.before {
            None => Step::Remove,
            Some(before) => Step::PutBack(before),
        };
        Ok(Some((change.id, held, step)))
    }
}

pub async fn undo(
    app: &App,
    caller: &Caller,
    claim: Option<Claim>,
    item_id: String,
    table: String,
    batch: String,
) -> Result<Done> {
    let cache = app.catalog_handle();
    app.write(caller, "rows.undo", move |unit| {
        let catalog = catalog::current(&cache, unit.tx(), Snapshot::Pending)?;
        let host = items::writable_host(unit, &catalog, claim.as_ref(), &item_id)?;
        let table = table_of(&catalog, &host, &table)?;
        let mut undoing = Batch::new(unit, &catalog, &host, &table, Some(batch.clone()))?;
        let seq = undoing.table_seq.ok_or_else(not_found_batch)?;
        let undone = store::batch(unit.tx(), seq, &batch)?.ok_or_else(not_found_batch)?;
        let mut found = Vec::new();
        for change in store::changes(unit.tx(), undone.seq)? {
            let held = store::row(unit.tx(), Some(seq), &change.id)?;
            undoing.refuse_withheld_undo(&change, held.as_ref())?;
            found.push((change, held));
        }
        let mut steps = Vec::new();
        let mut later = Vec::new();
        for (change, held) in found {
            let id = change.id.clone();
            match undoing.plan(seq, change, held)? {
                Some(step) => steps.push(step),
                None => later.push(id),
            }
        }
        if !later.is_empty() {
            return Err(Refusal::new(
                Code::UndoConflict,
                "A later batch changed rows this batch changed. Undo the later batches first.",
            )
            .with_detail("rows", later));
        }
        let mut results = Vec::with_capacity(steps.len());
        let mut stamps = Vec::new();
        for (index, (id, held, step)) in steps.into_iter().enumerate() {
            let result = match step {
                Step::Unchanged(restore) => {
                    if let Some(mark) = restore {
                        store::set_marker(unit.tx(), seq, &id, mark)?;
                    }
                    json!({ "id": id, "outcome": "unchanged" })
                }
                Step::Remove => {
                    undoing.remove_row(&id)?;
                    json!({
                        "id": id,
                        "outcome": "deleted",
                        "version": null,
                        "fingerprint": null,
                        "values": null,
                    })
                }
                Step::PutBack(before) => {
                    let outcome = if held.is_some() {
                        "replaced"
                    } else {
                        "created"
                    };
                    let held = held.map(|held| held.bytes);
                    let Before {
                        batch,
                        values,
                        refs,
                    } = before;
                    let refs = undoing.record_named(&values, refs)?;
                    let shown = Value::Object(values.clone());
                    let stamped = undoing.store_row(&id, held, values, refs, Some(batch))?;
                    let mut result = json!({ "id": id, "outcome": outcome });
                    stamped.answer(&mut result, "version", "fingerprint");
                    result["values"] = shown;
                    stamps.push((index, stamped));
                    result
                }
            };
            results.push(result);
        }
        // Noted once every row has landed, so a refusal keeps no need for an answer it never gave.
        if let Some(claim) = &claim {
            for (index, stamped) in &stamps {
                if let Some(need) = stamped.disclosure(format!("/results/{index}/fingerprint")) {
                    claim.note(need);
                }
                claim.note(stamped.values_disclosure(format!("/results/{index}/values")));
            }
        }
        let undo_id = undoing.batch_id.clone();
        let answer = match undoing.settle(&host)? {
            Some(at) => json!({
                "batch": undo_id,
                "undoes": undone.id,
                "last_activity_at": at,
                "results": results,
            }),
            None => json!({
                "batch": null,
                "undoes": undone.id,
                "last_activity_at": host.last_activity_at,
                "results": results,
            }),
        };
        completed(unit, claim.as_ref(), answer.to_string())
    })
    .await
}

#[cfg(test)]
mod tests {
    use serde_json::{Map, Value};

    use super::*;

    fn values(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap()
    }

    fn held(values: Map<String, Value>) -> Held {
        Held {
            id: "row".into(),
            updated_at: "then".into(),
            values,
            refs: Map::new(),
            bytes: 0,
            version: 1,
            fingerprint: None,
        }
    }

    fn before(values: Map<String, Value>) -> Before {
        Before {
            batch: 1,
            values,
            refs: Map::new(),
        }
    }

    #[test]
    fn a_row_stands_as_it_was_where_a_number_reads_as_the_same_value() {
        let held = held(values(
            serde_json::from_str(r#"{"amount":1.0,"memo":"a"}"#).unwrap(),
        ));
        let same = before(values(json!({ "amount": 1, "memo": "a" })));
        assert!(as_before(Some(&held), Some(&same)));
        // The witness: another number, and another value, do not.
        let other = before(values(json!({ "amount": 2, "memo": "a" })));
        assert!(!as_before(Some(&held), Some(&other)));
        let memo = before(values(json!({ "amount": 1, "memo": "b" })));
        assert!(!as_before(Some(&held), Some(&memo)));
    }
}
