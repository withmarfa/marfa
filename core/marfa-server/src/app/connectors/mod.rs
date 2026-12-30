mod purged_links;
pub mod read_only;
mod request;
mod store;

use std::collections::{BTreeSet, HashSet};
use std::time::Duration;

use rusqlite::Transaction;
use serde_json::{Map, Value, json};

use super::App;
use super::access::{Caller, Permission};
use super::answers::Listing;
use super::faults::HOLD_CONNECTOR_WRITE;
use super::fingerprint::Fingerprint;
use super::housekeeping;
use super::items::{self, Reader};
use super::query::bad_cursor;
use super::refusal::{Code, Refusal, Result};
use super::unit::Unit;
use crate::app::clock::{BEHIND_MS, Stamp};
pub use purged_links::PurgedLink;
pub use read_only::{ReadOnly, Registry};
pub use request::{Batch, Lookup, Register, Replace, Run, Take, link, released};
pub(crate) use request::{Fields, Stray, invalid, missing, required, text};
pub(crate) use store::{Registration, RestoreEnd, agreements_on};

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
    store::kept_for(tx, source)
}

pub(crate) fn sources(tx: &Transaction<'_>) -> Result<BTreeSet<String>> {
    let mut held = store::keeping(tx)?;
    held.extend(store::registered(tx)?);
    Ok(held)
}

pub(crate) fn keep_purged_links(unit: &Unit<'_, '_>, item_id: &str) -> Result<()> {
    let caller = &unit.caller;
    let purged_by = caller.is_plugin_connector().then(|| caller.own_source());
    purged_links::keep(unit.tx(), item_id, purged_by, &unit.at)
}

pub(crate) fn drop_purged_links(tx: &Transaction<'_>, item_id: &str) -> Result<()> {
    purged_links::drop_item(tx, item_id)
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

fn problems(tx: &Transaction<'_>, registration: &Registration) -> Result<Map<String, Value>> {
    let mut problems = super::connector_hosts::type_problems(tx, &registration.key_id)?;
    problems.extend(store::problems(tx, &registration.source)?);
    Ok(problems)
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
        "problems": problems(tx, registration)?,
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
        let declared = store::Declared {
            key_id: &key.id,
            name: &request.name,
            description: request.description.as_deref(),
            read_only_types: &request.read_only_types,
            at: &unit.at,
        };
        // A source is one live key's at a time (`api_keys_held_source`), so a registration under
        // another key is an ended key's.
        let (id, created) = match store::of_source(tx, &key.source)? {
            Some(standing) => {
                store::replace(tx, &standing.id, &declared)?;
                if standing.key_id != key.id {
                    store::clear_hold(tx, &standing.id)?;
                    super::connector_control::expect_from(tx, &key.source, &unit.at)?;
                }
                (standing.id, false)
            }
            None => {
                let id = uuid::Uuid::now_v7().to_string();
                store::insert(tx, &id, &key.source, &declared)?;
                super::inbound::bind(tx, &key.source, &id)?;
                (id, true)
            }
        };
        unit.audit(
            "connector",
            &id,
            Some(json!({ "name": request.name, "created": created })),
        )?;
        let registration = find(tx, &id)?;
        Ok((created, registration_json(tx, &registration, &unit.at)?))
    })
    .await
}

pub struct Connectors;

impl Listing for Connectors {
    type Named = String;

    fn named(&self, read: &Reader<'_, '_>) -> Result<Vec<String>> {
        store::ids_newest_first(read.tx)
    }

    fn record(&self, read: &Reader<'_, '_>, id: &String) -> Result<Option<Value>> {
        store::by_id(read.tx, id)?
            .filter(|registration| read.caller.sees_connector(&registration.key_id))
            .map(|registration| registration_json(read.tx, &registration, &read.at))
            .transpose()
    }
}

