mod deferred;
mod fingerprinted;
mod held;
mod request;
mod roster;
mod schedule;
mod secret;
mod send;
mod sender;
mod store;

use std::sync::Arc;

use arc_swap::ArcSwap;
use marfa_rules::catalog::Catalog as Rules;
use rusqlite::Transaction;
use serde_json::{Map, Value, json};

use super::access::{Caller, Maker, Owner, standing_subscriber};
use super::answers::Listing;
use super::catalog;
use super::clock::Stamp;
use super::events::fanout;
use super::housekeeping::{self, DAY_MS};
use super::items::Reader;
use super::outbound::{self, Asker, Reach};
use super::query::keeps_type;
use super::refusal::{Code, Refusal, Result};
use super::types::missing_field;
use super::unit::Unit;
use super::{App, keys, oauth};
use crate::settings::registry::AUDIT_RETENTION_DAYS;
use crate::settings::sealed::{Sealer, Secret};
use request::invalid;
use store::{Delivery, Status};

pub(crate) use fingerprinted::fill_fingerprints;
pub(crate) use held::fill_held;
pub use request::{
    Address, CREATE_FIELDS, Create, REPLACE_SECRET_FIELDS, ReplaceSecret, UPDATE_FIELDS, Update,
};
pub use roster::{Handed, tell as tell_from_memory};
pub(crate) use secret::{fill_sealed, open as open_secret};
pub use sender::{Webhooks, start};
pub use store::{Subscription, UNREAD_DELIVERIES, narrow_chain};

#[cfg(test)]
async fn started() -> (tempfile::TempDir, Arc<App>) {
    let dir = tempfile::TempDir::new().unwrap();
    let app = started_in(dir.path()).await;
    (dir, app)
}

#[cfg(test)]
async fn started_in(dir: &std::path::Path) -> Arc<App> {
    use crate::settings::{Environment, Settings};
    let database = dir.join("marfa.db");
    let blobs = dir.join("blobs");
    let socket = dir.join("s.sock");
    let pairs = [
        ("MARFA_DATABASE_PATH", database.to_str().unwrap()),
        ("MARFA_BLOB_PATH", blobs.to_str().unwrap()),
        ("MARFA_CONTROL_SOCKET", socket.to_str().unwrap()),
        ("MARFA_TEST_HOOKS", "true"),
    ];
    let settings = Settings::read(Environment::from_pairs(&pairs)).unwrap();
    App::start(settings).await.unwrap()
}

const CANCEL_URL: &str = "The subscription was pointed at another URL.";
const CANCEL_TURNED_OFF: &str = "The subscription was turned off.";
const CANCEL_UNSELECTED: &str =
    "The subscription's events or type filter no longer select this event.";
const CANCEL_UNREAD: &str = "The credential the subscription belongs to may not read this event.";
const CANCEL_CREDENTIAL: &str = "The credential the subscription belongs to no longer stands or no longer holds webhooks.manage.";
const CANCEL_UNREADABLE: &str = "The event could not be read, so it was not sent.";
const CREDENTIAL_UNREAD: &str =
    "The credential the subscription belongs to could not be read, so the event was not sent.";
const SECRET_UNREAD: &str = "The subscription's signing secret could not be read, so the event was not sent. Replace the secret to send again.";
const CANCEL_BACKLOG: &str =
    "Adding this delivery would exceed the subscription's pending delivery or payload byte limit.";

pub const MAX_PER_MAKER: i64 = 100;
const SECRET_BYTES: usize = 32;
const CURSOR_SCOPE: &str = "webhook-deliveries";

fn selects(subscription: &Subscription, rules: &Rules, event_type: &str, type_id: &str) -> bool {
    let named = subscription.type_filter.as_slice();
    // A webhook has no `include`, so a pattern under `app.` asks for hidden types by itself.
    let hidden = named
        .iter()
        .any(|filter| filter.starts_with("app.") && filter.ends_with(".*"));
    subscription.events.iter().any(|name| name == event_type)
        && (event_type.starts_with("edge.")
            || event_type == crate::app::attention::RAISED
            || keeps_type(rules, named, hidden, type_id))
}

