//! The stages of the credential clean-up that deal with sign-in rows. Each write is bounded and
//! each stage stops between two of them when told to.

use std::sync::Arc;

use rusqlite::{Transaction, params};
use serde_json::json;

use super::{DEVICE_CODE_SECONDS, MS_PER_SECOND, grant};
use crate::app::access::Caller;
use crate::app::auth::{claim, passkeys, session};
use crate::app::clock::{Stamp, Unread, readable};
use crate::app::connector_control;
use crate::app::housekeeping::{Run, drain};
use crate::app::mcp::confirm;
use crate::app::refusal::Result;
use crate::app::{App, stored};
use crate::db::Write;
use crate::settings::registry::{
    GRANT_INACTIVITY_DAYS, REVOKED_GRANT_RETENTION_DAYS, Setting, UNAPPROVED_APP_RETENTION_HOURS,
};

const BATCH: i64 = 200;
pub(super) const MS_PER_DAY: i64 = 86_400_000;
const MS_PER_HOUR: i64 = 3_600_000;
const CLIENTS_PURGED: &str = "auth.clients.purged";
const GRANTS_PURGED: &str = "auth.grants.purged";
const GRANT_RETIRED: &str = "auth.grant.retired";

fn idle_consents() -> String {
    let last = "COALESCE(last_used_at, updated_at)";
    format!(
        "SELECT client_id, owner_id FROM oauth_consents WHERE withdrawn_at IS NULL \
         AND {} AND {last} < ?1 LIMIT ?2",
        readable(last)
    )
}

fn withdrawn_consents() -> String {
    format!(
        "SELECT client_id, owner_id FROM oauth_consents \
         WHERE {} AND withdrawn_at < ?1 LIMIT ?2",
        readable("withdrawn_at")
    )
}

