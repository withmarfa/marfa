mod export;
mod run;
mod store;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use marfa_rules::schema::OWN_TABLE_TYPE;
use marfa_transfer::{Answer, Machine, Request};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::sync::{Notify, watch};
use uuid::Uuid;

use super::App;
use super::access::{Caller, Holder, Shown};
use super::clock::Stamp;
use super::housekeeping::{DAY_MS, Report, Run};
use super::idempotency::{self, Claim, Need};
use super::oauth::scope::ScopeSet;
use super::refusal::{Code, Refusal, Result};
use crate::db::Write;

pub use run::start;
pub use store::narrow_chain;

pub const IDLE_MINUTES: i64 = 30;
pub const MOST_OPEN: i64 = 4;
pub const MOST_OPEN_HELD: i64 = 2;
pub const MOST_FILE_BYTES: i64 = 128 * 1024 * 1024;
const KEPT_DAYS: i64 = 7;
const GC_BATCH: i64 = 500;
const MINUTE_MS: i64 = 60_000;
const TOUCH_MINUTES: i64 = 1;
const CANCEL_WAIT: Duration = Duration::from_secs(15);
const MIB: i64 = 1024 * 1024;

pub const STOPPED_BY_RESTART: &str = "The server stopped while this transfer was writing. What was saved before then stands. Records of the request that was being sent may or may not be saved, and are listed as unsettled.";

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum File {
    Blob { hash: String },
    Content { text: String },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Place {
    Items { type_id: String, name: String },
    Rows { item: String, table: String },
    NewTable { title: String },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Ask {
    pub file: File,
    pub format: String,
    pub sheet: Option<String>,
    pub encoding: Option<String>,
    pub target: Place,
    pub map: BTreeMap<String, String>,
    pub skip: Vec<String>,
    pub match_key: Option<String>,
    pub match_id: Option<String>,
    pub kinds: BTreeMap<String, String>,
    pub clear: bool,
    pub date_formats: BTreeMap<String, String>,
    pub time_zone: Option<String>,
    pub links: Vec<String>,
    pub confirm: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Pull {
    pub format: String,
    pub selection: Selection,
    pub time_zone: Option<String>,
    pub guard_formulas: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Selection {
    Items {
        type_id: Option<String>,
        filter: Option<String>,
    },
    View {
        view: String,
        type_id: Option<String>,
    },
    Rows {
        item: String,
        table: String,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Job {
    Import(Box<Ask>),
    Export(Pull),
}

impl Job {
    pub fn confirm(&self) -> bool {
        matches!(self, Job::Import(ask) if ask.confirm)
    }

    fn file(&self) -> Option<&File> {
        match self {
            Job::Import(ask) => Some(&ask.file),
            Job::Export(_) => None,
        }
    }
}

pub type Replying<'a> = Pin<Box<dyn Future<Output = Answer> + Send + 'a>>;

// The server's own API, reached in process. A request goes through the layers an outside one does, as the caller it names, and its relative dates count from `taken_ms`.
pub trait Door: Send + Sync {
    fn send(&self, caller: Caller, request: Request, taken_ms: i64) -> Replying<'_>;
}

struct Held {
    machine: Machine,
}

type HeldMachines = Arc<Mutex<HashMap<String, Held>>>;

fn holds(held: &HeldMachines, id: &str) -> bool {
    held.lock().is_ok_and(|held| held.contains_key(id))
}

fn cancel_message(phase: &str, confirmed: bool, machine_held: bool) -> &'static str {
    match (phase, confirmed) {
        (store::QUEUED, true) => "Canceled before it started writing. Nothing was saved.",
        (store::QUEUED, false) if !machine_held => "Canceled before it started. Nothing was saved.",
        _ => "Canceled before it was confirmed. Nothing was saved.",
    }
}

fn unsent_report(held: &HeldMachines, id: &str, records: usize, message: &str) -> Value {
    let mut held = held.lock().ok();
    let machine = held
        .as_mut()
        .and_then(|held| held.get_mut(id))
        .map(|held| &mut held.machine);
    run::unsent_report(machine, records, message)
}

pub struct Transfers {
    wake: Notify,
    expiry: Notify,
    stopping: AtomicBool,
    running: watch::Sender<bool>,
    changed: watch::Sender<u64>,
    held: Arc<Mutex<HashMap<String, Held>>>,
    unsaved: Mutex<Option<run::Unsaved>>,
    door: RwLock<Option<Arc<dyn Door>>>,
}

impl std::fmt::Debug for Transfers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Transfers")
    }
}

impl Default for Transfers {
    fn default() -> Transfers {
        Transfers {
            wake: Notify::new(),
            expiry: Notify::new(),
            stopping: AtomicBool::new(false),
            running: watch::Sender::new(false),
            changed: watch::Sender::new(0),
            held: Arc::new(Mutex::new(HashMap::new())),
            unsaved: Mutex::new(None),
            door: RwLock::new(None),
        }
    }
}

impl Transfers {
    pub fn wake(&self) {
        self.wake.notify_one();
    }

    pub fn stop(&self) {
        self.stopping.store(true, Ordering::Release);
        self.wake.notify_one();
        self.expiry.notify_one();
        self.announce();
    }

    pub(super) fn announce(&self) {
        self.changed
            .send_modify(|count| *count = count.wrapping_add(1));
    }

    // Subscribe before reading the state waited on, so a change in between is not missed.
    pub(crate) fn changes(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    pub(crate) fn stopping(&self) -> bool {
        self.stopping.load(Ordering::Acquire)
    }

    pub fn attach(&self, door: Arc<dyn Door>) {
        if let Ok(mut held) = self.door.write() {
            *held = Some(door);
        }
        self.wake();
    }

    // Lets go of the API, which holds the app, so the app can end.
    pub fn detach(&self) {
        if let Ok(mut held) = self.door.write() {
            *held = None;
        }
    }

    fn door(&self) -> Option<Arc<dyn Door>> {
        self.door.read().ok().and_then(|door| door.clone())
    }

    fn hold(&self, id: &str, machine: Machine) {
        if let Ok(mut held) = self.held.lock() {
            held.insert(id.to_string(), Held { machine });
        }
    }

    fn take_held(&self, id: &str) -> Option<Machine> {
        self.held
            .lock()
            .ok()
            .and_then(|mut held| held.remove(id))
            .map(|held| held.machine)
    }

    // What the previews that are open hold of an import's `MAX_KEPT_BYTES`.
    fn kept(&self) -> u64 {
        self.held.lock().map_or(0, |held| {
            held.values().map(|held| held.machine.held()).sum()
        })
    }

    fn has_unsaved(&self) -> bool {
        self.unsaved.lock().is_ok_and(|unsaved| unsaved.is_some())
    }

    fn take_unsaved(&self) -> Option<run::Unsaved> {
        self.unsaved
            .lock()
            .ok()
            .and_then(|mut unsaved| unsaved.take())
    }

    fn keep_unsaved(&self, unsaved: run::Unsaved) {
        if let Ok(mut held) = self.unsaved.lock() {
            *held = Some(unsaved);
        }
    }

    fn forget_held(&self, ids: &[String]) {
        if let Ok(mut held) = self.held.lock() {
            for id in ids {
                held.remove(id);
            }
        }
    }

    fn watch_expiry(&self) {
        self.expiry.notify_one();
    }

    pub async fn settle(&self, budget: Duration) {
        let mut running = self.running.subscribe();
        let _ = tokio::time::timeout(budget, running.wait_for(|running| !*running)).await;
    }
}

fn not_found() -> Refusal {
    Refusal::new(Code::TransferNotFound, "No transfer has this ID.")
}

pub fn percent_encoded(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(char::from(byte));
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

fn pull_json(pull: &Pull) -> Value {
    let mut out = Map::new();
    out.insert("format".into(), json!(pull.format));
    match &pull.selection {
        Selection::Items { type_id, filter } => {
            if let Some(type_id) = type_id {
                out.insert("type".into(), json!(type_id));
            }
            if let Some(filter) = filter {
                out.insert("filter".into(), json!(filter));
            }
        }
        Selection::View { view, type_id } => {
            out.insert("view".into(), json!(view));
            if let Some(type_id) = type_id {
                out.insert("type".into(), json!(type_id));
            }
        }
        Selection::Rows { item, table } => {
            out.insert("item".into(), json!(item));
            out.insert("table".into(), json!(table));
        }
    }
    if let Some(time_zone) = &pull.time_zone {
        out.insert("time_zone".into(), json!(time_zone));
    }
    if pull.guard_formulas {
        out.insert("guard_formulas".into(), json!(true));
    }
    Value::Object(out)
}

fn place_json(place: &Place) -> Value {
    match place {
        Place::Items { type_id, name } => json!({ "kind": "items", "type": type_id, "name": name }),
        Place::Rows { item, table } => json!({ "kind": "rows", "item": item, "table": table }),
        Place::NewTable { title } => json!({ "kind": "new_table", "title": title }),
    }
}

// A stored count that is not a non-negative whole number is a value that does not read.
fn stored_count(value: &Value, path: &str) -> Result<Option<i64>> {
    match value.pointer(path) {
        None => Ok(None),
        Some(found) => found
            .as_u64()
            .and_then(|count| i64::try_from(count).ok())
            .map(Some)
            .ok_or_else(|| {
                Refusal::unread(&format!("a stored transfer count {path} does not read"))
            }),
    }
}

fn required_count(value: &Value, path: &str) -> Result<i64> {
    stored_count(value, path)?
        .ok_or_else(|| Refusal::unread(&format!("a stored transfer count {path} is missing")))
}

// A report with no `created` gives no account of records (a restarted write whose progress did not read), so the five counts are left out rather than shown as 0.
fn progress(transfer: &store::Transfer) -> Result<Value> {
    progress_of(
        transfer.records,
        transfer.sent,
        transfer.report.as_ref(),
        transfer.preview.as_ref(),
    )
}

fn progress_of(
    records: Option<i64>,
    sent: i64,
    report: Option<&Value>,
    preview: Option<&Value>,
) -> Result<Value> {
    let mut out = Map::new();
    out.insert("records".into(), json!(records));
    out.insert("sent".into(), json!(sent));
    let counts: Option<[(&str, i64); 5]> = match (report, preview) {
        (Some(report), _) => match stored_count(report, "/created")? {
            None => None,
            Some(created) => {
                let listed = |field: &str| -> Result<i64> {
                    let total = required_count(report, &format!("/totals/{field}"))?;
                    let held = report
                        .get(field)
                        .and_then(Value::as_array)
                        .map_or(0, |list| list.len() as i64);
                    Ok(total.max(held))
                };
                Some([
                    ("created", created),
                    ("updated", required_count(report, "/updated")?),
                    ("unchanged", required_count(report, "/unchanged")?),
                    ("refused", listed("refused")?),
                    ("failed", listed("failed")?),
                ])
            }
        },
        (None, preview) => Some([
            ("created", 0),
            ("updated", 0),
            ("unchanged", 0),
            (
                "refused",
                match preview {
                    Some(preview) => required_count(preview, "/counts/refused")?,
                    None => 0,
                },
            ),
            ("failed", 0),
        ]),
    };
    for (name, count) in counts.into_iter().flatten() {
        out.insert(name.into(), json!(count));
    }
    Ok(Value::Object(out))
}

fn status(caller: &Caller, held: &store::Transfer) -> Result<Value> {
    let mut out = summary(caller, &store::Summary::of(held));
    if let Value::Object(fields) = &mut out {
        fields.insert("progress".into(), progress(held)?);
        if let Some(code) = held.error.as_ref().and_then(code_only) {
            fields.insert("error".into(), code);
        }
    }
    Ok(out)
}

// Takes the preview and the report out of the transfer, since either can be large.
fn answer(transfer: &mut store::Transfer, withheld: bool) -> Result<Value> {
    let mut out = Map::new();
    out.insert("id".into(), json!(transfer.id));
    out.insert("phase".into(), json!(transfer.phase));
    match &transfer.job {
        Job::Import(ask) => {
            out.insert("kind".into(), json!("import"));
            out.insert("target".into(), place_json(&ask.target));
            out.insert("confirm".into(), json!(ask.confirm));
        }
        Job::Export(pull) => {
            out.insert("kind".into(), json!("export"));
            out.insert("export".into(), pull_json(pull));
        }
    }
    out.insert("created_at".into(), json!(transfer.created_at));
    out.insert("updated_at".into(), json!(transfer.touched_at));
    if let Some(finished) = &transfer.finished_at {
        out.insert("finished_at".into(), json!(finished));
    }
    if transfer.phase == store::PREVIEWED
        && let Some(at) = Stamp::parsed(&transfer.touched_at)
            .and_then(|stamp| stamp.plus_ms(IDLE_MINUTES * MINUTE_MS).ok())
    {
        out.insert("expires_at".into(), json!(at.text()));
    }
    out.insert("progress".into(), progress(transfer)?);
    if withheld {
        out.insert("withheld".into(), json!(true));
    } else {
        if let Some(preview) = transfer.preview.take() {
            out.insert("preview".into(), preview);
        }
        if !transfer.is_open()
            && let Some(report) = transfer.report.take()
        {
            out.insert("report".into(), report);
        }
    }
    let error = match &transfer.error {
        Some(error) if withheld => code_only(error),
        error => error.clone(),
    };
    if let Some(error) = error {
        out.insert("error".into(), error);
    }
    Ok(Value::Object(out))
}

fn code_only(error: &Value) -> Option<Value> {
    error.get("code").map(|code| json!({ "code": code }))
}

fn summary(caller: &Caller, held: &store::Summary) -> Value {
    json!({
        "id": held.id,
        "kind": held.kind,
        "phase": held.phase,
        "holder": match held.holder {
            Holder::Key(_) => "key",
            Holder::Chain { .. } => "app",
        },
        "yours": caller.may_use_transfer(&held.holder, false),
        "created_at": held.created_at,
        "updated_at": held.touched_at,
    })
}

fn shown_by(held: &store::Transfer) -> Vec<Shown> {
    let report = held.report.as_ref();
    let reported = |field: &str| {
        report
            .and_then(|report| report.get(field))
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    match &held.job {
        Job::Import(ask) => match &ask.target {
            Place::Items { type_id, .. } => vec![Shown::Type(type_id.clone())],
            Place::Rows { item, .. } => vec![Shown::Item(item.clone())],
            Place::NewTable { .. } => std::iter::once(Shown::OwnTable)
                .chain(reported("table").map(Shown::Item))
                .collect(),
        },
        Job::Export(pull) => match &pull.selection {
            Selection::Rows { item, .. } => vec![Shown::Item(item.clone())],
            Selection::Items { type_id, .. } | Selection::View { type_id, .. } => {
                let left_out = report
                    .and_then(|report| report.get("left_out"))
                    .and_then(Value::as_object)
                    .into_iter()
                    .flat_map(|counts| counts.keys().cloned());
                let types: BTreeSet<String> = type_id
                    .iter()
                    .cloned()
                    .chain(reported("type"))
                    .chain(left_out)
                    .chain(held.types_read.iter().cloned())
                    .collect();
                types
                    .into_iter()
                    .map(|type_id| match held.read_through.get(&type_id) {
                        Some(source) => Shown::Through {
                            type_id,
                            source: source.clone(),
                        },
                        None => Shown::Type(type_id),
                    })
                    .collect()
            }
        },
    }
}

fn readable(
    tx: &rusqlite::Transaction<'_>,
    caller: &Caller,
    held: &store::Transfer,
    at: &str,
) -> Result<bool> {
    match caller.transfer_reader(tx, &held.holder, at)? {
        Some(reader) => reader.may_read_shown(tx, &shown_by(held)),
        None => Ok(false),
    }
}

fn seen(
    tx: &rusqlite::Transaction<'_>,
    caller: &Caller,
    held: &mut store::Transfer,
    at: &str,
) -> Result<Value> {
    if !caller.may_use_transfer(&held.holder, false) {
        return status(caller, held);
    }
    let withheld = !readable(tx, caller, held, at)?;
    answer(held, withheld)
}

fn limit_reached() -> Refusal {
    Refusal::new(
        Code::TransferLimitReached,
        format!(
            "{MOST_OPEN} transfers are already open. Confirm or cancel one, or wait for a preview to expire after {IDLE_MINUTES} minutes without being asked after."
        ),
    )
    .with_detail("limit", MOST_OPEN)
}

fn holder_limit_reached() -> Refusal {
    Refusal::new(
        Code::TransferHolderLimitReached,
        format!(
            "You already have {MOST_OPEN_HELD} transfers open. Confirm or cancel one, or wait for a preview to expire after {IDLE_MINUTES} minutes without being asked after."
        ),
    )
    .with_detail("limit", MOST_OPEN_HELD)
}

fn bytes_limit_reached() -> Refusal {
    Refusal::new(
        Code::TransferLimitReached,
        format!(
            "Open transfers hold {} MiB of files between them, which is the most, and this file would pass it. Confirm or cancel one, or wait for a preview to expire after {IDLE_MINUTES} minutes without being asked after.",
            MOST_FILE_BYTES / MIB
        ),
    )
    .with_detail("limit_bytes", MOST_FILE_BYTES)
}

fn not_previewed(phase: &str) -> Refusal {
    Refusal::new(
        Code::TransferNotPreviewed,
        format!("Only a previewed transfer is confirmed, and this one is {phase}."),
    )
    .with_detail("phase", phase.to_string())
}

async fn expire_idle(app: &App) -> Result<usize> {
    let Some(before) = super::housekeeping::ago(app, IDLE_MINUTES, MINUTE_MS) else {
        return Ok(0);
    };
    let asked = before.clone();
    if !app.db.read(move |tx| store::idle_due(tx, &asked)).await? {
        return Ok(0);
    }
    let at = app.clock.stamp();
    let ended = app
        .db
        .write(Write::own(), move |tx| store::expire_idle(tx, &before, &at))
        .await?;
    app.transfers.forget_held(&ended);
    if !ended.is_empty() {
        app.transfers.announce();
    }
    Ok(ended.len())
}

pub async fn queue(
    app: &App,
    caller: &Caller,
    job: Job,
    claim: Option<Claim>,
) -> Result<(u16, String)> {
    caller.transfer_holder()?;
    caller.require_reach()?;
    let hash = match job.file() {
        Some(File::Blob { hash }) => Some(super::blobs::Hash::parse(hash)?),
        _ => None,
    };
    expire_idle(app).await?;
    let id = Uuid::now_v7().to_string();
    let answered = app
        .write(caller, "transfers.start", move |unit| {
            let tx = unit.tx();
            let holder = unit.caller.queued_transfer_holder(tx, &unit.at)?;
            let needs = start_needs(tx, &unit.caller, &job)?;
            let through = read_through(&unit.caller, &job);
            // Noted first, so a replay of a kept refusal asks them too.
            if let Some(claim) = &claim {
                for need in &needs {
                    claim.note(need.clone());
                }
            }
            idempotency::authorize(tx, &unit.caller, needs)?;
            let (blob, file_bytes) = match (&hash, job.file()) {
                (Some(hash), _) => {
                    let found = App::proved_in(tx, &unit.caller, hash)?;
                    (
                        Some(found.blob.hash.as_str().to_string()),
                        i64::try_from(found.blob.size_bytes).unwrap_or(i64::MAX),
                    )
                }
                (None, Some(File::Content { text })) => {
                    (None, i64::try_from(text.len()).unwrap_or(i64::MAX))
                }
                (None, _) => (None, 0),
            };
            if store::open_count_held(tx, &holder)? >= MOST_OPEN_HELD {
                return Err(holder_limit_reached());
            }
            if store::open_count(tx)? >= MOST_OPEN {
                return Err(limit_reached());
            }
            if store::open_bytes(tx)?.saturating_add(file_bytes) > MOST_FILE_BYTES {
                return Err(bytes_limit_reached());
            }
            store::insert(
                tx,
                &id,
                &job,
                &holder,
                blob.as_deref(),
                file_bytes,
                &unit.at,
            )?;
            if !through.is_empty() {
                let types: Vec<String> = through.keys().cloned().collect();
                store::note_types_read(tx, &id, &types, &through)?;
            }
            unit.audit(
                "transfer",
                &id,
                Some(json!({ "transfer_id": id, "confirm": job.confirm() })),
            )?;
            let mut made = store::by_id(tx, &id)?.ok_or_else(not_found)?;
            let body = seen(tx, &unit.caller, &mut made, &unit.at)?.to_string();
            if let Some(claim) = &claim {
                idempotency::complete(unit, claim, 202, body.as_bytes())?;
            }
            Ok(body)
        })
        .await?;
    app.transfers.wake();
    Ok((202, answered))
}

fn start_needs(tx: &rusqlite::Transaction<'_>, caller: &Caller, job: &Job) -> Result<Vec<Need>> {
    let mut needs = Vec::new();
    if let Some(chain) = caller.chain_id() {
        needs.push(Need::Chain {
            id: chain.to_string(),
        });
    }
    needs.push(Need::Reach);
    match job {
        Job::Import(ask) => match &ask.target {
            Place::Items { type_id, .. } => needs.push(Need::Type {
                name: type_id.clone(),
                write: true,
                under: None,
            }),
            Place::Rows { item, .. } => {
                needs.push(match super::items::type_and_source_of(tx, item)? {
                    Some((type_id, source)) => Need::Item {
                        id: item.clone(),
                        type_id,
                        write: true,
                        source: Some(source),
                    },
                    None => Need::ItemRef { id: item.clone() },
                })
            }
            Place::NewTable { .. } => needs.push(Need::Type {
                name: OWN_TABLE_TYPE.to_string(),
                write: true,
                under: Some(caller.own_source().to_string()),
            }),
        },
        Job::Export(pull) => {
            let type_id = match &pull.selection {
                Selection::Items { type_id, .. } => type_id.as_ref(),
                Selection::View { view, type_id } => {
                    needs.push(Need::View { id: view.clone() });
                    type_id.as_ref()
                }
                Selection::Rows { item, .. } => {
                    needs.push(Need::ItemRef { id: item.clone() });
                    None
                }
            };
            if let Some(type_id) = type_id {
                needs.push(Need::Type {
                    name: type_id.clone(),
                    write: false,
                    under: Some(caller.own_source().to_string()),
                });
            }
        }
    }
    Ok(needs)
}

fn read_through(caller: &Caller, job: &Job) -> BTreeMap<String, String> {
    let named = match job {
        Job::Export(Pull {
            selection: Selection::Items { type_id, .. } | Selection::View { type_id, .. },
            ..
        }) => type_id.as_ref(),
        _ => None,
    };
    named
        .filter(|type_id| !caller.may_read_type(type_id))
        .map(|type_id| (type_id.clone(), caller.own_source().to_string()))
        .into_iter()
        .collect()
}

pub async fn list(app: &App, caller: &Caller) -> Result<Value> {
    expire_idle(app).await?;
    let (caller, clock) = (caller.clone(), app.clock.clone());
    app.db
        .read(move |tx| {
            let caller = caller.current(tx, &clock.stamp())?;
            let data: Vec<Value> = store::open_summaries(tx)?
                .into_iter()
                .filter(|held| caller.may_use_transfer(&held.holder, true))
                .map(|held| summary(&caller, &held))
                .collect();
            Ok(json!({ "data": data }))
        })
        .await
}

async fn find(
    app: &App,
    caller: &Caller,
    id: String,
    may_end_any: bool,
) -> Result<(store::Transfer, Value)> {
    let caller = caller.clone();
    let clock = app.clock.clone();
    app.db
        .read(move |tx| {
            let at = clock.stamp();
            let caller = caller.current(tx, &at)?;
            let mut held = usable(tx, &caller, &id, may_end_any)?;
            let shown = seen(tx, &caller, &mut held, &at)?;
            Ok((held, shown))
        })
        .await
}

pub struct Exported {
    pub found: Option<super::blobs::Found>,
    pub mime: &'static str,
    pub file_name: String,
}

fn file_not_found() -> Refusal {
    Refusal::new(
        Code::TransferFileNotFound,
        "This transfer has no file for you: only a completed export has one, and only while you may still read what it holds.",
    )
}

pub async fn file(app: &App, caller: &Caller, id: String) -> Result<Exported> {
    let (caller, clock) = (caller.clone(), app.clock.clone());
    // A chain token narrows the transfer even when the file is refused, in the write that decides.
    if caller.chain_id().is_some() {
        let decided = app
            .db
            .write(Write::own(), move |tx| {
                let at = clock.stamp();
                let (answer, narrows) = judge_file(tx, &caller, &id, &at)?;
                if let Some(scopes) = &narrows {
                    store::narrow_holder(tx, &id, scopes)?;
                }
                Ok(answer)
            })
            .await?;
        return decided;
    }
    app.db
        .read(move |tx| {
            let at = clock.stamp();
            let (answer, _) = judge_file(tx, &caller, &id, &at)?;
            Ok(answer)
        })
        .await?
}

fn judge_file(
    tx: &rusqlite::Transaction<'_>,
    caller: &Caller,
    id: &str,
    at: &str,
) -> Result<(Result<Exported>, Option<ScopeSet>)> {
    let caller = caller.current(tx, at)?;
    let held = usable(tx, &caller, id, false)?;
    let narrows = caller.narrows_transfer(&held.holder);
    let answer = if readable(tx, &caller, &held, at)? {
        exported(tx, &held)
    } else {
        Err(file_not_found())
    };
    Ok((answer, narrows))
}

fn exported(tx: &rusqlite::Transaction<'_>, held: &store::Transfer) -> Result<Exported> {
    let Job::Export(pull) = &held.job else {
        return Err(file_not_found());
    };
    if held.phase != store::COMPLETED {
        return Err(file_not_found());
    }
    let file_name = held
        .report
        .as_ref()
        .and_then(|report| report.get("file_name"))
        .and_then(Value::as_str)
        .ok_or_else(file_not_found)?
        .to_string();
    let mime = export::mime_for(&pull.format).ok_or_else(file_not_found)?;
    let found = match &held.blob_hash {
        Some(hash) => Some(App::found_in(tx, None, &super::blobs::Hash::parse(hash)?)?),
        None => None,
    };
    Ok(Exported {
        found,
        mime,
        file_name,
    })
}

fn usable(
    tx: &rusqlite::Transaction<'_>,
    caller: &Caller,
    id: &str,
    may_end_any: bool,
) -> Result<store::Transfer> {
    let held = store::by_id(tx, id)?.ok_or_else(not_found)?;
    if !caller.may_use_transfer(&held.holder, may_end_any) {
        return Err(not_found());
    }
    Ok(held)
}

fn claim(
    tx: &rusqlite::Transaction<'_>,
    caller: &Caller,
    id: &str,
    may_end_any: bool,
) -> Result<store::Transfer> {
    let held = usable(tx, caller, id, may_end_any)?;
    if let Some(scopes) = caller.narrows_transfer(&held.holder) {
        store::narrow_holder(tx, id, &scopes)?;
    }
    Ok(held)
}

fn touch_due(held: &store::Transfer, not_after: Option<&str>) -> bool {
    held.phase == store::PREVIEWED
        && not_after.is_none_or(|not_after| {
            Stamp::parsed(&held.touched_at).is_none() || held.touched_at.as_str() < not_after
        })
}

pub async fn read(app: &App, caller: &Caller, id: String) -> Result<Value> {
    expire_idle(app).await?;
    let not_after = super::housekeeping::ago(app, TOUCH_MINUTES, MINUTE_MS);
    let (viewer, clock) = (caller.clone(), app.clock.clone());
    let (asked, recent) = (id.clone(), not_after.clone());
    // A read writes only when it narrows a chain token's transfer or counts as use, so it commits with the check.
    let (writes, shown) = app
        .db
        .read(move |tx| {
            let at = clock.stamp();
            let caller = viewer.current(tx, &at)?;
            let mut held = usable(tx, &caller, &asked, false)?;
            let writes = caller.narrows_transfer(&held.holder).is_some()
                || touch_due(&held, recent.as_deref());
            Ok((writes, seen(tx, &caller, &mut held, &at)?))
        })
        .await?;
    if !writes {
        return Ok(shown);
    }
    drop(shown);
    let (caller, clock) = (caller.clone(), app.clock.clone());
    app.db
        .write(Write::own(), move |tx| {
            let at = clock.stamp();
            let caller = caller.current(tx, &at)?;
            let mut held = claim(tx, &caller, &id, false)?;
            if held.phase == store::PREVIEWED {
                store::touch(tx, &id, &at, not_after.as_deref())?;
            }
            seen(tx, &caller, &mut held, &at)
        })
        .await
}

pub async fn confirm(app: &App, caller: &Caller, id: String) -> Result<Value> {
    expire_idle(app).await?;
    let confirmed = app
        .write(caller, "transfers.confirm", move |unit| {
            let tx = unit.tx();
            let held = claim(tx, &unit.caller, &id, false)?;
            if held.phase != store::PREVIEWED || !store::confirm(tx, &id, &unit.at)? {
                return Err(not_previewed(&held.phase));
            }
            unit.audit("transfer", &id, Some(json!({ "transfer_id": id })))?;
            let mut confirmed = store::by_id(tx, &id)?.ok_or_else(not_found)?;
            seen(tx, &unit.caller, &mut confirmed, &unit.at)
        })
        .await?;
    app.transfers.wake();
    Ok(confirmed)
}

pub async fn cancel(app: &App, caller: &Caller, id: String) -> Result<Value> {
    let asked = id.clone();
    let machines = app.transfers.held.clone();
    let interrupted = Arc::new(AtomicBool::new(false));
    let marked = interrupted.clone();
    let decided = app
        .write(caller, "transfers.cancel", move |unit| {
            let tx = unit.tx();
            let held = claim(tx, &unit.caller, &asked, true)?;
            unit.audit("transfer", &asked, Some(json!({ "transfer_id": asked })))?;
            match held.phase.as_str() {
                store::QUEUED | store::PREVIEWED => {
                    let message =
                        cancel_message(&held.phase, held.confirmed, holds(&machines, &asked));
                    marked.store(true, Ordering::Release);
                    let report = match held.job {
                        Job::Export(_) => export::unwritten_report(message),
                        Job::Import(_) => {
                            unsent_report(&machines, &asked, held.record_count(), message)
                        }
                    };
                    store::end(tx, &asked, store::CANCELED, &unit.at, Some(&report), None)?;
                }
                store::READING | store::WRITING => {
                    store::ask_cancel(tx, &asked)?;
                }
                _ => {}
            }
            let mut decided = store::by_id(tx, &asked)?.ok_or_else(not_found)?;
            let shown = seen(tx, &unit.caller, &mut decided, &unit.at)?;
            Ok((decided, shown))
        })
        .await;
    let (decided, shown) = match decided {
        Ok(decided) => decided,
        Err(refusal) => {
            // The held machine was told to stop before the save failed, so it can no longer write.
            if interrupted.load(Ordering::Acquire) {
                app.transfers.take_held(&id);
            }
            return Err(refusal);
        }
    };
    app.transfers.announce();
    if !decided.is_open() {
        app.transfers.take_held(&id);
        return Ok(shown);
    }
    if !matches!(decided.phase.as_str(), store::READING | store::WRITING) {
        return Ok(shown);
    }
    let until = tokio::time::Instant::now() + CANCEL_WAIT;
    let mut changes = app.transfers.changes();
    loop {
        changes.borrow_and_update();
        let (now, shown) = find(app, caller, id.clone(), true).await?;
        if !now.is_open() || app.transfers.stopping() {
            return Ok(shown);
        }
        if !matches!(
            tokio::time::timeout_at(until, changes.changed()).await,
            Ok(Ok(()))
        ) {
            return Ok(shown);
        }
    }
}

pub async fn recover(app: &App) -> Result<()> {
    let at = app.clock.stamp();
    let ended = app
        .db
        .write(Write::own(), move |tx| {
            store::recover(tx, &at, STOPPED_BY_RESTART)
        })
        .await?;
    if !ended.is_empty() {
        tracing::warn!(
            count = ended.len(),
            "Transfers a stopped server left open were ended"
        );
    }
    Ok(())
}

pub async fn cleanup(app: Arc<App>, run: Run) -> Result<Report> {
    expire_idle(&app).await?;
    let (removed, done) = super::housekeeping::drain(&run, GC_BATCH, || {
        let before = super::housekeeping::ago(&app, KEPT_DAYS, DAY_MS);
        app.db.write(Write::own(), move |tx| match before {
            Some(before) => store::remove_ended(tx, &before, GC_BATCH),
            None => Ok(0),
        })
    })
    .await?;
    if done && super::housekeeping::ago(&app, KEPT_DAYS, DAY_MS).is_some() {
        let job = run.job;
        let kept = app
            .db
            .read(move |tx| store::UNREAD_ENDED.report(tx, job, []))
            .await?;
        run.kept_unread(kept);
    }
    Ok(Report {
        result: json!({ "removed": removed }),
        again: !done,
        next_at: None,
        failure: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cancel_says_where_the_transfer_was_when_it_ended() {
        let said = |phase, confirmed, held| cancel_message(phase, confirmed, held);
        assert!(said(store::QUEUED, true, false).contains("before it started writing"));
        assert!(said(store::QUEUED, true, true).contains("before it started writing"));
        assert!(said(store::QUEUED, false, false).contains("before it started."));
        assert!(said(store::PREVIEWED, false, true).contains("before it was confirmed"));
    }

    fn held(report: Option<Value>) -> Result<Value> {
        progress_of(Some(7), 2, report.as_ref(), None)
    }

    #[test]
    fn progress_leaves_out_the_counts_when_the_report_gives_no_account() {
        let unread = json!({"saved": true, "complete": false, "stopped": "stopped"});
        let shown = held(Some(unread)).unwrap();
        assert_eq!(shown, json!({"records": 7, "sent": 2}));
    }

    #[test]
    fn progress_reads_the_counts_of_a_report_strictly() {
        let report = json!({
            "created": 3, "updated": 1, "unchanged": 0,
            "refused": [{"position": "row 1", "reasons": []}], "failed": [],
            "totals": {"refused": 1, "failed": 0},
        });
        let shown = held(Some(report.clone())).unwrap();
        assert_eq!(
            shown,
            json!({"records": 7, "sent": 2, "created": 3, "updated": 1, "unchanged": 0, "refused": 1, "failed": 0})
        );
        let mut bad = report;
        bad["updated"] = json!("one");
        assert!(held(Some(bad)).is_err());
    }

    #[test]
    fn progress_before_any_write_counts_nothing_saved() {
        let shown = held(None).unwrap();
        assert_eq!(shown["created"], 0);
        assert_eq!(shown["failed"], 0);
    }

    async fn woken(changes: &mut watch::Receiver<u64>) -> bool {
        matches!(
            tokio::time::timeout(Duration::from_secs(5), changes.changed()).await,
            Ok(Ok(()))
        )
    }

    #[tokio::test]
    async fn an_announcement_made_after_subscribing_is_not_missed() {
        let transfers = Transfers::default();
        let mut changes = transfers.changes();
        changes.borrow_and_update();
        transfers.announce();
        assert!(woken(&mut changes).await);
    }

    #[tokio::test]
    async fn every_waiter_wakes_when_the_server_stops() {
        let transfers = Arc::new(Transfers::default());
        let mut waiters = Vec::new();
        for _ in 0..8 {
            let mut changes = transfers.changes();
            changes.borrow_and_update();
            waiters.push(tokio::spawn(async move { woken(&mut changes).await }));
        }
        tokio::task::yield_now().await;
        assert!(waiters.iter().all(|waiter| !waiter.is_finished()));
        transfers.stop();
        for waiter in waiters {
            assert!(waiter.await.unwrap());
        }
        assert!(transfers.stopping());
    }
}