/// Log expiry cannot pass this position; `None` prevents expiry.
pub fn scheduled_through(tx: &Transaction<'_>) -> Result<Option<i64>> {
    store::position(tx)
}

#[derive(Clone, Debug)]
pub struct Naming {
    pub id: String,
    pub maker: Maker,
}

pub fn naming_type(tx: &Transaction<'_>, type_id: &str) -> Result<Vec<Naming>> {
    Ok(store::list(tx, None)?
        .into_iter()
        .filter(|subscription| subscription.type_filter.as_deref() == Some(type_id))
        .map(|subscription| Naming {
            id: subscription.id,
            maker: subscription.owner.maker(),
        })
        .collect())
}

pub fn held_naming(
    tx: &Transaction<'_>,
    makers: &[Maker],
    types: &[String],
) -> Result<Vec<Subscription>> {
    Ok(store::list(tx, None)?
        .into_iter()
        .filter(|subscription| {
            makers.contains(&subscription.owner.maker())
                && subscription
                    .type_filter
                    .as_ref()
                    .is_some_and(|filter| types.contains(filter))
        })
        .collect())
}

pub fn forget(unit: &Unit<'_, '_>, subscriptions: &[Subscription]) -> Result<()> {
    for subscription in subscriptions {
        store::delete(unit.tx(), subscription)?;
        unit.audit_also("webhook.delete", "webhook", &subscription.id, None)?;
    }
    Ok(())
}

pub fn retarget(unit: &Unit<'_, '_>, rules: &Rules, id: &str, to: &str) -> Result<()> {
    let tx = unit.tx();
    let Some(mut next) = store::by_id(tx, id, None)? else {
        return Ok(());
    };
    next.type_filter = Some(to.to_string());
    next.updated_at = unit.at.clone();
    store::update(tx, &next)?;
    for delivery in store::pending_of(tx, id)? {
        if !selects(&next, rules, &delivery.event_type, &delivery.type_id) {
            store::cancel(tx, &delivery.id, CANCEL_UNSELECTED, &unit.at)?;
        }
    }
    unit.audit_also(
        "webhook.update",
        "webhook",
        id,
        Some(json!({ "fields": ["type_filter"] })),
    )
}

pub fn of_grant(tx: &Transaction<'_>, grant_id: &str) -> Result<Vec<Subscription>> {
    store::list(tx, Some(&Maker::Grant(grant_id.to_string())))
}

pub fn forget_grant(tx: &Transaction<'_>, grant_id: &str) -> Result<()> {
    store::delete_for_grant(tx, grant_id)?;
    Ok(())
}

pub const FAILING_MS: i64 = DAY_MS;

pub fn failing(tx: &Transaction<'_>, now_ms: i64) -> Result<Vec<(String, Stamp)>> {
    let mut found = Vec::new();
    for (id, since) in store::failing(tx)? {
        let since = Stamp::read(&since)?;
        if now_ms.saturating_sub(since.ms()) >= FAILING_MS {
            found.push((id, since));
        }
    }
    Ok(found)
}

pub fn secrets_unread(tx: &Transaction<'_>, sealer: &Sealer) -> Result<Vec<String>> {
    Ok(store::active(tx)?
        .into_iter()
        .filter(|subscription| secret::open(sealer, subscription).is_none())
        .map(|subscription| subscription.id)
        .collect())
}

/// Settled deliveries created before `before`; a pending one is kept whatever its age.
pub fn expire_deliveries(tx: &Transaction<'_>, before: &str, limit: i64) -> Result<i64> {
    store::expire(tx, before, limit)
}

fn not_found() -> Refusal {
    Refusal::new(
        Code::WebhookNotFound,
        "No webhook you can reach has this ID.",
    )
}

/// A visible subscription yields `forbidden` to a non-maker instead of hiding its existence.
fn registered_by(
    tx: &Transaction<'_>,
    caller: &Caller,
    id: &str,
    maker: &Maker,
) -> Result<Subscription> {
    if let Some(subscription) = store::by_id(tx, id, Some(maker))? {
        return Ok(subscription);
    }
    if caller.reaches_every_webhook() && store::by_id(tx, id, None)?.is_some() {
        return Err(Refusal::new(
            Code::Forbidden,
            "Only the key or app that registered this webhook can change it or redeliver it.",
        ));
    }
    Err(not_found())
}

