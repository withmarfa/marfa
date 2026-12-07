//! The runner: reads a transfer's file, previews it and writes it, one transfer at a time.

use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use marfa_transfer::json::{Plan, preview_json, report_json};
use marfa_transfer::read::{self, Format, Limits, ReadOptions};
use marfa_transfer::{
    Answer, Formats, Import, Link, Machine, Method, Options, Request, Step, Target,
};
use serde_json::{Map, Value, json};

use super::store;
use super::{Ask, File, LISTED, Place};
use crate::app::App;
use crate::app::access::{Caller, standing_holder};
use crate::app::blobs::Hash;
use crate::app::faults::{HOLD_TRANSFER_BETWEEN_WRITES, HOLD_TRANSFER_CLAIMED};
use crate::app::refusal::{Code, Result};
use crate::db::Write;

const BUSY_PAUSE: Duration = Duration::from_millis(50);
const RETRY: Duration = Duration::from_millis(250);
const SLICE: Duration = Duration::from_millis(100);
const MOST_RATE_WAITS: u32 = 5;
const LONGEST_RATE_WAIT_SECS: u64 = 60;
const READ_FAILED: &str = "transfer_failed";
const NO_LONGER_AUTHENTICATES: &str = "The credential that started this transfer no longer authenticates, so nothing further was sent.";
const SERVER_STOPPED: &str = "The server stopped while this transfer was running. What was saved before then stands, and the rest was not sent.";
const CANCELED_TEXT: &str =
    "Canceled. What was saved before then stands, and the rest was not sent.";

/// How a transfer ended, as the transfer's `error` and the log say.
struct Failure {
    code: String,
    message: String,
}

impl Failure {
    fn new(code: &str, message: impl Into<String>) -> Failure {
        Failure {
            code: code.into(),
            message: message.into(),
        }
    }

    fn json(&self) -> Value {
        json!({ "code": self.code, "message": self.message })
    }
}

enum Ran {
    Done,
    Stopped,
}

pub fn start(app: &Arc<App>) {
    let app = app.clone();
    app.transfers.running.send_replace(true);
    tokio::spawn(async move {
        run(&app).await;
        app.transfers.running.send_replace(false);
    });
}

async fn run(app: &Arc<App>) {
    loop {
        if app.transfers.stopping() {
            return;
        }
        let woken = app.transfers.wake.notified();
        tokio::pin!(woken);
        woken.as_mut().enable();
        let next = if app.transfers.door().is_some() {
            app.db.read(store::next_queued).await
        } else {
            Ok(None)
        };
        let id = match next {
            Ok(Some(id)) => id,
            Ok(None) => {
                woken.await;
                continue;
            }
            Err(_) if app.transfers.stopping() => return,
            Err(refusal) => {
                tracing::error!(code = refusal.code.wire(), "Transfers could not be read");
                tokio::time::sleep(RETRY).await;
                continue;
            }
        };
        if let Ran::Stopped = run_one(app, &id).await {
            return;
        }
    }
}

/// A write the writer could not take in time is tried again.
async fn patiently<T, F, W>(app: &App, mut attempt: F) -> Result<T>
where
    F: FnMut() -> W,
    W: std::future::Future<Output = Result<T>>,
{
    loop {
        match attempt().await {
            Err(refusal) if refusal.code == Code::WriteContention && !app.transfers.stopping() => {
                tokio::time::sleep(BUSY_PAUSE).await;
            }
            answered => return answered,
        }
    }
}

