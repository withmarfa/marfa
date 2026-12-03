//! `rows export` and `items export`: one table's rows or one type's items,
//! written to a file only once every record has been read.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use marfa_transfer::read::Format;
use marfa_transfer::{Exporter, Written};
use serde_json::{Map, Value, json};

use super::args::{
    ExportOptions, ItemsExportArgs, RowsExportArgs, export_format, path_piece, refused,
};
use super::show::counted;
use super::target;
use crate::commands::owner_file::Partial;
use crate::error::CliError;
use crate::output::{Printer, printable};
use crate::remote::Remote;
use crate::remote::request::Request;

/// Rows a page asks for; the server's most.
const ROW_PAGE: &str = "1000";
/// Items a page asks for; the server's most.
const ITEM_PAGE: &str = "500";
/// Items a view page holds, which is also what one `bulk-get` takes.
const VIEW_PAGE: &str = "100";

/// Where the file is written while records are still being read.
enum Sink {
    Beside(Partial),
    /// A file no one else can open, copied to standard output at the end.
    Anonymous(File),
}

impl Sink {
    fn open(output: Option<&Path>) -> Result<Sink, CliError> {
        if let Some(path) = output {
            return Ok(Sink::Beside(Partial::beside(path)?));
        }
        let cannot = |error: std::io::Error| {
            CliError::Invalid(format!("cannot make a file to hold the export: {error}"))
        };
        let mut attempt = 0u32;
        loop {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |since| since.subsec_nanos());
            let path = std::env::temp_dir().join(format!(
                "marfa-export-{}-{nanos}-{attempt}",
                std::process::id()
            ));
            match OpenOptions::new()
                .read(true)
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
            {
                Ok(file) => {
                    std::fs::remove_file(&path).map_err(cannot)?;
                    return Ok(Sink::Anonymous(file));
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && attempt < 8 => {
                    attempt += 1;
                }
                Err(error) => return Err(cannot(error)),
            }
        }
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), CliError> {
        let file = match self {
            Sink::Beside(partial) => partial.writer(),
            Sink::Anonymous(file) => file,
        };
        file.write_all(bytes)
            .map_err(|error| CliError::Invalid(format!("cannot write the export: {error}")))
    }

    /// Puts the file where it was asked for. Nothing is there before this.
    fn publish(self) -> Result<(), CliError> {
        match self {
            Sink::Beside(mut partial) => {
                partial.writer().sync_all()?;
                partial.publish()
            }
            Sink::Anonymous(mut file) => {
                file.seek(SeekFrom::Start(0))?;
                let mut out = crate::output::stdout_bytes();
                std::io::copy(&mut file, &mut out)?;
                out.flush()?;
                Ok(())
            }
        }
    }
}

/// Reads every page of a listing, handing each page's entries on.
fn walk(
    remote: &Remote,
    first: &Request,
    mut each: impl FnMut(&[Value]) -> Result<(), CliError>,
) -> Result<(), CliError> {
    let mut cursor: Option<String> = None;
    let mut seen: Vec<String> = Vec::new();
    loop {
        let request = match &cursor {
            Some(cursor) => first.clone().query("cursor", cursor.clone()),
            None => first.clone(),
        };
        let page = remote.json(&request)?;
        let data = page.get("data").and_then(Value::as_array).ok_or_else(|| {
            CliError::Invalid(format!(
                "{} did not answer a page of data, so the export stopped and wrote nothing",
                request.path()
            ))
        })?;
        each(data)?;
        match page.get("next_cursor").and_then(Value::as_str) {
            None => return Ok(()),
            Some(next) => {
                if seen.iter().any(|held| held == next) {
                    return Err(CliError::Invalid(
                        "the server named a cursor it had named before, so the export stopped and wrote nothing rather than go round again".into(),
                    ));
                }
                seen.push(next.to_string());
                cursor = Some(next.to_string());
            }
        }
    }
}

fn exporter_for(
    format: Format,
    members: &Map<String, Value>,
    items: bool,
    guard: bool,
) -> Result<Exporter, CliError> {
    let exporter = if items {
        Exporter::items(format, members)
    } else {
        Exporter::rows(format, members)
    }
    .map_err(refused)?;
    if guard {
        exporter.with_formula_guard().map_err(refused)
    } else {
        Ok(exporter)
    }
}

/// What an export says when it is done, for a person and as JSON.
struct Summary {
    /// What was written, in the plural: `rows` or `items`.
    noun: &'static str,
    /// Where they come from, such as `of type note`.
    from: String,
    format: Format,
    output: Option<PathBuf>,
    written: Written,
    guard: bool,
    notes: Vec<String>,
    extra: Value,
}

