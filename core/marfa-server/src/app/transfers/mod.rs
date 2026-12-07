//! Spreadsheet imports the server runs: a file is read, previewed and written through the server's own API, as the credential that asked.

mod run;
mod store;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use marfa_transfer::{Answer, Machine, Request};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::sync::{Notify, watch};
use uuid::Uuid;

use super::App;
use super::access::Caller;
use super::clock::Stamp;
use super::housekeeping::{DAY_MS, Report, Run};
use super::idempotency::{self, Claim, Need};
use super::refusal::{Code, Refusal, Result};
use crate::db::Write;

pub use run::start;

/// How long a preview is held with nobody asking after it.
pub const IDLE_MINUTES: i64 = 30;
/// How many transfers may be open at once: each holds its file's records in memory.
pub const MOST_OPEN: i64 = 4;
const KEPT_DAYS: i64 = 7;
const GC_BATCH: i64 = 500;
const MINUTE_MS: i64 = 60_000;
const CANCEL_WAIT: Duration = Duration::from_secs(15);
const CANCEL_POLL: Duration = Duration::from_millis(25);
/// Each list of records in a preview or report is cut here; its counts are whole.
pub const LISTED: usize = 1000;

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

/// What a transfer was asked to do, as the API took it.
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

pub type Replying<'a> = Pin<Box<dyn Future<Output = Answer> + Send + 'a>>;

/// The server's own API, reached in process. A request goes through the layers an outside one does, as the caller it names.
pub trait Door: Send + Sync {
    fn send<'a>(&'a self, caller: Caller, request: &'a Request) -> Replying<'a>;
}

struct Held {
    machine: Machine,
}

pub struct Transfers {
    wake: Notify,
    stopping: AtomicBool,
    running: watch::Sender<bool>,
    held: Mutex<HashMap<String, Held>>,
    cancels: Mutex<HashSet<String>>,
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
            stopping: AtomicBool::new(false),
            running: watch::Sender::new(false),
            held: Mutex::new(HashMap::new()),
            cancels: Mutex::new(HashSet::new()),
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
    }

    fn stopping(&self) -> bool {
        self.stopping.load(Ordering::Acquire)
    }

    /// Joins the API to the runner. The runner sends nothing until it is joined.
    pub fn attach(&self, door: Arc<dyn Door>) {
        if let Ok(mut held) = self.door.write() {
            *held = Some(door);
        }
        self.wake();
    }

    /// Lets go of the API, which holds the app, so the app can end.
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

    fn forget_held(&self, ids: &[String]) {
        if let Ok(mut held) = self.held.lock() {
            for id in ids {
                held.remove(id);
            }
        }
    }

    fn cancel_asked(&self, id: &str) -> bool {
        self.cancels
            .lock()
            .is_ok_and(|asked| asked.contains(id))
    }

    fn ask_cancel(&self, id: &str) {
        if let Ok(mut asked) = self.cancels.lock() {
            asked.insert(id.to_string());
        }
        self.wake();
    }

    fn settle_cancel(&self, id: &str) {
        if let Ok(mut asked) = self.cancels.lock() {
            asked.remove(id);
        }
    }

    /// A transfer still running when the server stops is left as its last saved step says.
    pub async fn settle(&self, budget: Duration) {
        let mut running = self.running.subscribe();
        let _ = tokio::time::timeout(budget, running.wait_for(|running| !*running)).await;
    }
}

fn not_found() -> Refusal {
    Refusal::new(Code::TransferNotFound, "No transfer has this ID.")
}

fn number(value: &Value, path: &str) -> i64 {
    value.pointer(path).and_then(Value::as_i64).unwrap_or(0)
}

fn place_json(place: &Place) -> Value {
    match place {
        Place::Items { type_id, name } => json!({ "kind": "items", "type": type_id, "name": name }),
        Place::Rows { item, table } => json!({ "kind": "rows", "item": item, "table": table }),
        Place::NewTable { title } => json!({ "kind": "new_table", "title": title }),
    }
}