async fn run_one(app: &Arc<App>, id: &str) -> Ran {
    let held = match app
        .db
        .read({
            let id = id.to_string();
            move |tx| store::by_id(tx, &id)
        })
        .await
    {
        Ok(Some(held)) => held,
        Ok(None) => return Ran::Done,
        Err(_) => {
            tokio::time::sleep(RETRY).await;
            return Ran::Done;
        }
    };
    let phase = if held.confirmed {
        store::WRITING
    } else {
        store::READING
    };
    let taken = patiently(app, || {
        let (id, at) = (id.to_string(), app.clock.stamp());
        app.db
            .write(Write::own(), move |tx| store::take(tx, &id, phase, &at))
    })
    .await;
    match taken {
        Ok(true) => {}
        Ok(false) => return Ran::Done,
        Err(_) => {
            tokio::time::sleep(RETRY).await;
            return Ran::Done;
        }
    }
    app.faults.hold(HOLD_TRANSFER_CLAIMED, None).await;
    let machine = if held.confirmed {
        match app.transfers.take_held(id) {
            Some(machine) => Some(machine),
            None => {
                let failure = Failure::new(
                    READ_FAILED,
                    "The preview this transfer was to write is no longer held, so nothing was saved. Start the import again.",
                );
                finish_failed(app, id, &failure, None).await;
                return Ran::Done;
            }
        }
    } else {
        None
    };
    let outcome = transfer(app, &held, machine).await;
    app.transfers.settle_cancel(id);
    outcome
}

async fn caller_of(app: &App, held: &store::Transfer) -> Option<Caller> {
    let holder = held.holder.clone();
    let at = app.clock.stamp();
    app.db
        .read(move |tx| standing_holder(tx, &holder, &at))
        .await
        .ok()
        .flatten()
}

async fn transfer(app: &Arc<App>, held: &store::Transfer, machine: Option<Machine>) -> Ran {
    let id = held.id.as_str();
    let Some(door) = app.transfers.door() else {
        return Ran::Stopped;
    };
    let Some(caller) = caller_of(app, held).await else {
        let failure = Failure::new("credential_revoked", NO_LONGER_AUTHENTICATES);
        finish_failed(app, id, &failure, machine).await;
        return Ran::Done;
    };
    let mut machine = match machine {
        Some(machine) => machine,
        None => match read_and_preview(app, &*door, &caller, held).await {
            Ok(Some(machine)) => machine,
            Ok(None) => return Ran::Done,
            Err(failure) => {
                finish_failed(app, id, &failure, None).await;
                return Ran::Done;
            }
        },
    };
    if !held.confirmed {
        if !held.ask.confirm {
            return Ran::Done;
        }
        let at = app.clock.stamp();
        let asked = id.to_string();
        let _ = patiently(app, || {
            let (asked, at) = (asked.clone(), at.clone());
            app.db.write(Write::own(), move |tx| {
                store::phase(tx, &asked, store::WRITING, &at)
            })
        })
        .await;
    }
    let step = machine.confirm();
    write(app, &*door, held, machine, step).await
}

