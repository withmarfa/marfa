use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use marfa_transfer::read::Format;
use marfa_transfer::{Exporter, Method, Request, Written, item_type, table_columns, type_fields};
use serde_json::{Map, Value, json};

use super::run::{
    Acting, Cut, Failure, Halt, READ_FAILED, Ran, cut, definition, end, get, patiently, read_json,
};
use super::{Pull, Selection, percent_encoded, store};
use crate::app::App;
use crate::app::access::Caller;
use crate::app::blobs::Intake;
use crate::app::faults::HOLD_TRANSFER_BETWEEN_PAGES;
use crate::app::refusal::Refusal;
use crate::db::Write;

const ITEM_PAGE: &str = "500";
const VIEW_PAGE: &str = "100";
const ROW_PAGE: &str = "1000";
const FLUSH_BYTES: usize = 256 * 1024;
const INVALID: &str = "invalid_export";
const NOT_SAVED: &str = "export_not_saved";
pub(super) const CANCELED_TEXT: &str = "Canceled. No file was kept.";
pub(super) const STOPPED_TEXT: &str =
    "The server stopped while this export was reading, so no file was kept.";

pub(super) fn unwritten_report(message: &str) -> Value {
    json!({ "complete": false, "stopped": message, "records": 0, "size_bytes": null })
}

fn mime_of(format: Format) -> Option<&'static str> {
    match format {
        Format::Csv => Some("text/csv; charset=utf-8"),
        Format::Tsv => Some("text/tab-separated-values; charset=utf-8"),
        Format::Json => Some("application/json"),
        Format::JsonLines => Some("application/x-ndjson"),
        _ => None,
    }
}

pub fn mime_for(format: &str) -> Option<&'static str> {
    Format::from_name(format).and_then(mime_of)
}

fn file_name(base: &str, format: Format) -> String {
    let stem: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let stem = stem.trim_matches('.');
    format!(
        "{}.{}",
        if stem.is_empty() { "export" } else { stem },
        format.name()
    )
}

fn invalid(message: impl Into<String>) -> Failure {
    Failure::new(INVALID, message)
}

fn refused(refusal: &marfa_transfer::Refusal) -> Failure {
    Failure::new(refusal.code(), refusal.to_string())
}

fn not_saved(refusal: &Refusal) -> Failure {
    Failure::new(NOT_SAVED, refusal.message.to_string())
}

struct Sink {
    intake: Intake,
    buffer: Vec<u8>,
    total: usize,
}

impl Sink {
    async fn write(&mut self, bytes: Vec<u8>) -> std::result::Result<(), Failure> {
        self.total += bytes.len();
        self.buffer.extend_from_slice(&bytes);
        if self.buffer.len() >= FLUSH_BYTES {
            self.flush().await?;
        }
        Ok(())
    }

    async fn flush(&mut self) -> std::result::Result<(), Failure> {
        if self.buffer.is_empty() {
            return Ok(());
        }
        let piece = std::mem::take(&mut self.buffer);
        self.intake
            .push(piece)
            .await
            .map_err(|refusal| not_saved(&refusal))
    }

    async fn into_intake(mut self) -> std::result::Result<Intake, Failure> {
        match self.flush().await {
            Ok(()) => Ok(self.intake),
            Err(failure) => {
                self.intake.discard().await;
                Err(failure)
            }
        }
    }
}

fn digest(cursor: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    cursor.hash(&mut hasher);
    hasher.finish()
}

struct Pager {
    path: String,
    query: Vec<(String, String)>,
    cursor: Option<String>,
    seen: BTreeSet<u64>,
    done: bool,
    read: i64,
}

impl Pager {
    fn new(path: String, query: Vec<(String, String)>) -> Pager {
        Pager {
            path,
            query,
            cursor: None,
            seen: BTreeSet::new(),
            done: false,
            read: 0,
        }
    }