impl Summary {
    fn lines(&self) -> Vec<String> {
        let to = match &self.output {
            Some(path) => printable(&path.display().to_string()),
            None => "standard output".to_string(),
        };
        let mut lines = vec![format!(
            "Exported {} {} to {to} as {}.",
            counted(self.written.records as usize, self.noun),
            self.from,
            self.format.name()
        )];
        let cells = self.written.formula_cells;
        if self.guard && self.written.guarded > 0 {
            lines.push(format!(
                "{} that a spreadsheet would read as formulas {} an apostrophe before {}, so an import of this file keeps the apostrophe and does not read {} back unchanged.",
                counted(self.written.guarded as usize, "text cells"),
                if self.written.guarded == 1 { "has" } else { "have" },
                if self.written.guarded == 1 { "it" } else { "them" },
                if self.written.guarded == 1 { "it" } else { "them" },
            ));
        } else if cells > 0 {
            let advice = if matches!(self.format, Format::Csv | Format::Tsv) {
                if cells == 1 {
                    "--guard-formulas puts an apostrophe before it."
                } else {
                    "--guard-formulas puts an apostrophe before them."
                }
            } else {
                "JSON is written as it is."
            };
            lines.push(format!(
                "{} {} with =, +, -, @, a tab or a carriage return, which a spreadsheet may run as a formula when it opens the file. {advice}",
                counted(cells as usize, "text cells"),
                if cells == 1 { "starts" } else { "start" }
            ));
        }
        lines.extend(self.notes.iter().cloned());
        lines
    }

    fn json(&self) -> Value {
        let mut value = json!({
            "records": self.written.records,
            "format": self.format.name(),
            "output": self.output.as_ref().map(|path| path.display().to_string()),
            "formula_cells": self.written.formula_cells,
            "guarded_cells": self.written.guarded,
        });
        if let (Some(into), Some(extra)) = (value.as_object_mut(), self.extra.as_object()) {
            into.extend(extra.clone());
        }
        value
    }

    /// With `--output`, the report is the command's output; without it the
    /// file is, and the report goes to standard error.
    fn say(&self, out: &Printer) -> Result<(), CliError> {
        match (&self.output, out.json) {
            (Some(_), true) => out.value(&self.json()),
            (Some(_), false) => {
                for line in self.lines() {
                    out.line(&line)?;
                }
                Ok(())
            }
            (None, true) => {
                writeln!(
                    crate::output::stderr_json(),
                    "{}",
                    serde_json::to_string_pretty(&self.json())?
                )?;
                Ok(())
            }
            (None, false) => {
                for line in self.lines() {
                    crate::errln!("{line}");
                }
                Ok(())
            }
        }
    }
}

fn names(held: &BTreeSet<String>) -> String {
    let all: Vec<String> = held.iter().map(|name| printable(name)).collect();
    all.join(", ")
}

pub fn rows_export(args: RowsExportArgs, remote: &Remote, out: &Printer) -> Result<(), CliError> {
    path_piece(&args.item, "the item id")?;
    path_piece(&args.table, "the table name")?;
    let ExportOptions {
        format,
        output,
        guard_formulas,
    } = args.options;
    let format = export_format(format, output.as_deref())?;
    let columns = target::table_columns(remote, &args.item, &args.table)?;
    let mut exporter = exporter_for(format, &columns, false, guard_formulas)?;
    let mut sink = Sink::open(output.as_deref())?;
    sink.write(&exporter.start().map_err(refused)?)?;

    let mut withheld = 0usize;
    let mut undeclared_rows = 0usize;
    let mut undeclared: BTreeSet<String> = BTreeSet::new();
    let first = Request::get(&["items", &args.item, "tables", &args.table, "rows"])
        .query("limit", ROW_PAGE);
    walk(remote, &first, |rows| {
        for row in rows {
            let id = row.get("id").and_then(Value::as_str).ok_or_else(|| {
                CliError::Invalid(
                    "a row came with no id, so the export stopped and wrote nothing".into(),
                )
            })?;
            let empty = Map::new();
            let values = row
                .get("values")
                .and_then(Value::as_object)
                .unwrap_or(&empty);
            if row
                .get("withheld")
                .and_then(Value::as_array)
                .is_some_and(|held| !held.is_empty())
            {
                withheld += 1;
            }
            let stray: Vec<&String> = values
                .keys()
                .filter(|name| !columns.contains_key(*name))
                .collect();
            if !stray.is_empty() {
                undeclared_rows += 1;
                undeclared.extend(stray.into_iter().cloned());
            }
            sink.write(&exporter.row(id, values).map_err(refused)?)?;
        }
        Ok(())
    })?;
    sink.write(&exporter.finish())?;
    sink.publish()?;

    let mut notes = Vec::new();
    if withheld > 0 {
        notes.push(format!(
            "{} {} an item this credential cannot read in an item column, so {} empty.",
            counted(withheld, "rows"),
            if withheld == 1 { "names" } else { "name" },
            if withheld == 1 {
                "that cell is"
            } else {
                "those cells are"
            },
        ));
    }
    if undeclared_rows > 0 {
        notes.push(format!(
            "{} {} values for columns the table does not declare ({}); {} not in the file.",
            counted(undeclared_rows, "rows"),
            if undeclared_rows == 1 {
                "holds"
            } else {
                "hold"
            },
            names(&undeclared),
            if undeclared_rows == 1 {
                "it is"
            } else {
                "they are"
            }
        ));
    }
    Summary {
        noun: "rows",
        from: format!("of the table \"{}\"", printable(&args.table)),
        format,
        output,
        written: exporter.written(),
        guard: guard_formulas,
        notes,
        extra: json!({
            "rows_with_withheld_columns": withheld,
            "rows_with_undeclared_columns": undeclared_rows,
            "undeclared_columns": undeclared,
        }),
    }
    .say(out)
}