fn answer(transfer: &store::Transfer) -> Value {
    let report = transfer.report.as_ref();
    let counts = |field: &str| report.map_or(0, |held| number(held, &format!("/{field}")));
    let listed = |field: &str| {
        report.map_or(0, |held| {
            number(held, &format!("/totals/{field}")).max(
                held.get(field)
                    .and_then(Value::as_array)
                    .map_or(0, |list| list.len() as i64),
            )
        })
    };
    let refused = match (report, &transfer.preview) {
        (Some(_), _) => listed("refused"),
        (None, Some(preview)) => number(preview, "/counts/refused"),
        _ => 0,
    };
    let mut out = Map::new();
    out.insert("id".into(), json!(transfer.id));
    out.insert("phase".into(), json!(transfer.phase));
    out.insert("target".into(), place_json(&transfer.ask.target));
    out.insert("confirm".into(), json!(transfer.ask.confirm));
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
    out.insert(
        "progress".into(),
        json!({
            "records": transfer.records,
            "sent": transfer.sent,
            "created": counts("created"),
            "updated": counts("updated"),
            "unchanged": counts("unchanged"),
            "refused": refused,
            "failed": listed("failed"),
        }),
    );
    if let Some(preview) = &transfer.preview {
        out.insert("preview".into(), preview.clone());
    }
    if !transfer.is_open()
        && let Some(report) = &transfer.report
    {
        out.insert("report".into(), report.clone());
    }
    if let Some(error) = &transfer.error {
        out.insert("error".into(), error.clone());
    }
    Value::Object(out)
}

fn limit_reached() -> Refusal {
    Refusal::new(
        Code::TransferLimitReached,
        format!(
            "{MOST_OPEN} transfers are already open, and each holds its file in memory. Confirm or cancel one, or wait for a preview to expire after {IDLE_MINUTES} minutes without being asked after."
        ),
    )
    .with_detail("limit", MOST_OPEN)
}

/// Frees the previews nobody asked after, which a clock judged now decides.
async fn expire_idle(app: &App) -> Result<()> {
    let Some(before) = super::housekeeping::ago(app, IDLE_MINUTES, MINUTE_MS) else {
        return Ok(());
    };
    let at = app.clock.stamp();
    let ended = app
        .db
        .write(Write::own(), move |tx| store::expire_idle(tx, &before, &at))
        .await?;
    app.transfers.forget_held(&ended);
    Ok(())
}

pub async fn queue(
    app: &App,
    caller: &Caller,
    ask: Ask,
    claim: Option<Claim>,
) -> Result<(u16, String)> {
    let holder = caller.job_holder()?;
    caller.require_reach()?;
    let blob = match &ask.file {
        File::Blob { hash } => {
            caller.require_blob_reach()?;
            let parsed = super::blobs::Hash::parse(hash)?;
            let found = app.find_blob(caller, &parsed).await?;
            Some(found.blob.hash.as_str().to_string())
        }
        File::Content { .. } => None,
    };
    expire_idle(app).await?;
    let id = Uuid::now_v7().to_string();
    let answered = app
        .write(caller, "transfers.start", move |unit| {
            let tx = unit.tx();
            if store::open_count(tx)? >= MOST_OPEN {
                return Err(limit_reached());
            }
            store::insert(tx, &id, &ask, &holder, blob.as_deref(), &unit.at)?;
            unit.audit(
                "transfers.start",
                &id,
                Some(json!({ "transfer_id": id, "confirm": ask.confirm })),
            )?;
            let made = store::by_id(tx, &id)?.ok_or_else(not_found)?;
            let body = answer(&made).to_string();
            if let Some(claim) = &claim {
                claim.note(Need::Reach);
                idempotency::complete(unit, claim, 202, body.as_bytes())?;
            }
            Ok(body)
        })
        .await?;
    app.transfers.wake();
    Ok((202, answered))
}