    async fn next(
        &mut self,
        app: &Arc<App>,
        acting: &Acting<'_>,
    ) -> std::result::Result<Option<Vec<Value>>, Halt> {
        if self.done {
            return Ok(None);
        }
        let id = acting.held.id.as_str();
        app.faults.hold(HOLD_TRANSFER_BETWEEN_PAGES, None).await;
        if let Some(cut) = cut(app, id).await {
            return Err(Halt::Cut(cut));
        }
        let mut query = self.query.clone();
        if let Some(cursor) = &self.cursor {
            query.push(("cursor".into(), cursor.clone()));
        }
        let page = read_json(acting, get(self.path.clone(), query)).await?;
        let data = match page.get("data") {
            Some(Value::Array(data)) => data.clone(),
            _ => {
                return Err(Failure::new(
                    READ_FAILED,
                    format!("{} did not answer a page of data.", self.path),
                )
                .into());
            }
        };
        match page.get("next_cursor").and_then(Value::as_str) {
            None => self.done = true,
            Some(next) => {
                if !self.seen.insert(digest(next)) {
                    return Err(Failure::new(
                        READ_FAILED,
                        "The server named a cursor it had named before, so the export stopped rather than go round again.",
                    )
                    .into());
                }
                self.cursor = Some(next.to_string());
            }
        }
        self.read += i64::try_from(data.len()).unwrap_or(i64::MAX);
        let (at, records) = (app.clock.stamp(), self.read);
        let saved = patiently(app, || {
            let (id, at) = (id.to_string(), at.clone());
            app.db.write(Write::own(), move |tx| {
                store::read_so_far(tx, &id, records, &at)
            })
        })
        .await;
        if let Err(refusal) = saved {
            tracing::warn!(
                code = refusal.code.wire(),
                "An export's progress could not be saved, and the next save carries it"
            );
        }
        Ok(Some(data))
    }
}

struct Summary {
    written: Written,
    base: String,
    type_id: Option<String>,
    left_out: BTreeMap<String, u64>,
    in_bin: u64,
    undeclared_records: u64,
    undeclared: BTreeSet<String>,
    withheld_records: u64,
}

fn exporter_for(
    format: Format,
    members: &Map<String, Value>,
    items: bool,
    guard: bool,
) -> std::result::Result<Exporter, Failure> {
    let exporter = if items {
        Exporter::items(format, members)
    } else {
        Exporter::rows(format, members)
    }
    .map_err(|refusal| refused(&refusal))?;
    if guard {
        exporter
            .with_formula_guard()
            .map_err(|refusal| refused(&refusal))
    } else {
        Ok(exporter)
    }
}

fn tags_in(metadata: Option<&Value>) -> Vec<String> {
    metadata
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

async fn rows(
    app: &Arc<App>,
    acting: &Acting<'_>,
    pull: &Pull,
    format: Format,
    sink: &mut Sink,
    item: &str,
    table: &str,
) -> std::result::Result<Summary, Halt> {
    let detail = read_json(
        acting,
        get(format!("/items/{}", percent_encoded(item)), Vec::new()),
    )
    .await?;
    let type_id = item_type(&detail).map_err(invalid)?;
    let held = definition(acting, &type_id).await?;
    let columns = table_columns(&detail, &held, table).map_err(invalid)?;
    let mut exporter = exporter_for(format, &columns, false, pull.guard_formulas)?;
    sink.write(exporter.start().map_err(|refusal| refused(&refusal))?)
        .await?;
    let mut pager = Pager::new(
        format!(
            "/items/{}/tables/{}/rows",
            percent_encoded(item),
            percent_encoded(table)
        ),
        vec![("limit".into(), ROW_PAGE.into())],
    );
    let (mut withheld, mut undeclared_records) = (0u64, 0u64);
    let mut undeclared = BTreeSet::new();
    while let Some(page) = pager.next(app, acting).await? {
        for row in &page {
            let id = row
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| Failure::new(READ_FAILED, "A row came with no id."))?;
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
                undeclared_records += 1;
                undeclared.extend(stray.into_iter().cloned());
            }
            let bytes = exporter
                .row(id, values)
                .map_err(|refusal| refused(&refusal))?;
            sink.write(bytes).await?;
        }
    }
    sink.write(exporter.finish()).await?;
    Ok(Summary {
        written: exporter.written(),
        base: table.to_string(),
        type_id: None,
        left_out: BTreeMap::new(),
        in_bin: 0,
        undeclared_records,
        undeclared,
        withheld_records: withheld,
    })
}

