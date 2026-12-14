//! The preview and the report a transfer's server answers, as a person reads them.

use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::output::printable;

const LISTED: usize = 25;
const LISTED_IDS: usize = 50;
const SAMPLE_VALUES: usize = 4;
const VALUE_WIDTH: usize = 60;

#[derive(Debug, Default, Clone, Copy, Deserialize)]
#[serde(default)]
pub struct Counts {
    pub new: usize,
    pub changed: usize,
    pub unchanged: usize,
    pub refused: usize,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Column {
    pub header: String,
    pub to: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct NewTable {
    pub title: String,
    pub columns: Vec<String>,
}

impl NewTable {
    /// The column names, from entries shown as `name (kind)`.
    pub fn names(&self) -> Vec<&str> {
        self.columns
            .iter()
            .map(|column| {
                column
                    .rsplit_once(" (")
                    .map_or(column.as_str(), |(name, _)| name)
            })
            .collect()
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Hint {
    pub header: String,
    pub date_layouts: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Sample {
    pub position: String,
    pub key: Option<String>,
    pub values: Map<String, Value>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Change {
    pub field: String,
    pub in_marfa: Value,
    pub from_file: Value,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Link {
    pub edge_type: String,
    pub named: Option<String>,
    pub action: String,
    pub to_id: Option<String>,
    pub from_to_id: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Record {
    pub position: String,
    pub key: Option<String>,
    pub outcome: String,
    pub changes: Vec<Change>,
    pub reasons: Vec<String>,
    pub links: Vec<Link>,
}

#[derive(Debug, Default, Clone, Copy, Deserialize)]
#[serde(default)]
pub struct LinkCounts {
    pub add: usize,
    #[serde(rename = "move")]
    pub moved: usize,
    pub remove: usize,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Preview {
    pub counts: Counts,
    pub columns: Vec<Column>,
    pub new_table: Option<NewTable>,
    pub column_hints: Vec<Hint>,
    pub samples: Vec<Sample>,
    pub records: Vec<Record>,
    pub records_total: Option<usize>,
    pub records_listed: Option<bool>,
    pub link_counts: Option<LinkCounts>,
}

impl Preview {
    pub fn total(&self) -> usize {
        self.records_total.unwrap_or(self.records.len())
    }

    fn whole(&self) -> bool {
        self.records_listed.unwrap_or(true)
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Rejected {
    pub position: String,
    pub reasons: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Mark {
    pub position: String,
    pub key: Option<String>,
    pub note: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct ChangedItem {
    pub id: String,
    pub version_before: Option<u64>,
    pub version_after: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct MovedLink {
    pub edge_id: String,
    pub from_to_id: String,
    pub to_id: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct RemovedLink {
    pub edge_type: String,
    pub from_id: String,
    pub to_id: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Undo {
    pub row_batches: Vec<String>,
    pub created_items: Vec<String>,
    pub changed_items: Vec<ChangedItem>,
    pub added_links: Vec<String>,
    pub moved_links: Vec<MovedLink>,
    pub removed_links: Vec<RemovedLink>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Totals {
    pub refused: Option<usize>,
    pub changed_since_preview: Option<usize>,
    pub failed: Option<usize>,
    pub unsettled: Option<usize>,
    pub links_not_written: Option<usize>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Report {
    pub complete: bool,
    // The counts are absent when the server could not read what the write had saved.
    pub created: Option<usize>,
    pub updated: Option<usize>,
    pub unchanged: Option<usize>,
    pub refused: Vec<Rejected>,
    pub changed_since_preview: Vec<Mark>,
    pub failed: Vec<Mark>,
    pub unsettled: Vec<Mark>,
    pub links_not_written: Vec<Mark>,
    pub not_attempted: Option<usize>,
    pub stopped: Option<String>,
    pub table: Option<String>,
    pub table_maybe: Option<String>,
    pub undo: Undo,
    pub totals: Totals,
}

impl Report {
    /// Whether the report accounts for the records. It does not when the server
    /// could not read what the write had saved: the lists below then read as empty
    /// and no count is known.
    pub fn accounted(&self) -> bool {
        self.created.is_some()
    }

    pub fn refused_total(&self) -> usize {
        self.totals.refused.unwrap_or(self.refused.len())
    }

    pub fn failed_total(&self) -> usize {
        self.totals.failed.unwrap_or(self.failed.len())
    }

    pub fn unsettled_total(&self) -> usize {
        self.totals.unsettled.unwrap_or(self.unsettled.len())
    }

    pub fn links_not_written_total(&self) -> usize {
        self.totals
            .links_not_written
            .unwrap_or(self.links_not_written.len())
    }
}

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

fn id_text(id: &Option<String>) -> String {
    printable(id.as_deref().unwrap_or_default())
}

fn link_text(change: &Link) -> String {
    let what = match change.action.as_str() {
        "add" => format!("add a link to {}", id_text(&change.to_id)),
        "move" => format!(
            "move the link from {} to {}",
            id_text(&change.from_to_id),
            id_text(&change.to_id)
        ),
        _ => format!("remove the link to {}", id_text(&change.from_to_id)),
    };
    let named = match &change.named {
        Some(named) => format!(", for {}", shown(&Value::String(named.clone()))),
        None => String::new(),
    };
    format!("    {}: {what}{named}", printable(&change.edge_type))
}

fn hint_text(hint: &Hint) -> String {
    let name = printable(&hint.header);
    // An option names the header as it is, which a terminal cannot be shown raw.
    if name != hint.header {
        return format!(
            "{name} looks like dates, but its header holds a control character, so no option can name it: rename the header in the file to make it a date column."
        );
    }
    let header = crate::hint::shell_word(&hint.header);
    match hint.date_layouts.as_slice() {
        [layout] => format!(
            "{name} looks like dates ({layout}): add --kind {header}=date --date-format {header}={layout} to make it a date column."
        ),
        layouts => format!(
            "{name} looks like dates, but the file does not say whether they are {}: add --kind {header}=date --date-format {header}=LAYOUT with the one that is right to make it a date column.",
            layouts.join(" or ")
        ),
    }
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
        printable(&sample.position),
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

/// `whole` says whether `--json` would list every one; the server lists at most its first records.
fn more(total: usize, listed: usize, whole: bool, lines: &mut Vec<String>) {
    if total > listed {
        let rest = total - listed;
        lines.push(if whole {
            format!("  and {rest} more; --json lists every record")
        } else {
            format!("  and {rest} more; --json lists more of them")
        });
    }
}

fn more_ids(total: usize, listed: usize, what: &str, lines: &mut Vec<String>) {
    if total > listed {
        lines.push(format!(
            "  and {} more; --json lists every {what}",
            total - listed
        ));
    }
}

/// `links` holds each header the import links, with its edge type.
pub fn preview_text(preview: &Preview, links: &[(String, String)], noun: &str) -> Vec<String> {
    let counts = preview.counts;
    let whole = preview.whole();
    let mut lines = vec![format!(
        "{} read: {} new, {} changed, {} already as the file says, {} refused.",
        counted(preview.total(), noun),
        counts.new,
        counts.changed,
        counts.unchanged,
        counts.refused
    )];
    if let Some(table) = &preview.new_table {
        lines.push(format!(
            "A new table titled {} will be made, with the columns {}.",
            shown(&Value::String(table.title.clone())),
            printable(&table.columns.join(", "))
        ));
    }
    let routing: Vec<String> = preview
        .columns
        .iter()
        .map(|column| {
            let linked = links.iter().find(|(header, _)| *header == column.header);
            let header = printable(&column.header);
            match (&column.to, linked) {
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
    lines.extend(preview.column_hints.iter().map(hint_text));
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
        more(counts.new, preview.samples.len(), whole, &mut lines);
    }
    let changed: Vec<&Record> = preview
        .records
        .iter()
        .filter(|record| record.outcome == "changed" && !record.changes.is_empty())
        .collect();
    if !changed.is_empty() {
        lines.push("Changes, with the value Marfa holds and the value in the file:".into());
        for record in changed.iter().take(LISTED) {
            lines.push(format!(
                "  {}{}",
                printable(&record.position),
                keyed(&record.key)
            ));
            for change in &record.changes {
                lines.push(format!(
                    "    {}: in Marfa {}, from file {}",
                    printable(&change.field),
                    shown(&change.in_marfa),
                    shown(&change.from_file)
                ));
            }
        }
        let total = if whole { changed.len() } else { counts.changed };
        more(total, changed.len().min(LISTED), whole, &mut lines);
    }
    if let Some(link_counts) = preview.link_counts {
        lines.push(format!(
            "Links: {} to add, {} to move, {} to remove.",
            link_counts.add, link_counts.moved, link_counts.remove
        ));
        let linked: Vec<&Record> = preview
            .records
            .iter()
            .filter(|record| !record.links.is_empty())
            .collect();
        for record in linked.iter().take(LISTED) {
            lines.push(format!(
                "  {}{}",
                printable(&record.position),
                keyed(&record.key)
            ));
            lines.extend(record.links.iter().map(link_text));
        }
        more(linked.len(), LISTED, whole, &mut lines);
    }
    let refused: Vec<&Record> = preview
        .records
        .iter()
        .filter(|record| record.outcome == "refused")
        .collect();
    if counts.refused > 0 {
        lines.push(format!("Refused, and not saved ({}):", counts.refused));
        for record in refused.iter().take(LISTED) {
            lines.push(format!(
                "  {}{}",
                printable(&record.position),
                keyed(&record.key)
            ));
            for reason in &record.reasons {
                lines.push(format!("    {}", printable(reason)));
            }
        }
        more(counts.refused, refused.len().min(LISTED), whole, &mut lines);
    }
    lines
}

pub fn report_json(report: &Value, finishing: Option<&Finishing>) -> Value {
    let mut document = report.clone();
    if let Some(fields) = document.as_object_mut() {
        fields.insert(
            "finish".into(),
            json!(finishing.map(|finishing| json!({
                "command": finishing.command,
                "note": finishing.note,
            }))),
        );
    }
    document
}

fn listed_marks(heading: &str, marks: &[Mark], total: usize, lines: &mut Vec<String>) {
    if total == 0 {
        return;
    }
    lines.push(format!("{heading} ({total}):"));
    for mark in marks.iter().take(LISTED) {
        lines.push(format!(
            "  {}{}: {}",
            printable(&mark.position),
            keyed(&mark.key),
            printable(&mark.note)
        ));
    }
    more(total, marks.len().min(LISTED), marks.len() == total, lines);
}

pub fn report_text(
    report: &Report,
    noun: &str,
    undoing: &Undoing,
    finishing: Option<&Finishing>,
) -> Vec<String> {
    let mut lines = Vec::new();
    if !report.accounted() {
        if let Some(stopped) = &report.stopped {
            lines.push(format!("Stopped: {}", printable(stopped)));
        }
        if let Some(finishing) = finishing {
            lines.push(finishing.note.clone());
        }
        return lines;
    }
    let (created, updated, unchanged) = (
        report.created.unwrap_or_default(),
        report.updated.unwrap_or_default(),
        report.unchanged.unwrap_or_default(),
    );
    if let Some(table) = &report.table {
        lines.push(format!("Made the table {}.", printable(table)));
    }
    lines.push(format!(
        "Saved {} and {}; {} {} already as the file says.",
        qualified(created, "new", noun),
        qualified(updated, "changed", noun),
        counted(unchanged, noun),
        were(unchanged),
    ));
    let refused_total = report.refused_total();
    if refused_total > 0 {
        lines.push(format!("Refused, and not saved ({refused_total}):"));
        for rejected in report.refused.iter().take(LISTED) {
            let reasons: Vec<String> = rejected
                .reasons
                .iter()
                .map(|reason| printable(reason))
                .collect();
            lines.push(format!(
                "  {}: {}",
                printable(&rejected.position),
                reasons.join(" ")
            ));
        }
        more(
            refused_total,
            report.refused.len().min(LISTED),
            report.refused.len() == refused_total,
            &mut lines,
        );
    }
    listed_marks(
        "Changed in Marfa after the preview, so left as they are",
        &report.changed_since_preview,
        report
            .totals
            .changed_since_preview
            .unwrap_or(report.changed_since_preview.len()),
        &mut lines,
    );
    listed_marks(
        "Refused by Marfa when sent",
        &report.failed,
        report.failed_total(),
        &mut lines,
    );
    listed_marks(
        "Sent with no answer, so they may or may not be saved",
        &report.unsettled,
        report.unsettled_total(),
        &mut lines,
    );
    listed_marks(
        "Saved, with a link that was not written",
        &report.links_not_written,
        report.links_not_written_total(),
        &mut lines,
    );
    let not_attempted = report.not_attempted.unwrap_or_default();
    if not_attempted > 0 {
        lines.push(format!(
            "{} {} never sent.",
            counted(not_attempted, noun),
            were(not_attempted)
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
        more_ids(undo.row_batches.len(), LISTED_IDS, "batch", &mut lines);
    }
    if !undo.created_items.is_empty() {
        lines.push(format!(
            "Items created ({}); marfa items trash moves them to the bin:",
            undo.created_items.len()
        ));
        for id in undo.created_items.iter().take(LISTED_IDS) {
            lines.push(format!("  {}", printable(id)));
        }
        more_ids(undo.created_items.len(), LISTED_IDS, "id", &mut lines);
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
                version(item.version_before),
                version(item.version_after)
            ));
        }
        more_ids(undo.changed_items.len(), LISTED_IDS, "id", &mut lines);
    }
    if !undo.added_links.is_empty() {
        lines.push(format!(
            "Links added ({}); marfa edges delete ID removes one:",
            undo.added_links.len()
        ));
        for id in undo.added_links.iter().take(LISTED_IDS) {
            lines.push(format!("  {}", printable(id)));
        }
        more_ids(undo.added_links.len(), LISTED_IDS, "id", &mut lines);
    }
    if !undo.moved_links.is_empty() {
        lines.push(format!(
            "Links moved ({}), with the item linked before and now; marfa edges update ID --version N --to-id ITEM moves one back, with the version marfa edges get ID --json prints:",
            undo.moved_links.len()
        ));
        for link in undo.moved_links.iter().take(LISTED_IDS) {
            lines.push(format!(
                "  {}: {} to {}",
                printable(&link.edge_id),
                printable(&link.from_to_id),
                printable(&link.to_id)
            ));
        }
        more_ids(undo.moved_links.len(), LISTED_IDS, "id", &mut lines);
    }
    if !undo.removed_links.is_empty() {
        lines.push(format!(
            "Links removed ({}), as the item each started from, its type and the item it linked to:",
            undo.removed_links.len()
        ));
        for link in undo.removed_links.iter().take(LISTED_IDS) {
            lines.push(format!(
                "  {} {} {}",
                printable(&link.from_id),
                printable(&link.edge_type),
                printable(&link.to_id)
            ));
        }
        more_ids(undo.removed_links.len(), LISTED_IDS, "link", &mut lines);
    }
    if let Some(finishing) = finishing {
        lines.push(finishing.note.clone());
        if let Some(command) = &finishing.command {
            lines.push(format!("  {command}"));
        }
    }
    lines
}