pub enum Reason {
    Failed(Option<String>),
    Problems(Vec<String>),
    Quiet,
    NotStarted { host: String },
}

pub struct Concern {
    pub reference: String,
    pub name: String,
    pub reasons: Vec<Reason>,
}

pub fn concerns(tx: &Transaction<'_>, at: &str) -> Result<Vec<Concern>> {
    let now = Stamp::read(at)?;
    // Setting a clock right moves it back by seconds, and word that came just before then still counts.
    let ahead = now.plus_ms(BEHIND_MS)?;
    let silent = |heard: &[Option<Stamp>]| {
        heard
            .iter()
            .flatten()
            .filter(|at| **at <= ahead)
            .max()
            .is_none_or(|latest| now.ms() - latest.ms() > housekeeping::DAY_MS)
    };
    let mut found = Vec::new();
    for expected in super::connector_control::expected(tx)? {
        let Some(registration) = store::of_source(tx, &expected.source)? else {
            if !expected.paused && silent(&[expected.from]) {
                found.push(Concern {
                    reference: expected.plugin.clone(),
                    name: expected.plugin,
                    reasons: vec![Reason::NotStarted {
                        host: expected.host,
                    }],
                });
            }
            continue;
        };
        let mut reasons = Vec::new();
        if let Some(run) =
            store::last_run(tx, &registration.id)?.filter(|run| run.outcome == "failed")
        {
            reasons.push(Reason::Failed(run.error));
        }
        let problems: Vec<String> = problems(tx, &registration)?
            .into_iter()
            .map(|(key, said)| problem_named(&registration.source, key, &said))
            .collect();
        if !problems.is_empty() {
            reasons.push(Reason::Problems(problems));
        }
        let reported = store::last_reported_by(tx, &registration.id, ahead)?;
        let read = |at: Option<&str>| at.map(Stamp::read).transpose();
        let heard = [
            expected.from,
            read(Some(&registration.registered_at))?,
            read(registration.last_heartbeat_at.as_deref())?,
            read(reported.as_deref())?,
        ];
        if !expected.paused && silent(&heard) {
            reasons.push(Reason::Quiet);
        }
        if !reasons.is_empty() {
            found.push(Concern {
                reference: registration.id,
                name: registration.name,
                reasons,
            });
        }
    }
    Ok(found)
}