struct Items<'a, 'b> {
    acting: &'a Acting<'b>,
    format: Format,
    guard: bool,
    chosen: Option<String>,
    fields: Map<String, Value>,
    exporter: Option<Exporter>,
    type_id: Option<String>,
    left_out: BTreeMap<String, u64>,
    undeclared_records: u64,
    undeclared: BTreeSet<String>,
    read: BTreeSet<String>,
    through: BTreeMap<String, String>,
}

impl Items<'_, '_> {
    // Kept before an error or report can name the type, so the transfer is withheld from a holder that may not read it.
    async fn note_read(&mut self, type_id: &str) -> std::result::Result<(), Failure> {
        if type_id.is_empty() || self.read.contains(type_id) {
            return Ok(());
        }
        if !self.through.contains_key(type_id) {
            let caller = self.acting.caller().await?;
            if !caller.may_read_type(type_id) {
                self.through
                    .insert(type_id.to_string(), caller.own_source().to_string());
            }
        }
        self.read.insert(type_id.to_string());
        let (app, id) = (self.acting.app, self.acting.held.id.as_str());
        let types: Vec<String> = self.read.iter().cloned().collect();
        let through = self.through.clone();
        patiently(app, || {
            let (id, types, through) = (id.to_string(), types.clone(), through.clone());
            app.db.write(Write::own(), move |tx| {
                store::note_types_read(tx, &id, &types, &through)
            })
        })
        .await
        .map_err(|refusal| not_saved(&refusal))
    }

    // A type read through one source holds only that source's items, whatever else the caller lists.
    fn outside_source(&self, type_id: &str, item: &Value) -> bool {
        self.through.get(type_id).is_some_and(|source| {
            item.get("source").and_then(Value::as_str) != Some(source.as_str())
        })
    }

    async fn open(&mut self, sink: &mut Sink, type_id: &str) -> std::result::Result<(), Halt> {
        let held = definition(self.acting, type_id).await?;
        self.fields = type_fields(&held);
        let mut exporter = exporter_for(self.format, &self.fields, true, self.guard)?;
        sink.write(exporter.start().map_err(|refusal| refused(&refusal))?)
            .await?;
        self.exporter = Some(exporter);
        self.type_id = Some(type_id.to_string());
        Ok(())
    }

    async fn take(
        &mut self,
        sink: &mut Sink,
        entry: &Value,
        tags: &[String],
    ) -> std::result::Result<(), Halt> {
        let item = entry.get("item").unwrap_or(entry);
        let id = item
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| Failure::new(READ_FAILED, "An item came with no id."))?;
        let occurred_at = item
            .get("occurred_at")
            .and_then(Value::as_str)
            .ok_or_else(|| Failure::new(READ_FAILED, "An item came with no occurred_at."))?;
        let held_type = item.get("type").and_then(Value::as_str).unwrap_or_default();
        self.note_read(held_type).await?;
        if self.outside_source(held_type, item) {
            return Ok(());
        }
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
            self.open(sink, &wanted).await?;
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
            self.undeclared_records += 1;
            self.undeclared.extend(stray.into_iter().cloned());
        }
        let Some(exporter) = self.exporter.as_mut() else {
            return Ok(());
        };
        let bytes = exporter
            .item(id, properties, tags, occurred_at)
            .map_err(|refusal| refused(&refusal))?;
        Ok(sink.write(bytes).await?)
    }
}