/// An inconclusive registration lookup leaves the decision to the send attempt.
pub async fn check_address(app: &App, maker: &Maker, address: &request::Address) -> Result<()> {
    if app
        .settings
        .live()
        .get(crate::settings::registry::ALLOW_PRIVATE_ADDRESSES)
    {
        return Ok(());
    }
    match outbound::reach(
        &app.faults,
        &address.url,
        false,
        Asker::Registration(&slot_key(maker)),
    )
    .await
    {
        Reach::NotPublic => Err(invalid(
            "/url",
            "url names a host that is not a public address. An instance whose receivers are on a \
             private network or its own IPv6 network allows them by setting \
             allow_private_addresses to true.",
        )),
        Reach::Targets { .. } | Reach::Unresolved | Reach::NoSlot => Ok(()),
    }
}

pub(super) fn slot_key(maker: &Maker) -> String {
    match maker {
        Maker::Key(id) => format!("key:{id}"),
        Maker::Grant(id) => format!("grant:{id}"),
    }
}

fn chosen_secret(supplied: Option<String>) -> Result<Secret> {
    if let Some(secret) = supplied {
        return Ok(Secret::new(secret));
    }
    let mut bytes = [0u8; SECRET_BYTES];
    getrandom::fill(&mut bytes).map_err(|_| Refusal::internal("no randomness was available"))?;
    Ok(Secret::new(hex::encode(bytes)))
}

fn sealed(sealer: &Sealer, id: &str, secret: &Secret) -> Result<secret::Sealed> {
    secret::seal(sealer, id, secret)
        .ok_or_else(|| Refusal::internal("the signing secret could not be sealed"))
}

pub fn answer(subscription: &Subscription, shown: Option<&Secret>) -> Map<String, Value> {
    let secret = shown.map_or_else(
        || format!("****{}", subscription.secret_tail),
        |secret| secret.expose().to_string(),
    );
    let Value::Object(answer) = json!({
        "id": subscription.id,
        "url": subscription.url,
        "events": subscription.events,
        "type_filter": subscription.type_filter,
        "secret": secret,
        "active": subscription.active,
        "version": subscription.version,
        "created_at": subscription.created_at,
        "updated_at": subscription.updated_at,
    }) else {
        return Map::new();
    };
    answer
}

fn usable_name(name: Option<String>) -> Option<String> {
    name.map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
}

fn maker_of(tx: &Transaction<'_>, maker: &Maker) -> Result<Value> {
    Ok(match maker {
        Maker::Key(id) => json!({
            "kind": "key",
            "id": id,
            "name": keys::label(tx, id)?.map(|label| usable_name(Some(label)).unwrap_or_else(|| id.clone())),
        }),
        Maker::Grant(grant_id) => match oauth::grant_client(tx, grant_id)? {
            Some((client_id, name)) => json!({
                "kind": "app",
                "id": client_id,
                "name": usable_name(name),
            }),
            None => json!({ "kind": "app", "id": grant_id, "name": null }),
        },
    })
}

fn read_answer(tx: &Transaction<'_>, subscription: &Subscription) -> Result<Value> {
    let mut answer = answer(subscription, None);
    answer.insert("maker".into(), maker_of(tx, &subscription.owner.maker())?);
    Ok(Value::Object(answer))
}

pub async fn create(app: &App, caller: &Caller, request: Create) -> Result<Value> {
    let maker = caller.webhook_maker()?;
    check_address(app, &maker, &request.url).await?;
    let sealer = app.settings.shared_sealer();
    let (subscription, secret) = app
        .write(caller, "webhook.create", move |unit| {
            insert_new(unit, &sealer, request)
        })
        .await?;
    Ok(Value::Object(answer(&subscription, Some(&secret))))
}