const fn expires(table: &'static str) -> Unread<'static> {
    Unread {
        table,
        time: "expires_at",
        scope: "1",
    }
}

const UNREAD_CODES: Unread<'static> = expires("oauth_codes");
const UNREAD_DEVICE_CODES: Unread<'static> = expires("oauth_device_codes");
const UNREAD_ACCESS_TOKENS: Unread<'static> = expires("oauth_access_tokens");
const UNREAD_REFRESH_TOKENS: Unread<'static> = expires("oauth_refresh_tokens");

const IDLE_UNREAD: [Unread<'static>; 1] = [Unread {
    table: "oauth_consents",
    time: "COALESCE(last_used_at, updated_at)",
    scope: "withdrawn_at IS NULL",
}];
const WITHDRAWN_UNREAD: [Unread<'static>; 1] = [Unread {
    table: "oauth_consents",
    time: "withdrawn_at",
    scope: "1",
}];
const CLIENT_UNREAD: [Unread<'static>; 2] = [
    Unread {
        table: "oauth_clients",
        time: "created_at",
        scope: "1",
    },
    Unread {
        table: "oauth_clients",
        time: "offered_at",
        scope: "1",
    },
];
/// Swept only in passing by the writes that make them, so this stage reports them.
const SWEPT_IN_PASSING: [Unread<'static>; 2] = [passkeys::UNREAD_ANSWERED, confirm::UNREAD];

/// Once a stage is done, what it kept past the cutoff is only what it could not judge.
async fn report_kept(
    app: &Arc<App>,
    run: &Run,
    cutoff: Cutoff,
    unread: impl IntoIterator<Item = Unread<'static>> + Send + 'static,
) -> Result<()> {
    let (live, job) = (app.clone(), run.job);
    let kept = app
        .db
        .read(move |tx| {
            let before = match cutoff {
                Cutoff::At(at) => Some(at),
                Cutoff::Kept(retention) => cutoff_of(tx, &live, retention)?,
            };
            match before {
                Some(_) => unread
                    .into_iter()
                    .map(|unread| unread.report(tx, job, []))
                    .sum(),
                None => Ok(0),
            }
        })
        .await?;
    run.kept_unread(kept);
    Ok(())
}

#[derive(Clone, Copy)]
struct Retention {
    setting: Setting<u64>,
    unit_ms: i64,
}

const CLIENTS_KEPT: Retention = Retention {
    setting: UNAPPROVED_APP_RETENTION_HOURS,
    unit_ms: MS_PER_HOUR,
};
const IDLE_GRANTS_KEPT: Retention = Retention {
    setting: GRANT_INACTIVITY_DAYS,
    unit_ms: MS_PER_DAY,
};
const REVOKED_GRANTS_KEPT: Retention = Retention {
    setting: REVOKED_GRANT_RETENTION_DAYS,
    unit_ms: MS_PER_DAY,
};

enum Cutoff {
    At(Stamp),
    Kept(Retention),
}

/// Read from `tx`, since the live settings lag a change the writer has committed.
fn cutoff_of(tx: &Transaction<'_>, app: &App, retention: Retention) -> Result<Option<Stamp>> {
    let units = stored::deciding(tx, &app.settings.seeds(), retention.setting)?;
    if units == 0 {
        return Ok(None);
    }
    let kept = i64::try_from(units)
        .unwrap_or(i64::MAX)
        .saturating_mul(retention.unit_ms);
    Ok(app.clock.judging().and_then(|now| now.earlier_by(kept)))
}

fn consents_in(
    tx: &Transaction<'_>,
    query: &str,
    cutoff: Stamp,
    limit: i64,
) -> Result<Vec<(String, String)>> {
    let mut found = tx.prepare(query)?;
    Ok(found
        .query_map(params![cutoff, limit], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

/// So a run with nothing to do takes no write.
async fn any_consent(app: &Arc<App>, query: fn() -> String, retention: Retention) -> Result<bool> {
    let live = app.clone();
    app.db
        .read(move |tx| match cutoff_of(tx, &live, retention)? {
            Some(cutoff) => Ok(!consents_in(tx, &query(), cutoff, 1)?.is_empty()),
            None => Ok(false),
        })
        .await
}

async fn idle_clients(app: &Arc<App>) -> Result<i64> {
    let live = app.clone();
    app.write(&Caller::Server, CLIENTS_PURGED, move |unit| {
        let Some(cutoff) = cutoff_of(unit.tx(), &live, CLIENTS_KEPT)? else {
            return Ok(0);
        };
        let offered = "COALESCE(offered_at, created_at)";
        let count = unit.tx().execute(
            &format!(
                "DELETE FROM oauth_clients WHERE client_id IN ( \
             SELECT client_id FROM oauth_clients AS c \
             WHERE {} AND created_at < ?1 AND {} AND {offered} < ?1 \
             AND NOT EXISTS (SELECT 1 FROM oauth_consents AS x \
                             WHERE x.client_id = c.client_id) \
             AND NOT EXISTS (SELECT 1 FROM oauth_access_tokens AS x \
                             WHERE x.client_id = c.client_id) \
             AND NOT EXISTS (SELECT 1 FROM oauth_refresh_tokens AS x \
                             WHERE x.client_id = c.client_id) \
             LIMIT ?2)",
                readable("created_at"),
                readable(offered)
            ),
            params![cutoff, BATCH],
        )?;
        if count > 0 {
            unit.audit_set(
                "oauth_client",
                Some(json!({ "count": count, "cutoff": cutoff })),
            )?;
        }
        Ok(i64::try_from(count).unwrap_or(i64::MAX))
    })
    .await
}

/// Anything a client holds spares it.
pub async fn remove_idle_clients(app: &Arc<App>, run: &Run) -> Result<(i64, bool)> {
    let (taken, done) = drain(run, BATCH, || idle_clients(app)).await?;
    if done {
        let cutoff = Cutoff::Kept(CLIENTS_KEPT);
        report_kept(app, run, cutoff, CLIENT_UNREAD).await?;
    }
    Ok((taken, done))
}

async fn retire_one(app: &Arc<App>) -> Result<i64> {
    if !any_consent(app, idle_consents, IDLE_GRANTS_KEPT).await? {
        return Ok(0);
    }
    let (live, cache) = (app.clone(), app.catalog_handle());
    app.write(&Caller::Server, GRANT_RETIRED, move |unit| {
        let Some(cutoff) = cutoff_of(unit.tx(), &live, IDLE_GRANTS_KEPT)? else {
            return Ok(0);
        };
        let idle = consents_in(unit.tx(), &idle_consents(), cutoff, 1)?;
        for (client_id, owner_id) in &idle {
            grant::end(unit, &cache, client_id, owner_id)?;
            unit.audit(
                "oauth_grant",
                client_id,
                Some(json!({
                    "client_id": client_id,
                    "owner_id": owner_id,
                    "cutoff": cutoff,
                })),
            )?;
        }
        Ok(i64::try_from(idle.len()).unwrap_or(i64::MAX))
    })
    .await
}

/// Each is a write of its own, since one ends every credential of the grant and rewrites its item.
pub async fn retire_idle_grants(app: &Arc<App>, run: &Run) -> Result<(i64, bool)> {
    let (taken, done) = drain(run, 1, || retire_one(app)).await?;
    if done {
        let cutoff = Cutoff::Kept(IDLE_GRANTS_KEPT);
        report_kept(app, run, cutoff, IDLE_UNREAD).await?;
    }
    Ok((taken, done))
}

async fn withdrawn_grants(app: &Arc<App>) -> Result<i64> {
    if !any_consent(app, withdrawn_consents, REVOKED_GRANTS_KEPT).await? {
        return Ok(0);
    }
    let (live, cache) = (app.clone(), app.catalog_handle());
    app.write(&Caller::Server, GRANTS_PURGED, move |unit| {
        let Some(cutoff) = cutoff_of(unit.tx(), &live, REVOKED_GRANTS_KEPT)? else {
            return Ok(0);
        };
        let withdrawn = consents_in(unit.tx(), &withdrawn_consents(), cutoff, BATCH)?;
        for (client_id, owner_id) in &withdrawn {
            grant::forget(unit, &cache, client_id, owner_id)?;
        }
        if !withdrawn.is_empty() {
            unit.audit_set(
                "oauth_grant",
                Some(json!({ "count": withdrawn.len(), "cutoff": cutoff })),
            )?;
        }
        Ok(i64::try_from(withdrawn.len()).unwrap_or(i64::MAX))
    })
    .await
}

/// So a client they alone kept can go.
pub async fn purge_withdrawn_grants(app: &Arc<App>, run: &Run) -> Result<(i64, bool)> {
    let (taken, done) = drain(run, BATCH, || withdrawn_grants(app)).await?;
    if done {
        let cutoff = Cutoff::Kept(REVOKED_GRANTS_KEPT);
        report_kept(app, run, cutoff, WITHDRAWN_UNREAD).await?;
    }
    Ok((taken, done))
}

type Purge = fn(&Transaction<'_>, Stamp, i64) -> Result<i64>;

async fn expired_in(app: &Arc<App>, purge: Purge, kept_ms: i64) -> Result<i64> {
    let Some(cutoff) = app.clock.judging().and_then(|now| now.earlier_by(kept_ms)) else {
        return Ok(0);
    };
    app.db
        .write(Write::own(), move |tx| purge(tx, cutoff, BATCH))
        .await
}

fn purge_codes(tx: &Transaction<'_>, cutoff: Stamp, limit: i64) -> Result<i64> {
    purge_table(tx, "oauth_codes", "digest", cutoff, limit)
}

fn purge_device_codes(tx: &Transaction<'_>, cutoff: Stamp, limit: i64) -> Result<i64> {
    purge_table(tx, "oauth_device_codes", "device_code", cutoff, limit)
}

fn purge_access_tokens(tx: &Transaction<'_>, cutoff: Stamp, limit: i64) -> Result<i64> {
    purge_table(tx, "oauth_access_tokens", "id", cutoff, limit)
}

fn purge_refresh_tokens(tx: &Transaction<'_>, cutoff: Stamp, limit: i64) -> Result<i64> {
    purge_table(tx, "oauth_refresh_tokens", "id", cutoff, limit)
}

fn purge_table(
    tx: &Transaction<'_>,
    table: &str,
    key: &str,
    cutoff: Stamp,
    limit: i64,
) -> Result<i64> {
    let count = tx.execute(
        &format!(
            "DELETE FROM {table} WHERE {key} IN ( \
             SELECT {key} FROM {table} WHERE {} AND expires_at <= ?1 LIMIT ?2)",
            readable("expires_at")
        ),
        params![cutoff, limit],
    )?;
    Ok(i64::try_from(count).unwrap_or(i64::MAX))
}

async fn expired_sessions(app: &Arc<App>) -> Result<i64> {
    let Some(now) = app.clock.judging() else {
        return Ok(0);
    };
    app.db
        .write(Write::own(), move |tx| {
            session::remove_expired(tx, now, BATCH)
        })
        .await
}

/// A rotated refresh token stays until then, so a replay of it is still recognized.
pub async fn sweep_expired(app: &Arc<App>, run: &Run) -> Result<(i64, bool)> {
    let (mut deleted, mut done) = drain(run, BATCH, || expired_sessions(app)).await?;
    if done {
        let now = Cutoff::At(app.clock.instant());
        let unread = [session::UNREAD].into_iter().chain(SWEPT_IN_PASSING);
        report_kept(app, run, now, unread).await?;
    }
    let stages: [(Purge, Unread<'static>, i64); 6] = [
        (purge_codes, UNREAD_CODES, 0),
        // As long again, so a device polling after the code expired is told so.
        (
            purge_device_codes,
            UNREAD_DEVICE_CODES,
            DEVICE_CODE_SECONDS * MS_PER_SECOND,
        ),
        (purge_access_tokens, UNREAD_ACCESS_TOKENS, 0),
        (purge_refresh_tokens, UNREAD_REFRESH_TOKENS, 0),
        (claim::remove_expired, claim::UNREAD, 0),
        (
            connector_control::remove_expired_previews,
            connector_control::PREVIEWS_UNREAD,
            0,
        ),
    ];
    for (purge, unread, kept_ms) in stages {
        if !done {
            break;
        }
        let (taken, finished) = drain(run, BATCH, || expired_in(app, purge, kept_ms)).await?;
        deleted += taken;
        done = finished;
        let before = app.clock.judging().and_then(|now| now.earlier_by(kept_ms));
        if let (true, Some(before)) = (done, before) {
            report_kept(app, run, Cutoff::At(before), [unread]).await?;
        }
    }
    Ok((deleted, done))
}
