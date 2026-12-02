//! Registrations belong to keys; state and agreements belong to sources.

pub mod read_only;
mod request;
mod store;

use std::collections::HashSet;
use std::time::Duration;

use rusqlite::Transaction;
use serde_json::{Map, Value, json};

use super::App;
use super::access::Caller;
use super::faults::HOLD_CONNECTOR_WRITE;
use super::fingerprint::Fingerprint;
use super::housekeeping;
use super::items;
use super::query::bad_cursor;
use super::refusal::{Code, Refusal, Result};
use super::unit::Unit;
use crate::app::clock::Stamp;
pub use read_only::{ReadOnly, Registry};
pub use request::{Batch, Lookup, Register, Replace, Run, Take, released};
pub(crate) use request::{Fields, Stray, invalid, missing, required, text};
pub(crate) use store::{Registration, agreements_on};

const RUNS_KEPT: usize = 100;

fn not_found() -> Refusal {
    Refusal::new(Code::ConnectorNotFound, "Connector not found")
}

fn held(expires_at: Option<&str>) -> Refusal {
    let refusal = Refusal::new(
        Code::ConnectorHeld,
        "Another process holds this connector, or this one does not.",
    );
    match expires_at {
        Some(expires_at) => refusal.with_detail("expires_at", expires_at),
        None => refusal,
    }
}

pub(crate) fn source_held(tx: &Transaction<'_>, source: &str) -> Result<bool> {
    Ok(store::kept_for(tx, source)? || super::inbound::kept_for(tx, source)?)
}

/// Whether any registration, whoever's key made it, names `source`.
pub(crate) fn registered_for(tx: &Transaction<'_>, source: &str) -> Result<bool> {
    store::names_source(tx, source)
}

pub(crate) fn find(tx: &Transaction<'_>, id: &str) -> Result<Registration> {
    store::by_id(tx, id)?.ok_or_else(not_found)
}

fn after(at: &str, window: Duration) -> Result<String> {
    let wait = i64::try_from(window.as_millis()).unwrap_or(i64::MAX);
    Ok(Stamp::read(at)?.plus_ms(wait)?.text())
}

fn run_json(run: &store::Run) -> Value {
    json!({
        "id": run.id,
        "connector_id": run.connector_id,
        "outcome": run.outcome,
        "started_at": run.started_at,
        "finished_at": run.finished_at,
        "summary": run.summary,
        "error": run.error,
        "reported_at": run.reported_at,
    })
}

fn registration_json(tx: &Transaction<'_>, registration: &Registration, at: &str) -> Result<Value> {
    let last_run = store::last_run(tx, &registration.id)?.map(|run| run_json(&run));
    let hold = match store::hold(tx, &registration.id)? {
        Some(hold) if hold.stands_at(at)? => Some(hold.expires_at),
        _ => None,
    };
    Ok(json!({
        "id": registration.id,
        "key_id": registration.key_id,
        "source": registration.source,
        "name": registration.name,
        "description": registration.description,
        "registered_at": registration.registered_at,
        "updated_at": registration.updated_at,
        "last_heartbeat_at": registration.last_heartbeat_at,
        "read_only_types": registration.read_only_types,
        "last_run": last_run,
        "hold_expires_at": hold,
        "host_sandbox": super::connector_hosts::sandbox_of_key(tx, Some(&registration.key_id), at)?,
        "problems": store::problems(tx, &registration.source)?,
    }))
}

