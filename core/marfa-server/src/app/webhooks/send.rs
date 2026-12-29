//! Rechecks access for each attempt and preserves concurrent cancellation.

use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use hmac::{Hmac, KeyInit, Mac};
use rusqlite::Transaction;
use serde_json::Value;
use sha2::Sha256;
use url::Url;

use super::schedule::UNFILTERED;
use super::store::{self, Recorded, Status};
use super::{
    CANCEL_CREDENTIAL, CANCEL_TURNED_OFF, CANCEL_UNREADABLE, CANCEL_UNSELECTED, CREDENTIAL_UNREAD,
    SECRET_UNREAD, selects,
};
use crate::app::App;
use crate::app::access::standing_subscriber;
use crate::app::catalog::{self, Catalog};
use crate::app::connectors::{ReadOnly, read_only};
use crate::app::events::{Head, Judge, Judged};
use crate::app::faults::{HOLD_WEBHOOK_CONNECTED, HOLD_WEBHOOK_RESPONSE};
use crate::app::item_links::Links;
use crate::app::outbound::{self, Asker, Outcome, Outgoing, Reach};
use crate::app::refusal::{Refusal, Result};
use crate::db::Write;
use crate::settings::sealed::{Sealer, Secret};

pub const ATTEMPT_BOUND: Duration = Duration::from_secs(10);
const WAITS_S: [i64; 7] = [1, 5, 25, 125, 625, 3_125, 15_625];
const HINT_CAP_MS: i64 = 5 * 60 * 1_000;

pub const UNREACHABLE: &str = "The receiver could not be reached.";
const OWN_UNTRIED: &str = "The receiver could not be reached. Its address in this server's own \
                           IPv6 network was not tried, because allow_private_addresses is false.";
pub const TIMED_OUT: &str = "The receiver did not answer in time.";
pub const REDIRECTED: &str = "The receiver answered with a redirect, which is not followed.";
pub const NOT_PUBLIC: &str = "The receiver's address is not public.";

