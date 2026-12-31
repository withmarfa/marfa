use std::sync::Arc;

use marfa_rules::number;
use serde_json::{Map, Value, json};

use crate::import::{Change, Counts, LISTED, LISTED_BYTES, Outcome, Preview, Reasons, Sample};
use crate::link::{LinkAction, LinkChange};
use crate::run::{Account, Mark, Place, Report, Undo};
use crate::sheet::{Position, shown};
use crate::target::ColumnHint;

pub struct Plan {
    pub routing: Vec<(String, Option<String>)>,
    pub new_table: Option<(String, Vec<String>)>,
    pub hints: Vec<ColumnHint>,
    // The header and the edge type of each link.
    pub links: Vec<(String, String)>,
}

// The entries a document has room for, each as it is made.
struct Room(usize);

impl Room {
    fn list(&mut self, entries: impl Iterator<Item = Value>) -> Vec<Value> {
        entries
            .map_while(|entry| {
                let bytes = number::to_vec(&entry).ok()?.len();
                self.0 = self.0.checked_sub(bytes)?;
                Some(entry)
            })
            .collect()
    }
}

fn link_json(change: &LinkChange, links: &[(String, String)]) -> Value {
    let (header, edge_type) = &links[change.link];
    let mut entry = json!({
        "header": header,
        "edge_type": edge_type,
        "named": change.named.as_deref().map(shown),
    });
    match &change.action {
        LinkAction::Add { to } => {
            entry["action"] = json!("add");
            entry["to_id"] = json!(**to);
        }
        LinkAction::Move { edge, from, to, .. } => {
            entry["action"] = json!("move");
            entry["edge_id"] = json!(**edge);
            entry["from_to_id"] = json!(**from);
            entry["to_id"] = json!(**to);
        }
        LinkAction::Remove { edge, from, .. } => {
            entry["action"] = json!("remove");
            entry["edge_id"] = json!(**edge);
            entry["from_to_id"] = json!(**from);
        }
    }
    entry
}

fn hints_json(hints: &[ColumnHint]) -> Value {
    hints
        .iter()
        .map(|hint| json!({ "header": hint.header, "column": hint.column, "date_layouts": hint.layouts }))
        .collect()
}

fn sample_json(sample: &Sample) -> Value {
    json!({
        "position": sample.position.to_string(),
        "key": sample.key,
        "values": sample.values,
    })
}

fn changes_json(changes: &[Change]) -> Value {
    changes
        .iter()
        .map(|change| {
            json!({
                "field": change.field,
                "in_marfa": change.current,
                "from_file": change.file,
            })
        })
        .collect()
}

fn counts_json(counts: Counts) -> Value {
    json!({
        "new": counts.new,
        "changed": counts.changed,
        "unchanged": counts.unchanged,
        "refused": counts.refused,
    })
}

fn mark_json(position: Position, key: Option<&str>, note: &str) -> Value {
    json!({
        "position": position.to_string(),
        "key": key.map(shown),
        "note": note,
    })
}

fn marks_json(marks: &[Mark], room: &mut Room) -> Vec<Value> {
    room.list(
        marks
            .iter()
            .map(|mark| mark_json(mark.position, mark.key.as_deref(), &mark.note)),
    )
}

fn rejected_json(position: Position, reasons: &Reasons) -> Value {
    json!({
        "position": position.to_string(),
        "reasons": reasons.iter().map(|reason| reason.to_string()).collect::<Vec<_>>(),
    })
}