async fn items(
    app: &Arc<App>,
    acting: &Acting<'_>,
    pull: &Pull,
    format: Format,
    sink: &mut Sink,
) -> std::result::Result<Summary, Halt> {
    let (view, type_id, filter) = match &pull.selection {
        Selection::Items { type_id, filter } => (None, type_id.clone(), filter.clone()),
        Selection::View { view, type_id } => (Some(view.clone()), type_id.clone(), None),
        Selection::Rows { .. } => return Err(invalid("This selection is not items.").into()),
    };
    if let Some(named) = &type_id
        && named.contains(['*', ','])
    {
        return Err(invalid(format!(
            "An export names one type, and \"{named}\" names more than one."
        ))
        .into());
    }
    let mut run = Items {
        acting,
        format,
        guard: pull.guard_formulas,
        chosen: type_id.clone(),
        fields: Map::new(),
        exporter: None,
        type_id: None,
        left_out: BTreeMap::new(),
        undeclared_records: 0,
        undeclared: BTreeSet::new(),
        read: acting.held.types_read.iter().cloned().collect(),
        through: acting.held.read_through.clone(),
    };
    if let Some(type_id) = &type_id {
        run.open(sink, type_id).await?;
    }
    let time_zone = pull
        .time_zone
        .as_ref()
        .map(|name| ("time_zone".to_string(), name.clone()));
    match &view {
        Some(view) => {
            let mut query = vec![("limit".to_string(), VIEW_PAGE.to_string())];
            query.extend(time_zone);
            let mut pager = Pager::new(format!("/views/{}/items", percent_encoded(view)), query);
            while let Some(page) = pager.next(app, acting).await? {
                let ids: Vec<&str> = page
                    .iter()
                    .filter_map(|item| item.get("id").and_then(Value::as_str))
                    .collect();
                let asked = Request {
                    method: Method::Post,
                    path: "/items/bulk-get".into(),
                    query: Vec::new(),
                    body: Some(json!({ "ids": ids, "include": ["metadata"] })),
                    idempotency_key: None,
                    delay_secs: 0,
                    most_values: None,
                    outline_keeps: None,
                    among: None,
                };
                let held = read_json(acting, asked).await?;
                let metadata = held.get("metadata").and_then(Value::as_array);
                for item in &page {
                    let tags = tags_in(metadata.and_then(|all| {
                        all.iter()
                            .find(|entry| entry.get("item_id") == item.get("id"))
                    }));
                    run.take(sink, item, &tags).await?;
                }
            }
        }
        None => {
            let mut query = Vec::new();
            if let Some(type_id) = &type_id {
                query.push(("type".to_string(), type_id.clone()));
            }
            if let Some(filter) = &filter {
                query.push(("filter".to_string(), filter.clone()));
            }
            query.extend([
                ("state".to_string(), "active,archived".to_string()),
                ("include".to_string(), "metadata".to_string()),
                ("limit".to_string(), ITEM_PAGE.to_string()),
            ]);
            query.extend(time_zone);
            let mut pager = Pager::new("/items".into(), query);
            while let Some(page) = pager.next(app, acting).await? {
                for entry in &page {
                    let tags = tags_in(
                        entry
                            .get("metadata")
                            .or_else(|| entry.get("item").and_then(|item| item.get("metadata"))),
                    );
                    run.take(sink, entry, &tags).await?;
                }
            }
        }
    }
    let Some(mut exporter) = run.exporter.take() else {
        return Err(invalid(if view.is_some() {
            "The view lists no item, so there is no type to take the columns from. Name the type."
        } else {
            "No item matched, so there is no type to take the columns from. Name the type. An export by filter alone leaves out items of an app or system type."
        })
        .into());
    };
    if type_id.is_none() && !run.left_out.is_empty() {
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
        return Err(invalid(format!(
            "The items are of more than one type: {}. Name the one to export, and nothing was written.",
            seen.join(", ")
        ))
        .into());
    }
    sink.write(exporter.finish()).await?;
    let in_bin = if view.is_none() {
        let mut query = vec![
            ("by".to_string(), "state".to_string()),
            ("state".to_string(), "trashed".to_string()),
        ];
        if let Some(type_id) = &run.type_id {
            query.push(("type".into(), type_id.clone()));
            if let Some(source) = run.through.get(type_id) {
                query.push(("source".into(), source.clone()));
            }
        }
        if let Some(filter) = &filter {
            query.push(("filter".into(), filter.clone()));
        }
        read_json(acting, get("/items/stats".into(), query))
            .await?
            .get("trashed")
            .and_then(Value::as_u64)
            .unwrap_or(0)
    } else {
        0
    };
    Ok(Summary {
        written: exporter.written(),
        base: run.type_id.clone().unwrap_or_default(),
        type_id: run.type_id.clone(),
        left_out: run.left_out,
        in_bin,
        undeclared_records: run.undeclared_records,
        undeclared: run.undeclared,
        withheld_records: 0,
    })
}