/// Reads the file with the caller's access, builds the import and previews it. Holds the machine for the confirm,
/// or hands it back when the transfer was started confirmed.
async fn read_and_preview(
    app: &Arc<App>,
    door: &dyn super::Door,
    caller: &Caller,
    held: &store::Transfer,
) -> std::result::Result<Option<Machine>, Failure> {
    let id = held.id.as_str();
    let ask = &held.ask;
    let bytes = file_bytes(app, caller, ask).await?;
    let format = Format::from_name(&ask.format).ok_or_else(|| {
        Failure::new(
            "unknown_format",
            format!(
                "The format \"{}\" is not one Marfa reads. Name csv, tsv, json, jsonl or xlsx.",
                ask.format
            ),
        )
    })?;
    let (target, options, links) = resolve(door, caller, ask).await?;
    let options = Options { links, ..options };
    let sheet_options = ReadOptions {
        encoding: ask.encoding.clone(),
        sheet: ask.sheet.clone(),
        limits: Limits::default(),
    };
    let place = ask.target.clone();
    let title = match &place {
        Place::NewTable { title } => Some(title.clone()),
        _ => None,
    };
    let built = tokio::task::spawn_blocking(move || {
        let sheet = read::read(&bytes, format, &sheet_options)?;
        let import = Import::new(sheet, target, options)?;
        let plan = plan_of(&import, title.as_deref());
        let records = import.len();
        Ok::<_, marfa_transfer::Refusal>((Machine::new(import, false), plan, records))
    })
    .await
    .map_err(|_| Failure::new(READ_FAILED, "The file could not be read."))?
    .map_err(|refusal| Failure::new(refusal.code(), refusal.to_string()))?;
    let (mut machine, plan, records) = built;
    let mut step = machine.start();
    let report = loop {
        match step {
            Step::Done(report) => break *report,
            Step::Send(request) => {
                if app.transfers.stopping() || app.transfers.cancel_asked(id) {
                    return end_reading(app, id, machine).await;
                }
                if request.delay_secs > 0 && wait_out(app, id, request.delay_secs).await.is_some() {
                    return end_reading(app, id, machine).await;
                }
                let answer = door.send(caller.clone(), &request).await;
                let (next, stepped) = feed(machine, answer).await?;
                machine = next;
                step = stepped;
            }
        }
    };
    if let Some(stopped) = &report.stopped {
        return Err(Failure::new(READ_FAILED, stopped.clone()));
    }
    let preview = report.preview.clone().unwrap_or_default();
    let shown = preview_json(&preview, &plan, Some(LISTED));
    let records = i64::try_from(records).unwrap_or(i64::MAX);
    let phase = if ask.confirm {
        store::WRITING
    } else {
        store::PREVIEWED
    };
    let stored = patiently(app, || {
        let (id, at, shown) = (id.to_string(), app.clock.stamp(), shown.clone());
        app.db.write(Write::own(), move |tx| {
            store::previewed(tx, &id, records, &shown, phase, &at)
        })
    })
    .await;
    if let Err(refusal) = stored {
        return Err(Failure::new(READ_FAILED, refusal.message.to_string()));
    }
    if ask.confirm {
        return Ok(Some(machine));
    }
    app.transfers.hold(id, machine);
    Ok(None)
}

/// A cancel or a stop came while the preview was being read: nothing was saved.
async fn end_reading(
    app: &Arc<App>,
    id: &str,
    mut machine: Machine,
) -> std::result::Result<Option<Machine>, Failure> {
    let canceled = app.transfers.cancel_asked(id);
    let text = if canceled {
        "Canceled before it was confirmed. Nothing was saved."
    } else {
        "The server stopped before this transfer was previewed. Nothing was saved."
    };
    let report = machine.interrupt_unsent(text.into());
    let value = report_json(&report, false, Some(LISTED));
    let phase = if canceled {
        store::CANCELED
    } else {
        store::FAILED
    };
    let error = (!canceled).then(|| Failure::new("server_stopped", text).json());
    end(app, id, phase, Some(value), error).await;
    Ok(None)
}

async fn file_bytes(
    app: &Arc<App>,
    caller: &Caller,
    ask: &Ask,
) -> std::result::Result<Vec<u8>, Failure> {
    match &ask.file {
        File::Content { text } => Ok(text.clone().into_bytes()),
        File::Blob { hash } => {
            let refused = |refusal: crate::app::refusal::Refusal| {
                Failure::new(refusal.code.wire(), refusal.message.to_string())
            };
            caller.require_blob_reach().map_err(refused)?;
            let parsed = Hash::parse(hash).map_err(refused)?;
            let found = app.find_blob(caller, &parsed).await.map_err(refused)?;
            Limits::default()
                .check_size(found.blob.size_bytes)
                .map_err(|refusal| Failure::new(refusal.code(), refusal.to_string()))?;
            let mut stream = app
                .bytes_of(&found, 0, found.blob.size_bytes)
                .await
                .map_err(refused)?;
            let mut bytes = Vec::with_capacity(usize::try_from(found.blob.size_bytes).unwrap_or(0));
            while let Some(chunk) = stream.next().await {
                let chunk = chunk.map_err(|_| {
                    Failure::new(READ_FAILED, "The file's bytes could not be read.")
                })?;
                bytes.extend_from_slice(&chunk);
            }
            Ok(bytes)
        }
    }
}

