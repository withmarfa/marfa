use std::collections::BTreeSet;
use std::sync::{Mutex, PoisonError};

use rusqlite::{OptionalExtension, Row, Transaction, params};

use super::secret::Sealed;
use crate::app::access::{Maker, Owner};
use crate::app::clock::{Stamp, Unread, readable};
use crate::app::oauth::scope::{ScopeSet, common};
use crate::app::refusal::{Refusal, Result};

#[derive(Clone, Debug)]
pub struct Subscription {
    pub id: String,
    pub url: String,
    pub events: Vec<String>,
    pub type_filter: Option<String>,
    pub sealed_secret: String,
    pub secret_tail: String,
    pub active: bool,
    pub version: i64,
    pub owner: Owner,
    pub starts_after: i64,
    pub created_at: String,
    pub updated_at: String,
}

const SUBSCRIPTION: &str = "SELECT id, url, events, type_filter, secret, active, key_id, grant_id, \
     starts_after, created_at, updated_at, version, chain_id, held_scopes, secret_tail FROM webhooks";

fn subscription_of(row: &Row<'_>) -> rusqlite::Result<Subscription> {
    let events: String = row.get(2)?;
    let key_id: Option<String> = row.get(6)?;
    let grant_id: Option<String> = row.get(7)?;
    let chain_id: Option<String> = row.get(12)?;
    let held_scopes: Option<String> = row.get(13)?;
    let maker = match (key_id, grant_id) {
        (Some(id), None) => Some(Maker::Key(id)),
        (None, Some(id)) => Some(Maker::Grant(id)),
        _ => None,
    };
    let owner = maker
        .and_then(|maker| Owner::stored(maker, chain_id, held_scopes.as_deref()))
        .ok_or_else(|| {
            rusqlite::Error::InvalidColumnType(
                13,
                "held_scopes".into(),
                rusqlite::types::Type::Null,
            )
        })?;
    Ok(Subscription {
        id: row.get(0)?,
        url: row.get(1)?,
        events: serde_json::from_str(&events).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, error.into())
        })?,
        type_filter: row.get(3)?,
        sealed_secret: row.get(4)?,
        secret_tail: row.get(14)?,
        active: row.get(5)?,
        owner,
        starts_after: row.get(8)?,
        created_at: row.get(9)?,
        updated_at: row.get(10)?,
        version: row.get(11)?,
    })
}

fn maker_columns(maker: &Maker) -> (Option<String>, Option<String>) {
    match maker {
        Maker::Key(id) => (Some(id.clone()), None),
        Maker::Grant(id) => (None, Some(id.clone())),
    }
}

fn events_text(events: &[String]) -> Result<String> {
    serde_json::to_string(events)
        .map_err(|_| Refusal::internal("a subscription's events did not print"))
}

pub fn insert(tx: &Transaction<'_>, subscription: &Subscription) -> Result<()> {
    let (key_id, grant_id) = maker_columns(&subscription.owner.maker());
    let (chain_id, held_scopes) = subscription.owner.held();
    tx.execute(
        "INSERT INTO webhooks (id, url, events, type_filter, secret, active, key_id, grant_id, \
         starts_after, created_at, updated_at, chain_id, held_scopes, secret_tail) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)",
        params![
            subscription.id,
            subscription.url,
            events_text(&subscription.events)?,
            subscription.type_filter,
            subscription.sealed_secret,
            subscription.active,
            key_id,
            grant_id,
            subscription.starts_after,
            subscription.created_at,
            subscription.updated_at,
            chain_id,
            held_scopes,
            subscription.secret_tail,
        ],
    )?;
    turn(tx, &subscription.owner.maker())
}

pub fn update(tx: &Transaction<'_>, subscription: &Subscription) -> Result<()> {
    let (chain_id, held_scopes) = subscription.owner.held();
    tx.execute(
        "UPDATE webhooks SET \
         version = version + (url IS NOT ?2 OR events IS NOT ?3 OR type_filter IS NOT ?4 \
                              OR active IS NOT ?5), \
         updated_at = CASE WHEN url IS NOT ?2 OR events IS NOT ?3 OR type_filter IS NOT ?4 \
                                OR active IS NOT ?5 THEN ?6 ELSE updated_at END, \
         failing_since = CASE WHEN url = ?2 AND active = ?5 THEN failing_since END, \
         url = ?2, events = ?3, type_filter = ?4, active = ?5, chain_id = ?7, held_scopes = ?8 \
         WHERE id = ?1",
        params![
            subscription.id,
            subscription.url,
            events_text(&subscription.events)?,
            subscription.type_filter,
            subscription.active,
            subscription.updated_at,
            chain_id,
            held_scopes,
        ],
    )?;
    Ok(())
}