fn report_of(summary: &Summary, format: Format, size_bytes: u64, name: &str) -> Value {
    json!({
        "complete": true,
        "stopped": null,
        "format": format.name(),
        "records": summary.written.records,
        "size_bytes": size_bytes,
        "file_name": name,
        "type": summary.type_id,
        "left_out": summary.left_out,
        "in_bin": summary.in_bin,
        "formula_cells": summary.written.formula_cells,
        "guarded_cells": summary.written.guarded,
        "undeclared_records": summary.undeclared_records,
        "undeclared_names": summary.undeclared,
        "withheld_records": summary.withheld_records,
    })
}

async fn make(app: &Arc<App>, acting: &Acting<'_>, pull: &Pull) -> std::result::Result<(), Halt> {
    let id = acting.held.id.as_str();
    let format = Format::from_name(&pull.format)
        .filter(|format| *format != Format::Xlsx)
        .ok_or_else(|| {
            Failure::new(
                "unknown_format",
                format!(
                    "The format \"{}\" is not one Marfa writes. Name csv, tsv, json or jsonl.",
                    pull.format
                ),
            )
        })?;
    let mime = mime_of(format).ok_or_else(|| {
        Failure::new(
            "unknown_format",
            format!("Marfa writes no file in the format \"{}\".", pull.format),
        )
    })?;
    let intake = app
        .begin_upload(None, mime.to_string())
        .await
        .map_err(|refusal| not_saved(&refusal))?;
    let mut sink = Sink {
        intake,
        buffer: Vec::new(),
        total: 0,
    };
    let summary = match &pull.selection {
        Selection::Rows { item, table } => {
            rows(app, acting, pull, format, &mut sink, item, table).await
        }
        _ => items(app, acting, pull, format, &mut sink).await,
    };
    let summary = match summary {
        Ok(summary) => summary,
        Err(halt) => {
            sink.intake.discard().await;
            return Err(halt);
        }
    };
    let empty = sink.total == 0;
    let intake = sink.into_intake().await?;
    if let Some(cut) = cut(app, id).await {
        intake.discard().await;
        return Err(Halt::Cut(cut));
    }
    let name = file_name(&summary.base, format);
    let (held, at_id) = (summary, id.to_string());
    if empty {
        intake.discard().await;
        let report = report_of(&held, format, 0, &name);
        let records = i64::try_from(held.written.records).unwrap_or(i64::MAX);
        let at = app.clock.stamp();
        let ended = app
            .db
            .write(Write::own(), move |tx| {
                store::end_export(tx, &at_id, None, records, &report, &at)
            })
            .await
            .map_err(|refusal| not_saved(&refusal))?;
        return if ended {
            Ok(())
        } else {
            Err(Halt::Cut(Cut::Canceled))
        };
    }
    let kept = app
        .keep_upload(
            &Caller::Server,
            "transfers.export",
            intake,
            move |unit, recording| {
                let tx = unit.tx();
                if store::cancel_asked(tx, &at_id)? {
                    return Ok(false);
                }
                let blob = recording.record(tx, None, &unit.at)?;
                let report = report_of(&held, format, blob.size_bytes, &name);
                let records = i64::try_from(held.written.records).unwrap_or(i64::MAX);
                store::end_export(
                    tx,
                    &at_id,
                    Some(blob.hash.as_str()),
                    records,
                    &report,
                    &unit.at,
                )
            },
        )
        .await
        .map_err(|refusal| not_saved(&refusal))?;
    if kept {
        Ok(())
    } else {
        Err(Halt::Cut(Cut::Canceled))
    }
}

pub(super) async fn run(app: &Arc<App>, acting: &Acting<'_>, pull: &Pull) -> Ran {
    let id = acting.held.id.as_str();
    match make(app, acting, pull).await {
        Ok(()) => Ran::Done,
        Err(Halt::Failed(failure)) => {
            let report = unwritten_report(&failure.message);
            end(app, id, store::FAILED, Some(report), Some(failure.json())).await;
            Ran::Done
        }
        Err(Halt::Cut(Cut::Canceled)) => {
            let report = unwritten_report(CANCELED_TEXT);
            end(app, id, store::CANCELED, Some(report), None).await;
            Ran::Done
        }
        Err(Halt::Cut(Cut::Stopping)) => {
            let report = unwritten_report(STOPPED_TEXT);
            let failure = Failure::new("server_stopped", STOPPED_TEXT);
            end(app, id, store::FAILED, Some(report), Some(failure.json())).await;
            Ran::Stopped
        }
    }
}
