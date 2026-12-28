//! `Idempotency-Key`: the claim commits before the write and completes with it.

mod expiry;

use std::sync::{Arc, Mutex, PoisonError};

use http::StatusCode;
use rusqlite::{OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::App;
use super::access::{Caller, Level, Permission};
use super::catalog::Snapshot;
use super::connectors::{ReadOnly, read_only};
use super::item_links::Links;
use super::query::VIEW_TYPE;
use super::refusal::{Code, Refusal, Result};
use super::unit::Unit;
use super::{edges, items};
use crate::app::clock::Stamp;
use crate::db::Write;

pub use expiry::{UNREAD, expire};

pub const MAX_KEY_CHARACTERS: usize = 255;
const MAX_KEPT_BYTES: usize = 1_048_576;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "need", rename_all = "snake_case")]
pub enum Need {
    // The first request came from this refresh chain, and a replay from another chain of the app is refused.
    Chain {
        id: String,
    },
    Reach,
    Purge,
    PurgeUnder {
        source: String,
    },
    ItemRef {
        id: String,
    },
    View {
        id: String,
    },
    Item {
        id: String,
        type_id: String,
        write: bool,
        // Judges a replay after the item is gone, as `items/source-fixed` keeps it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source: Option<String>,
    },
    Type {
        name: String,
        write: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        under: Option<String>,
    },
    Extension {
        namespace: String,
        write: bool,
    },
    Source {
        name: String,
        disclosed: bool,
        /// The write chose an unheld import source, which a replay admits for any key or app.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        import: bool,
    },
    Edge {
        name: String,
        write: bool,
    },
    CascadeTo {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        under: Option<String>,
    },
    EdgeSource {
        id: String,
        type_id: String,
    },
    BlockingEnd {
        id: String,
        type_id: String,
    },
    // A replay answers what is at `pointer`, a fingerprint or values, as null unless the key may still read it all.
    Discloses {
        pointer: String,
        items: Vec<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        every: bool,
    },
}

impl Need {
    /// Asked in this order, so that a repeat that may no longer read an item
    /// hears only that, before anything that would name its source.
    fn rank(&self) -> u8 {
        match self {
            Need::Chain { .. } | Need::Reach | Need::Purge | Need::PurgeUnder { .. } => 0,
            Need::ItemRef { .. } | Need::View { .. } | Need::EdgeSource { .. } => 1,
            Need::Item { .. } | Need::BlockingEnd { .. } => 2,
            Need::Type { .. } => 3,
            Need::Extension { .. } => 4,
            Need::Edge { .. } | Need::CascadeTo { .. } => 5,
            Need::Source { .. } => 6,
            Need::Discloses { .. } => 7,
        }
    }
}

/// Outlives a rolled-back attempt, so its needs are known when the refusal is kept.
#[derive(Clone, Debug)]
pub struct Claim {
    credential: String,
    key: String,
    created_at: String,
    needs: Arc<Mutex<Vec<Need>>>,
}

impl Claim {
    pub fn note(&self, need: Need) {
        let mut needs = self.needs.lock().unwrap_or_else(PoisonError::into_inner);
        if !needs.contains(&need) {
            needs.push(need);
        }
    }

    pub fn apart(&self) -> Claim {
        Claim {
            needs: Arc::default(),
            ..self.clone()
        }
    }

    pub fn keep(&self, apart: &Claim) {
        let needs = apart.needs.lock().unwrap_or_else(PoisonError::into_inner);
        for need in needs.iter() {
            self.note(need.clone());
        }
    }

    pub fn attempt(&self) -> String {
        format!("{}\0{}", self.credential, self.key)
    }

    fn requirements(&self) -> Result<String> {
        let needs = self.needs.lock().unwrap_or_else(PoisonError::into_inner);
        serde_json::to_string(&*needs)
            .map_err(|_| Refusal::internal("a request's requirements did not print"))
    }
}

#[derive(Debug)]
pub struct Kept {
    pub status: StatusCode,
    pub body: Vec<u8>,
}

#[derive(Debug)]
pub enum Entry {
    Fresh(Claim),
    Replay(Kept),
}

/// Neither the credential nor the contract is part of it: the record is
/// already the credential's, and keeps the contract apart.
pub fn fingerprint(method: &str, path: &str, query: &str, json: bool, body: &[u8]) -> String {
    let mut digest = Sha256::new();
    let head = format!(
        "{method}\n{path}\n{query}\n{}\n",
        if json { "json" } else { "other" }
    );
    digest.update(head.as_bytes());
    digest.update(body);
    hex::encode(digest.finalize())
}