fn problem_named(source: &str, key: String, said: &Value) -> String {
    let Some(said) = said.as_str() else {
        tracing::warn!(
            source,
            problem = %key,
            "A connector's stored problem does not read as text"
        );
        return key;
    };
    if !said.chars().any(char::is_alphanumeric) {
        return key;
    }
    said.split_whitespace().collect::<Vec<_>>().join(" ")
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

pub(crate) fn remove_in(unit: &Unit<'_, '_>, id: &str) -> Result<i64> {
    let registration = find(unit.tx(), id)?;
    unit.caller
        .require_connector_key_or_manager(&registration.key_id)?;
    let runs = store::run_count(unit.tx(), id)?;
    store::delete(unit.tx(), id)?;
    super::connector_control::expect_from(unit.tx(), &registration.source, &unit.at)?;
    unit.audit("connector", id, Some(json!({ "name": registration.name })))?;
    Ok(runs)
}

pub(crate) fn remove_of_source(unit: &Unit<'_, '_>, source: &str) -> Result<Option<String>> {
    let Some(registration) = store::of_source(unit.tx(), source)? else {
        return Ok(None);
    };
    store::delete(unit.tx(), &registration.id)?;
    unit.audit_also(
        DELETED,
        "connector",
        &registration.id,
        Some(json!({ "name": registration.name })),
    )?;
    Ok(Some(registration.id))
}

pub(crate) fn registration_of_key(tx: &Transaction<'_>, key_id: &str) -> Result<Option<String>> {
    Ok(store::by_key(tx, key_id)?.map(|registration| registration.id))
}

pub struct Kept {
    pub state: bool,
    pub agreements: i64,
    pub purged_links: i64,
}

impl Kept {
    pub fn of(tx: &Transaction<'_>, source: &str) -> Result<Kept> {
        Ok(Kept {
            state: store::holds_document(tx, source)?,
            agreements: store::agreement_counts(tx, source)?.0,
            purged_links: purged_links::count(tx, source)?,
        })
    }

    fn is_empty(&self) -> bool {
        !self.state && self.agreements == 0 && self.purged_links == 0
    }

    pub fn json(&self, source: &str) -> Value {
        json!({
            "source": source,
            "state": self.state,
            "agreements": self.agreements,
            "purged_links": self.purged_links,
        })
    }

    fn listed(&self, tx: &Transaction<'_>, source: &str) -> Result<Value> {
        let mut listed = self.json(source);
        listed["plugin"] = super::connector_hosts::plugin_holding(tx, source)?.into();
        Ok(listed)
    }
}

pub struct KeptSources;

impl Listing for KeptSources {
    type Named = String;

    fn named(&self, read: &Reader<'_, '_>) -> Result<Vec<String>> {
        read.caller.require(Permission::ConnectorsManage)?;
        Ok(store::keeping(read.tx)?.into_iter().collect())
    }

    fn record(&self, read: &Reader<'_, '_>, source: &String) -> Result<Option<Value>> {
        if store::of_source(read.tx, source)?.is_some() {
            return Ok(None);
        }
        let kept = Kept::of(read.tx, source)?;
        if kept.is_empty() {
            return Ok(None);
        }
        kept.listed(read.tx, source).map(Some)
    }
}

pub async fn clear_kept(app: &App, caller: &Caller, source: String) -> Result<Value> {
    app.faults.hold(HOLD_CONNECTOR_WRITE, None).await;
    app.write(caller, STATE_CLEARED, move |unit| {
        unit.caller.require(Permission::ConnectorsManage)?;
        super::sources::check_code(&source)?;
        if let Some(registration) = store::of_source(unit.tx(), &source)? {
            return Err(source_registered(&registration));
        }
        let cleared = clear_source(unit, &source)?;
        if cleared.is_empty() {
            return Err(Refusal::new(
                Code::SourceNotFound,
                "No connector's state, agreements or purged links are kept for this source.",
            ));
        }
        unit.audit("source", &source, Some(cleared.json(&source)))?;
        cleared.listed(unit.tx(), &source)
    })
    .await
}

fn source_registered(registration: &Registration) -> Refusal {
    Refusal::new(
        Code::ConnectorSourceHeld,
        format!(
            "Connector {} is registered for this source. Clear its state with DELETE /connectors/{}/state.",
            registration.id, registration.id
        ),
    )
    .with_detail("source", registration.source.as_str())
    .with_detail("connector_id", registration.id.as_str())
}

fn clear_source(unit: &Unit<'_, '_>, source: &str) -> Result<Kept> {
    let tx = unit.tx();
    Ok(Kept {
        state: store::clear_document(tx, source)?,
        agreements: store::clear_agreements(tx, source)? as i64,
        purged_links: purged_links::drop_source(tx, source)? as i64,
    })
}

fn summary(registration: &Registration) -> Value {
    json!({
        "id": registration.id,
        "name": registration.name,
        "source": registration.source,
        "key_id": registration.key_id,
    })
}

pub struct Deletion {
    pub connector: Value,
    pub held: super::inbound::Held,
    pub runs: i64,
    pub stays: Kept,
    digest: String,
}

impl Deletion {
    pub fn digest(&self) -> &str {
        &self.digest
    }
}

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
    held.bind(&mut fingerprint);
    let mut connector = summary(&registration);
    connector["description"] = registration.description.clone().into();
    connector["read_only_types"] = registration.read_only_types.clone().into();
    Ok(Deletion {
        connector,
        runs: store::run_count(tx, &registration.id)?,
        stays: Kept::of(tx, &registration.source)?,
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
            Some((_, seq)) => Some(seq.parse().map_err(|_| bad_cursor())?),
            None => None,
        };
        let mut page = store::runs_page(tx, &id, after, window.limit + 1)?;
        let more = page.len() as i64 > window.limit;
        page.truncate(usize::try_from(window.limit).unwrap_or(usize::MAX));
        let next = match page.last().filter(|_| more) {
            Some(last) => Some(window.next(&secret, "", &last.seq.to_string())?),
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
            "restored_at": held.restored.as_ref().map(|end| &end.at),
            "restored_event_id": held.restored.as_ref().map(|end| end.event_id.to_string()),
        }),
        None => json!({
            "problems": {},
            "state": {},
            "updated_at": null,
            "restored_at": null,
            "restored_event_id": null,
        }),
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
        let restored = store::put_document(
            tx,
            &registration.source,
            &printed(&request.state)?,
            &printed(&problems)?,
            &unit.at,
        )?;
        Ok(document_json(Some(store::Document {
            problems,
            state: request.state,
            updated_at: unit.at.clone(),
            restored,
        })))
    })
    .await
}

