//! The JSON a preview and a report are shown as, to a person's terminal and to the server's API.

use serde_json::{Value, json};

use crate::{
    Change, ColumnHint, Counts, LinkAction, LinkChange, Mark, Outcome, Preview, Report, Sample,
};

/// What the file's columns go to, which a preview does not hold itself.
pub struct Plan {
    pub routing: Vec<(String, Option<String>)>,
    pub new_table: Option<(String, Vec<String>)>,
    pub hints: Vec<ColumnHint>,
    pub links: Vec<(String, String)>,
}

fn link_json(change: &LinkChange) -> Value {
    let mut entry = json!({
        "header": change.header,
        "edge_type": change.edge_type,
        "named": change.named,
    });
    match &change.action {
        LinkAction::Add { to } => {
            entry["action"] = json!("add");
            entry["to_id"] = json!(to);
        }
        LinkAction::Move { edge, from, to, .. } => {
            entry["action"] = json!("move");
            entry["edge_id"] = json!(edge);
            entry["from_to_id"] = json!(from);
            entry["to_id"] = json!(to);
        }
        LinkAction::Remove { edge, from, .. } => {
            entry["action"] = json!("remove");
            entry["edge_id"] = json!(edge);
            entry["from_to_id"] = json!(from);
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

pub fn counts_json(counts: Counts) -> Value {
    json!({
        "new": counts.new,
        "changed": counts.changed,
        "unchanged": counts.unchanged,
        "refused": counts.refused,
    })
}

fn marks_json(marks: &[Mark], limit: Option<usize>) -> Value {
    marks
        .iter()
        .take(limit.unwrap_or(usize::MAX))
        .map(|mark| {
            json!({
                "position": mark.position.to_string(),
                "key": mark.key,
                "note": mark.note,
            })
        })
        .collect()
}

/// With a `limit`, `records` lists at most that many, in the file's order, and `records_listed` says whether it lists them all. The counts always cover every record.
pub fn preview_json(preview: &Preview, plan: &Plan, limit: Option<usize>) -> Value {
    let records: Vec<Value> = preview
        .records
        .iter()
        .take(limit.unwrap_or(usize::MAX))
        .map(|record| {
            let mut entry = json!({
                "position": record.position.to_string(),
                "key": record.key,
            });
            if !plan.links.is_empty() {
                entry["links"] = record.links.iter().map(link_json).collect();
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
        })
        .collect();
    let mut document = json!({
        "counts": counts_json(preview.counts()),
        "columns": plan.routing.iter().map(|(header, to)| json!({ "header": header, "to": to })).collect::<Vec<_>>(),
        "new_table": plan.new_table.as_ref().map(|(title, columns)| json!({ "title": title, "columns": columns })),
        "column_hints": hints_json(&plan.hints),
        "samples": preview.samples.iter().map(sample_json).collect::<Vec<_>>(),
        "records": records,
    });
    if limit.is_some() {
        document["records_total"] = json!(preview.records.len());
        document["records_listed"] = json!(preview.records.len() <= limit.unwrap_or(usize::MAX));
    }
    if !plan.links.is_empty() {
        let counts = preview.link_counts();
        document["link_counts"] = json!({
            "add": counts.added,
            "move": counts.moved,
            "remove": counts.removed,
        });
    }
    document
}

/// With a `limit`, each list of records the import did not write holds at most that many, and `totals` says how many each has. The undo data is always whole.
pub fn report_json(report: &Report, saved: bool, limit: Option<usize>) -> Value {
    let refused: Vec<Value> = report
        .refused
        .iter()
        .take(limit.unwrap_or(usize::MAX))
        .map(|rejected| {
            json!({
                "position": rejected.position.to_string(),
                "reasons": rejected.reasons.iter().map(|reason| reason.to_string()).collect::<Vec<_>>(),
            })
        })
        .collect();
    let mut document = json!({
        "saved": saved,
        "complete": report.complete(),
        "created": report.created,
        "updated": report.updated,
        "unchanged": report.unchanged,
        "refused": refused,
        "changed_since_preview": marks_json(&report.changed_since_preview, limit),
        "failed": marks_json(&report.failed, limit),
        "unsettled": marks_json(&report.unsettled, limit),
        "links_not_written": marks_json(&report.links_not_written, limit),
        "not_attempted": report.not_attempted,
        "stopped": report.stopped,
        "table": report.table,
        "table_maybe": report.table_maybe,
        "undo": {
            "row_batches": report.undo.row_batches,
            "created_items": report.undo.created_items,
            "changed_items": report.undo.changed_items.iter().map(|item| json!({
                "id": item.id,
                "version_before": item.before,
                "version_after": item.after,
            })).collect::<Vec<_>>(),
            "added_links": report.undo.added_links,
            "moved_links": report.undo.moved_links.iter().map(|link| json!({
                "edge_id": link.edge,
                "from_to_id": link.from,
                "to_id": link.to,
            })).collect::<Vec<_>>(),
            "removed_links": report.undo.removed_links.iter().map(|link| json!({
                "edge_type": link.edge_type,
                "from_id": link.item,
                "to_id": link.to,
            })).collect::<Vec<_>>(),
        },
    });
    if limit.is_some() {
        document["totals"] = json!({
            "refused": report.refused.len(),
            "changed_since_preview": report.changed_since_preview.len(),
            "failed": report.failed.len(),
            "unsettled": report.unsettled.len(),
            "links_not_written": report.links_not_written.len(),
        });
    }
    document
}
