use std::pin::{Pin, pin};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use futures_util::StreamExt;
use marfa_transfer::json::{Plan, preview_json, report_json};
use marfa_transfer::read::{self, Format, Limits, ReadOptions};
use marfa_transfer::{
    Answer, Formats, Import, Machine, Method, Options, Progress, Request, Step, Target,
};
use rusqlite::Transaction;
use serde_json::{Map, Value, json};

use super::store;
use super::{Ask, File, IDLE_MINUTES, Job, MINUTE_MS, Place};
use crate::app::App;
use crate::app::access::{Caller, standing_transfer_holder};
use crate::app::blobs::Hash;
use crate::app::clock::Stamp;
use crate::app::faults::{
    FAIL_TRANSFER_END, FAIL_TRANSFER_FEED, FAIL_TRANSFER_PROGRESS, FAIL_TRANSFER_READ_TIME, Faults,
    HOLD_TRANSFER_BETWEEN_WRITES, HOLD_TRANSFER_CLAIMED, HOLD_TRANSFER_PROGRESS, Point,
};
use crate::app::oauth::scope::ScopeSet;
use crate::app::refusal::{Code, Result};
use crate::db::Write;

const BUSY_PAUSE: Duration = Duration::from_millis(50);
const RETRY: Duration = Duration::from_millis(250);
const MOST_RATE_WAITS: u32 = 5;
const READ_MINUTES: u64 = 5;
const LONGEST_MESSAGE: usize = 4000;
const LONGEST_RATE_WAIT_SECS: u64 = 60;
pub(super) const READ_FAILED: &str = "transfer_failed";
const NO_LONGER_AUTHENTICATES: &str = "The credential that started this transfer no longer authenticates, so nothing further was sent.";
const SERVER_STOPPED: &str = "The server stopped while this transfer was running. What was saved before then stands, and the rest was not sent.";
const PROGRESS_NOT_SAVED: &str = "This transfer's progress could not be saved before a write, so that write and the rest were not sent. What was saved before then stands.";
const UNSAVED_RETRY: Duration = Duration::from_secs(30);
pub(super) const CANCELED_TEXT: &str =
    "Canceled. What was saved before then stands, and the rest was not sent.";
pub(super) const CANCELED_UNREAD: &str = "Canceled before it was confirmed. Nothing was saved.";
const WRITE_LOST: &str = "The import could not continue while it was writing, so the records of its last write may or may not be saved.";
pub(super) const STOPPED_UNREAD: &str =
    "The server stopped before this transfer was previewed. Nothing was saved.";
pub(super) const STOPPED_UNWRITTEN: &str =
    "The server stopped before this transfer was written. Nothing was saved.";

// A transfer whose end could not be saved: the runner takes no new work until it is.
pub(super) struct Unsaved {
    id: String,
    phase: &'static str,
    report: Option<Arc<Value>>,
    error: Option<Value>,
    sent: Option<i64>,
}

pub(super) struct Failure {
    pub(super) code: String,
    pub(super) message: String,
}

impl Failure {
    pub(super) fn new(code: &str, message: impl Into<String>) -> Failure {
        let mut message = message.into();
        // A message can quote the file, which holds texts of any length.
        if let Some((end, _)) = message.char_indices().nth(LONGEST_MESSAGE) {
            message.truncate(end);
            message.push('…');
        }
        Failure {
            code: code.into(),
            message,
        }
    }

    pub(super) fn json(&self) -> Value {
        json!({ "code": self.code, "message": self.message })
    }
}

fn revoked() -> Failure {
    Failure::new("credential_revoked", NO_LONGER_AUTHENTICATES)
}

pub(super) enum Halt {
    Failed(Failure),
    Cut(Cut),
}

impl From<Failure> for Halt {
    fn from(failure: Failure) -> Halt {
        Halt::Failed(failure)
    }
}

pub(super) enum Ran {
    Done,
    Stopped,
}

