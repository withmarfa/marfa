//! Address-authorized receipts, checked again in the storage transaction.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, PoisonError};

use marfa_rules::connector;
use marfa_rules::plugin_connector::{self, Inbound};
use rusqlite::Transaction;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::super::App;
use super::super::faults::FAIL_INBOUND_RECEIPT;
use super::super::limiter::{INBOUND_DELIVERIES, Lane, retry_seconds};
use super::super::refusal::{Code, Refusal, Result};
use super::signature;
use super::store::{self, Bound};
use crate::app::clock::Stamp;
use crate::app::{connector_hosts, connector_settings, keys, mapping, plugins};
use crate::db::{Write, io_refusal};
use crate::settings::Snapshot;
use crate::settings::registry::{
    INBOUND_BACKLOG_BYTES, INBOUND_BACKLOG_DELIVERIES, INBOUND_MAX_BYTES, INBOUND_RETAINED_BYTES,
    INBOUND_RETAINED_DELIVERIES, RATE_LIMIT_ENABLED, RATE_LIMIT_INBOUND_REQUESTS,
};
use crate::settings::sealed::{Sealer, Secret};

const RETRY_AFTER_SECONDS: i64 = 60;

#[derive(Debug, Default)]
struct Held {
    total: u64,
    by_source: HashMap<String, u64>,
}

#[derive(Clone, Debug, Default)]
pub struct InFlight(Arc<Mutex<Held>>);