struct Held {
    fingerprint: String,
    contract: u32,
    state: String,
    created_at: String,
    status: Option<i64>,
    body: Option<Vec<u8>>,
    requirements: String,
}

fn held(tx: &Transaction<'_>, credential: &str, key: &str) -> Result<Option<Held>> {
    Ok(tx
        .query_row(
            "SELECT fingerprint, contract, state, created_at, response_status, \
             response_body, requirements FROM idempotency_records \
             WHERE credential = ?1 AND idempotency_key = ?2",
            [credential, key],
            |row| {
                Ok(Held {
                    fingerprint: row.get(0)?,
                    contract: row.get(1)?,
                    state: row.get(2)?,
                    created_at: row.get(3)?,
                    status: row.get(4)?,
                    body: row.get(5)?,
                    requirements: row.get(6)?,
                })
            },
        )
        .optional()?)
}

fn elapsed_ms(from: &str, to: &str) -> Result<i64> {
    Ok(Stamp::read(to)?.ms() - Stamp::read(from)?.ms())
}

pub async fn enter(app: &App, caller: &Caller, key: &str, fingerprint: String) -> Result<Entry> {
    let credential = caller.credential_handle();
    let clock = app.clock.clone();
    let contract = app.contract();
    let (who, named) = (credential.clone(), key.to_string());
    // The claim confirms nothing by itself; the write that completes it syncs both.
    let taken = app
        .db
        .write(Write::own().unsynced(), move |tx| {
            let at = clock.stamp();
            let Some(record) = held(tx, &who, &named)? else {
                tx.execute(
                    "INSERT INTO idempotency_records (credential, idempotency_key, fingerprint, \
                     contract, state, created_at) VALUES (?1, ?2, ?3, ?4, 'in_flight', ?5)",
                    params![who, named, fingerprint, contract, at],
                )?;
                return Ok(Err(at));
            };
            if record.fingerprint != fingerprint {
                return Err(Refusal::new(
                    Code::IdempotencyKeyReused,
                    format!("Idempotency-Key \"{named}\" was already used for a different request"),
                ));
            }
            if record.state == "complete" {
                return Ok(Ok(record));
            }
            if elapsed_ms(&record.created_at, &at)? < marfa_rules::idempotency::CLAIM_MILLIS {
                return Err(Refusal::new(
                    Code::IdempotencyKeyInFlight,
                    format!(
                        "A request carrying Idempotency-Key \"{named}\" is still being processed"
                    ),
                ));
            }
            tx.execute(
                "UPDATE idempotency_records SET created_at = ?3, contract = ?5 \
                 WHERE credential = ?1 AND idempotency_key = ?2 AND created_at = ?4",
                params![who, named, at, record.created_at, contract],
            )?;
            Ok(Err(at))
        })
        .await?;
    match taken {
        Err(created_at) => Ok(Entry::Fresh(Claim {
            credential,
            key: key.to_string(),
            created_at,
            needs: Arc::default(),
        })),
        Ok(record) => replay(app, caller, key, record).await.map(Entry::Replay),
    }
}

fn kept_status(stored: Option<i64>) -> Result<StatusCode> {
    let stored = stored.ok_or_else(|| Refusal::internal("a kept answer has no status"))?;
    u16::try_from(stored)
        .ok()
        .filter(|status| (100..=599).contains(status))
        .and_then(|status| StatusCode::from_u16(status).ok())
        .ok_or_else(|| Refusal::internal("a kept answer's status is not an HTTP status"))
}

async fn replay(app: &App, caller: &Caller, key: &str, record: Held) -> Result<Kept> {
    let needs: Vec<Need> = serde_json::from_str(&record.requirements)
        .map_err(|_| Refusal::internal("a kept answer's requirements do not read"))?;
    let status = kept_status(record.status)?;
    let key = key.to_string();
    let caller = caller.clone();
    let clock = app.clock.clone();
    let marked = app.read_only_handle();
    let links = app.item_links();
    let contract = app.contract();
    app.db
        .read(move |tx| {
            let at = clock.stamp();
            let caller = caller.current(tx, &at)?;
            let (disclosed, needs): (Vec<Need>, Vec<Need>) = needs
                .into_iter()
                .partition(|need| matches!(need, Need::Discloses { .. }));
            authorize(tx, &caller, needs)?;
            if record.contract != contract {
                return Err(Refusal::new(
                    Code::IdempotencyContractChanged,
                    format!(
                        "The response to Idempotency-Key \"{key}\" was made under contract \
                         version {}, so it cannot be replayed under {contract}. The original \
                         request was not repeated.",
                        record.contract
                    ),
                )
                .with_detail("original_status", status.as_u16()));
            }
            let Some(body) = record.body else {
                return Err(Refusal::new(
                    Code::IdempotencyResultNotRetained,
                    format!(
                        "The response to Idempotency-Key \"{key}\" was too large to retain, so \
                         it cannot be replayed. The original request was not repeated."
                    ),
                )
                .with_detail("original_status", status.as_u16()));
            };
            let body = withheld(tx, &caller, &disclosed, body)?;
            Ok(Kept {
                status,
                body: with_current_read_only(
                    &read_only::current(&marked, tx, &at, Snapshot::Committed)?,
                    &links,
                    status.as_u16(),
                    body,
                )?,
            })
        })
        .await
}