pub fn start(app: &Arc<App>) {
    let app = app.clone();
    app.transfers.running.send_replace(true);
    tokio::spawn({
        let app = app.clone();
        async move { expire_when_due(&app).await }
    });
    tokio::spawn(async move {
        run(&app).await;
        app.transfers.running.send_replace(false);
    });
}

async fn expire_when_due(app: &Arc<App>) {
    let mut moves = app.clock.moves();
    while !app.transfers.stopping() {
        let woken = app.transfers.expiry.notified();
        tokio::pin!(woken);
        woken.as_mut().enable();
        moves.borrow_and_update();
        let left = match app.db.read(store::oldest_preview).await {
            Ok(Some(touched)) => Stamp::parsed(&touched)
                .map(|at| at.ms() + IDLE_MINUTES * MINUTE_MS - app.clock.now_ms()),
            Ok(None) => None,
            Err(_) if app.transfers.stopping() => return,
            Err(refusal) => {
                tracing::error!(code = refusal.code.wire(), "Previews could not be read");
                tokio::time::sleep(RETRY).await;
                continue;
            }
        };
        match left {
            Some(left) if left <= 0 => match super::expire_idle(app).await {
                Ok(freed) if freed > 0 => {}
                // The clock is not judged, so nothing is due until it is: wait for it to move.
                Ok(_) if app.clock.judging().is_none() => {
                    tokio::select! {
                        () = &mut woken => {}
                        _ = moves.changed() => {}
                    }
                }
                // A preview was read again after its time was measured, so measure again.
                Ok(_) => {}
                Err(_) if app.transfers.stopping() => return,
                Err(refusal) => {
                    tracing::error!(code = refusal.code.wire(), "Previews could not be expired");
                    tokio::time::sleep(RETRY).await;
                }
            },
            Some(left) => {
                let wait = Duration::from_millis(u64::try_from(left).unwrap_or(0));
                tokio::select! {
                    () = tokio::time::sleep(wait) => {}
                    () = &mut woken => {}
                    _ = moves.changed() => {}
                }
            }
            None => {
                tokio::select! {
                    () = &mut woken => {}
                    _ = moves.changed() => {}
                }
            }
        }
    }
}

async fn run(app: &Arc<App>) {
    loop {
        if app.transfers.stopping() {
            return;
        }
        let woken = app.transfers.wake.notified();
        tokio::pin!(woken);
        woken.as_mut().enable();
        if app.transfers.has_unsaved() {
            // A transfer's end is not saved: nothing new is taken, and the save is tried again on the next wake.
            tokio::select! {
                () = &mut woken => {}
                () = tokio::time::sleep(UNSAVED_RETRY) => {}
            }
            if let Some(unsaved) = app.transfers.take_unsaved() {
                if save_end(app, &unsaved).await {
                    app.transfers.announce();
                } else {
                    app.transfers.keep_unsaved(unsaved);
                }
            }
            continue;
        }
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
        let ran = run_one(app, &id).await;
        app.transfers.announce();
        if let Ran::Stopped = ran {
            return;
        }
    }
}

pub(super) async fn patiently<T, F, W>(app: &App, mut attempt: F) -> Result<T>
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
        Err(refusal) => {
            fail_unreadable(app, id, &refusal).await;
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
    transfer(app, &held, machine).await
}

async fn fail_unreadable(app: &Arc<App>, id: &str, refusal: &crate::app::refusal::Refusal) {
    let error = Failure::new(
        READ_FAILED,
        "The stored request of this transfer could not be read.",
    )
    .json();
    let ended = app
        .db
        .write(Write::own(), {
            let (id, at) = (id.to_string(), app.clock.stamp());
            move |tx| store::end_unreadable(tx, &id, &at, &error)
        })
        .await;
    if let Ok(true) = ended {
        tracing::error!(
            transfer = id,
            code = refusal.code.wire(),
            "A stored transfer did not read, so it was failed"
        );
    }
}

fn check_failed<E>(_: E) -> Failure {
    Failure::new(
        READ_FAILED,
        "The credential of this transfer could not be checked.",
    )
}