impl InFlight {
    pub fn reservation(&self, source: &str) -> Reservation {
        Reservation {
            held: self.0.clone(),
            source: source.to_string(),
            mine: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Full {
    Instance,
    Source,
}

impl Full {
    pub fn refusal(self) -> Refusal {
        unavailable(match self {
            Full::Instance => "The instance is holding all it will.",
            Full::Source => "The connector is holding all it may.",
        })
    }
}

#[derive(Debug)]
pub struct Reservation {
    held: Arc<Mutex<Held>>,
    source: String,
    mine: u64,
}

impl Reservation {
    /// Takes `more` bytes unless that would pass `limit` across all requests, or half of it for this source.
    pub fn take(&mut self, more: u64, limit: u64) -> std::result::Result<(), Full> {
        self.take_up_to(more, more, limit).map(drop)
    }

    pub fn take_up_to(
        &mut self,
        need: u64,
        want: u64,
        limit: u64,
    ) -> std::result::Result<u64, Full> {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let own = held.by_source.get(&self.source).copied().unwrap_or(0);
        let room_source = (limit / 2)
            .checked_sub(own)
            .filter(|room| *room >= need)
            .ok_or(Full::Source)?;
        let room_total = limit
            .checked_sub(held.total)
            .filter(|room| *room >= need)
            .ok_or(Full::Instance)?;
        let more = want.min(room_source).min(room_total).max(need);
        held.total += more;
        held.by_source.insert(self.source.clone(), own + more);
        self.mine += more;
        Ok(more)
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        held.total = held.total.saturating_sub(self.mine);
        if let Some(own) = held.by_source.get_mut(&self.source) {
            *own = own.saturating_sub(self.mine);
            if *own == 0 {
                held.by_source.remove(&self.source);
            }
        }
    }
}

pub fn unavailable(message: &'static str) -> Refusal {
    Refusal::new(Code::InboundUnavailable, message)
        .with_detail("retry_after_seconds", RETRY_AFTER_SECONDS)
}

fn not_found() -> Refusal {
    Refusal::new(Code::NotFound, "Not found")
}

#[derive(Debug, Clone)]
pub struct Place {
    token_hash: String,
    connector_id: String,
    pub source: String,
}

pub struct Arrival {
    pub declared: Option<u64>,
    pub head: i64,
}

fn over(held: i64, more: i64, limit: u64) -> bool {
    u64::try_from(held.saturating_add(more)).unwrap_or(u64::MAX) > limit
}

fn backlog_room(tally: &store::Tally, live: &Snapshot) -> Result<()> {
    if over(tally.pending, 1, live.get(INBOUND_BACKLOG_DELIVERIES)) {
        return Err(unavailable("The connector's backlog is full."));
    }
    Ok(())
}

fn room_for(tally: &store::Tally, size: i64, charge: i64, live: &Snapshot) -> Result<()> {
    if over(tally.pending_bytes, size, live.get(INBOUND_BACKLOG_BYTES)) {
        return Err(unavailable("The connector's backlog of bytes is full."));
    }
    if over(tally.retained, 1, live.get(INBOUND_RETAINED_DELIVERIES))
        || over(
            tally.retained_bytes,
            charge,
            live.get(INBOUND_RETAINED_BYTES),
        )
    {
        return Err(unavailable(
            "The connector holds as many deliveries as it may keep.",
        ));
    }
    Ok(())
}

/// Every request to a live address spends its endpoint's window, whatever it is answered.
fn spend_window(app: &App, endpoint_id: &str, live: &Snapshot) -> Result<()> {
    if !live.get(RATE_LIMIT_ENABLED) {
        return Ok(());
    }
    let lane = Lane::credential(
        INBOUND_DELIVERIES,
        endpoint_id,
        live.get(RATE_LIMIT_INBOUND_REQUESTS),
        live.rate_limit_window_ms(),
    );
    match app.limiter.admit(app.clock.now_ms(), &[lane]) {
        None => Ok(()),
        Some(wait) => Err(Refusal::new(
            Code::RateLimited,
            "Too many deliveries to this address; try again later.",
        )
        .with_detail("retry_after_seconds", retry_seconds(wait))),
    }
}

fn stands(bound: &Bound, at: &str) -> Result<bool> {
    Ok(!bound.revoked && !lapsed(bound.expires_at.as_deref(), at)?)
}

fn open_to(tx: &Transaction<'_>, bound: &Bound, at: &str) -> Result<bool> {
    if stands(bound, at)? {
        return Ok(true);
    }
    keys::own_source_stands(tx, &bound.target.source, at)
}

fn section_of(tx: &Transaction<'_>, source: &str) -> Result<Option<(String, Value)>> {
    let Some(plugin) = connector_hosts::plugin_holding(tx, source)? else {
        return Ok(None);
    };
    let Some(installed) = plugins::find(tx, &plugin)? else {
        return Ok(None);
    };
    Ok(installed
        .manifest
        .get("connector")
        .cloned()
        .map(|section| (plugin, section)))
}

fn declares_inbound(tx: &Transaction<'_>, source: &str) -> Result<bool> {
    let Some((plugin, section)) = section_of(tx, source)? else {
        return Ok(false);
    };
    let Some(section) = section.as_object() else {
        return Ok(false);
    };
    match plugin_connector::inbound(section) {
        None => Err(Refusal::unread(&format!(
            "the inbound declaration of plugin {plugin} does not read"
        ))),
        Some(declared) => Ok(declared.is_some()),
    }
}

fn secret_text(plugin: &str, opened: Option<Secret>) -> Result<String> {
    match opened {
        None => Ok(String::new()),
        Some(opened) => connector_settings::string_of(plugin, &opened),
    }
}

fn gate(tx: &Transaction<'_>, source: &str, sealer: &Sealer) -> Result<Option<Gate>> {
    let Some((plugin, section)) = section_of(tx, source)? else {
        return Ok(None);
    };
    let Some(object) = section.as_object().cloned() else {
        return Ok(None);
    };
    let declared = plugin_connector::inbound(&object).ok_or_else(|| {
        Refusal::unread(&format!(
            "the inbound declaration of plugin {plugin} does not read"
        ))
    })?;
    let Some(inbound) = declared else {
        return Ok(None);
    };
    let mut bundle = serde_json::Map::new();
    bundle.insert("connector".to_string(), Value::Object(object));
    let connector = connector::connector_of(&bundle).ok_or_else(|| {
        Refusal::unread(&format!("the connector of plugin {plugin} does not read"))
    })?;
    let enabled = mapping::enabled_kinds(tx, &plugin, &connector)?;
    let secret = secret_text(
        &plugin,
        connector_settings::open_secret(tx, &plugin, &inbound.signature.secret, sealer)?,
    )?;
    Ok(Some(Gate {
        inbound,
        secret,
        enabled,
    }))
}

/// Oversized declarations reach the caller's 413 after only the backlog count check.
pub async fn admit(app: &Arc<App>, token: &str, arrival: Arrival) -> Result<Place> {
    let token_hash = super::hash_token(token);
    let looked = token_hash.clone();
    let live = app.settings.live();
    let held = app.clone();
    app.db
        .read(move |tx| {
            let app = held;
            let at = app.clock.stamp();
            let bound = store::bound(tx, &looked)?.ok_or_else(not_found)?;
            if !open_to(tx, &bound, &at)? {
                return Err(not_found());
            }
            let target = bound.target;
            spend_window(&app, &target.endpoint_id, &live)?;
            let declared_over = arrival
                .declared
                .is_some_and(|declared| declared > live.get(INBOUND_MAX_BYTES));
            let tally = store::tally(tx, &target.source)?;
            // A declared inbound check decides store or decline after the body is read, so capacity waits.
            if declared_over || !declares_inbound(tx, &target.source)? {
                backlog_room(&tally, &live)?;
                if !declared_over {
                    let size = arrival
                        .declared
                        .map_or(0, |declared| i64::try_from(declared).unwrap_or(i64::MAX));
                    room_for(&tally, size, arrival.head.saturating_add(size), &live)?;
                }
            }
            Ok(Place {
                token_hash: looked,
                connector_id: target.connector_id,
                source: target.source,
            })
        })
        .await
}

fn lapsed(expires_at: Option<&str>, at: &str) -> Result<bool> {
    match expires_at {
        None => Ok(false),
        Some(expires_at) => Ok(Stamp::read(expires_at)?.ms() <= Stamp::read(at)?.ms()),
    }
}

pub struct Sent {
    pub query: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

pub enum Receipt {
    Stored(String),
    Declined,
}

#[derive(Clone)]
struct Gate {
    inbound: Inbound,
    secret: String,
    enabled: BTreeSet<String>,
}

fn width(text: &str) -> i64 {
    i64::try_from(text.len()).unwrap_or(i64::MAX)
}

pub fn head_charge<'a>(query: &str, headers: impl Iterator<Item = (&'a str, usize)>) -> i64 {
    headers
        .map(|(name, value)| width(name).saturating_add(i64::try_from(value).unwrap_or(i64::MAX)))
        .fold(width(query), i64::saturating_add)
}

fn verified(
    gate: &Gate,
    other: &Gate,
    prechecked: bool,
    body: &[u8],
    headers: &[(String, String)],
) -> bool {
    if gate.inbound.signature == other.inbound.signature
        && signature::same_secret(&gate.secret, &other.secret)
    {
        return prechecked;
    }
    signature::verifies(
        &gate.inbound.signature,
        &gate.secret,
        body,
        signature::header(headers, &gate.inbound.signature.header),
    )
}

pub async fn receive(
    app: &App,
    place: Place,
    sent: Sent,
    reservation: Reservation,
) -> Result<Receipt> {
    let live = app.settings.live();
    let clock = app.clock.clone();
    let faults = app.faults.clone();
    let sealer = app.settings.shared_sealer();
    let source = place.source.clone();
    let sealer_for_read = sealer.clone();
    let early = app
        .db
        .read(move |tx| gate(tx, &source, &sealer_for_read))
        .await?;
    let id = uuid::Uuid::now_v7().to_string();
    let stored_headers = serde_json::to_string(&sent.headers)
        .map_err(|_| Refusal::internal("headers did not print"))?;
    let head = head_charge(
        &sent.query,
        sent.headers
            .iter()
            .map(|(name, value)| (name.as_str(), value.len())),
    );
    let size = i64::try_from(sent.body.len()).unwrap_or(i64::MAX);
    let charge = head.saturating_add(size);
    let (query, sent_headers) = (sent.query, sent.headers);
    let early_for_mac = early.clone();
    let headers_for_mac = sent_headers.clone();
    let (body, sha256, reservation, prechecked) = tokio::task::spawn_blocking(move || {
        let prechecked = early_for_mac.as_ref().map(|gate| {
            signature::verifies(
                &gate.inbound.signature,
                &gate.secret,
                &sent.body,
                signature::header(&headers_for_mac, &gate.inbound.signature.header),
            )
        });
        let sha256 = hex::encode(Sha256::digest(&sent.body));
        (sent.body, sha256, reservation, prechecked)
    })
    .await
    .map_err(|_| Refusal::internal("a body did not hash"))?;
    app.db
        .write(Write::caller("inbound.receive"), move |tx| {
            // Bound for the whole write, so the body's bytes stay reserved until it commits.
            let _held = reservation;
            let at = clock.stamp();
            let bound = store::bound(tx, &place.token_hash)?.ok_or_else(not_found)?;
            if bound.target.connector_id != place.connector_id || !open_to(tx, &bound, &at)? {
                return Err(not_found());
            }
            let target = bound.target;
            if let Some(gate) = gate(tx, &target.source, &sealer)? {
                let ok = match (&early, prechecked) {
                    (Some(before), Some(checked)) => {
                        verified(&gate, before, checked, &body, &sent_headers)
                    }
                    _ => signature::verifies(
                        &gate.inbound.signature,
                        &gate.secret,
                        &body,
                        signature::header(&sent_headers, &gate.inbound.signature.header),
                    ),
                };
                if !ok {
                    return Err(Refusal::new(
                        Code::SignatureInvalid,
                        "The signature does not verify.",
                    ));
                }
                if signature::declines(&gate.inbound, &sent_headers, &gate.enabled) {
                    return Ok(Receipt::Declined);
                }
            }
            let tally = store::tally(tx, &target.source)?;
            backlog_room(&tally, &live)?;
            room_for(&tally, size, charge, &live)?;
            let dedupe_key = target.duplicate_header.as_deref().and_then(|wanted| {
                sent_headers
                    .iter()
                    .find(|(name, _)| name == wanted)
                    .map(|(_, value)| value.as_str())
            });
            if faults.fail(FAIL_INBOUND_RECEIPT, None) {
                return Err(io_refusal());
            }
            let seq = store::insert_delivery(
                tx,
                &store::Receipt {
                    id: &id,
                    endpoint_id: &target.endpoint_id,
                    source: &target.source,
                    at: &at,
                    query: &query,
                    headers: &stored_headers,
                    size,
                    sha256: &sha256,
                    dedupe_key,
                    charge,
                },
            )?;
            if faults.fail(FAIL_INBOUND_RECEIPT, None) {
                return Err(io_refusal());
            }
            store::insert_body(tx, seq, &body)?;
            Ok(Receipt::Stored(id))
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bodies_share_the_bytes_in_flight_and_give_them_back_when_they_end() {
        let flight = InFlight::default();
        let mut first = flight.reservation("a");
        let mut second = flight.reservation("b");
        assert_eq!(first.take(4, 8), Ok(()));
        assert_eq!(second.take(3, 8), Ok(()));
        assert_eq!(second.take(2, 8), Err(Full::Source));
        assert_eq!(flight.reservation("c").take(2, 8), Err(Full::Instance));
        drop(first);
        assert_eq!(second.take(1, 8), Ok(()));
        drop(second);
        assert_eq!(flight.reservation("c").take(4, 8), Ok(()));
    }

    #[test]
    fn a_source_holds_at_most_half_the_bytes_in_flight_across_its_requests() {
        let flight = InFlight::default();
        let mut first = flight.reservation("a");
        let mut second = flight.reservation("a");
        assert_eq!(first.take(3, 8), Ok(()));
        assert_eq!(second.take(2, 8), Err(Full::Source));
        assert_eq!(second.take(1, 8), Ok(()));
        assert_eq!(flight.reservation("b").take(4, 8), Ok(()));
    }

    #[test]
    fn an_unreadable_signing_secret_is_refused_as_the_settings_read_refuses_it() {
        use crate::settings::sealed::Secret;

        let plugin = "demo";
        for raw in ["not-a-json-string", "1", "null", "{"] {
            let secret = Secret::new(raw.to_string());
            let gate = secret_text(plugin, Some(secret.clone())).unwrap_err();
            let settings = connector_settings::string_of(plugin, &secret).unwrap_err();
            assert!(gate.unread, "{raw}");
            assert_eq!(
                gate.fault.as_ref().map(|fault| fault.message.clone()),
                settings.fault.as_ref().map(|fault| fault.message.clone()),
            );
            let message = &gate.fault.as_ref().unwrap().message;
            assert!(message.contains(plugin), "{message}");
            assert!(!message.contains(raw), "{message}");
        }
        assert_eq!(secret_text(plugin, None).unwrap(), "");
        let opened = Secret::new("\"kept\"".into());
        assert_eq!(secret_text(plugin, Some(opened.clone())).unwrap(), "kept");
        assert_eq!(
            connector_settings::string_of(plugin, &opened).unwrap(),
            "kept"
        );
    }

    #[test]
    fn a_charge_is_the_stored_bytes_of_body_query_and_headers() {
        let headers = [("x-a", 2), ("x-a", 0)];
        assert_eq!(head_charge("a=1", headers.into_iter()), 3 + (3 + 2) + 3);
    }
}