fn withheld(
    tx: &Transaction<'_>,
    caller: &Caller,
    disclosed: &[Need],
    body: Vec<u8>,
) -> Result<Vec<u8>> {
    let mut gone = Vec::new();
    for need in disclosed {
        let Need::Discloses {
            pointer,
            items: covered,
            every,
        } = need
        else {
            continue;
        };
        let mut reads = !*every || caller.may_read_every_type();
        for id in covered {
            if !reads {
                break;
            }
            reads = items::type_and_source_of(tx, id)?
                .is_some_and(|(type_id, source)| caller.may_read_item(&type_id, &source));
        }
        if !reads {
            gone.push(pointer);
        }
    }
    if gone.is_empty() {
        return Ok(body);
    }
    let mut answer: Value = serde_json::from_slice(&body)
        .map_err(|_| Refusal::internal("a kept answer does not read"))?;
    for pointer in gone {
        match answer.pointer_mut(pointer) {
            Some(held) => *held = Value::Null,
            None => tracing::warn!(pointer, "a kept answer lacks a fingerprint it disclosed"),
        }
    }
    marfa_rules::number::to_vec(&answer)
        .map_err(|_| Refusal::internal("a kept answer did not print"))
}

fn may_not_read() -> Refusal {
    Refusal::new(Code::ItemNotFound, "Item not found")
}

fn edge_gone() -> Refusal {
    Refusal::new(Code::EdgeNotFound, "Edge not found")
}