// The holder is read again each time: a confirm or an earlier request may have narrowed it.
fn standing_of(
    tx: &Transaction<'_>,
    id: &str,
    at: &str,
) -> Result<Option<(Caller, Option<ScopeSet>)>> {
    let Some(holder) = store::holder(tx, id)? else {
        return Ok(None);
    };
    Ok(standing_transfer_holder(tx, &holder, at)?.map(|caller| {
        let narrows = caller.narrows_transfer(&holder);
        (caller, narrows)
    }))
}

async fn caller_of(app: &App, id: &str) -> std::result::Result<Option<Caller>, Failure> {
    let (asked, at) = (id.to_string(), app.clock.stamp());
    let found = app
        .db
        .read(move |tx| standing_of(tx, &asked, &at))
        .await
        .map_err(check_failed)?;
    let Some((caller, narrows)) = found else {
        return Ok(None);
    };
    if let Some(scopes) = narrows {
        patiently(app, || {
            let (id, scopes) = (id.to_string(), scopes.clone());
            app.db.write(Write::own(), move |tx| {
                store::narrow_holder(tx, &id, &scopes)
            })
        })
        .await
        .map_err(check_failed)?;
    }
    Ok(Some(caller))
}

// What a transfer sends goes out as the credential that started it, found again for each request.
pub(super) struct Acting<'a> {
    pub(super) app: &'a App,
    pub(super) door: &'a dyn super::Door,
    pub(super) held: &'a store::Transfer,
    pub(super) taken_ms: i64,
}

impl Acting<'_> {
    pub(super) async fn caller(&self) -> std::result::Result<Caller, Failure> {
        caller_of(self.app, &self.held.id)
            .await?
            .ok_or_else(revoked)
    }

    async fn send(&self, request: Request) -> std::result::Result<Answer, Failure> {
        let caller = self.caller().await?;
        Ok(self.door.send(caller, request, self.taken_ms).await)
    }
}

async fn transfer(app: &Arc<App>, held: &store::Transfer, machine: Option<Machine>) -> Ran {
    let id = held.id.as_str();
    let Some(door) = app.transfers.door() else {
        return Ran::Stopped;
    };
    let Some(taken) = Stamp::parsed(&held.created_at) else {
        let failure = Failure::new(
            READ_FAILED,
            "When the transfer was asked for does not read.",
        );
        finish_failed(app, id, &failure, None).await;
        return Ran::Done;
    };
    let acting = Acting {
        app,
        door: &*door,
        held,
        taken_ms: taken.ms(),
    };
    let ask = match &held.job {
        Job::Import(ask) => ask,
        Job::Export(pull) => return super::export::run(app, &acting, pull).await,
    };
    let mut machine = match machine {
        Some(machine) => machine,
        None => match read_and_preview(app, &acting, held, ask).await {
            Ok(Some(machine)) => machine,
            Ok(None) => return Ran::Done,
            Err(failure) => {
                finish_failed(app, id, &failure, None).await;
                return Ran::Done;
            }
        },
    };
    let step = machine.confirm();
    write(app, &acting, machine, step).await
}

