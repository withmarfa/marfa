use marfa_transfer::{
    Change, ColumnHint, Counts, LinkAction, LinkChange, LinkCounts, Outcome, Preview, Report,
    Sample,
};
use serde_json::{Value, json};

use crate::output::printable;

const LISTED: usize = 25;
const LISTED_IDS: usize = 50;
const SAMPLE_VALUES: usize = 4;
const VALUE_WIDTH: usize = 60;

pub fn counted(count: usize, plural: &str) -> String {
    qualified(count, "", plural)
}

pub fn qualified(count: usize, before: &str, plural: &str) -> String {
    let before = if before.is_empty() {
        String::new()
    } else {
        format!("{before} ")
    };
    if count == 1 {
        format!("1 {before}{}", plural.strip_suffix('s').unwrap_or(plural))
    } else {
        format!("{count} {before}{plural}")
    }
}

fn were(count: usize) -> &'static str {
    if count == 1 { "was" } else { "were" }
}

pub struct Finishing {
    pub command: Option<String>,
    pub note: String,
}

pub enum Undoing {
    Rows { item: String, table: String },
    Items { type_id: String, name: String },
}

fn shown(value: &Value) -> String {
    let text = serde_json::to_string(value).unwrap_or_default();
    let mut chars = text.chars();
    let clipped: String = chars.by_ref().take(VALUE_WIDTH).collect();
    let text = if chars.next().is_some() {
        format!("{clipped}...")
    } else {
        clipped
    };
    printable(&text)
}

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

fn link_text(change: &LinkChange) -> String {
    let what = match &change.action {
        LinkAction::Add { to } => format!("add a link to {}", printable(to)),
        LinkAction::Move { from, to, .. } => format!(
            "move the link from {} to {}",
            printable(from),
            printable(to)
        ),
        LinkAction::Remove { from, .. } => format!("remove the link to {}", printable(from)),
    };
    let named = match &change.named {
        Some(named) => format!(", for {}", shown(&Value::String(named.clone()))),
        None => String::new(),
    };
    format!("    {}: {what}{named}", printable(&change.edge_type))
}

fn link_counts_text(counts: LinkCounts) -> String {
    format!(
        "{} to add, {} to move, {} to remove",
        counts.added, counts.moved, counts.removed
    )
}

fn flag_word(word: &str) -> String {
    crate::hint::shell_word(word)
}