pub async fn clear_state(app: &App, caller: &Caller, id: String) -> Result<()> {
    app.write(caller, STATE_CLEARED, move |unit| {
        clear_in(unit, &id).map(|_| ())
    })
    .await
}

pub(crate) fn clear_in(unit: &Unit<'_, '_>, id: &str) -> Result<i64> {
    let registration = find(unit.tx(), id)?;
    unit.caller
        .require_connector_key_or_manager(&registration.key_id)?;
    let cleared = clear_source(unit, &registration.source)?;
    unit.audit("connector", id, Some(cleared.json(&registration.source)))?;
    Ok(cleared.agreements)
}

pub struct Clearing {
    pub connector: Value,
    pub state: bool,
    pub problems: usize,
    pub agreements: i64,
    pub waiting: i64,
    pub purged_links: i64,
    digest: String,
}

impl Clearing {
    pub fn digest(&self) -> &str {
        &self.digest
    }
}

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
    let purged_links = purged_links::bind(tx, &registration.source, &mut fingerprint)?;
    let (agreements, waiting) = store::agreement_counts(tx, &registration.source)?;
    Ok(Clearing {
        connector: summary(&registration),
        state: document.is_some(),
        problems: document.as_ref().map_or(0, |held| held.problems.len()),
        agreements,
        waiting,
        purged_links,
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
        "link": agreement.link,
        "updated_at": agreement.updated_at,
    })
}