fn undo_json(undo: &Undo) -> [(&'static str, Vec<Value>); 6] {
    let texts = |ids: &[Arc<str>]| ids.iter().map(|id| json!(**id)).collect();
    [
        (
            "row_batches",
            undo.row_batches.iter().map(|batch| json!(batch)).collect(),
        ),
        ("created_items", texts(&undo.created_items)),
        (
            "changed_items",
            undo.changed_items
                .iter()
                .map(|item| {
                    json!({
                        "id": *item.id,
                        "version_before": item.before,
                        "version_after": item.after,
                    })
                })
                .collect(),
        ),
        ("added_links", texts(&undo.added_links)),
        (
            "moved_links",
            undo.moved_links
                .iter()
                .map(|link| {
                    json!({
                        "edge_id": *link.edge,
                        "from_to_id": *link.from,
                        "to_id": *link.to,
                    })
                })
                .collect(),
        ),
        (
            "removed_links",
            undo.removed_links
                .iter()
                .map(|link| {
                    json!({
                        "edge_type": link.edge_type,
                        "from_id": *link.item,
                        "to_id": *link.to,
                    })
                })
                .collect(),
        ),
    ]
}

// The lists of records in a report, in the order that they take its room.
const LISTS: [&str; 5] = [
    "refused",
    "changed_since_preview",
    "failed",
    "unsettled",
    "links_not_written",
];

// The entries a report has of one record, under the name of the list that holds each. None where it only counts the record.
pub(crate) fn account_json(
    position: Position,
    key: Option<&str>,
    account: &Account,
) -> Option<Value> {
    let [refused, changed, failed, unsettled, links_not_written] = LISTS;
    let mark = |note: &str| mark_json(position, key, note);
    let listed = match &account.place {
        Place::Refused(reasons) => Some((refused, rejected_json(position, reasons))),
        Place::Changed(note) => Some((changed, mark(note))),
        Place::Failed(note) => Some((failed, mark(note))),
        Place::Unsettled(note) => Some((unsettled, mark(note))),
        Place::Created | Place::Updated | Place::Unchanged | Place::NotAttempted => None,
    };
    let links = account.links_not_written.iter().map(|note| mark(note));
    let entries: Map<String, Value> = listed
        .map(|(name, entry)| (name, vec![entry]))
        .into_iter()
        .chain([(links_not_written, links.collect())])
        .chain(undo_json(&account.undo))
        .filter(|(_, entries)| !entries.is_empty())
        .map(|(name, entries)| (name.to_string(), Value::Array(entries)))
        .collect();
    (!entries.is_empty()).then_some(Value::Object(entries))
}

/// The whole report of the last `Progress` saved, from its `report` and what was last saved of each record, in the order of the records. None where one of them does not read.
pub fn report_of(
    mut report: Value,
    records: impl IntoIterator<Item = Option<Value>>,
) -> Option<Value> {
    let mut lists = [const { Vec::new() }; LISTS.len()];
    for (list, name) in lists.iter_mut().zip(LISTS) {
        list.append(report.get_mut(name)?.as_array_mut()?);
    }
    let undo = report.get_mut("undo")?.as_object_mut()?;
    for record in records {
        let Value::Object(entries) = record? else {
            return None;
        };
        for (name, entries) in entries {
            let Value::Array(entries) = entries else {
                return None;
            };
            match LISTS.iter().position(|list| *list == name) {
                Some(at) => {
                    let room = LISTED.saturating_sub(lists[at].len());
                    lists[at].extend(entries.into_iter().take(room));
                }
                None => undo.get_mut(&name)?.as_array_mut()?.extend(entries),
            }
        }
    }
    let mut room = Room(LISTED_BYTES);
    for (list, name) in lists.into_iter().zip(LISTS) {
        report[name] = room.list(list.into_iter()).into();
    }
    Some(report)
}

pub fn preview_json(preview: &Preview, plan: &Plan) -> Value {
    let records = Room(LISTED_BYTES).list(preview.records.iter().map(|record| {
        let mut entry = json!({
            "position": record.position.to_string(),
            "key": record.key,
        });
        if !plan.links.is_empty() {
            entry["links"] = record
                .links
                .iter()
                .map(|change| link_json(change, &plan.links))
                .collect();
        }
        match &record.outcome {
            Outcome::New => entry["outcome"] = json!("new"),
            Outcome::Unchanged => entry["outcome"] = json!("unchanged"),
            Outcome::Changed(changes) => {
                entry["outcome"] = json!("changed");
                entry["changes"] = changes_json(changes);
            }
            Outcome::Refused(reasons) => {
                entry["outcome"] = json!("refused");
                entry["reasons"] = reasons.iter().map(|reason| reason.to_string()).collect();
            }
        }
        entry
    }));
    let total = preview.counts.all();
    let listed = records.len() == total;
    let samples = Room(LISTED_BYTES).list(preview.samples.iter().map(sample_json));
    let mut document = json!({
        "counts": counts_json(preview.counts),
        "columns": plan.routing.iter().map(|(header, to)| json!({ "header": header, "to": to })).collect::<Vec<_>>(),
        "new_table": plan.new_table.as_ref().map(|(title, columns)| json!({ "title": title, "columns": columns })),
        "column_hints": hints_json(&plan.hints),
        "samples": samples,
        "records": records,
    });
    document["records_total"] = json!(total);
    document["records_listed"] = json!(listed);
    if !plan.links.is_empty() {
        let counts = preview.link_counts;
        document["link_counts"] = json!({
            "add": counts.added,
            "move": counts.moved,
            "remove": counts.removed,
        });
    }
    document
}

pub fn report_json(report: &Report, saved: bool) -> Value {
    let mut room = Room(LISTED_BYTES);
    let refused = room.list(
        report
            .refused
            .iter()
            .map(|rejected| rejected_json(rejected.position, &rejected.reasons)),
    );
    let undo: Map<String, Value> = undo_json(&report.undo)
        .into_iter()
        .map(|(name, entries)| (name.to_string(), Value::Array(entries)))
        .collect();
    let mut document = json!({
        "saved": saved,
        "complete": report.complete(),
        "created": report.created,
        "updated": report.updated,
        "unchanged": report.unchanged,
        "refused": refused,
        "changed_since_preview": marks_json(&report.changed_since_preview, &mut room),
        "failed": marks_json(&report.failed, &mut room),
        "unsettled": marks_json(&report.unsettled, &mut room),
        "links_not_written": marks_json(&report.links_not_written, &mut room),
        "not_attempted": report.not_attempted,
        "stopped": report.stopped,
        "table": report.table,
        "table_maybe": report.table_maybe,
        "undo": undo,
    });
    document["totals"] = json!({
        "refused": report.refused.len(),
        "changed_since_preview": report.changed_since_preview.len(),
        "failed": report.failed.len(),
        "unsettled": report.unsettled.len(),
        "links_not_written": report.links_not_written.len(),
    });
    document
}