pub(crate) fn authorize(tx: &Transaction<'_>, caller: &Caller, mut needs: Vec<Need>) -> Result<()> {
    needs.sort_by_key(Need::rank);
    for need in needs {
        match need {
            Need::Chain { id } => {
                if caller.chain_id() != Some(id.as_str()) {
                    return Err(Refusal::new(
                        Code::TransferNotFound,
                        "This app started a transfer under this Idempotency-Key with a token of another refresh chain, so nothing was started. Send the start with a new key.",
                    ));
                }
            }
            Need::Reach => caller.require_reach()?,
            Need::Purge => caller.require(Permission::ItemsPurge)?,
            Need::PurgeUnder { source } => caller.require_purge_under(&source)?,
            Need::ItemRef { id } => {
                let readable = items::type_and_source_of(tx, &id)?
                    .is_some_and(|(type_id, source)| caller.may_read_item(&type_id, &source));
                if !readable {
                    return Err(may_not_read());
                }
            }
            Need::View { id } => {
                let readable =
                    items::live_type_and_source_of(tx, &id)?.is_some_and(|(type_id, source)| {
                        type_id == VIEW_TYPE && caller.may_read_item(&type_id, &source)
                    });
                if !readable {
                    return Err(may_not_read());
                }
            }
            Need::Item {
                id,
                type_id,
                write,
                source: recorded,
            } => {
                let current = items::type_and_source_of(tx, &id)?;
                let source = current
                    .as_ref()
                    .map(|(_, source)| source.as_str())
                    .or(recorded.as_deref());
                let types = std::iter::once(&type_id).chain(current.iter().map(|(held, _)| held));
                let reads = |held: &str| match source {
                    Some(source) => caller.may_read_item(held, source),
                    None => caller.may_read_type(held),
                };
                if !types.clone().all(|held| reads(held)) {
                    return Err(may_not_read());
                }
                if write {
                    for held in types {
                        match source {
                            Some(source) => caller.require_item_type(held, source, Level::Write)?,
                            None => caller.require_type(held, Level::Write)?,
                        }
                    }
                }
            }
            Need::EdgeSource { id, type_id } => {
                let current = edges::from_type_and_source(tx, &id)?;
                let source = current.as_ref().map(|(_, source)| source.as_str());
                let types = std::iter::once(&type_id).chain(current.iter().map(|(held, _)| held));
                let reads = |held: &str| match source {
                    Some(source) => caller.may_read_item(held, source),
                    None => caller.may_read_type(held),
                };
                if !types.clone().all(|held| reads(held)) {
                    return Err(edge_gone());
                }
                for held in types {
                    match source {
                        Some(source) => caller.require_item_type(held, source, Level::Write)?,
                        None => caller.require_type(held, Level::Write)?,
                    }
                }
            }
            Need::BlockingEnd { id, type_id } => {
                let current = items::type_of(tx, &id)?;
                let types = std::iter::once(&type_id).chain(current.iter());
                if !types.clone().all(|held| caller.may_read_type(held)) {
                    return Err(edge_gone());
                }
            }
            Need::Type { name, write, under } => {
                let level = if write { Level::Write } else { Level::Read };
                match under {
                    Some(source) => caller.require_item_type(&name, &source, level)?,
                    None => caller.require_type(&name, level)?,
                }
            }
            Need::Extension { namespace, write } => {
                let level = if write { Level::Write } else { Level::Read };
                caller.require_extension(&namespace, level)?;
            }
            Need::Edge { name, write: true } => caller.require_edge(&name, Level::Write)?,
            Need::Edge { name, write: false } => {
                if caller.require_edge(&name, Level::Read).is_err() {
                    return Err(edge_gone());
                }
            }
            Need::CascadeTo { name, under } => match under {
                Some(source) => caller.require_taken_under(&name, &source)?,
                None => caller.require_taken(&name)?,
            },
            Need::Discloses { .. } => {}
            Need::Source {
                name,
                disclosed,
                import,
            } => {
                if caller.holds_source(&name) || (import && caller.names_imports()) {
                    continue;
                }
                let refusal = if disclosed {
                    Refusal::new(
                        Code::Forbidden,
                        format!("This credential may not write under the source \"{name}\"."),
                    )
                    .with_detail("source", name)
                } else {
                    Refusal::new(
                        Code::Forbidden,
                        "This credential may not write under the required source.",
                    )
                };
                return Err(refusal);
            }
        }
    }
    Ok(())
}

/// A kept answer's `read_only`, `web_url` and `app_url` are judged again at replay.
fn with_current_read_only(
    read_only: &ReadOnly,
    links: &Links,
    status: u16,
    body: Vec<u8>,
) -> Result<Vec<u8>> {
    if !(200..300).contains(&status) {
        return Ok(body);
    }
    let Ok(Value::Object(answer)) = serde_json::from_slice::<Value>(&body) else {
        return Ok(body);
    };
    let Some(item) = answer.get("item") else {
        return Ok(body);
    };
    let text = |name: &str| item.get(name).and_then(Value::as_str);
    let now = read_only.of(
        text("source").unwrap_or_default(),
        text("type").unwrap_or_default(),
        text("read_only_reason"),
    )?;
    Ok(stamp_links(read_only_set(body, now), links))
}

fn stamp_links(body: Vec<u8>, links: &Links) -> Vec<u8> {
    let Ok(mut value) = serde_json::from_slice::<Value>(&body) else {
        return body;
    };
    let mut changed = false;
    stamp_value(&mut value, links, &mut changed);
    if !changed {
        return body;
    }
    match marfa_rules::number::to_vec(&value) {
        Ok(printed) => printed,
        Err(_) => body,
    }
}

fn stamp_value(value: &mut Value, links: &Links, changed: &mut bool) {
    match value {
        Value::Array(items) => {
            for item in items {
                stamp_value(item, links, changed);
            }
        }
        Value::Object(map) => {
            let id = map.get("id").and_then(Value::as_str).map(str::to_string);
            let typed = map.get("type").and_then(Value::as_str).is_some();
            let full = map.get("properties").is_some_and(Value::is_object);
            let summary = map.contains_key("name")
                && map.contains_key("source")
                && !map.contains_key("properties");
            if let Some(id) = id.filter(|_| typed && (full || summary)) {
                let web_url = links.web_url(&id);
                let app_url = links.app_url(&id);
                if map.get("web_url").and_then(Value::as_str) != Some(web_url.as_str()) {
                    map.insert("web_url".into(), web_url.into());
                    *changed = true;
                }
                if map.get("app_url").and_then(Value::as_str) != Some(app_url.as_str()) {
                    map.insert("app_url".into(), app_url.into());
                    *changed = true;
                }
            }
            for (key, child) in map.iter_mut() {
                if full && key == "properties" {
                    continue;
                }
                stamp_value(child, links, changed);
            }
        }
        _ => {}
    }
}