pub fn insert_new(
    unit: &Unit<'_, '_>,
    sealer: &Sealer,
    request: Create,
) -> Result<(Subscription, Secret)> {
    let tx = unit.tx();
    let owner = unit.caller.webhook_owner(tx, &unit.at)?;
    if store::count(tx, &owner.maker())? >= MAX_PER_MAKER {
        return Err(Refusal::new(
            Code::Conflict,
            format!(
                "A key or app holds at most {MAX_PER_MAKER} webhooks. Delete one to register another."
            ),
        )
        .with_detail("reason", "webhook_cap")
        .with_detail("cap", MAX_PER_MAKER));
    }
    let id = uuid::Uuid::now_v7().to_string();
    let secret = chosen_secret(request.secret)?;
    let sealed = sealed(sealer, &id, &secret)?;
    let subscription = Subscription {
        id,
        url: request.url.text,
        events: request.events,
        type_filter: request.type_filter,
        sealed_secret: sealed.text,
        secret_tail: sealed.tail,
        active: true,
        version: 1,
        owner,
        starts_after: fanout::newest(tx)?,
        created_at: unit.at.clone(),
        updated_at: unit.at.clone(),
    };
    store::insert(tx, &subscription)?;
    unit.audit("webhook", &subscription.id, None)?;
    Ok((subscription, secret))
}

pub fn turns_of(tx: &Transaction<'_>, caller: &Caller) -> Result<i64> {
    store::turns(tx, &caller.webhook_maker()?)
}

pub fn made_by(tx: &Transaction<'_>, caller: &Caller, id: &str) -> Result<Subscription> {
    let maker = caller.webhook_maker()?;
    registered_by(tx, caller, id, &maker)
}

pub struct Subscriptions;

impl Listing for Subscriptions {
    type Named = String;

    fn named(&self, read: &Reader<'_, '_>) -> Result<Vec<String>> {
        store::ids(read.tx, read.caller.webhook_reach()?.as_ref())
    }

    fn record(&self, read: &Reader<'_, '_>, id: &String) -> Result<Option<Value>> {
        store::readable_by_id(read.tx, id)?
            .map(|subscription| read_answer(read.tx, &subscription))
            .transpose()
    }
}

pub async fn get(app: &App, caller: &Caller, id: String) -> Result<Value> {
    let reach = caller.webhook_reach()?;
    app.db
        .read(move |tx| {
            let subscription = store::by_id(tx, &id, reach.as_ref())?.ok_or_else(not_found)?;
            read_answer(tx, &subscription)
        })
        .await
}

pub async fn update(app: &App, caller: &Caller, id: String, request: Update) -> Result<Value> {
    let maker = caller.webhook_maker()?;
    if request.version.is_none() {
        return Err(missing_field("version"));
    }
    if let Some(address) = &request.url {
        check_address(app, &maker, address).await?;
    }
    let cache = app.catalog_handle();
    let subscription = app
        .write(caller, "webhook.update", move |unit| {
            apply_update(unit, &cache, id, request)
        })
        .await?;
    Ok(Value::Object(answer(&subscription, None)))
}

pub fn apply_update(
    unit: &Unit<'_, '_>,
    cache: &ArcSwap<catalog::Catalog>,
    id: String,
    request: Update,
) -> Result<Subscription> {
    let fields: Vec<&'static str> = [
        ("url", request.url.is_some()),
        ("events", request.events.is_some()),
        ("type_filter", request.type_filter.is_some()),
        ("active", request.active.is_some()),
    ]
    .into_iter()
    .filter_map(|(field, named)| named.then_some(field))
    .collect();
    let maker = unit.caller.webhook_maker()?;
    let tx = unit.tx();
    let existing = registered_by(tx, &unit.caller, &id, &maker)?;
    if let Some(named) = request.version.filter(|named| *named != existing.version) {
        return Err(stale(named, existing.version));
    }
    let mut next = existing.clone();
    next.owner = unit.caller.webhook_owner(tx, &unit.at)?;
    if let Some(address) = request.url {
        next.url = address.text;
    }
    if let Some(events) = request.events {
        next.events = events;
    }
    if let Some(type_filter) = request.type_filter {
        next.type_filter = type_filter;
    }
    if let Some(active) = request.active {
        next.active = active;
    }
    next.updated_at = unit.at.clone();
    store::update(tx, &next)?;
    let next = store::by_id(tx, &id, Some(&maker))?.ok_or_else(not_found)?;
    if next.url != existing.url {
        store::cancel_all(tx, &id, CANCEL_URL, &unit.at)?;
    } else if !next.active {
        store::cancel_all(tx, &id, CANCEL_TURNED_OFF, &unit.at)?;
    } else if next.events != existing.events || next.type_filter != existing.type_filter {
        let catalog = catalog::current(cache, tx, catalog::Snapshot::Committed)?;
        for delivery in store::pending_of(tx, &id)? {
            if !selects(
                &next,
                &catalog.rules,
                &delivery.event_type,
                &delivery.type_id,
            ) {
                store::cancel(tx, &delivery.id, CANCEL_UNSELECTED, &unit.at)?;
            }
        }
    }
    let mut details = json!({ "fields": fields });
    if let Some(held) = held_change(&existing.owner, &next.owner) {
        details["held"] = held;
    }
    unit.audit("webhook", &id, Some(details))?;
    Ok(next)
}