/// Reads a transfer the caller started, or is told it is none.
async fn find(app: &App, caller: &Caller, id: String, may_end_any: bool) -> Result<store::Transfer> {
    let caller = caller.clone();
    let clock = app.clock.clone();
    app.db
        .read(move |tx| {
            let caller = caller.current(tx, &clock.stamp())?;
            let held = store::by_id(tx, &id)?.ok_or_else(not_found)?;
            if !caller.starts_transfer(&held.holder, may_end_any) {
                return Err(not_found());
            }
            Ok(held)
        })
        .await
}

pub async fn read(app: &App, caller: &Caller, id: String) -> Result<Value> {
    expire_idle(app).await?;
    let held = find(app, caller, id.clone(), false).await?;
    if held.phase == store::PREVIEWED {
        let at = app.clock.stamp();
        app.db
            .write(Write::own(), move |tx| store::touch(tx, &id, &at))
            .await?;
    }
    Ok(answer(&held))
}

pub async fn confirm(app: &App, caller: &Caller, id: String) -> Result<Value> {
    expire_idle(app).await?;
    let held = find(app, caller, id.clone(), false).await?;
    if held.phase != store::PREVIEWED {
        return Err(Refusal::new(
            Code::TransferNotPreviewed,
            format!(
                "Only a previewed transfer is confirmed, and this one is {}.",
                held.phase
            ),
        )
        .with_detail("phase", held.phase));
    }
    let at = app.clock.stamp();
    let asked = id.clone();
    let confirmed = app
        .db
        .write(Write::own(), move |tx| {
            if !store::confirm(tx, &asked, &at)? {
                return Ok(None);
            }
            store::by_id(tx, &asked)
        })
        .await?;
    let Some(confirmed) = confirmed else {
        let again = find(app, caller, id, false).await?;
        return Err(Refusal::new(
            Code::TransferNotPreviewed,
            format!(
                "Only a previewed transfer is confirmed, and this one is {}.",
                again.phase
            ),
        )
        .with_detail("phase", again.phase));
    };
    app.transfers.wake();
    Ok(answer(&confirmed))
}

pub async fn cancel(app: &App, caller: &Caller, id: String) -> Result<Value> {
    let held = find(app, caller, id.clone(), true).await?;
    match held.phase.as_str() {
        store::READING | store::WRITING => {
            app.transfers.ask_cancel(&id);
            let until = tokio::time::Instant::now() + CANCEL_WAIT;
            loop {
                let now = find(app, caller, id.clone(), true).await?;
                if !now.is_open() || now.phase == store::PREVIEWED {
                    return Ok(answer(&now));
                }
                if tokio::time::Instant::now() >= until {
                    return Ok(answer(&now));
                }
                tokio::time::sleep(CANCEL_POLL).await;
            }
        }
        store::QUEUED | store::PREVIEWED => {
            let machine = app.transfers.take_held(&id);
            let message = if machine.is_some() {
                "Canceled before it was confirmed. Nothing was saved."
            } else {
                "Canceled before it started. Nothing was saved."
            };
            let report = run::unsent_report(machine, message);
            let at = app.clock.stamp();
            let asked = id.clone();
            let ended = app
                .db
                .write(Write::own(), move |tx| {
                    let held = store::by_id(tx, &asked)?.ok_or_else(not_found)?;
                    if matches!(held.phase.as_str(), store::QUEUED | store::PREVIEWED) {
                        store::end(tx, &asked, store::CANCELED, &at, Some(&report), None)?;
                    }
                    store::by_id(tx, &asked)
                })
                .await?;
            Ok(answer(&ended.ok_or_else(not_found)?))
        }
        _ => Ok(answer(&held)),
    }
}

/// What a stopped server left is settled before anything is served: a transfer that was writing is failed
/// with its in-flight records unsettled, and a held preview is expired, since its records are gone.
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
        failure: None,
    })
}