/// Sets the first `read_only`, which is the item's: its own fields come before
/// its properties, and a quote cannot stand bare inside a JSON string.
fn read_only_set(body: Vec<u8>, now: bool) -> Vec<u8> {
    let (from, to): (&[u8], &[u8]) = if now {
        (b"\"read_only\":false", b"\"read_only\":true")
    } else {
        (b"\"read_only\":true", b"\"read_only\":false")
    };
    let first_any = body
        .windows(b"\"read_only\":".len())
        .position(|window| window == b"\"read_only\":");
    match first_any {
        Some(at) if body[at..].starts_with(from) => {
            let mut changed = Vec::with_capacity(body.len() + 1);
            changed.extend_from_slice(&body[..at]);
            changed.extend_from_slice(to);
            changed.extend_from_slice(&body[at + from.len()..]);
            changed
        }
        _ => body,
    }
}

fn disclosures(tx: &Transaction<'_>, claim: &Claim, body: &[u8]) -> Result<()> {
    if let Ok(answer) = serde_json::from_slice::<Value>(body) {
        visit(tx, claim, &answer)?;
    }
    Ok(())
}

fn visit(tx: &Transaction<'_>, claim: &Claim, value: &Value) -> Result<()> {
    let row = match value {
        Value::Array(entries) => {
            for entry in entries {
                visit(tx, claim, entry)?;
            }
            return Ok(());
        }
        Value::Object(row) => row,
        _ => return Ok(()),
    };
    if let (Some(id), Some(type_id), true) = (
        row.get("id").and_then(Value::as_str),
        row.get("type").and_then(Value::as_str),
        row.contains_key("properties"),
    ) {
        claim.note(Need::Item {
            id: id.to_string(),
            type_id: type_id.to_string(),
            write: false,
            source: row
                .get("source")
                .and_then(Value::as_str)
                .map(str::to_string),
        });
    }
    if let (Some(name), true, true) = (
        row.get("edge_type").and_then(Value::as_str),
        row.contains_key("from_id"),
        row.contains_key("to_id"),
    ) {
        claim.note(Need::Edge {
            name: name.to_string(),
            write: false,
        });
    }
    if let (Some(namespace), true, true) = (
        row.get("namespace").and_then(Value::as_str),
        row.contains_key("document"),
        row.contains_key("revision"),
    ) {
        claim.note(Need::Extension {
            namespace: namespace.to_string(),
            write: false,
        });
        return Ok(());
    }
    for (field, child) in row {
        match (field.as_str(), child) {
            ("properties", _) => continue,
            ("source", Value::String(source)) => disclose_source(claim, source),
            ("extensions", Value::Object(held)) => {
                for namespace in held.keys() {
                    claim.note(Need::Extension {
                        namespace: namespace.clone(),
                        write: false,
                    });
                }
                continue;
            }
            ("trashed_with", Value::String(with)) => {
                let marked = row.get("id").and_then(Value::as_str).unwrap_or_default();
                claim.note(match items::mark_type(tx, marked)? {
                    Some(type_id) => Need::Item {
                        id: with.clone(),
                        type_id,
                        write: false,
                        source: items::type_and_source_of(tx, with)?.map(|(_, source)| source),
                    },
                    None => Need::ItemRef { id: with.clone() },
                });
            }
            ("item_id" | "existing_id", Value::String(id)) => {
                claim.note(match items::type_and_source_of(tx, id)? {
                    Some((type_id, source)) => Need::Item {
                        id: id.clone(),
                        type_id,
                        write: false,
                        source: Some(source),
                    },
                    None => Need::ItemRef { id: id.clone() },
                });
            }
            _ => {}
        }
        visit(tx, claim, child)?;
    }
    Ok(())
}

fn disclose_source(claim: &Claim, source: &str) {
    let mut needs = claim.needs.lock().unwrap_or_else(PoisonError::into_inner);
    for need in needs.iter_mut() {
        if let Need::Source {
            name, disclosed, ..
        } = need
            && name == source
        {
            *disclosed = true;
        }
    }
}