/// What an item export holds while it reads.
struct Items {
    format: Format,
    guard: bool,
    chosen: Option<String>,
    fields: Map<String, Value>,
    exporter: Option<Exporter>,
    sink: Sink,
    type_id: Option<String>,
    left_out: BTreeMap<String, usize>,
    undeclared_items: usize,
    undeclared: BTreeSet<String>,
}

impl Items {
    fn take(&mut self, remote: &Remote, entry: &Value, tags: Vec<String>) -> Result<(), CliError> {
        let item = entry.get("item").unwrap_or(entry);
        let id = item.get("id").and_then(Value::as_str).ok_or_else(|| {
            CliError::Invalid(
                "an item came with no id, so the export stopped and wrote nothing".into(),
            )
        })?;
        let occurred_at = item
            .get("occurred_at")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                CliError::Invalid(
                    "an item came with no occurred_at, so the export stopped and wrote nothing"
                        .into(),
                )
            })?;
        let held_type = item.get("type").and_then(Value::as_str).unwrap_or_default();
        let wanted = match &self.chosen {
            Some(chosen) => chosen.clone(),
            None => self
                .type_id
                .clone()
                .unwrap_or_else(|| held_type.to_string()),
        };
        if held_type != wanted && self.chosen.is_some() {
            *self.left_out.entry(held_type.to_string()).or_default() += 1;
            return Ok(());
        }
        if self.exporter.is_none() {
            self.fields = target::type_fields(remote, &wanted)?;
            let mut exporter = exporter_for(self.format, &self.fields, true, self.guard)?;
            self.sink.write(&exporter.start().map_err(refused)?)?;
            self.exporter = Some(exporter);
            self.type_id = Some(wanted.clone());
        }
        if held_type != wanted {
            *self.left_out.entry(held_type.to_string()).or_default() += 1;
            return Ok(());
        }
        let empty = Map::new();
        let properties = item
            .get("properties")
            .and_then(Value::as_object)
            .unwrap_or(&empty);
        let stray: Vec<&String> = properties
            .keys()
            .filter(|name| !self.fields.contains_key(*name))
            .collect();
        if !stray.is_empty() {
            self.undeclared_items += 1;
            self.undeclared.extend(stray.into_iter().cloned());
        }
        let Some(exporter) = self.exporter.as_mut() else {
            return Ok(());
        };
        let bytes = exporter
            .item(id, properties, &tags, occurred_at)
            .map_err(refused)?;
        self.sink.write(&bytes)
    }
}