/// Narrows every subscription the chain holds to `scopes`, so a later token never widens one.
pub fn narrow_chain(tx: &Transaction<'_>, chain_id: &str, scopes: &ScopeSet) -> Result<()> {
    let held: Vec<(String, String)> = tx
        .prepare(
            "SELECT id, held_scopes FROM webhooks WHERE chain_id = ?1 AND held_scopes IS NOT NULL",
        )?
        .query_map([chain_id], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (id, text) in held {
        let was = ScopeSet::parse(&text);
        let narrowed = common(&was, scopes);
        if !narrowed.same_literals(&was) {
            tx.execute(
                "UPDATE webhooks SET held_scopes = ?2 WHERE id = ?1",
                params![id, narrowed.to_text()],
            )?;
        }
    }
    Ok(())
}

pub fn replace_secret(tx: &Transaction<'_>, id: &str, sealed: &Sealed, at: &str) -> Result<()> {
    tx.execute(
        "UPDATE webhooks SET version = version + 1, updated_at = ?3, secret = ?2, \
         secret_tail = ?4 WHERE id = ?1",
        params![id, sealed.text, at, sealed.tail],
    )?;
    Ok(())
}

pub fn delete(tx: &Transaction<'_>, subscription: &Subscription) -> Result<()> {
    tx.execute("DELETE FROM webhooks WHERE id = ?1", [&subscription.id])?;
    turn(tx, &subscription.owner.maker())
}

fn turn(tx: &Transaction<'_>, maker: &Maker) -> Result<()> {
    let (column, id) = match maker {
        Maker::Key(id) => ("key_id", id),
        Maker::Grant(id) => ("grant_id", id),
    };
    tx.execute(
        &format!(
            "INSERT INTO webhook_turns ({column}, turns) VALUES (?1, 1) \
             ON CONFLICT ({column}) WHERE {column} IS NOT NULL DO UPDATE SET turns = turns + 1"
        ),
        [id],
    )?;
    Ok(())
}

pub fn turns(tx: &Transaction<'_>, maker: &Maker) -> Result<i64> {
    let (key_id, grant_id) = maker_columns(maker);
    Ok(tx
        .query_row(
            "SELECT turns FROM webhook_turns WHERE key_id = ?1 OR grant_id = ?2",
            params![key_id, grant_id],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(0))
}

pub fn count(tx: &Transaction<'_>, maker: &Maker) -> Result<i64> {
    let (column, id) = match maker {
        Maker::Key(id) => ("key_id", id),
        Maker::Grant(id) => ("grant_id", id),
    };
    Ok(tx.query_row(
        &format!("SELECT COUNT(*) FROM webhooks WHERE {column} = ?1"),
        [id],
        |row| row.get(0),
    )?)
}

pub fn delete_for_grant(tx: &Transaction<'_>, grant_id: &str) -> Result<usize> {
    Ok(tx.execute("DELETE FROM webhooks WHERE grant_id = ?1", [grant_id])?)
}

pub fn by_id(
    tx: &Transaction<'_>,
    id: &str,
    reach: Option<&Maker>,
) -> Result<Option<Subscription>> {
    let found = tx
        .query_row(
            &format!("{SUBSCRIPTION} WHERE id = ?1"),
            [id],
            subscription_of,
        )
        .optional()?;
    Ok(found.filter(|subscription| reach.is_none_or(|maker| *maker == subscription.owner.maker())))
}

const REACHED: &str =
    "WHERE (?1 IS NULL AND ?2 IS NULL) OR key_id = ?1 OR grant_id = ?2 ORDER BY created_at, id";

pub fn list(tx: &Transaction<'_>, reach: Option<&Maker>) -> Result<Vec<Subscription>> {
    let (key_id, grant_id) = reach.map_or((None, None), maker_columns);
    let mut statement = tx.prepare(&format!("{SUBSCRIPTION} {REACHED}"))?;
    let rows = statement.query_map(params![key_id, grant_id], identified)?;
    readable_rows(rows)
}

pub fn ids(tx: &Transaction<'_>, reach: Option<&Maker>) -> Result<Vec<String>> {
    let (key_id, grant_id) = reach.map_or((None, None), maker_columns);
    let mut statement = tx.prepare(&format!("SELECT id FROM webhooks {REACHED}"))?;
    let ids = statement.query_map(params![key_id, grant_id], |row| row.get(0))?;
    Ok(ids.collect::<rusqlite::Result<_>>()?)
}

pub fn readable_by_id(tx: &Transaction<'_>, id: &str) -> Result<Option<Subscription>> {
    let mut statement = tx.prepare_cached(&format!("{SUBSCRIPTION} WHERE id = ?1"))?;
    Ok(readable_rows(statement.query_map([id], identified)?)?.pop())
}

pub fn active(tx: &Transaction<'_>) -> Result<Vec<Subscription>> {
    let mut statement =
        tx.prepare_cached(&format!("{SUBSCRIPTION} WHERE active = 1 ORDER BY id"))?;
    let rows = statement.query_map([], identified)?;
    readable_rows(rows)
}

static UNREAD: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

fn identified(row: &Row<'_>) -> rusqlite::Result<(String, rusqlite::Result<Subscription>)> {
    Ok((row.get(0)?, subscription_of(row)))
}

/// A row that does not read is reported once and passed over, so it stops no other webhook.
fn readable_rows(
    rows: impl Iterator<Item = rusqlite::Result<(String, rusqlite::Result<Subscription>)>>,
) -> Result<Vec<Subscription>> {
    let mut read = Vec::new();
    for row in rows {
        match row? {
            (_, Ok(subscription)) => read.push(subscription),
            (id, Err(error)) => {
                let first = UNREAD
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(id.clone());
                if first {
                    tracing::error!(
                        webhook = %id,
                        %error,
                        "A webhook's stored row does not read, so it is left out of lists and sent nothing"
                    );
                }
            }
        }
    }
    Ok(read)
}

pub fn any_active(tx: &Transaction<'_>) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM webhooks WHERE active = 1)",
        [],
        |row| row.get(0),
    )?)
}