async fn read_and_preview(
    app: &Arc<App>,
    acting: &Acting<'_>,
    held: &store::Transfer,
    ask: &Ask,
) -> std::result::Result<Option<Machine>, Failure> {
    let id = held.id.as_str();
    let format = Format::from_name(&ask.format).ok_or_else(|| {
        Failure::new(
            "unknown_format",
            format!(
                "The format \"{}\" is not one Marfa reads. Name csv, tsv, json, jsonl or xlsx.",
                ask.format
            ),
        )
    })?;
    let (target, options) = match resolve(acting, ask).await {
        Ok(resolved) => resolved,
        Err(Halt::Failed(failure)) => return Err(failure),
        Err(Halt::Cut(cut)) => return end_reading(app, id, None, cut).await,
    };
    let passed = app.faults.fail(FAIL_TRANSFER_READ_TIME, None);
    let mut deadline = pin!(async {
        if !passed {
            tokio::time::sleep(Duration::from_secs(READ_MINUTES * 60)).await;
        }
    });
    let caller = acting.caller().await?;
    let fetching = pin!(file_bytes(app, &caller, ask));
    let bytes = match watched(app, id, deadline.as_mut(), fetching, None).await? {
        Ok(bytes) => bytes?,
        Err(cut) => return end_reading(app, id, None, cut).await,
    };
    let stop = Arc::new(AtomicBool::new(false));
    let options = Options {
        stop: stop.clone(),
        held_by_others: app.transfers.kept(),
        ..options
    };
    let sheet_options = ReadOptions {
        encoding: ask.encoding.clone(),
        sheet: ask.sheet.clone(),
        stop: stop.clone(),
        ..ReadOptions::default()
    };
    let place = ask.target.clone();
    let title = match &place {
        Place::NewTable { title } => Some(title.clone()),
        _ => None,
    };
    let mut reading = tokio::task::spawn_blocking(move || {
        let sheet = read::read(&bytes, format, &sheet_options)?;
        drop(bytes);
        let import = Import::new(sheet, target, options)?;
        let plan = plan_of(&import, title.as_deref());
        let records = import.len();
        Ok::<_, marfa_transfer::Refusal>((Machine::new(import, false), plan, records))
    });
    let built = match watched(app, id, deadline, Pin::new(&mut reading), Some(&stop)).await? {
        Ok(built) => built.map_err(|_| Failure::new(READ_FAILED, "The file could not be read."))?,
        Err(cut) => return end_reading(app, id, None, cut).await,
    };
    let (mut machine, plan, records) =
        built.map_err(|refusal| Failure::new(refusal.code(), refusal.to_string()))?;
    let mut step = machine.start();
    let report = loop {
        match step {
            Step::Done(report) => break *report,
            Step::Send(request) => {
                if let Some(cut) = cut(app, id).await {
                    return end_reading(app, id, Some(machine), cut).await;
                }
                if request.delay_secs > 0
                    && let Some(cut) = wait_out(app, id, request.delay_secs).await
                {
                    return end_reading(app, id, Some(machine), cut).await;
                }
                let answer = acting.send(request).await?;
                let (next, stepped) = feed(machine, answer, None)
                    .await
                    .map_err(|_| Failure::new(READ_FAILED, "The import could not continue."))?;
                machine = next;
                step = stepped;
            }
        }
    };
    if let Some(stopped) = report.stopped {
        return Err(Failure::new(report.code.unwrap_or(READ_FAILED), stopped));
    }
    let shown = Arc::new(preview_json(&report.preview.unwrap_or_default(), &plan));
    let records = i64::try_from(records).unwrap_or(i64::MAX);
    let phase = if ask.confirm {
        store::WRITING
    } else {
        store::PREVIEWED
    };
    // A held machine is in the map before its transfer reads as previewed, and out of it again if that save fails.
    let mut kept = if ask.confirm {
        Some(machine)
    } else {
        app.transfers.hold(id, machine);
        None
    };
    let stored = patiently(app, || {
        let (id, at, shown) = (id.to_string(), app.clock.stamp(), shown.clone());
        app.db.write(Write::own(), move |tx| {
            store::previewed(tx, &id, records, &shown, phase, &at)
        })
    })
    .await;
    match stored {
        Ok(true) if ask.confirm => Ok(kept.take()),
        Ok(true) => {
            app.transfers.watch_expiry();
            Ok(None)
        }
        Ok(false) => {
            let machine = kept.take().or_else(|| app.transfers.take_held(id));
            match machine {
                Some(machine) => end_reading(app, id, Some(machine), Cut::Canceled).await,
                None => Ok(None),
            }
        }
        Err(refusal) => {
            app.transfers.take_held(id);
            Err(Failure::new(READ_FAILED, refusal.message.to_string()))
        }
    }
}

