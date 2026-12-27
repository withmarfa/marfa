use std::sync::Arc;

use marfa_rules::number;
use serde_json::{Value, json};

use crate::import::{Change, Counts, LISTED_BYTES, Outcome, Preview, Sample};
use crate::link::{LinkAction, LinkChange};
use crate::run::{Mark, Report};
use crate::sheet::shown;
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

fn marks_json(marks: &[Mark], room: &mut Room) -> Vec<Value> {
    room.list(marks.iter().map(|mark| {
        json!({
            "position": mark.position.to_string(),
            "key": mark.key.as_deref().map(shown),
            "note": *mark.note,
        })
    }))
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
    let refused = room.list(report.refused.iter().map(|rejected| {
        json!({
            "position": rejected.position.to_string(),
            "reasons": rejected.reasons.iter().map(|reason| reason.to_string()).collect::<Vec<_>>(),
        })
    }));
    let texts = |ids: &[Arc<str>]| ids.iter().map(|id| json!(**id)).collect::<Vec<_>>();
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
        "undo": {
            "row_batches": report.undo.row_batches,
            "created_items": texts(&report.undo.created_items),
            "changed_items": report.undo.changed_items.iter().map(|item| json!({
                "id": *item.id,
                "version_before": item.before,
                "version_after": item.after,
            })).collect::<Vec<_>>(),
            "added_links": texts(&report.undo.added_links),
            "moved_links": report.undo.moved_links.iter().map(|link| json!({
                "edge_id": *link.edge,
                "from_to_id": *link.from,
                "to_id": *link.to,
            })).collect::<Vec<_>>(),
            "removed_links": report.undo.removed_links.iter().map(|link| json!({
                "edge_type": link.edge_type,
                "from_id": *link.item,
                "to_id": *link.to,
            })).collect::<Vec<_>>(),
        },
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