fn plan_of(import: &Import, title: Option<&str>) -> Plan {
    let links = import
        .linked()
        .into_iter()
        .map(|(header, edge_type)| (header.to_string(), edge_type.to_string()))
        .collect();
    let routing = import
        .routing()
        .into_iter()
        .map(|(header, to)| (header.to_string(), to.map(str::to_string)))
        .collect();
    let new_table = match (title, import.new_columns()) {
        (Some(title), Some(columns)) => Some((
            title.to_string(),
            columns
                .iter()
                .map(|(name, definition)| {
                    let kind = definition
                        .get("type")
                        .and_then(Value::as_str)
                        .unwrap_or("string");
                    format!("{name} ({kind})")
                })
                .collect(),
        )),
        _ => None,
    };
    Plan {
        routing,
        new_table,
        hints: import.column_hints().to_vec(),
        links,
    }
}

async fn feed(machine: Machine, answer: Answer) -> std::result::Result<(Machine, Step), Failure> {
    tokio::task::spawn_blocking(move || {
        let mut machine = machine;
        let step = machine.feed(answer);
        (machine, step)
    })
    .await
    .map_err(|_| Failure::new(READ_FAILED, "The import could not continue."))
}

fn get(path: String, query: Vec<(String, String)>) -> Request {
    Request {
        method: Method::Get,
        path,
        query,
        body: None,
        idempotency_key: None,
        delay_secs: 0,
    }
}

async fn read_json(
    door: &dyn super::Door,
    caller: &Caller,
    request: Request,
) -> std::result::Result<Value, Failure> {
    let mut waited = 0;
    loop {
        let answer = door.send(caller.clone(), &request).await;
        if let Answer::Reply {
            status: 429,
            retry_after: Some(seconds),
            ..
        } = &answer
            && waited < MOST_RATE_WAITS
        {
            waited += 1;
            tokio::time::sleep(Duration::from_secs(
                (*seconds).clamp(1, LONGEST_RATE_WAIT_SECS),
            ))
            .await;
            continue;
        }
        return read_answer(answer);
    }
}

fn read_answer(answer: Answer) -> std::result::Result<Value, Failure> {
    match answer {
        Answer::Reply {
            status: 200, body, ..
        } => Ok(body),
        Answer::Reply { status, body, .. } => {
            let error = body.get("error");
            let text = |name: &str| {
                error
                    .and_then(|error| error.get(name))
                    .and_then(Value::as_str)
            };
            Err(Failure::new(
                text("code").unwrap_or("not_found"),
                text("message").map_or_else(
                    || format!("Marfa answered {status} to a read the import needs."),
                    str::to_string,
                ),
            ))
        }
        Answer::Lost => Err(Failure::new(
            READ_FAILED,
            "Marfa could not be reached to read what the import needs.",
        )),
    }
}

async fn pages(
    door: &dyn super::Door,
    caller: &Caller,
    path: &str,
) -> std::result::Result<Vec<Value>, Failure> {
    let page = read_json(door, caller, get(path.to_string(), Vec::new())).await?;
    Ok(match page.get("data") {
        Some(Value::Array(data)) => data.clone(),
        _ => Vec::new(),
    })
}

async fn definition(
    door: &dyn super::Door,
    caller: &Caller,
    type_id: &str,
) -> std::result::Result<Value, Failure> {
    read_json(door, caller, get(format!("/types/{type_id}"), Vec::new())).await
}