fn hint_text(hint: &ColumnHint) -> String {
    let name = printable(&hint.header);
    // An option names the header as it is, which a terminal cannot be shown raw.
    if name != hint.header {
        return format!(
            "{name} looks like dates, but its header holds a control character, so no option can name it: rename the header in the file to make it a date column."
        );
    }
    let header = flag_word(&hint.header);
    match hint.layouts.as_slice() {
        [layout] => format!(
            "{name} looks like dates ({layout}): add --kind {header}=date --date-format {header}={layout} to make it a date column."
        ),
        layouts => format!(
            "{name} looks like dates, but the file does not say whether they are {}: add --kind {header}=date --date-format {header}=LAYOUT with the one that is right to make it a date column.",
            layouts.join(" or ")
        ),
    }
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

fn sample_text(sample: &Sample) -> String {
    let values: Vec<String> = sample
        .values
        .iter()
        .take(SAMPLE_VALUES)
        .map(|(name, value)| format!("{} {}", printable(name), shown(value)))
        .collect();
    let rest = sample.values.len().saturating_sub(SAMPLE_VALUES);
    let tail = if rest > 0 {
        format!(", and {rest} more")
    } else {
        String::new()
    };
    format!(
        "  {}{}: {}{tail}",
        sample.position,
        keyed(&sample.key),
        values.join(", ")
    )
}

fn keyed(key: &Option<String>) -> String {
    match key {
        Some(key) => format!(" (key {})", shown(&Value::String(key.clone()))),
        None => String::new(),
    }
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

pub fn preview_json(preview: &Preview, plan: &Plan) -> Value {
    let records: Vec<Value> = preview
        .records
        .iter()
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

fn more(total: usize, listed: usize, what: &str, lines: &mut Vec<String>) {
    if total > listed {
        lines.push(format!(
            "  and {} more; --json lists every {what}",
            total - listed
        ));
    }
}

pub fn preview_text(preview: &Preview, plan: &Plan, noun: &str) -> Vec<String> {
    let counts = preview.counts();
    let mut lines = vec![format!(
        "{} read: {} new, {} changed, {} already as the file says, {} refused.",
        counted(preview.records.len(), noun),
        counts.new,
        counts.changed,
        counts.unchanged,
        counts.refused
    )];
    if let Some((title, columns)) = &plan.new_table {
        lines.push(format!(
            "A new table titled {} will be made, with the columns {}.",
            shown(&Value::String(title.clone())),
            printable(&columns.join(", "))
        ));
    }
    let routing: Vec<String> = plan
        .routing
        .iter()
        .map(|(header, to)| {
            let linked = plan.links.iter().find(|(linked, _)| linked == header);
            let header = printable(header);
            match (to, linked) {
                (Some(to), None) => format!("{header} to {}", printable(to)),
                (Some(to), Some((_, edge_type))) => format!(
                    "{header} to {} and to links of type {}",
                    printable(to),
                    printable(edge_type)
                ),
                (None, Some((_, edge_type))) => {
                    format!("{header} to links of type {}", printable(edge_type))
                }
                (None, None) => format!("{header} left out"),
            }
        })
        .collect();
    lines.push(format!("The file's columns: {}.", routing.join(", ")));
    lines.extend(plan.hints.iter().map(hint_text));
    if !preview.samples.is_empty() {
        lines.push(if counts.new > preview.samples.len() {
            format!(
                "To be added ({}), the first {} with the values the file gives:",
                counts.new,
                preview.samples.len()
            )
        } else {
            format!(
                "To be added ({}), with the values the file gives:",
                counts.new
            )
        });
        lines.extend(preview.samples.iter().map(sample_text));
        more(counts.new, preview.samples.len(), "record", &mut lines);
    }
    let changed: Vec<_> = preview
        .records
        .iter()
        .filter_map(|record| match &record.outcome {
            Outcome::Changed(changes) if !changes.is_empty() => Some((record, changes)),
            _ => None,
        })
        .collect();
    if !changed.is_empty() {
        lines.push("Changes, with the value Marfa holds and the value in the file:".into());
        for (record, changes) in changed.iter().take(LISTED) {
            lines.push(format!("  {}{}", record.position, keyed(&record.key)));
            for change in changes.iter() {
                lines.push(format!(
                    "    {}: in Marfa {}, from file {}",
                    printable(&change.field),
                    shown(&change.current),
                    shown(&change.file)
                ));
            }
        }
        more(changed.len(), LISTED, "record", &mut lines);
    }
    if !plan.links.is_empty() {
        lines.push(format!(
            "Links: {}.",
            link_counts_text(preview.link_counts())
        ));
        let linked: Vec<_> = preview
            .records
            .iter()
            .filter(|record| !record.links.is_empty())
            .collect();
        for record in linked.iter().take(LISTED) {
            lines.push(format!("  {}{}", record.position, keyed(&record.key)));
            lines.extend(record.links.iter().map(link_text));
        }
        more(linked.len(), LISTED, "record", &mut lines);
    }
    let refused: Vec<_> = preview
        .records
        .iter()
        .filter_map(|record| match &record.outcome {
            Outcome::Refused(reasons) => Some((record, reasons)),
            _ => None,
        })
        .collect();
    if !refused.is_empty() {
        lines.push(format!("Refused, and not saved ({}):", refused.len()));
        for (record, reasons) in refused.iter().take(LISTED) {
            lines.push(format!("  {}{}", record.position, keyed(&record.key)));
            for reason in reasons.iter() {
                lines.push(format!("    {}", printable(&reason.to_string())));
            }
        }
        more(refused.len(), LISTED, "record", &mut lines);
    }
    lines
}

fn marks_json(marks: &[marfa_transfer::Mark]) -> Value {
    marks
        .iter()
        .map(|mark| {
            json!({
                "position": mark.position.to_string(),
                "key": mark.key,
                "note": mark.note,
            })
        })
        .collect()
}

pub fn report_json(report: &Report, saved: bool, finishing: Option<&Finishing>) -> Value {
    json!({
        "finish": finishing.map(|finishing| json!({
            "command": finishing.command,
            "note": finishing.note,
        })),
        "saved": saved,
        "complete": report.complete(),
        "created": report.created,
        "updated": report.updated,
        "unchanged": report.unchanged,
        "refused": report.refused.iter().map(|rejected| json!({
            "position": rejected.position.to_string(),
            "reasons": rejected.reasons.iter().map(|reason| reason.to_string()).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "changed_since_preview": marks_json(&report.changed_since_preview),
        "failed": marks_json(&report.failed),
        "unsettled": marks_json(&report.unsettled),
        "links_not_written": marks_json(&report.links_not_written),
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
    })
}

fn listed_marks(heading: &str, marks: &[marfa_transfer::Mark], lines: &mut Vec<String>) {
    if marks.is_empty() {
        return;
    }
    lines.push(format!("{heading} ({}):", marks.len()));
    for mark in marks.iter().take(LISTED) {
        lines.push(format!(
            "  {}{}: {}",
            mark.position,
            keyed(&mark.key),
            printable(&mark.note)
        ));
    }
    more(marks.len(), LISTED, "record", lines);
}

pub fn report_text(
    report: &Report,
    noun: &str,
    undoing: &Undoing,
    finishing: Option<&Finishing>,
) -> Vec<String> {
    let mut lines = Vec::new();
    if let Some(table) = &report.table {
        lines.push(format!("Made the table {}.", printable(table)));
    }
    lines.push(format!(
        "Saved {} and {}; {} {} already as the file says.",
        qualified(report.created, "new", noun),
        qualified(report.updated, "changed", noun),
        counted(report.unchanged, noun),
        were(report.unchanged),
    ));
    if !report.refused.is_empty() {
        lines.push(format!(
            "Refused, and not saved ({}):",
            report.refused.len()
        ));
        for rejected in report.refused.iter().take(LISTED) {
            let reasons: Vec<String> = rejected
                .reasons
                .iter()
                .map(|reason| printable(&reason.to_string()))
                .collect();
            lines.push(format!("  {}: {}", rejected.position, reasons.join(" ")));
        }
        more(report.refused.len(), LISTED, "record", &mut lines);
    }
    listed_marks(
        "Changed in Marfa after the preview, so left as they are",
        &report.changed_since_preview,
        &mut lines,
    );
    listed_marks("Refused by Marfa when sent", &report.failed, &mut lines);
    listed_marks(
        "Sent with no answer, so they may or may not be saved",
        &report.unsettled,
        &mut lines,
    );
    listed_marks(
        "Saved, with a link that was not written",
        &report.links_not_written,
        &mut lines,
    );
    if report.not_attempted > 0 {
        lines.push(format!(
            "{} {} never sent.",
            counted(report.not_attempted, noun),
            were(report.not_attempted)
        ));
    }
    if let Some(stopped) = &report.stopped {
        lines.push(format!("Stopped: {}", printable(stopped)));
    }
    let undo = &report.undo;
    if !undo.row_batches.is_empty()
        && let Undoing::Rows { item, table } = undoing
    {
        lines.push("To undo what was saved, undo each batch:".into());
        for batch in undo.row_batches.iter().take(LISTED_IDS) {
            lines.push(format!(
                "  marfa rows undo {} {} {}",
                printable(item),
                printable(table),
                printable(batch)
            ));
        }
        more(undo.row_batches.len(), LISTED_IDS, "batch", &mut lines);
    }
    if !undo.created_items.is_empty() {
        lines.push(format!(
            "Items created ({}); marfa items trash moves them to the bin:",
            undo.created_items.len()
        ));
        for id in undo.created_items.iter().take(LISTED_IDS) {
            lines.push(format!("  {}", printable(id)));
        }
        more(undo.created_items.len(), LISTED_IDS, "id", &mut lines);
        if let Undoing::Items { type_id, name } = undoing
            && undo.created_items.len() > LISTED_IDS
        {
            lines.push(format!(
                "  Every item of this import has the source import:{}/{}",
                printable(type_id),
                printable(name)
            ));
        }
    }
    if !undo.changed_items.is_empty() {
        lines.push(format!(
            "Items changed ({}), with the version before and after; marfa items versions ID shows the earlier ones:",
            undo.changed_items.len()
        ));
        for item in undo.changed_items.iter().take(LISTED_IDS) {
            let version = |version: Option<u64>| {
                version.map_or_else(|| "unknown".to_string(), |version| version.to_string())
            };
            lines.push(format!(
                "  {}: version {} to {}",
                printable(&item.id),
                version(item.before),
                version(item.after)
            ));
        }
        more(undo.changed_items.len(), LISTED_IDS, "id", &mut lines);
    }
    if !undo.added_links.is_empty() {
        lines.push(format!(
            "Links added ({}); marfa edges delete ID removes one:",
            undo.added_links.len()
        ));
        for id in undo.added_links.iter().take(LISTED_IDS) {
            lines.push(format!("  {}", printable(id)));
        }
        more(undo.added_links.len(), LISTED_IDS, "id", &mut lines);
    }
    if !undo.moved_links.is_empty() {
        lines.push(format!(
            "Links moved ({}), with the item linked before and now; marfa edges update ID --version N --to-id ITEM moves one back, with the version marfa edges get ID --json prints:",
            undo.moved_links.len()
        ));
        for link in undo.moved_links.iter().take(LISTED_IDS) {
            lines.push(format!(
                "  {}: {} to {}",
                printable(&link.edge),
                printable(&link.from),
                printable(&link.to)
            ));
        }
        more(undo.moved_links.len(), LISTED_IDS, "id", &mut lines);
    }
    if !undo.removed_links.is_empty() {
        lines.push(format!(
            "Links removed ({}), as the item each started from, its type and the item it linked to:",
            undo.removed_links.len()
        ));
        for link in undo.removed_links.iter().take(LISTED_IDS) {
            lines.push(format!(
                "  {} {} {}",
                printable(&link.item),
                printable(&link.edge_type),
                printable(&link.to)
            ));
        }
        more(undo.removed_links.len(), LISTED_IDS, "link", &mut lines);
    }
    if let Some(finishing) = finishing {
        lines.push(finishing.note.clone());
        if let Some(command) = &finishing.command {
            lines.push(format!("  {command}"));
        }
    }
    lines
}