// Work with a `stop` is on a thread of its own, which is waited for once it is told to stop: the runner takes no other transfer until then, so two files are never held at once.
async fn watched<T>(
    app: &App,
    id: &str,
    mut deadline: Pin<&mut impl Future<Output = ()>>,
    mut work: Pin<&mut impl Future<Output = T>>,
    stop: Option<&AtomicBool>,
) -> std::result::Result<std::result::Result<T, Cut>, Failure> {
    let mut changes = app.transfers.changes();
    let ended = loop {
        changes.borrow_and_update();
        if let Some(cut) = cut(app, id).await {
            break Ok(Err(cut));
        }
        tokio::select! {
            biased;
            () = deadline.as_mut() => break Err(Failure::new(
                "read_too_long",
                format!("The file took longer than {READ_MINUTES} minutes to read, so nothing was imported. Split it into smaller files."),
            )),
            done = work.as_mut() => return Ok(Ok(done)),
            _ = changes.changed() => {}
        }
    };
    if let Some(stop) = stop {
        stop.store(true, Ordering::Relaxed);
        work.await;
    }
    ended
}

async fn end_reading(
    app: &Arc<App>,
    id: &str,
    mut machine: Option<Machine>,
    cut: Cut,
) -> std::result::Result<Option<Machine>, Failure> {
    let canceled = matches!(cut, Cut::Canceled);
    let text = if canceled {
        CANCELED_UNREAD
    } else {
        STOPPED_UNREAD
    };
    let value = unsent_report(machine.as_mut(), 0, text);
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
            let parsed = Hash::parse(hash).map_err(refused)?;
            let found = app
                .find_proved_blob(caller, &parsed)
                .await
                .map_err(refused)?;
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

async fn feed(
    machine: Machine,
    answer: Answer,
    panic_at: Option<(Arc<Faults>, &'static Point)>,
) -> std::result::Result<(Machine, Step), tokio::task::JoinError> {
    tokio::task::spawn_blocking(move || {
        if let Some((faults, point)) = panic_at {
            faults.panic_at(point);
        }
        let mut machine = machine;
        let step = machine.feed(answer);
        (machine, step)
    })
    .await
}

pub(super) fn get(path: String, query: Vec<(String, String)>) -> Request {
    Request {
        method: Method::Get,
        path,
        query,
        body: None,
        idempotency_key: None,
        delay_secs: 0,
        most_values: None,
        among: None,
    }
}

pub(super) async fn read_json(
    acting: &Acting<'_>,
    request: Request,
) -> std::result::Result<Value, Halt> {
    let mut waited = 0;
    loop {
        let answer = acting.send(request.clone()).await?;
        if let Answer::Reply {
            status: 429,
            retry_after: Some(seconds),
            ..
        } = &answer
            && waited < MOST_RATE_WAITS
        {
            waited += 1;
            let seconds = (*seconds).clamp(1, LONGEST_RATE_WAIT_SECS);
            if let Some(cut) = wait_out(acting.app, &acting.held.id, seconds).await {
                return Err(Halt::Cut(cut));
            }
            continue;
        }
        return read_answer(answer).map_err(Halt::Failed);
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
                    || format!("Marfa answered {status} to a read the transfer needs."),
                    str::to_string,
                ),
            ))
        }
        Answer::TooLarge { .. } => Err(Failure::new(
            READ_FAILED,
            "Marfa's answer to a read the transfer needs is too large.",
        )),
        Answer::Lost => Err(Failure::new(
            READ_FAILED,
            "Marfa could not be reached to read what the transfer needs.",
        )),
    }
}

async fn pages(acting: &Acting<'_>, path: &str) -> std::result::Result<Vec<Value>, Halt> {
    let page = read_json(acting, get(path.to_string(), Vec::new())).await?;
    Ok(match page.get("data") {
        Some(Value::Array(data)) => data.clone(),
        _ => Vec::new(),
    })
}

pub(super) async fn definition(
    acting: &Acting<'_>,
    type_id: &str,
) -> std::result::Result<Value, Halt> {
    let path = format!("/types/{}", super::percent_encoded(type_id));
    read_json(acting, get(path, Vec::new())).await
}