#[derive(PartialEq)]
struct Ready {
    url: String,
    secret: Secret,
    event_type: String,
    body: serde_json::Map<String, Value>,
    cycle_attempt: i64,
    delivery_id: String,
    event_id: i64,
    event_fingerprint: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unsent {
    Canceled(&'static str),
    Failed(&'static str),
}

enum Prepared {
    Gone,
    Unsent(Unsent),
    Send(Box<Ready>),
}

fn prepare(
    tx: &Transaction<'_>,
    catalog: &Catalog,
    read_only: &ReadOnly,
    links: &Links,
    sealer: &Sealer,
    id: &str,
    at: &str,
) -> Result<Prepared> {
    let Some(store::Pending {
        delivery,
        payload,
        event_fingerprint,
    }) = store::pending(tx, id)?
    else {
        return Ok(Prepared::Gone);
    };
    let Some(subscription) = store::by_id(tx, &delivery.webhook_id, None)? else {
        return Ok(Prepared::Gone);
    };
    if !subscription.active {
        return Ok(Prepared::Unsent(Unsent::Canceled(CANCEL_TURNED_OFF)));
    }
    if !selects(
        &subscription,
        &catalog.rules,
        &delivery.event_type,
        &delivery.type_id,
    ) {
        return Ok(Prepared::Unsent(Unsent::Canceled(CANCEL_UNSELECTED)));
    }
    let caller = match standing_subscriber(tx, &subscription, at) {
        Ok(Some(caller)) => caller,
        Ok(None) => return Ok(Prepared::Unsent(Unsent::Canceled(CANCEL_CREDENTIAL))),
        Err(refused) if refused.unread => {
            return Ok(Prepared::Unsent(Unsent::Failed(CREDENTIAL_UNREAD)));
        }
        Err(refused) => return Err(refused),
    };
    let head = Head {
        id: delivery.event_id,
        event_type: &delivery.event_type,
        type_id: &delivery.type_id,
        source: &delivery.source,
    };
    let judge = Judge {
        caller: &caller,
        levers: caller.levers()?,
        rules: &catalog.rules,
        read_only,
        links,
        filter: &UNFILTERED,
        own: false,
    };
    let Some(kind) = judge.wants(&head) else {
        return Ok(Prepared::Unsent(Unsent::Canceled(super::CANCEL_UNREAD)));
    };
    let body = match judge.judged(&head, kind, &payload)? {
        Judged::Shown(body) => body,
        Judged::Withheld => return Ok(Prepared::Unsent(Unsent::Canceled(super::CANCEL_UNREAD))),
        Judged::Unreadable => return Ok(Prepared::Unsent(Unsent::Canceled(CANCEL_UNREADABLE))),
    };
    let Some(secret) = super::open_secret(sealer, &subscription) else {
        return Ok(Prepared::Unsent(Unsent::Failed(SECRET_UNREAD)));
    };
    Ok(Prepared::Send(Box::new(Ready {
        url: subscription.url,
        secret,
        event_type: delivery.event_type,
        body,
        cycle_attempt: delivery.cycle_attempt,
        delivery_id: delivery.id,
        event_id: delivery.event_id,
        event_fingerprint,
    })))
}

pub(super) fn signature(secret: &str, t: i64, body: &[u8]) -> Result<String> {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes())
        .map_err(|_| Refusal::internal("a webhook secret was refused"))?;
    mac.update(t.to_string().as_bytes());
    mac.update(b".");
    mac.update(body);
    Ok(format!(
        "t={t},v1={}",
        hex::encode(mac.finalize().into_bytes())
    ))
}

/// A hint is whole seconds or an HTTP date, read against the server's clock.
fn hint_ms(value: &str, now_ms: i64) -> Option<i64> {
    let value = value.trim();
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(
            i64::try_from(seconds)
                .unwrap_or(i64::MAX)
                .saturating_mul(1_000),
        );
    }
    let date = httpdate::parse_http_date(value).ok()?;
    let now = UNIX_EPOCH + Duration::from_millis(u64::try_from(now_ms).unwrap_or(0));
    Some(date.duration_since(now).map_or(0, |ahead| {
        i64::try_from(ahead.as_millis()).unwrap_or(i64::MAX)
    }))
}

#[derive(Debug, PartialEq, Eq)]
pub struct Settled {
    pub status: Status,
    pub status_code: Option<u16>,
    pub error: Option<String>,
    pub due_at: i64,
}

pub fn settle(outcome: &Attempted, cycle_attempt: i64, now_ms: i64) -> Settled {
    let given_up = |status_code, error: &str| Settled {
        status: Status::Failed,
        status_code,
        error: Some(error.to_string()),
        due_at: now_ms,
    };
    let retried = |status_code, error: String, hint: Option<i64>| {
        let Some(wait_s) = usize::try_from(cycle_attempt)
            .ok()
            .and_then(|index| WAITS_S.get(index))
        else {
            return Settled {
                status: Status::Failed,
                status_code,
                error: Some(error),
                due_at: now_ms,
            };
        };
        let wait = (wait_s * 1_000).max(hint.map_or(0, |hint| hint.min(HINT_CAP_MS)));
        Settled {
            status: Status::Pending,
            status_code,
            error: Some(error),
            due_at: now_ms.saturating_add(wait),
        }
    };
    match outcome {
        Attempted::NotPublic => given_up(None, NOT_PUBLIC),
        Attempted::OwnUntried => retried(None, OWN_UNTRIED.to_string(), None),
        Attempted::Sent(Outcome::Unreachable) => retried(None, UNREACHABLE.to_string(), None),
        Attempted::Sent(Outcome::TimedOut) => retried(None, TIMED_OUT.to_string(), None),
        Attempted::Sent(Outcome::Answered {
            status,
            retry_after,
        }) => {
            let code = Some(*status);
            match status {
                200..=299 => Settled {
                    status: Status::Succeeded,
                    status_code: code,
                    error: None,
                    due_at: now_ms,
                },
                300..=399 => given_up(code, REDIRECTED),
                408 | 429 | 500.. | 100..=199 => retried(
                    code,
                    format!("HTTP {status}"),
                    retry_after
                        .as_deref()
                        .and_then(|hint| hint_ms(hint, now_ms)),
                ),
                _ => given_up(code, &format!("HTTP {status}")),
            }
        }
    }
}

pub enum Attempted {
    NotPublic,
    OwnUntried,
    Sent(Outcome),
}

async fn write(
    app: &App,
    job: impl FnOnce(&Transaction<'_>) -> Result<()> + Send + 'static,
) -> Result<()> {
    app.db.write(Write::own(), job).await
}

pub enum Ended {
    Settled,
    Deferred,
    Changed,
}

async fn prepared(app: &App, id: &str) -> Result<Prepared> {
    let at = app.clock.stamp();
    let cache = app.catalog_handle();
    let marked = app.read_only_handle();
    let links = app.item_links();
    let sealer = app.settings.shared_sealer();
    let looked_up = id.to_string();
    app.db
        .read(move |tx| {
            let catalog = catalog::current(&cache, tx, catalog::Snapshot::Committed)?;
            let read_only = read_only::current(&marked, tx, &at, catalog::Snapshot::Committed)?;
            prepare(tx, &catalog, &read_only, &links, &sealer, &looked_up, &at)
        })
        .await
}

/// The initial read can be stale by the time the writer takes its turn.
async fn settle_unsent(app: &App, id: String) -> Result<Ended> {
    let at = app.clock.stamp();
    let cache = app.catalog_handle();
    let marked = app.read_only_handle();
    let links = app.item_links();
    let sealer = app.settings.shared_sealer();
    write(app, move |tx| {
        let catalog = catalog::current(&cache, tx, catalog::Snapshot::Committed)?;
        let read_only = read_only::current(&marked, tx, &at, catalog::Snapshot::Committed)?;
        match prepare(tx, &catalog, &read_only, &links, &sealer, &id, &at)? {
            Prepared::Unsent(Unsent::Canceled(reason)) => store::cancel(tx, &id, reason, &at),
            Prepared::Unsent(Unsent::Failed(reason)) => store::fail_unsent(tx, &id, reason, &at),
            Prepared::Gone | Prepared::Send(_) => Ok(()),
        }
    })
    .await?;
    Ok(Ended::Settled)
}

pub async fn attempt(app: Arc<App>, id: String, maker: String, spent: bool) -> Result<Ended> {
    let ready = match prepared(&app, &id).await? {
        Prepared::Gone => return Ok(Ended::Settled),
        Prepared::Unsent(_) => return settle_unsent(&app, id).await,
        Prepared::Send(ready) => ready,
    };
    let (ready, attempted) = match send(&app, &id, ready, &maker, spent).await? {
        Sending::Deferred => return Ok(Ended::Deferred),
        Sending::Changed => return Ok(Ended::Changed),
        Sending::Unsent => return settle_unsent(&app, id).await,
        Sending::Gone => return Ok(Ended::Settled),
        Sending::Done(ready, attempted) => (ready, attempted),
    };
    app.faults.hold(HOLD_WEBHOOK_RESPONSE, None).await;
    let now_ms = app.clock.now_ms();
    let settled = settle(&attempted, ready.cycle_attempt, now_ms);
    let at = app.clock.stamp();
    write(&app, move |tx| {
        store::record(
            tx,
            &id,
            &Recorded {
                status: settled.status,
                status_code: settled.status_code,
                error: settled.error.as_deref(),
                due_at: settled.due_at,
            },
            &at,
        )
    })
    .await?;
    Ok(Ended::Settled)
}

enum Sending {
    Deferred,
    Changed,
    Unsent,
    Gone,
    Done(Box<Ready>, Attempted),
}

async fn send(app: &App, id: &str, ready: Box<Ready>, maker: &str, spent: bool) -> Result<Sending> {
    let Ok(url) = Url::parse(&ready.url) else {
        return Ok(Sending::Done(ready, Attempted::Sent(Outcome::Unreachable)));
    };
    let private_allowed = app
        .settings
        .live()
        .get(crate::settings::registry::ALLOW_PRIVATE_ADDRESSES);
    let reached = outbound::reach(&app.faults, &url, private_allowed, Asker::Delivery(maker));
    let (targets, own_left_out) = match reached.await {
        Reach::Targets {
            targets,
            own_left_out,
        } => (targets, own_left_out),
        Reach::Unresolved => return Ok(done(ready, Outcome::Unreachable)),
        Reach::NoSlot if spent => return Ok(done(ready, Outcome::Unreachable)),
        Reach::NoSlot => return Ok(Sending::Deferred),
        Reach::NotPublic => return Ok(Sending::Done(ready, Attempted::NotPublic)),
    };
    let now_ms = app.clock.now_ms();
    let mut body = ready.body.clone();
    body.insert("event_id".into(), ready.event_id.to_string().into());
    body.insert(
        "event_fingerprint".into(),
        ready.event_fingerprint.clone().into(),
    );
    body.insert("delivery_id".into(), ready.delivery_id.clone().into());
    body.insert("delivered_at".into(), app.clock.stamp().into());
    let printed = marfa_rules::number::to_vec(&Value::Object(body))
        .map_err(|_| Refusal::internal("a webhook delivery did not print"))?;
    let signed = signature(ready.secret.expose(), now_ms.div_euclid(1_000), &printed)?;
    let headers = [
        ("x-marfa-signature", signed),
        ("x-marfa-event-type", ready.event_type.clone()),
    ];
    let outgoing = Outgoing {
        headers: &headers,
        body: String::from_utf8_lossy(&printed).into_owned(),
    };
    let as_signed = &*ready;
    let check = || async move {
        app.faults.hold(HOLD_WEBHOOK_CONNECTED, None).await;
        match prepared(app, id).await {
            Ok(Prepared::Send(now)) if *now == *as_signed => Ok(()),
            Ok(Prepared::Send(_)) => Err(Holds::Changed),
            Ok(Prepared::Gone) => Err(Holds::Gone),
            Ok(Prepared::Unsent(_)) => Err(Holds::Unsent),
            Err(refusal) => Err(Holds::Failed(refusal)),
        }
    };
    match outbound::post(&url, &targets, outgoing, ATTEMPT_BOUND, check).await {
        Ok(Outcome::Unreachable) if own_left_out => Ok(Sending::Done(ready, Attempted::OwnUntried)),
        Ok(outcome) => Ok(done(ready, outcome)),
        Err(Holds::Gone) => Ok(Sending::Gone),
        Err(Holds::Unsent) => Ok(Sending::Unsent),
        Err(Holds::Changed) => Ok(Sending::Changed),
        Err(Holds::Failed(refusal)) => Err(refusal),
    }
}

enum Holds {
    Gone,
    Unsent,
    Changed,
    Failed(Refusal),
}

fn done(ready: Box<Ready>, outcome: Outcome) -> Sending {
    Sending::Done(ready, Attempted::Sent(outcome))
}

#[cfg(test)]
pub(super) mod tests {
    use rusqlite::params;

    use super::super::started;
    use super::*;

    fn answered(status: u16, retry_after: Option<&str>) -> Attempted {
        Attempted::Sent(Outcome::Answered {
            status,
            retry_after: retry_after.map(str::to_string),
        })
    }

    #[test]
    fn retries_on_its_schedule_and_gives_up_at_the_eighth_attempt() {
        let mut waits = Vec::new();
        for attempt in 0..8 {
            let settled = settle(&answered(503, None), attempt, 0);
            if settled.status == Status::Pending {
                waits.push(settled.due_at / 1_000);
            } else {
                assert_eq!(attempt, 7);
                assert_eq!(settled.status, Status::Failed);
                assert_eq!(settled.error.as_deref(), Some("HTTP 503"));
            }
        }
        assert_eq!(waits, [1, 5, 25, 125, 625, 3_125, 15_625]);
    }

    #[test]
    fn gives_up_at_once_on_a_refusal_or_a_redirect() {
        for status in [400, 401, 404, 410, 422] {
            let settled = settle(&answered(status, None), 0, 0);
            assert_eq!(settled.status, Status::Failed, "{status}");
            assert_eq!(settled.error, Some(format!("HTTP {status}")));
        }
        for status in [301, 302, 307, 308] {
            let settled = settle(&answered(status, None), 0, 0);
            assert_eq!(settled.status, Status::Failed);
            assert_eq!(settled.status_code, Some(status));
            assert_eq!(settled.error.as_deref(), Some(REDIRECTED));
        }
        for status in [408, 429, 500, 502] {
            assert_eq!(
                settle(&answered(status, None), 0, 0).status,
                Status::Pending
            );
        }
        let not_public = settle(&Attempted::NotPublic, 0, 0);
        assert_eq!(not_public.status, Status::Failed);
        assert_eq!(not_public.status_code, None);
    }

    #[test]
    fn waits_the_longer_of_its_own_wait_and_a_capped_hint() {
        assert_eq!(settle(&answered(429, Some("3")), 0, 0).due_at, 3_000);
        assert_eq!(settle(&answered(429, Some("2")), 1, 0).due_at, 5_000);
        assert_eq!(settle(&answered(429, Some("100000")), 0, 0).due_at, 300_000);
        assert_eq!(settle(&answered(429, Some("100000")), 4, 0).due_at, 625_000);
        assert_eq!(settle(&answered(429, Some("soon")), 0, 0).due_at, 1_000);
        let now_ms = 1_700_000_000_000;
        let later = httpdate::fmt_http_date(UNIX_EPOCH + Duration::from_millis(1_700_000_040_000));
        assert_eq!(
            settle(&answered(503, Some(&later)), 0, now_ms).due_at,
            now_ms + 40_000
        );
        let earlier =
            httpdate::fmt_http_date(UNIX_EPOCH + Duration::from_millis(1_600_000_000_000));
        assert_eq!(
            settle(&answered(503, Some(&earlier)), 0, now_ms).due_at,
            now_ms + 1_000
        );
    }

    #[test]
    fn records_no_address_in_an_error() {
        for outcome in [Outcome::Unreachable, Outcome::TimedOut] {
            let settled = settle(&Attempted::Sent(outcome), 0, 0);
            assert!(
                settled
                    .error
                    .is_some_and(|error| !error.contains("127.") && !error.contains(':'))
            );
        }
    }

    #[test]
    fn signs_the_time_and_the_body() {
        let signed = signature("secret", 1_700_000_000, b"{}").unwrap();
        let mut mac = Hmac::<Sha256>::new_from_slice(b"secret").unwrap();
        mac.update(b"1700000000.{}");
        let expected = hex::encode(mac.finalize().into_bytes());
        assert_eq!(signed, format!("t=1700000000,v1={expected}"));
    }

    pub const STANDING: &str = "2099-01-01T00:00:00.000Z";

    pub async fn seeded(app: &App, expires_at: &'static str, active: bool) {
        let secret = Secret::new("secret".into());
        let sealed = super::super::secret::seal(app.settings.sealer(), "hook", &secret).unwrap();
        app.db
            .write(Write::own(), move |tx| {
                tx.execute(
                    "INSERT INTO api_keys (id, hash, label, source, permissions, type_permissions, \
                     edge_permissions, extension_permissions, metadata_permissions, \
                     profile_permissions, created_at, expires_at) VALUES ('maker', 'maker', \
                     'maker', 'maker', '[\"webhooks.manage\"]', '{\"*\":\"read\"}', '{}', '{}', \
                     '{}', '{}', '2026-01-01T00:00:00.000Z', ?1)",
                    [expires_at],
                )?;
                tx.execute(
                    "INSERT INTO webhooks (id, url, events, secret, secret_tail, active, key_id, \
                     starts_after, created_at, updated_at) VALUES ('hook', 'http://127.0.0.1:9/', \
                     '[\"item.created\"]', ?1, ?2, ?3, 'maker', 0, \
                     '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z')",
                    params![sealed.text, sealed.tail, active],
                )?;
                for seq in 1..=2 {
                    tx.execute(
                        "INSERT INTO webhook_deliveries (seq, id, webhook_id, event_id, \
                         event_type, type, source, payload, event_fingerprint, status, due_at, \
                         created_at, updated_at) VALUES (?1, 'd' || ?1, 'hook', ?1, \
                         'item.created', 'core.note', 'test', \
                         '{\"item\":{\"type\":\"core.note\"}}', \
                         '0123456789abcdef0123456789abcdef', 'pending', \
                         '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z', \
                         '2026-01-01T00:00:00.000Z')",
                        params![seq],
                    )?;
                }
                Ok(())
            })
            .await
            .unwrap();
    }

    pub async fn stored(app: &App, id: &'static str) -> store::Delivery {
        app.db
            .read(move |tx| store::delivery(tx, "hook", id))
            .await
            .unwrap()
            .unwrap()
    }

    #[tokio::test]
    async fn a_delivery_whose_key_does_not_read_is_failed_and_the_next_one_comes_due() {
        let (_dir, app) = started().await;
        seeded(&app, "0", true).await;
        let ended = attempt(app.clone(), "d1".into(), "key:maker".into(), false)
            .await
            .unwrap();
        assert!(matches!(ended, Ended::Settled));
        let first = stored(&app, "d1").await;
        assert_eq!(first.status, Status::Failed);
        assert_eq!(first.error.as_deref(), Some(CREDENTIAL_UNREAD));
        assert_eq!(first.attempt, 0);
        assert_eq!(stored(&app, "d2").await.status, Status::Pending);
        let now_ms = app.clock.now_ms();
        let due = app
            .db
            .read(move |tx| store::due(tx, now_ms, &[], &[], 8, 10, 56))
            .await
            .unwrap();
        assert_eq!(
            due.iter().map(|due| due.id.as_str()).collect::<Vec<_>>(),
            ["d2"]
        );
    }

    #[tokio::test]
    async fn a_cancel_is_decided_again_in_its_write() {
        let (_dir, app) = started().await;
        seeded(&app, STANDING, true).await;
        // A read found the subscription turned off; it was turned on before the write.
        settle_unsent(&app, "d1".into()).await.unwrap();
        assert_eq!(stored(&app, "d1").await.status, Status::Pending);
        app.db
            .write(Write::own(), |tx| {
                tx.execute("UPDATE webhooks SET active = 0", [])?;
                Ok(())
            })
            .await
            .unwrap();
        settle_unsent(&app, "d1".into()).await.unwrap();
        let canceled = stored(&app, "d1").await;
        assert_eq!(canceled.status, Status::Canceled);
        assert_eq!(canceled.error.as_deref(), Some(CANCEL_TURNED_OFF));
    }

    #[tokio::test]
    async fn a_cancel_leaves_a_delivery_that_settled_after_the_read() {
        let (_dir, app) = started().await;
        seeded(&app, STANDING, false).await;
        app.db
            .write(Write::own(), |tx| {
                tx.execute(
                    "UPDATE webhook_deliveries SET status = 'succeeded' WHERE id = 'd1'",
                    [],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        settle_unsent(&app, "d1".into()).await.unwrap();
        assert_eq!(stored(&app, "d1").await.status, Status::Succeeded);
    }
}