/// The target, the options and the resolved links, read through the server's own API as the caller.
async fn resolve(
    door: &dyn super::Door,
    caller: &Caller,
    ask: &Ask,
) -> std::result::Result<(Target, Options, Vec<Link>), Failure> {
    let fail = |message: String| Failure::new("invalid_import", message);
    let mut links = Vec::new();
    let target = match &ask.target {
        Place::Items { type_id, .. } => {
            let found = definition(door, caller, type_id).await?;
            let target = Target::Items {
                type_id: type_id.clone(),
                fields: marfa_transfer::type_fields(&found),
            };
            let specs = marfa_transfer::link_specs(&ask.links).map_err(fail)?;
            if !specs.is_empty() {
                let types = pages(door, caller, "/types").await?;
                let edge_types = pages(door, caller, "/edge-types").await?;
                let registry = marfa_transfer::Registry::new(&types, edge_types);
                let mut fields: std::collections::HashMap<String, Map<String, Value>> =
                    std::collections::HashMap::new();
                for row in &types {
                    if let Some(name) = row.get("id").and_then(Value::as_str) {
                        let held = definition(door, caller, name).await?;
                        fields.insert(name.to_string(), marfa_transfer::type_fields(&held));
                    }
                }
                let mut fields_of = |name: &str| {
                    fields
                        .get(name)
                        .cloned()
                        .ok_or_else(|| format!("the type {name} was not read"))
                };
                links = marfa_transfer::resolve_links(&specs, type_id, &registry, &mut fields_of)
                    .map_err(fail)?;
            }
            target
        }
        Place::Rows { item, table } => {
            let detail = read_json(door, caller, get(format!("/items/{item}"), Vec::new())).await?;
            let type_id = marfa_transfer::item_type(&detail).map_err(fail)?;
            let found = definition(door, caller, &type_id).await?;
            let columns = marfa_transfer::table_columns(&detail, &found, table).map_err(fail)?;
            Target::Rows {
                item: item.clone(),
                table: table.clone(),
                columns,
            }
        }
        Place::NewTable { title } => Target::NewTable {
            title: title.clone(),
        },
    };
    let name = match &ask.target {
        Place::Items { name, .. } => name.clone(),
        _ => String::new(),
    };
    let options = Options {
        name,
        map: ask
            .map
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
        skip: ask.skip.clone(),
        key: ask.match_key.clone(),
        match_id: ask.match_id.clone(),
        kinds: ask
            .kinds
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect(),
        clear: ask.clear,
        formats: Formats {
            date_format: None,
            column_date_formats: ask
                .date_formats
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            time_zone: ask.time_zone.clone(),
        },
        links: Vec::new(),
    };
    Ok((target, options, links))
}

async fn save(app: &App, id: &str, sent: i64, report: &Value) {
    let (id, report, at) = (id.to_string(), report.clone(), app.clock.stamp());
    let _ = patiently(app, || {
        let (id, report, at) = (id.clone(), report.clone(), at.clone());
        app.db.write(Write::own(), move |tx| {
            store::progress(tx, &id, sent, &report, &at)
        })
    })
    .await;
}

async fn end(
    app: &App,
    id: &str,
    phase: &'static str,
    report: Option<Value>,
    error: Option<Value>,
) {
    let ended = patiently(app, || {
        let (id, report, error, at) = (
            id.to_string(),
            report.clone(),
            error.clone(),
            app.clock.stamp(),
        );
        app.db.write(Write::own(), move |tx| {
            store::end(tx, &id, phase, &at, report.as_ref(), error.as_ref())
        })
    })
    .await;
    if let Err(refusal) = ended {
        tracing::error!(
            code = refusal.code.wire(),
            "A transfer's end could not be saved"
        );
    }
}

async fn finish_failed(app: &App, id: &str, failure: &Failure, machine: Option<Machine>) {
    let report = machine.map(|mut machine| {
        let report = machine.interrupt_unsent(failure.message.clone());
        report_json(&report, true, Some(LISTED))
    });
    end(app, id, store::FAILED, report, Some(failure.json())).await;
}

fn is_write(request: &Request) -> bool {
    !request.reads()
}

enum Cut {
    Canceled,
    Stopping,
}

async fn wait_out(app: &App, id: &str, seconds: u64) -> Option<Cut> {
    let until = tokio::time::Instant::now() + Duration::from_secs(seconds);
    while tokio::time::Instant::now() < until {
        if let Some(cut) = cut(app, id) {
            return Some(cut);
        }
        tokio::time::sleep(SLICE).await;
    }
    None
}

fn cut(app: &App, id: &str) -> Option<Cut> {
    if app.transfers.cancel_asked(id) {
        Some(Cut::Canceled)
    } else if app.transfers.stopping() {
        Some(Cut::Stopping)
    } else {
        None
    }
}

fn refused_access(answer: &Answer) -> bool {
    matches!(
        answer,
        Answer::Reply {
            status: 401 | 403,
            ..
        }
    )
}