async fn resolve(acting: &Acting<'_>, ask: &Ask) -> std::result::Result<(Target, Options), Halt> {
    let fail = |message: String| Failure::new("invalid_import", message);
    let mut links = Vec::new();
    let target = match &ask.target {
        Place::Items { type_id, .. } => {
            let found = definition(acting, type_id).await?;
            let target = Target::Items {
                type_id: type_id.clone(),
                fields: marfa_transfer::type_fields(&found),
            };
            let specs = marfa_transfer::link_specs(&ask.links).map_err(fail)?;
            if !specs.is_empty() {
                let types = pages(acting, "/types").await?;
                let edge_types = pages(acting, "/edge-types").await?;
                let listed: std::collections::HashSet<&str> = types
                    .iter()
                    .filter_map(|held| held.get("id").and_then(Value::as_str))
                    .collect();
                let registry = marfa_transfer::Registry::new(&types, edge_types);
                let mut fields: std::collections::HashMap<String, Map<String, Value>> =
                    std::collections::HashMap::new();
                for name in specs
                    .iter()
                    .filter_map(marfa_transfer::LinkSpec::field_target)
                {
                    if listed.contains(name) && !fields.contains_key(name) {
                        let held = definition(acting, name).await?;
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
            let detail = read_json(
                acting,
                get(
                    format!("/items/{}", super::percent_encoded(item)),
                    Vec::new(),
                ),
            )
            .await?;
            let type_id = marfa_transfer::item_type(&detail).map_err(fail)?;
            let found = definition(acting, &type_id).await?;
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
            column_date_formats: ask
                .date_formats
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            time_zone: ask.time_zone.clone(),
        },
        links,
        ..Options::default()
    };
    Ok((target, options))
}

// False when a cancel was recorded: nothing was saved and the write must not go out.
async fn save(app: &App, id: &str, sent: i64, progress: Progress) -> Result<bool> {
    if app.faults.fail(FAIL_TRANSFER_PROGRESS, None) {
        return Err(crate::db::io_refusal());
    }
    let (id, progress, at) = (id.to_string(), Arc::new(progress), app.clock.stamp());
    patiently(app, || {
        let (id, at, faults) = (id.clone(), at.clone(), app.faults.clone());
        let progress = progress.clone();
        // The write this comes before commits later in the same log, so a power cut that loses this loses that write too.
        app.db.write(Write::own().unsynced(), move |tx| {
            let marked = store::mark_in_flight(tx, &id, sent, &progress, &at)?;
            faults.hold_writing(HOLD_TRANSFER_PROGRESS);
            Ok(marked)
        })
    })
    .await
}

pub(super) async fn end(
    app: &App,
    id: &str,
    phase: &'static str,
    report: Option<Value>,
    error: Option<Value>,
) {
    end_sent(app, id, phase, report, error, None).await;
}

async fn end_sent(
    app: &App,
    id: &str,
    phase: &'static str,
    report: Option<Value>,
    error: Option<Value>,
    sent: Option<i64>,
) {
    let unsaved = Unsaved {
        id: id.to_string(),
        phase,
        report: report.map(Arc::new),
        error,
        sent,
    };
    if !save_end(app, &unsaved).await {
        app.transfers.keep_unsaved(unsaved);
    }
}

async fn save_end(app: &App, unsaved: &Unsaved) -> bool {
    let saved = if app.faults.fail(FAIL_TRANSFER_END, None) {
        Err(crate::db::io_refusal())
    } else {
        patiently(app, || {
            let (id, report, error, at) = (
                unsaved.id.clone(),
                unsaved.report.clone(),
                unsaved.error.clone(),
                app.clock.stamp(),
            );
            let (phase, sent) = (unsaved.phase, unsaved.sent);
            app.db.write(Write::own(), move |tx| {
                if let Some(sent) = sent {
                    store::unsent(tx, &id, sent)?;
                }
                store::end(tx, &id, phase, &at, report.as_deref(), error.as_ref())
            })
        })
        .await
    };
    match saved {
        Ok(()) => true,
        Err(refusal) => {
            tracing::error!(
                code = refusal.code.wire(),
                transfer = unsaved.id,
                "A transfer's end could not be saved, so the runner takes no new work until it is"
            );
            false
        }
    }
}

pub(super) async fn finish_failed(
    app: &App,
    id: &str,
    failure: &Failure,
    machine: Option<Machine>,
) {
    let report = machine.map(|mut machine| {
        let report = machine.interrupt(failure.message.clone());
        report_json(&report, true)
    });
    end(app, id, store::FAILED, report, Some(failure.json())).await;
}

async fn finish_lost_machine(app: &App, id: &str) {
    let failure = Failure::new("transfer_stopped", WRITE_LOST);
    let ended = patiently(app, || {
        let (id, error, at) = (id.to_string(), failure.json(), app.clock.stamp());
        app.db.write(Write::own(), move |tx| {
            store::end_lost(tx, &id, &at, &error, WRITE_LOST)
        })
    })
    .await;
    if let Err(refusal) = ended {
        tracing::error!(
            code = refusal.code.wire(),
            transfer = id,
            "A transfer's end could not be saved after its machine was lost, so the next start ends it"
        );
    }
}

fn is_write(request: &Request) -> bool {
    !request.reads()
}

pub(super) enum Cut {
    Canceled,
    Stopping,
}

async fn wait_out(app: &App, id: &str, seconds: u64) -> Option<Cut> {
    let until = tokio::time::Instant::now() + Duration::from_secs(seconds);
    let mut changes = app.transfers.changes();
    loop {
        changes.borrow_and_update();
        if let Some(cut) = cut(app, id).await {
            return Some(cut);
        }
        if !matches!(
            tokio::time::timeout_at(until, changes.changed()).await,
            Ok(Ok(()))
        ) {
            return None;
        }
    }
}

pub(super) async fn cut(app: &App, id: &str) -> Option<Cut> {
    let asked = app
        .db
        .read({
            let id = id.to_string();
            move |tx| store::cancel_asked(tx, &id)
        })
        .await
        .unwrap_or(false);
    if asked {
        Some(Cut::Canceled)
    } else if app.transfers.stopping() {
        Some(Cut::Stopping)
    } else {
        None
    }
}

enum Cleared {
    Live(Caller),
    Cut(Cut),
}

// Read on the writer, not a reader: a cancel or a revocation queued behind the progress save
// commits before this runs, so it is seen before the write is sent.
async fn cleared(app: &App, id: &str) -> std::result::Result<Cleared, Failure> {
    if app.transfers.stopping() {
        return Ok(Cleared::Cut(Cut::Stopping));
    }
    let checked = patiently(app, || {
        let (id, at) = (id.to_string(), app.clock.stamp());
        app.db.write(Write::own(), move |tx| {
            if store::cancel_asked(tx, &id)? {
                return Ok(None);
            }
            let Some((caller, narrows)) = standing_of(tx, &id, &at)? else {
                return Ok(Some(None));
            };
            if let Some(scopes) = narrows {
                store::narrow_holder(tx, &id, &scopes)?;
            }
            Ok(Some(Some(caller)))
        })
    })
    .await
    .map_err(check_failed)?;
    match checked {
        None => Ok(Cleared::Cut(Cut::Canceled)),
        Some(Some(caller)) => Ok(Cleared::Live(caller)),
        Some(None) => Err(revoked()),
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

// Drives the machine's writes to the end, saving what it has done before each write is sent.
async fn write(app: &Arc<App>, acting: &Acting<'_>, mut machine: Machine, first: Step) -> Ran {
    let id = acting.held.id.as_str();
    let mut step = first;
    let mut sent = 0i64;
    loop {
        let request = match step {
            Step::Done(report) => {
                let value = report_json(&report, true);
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
        if let Some(cut) = cut(app, id).await {
            return stopped_by(app, id, machine, cut, None).await;
        }
        if request.delay_secs > 0
            && let Some(cut) = wait_out(app, id, request.delay_secs).await
        {
            return stopped_by(app, id, machine, cut, None).await;
        }
        let writing = is_write(&request);
        let caller = if writing {
            sent += 1;
            match save(app, id, sent, machine.progress()).await {
                Ok(true) => {}
                Ok(false) => return stopped_by(app, id, machine, Cut::Canceled, None).await,
                Err(refusal) => {
                    tracing::error!(
                        code = refusal.code.wire(),
                        "A transfer's progress could not be saved before a write"
                    );
                    let failure = Failure::new("progress_not_saved", PROGRESS_NOT_SAVED);
                    return stopped_unsent(app, id, machine, &failure, None).await;
                }
            }
            let unsent = Some(sent - 1);
            match cleared(app, id).await {
                Ok(Cleared::Live(caller)) => caller,
                Ok(Cleared::Cut(cut)) => return stopped_by(app, id, machine, cut, unsent).await,
                Err(failure) => return stopped_unsent(app, id, machine, &failure, unsent).await,
            }
        } else {
            match acting.caller().await {
                Ok(current) => current,
                Err(failure) => return stopped_unsent(app, id, machine, &failure, None).await,
            }
        };
        let answer = acting.door.send(caller, request, acting.taken_ms).await;
        let refused = refused_access(&answer);
        let panic_at = writing.then(|| (app.faults.clone(), FAIL_TRANSFER_FEED));
        let (next, stepped) = match feed(machine, answer, panic_at).await {
            Ok(fed) => fed,
            Err(_) => {
                finish_lost_machine(app, id).await;
                return Ran::Done;
            }
        };
        machine = next;
        step = stepped;
        if refused && matches!(caller_of(app, id).await, Ok(None)) {
            let failure = revoked();
            let report = match step {
                Step::Done(report) => *report,
                Step::Send(_) => machine.interrupt(failure.message.clone()),
            };
            let value = report_json(&report, true);
            end(app, id, store::FAILED, Some(value), Some(failure.json())).await;
            return Ran::Done;
        }
        if refused && let Step::Send(_) = &step {
            let message = "The credential that started this transfer was refused, so nothing further was sent.";
            let report = machine.interrupt(message.into());
            let value = report_json(&report, true);
            let failure = Failure::new("credential_refused", message);
            end(app, id, store::FAILED, Some(value), Some(failure.json())).await;
            return Ran::Done;
        }
    }
}

async fn stopped_unsent(
    app: &Arc<App>,
    id: &str,
    mut machine: Machine,
    failure: &Failure,
    sent: Option<i64>,
) -> Ran {
    let report = machine.interrupt(failure.message.clone());
    let value = report_json(&report, true);
    end_sent(
        app,
        id,
        store::FAILED,
        Some(value),
        Some(failure.json()),
        sent,
    )
    .await;
    Ran::Done
}

async fn stopped_by(
    app: &Arc<App>,
    id: &str,
    mut machine: Machine,
    cut: Cut,
    sent: Option<i64>,
) -> Ran {
    match cut {
        Cut::Canceled => {
            let report = machine.interrupt(CANCELED_TEXT.into());
            let value = report_json(&report, true);
            end_sent(app, id, store::CANCELED, Some(value), None, sent).await;
            Ran::Done
        }
        Cut::Stopping => {
            let report = machine.interrupt(SERVER_STOPPED.into());
            let value = report_json(&report, true);
            let failure = Failure::new("server_stopped", SERVER_STOPPED);
            end_sent(
                app,
                id,
                store::FAILED,
                Some(value),
                Some(failure.json()),
                sent,
            )
            .await;
            Ran::Stopped
        }
    }
}

// A write's saved progress that does not read gives no account of records: only that some may be saved.
pub(super) fn unread_report(canceled: bool) -> Value {
    let how = if canceled {
        "Canceled while this transfer was writing."
    } else {
        "The server stopped while this transfer was writing."
    };
    json!({
        "saved": true,
        "complete": false,
        "stopped": format!("{how} What was saved before then could not be read, so some records may be saved."),
    })
}

pub(super) fn unsent_report(machine: Option<&mut Machine>, records: usize, message: &str) -> Value {
    let report = match machine {
        Some(machine) => machine.interrupt(message.into()),
        None => marfa_transfer::Report::unsent(message, records),
    };
    report_json(&report, false)
}