fn record(
    tx: &Transaction<'_>,
    claim: &Claim,
    at: &str,
    status: u16,
    body: &[u8],
) -> Result<usize> {
    disclosures(tx, claim, body)?;
    let kept = (body.len() <= MAX_KEPT_BYTES).then_some(body);
    Ok(tx.execute(
        "UPDATE idempotency_records SET state = 'complete', completed_at = ?4, \
         response_status = ?5, response_body = ?6, requirements = ?7 \
         WHERE credential = ?1 AND idempotency_key = ?2 AND created_at = ?3 \
         AND state = 'in_flight'",
        params![
            claim.credential,
            claim.key,
            claim.created_at,
            at,
            status,
            kept,
            claim.requirements()?
        ],
    )?)
}

/// A claim taken over after its lease ran out refuses the write, so it cannot land twice.
pub fn complete(unit: &Unit<'_, '_>, claim: &Claim, status: u16, body: &[u8]) -> Result<()> {
    if record(unit.tx(), claim, &unit.at, status, body)? == 0 {
        return Err(Refusal::new(
            Code::IdempotencyKeyInFlight,
            format!(
                "A request carrying Idempotency-Key \"{}\" is still being processed",
                claim.key
            ),
        ));
    }
    Ok(())
}

pub async fn settle(app: &App, claim: Claim, code: Code, body: Vec<u8>) {
    let clock = app.clock.clone();
    let status = code.status();
    let keeps = !(status >= 500 || status == 401 || status == 403 || code == Code::BlobNotFound);
    let settled = app
        .db
        .write(Write::own(), move |tx| {
            if keeps {
                record(tx, &claim, &clock.stamp(), status, &body)?;
            } else {
                release_in(tx, &claim)?;
            }
            Ok(())
        })
        .await;
    if let Err(refusal) = settled {
        tracing::warn!(%refusal, "a refused request's claim was left to its lease");
    }
}

pub async fn release(app: &App, claim: Claim) {
    let released = app
        .db
        .write(Write::own(), move |tx| release_in(tx, &claim))
        .await;
    if let Err(refusal) = released {
        tracing::warn!(%refusal, "an abandoned claim was left to its lease");
    }
}

/// Matches only a claim still in flight, so releasing is safe when a commit's outcome is unknown.
fn release_in(tx: &Transaction<'_>, claim: &Claim) -> Result<()> {
    tx.execute(
        "DELETE FROM idempotency_records WHERE credential = ?1 AND idempotency_key = ?2 \
         AND created_at = ?3 AND state = 'in_flight'",
        params![claim.credential, claim.key, claim.created_at],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sets_the_items_own_read_only_and_leaves_a_propertys() {
        let body = br#"{"item":{"id":"a","read_only":false,"properties":{"read_only":false}}}"#;
        let changed = read_only_set(body.to_vec(), true);
        assert_eq!(
            changed,
            br#"{"item":{"id":"a","read_only":true,"properties":{"read_only":false}}}"#
        );
        assert_eq!(read_only_set(changed.clone(), true), changed);
    }

    #[test]
    fn a_replay_refreshes_the_items_addresses_and_leaves_a_propertys() {
        let links = Links::of("https://marfa.example", "inst");
        let body = br#"{"item":{"id":"a","type":"core.note","read_only":false,"properties":{"url":"keep","web_url":"keep","app_url":"keep"},"neighbors":[{"item":{"id":"b","type":"core.note","name":"B","source":"s"}}]}}"#;
        let changed = stamp_links(body.to_vec(), &links);
        let value: Value = serde_json::from_slice(&changed).unwrap();
        assert_eq!(value["item"]["web_url"], "https://marfa.example/i/a");
        assert_eq!(value["item"]["app_url"], "marfa://inst/a");
        assert_eq!(value["item"]["properties"]["url"], "keep");
        assert_eq!(value["item"]["properties"]["web_url"], "keep");
        assert_eq!(value["item"]["properties"]["app_url"], "keep");
        assert_eq!(
            value["item"]["neighbors"][0]["item"]["web_url"],
            "https://marfa.example/i/b"
        );
        assert_eq!(stamp_links(changed.clone(), &links), changed);
    }

    #[test]
    fn a_kept_status_that_is_not_an_http_status_is_refused() {
        for stored in [None, Some(-1), Some(0), Some(99), Some(600), Some(70_000)] {
            let refusal = kept_status(stored).expect_err(&format!("{stored:?} is not a status"));
            assert_eq!(refusal.code, Code::InternalError, "{stored:?}");
        }
        for stored in [100, 200, 404, 599] {
            assert_eq!(kept_status(Some(stored)).unwrap().as_u16(), stored as u16);
        }
    }
}