pub(crate) async fn reading<T, F>(app: &App, caller: &Caller, job: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce(&Transaction<'_>, &Caller, &str) -> Result<T> + Send + 'static,
{
    let caller = caller.clone();
    let clock = app.clock.clone();
    app.db
        .read(move |tx| {
            let at = clock.stamp();
            let caller = caller.current(tx, &at)?;
            job(tx, &caller, &at)
        })
        .await
}

/// Whether the registration was created or already stood.
pub async fn register(app: &App, caller: &Caller, request: Register) -> Result<(bool, Value)> {
    app.write(caller, "connector.register", move |unit| {
        unit.caller.require_registering_key()?;
        let key = unit
            .caller
            .key()
            .ok_or_else(|| Refusal::internal("a registering caller holds no key"))?;
        let tx = unit.tx();
        if super::connector_hosts::record_of_key(tx, &key.id)?.is_none() {
            return Err(Refusal::plugin_install_required());
        }
        let description = request.description.as_deref();
        let (id, created) = match store::by_key(tx, &key.id)? {
            Some(standing) => {
                store::replace(
                    tx,
                    &standing.id,
                    &request.name,
                    description,
                    &request.read_only_types,
                    &unit.at,
                )?;
                (standing.id, false)
            }
            None => {
                let id = uuid::Uuid::now_v7().to_string();
                store::insert(
                    tx,
                    &store::Fresh {
                        id: &id,
                        key_id: &key.id,
                        source: &key.source,
                        name: &request.name,
                        description,
                        declared: &request.read_only_types,
                        at: &unit.at,
                    },
                )?;
                (id, true)
            }
        };
        unit.audit(
            "connector",
            &id,
            Some(json!({ "name": request.name, "created": created })),
        )?;
        let registration = find(tx, &id)?;
        super::inbound::bind(tx, &registration.source, &registration.id)?;
        Ok((created, registration_json(tx, &registration, &unit.at)?))
    })
    .await
}

pub async fn list(app: &App, caller: &Caller) -> Result<Value> {
    reading(app, caller, |tx, caller, at| {
        let mut data = Vec::new();
        for registration in store::newest_first(tx)? {
            if caller.sees_connector(&registration.key_id) {
                data.push(registration_json(tx, &registration, at)?);
            }
        }
        Ok(json!({ "data": data, "next_cursor": null }))
    })
    .await
}

/// Why a connector needs a look.
pub enum Reason {
    Failed(Option<String>),
    Problems(usize),
    Quiet,
}

pub struct Concern {
    pub id: String,
    pub name: String,
    pub reasons: Vec<Reason>,
}

/// Every connector whose last run failed, that reports problems, or that has said nothing for
/// more than a day, read in one snapshot at `at`.
pub fn concerns(tx: &Transaction<'_>, at: &str) -> Result<Vec<Concern>> {
    let now = Stamp::read(at)?.ms();
    let mut found = Vec::new();
    for registration in store::newest_first(tx)? {
        let run = store::last_run(tx, &registration.id)?;
        let mut reasons = Vec::new();
        if let Some(run) = run.as_ref().filter(|run| run.outcome == "failed") {
            reasons.push(Reason::Failed(run.error.clone()));
        }
        let problems = store::problems(tx, &registration.source)?.len();
        if problems > 0 {
            reasons.push(Reason::Problems(problems));
        }
        let mut heard = [
            Some(registration.registered_at.as_str()),
            registration.last_heartbeat_at.as_deref(),
            run.as_ref().map(|run| run.reported_at.as_str()),
        ]
        .into_iter()
        .flatten()
        .map(|at| Stamp::read(at).map(Stamp::ms));
        let latest = heard.try_fold(i64::MIN, |latest, at| at.map(|at| latest.max(at)))?;
        if now - latest > housekeeping::DAY_MS {
            reasons.push(Reason::Quiet);
        }
        if !reasons.is_empty() {
            found.push(Concern {
                id: registration.id,
                name: registration.name,
                reasons,
            });
        }
    }
    Ok(found)
}

pub async fn read(app: &App, caller: &Caller, id: String) -> Result<Value> {
    reading(app, caller, move |tx, caller, at| {
        let registration = find(tx, &id)?;
        if !caller.sees_connector(&registration.key_id) {
            return Err(not_found());
        }
        registration_json(tx, &registration, at)
    })
    .await
}

pub const DELETED: &str = "connector.delete";
pub const STATE_CLEARED: &str = "connector_state.delete";

pub async fn remove(app: &App, caller: &Caller, id: String) -> Result<()> {
    app.write(caller, DELETED, move |unit| {
        remove_in(unit, &id).map(|_| ())
    })
    .await
}

/// Deletes the registration in the caller's write, and answers how many runs went with it.
pub(crate) fn remove_in(unit: &Unit<'_, '_>, id: &str) -> Result<i64> {
    let registration = find(unit.tx(), id)?;
    unit.caller
        .require_connector_key_or_manager(&registration.key_id)?;
    let runs = store::run_count(unit.tx(), id)?;
    store::delete(unit.tx(), id)?;
    unit.audit("connector", id, Some(json!({ "name": registration.name })))?;
    Ok(runs)
}

/// Deletes the registrations of `source` that a key a connector host minted made, as
/// `DELETE /connectors/{id}` deletes one. A registration an older key made stays.
pub(crate) fn remove_hosted_of_source(unit: &Unit<'_, '_>, source: &str) -> Result<Vec<String>> {
    let mut removed = Vec::new();
    for registration in store::hosted_of_source(unit.tx(), source)? {
        store::delete(unit.tx(), &registration.id)?;
        unit.audit_also(
            DELETED,
            "connector",
            &registration.id,
            Some(json!({ "name": registration.name })),
        )?;
        removed.push(registration.id);
    }
    Ok(removed)
}

/// The id of the registration `key_id` made.
pub(crate) fn registration_of_key(tx: &Transaction<'_>, key_id: &str) -> Result<Option<String>> {
    Ok(store::by_key(tx, key_id)?.map(|registration| registration.id))
}

/// Whether `source` keeps a state document, and how many agreements it keeps.
pub(crate) fn kept_of_source(tx: &Transaction<'_>, source: &str) -> Result<(bool, i64)> {
    Ok((
        store::document(tx, source)?.is_some(),
        store::agreement_counts(tx, source)?.0,
    ))
}

fn summary(registration: &Registration) -> Value {
    json!({
        "id": registration.id,
        "name": registration.name,
        "source": registration.source,
        "key_id": registration.key_id,
    })
}

/// What deleting a registration removes and what outlives it, read in one snapshot.
pub struct Deletion {
    pub connector: Value,
    /// What the registration holds as its source's current one; nothing where another holds it.
    pub held: Option<super::inbound::Held>,
    pub runs: i64,
    pub state_kept: bool,
    pub agreements_kept: i64,
    digest: String,
}

impl Deletion {
    /// The registration without its heartbeat or hold, whether it is current, and what that
    /// removes. Runs and handled deliveries are left out: a running connector adds them.
    pub fn digest(&self) -> &str {
        &self.digest
    }
}

/// The registration as deleting it would find it, refused as `DELETE /connectors/{id}` refuses.
pub(crate) fn deletion(tx: &Transaction<'_>, caller: &Caller, id: &str) -> Result<Deletion> {
    let registration = find(tx, id)?;
    caller.require_connector_key_or_manager(&registration.key_id)?;
    let held = super::inbound::held_by(tx, &registration)?;
    let mut fingerprint = Fingerprint::new("connector-delete");
    fingerprint
        .text(&registration.id)
        .text(&registration.key_id)
        .text(&registration.source)
        .text(&registration.name)
        .maybe(registration.description.as_deref())
        .text(&registration.registered_at)
        .number(registration.read_only_types.len() as i64);
    for type_id in &registration.read_only_types {
        fingerprint.text(type_id);
    }
    fingerprint.flag(held.is_some());
    if let Some(held) = &held {
        held.bind(&mut fingerprint);
    }
    let mut connector = summary(&registration);
    connector["description"] = registration.description.clone().into();
    connector["read_only_types"] = registration.read_only_types.clone().into();
    Ok(Deletion {
        connector,
        runs: store::run_count(tx, &registration.id)?,
        state_kept: store::document(tx, &registration.source)?.is_some(),
        agreements_kept: store::agreement_counts(tx, &registration.source)?.0,
        held,
        digest: fingerprint.finish(),
    })
}

pub async fn heartbeat(app: &App, caller: &Caller, id: String) -> Result<Value> {
    app.write(caller, "connector.heartbeat", move |unit| {
        let registration = find(unit.tx(), &id)?;
        unit.caller
            .require_own_connector_key(&registration.key_id)?;
        store::heartbeat(unit.tx(), &id, &unit.at)?;
        Ok(json!({ "last_heartbeat_at": unit.at }))
    })
    .await
}

pub async fn report_run(app: &App, caller: &Caller, id: String, run: Run) -> Result<Value> {
    app.write(caller, "connector.run", move |unit| {
        let registration = find(unit.tx(), &id)?;
        unit.caller
            .require_own_connector_key(&registration.key_id)?;
        let times = run.checked()?;
        let report = store::Run {
            seq: 0,
            id: uuid::Uuid::now_v7().to_string(),
            connector_id: id,
            outcome: if run.succeeded { "succeeded" } else { "failed" }.to_string(),
            started_at: times.started_at,
            finished_at: times.finished_at,
            summary: run.summary,
            error: run.error,
            reported_at: unit.at.clone(),
        };
        store::insert_run(unit.tx(), RUNS_KEPT, &report)?;
        if let Some(acted_on) = &times.run_requested_at {
            super::connector_control::run_reported(unit.tx(), &registration.source, acted_on)?;
        }
        Ok(run_json(&report))
    })
    .await
}

/// Where a listing of runs or agreements continues from, read before anything is looked up.
pub struct Window {
    scope: String,
    pub(crate) limit: i64,
    pub(crate) after: Option<(String, String)>,
}

impl Window {
    pub fn open(app: &App, scope: String, limit: i64, cursor: Option<&str>) -> Result<Window> {
        let after = cursor
            .map(|cursor| app.cursor_secret.open_at(&scope, cursor))
            .transpose()?;
        Ok(Window {
            scope,
            limit,
            after,
        })
    }

    pub(crate) fn next(
        &self,
        secret: &super::query::Secret,
        key: &str,
        id: &str,
    ) -> Result<String> {
        secret.issue_at(&self.scope, key, id)
    }
}

pub async fn runs(app: &App, caller: &Caller, id: String, window: Window) -> Result<Value> {
    let secret = app.cursor_secret.clone();
    reading(app, caller, move |tx, caller, _| {
        let registration = find(tx, &id)?;
        if !caller.sees_connector(&registration.key_id) {
            return Err(not_found());
        }
        let after = match &window.after {
            Some((reported, seq)) => Some((
                reported.as_str(),
                seq.parse::<i64>().map_err(|_| bad_cursor())?,
            )),
            None => None,
        };
        let mut page = store::runs_page(tx, &id, after, window.limit + 1)?;
        let more = page.len() as i64 > window.limit;
        page.truncate(usize::try_from(window.limit).unwrap_or(usize::MAX));
        let next = match page.last().filter(|_| more) {
            Some(last) => Some(window.next(&secret, &last.reported_at, &last.seq.to_string())?),
            None => None,
        };
        let data: Vec<Value> = page.iter().map(run_json).collect();
        Ok(json!({ "data": data, "next_cursor": next }))
    })
    .await
}

fn document_json(held: Option<store::Document>) -> Value {
    match held {
        Some(held) => json!({
            "problems": held.problems,
            "state": held.state,
            "updated_at": held.updated_at,
        }),
        None => json!({ "problems": {}, "state": {}, "updated_at": null }),
    }
}

pub async fn state(app: &App, caller: &Caller, id: String) -> Result<Value> {
    reading(app, caller, move |tx, caller, _| {
        let registration = find(tx, &id)?;
        caller.require_own_connector_key(&registration.key_id)?;
        let held = store::document(tx, &registration.source)?;
        Ok(document_json(held))
    })
    .await
}

fn fence(tx: &Transaction<'_>, id: &str, process: &str, at: &str) -> Result<()> {
    match store::hold(tx, id)? {
        Some(hold) if hold.stands_at(at)? => {
            if hold.process == process {
                Ok(())
            } else {
                Err(held(Some(&hold.expires_at)))
            }
        }
        _ => Err(held(None)),
    }
}

fn printed(object: &Map<String, Value>) -> Result<String> {
    serde_json::to_string(object).map_err(|_| Refusal::internal("a document did not print"))
}

pub async fn replace_state(
    app: &App,
    caller: &Caller,
    id: String,
    request: Replace,
) -> Result<Value> {
    app.faults.hold(HOLD_CONNECTOR_WRITE, None).await;
    app.write(caller, "connector.state.write", move |unit| {
        let tx = unit.tx();
        let registration = find(tx, &id)?;
        unit.caller
            .require_own_connector_key(&registration.key_id)?;
        request.checked()?;
        fence(tx, &id, &request.process, &unit.at)?;
        let problems = match request.problems {
            Some(problems) => problems,
            None => store::problems(tx, &registration.source)?,
        };
        store::put_document(
            tx,
            &registration.source,
            &printed(&request.state)?,
            &printed(&problems)?,
            &unit.at,
        )?;
        Ok(json!({
            "problems": problems,
            "state": request.state,
            "updated_at": unit.at,
        }))
    })
    .await
}

pub async fn clear_state(app: &App, caller: &Caller, id: String) -> Result<()> {
    app.write(caller, STATE_CLEARED, move |unit| {
        clear_in(unit, &id).map(|_| ())
    })
    .await
}

/// Clears the source's state and agreements in the caller's write, and answers how many
/// agreements went.
pub(crate) fn clear_in(unit: &Unit<'_, '_>, id: &str) -> Result<usize> {
    let tx = unit.tx();
    let registration = find(tx, id)?;
    unit.caller
        .require_connector_key_or_manager(&registration.key_id)?;
    let state = store::clear_document(tx, &registration.source)?;
    let agreements = store::clear_agreements(tx, &registration.source)?;
    unit.audit(
        "connector",
        id,
        Some(json!({
            "source": registration.source,
            "state": state,
            "agreements": agreements,
        })),
    )?;
    Ok(agreements)
}

/// What clearing a connector's state removes, read in one snapshot.
pub struct Clearing {
    pub connector: Value,
    pub state: bool,
    pub problems: usize,
    pub agreements: i64,
    pub waiting: i64,
    digest: String,
}

impl Clearing {
    /// The state, its problems and every agreement, as stored, without the times they were written.
    pub fn digest(&self) -> &str {
        &self.digest
    }
}

/// The source's state as clearing it would find it, refused as `DELETE /connectors/{id}/state`
/// refuses.
pub(crate) fn clearing(tx: &Transaction<'_>, caller: &Caller, id: &str) -> Result<Clearing> {
    let registration = find(tx, id)?;
    caller.require_connector_key_or_manager(&registration.key_id)?;
    let document = store::document(tx, &registration.source)?;
    let mut fingerprint = Fingerprint::new("connector-state-clear");
    fingerprint
        .text(&registration.id)
        .text(&registration.source);
    match &document {
        Some(held) => {
            fingerprint
                .flag(true)
                .text(&printed(&held.state)?)
                .text(&printed(&held.problems)?);
        }
        None => {
            fingerprint.flag(false);
        }
    }
    store::bind_agreements(tx, &registration.source, &mut fingerprint)?;
    let (agreements, waiting) = store::agreement_counts(tx, &registration.source)?;
    Ok(Clearing {
        connector: summary(&registration),
        state: document.is_some(),
        problems: document.as_ref().map_or(0, |held| held.problems.len()),
        agreements,
        waiting,
        digest: fingerprint.finish(),
    })
}

pub async fn take_hold(app: &App, caller: &Caller, id: String, request: Take) -> Result<Value> {
    let window = app.settings.start.tuning.connector_hold;
    app.write(caller, "connector.hold", move |unit| {
        let tx = unit.tx();
        let registration = find(tx, &id)?;
        unit.caller
            .require_own_connector_key(&registration.key_id)?;
        request.checked()?;
        let live = match store::hold(tx, &id)? {
            Some(hold) if hold.stands_at(&unit.at)? => Some(hold),
            _ => None,
        };
        if let Some(other) = live.as_ref().filter(|hold| hold.process != request.process) {
            return Err(held(Some(&other.expires_at)));
        }
        let expires_at = after(&unit.at, window)?;
        store::put_hold(tx, &id, &request.process, &expires_at)?;
        Ok(json!({
            "expires_at": expires_at,
            "ttl_seconds": window.as_millis().div_ceil(1000) as u64,
            "renewed": live.is_some(),
        }))
    })
    .await
}

pub async fn release_hold(app: &App, caller: &Caller, id: String, process: String) -> Result<()> {
    app.write(caller, "connector.release", move |unit| {
        let registration = find(unit.tx(), &id)?;
        unit.caller
            .require_own_connector_key(&registration.key_id)?;
        store::drop_hold(unit.tx(), &id, &process)
    })
    .await
}

fn agreement_json(agreement: &store::Agreement) -> Value {
    json!({
        "item_id": agreement.item_id,
        "waiting": agreement.waiting,
        "record": agreement.record,
        "updated_at": agreement.updated_at,
    })
}

/// Whether the caller holds an agreement on the stored row, through its type map or its mapping.
fn readable(tx: &Transaction<'_>, caller: &Caller, item_id: &str) -> Result<bool> {
    Ok(items::type_and_source_of(tx, item_id)?
        .is_some_and(|(type_id, source)| caller.may_hold_agreement(&type_id, &source)))
}

pub async fn write_agreements(
    app: &App,
    caller: &Caller,
    id: String,
    request: Batch,
) -> Result<Value> {
    app.faults.hold(HOLD_CONNECTOR_WRITE, None).await;
    app.write(caller, "connector.agreements.write", move |unit| {
        let tx = unit.tx();
        let registration = find(tx, &id)?;
        unit.caller
            .require_own_connector_key(&registration.key_id)?;
        request.checked()?;
        fence(tx, &id, &request.process, &unit.at)?;
        let (mut written, mut cleared) = (0, 0);
        let (mut skipped_set, mut skipped_clear) = (Vec::new(), Vec::new());
        for row in &request.set {
            if !readable(tx, &unit.caller, &row.item_id)? {
                skipped_set.push(row.item_id.clone());
                continue;
            }
            store::put_agreement(
                tx,
                &registration.source,
                &row.item_id,
                row.waiting,
                &printed(&row.record)?,
                &unit.at,
            )?;
            written += 1;
        }
        for item_id in &request.clear {
            if !readable(tx, &unit.caller, item_id)? {
                skipped_clear.push(item_id.clone());
                continue;
            }
            cleared += store::drop_agreement(tx, &registration.source, item_id)?;
        }
        skipped_set.extend(skipped_clear);
        Ok(json!({ "written": written, "cleared": cleared, "skipped": skipped_set }))
    })
    .await
}

pub async fn lookup_agreements(
    app: &App,
    caller: &Caller,
    id: String,
    request: Lookup,
) -> Result<Value> {
    reading(app, caller, move |tx, caller, _| {
        let registration = find(tx, &id)?;
        caller.require_own_connector_key(&registration.key_id)?;
        request.checked()?;
        let mut named = HashSet::new();
        let mut data = Vec::new();
        for item_id in request
            .item_ids
            .iter()
            .filter(|id| named.insert(id.as_str()))
        {
            if !readable(tx, caller, item_id)? {
                continue;
            }
            if let Some(agreement) = store::agreement_of(tx, &registration.source, item_id)? {
                data.push(agreement_json(&agreement));
            }
        }
        Ok(json!({ "data": data }))
    })
    .await
}

pub async fn list_agreements(
    app: &App,
    caller: &Caller,
    id: String,
    waiting: Option<bool>,
    window: Window,
) -> Result<Value> {
    let secret = app.cursor_secret.clone();
    reading(app, caller, move |tx, caller, _| {
        let registration = find(tx, &id)?;
        caller.require_own_connector_key(&registration.key_id)?;
        let after = window
            .after
            .as_ref()
            .map(|(updated, item)| (updated.as_str(), item.as_str()));
        let mut page =
            store::agreements_page(tx, &registration.source, waiting, after, window.limit + 1)?;
        let more = page.len() as i64 > window.limit;
        page.truncate(usize::try_from(window.limit).unwrap_or(usize::MAX));
        let next = match page.last().filter(|_| more) {
            Some(last) => Some(window.next(&secret, &last.updated_at, &last.item_id)?),
            None => None,
        };
        let mut data = Vec::new();
        for agreement in &page {
            if readable(tx, caller, &agreement.item_id)? {
                data.push(agreement_json(agreement));
            }
        }
        Ok(json!({ "data": data, "next_cursor": next }))
    })
    .await
}

/// What an archive carries of connectors: each source's state document and every agreement.
#[derive(Default)]
pub struct Archived {
    pub states: Vec<(String, serde_json::Map<String, serde_json::Value>)>,
    pub agreements: Vec<(String, store::Agreement)>,
}

pub fn archived(tx: &rusqlite::Transaction<'_>) -> super::refusal::Result<Archived> {
    Ok(Archived {
        states: store::documents(tx)?,
        agreements: store::every_agreement(tx)?,
    })
}

/// Stores an archived state document where the instance holds none for the source.
pub fn restore_state(
    tx: &rusqlite::Transaction<'_>,
    source: &str,
    state: &serde_json::Map<String, serde_json::Value>,
    at: &str,
) -> super::refusal::Result<bool> {
    if store::document(tx, source)?.is_some() {
        return Ok(false);
    }
    let state = serde_json::Value::Object(state.clone()).to_string();
    store::put_document(tx, source, &state, "{}", at)?;
    Ok(true)
}

/// Stores an archived agreement where the instance holds the item and no agreement for it.
pub fn restore_agreement(
    tx: &rusqlite::Transaction<'_>,
    source: &str,
    item_id: &str,
    waiting: bool,
    record: &serde_json::Map<String, serde_json::Value>,
    at: &str,
) -> super::refusal::Result<bool> {
    if super::items::type_of(tx, item_id)?.is_none()
        || store::agreement_of(tx, source, item_id)?.is_some()
    {
        return Ok(false);
    }
    let record = serde_json::Value::Object(record.clone()).to_string();
    store::put_agreement(tx, source, item_id, waiting, &record, at)?;
    Ok(true)
}