/// Drives the machine's writes to the end, saving what it has done before each write is sent and after it is answered.
async fn write(
    app: &Arc<App>,
    door: &dyn super::Door,
    held: &store::Transfer,
    mut machine: Machine,
    first: Step,
) -> Ran {
    let id = held.id.as_str();
    let mut step = first;
    let mut sent = 0i64;
    loop {
        let request = match step {
            Step::Done(report) => {
                let value = report_json(&report, true, Some(LISTED));
                let (phase, error) = match &report.stopped {
                    Some(stopped) => (
                        store::FAILED,
                        Some(Failure::new("transfer_stopped", stopped.clone()).json()),
                    ),
                    None => (store::COMPLETED, None),
                };
                end(app, id, phase, Some(value), error).await;
                return Ran::Done;
            }
            Step::Send(request) => request,
        };
        if is_write(&request) {
            app.faults.hold(HOLD_TRANSFER_BETWEEN_WRITES, None).await;
        }
        if let Some(cut) = cut(app, id) {
            return stopped_by(app, id, machine, cut).await;
        }
        if request.delay_secs > 0
            && let Some(cut) = wait_out(app, id, request.delay_secs).await
        {
            return stopped_by(app, id, machine, cut).await;
        }
        let caller = match caller_of(app, held).await {
            Some(current) => current,
            None => {
                let report = machine.interrupt_unsent(NO_LONGER_AUTHENTICATES.into());
                let value = report_json(&report, true, Some(LISTED));
                let failure = Failure::new("credential_revoked", NO_LONGER_AUTHENTICATES);
                end(app, id, store::FAILED, Some(value), Some(failure.json())).await;
                return Ran::Done;
            }
        };
        let writing = is_write(&request);
        if writing {
            sent += 1;
            let marked = report_json(&machine.progress(), true, Some(LISTED));
            save(app, id, sent, &marked).await;
        }
        let answer = door.send(caller.clone(), &request).await;
        let refused = refused_access(&answer);
        let (next, stepped) = match feed(machine, answer).await {
            Ok(fed) => fed,
            Err(failure) => {
                finish_failed(app, id, &failure, None).await;
                return Ran::Done;
            }
        };
        machine = next;
        step = stepped;
        if refused && let Step::Send(_) = &step {
            let message = "The credential that started this transfer was refused, so nothing further was sent.";
            let report = machine.interrupt_unsent(message.into());
            let value = report_json(&report, true, Some(LISTED));
            let failure = Failure::new("credential_refused", message);
            end(app, id, store::FAILED, Some(value), Some(failure.json())).await;
            return Ran::Done;
        }
        if writing && let Step::Send(_) = &step {
            let marked = report_json(&machine.progress(), true, Some(LISTED));
            save(app, id, sent, &marked).await;
        }
    }
}

async fn stopped_by(app: &Arc<App>, id: &str, mut machine: Machine, cut: Cut) -> Ran {
    match cut {
        Cut::Canceled => {
            let report = machine.interrupt_unsent(CANCELED_TEXT.into());
            let value = report_json(&report, true, Some(LISTED));
            end(app, id, store::CANCELED, Some(value), None).await;
            Ran::Done
        }
        Cut::Stopping => {
            let report = machine.interrupt_unsent(SERVER_STOPPED.into());
            let value = report_json(&report, true, Some(LISTED));
            let failure = Failure::new("server_stopped", SERVER_STOPPED);
            end(app, id, store::FAILED, Some(value), Some(failure.json())).await;
            Ran::Stopped
        }
    }
}

/// A report for a transfer that ends before it sends anything: nothing was attempted, and what was held says why.
pub(super) fn unsent_report(machine: Option<Machine>, message: &str) -> Value {
    let report = match machine {
        Some(mut machine) => machine.interrupt_unsent(message.into()),
        None => marfa_transfer::Report {
            stopped: Some(message.into()),
            ..marfa_transfer::Report::default()
        },
    };
    report_json(&report, false, Some(LISTED))
}