fn tags_of(entry: &Value) -> Vec<String> {
    entry
        .get("metadata")
        .or_else(|| entry.get("item").and_then(|item| item.get("metadata")))
        .and_then(|metadata| metadata.get("tags"))
        .and_then(Value::as_array)
        .map(|tags| {
            tags.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

pub fn items_export(args: ItemsExportArgs, remote: &Remote, out: &Printer) -> Result<(), CliError> {
    let ExportOptions {
        format,
        output,
        guard_formulas,
    } = args.options;
    let format = export_format(format, output.as_deref())?;
    let mut run = Items {
        format,
        guard: guard_formulas,
        chosen: args.type_id.clone(),
        fields: Map::new(),
        exporter: None,
        sink: Sink::open(output.as_deref())?,
        type_id: None,
        left_out: BTreeMap::new(),
        undeclared_items: 0,
        undeclared: BTreeSet::new(),
    };
    if let Some(type_id) = &args.type_id {
        run.fields = target::type_fields(remote, type_id)?;
        let mut exporter = exporter_for(format, &run.fields, true, guard_formulas)?;
        run.sink.write(&exporter.start().map_err(refused)?)?;
        run.exporter = Some(exporter);
        run.type_id = Some(type_id.clone());
    }

    match &args.view {
        Some(view) => {
            path_piece(view, "the view id")?;
            let first = Request::get(&["views", view, "items"]).query("limit", VIEW_PAGE);
            walk(remote, &first, |items| {
                let ids: Vec<&str> = items
                    .iter()
                    .filter_map(|item| item.get("id").and_then(Value::as_str))
                    .collect();
                let asked = Request::post(&["items", "bulk-get"])
                    .reading()
                    .json(json!({ "ids": ids, "include": ["metadata"] }));
                let held = remote.json(&asked)?;
                let metadata = held.get("metadata").and_then(Value::as_array);
                for item in items {
                    let tags = metadata
                        .and_then(|all| {
                            all.iter()
                                .find(|entry| entry.get("item_id") == item.get("id"))
                        })
                        .map(tags_of_metadata)
                        .unwrap_or_default();
                    run.take(remote, item, tags)?;
                }
                Ok(())
            })?;
        }
        None => {
            let first = Request::get(&["items"])
                .query_opt("type", args.type_id.as_deref())
                .query_opt("filter", args.filter.as_deref())
                .query("state", "active,archived")
                .query("include", "metadata")
                .query("limit", ITEM_PAGE);
            walk(remote, &first, |entries| {
                for entry in entries {
                    run.take(remote, entry, tags_of(entry))?;
                }
                Ok(())
            })?;
        }
    }

    let narrow = if args.view.is_some() {
        "A view is exported only when its items are all of one type"
    } else {
        "Name the one to export with --type"
    };
    let Some(mut exporter) = run.exporter.take() else {
        return Err(CliError::Invalid(if args.view.is_some() {
            "the view lists no item, so there is no type to take the columns from".into()
        } else {
            "no item matched, so there is no type to take the columns from. Name the type with --type".into()
        }));
    };
    if args.type_id.is_none() && !run.left_out.is_empty() {
        let mut seen = vec![format!(
            "{} ({})",
            run.type_id.clone().unwrap_or_default(),
            exporter.written().records
        )];
        seen.extend(
            run.left_out
                .iter()
                .map(|(name, count)| format!("{name} ({count})")),
        );
        return Err(CliError::Invalid(format!(
            "the items are of more than one type: {}. {narrow}, and nothing was written",
            printable(&seen.join(", "))
        )));
    }
    run.sink.write(&exporter.finish())?;
    run.sink.publish()?;

    let mut notes = Vec::new();
    if !run.left_out.is_empty() {
        let left: Vec<String> = run
            .left_out
            .iter()
            .map(|(name, count)| format!("{} ({count})", printable(name)))
            .collect();
        notes.push(format!(
            "Items of other types were left out: {}.",
            left.join(", ")
        ));
    }
    if run.undeclared_items > 0 {
        notes.push(format!(
            "{} {} properties their type does not declare ({}); {} not in the file.",
            counted(run.undeclared_items, "items"),
            if run.undeclared_items == 1 {
                "holds"
            } else {
                "hold"
            },
            names(&run.undeclared),
            if run.undeclared_items == 1 {
                "it is"
            } else {
                "they are"
            }
        ));
    }
    Summary {
        noun: "items",
        from: format!(
            "of type {}",
            printable(run.type_id.as_deref().unwrap_or_default())
        ),
        format,
        output,
        written: exporter.written(),
        guard: guard_formulas,
        notes,
        extra: json!({
            "type": run.type_id,
            "left_out_by_type": run.left_out,
            "items_with_undeclared_properties": run.undeclared_items,
            "undeclared_properties": run.undeclared,
        }),
    }
    .say(out)
}

fn tags_of_metadata(metadata: &Value) -> Vec<String> {
    metadata
        .get("tags")
        .and_then(Value::as_array)
        .map(|tags| {
            tags.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}