fn held_change(was: &Owner, now: &Owner) -> Option<Value> {
    let (
        Owner::App {
            chain_id: was_chain,
            scopes: was_scopes,
            ..
        },
        Owner::App {
            chain_id, scopes, ..
        },
    ) = (was, now)
    else {
        return None;
    };
    (was_chain != chain_id || !was_scopes.same_literals(scopes)).then(|| {
        json!({
            "moved": was_chain != chain_id,
            "scopes": scopes.literals(),
        })
    })
}

/// The answer carries the new secret whole, and no later one does.
pub async fn replace_secret(
    app: &Arc<App>,
    caller: &Caller,
    id: String,
    request: ReplaceSecret,
) -> Result<Value> {
    caller.webhook_maker()?;
    let sealer = app.settings.shared_sealer();
    let (live, clock) = (app.clone(), app.clock.clone());
    let (subscription, secret) = app
        .write(caller, "webhook.secret.replace", move |unit| {
            let maker = unit.caller.webhook_maker()?;
            let tx = unit.tx();
            let existing = registered_by(tx, &unit.caller, &id, &maker)?;
            if let Some(named) = request.version.filter(|named| *named != existing.version) {
                return Err(stale(named, existing.version));
            }
            let secret = chosen_secret(request.secret)?;
            if secret::open(&sealer, &existing).as_ref() != Some(&secret) {
                store::replace_secret(tx, &id, &sealed(&sealer, &id, &secret)?, &unit.at)?;
            }
            if existing.active {
                let backlog = schedule::Backlog::read(tx, &live.settings.seeds())?;
                let since = housekeeping::cutoff(tx, &live, AUDIT_RETENTION_DAYS, DAY_MS)?;
                for (seq, bytes) in store::failed_with(tx, &id, SECRET_UNREAD, since.as_deref())? {
                    let bytes = usize::try_from(bytes).unwrap_or(usize::MAX);
                    if !backlog.passed(tx, &id, 1, bytes)? {
                        store::redeliver(tx, seq, clock.now_ms(), &unit.at)?;
                    }
                }
            }
            unit.audit("webhook", &id, None)?;
            let replaced = store::by_id(tx, &id, Some(&maker))?.ok_or_else(not_found)?;
            Ok((replaced, secret))
        })
        .await?;
    Ok(Value::Object(answer(&subscription, Some(&secret))))
}

fn stale(named: i64, current: i64) -> Refusal {
    Refusal::new(
        Code::VersionConflict,
        format!(
            "Version {named} is stale; the webhook is now at version {current}. Read it again and \
             send the change over what it holds now."
        ),
    )
    .with_detail("version", current)
}

pub async fn delete(app: &App, caller: &Caller, id: String) -> Result<()> {
    caller.webhook_reach()?;
    app.write(caller, "webhook.delete", move |unit| {
        let reach = unit.caller.webhook_reach()?;
        let tx = unit.tx();
        let held = store::by_id(tx, &id, reach.as_ref())?.ok_or_else(not_found)?;
        store::delete(tx, &held)?;
        unit.audit("webhook", &id, None)
    })
    .await
}