pub fn position(tx: &Transaction<'_>) -> Result<Option<i64>> {
    Ok(tx
        .query_row(
            "SELECT event_id FROM webhook_position WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn set_position(tx: &Transaction<'_>, event_id: i64) -> Result<()> {
    tx.execute(
        "INSERT INTO webhook_position (id, event_id) VALUES (1, ?1) \
         ON CONFLICT (id) DO UPDATE SET event_id = excluded.event_id",
        [event_id],
    )?;
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Pending,
    Succeeded,
    Failed,
    Canceled,
}

impl Status {
    pub fn wire(&self) -> &'static str {
        match self {
            Status::Pending => "pending",
            Status::Succeeded => "succeeded",
            Status::Failed => "failed",
            Status::Canceled => "canceled",
        }
    }

    fn read(text: &str) -> Option<Status> {
        Some(match text {
            "pending" => Status::Pending,
            "succeeded" => Status::Succeeded,
            "failed" => Status::Failed,
            "canceled" => Status::Canceled,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug)]
pub struct Delivery {
    pub seq: i64,
    pub id: String,
    pub webhook_id: String,
    pub event_id: i64,
    pub event_type: String,
    pub type_id: String,
    pub source: String,
    pub status: Status,
    pub status_code: Option<i64>,
    pub attempt: i64,
    pub cycle_attempt: i64,
    pub error: Option<String>,
    pub created_at: String,
}

const DELIVERY_COLUMNS: &str = "seq, id, webhook_id, event_id, event_type, type, source, status, \
     status_code, attempt, cycle_attempt, error, created_at";
const DELIVERY: &str = "SELECT seq, id, webhook_id, event_id, event_type, type, source, status, \
     status_code, attempt, cycle_attempt, error, created_at FROM webhook_deliveries";

fn delivery_of(row: &Row<'_>) -> rusqlite::Result<Delivery> {
    let status: String = row.get(7)?;
    Ok(Delivery {
        seq: row.get(0)?,
        id: row.get(1)?,
        webhook_id: row.get(2)?,
        event_id: row.get(3)?,
        event_type: row.get(4)?,
        type_id: row.get(5)?,
        source: row.get(6)?,
        status: Status::read(&status).ok_or_else(|| {
            rusqlite::Error::InvalidColumnType(7, "status".into(), rusqlite::types::Type::Text)
        })?,
        status_code: row.get(8)?,
        attempt: row.get(9)?,
        cycle_attempt: row.get(10)?,
        error: row.get(11)?,
        created_at: row.get(12)?,
    })
}

pub struct Queued<'a> {
    pub id: &'a str,
    pub unsent: Option<&'a str>,
    pub webhook_id: &'a str,
    pub event_id: i64,
    pub event_type: &'a str,
    pub type_id: &'a str,
    pub source: &'a str,
    pub payload: &'a str,
    pub event_fingerprint: &'a str,
    pub due_at: i64,
    pub at: &'a str,
}

pub fn queue(tx: &Transaction<'_>, queued: &Queued<'_>) -> Result<bool> {
    let added = tx.execute(
        "INSERT INTO webhook_deliveries (id, webhook_id, event_id, event_type, type, source, \
         payload, event_fingerprint, status, error, due_at, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, CASE WHEN ?10 IS NULL THEN ?7 END, ?11, \
         CASE WHEN ?10 IS NULL THEN 'pending' ELSE 'canceled' END, ?10, ?8, ?9, ?9) \
         ON CONFLICT (webhook_id, event_id) DO NOTHING",
        params![
            queued.id,
            queued.webhook_id,
            queued.event_id,
            queued.event_type,
            queued.type_id,
            queued.source,
            queued.payload,
            Stamp::from_ms(queued.due_at)?,
            queued.at,
            queued.unsent,
            queued.event_fingerprint,
        ],
    )?;
    Ok(added == 1)
}

pub fn backlog(tx: &Transaction<'_>, webhook_id: &str) -> Result<(i64, i64)> {
    Ok(tx
        .prepare_cached("SELECT pending, pending_bytes FROM webhooks WHERE id = ?1")?
        .query_row([webhook_id], |row| Ok((row.get(0)?, row.get(1)?)))?)
}

pub fn failing(tx: &Transaction<'_>) -> Result<Vec<(String, String)>> {
    let mut statement = tx.prepare(
        "SELECT id, failing_since FROM webhooks WHERE active = 1 AND failing_since IS NOT NULL \
         ORDER BY failing_since, id",
    )?;
    let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn delivery(tx: &Transaction<'_>, webhook_id: &str, id: &str) -> Result<Option<Delivery>> {
    Ok(tx
        .query_row(
            &format!("{DELIVERY} WHERE webhook_id = ?1 AND id = ?2"),
            [webhook_id, id],
            delivery_of,
        )
        .optional()?)
}

pub struct Pending {
    pub delivery: Delivery,
    pub payload: String,
    pub event_fingerprint: String,
}

pub fn pending(tx: &Transaction<'_>, id: &str) -> Result<Option<Pending>> {
    Ok(tx
        .query_row(
            &format!(
                "SELECT {DELIVERY_COLUMNS}, payload, event_fingerprint FROM webhook_deliveries \
                 WHERE id = ?1 AND status = 'pending'"
            ),
            [id],
            |row| {
                Ok(Pending {
                    delivery: delivery_of(row)?,
                    payload: row.get(13)?,
                    event_fingerprint: row.get(14)?,
                })
            },
        )
        .optional()?)
}

pub fn pending_of(tx: &Transaction<'_>, webhook_id: &str) -> Result<Vec<Delivery>> {
    let mut statement = tx.prepare(&format!(
        "{DELIVERY} WHERE webhook_id = ?1 AND status = 'pending' ORDER BY seq"
    ))?;
    let rows = statement.query_map([webhook_id], delivery_of)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn page(
    tx: &Transaction<'_>,
    webhook_id: &str,
    before: Option<i64>,
    limit: i64,
) -> Result<Vec<Delivery>> {
    let mut statement = tx.prepare(&format!(
        "{DELIVERY} WHERE webhook_id = ?1 AND (?2 IS NULL OR seq < ?2) ORDER BY seq DESC LIMIT ?3"
    ))?;
    let rows = statement.query_map(params![webhook_id, before, limit], delivery_of)?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

const MAKER: &str = "SELECT id, CASE WHEN key_id IS NOT NULL THEN 'key:' || key_id \
     ELSE 'grant:' || grant_id END AS maker FROM webhooks";

pub struct Due {
    pub id: String,
    pub maker: String,
}

fn due_rows() -> String {
    format!(
        "SELECT d.seq, d.id, d.webhook_id, d.due_at, m.maker FROM webhook_deliveries d \
         JOIN ({MAKER}) m ON m.id = d.webhook_id WHERE d.status = 'pending' AND d.due_at <= ?1"
    )
}

pub fn due(
    tx: &Transaction<'_>,
    now_ms: i64,
    busy: &[String],
    holding: &[String],
    share: usize,
    limit: usize,
    beyond_share: usize,
) -> Result<Vec<Due>> {
    let busy =
        serde_json::to_string(busy).map_err(|_| Refusal::internal("a list did not print"))?;
    let holding =
        serde_json::to_string(holding).map_err(|_| Refusal::internal("a list did not print"))?;
    let mut statement = tx.prepare_cached(&format!(
        "WITH due AS ({}), \
         span AS (SELECT MIN(maker) AS lo, MAX(maker) AS hi FROM due), \
         heads AS (SELECT seq, id, due_at, maker, ROW_NUMBER() OVER \
         (PARTITION BY maker ORDER BY due_at, seq) AS place \
         FROM (SELECT seq, id, due_at, maker, ROW_NUMBER() OVER \
         (PARTITION BY webhook_id ORDER BY due_at, seq) AS turn FROM due \
         WHERE webhook_id NOT IN (SELECT webhook_id FROM webhook_deliveries \
         WHERE id IN (SELECT value FROM json_each(?2)))) WHERE turn = 1), \
         shared AS (SELECT seq, id, due_at, maker, place, ?4 - (SELECT COUNT(*) FROM json_each(?3) \
         WHERE value = heads.maker) AS room FROM heads), \
         picked AS (SELECT seq, id, due_at, maker, place > room AS past FROM shared, span \
         WHERE place <= room OR (lo = maker AND hi = maker)), \
         ranked AS (SELECT seq, id, maker, past, ROW_NUMBER() OVER (ORDER BY past, due_at, seq) AS n \
         FROM picked) \
         SELECT id, maker FROM ranked \
         WHERE NOT past OR n <= ?6 ORDER BY n LIMIT ?5",
        due_rows()
    ))?;
    let share = i64::try_from(share).unwrap_or(i64::MAX);
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let beyond_share = i64::try_from(beyond_share).unwrap_or(i64::MAX);
    let now = Stamp::from_ms(now_ms)?;
    let rows = statement.query_map(
        params![now, busy, holding, share, limit, beyond_share],
        |row| {
            Ok(Due {
                id: row.get(0)?,
                maker: row.get(1)?,
            })
        },
    )?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn next_due(tx: &Transaction<'_>, now_ms: i64, busy: &[String]) -> Result<Option<i64>> {
    let busy =
        serde_json::to_string(busy).map_err(|_| Refusal::internal("a list did not print"))?;
    let next: Option<Stamp> = tx.query_row(
        "SELECT MIN(due_at) FROM webhook_deliveries WHERE status = 'pending' AND due_at > ?1 \
         AND webhook_id NOT IN (SELECT webhook_id FROM webhook_deliveries \
         WHERE id IN (SELECT value FROM json_each(?2)))",
        params![Stamp::from_ms(now_ms)?, busy],
        |row| row.get(0),
    )?;
    Ok(next.map(Stamp::ms))
}

pub fn cancel(tx: &Transaction<'_>, id: &str, error: &str, at: &str) -> Result<()> {
    tx.execute(
        "UPDATE webhook_deliveries SET status = 'canceled', error = ?2, updated_at = ?3, \
         payload = NULL WHERE id = ?1 AND status = 'pending'",
        params![id, error, at],
    )?;
    Ok(())
}

/// Redelivery needs the payload. An unsent failure starts no Attention timer.
pub fn fail_unsent(tx: &Transaction<'_>, id: &str, error: &str, at: &str) -> Result<()> {
    tx.execute(
        "UPDATE webhook_deliveries SET status = 'failed', error = ?2, updated_at = ?3 \
         WHERE id = ?1 AND status = 'pending'",
        params![id, error, at],
    )?;
    Ok(())
}

pub fn cancel_all(tx: &Transaction<'_>, webhook_id: &str, error: &str, at: &str) -> Result<()> {
    tx.execute(
        "UPDATE webhook_deliveries SET status = 'canceled', error = ?2, updated_at = ?3, \
         payload = NULL WHERE webhook_id = ?1 AND status = 'pending'",
        params![webhook_id, error, at],
    )?;
    Ok(())
}

pub struct Recorded<'a> {
    pub status: Status,
    pub status_code: Option<u16>,
    pub error: Option<&'a str>,
    pub due_at: i64,
}

/// Only a delivery still pending takes the outcome, so one settled while it was attempted stays settled.
pub fn record(tx: &Transaction<'_>, id: &str, recorded: &Recorded<'_>, at: &str) -> Result<()> {
    let changed = tx.execute(
        "UPDATE webhook_deliveries SET status = ?2, status_code = ?3, error = ?4, due_at = ?5, \
         attempt = attempt + 1, cycle_attempt = cycle_attempt + 1, updated_at = ?6, \
         payload = CASE WHEN ?2 = 'succeeded' THEN NULL ELSE payload END \
         WHERE id = ?1 AND status = 'pending'",
        params![
            id,
            recorded.status.wire(),
            recorded.status_code,
            recorded.error,
            Stamp::from_ms(recorded.due_at)?,
            at
        ],
    )?;
    if changed == 1 {
        tx.execute(
            "UPDATE webhooks SET failing_since = CASE WHEN ?2 = 'succeeded' THEN NULL \
             ELSE COALESCE(failing_since, ?3) END \
             WHERE id = (SELECT webhook_id FROM webhook_deliveries WHERE id = ?1)",
            params![id, recorded.status.wire(), at],
        )?;
    }
    Ok(())
}

pub fn failed_with(
    tx: &Transaction<'_>,
    webhook_id: &str,
    error: &str,
    since: Option<&str>,
) -> Result<Vec<(i64, i64)>> {
    let mut statement = tx.prepare(
        "SELECT seq, COALESCE(octet_length(payload), 0) FROM webhook_deliveries \
         WHERE webhook_id = ?1 AND status = 'failed' AND error = ?2 \
         AND (?3 IS NULL OR created_at >= ?3) ORDER BY seq",
    )?;
    let rows = statement.query_map(params![webhook_id, error, since], |row| {
        Ok((row.get(0)?, row.get(1)?))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub fn redeliver(tx: &Transaction<'_>, seq: i64, due_at: i64, at: &str) -> Result<()> {
    tx.execute(
        "UPDATE webhook_deliveries SET status = 'pending', cycle_attempt = 0, due_at = ?2, \
         updated_at = ?3 WHERE seq = ?1 AND status = 'failed'",
        params![seq, Stamp::from_ms(due_at)?, at],
    )?;
    Ok(())
}

pub const UNREAD_DELIVERIES: Unread<'static> = Unread {
    table: "webhook_deliveries",
    time: "created_at",
    scope: "status <> 'pending'",
};

pub fn expire(tx: &Transaction<'_>, before: &str, limit: i64) -> Result<i64> {
    let removed = tx.execute(
        &format!(
            "DELETE FROM webhook_deliveries WHERE seq IN (SELECT seq FROM webhook_deliveries \
             WHERE status <> 'pending' AND {} AND created_at < ?1 ORDER BY created_at LIMIT ?2)",
            readable("created_at")
        ),
        params![before, limit],
    )?;
    Ok(removed as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn due_takes_one_turn_per_subscription_and_shares_attempts_between_makers() {
        let mut db = baseline();
        let tx = db.transaction().unwrap();
        tx.execute_batch(&format!(
            "{} {}",
            webhooks(&[
                ("a", "k1", ""),
                ("b", "k1", ""),
                ("c", "k1", ""),
                ("d", "", "g1")
            ]),
            deliveries(&[
                (1, "a", "pending", 0),
                (2, "a", "pending", 0),
                (3, "b", "pending", 0),
                (4, "c", "pending", 5),
                (5, "d", "pending", 1),
            ])
        ))
        .unwrap();
        let seqs = |found: Vec<Due>| {
            found
                .into_iter()
                .map(|due| seq_of(&due.id))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            seqs(due(&tx, 1, &[], &[], 8, 10, 10).unwrap()),
            vec![1, 3, 5]
        );
        assert_eq!(seqs(due(&tx, 1, &[], &[], 8, 1, 10).unwrap()), vec![1]);
        assert_eq!(
            seqs(due(&tx, 1, &ids(&[1]), &[], 8, 10, 10).unwrap()),
            vec![3, 5]
        );
        assert_eq!(seqs(due(&tx, 1, &[], &[], 1, 10, 10).unwrap()), vec![1, 5]);
        let held = ["key:k1".to_string()];
        assert_eq!(seqs(due(&tx, 1, &[], &held, 1, 10, 10).unwrap()), vec![5]);
        assert_eq!(
            seqs(due(&tx, 1, &[], &held, 2, 10, 10).unwrap()),
            vec![1, 5]
        );
        assert_eq!(
            seqs(due(&tx, 0, &[], &[], 1, 10, 10).unwrap()),
            vec![1, 3],
            "a maker no other maker waits behind may pass its share"
        );
        assert_eq!(
            seqs(due(&tx, 1, &ids(&[1, 3]), &held, 1, 10, 10).unwrap()),
            vec![5],
            "the busy subscriptions of another maker keep the share"
        );
        assert_eq!(next_due(&tx, 1, &ids(&[1, 3])).unwrap(), Some(5));
        assert_eq!(
            next_due(&tx, 1, &ids(&[1, 3, 4])).unwrap(),
            None,
            "a delivery already due waits for an attempt to end, and a busy subscription for its own"
        );
    }

    #[test]
    fn a_delivery_failed_unsent_leaves_failing_since_unset() {
        let mut db = baseline();
        let tx = db.transaction().unwrap();
        tx.execute_batch(&format!(
            "{} {}",
            webhooks(&[("a", "k1", "")]),
            deliveries(&[(1, "a", "pending", 0)])
        ))
        .unwrap();
        fail_unsent(&tx, "d1", "unreadable", "2026-01-02T00:00:00.000Z").unwrap();
        let (status, since): (String, Option<String>) = tx
            .query_row(
                "SELECT d.status, w.failing_since FROM webhook_deliveries d \
                 JOIN webhooks w ON w.id = d.webhook_id WHERE d.id = 'd1'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(status, "failed");
        assert_eq!(since, None);
    }

    #[test]
    fn due_lets_a_maker_nobody_waits_behind_pass_its_share_within_the_room_beyond_it() {
        let held = ["key:k1".to_string(), "key:k1".to_string()];
        let ask = |rows: &[(i64, &str, &str, i64)], beyond_share: usize| {
            let mut db = baseline();
            let tx = db.transaction().unwrap();
            tx.execute_batch(&format!(
                "{} {}",
                webhooks(&[
                    ("a", "k1", ""),
                    ("b", "k1", ""),
                    ("c", "", "g1"),
                    ("d", "k2", ""),
                    ("e", "k1", ""),
                ]),
                deliveries(rows)
            ))
            .unwrap();
            let started: Vec<i64> = due(&tx, 10, &[], &held, 2, 10, beyond_share)
                .unwrap()
                .into_iter()
                .map(|due| seq_of(&due.id))
                .collect();
            let next = next_due(&tx, 10, &ids(&started)).unwrap();
            (started, next)
        };
        let alone: &[(i64, &str, &str, i64)] = &[
            (1, "a", "pending", 0),
            (2, "b", "pending", 0),
            (3, "e", "pending", 0),
            (4, "d", "pending", 50),
        ];
        assert_eq!(
            ask(alone, 10),
            (vec![1, 2, 3], Some(50)),
            "one maker passes its share, and its later delivery keeps a timer"
        );
        assert_eq!(
            ask(alone, 2),
            (vec![1, 2], Some(50)),
            "a maker alone starts past its share only within the room beyond it"
        );
        assert_eq!(
            ask(alone, 0),
            (vec![], Some(50)),
            "a maker alone starts nothing past its share when there is no room beyond it"
        );
        assert_eq!(
            ask(
                &[
                    (1, "a", "pending", 0),
                    (2, "b", "pending", 0),
                    (3, "c", "pending", 0),
                    (4, "a", "pending", 50),
                ],
                10,
            ),
            (vec![3], Some(50)),
            "another maker with a delivery due keeps a full maker to its share"
        );
        assert_eq!(
            ask(
                &[
                    (1, "a", "pending", 0),
                    (2, "b", "pending", 0),
                    (3, "c", "pending", 50),
                    (4, "d", "pending", 0),
                    (5, "d", "pending", 0),
                ],
                10,
            ),
            (vec![4], Some(50)),
            "of three makers, the one within its share passes and the full one waits"
        );
        assert_eq!(
            ask(
                &[
                    (1, "a", "pending", 0),
                    (2, "b", "succeeded", 0),
                    (3, "c", "pending", 50),
                ],
                10,
            ),
            (vec![1], Some(50)),
            "a settled delivery is not one due"
        );
    }

    #[test]
    fn a_due_time_that_does_not_read_is_refused() {
        let mut db = baseline();
        let tx = db.transaction().unwrap();
        tx.execute_batch(&webhooks(&[("a", "k1", "")])).unwrap();
        tx.execute_batch(&deliveries(&[(1, "a", "pending", 0)]))
            .unwrap();
        tx.execute("UPDATE webhook_deliveries SET due_at = 'soon'", [])
            .unwrap();
        assert!(next_due(&tx, 0, &[]).is_err());
    }

    const KEY: &str = "INSERT INTO api_keys (id, hash, label, source, permissions, \
         type_permissions, edge_permissions, extension_permissions, metadata_permissions, \
         profile_permissions, created_at) VALUES ('k1', 'k1', 'k1', 'k1', '[]', '{}', '{}', '{}', \
         '{}', '{}', '2026-01-01T00:00:00.000Z');";

    #[test]
    fn the_backlog_counts_follow_every_change_to_a_delivery() {
        let mut db = baseline();
        db.pragma_update(None, "foreign_keys", true).unwrap();
        let tx = db.transaction().unwrap();
        tx.execute_batch(KEY).unwrap();
        tx.execute_batch(&webhooks(&[("a", "k1", ""), ("b", "k1", "")]))
            .unwrap();
        let at = "2026-01-01T00:00:00.000Z";
        let rows = |hook: &str| -> (i64, i64) {
            tx.query_row(
                "SELECT COUNT(*), COALESCE(SUM(octet_length(payload)), 0) FROM webhook_deliveries \
                 WHERE webhook_id = ?1 AND status = 'pending'",
                [hook],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
        };
        let agrees = |step: &str| {
            for hook in ["a", "b"] {
                assert_eq!(backlog(&tx, hook).unwrap(), rows(hook), "{step}, {hook}");
            }
        };
        let put = |id: &str, hook: &str, event_id: i64, payload: &str, unsent: Option<&str>| {
            queue(
                &tx,
                &Queued {
                    id,
                    unsent,
                    webhook_id: hook,
                    event_id,
                    event_type: "item.created",
                    type_id: "core.note",
                    source: "test",
                    payload,
                    event_fingerprint: "0123456789abcdef0123456789abcdef",
                    due_at: 0,
                    at,
                },
            )
            .unwrap()
        };
        assert!(put("d1", "a", 1, "{\"é\":1}", None));
        assert!(put("d2", "a", 2, "{}", None));
        assert!(put("d3", "a", 3, "[1,2,3]", None));
        assert!(put("d4", "b", 1, "{\"b\":true}", None));
        assert!(
            !put("d5", "a", 1, "{\"again\":1}", None),
            "a repeat is not queued"
        );
        assert!(put("d6", "a", 4, "{\"full\":1}", Some("full")));
        agrees("queued");
        assert_eq!(backlog(&tx, "a").unwrap(), (3, 8 + 2 + 7));
        let outcome = |status, due_at| Recorded {
            status,
            status_code: None,
            error: Some("HTTP 503"),
            due_at,
        };
        record(&tx, "d1", &outcome(Status::Pending, 5), at).unwrap();
        agrees("retried");
        record(&tx, "d1", &outcome(Status::Succeeded, 5), at).unwrap();
        agrees("succeeded");
        record(&tx, "d2", &outcome(Status::Failed, 5), at).unwrap();
        agrees("failed");
        record(&tx, "d2", &outcome(Status::Failed, 5), at).unwrap();
        agrees("a settled delivery takes no outcome");
        redeliver(&tx, seq_by_id(&tx, "d2"), 6, at).unwrap();
        agrees("redelivered");
        cancel(&tx, "d3", "gone", at).unwrap();
        agrees("canceled");
        assert_eq!(expire(&tx, "2027-01-01T00:00:00.000Z", 100).unwrap(), 3);
        agrees("expired");
        assert_eq!(backlog(&tx, "a").unwrap(), (1, 2));
        cancel_all(&tx, "a", "off", at).unwrap();
        agrees("all canceled");
        assert!(put("d7", "b", 2, "{}", None));
        tx.execute("DELETE FROM webhooks WHERE id = 'a'", [])
            .unwrap();
        assert_eq!(backlog(&tx, "b").unwrap(), rows("b"), "another's delete");
        tx.execute("DELETE FROM api_keys WHERE id = 'k1'", [])
            .unwrap();
        assert_eq!(rows("b"), (0, 0), "the deliveries went with their key");
    }

    /// A database at schema version 14, holding the key `k1`.
    fn before_backlog() -> rusqlite::Connection {
        use crate::db::migrate::MIGRATIONS;
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.pragma_update(None, "foreign_keys", false).unwrap();
        for migration in MIGRATIONS.iter().filter(|migration| migration.version < 15) {
            db.execute_batch(migration.sql).unwrap();
        }
        db.execute_batch(KEY).unwrap();
        db.execute(
            "INSERT INTO instance (key, value) VALUES ('cursor_secret', 'the secret')",
            [],
        )
        .unwrap();
        db
    }

    fn upgraded(db: &mut rusqlite::Connection) {
        let sealer = crate::settings::sealed::Sealer::for_tests();
        crate::db::migrate::upgrade(db, crate::db::migrate::MIGRATIONS, 14, &sealer, &|_| {})
            .unwrap();
    }

    fn attempted(db: &rusqlite::Connection, first: i64, rows: &[(&str, &str, i64, &str)]) {
        for (seq, (hook, status, cycle, at)) in (first..).zip(rows.iter()) {
            let payload = if *status == "pending" || *status == "failed" {
                "'{}'"
            } else {
                "NULL"
            };
            db.execute(
                &format!(
                    "INSERT INTO webhook_deliveries (seq, id, webhook_id, event_id, event_type, type, \
                     source, payload, status, attempt, cycle_attempt, due_at, created_at, updated_at) \
                     VALUES (?1, 'd' || ?1, ?2, ?1, 'item.created', 'core.note', 'test', {payload}, \
                     ?3, ?4, ?4, ?5, '2026-01-01T00:00:00.000Z', ?5)"
                ),
                params![seq, hook, status, cycle, at],
            )
            .unwrap();
        }
    }

    #[test]
    fn an_upgrade_counts_the_backlog_each_subscription_already_holds() {
        let mut db = before_backlog();
        db.execute_batch(&webhooks(&[("a", "k1", ""), ("b", "k1", "")]))
            .unwrap();
        db.execute_batch(&deliveries(&[
            (1, "a", "pending", 0),
            (2, "a", "pending", 0),
            (3, "a", "succeeded", 0),
            (4, "b", "failed", 0),
        ]))
        .unwrap();
        upgraded(&mut db);
        let tx = db.transaction().unwrap();
        assert_eq!(backlog(&tx, "a").unwrap(), (2, 4));
        assert_eq!(backlog(&tx, "b").unwrap(), (0, 0));
        assert_eq!(failing(&tx).unwrap(), vec![]);
    }

    #[test]
    fn an_upgrade_starts_no_failure_and_the_next_recorded_failure_does() {
        let mut db = before_backlog();
        db.execute_batch(&webhooks(&[("failing", "k1", ""), ("recovered", "k1", "")]))
            .unwrap();
        // Expiry by creation time can keep a newer failure and drop an older success.
        attempted(
            &db,
            1,
            &[
                ("failing", "failed", 8, "2026-01-02T00:00:00.000Z"),
                ("failing", "pending", 1, "2026-01-04T00:00:00.000Z"),
                ("recovered", "failed", 8, "2026-01-03T00:00:00.000Z"),
            ],
        );
        upgraded(&mut db);
        let tx = db.transaction().unwrap();
        assert_eq!(failing(&tx).unwrap(), vec![]);
        let failed = Recorded {
            status: Status::Pending,
            status_code: Some(503),
            error: Some("HTTP 503"),
            due_at: 0,
        };
        record(&tx, "d2", &failed, "2026-01-06T00:00:00.000Z").unwrap();
        assert_eq!(
            failing(&tx).unwrap(),
            vec![(
                "failing".to_string(),
                "2026-01-06T00:00:00.000Z".to_string()
            )]
        );
    }

    fn seq_by_id(tx: &Transaction<'_>, id: &str) -> i64 {
        tx.query_row(
            "SELECT seq FROM webhook_deliveries WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .unwrap()
    }

    #[test]
    fn a_subscription_fails_from_its_first_failed_attempt_until_one_succeeds_or_it_changes() {
        let mut db = baseline();
        let tx = db.transaction().unwrap();
        tx.execute_batch(&webhooks(&[("a", "k1", "")])).unwrap();
        tx.execute("UPDATE webhooks SET secret_tail = 'cret'", [])
            .unwrap();
        tx.execute_batch(&deliveries(&[
            (1, "a", "pending", 0),
            (2, "a", "pending", 0),
        ]))
        .unwrap();
        let since = || failing(&tx).unwrap();
        let outcome = |status| Recorded {
            status,
            status_code: None,
            error: None,
            due_at: 0,
        };
        record(
            &tx,
            "d1",
            &outcome(Status::Pending),
            "2026-01-02T00:00:00.000Z",
        )
        .unwrap();
        record(
            &tx,
            "d1",
            &outcome(Status::Failed),
            "2026-01-03T00:00:00.000Z",
        )
        .unwrap();
        assert_eq!(
            since(),
            vec![("a".to_string(), "2026-01-02T00:00:00.000Z".to_string())]
        );
        record(
            &tx,
            "d2",
            &outcome(Status::Succeeded),
            "2026-01-04T00:00:00.000Z",
        )
        .unwrap();
        assert_eq!(since(), vec![]);
        tx.execute(
            "UPDATE webhook_deliveries SET status = 'pending' WHERE id = 'd1'",
            [],
        )
        .unwrap();
        record(
            &tx,
            "d1",
            &outcome(Status::Pending),
            "2026-01-05T00:00:00.000Z",
        )
        .unwrap();
        let mut hook = by_id(&tx, "a", None).unwrap().unwrap();
        hook.updated_at = "2026-01-06T00:00:00.000Z".to_string();
        update(&tx, &hook).unwrap();
        assert_eq!(
            since().len(),
            1,
            "a change that keeps the url and active keeps it"
        );
        hook.active = false;
        update(&tx, &hook).unwrap();
        hook.active = true;
        update(&tx, &hook).unwrap();
        assert_eq!(since(), vec![], "turning it off and on starts afresh");
    }

    #[test]
    fn version_advances_only_with_what_an_owner_configures() {
        let mut db = baseline();
        let tx = db.transaction().unwrap();
        tx.execute_batch(&webhooks(&[("a", "k1", "")])).unwrap();
        tx.execute("UPDATE webhooks SET secret_tail = 'cret'", [])
            .unwrap();
        tx.execute_batch(&deliveries(&[(1, "a", "pending", 0)]))
            .unwrap();
        let held = |tx: &Transaction<'_>| by_id(tx, "a", None).unwrap().unwrap();
        assert_eq!(held(&tx).version, 1);
        let mut hook = held(&tx);
        hook.updated_at = "2026-01-02T00:00:00.000Z".to_string();
        update(&tx, &hook).unwrap();
        let same = held(&tx);
        assert_eq!(same.version, 1, "a change that changes nothing");
        assert_eq!(same.updated_at, "2026-01-01T00:00:00.000Z");
        record(
            &tx,
            "d1",
            &Recorded {
                status: Status::Failed,
                status_code: None,
                error: None,
                due_at: 0,
            },
            "2026-01-03T00:00:00.000Z",
        )
        .unwrap();
        assert_eq!(held(&tx).version, 1, "a delivery outcome");
        hook.type_filter = Some("core.note".to_string());
        update(&tx, &hook).unwrap();
        assert_eq!(held(&tx).version, 2, "a type filter");
        hook.active = false;
        hook.events = vec!["item.created".to_string()];
        update(&tx, &hook).unwrap();
        let changed = held(&tx);
        assert_eq!(changed.version, 3, "several fields advance it once");
        assert_eq!(changed.updated_at, "2026-01-02T00:00:00.000Z");
    }

    /// An empty database made from the baseline, with no foreign keys so a test need not make each maker.
    fn baseline() -> rusqlite::Connection {
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.pragma_update(None, "foreign_keys", false).unwrap();
        crate::db::migrate::make_all(&db).unwrap();
        db
    }

    fn webhooks(rows: &[(&str, &str, &str)]) -> String {
        let maker = |id: &str| {
            if id.is_empty() {
                "NULL".to_string()
            } else {
                format!("'{id}'")
            }
        };
        let values = rows
            .iter()
            .map(|(id, key, grant)| {
                format!(
                    "('{id}', 'https://hooks.example/{id}', '[]', NULL, 'secret', 1, {}, {}, 0, \
                     '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z')",
                    maker(key),
                    maker(grant)
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "INSERT INTO webhooks (id, url, events, type_filter, secret, \
             active, key_id, grant_id, starts_after, created_at, updated_at) VALUES {values};"
        )
    }

    fn deliveries(rows: &[(i64, &str, &str, i64)]) -> String {
        let values = rows
            .iter()
            .map(|(seq, id, status, ms)| {
                let due = Stamp::from_ms(*ms).unwrap().text();
                format!(
                    "({seq}, 'd{seq}', '{id}', {seq}, 'item.created', 'core.note', 'test', '{{}}', \
                     '{status}', '{due}', '{due}', '{due}')"
                )
            })
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "INSERT INTO webhook_deliveries (seq, id, webhook_id, event_id, event_type, type, \
             source, payload, status, due_at, created_at, updated_at) VALUES {values};"
        )
    }

    fn ids(seqs: &[i64]) -> Vec<String> {
        seqs.iter().map(|seq| format!("d{seq}")).collect()
    }

    fn seq_of(id: &str) -> i64 {
        id.trim_start_matches('d').parse().unwrap()
    }
}