fn readable(tx: &Transaction<'_>, caller: &Caller, item_id: &str) -> Result<bool> {
    Ok(items::type_and_source_of(tx, item_id)?
        .is_some_and(|(type_id, source)| caller.may_read_item(&type_id, &source)))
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
                row.link.as_deref(),
                &unit.at,
            )?;
            written += 1;
        }
        for item_id in &request.clear {
            if readable(tx, &unit.caller, item_id)? {
                cleared += store::drop_agreement(tx, &registration.source, item_id)?;
                continue;
            }
            match purged_links::drop_one(tx, &registration.source, item_id)? {
                0 => skipped_clear.push(item_id.clone()),
                dropped => cleared += dropped,
            }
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
        let (mut data, mut purged) = (Vec::new(), Vec::new());
        for item_id in request
            .item_ids
            .iter()
            .filter(|id| named.insert(id.as_str()))
        {
            if readable(tx, caller, item_id)? {
                let held = store::agreement_of(tx, &registration.source, item_id)?;
                data.extend(held.as_ref().map(agreement_json));
                continue;
            }
            let kept = purged_links::of(tx, &registration.source, item_id)?;
            purged.extend(
                kept.filter(|kept| kept.restored_at.is_none())
                    .map(|kept| kept.json()),
            );
        }
        Ok(json!({ "data": data, "purged": purged }))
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

pub async fn list_purged_links(
    app: &App,
    caller: &Caller,
    id: String,
    window: Window,
) -> Result<Value> {
    let secret = app.cursor_secret.clone();
    reading(app, caller, move |tx, caller, _| {
        let registration = find(tx, &id)?;
        caller.require_own_connector_key(&registration.key_id)?;
        let after = window
            .after
            .as_ref()
            .map(|(purged, item)| (purged.as_str(), item.as_str()));
        let mut page = purged_links::page(tx, &registration.source, after, window.limit + 1)?;
        let more = page.len() as i64 > window.limit;
        page.truncate(usize::try_from(window.limit).unwrap_or(usize::MAX));
        let next = match page.last().filter(|_| more) {
            Some(last) => Some(window.next(&secret, &last.purged_at, &last.item_id)?),
            None => None,
        };
        let data: Vec<Value> = page.iter().map(PurgedLink::listed).collect();
        Ok(json!({ "data": data, "next_cursor": next }))
    })
    .await
}

#[derive(Default)]
pub struct Archived {
    pub states: Vec<(String, serde_json::Map<String, serde_json::Value>)>,
    pub agreements: Vec<(String, store::Agreement)>,
    pub purged_links: Vec<(String, PurgedLink)>,
}

pub fn archived(tx: &rusqlite::Transaction<'_>) -> super::refusal::Result<Archived> {
    Ok(Archived {
        states: store::documents(tx)?,
        agreements: store::every_agreement(tx)?,
        purged_links: purged_links::every(tx)?,
    })
}

pub fn holds_state(tx: &rusqlite::Transaction<'_>, source: &str) -> super::refusal::Result<bool> {
    store::holds_document(tx, source)
}

pub fn holds_agreement(
    tx: &rusqlite::Transaction<'_>,
    source: &str,
    item_id: &str,
) -> super::refusal::Result<bool> {
    Ok(store::agreement_of(tx, source, item_id)?.is_some())
}

pub fn restore_state(
    tx: &rusqlite::Transaction<'_>,
    source: &str,
    state: &serde_json::Map<String, serde_json::Value>,
    end: &RestoreEnd,
) -> super::refusal::Result<bool> {
    store::restore_document(tx, source, &printed(state)?, end)
}

pub fn restore_agreement(
    tx: &rusqlite::Transaction<'_>,
    source: &str,
    item_id: &str,
    waiting: bool,
    record: &serde_json::Map<String, serde_json::Value>,
    link: Option<&str>,
    at: &str,
) -> super::refusal::Result<bool> {
    if super::items::type_of(tx, item_id)?.is_none() || holds_agreement(tx, source, item_id)? {
        return Ok(false);
    }
    let record = serde_json::Value::Object(record.clone()).to_string();
    store::put_agreement(tx, source, item_id, waiting, &record, link, at)?;
    Ok(true)
}

pub fn holds_purged_link(
    tx: &rusqlite::Transaction<'_>,
    source: &str,
    item_id: &str,
) -> super::refusal::Result<bool> {
    Ok(purged_links::of(tx, source, item_id)?.is_some())
}

pub fn restore_purged_link(
    tx: &rusqlite::Transaction<'_>,
    source: &str,
    held: &PurgedLink,
    at: &str,
) -> super::refusal::Result<bool> {
    purged_links::restore(tx, source, held, at)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::problem_named;

    #[test]
    fn a_problem_with_no_words_or_no_text_is_named_by_its_key() {
        let named = |said| problem_named("s", "quota".to_string(), &said);
        assert_eq!(named(json!("Feed\n  unavailable")), "Feed unavailable");
        for nothing in [json!(""), json!("  "), json!("."), json!("?!"), json!(7)] {
            assert_eq!(named(nothing), "quota");
        }
    }
}