fn delivery_answer(delivery: &Delivery) -> Value {
    json!({
        "id": delivery.id,
        "status": delivery.status.wire(),
        "webhook_id": delivery.webhook_id,
        "event_type": delivery.event_type,
        "status_code": delivery.status_code,
        "attempt": delivery.attempt,
        "succeeded": delivery.status == Status::Succeeded,
        "error": delivery.error,
        "created_at": delivery.created_at,
    })
}

pub async fn deliveries(
    app: &App,
    caller: &Caller,
    id: String,
    limit: i64,
    cursor: Option<&str>,
) -> Result<Value> {
    let reach = caller.webhook_reach()?;
    let scope = format!("{CURSOR_SCOPE}:{id}");
    let before = match cursor {
        Some(cursor) => Some(
            app.cursor_secret
                .open(&scope, cursor)?
                .get("before")
                .and_then(Value::as_i64)
                .ok_or_else(super::query::bad_cursor)?,
        ),
        None => None,
    };
    let (rows, more) = app
        .db
        .read(move |tx| {
            store::by_id(tx, &id, reach.as_ref())?.ok_or_else(not_found)?;
            let mut rows = store::page(tx, &id, before, limit.saturating_add(1))?;
            let more = rows.len() > usize::try_from(limit).unwrap_or(usize::MAX);
            rows.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
            Ok((rows, more))
        })
        .await?;
    let next_cursor = match rows.last() {
        Some(last) if more => Some(
            app.cursor_secret
                .issue(&scope, &json!({ "before": last.seq }))?,
        ),
        _ => None,
    };
    let data: Vec<Value> = rows.iter().map(delivery_answer).collect();
    Ok(json!({ "data": data, "next_cursor": next_cursor }))
}

fn redelivery_refused(reason: &'static str, message: &'static str) -> Refusal {
    Refusal::new(Code::Conflict, message).with_detail("reason", reason)
}

pub async fn redeliver(
    app: &Arc<App>,
    caller: &Caller,
    id: String,
    delivery_id: String,
) -> Result<Value> {
    caller.webhook_redelivery_reach()?;
    let (live, clock) = (app.clone(), app.clock.clone());
    app.write(caller, "webhook.delivery.redeliver", move |unit| {
        let tx = unit.tx();
        let subscription = match unit.caller.webhook_redelivery_reach()? {
            Some(maker) => registered_by(tx, &unit.caller, &id, &maker)?,
            None => store::by_id(tx, &id, None)?.ok_or_else(not_found)?,
        };
        let delivery = store::delivery(tx, &id, &delivery_id)?.ok_or_else(not_found)?;
        if !subscription.active {
            return Err(redelivery_refused(
                "webhook_inactive",
                "The webhook is turned off. Turn it on, then redeliver.",
            ));
        }
        if standing_subscriber(tx, &subscription, &unit.at)?.is_none() {
            return Err(redelivery_refused(
                "credential_unavailable",
                "The key or app that registered this webhook has been revoked, has expired or no \
                 longer has webhooks.manage, so Marfa sends it nothing.",
            ));
        }
        if delivery.status != Status::Failed {
            return Err(redelivery_refused(
                "delivery_not_failed",
                "Only a delivery Marfa gave up on, with status failed, can be redelivered.",
            ));
        }
        let cutoff = housekeeping::cutoff(tx, &live, AUDIT_RETENTION_DAYS, DAY_MS)?;
        if cutoff.is_some_and(|cutoff| delivery.created_at < cutoff) {
            return Err(redelivery_refused(
                "delivery_expired",
                "The delivery is older than the instance's audit retention, so it can't be redelivered.",
            ));
        }
        store::redeliver(tx, delivery.seq, clock.now_ms(), &unit.at)?;
        if schedule::Backlog::read(tx, &live.settings.seeds())?.passed(tx, &id, 0, 0)? {
            return Err(redelivery_refused(
                "backlog_full",
                "Sending this delivery again would exceed the webhook's pending delivery or \
                 payload byte limit. Wait for space or raise the applicable limit.",
            ));
        }
        unit.audit("webhook_delivery", &delivery.id, Some(json!({ "webhook_id": id })))?;
        let reopened = store::delivery(tx, &id, &delivery_id)?.ok_or_else(not_found)?;
        Ok(delivery_answer(&reopened))
    })
    .await
}
