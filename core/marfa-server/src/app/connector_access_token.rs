//! A plugin connector's access token for its provider, made from the refresh token its sign-in
//! stored. The access token is held in memory and nowhere else.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use rusqlite::Transaction;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::OwnedMutexGuard;

use super::App;
use super::access::Caller;
use super::clock::Stamp;
use super::connector_hosts;
use super::connector_settings::{self, ForSignIn};
use super::connector_sign_in::{self as sign_in, Failure, Reply};
use super::connectors;
use super::refusal::{Code, Refusal, Result};
use crate::settings::sealed::{Sealer, Secret};

pub const REFRESHED: &str = "connector.token_refreshed";
pub const REFRESH_FAILED: &str = "connector.token_refresh_failed";

/// A held token is answered again only while it has more than this left.
const REUSE_MARGIN_MS: i64 = 5 * 60 * 1000;
/// The `expires_in` a refresh answer may give, in seconds: no shorter than the answer promises, no
/// longer than a day.
const LIFE_SECONDS: std::ops::RangeInclusive<f64> = 300.0..=86_400.0;
/// How long after a failed request the server does not ask the provider again.
const BACKOFF_MS: i64 = 30 * 1000;

/// What a provider says when it refuses the sign-in itself, which only the owner can mend.
const OWNER_WORDS: [&str; 3] = ["invalid_grant", "invalid_client", "unauthorized_client"];

fn no_plugin_connector() -> Refusal {
    Refusal::new(
        Code::ConnectorNotFound,
        "This registration's key is no plugin's connector key, so it has no access token.",
    )
}

fn not_signed_in(plugin: &str) -> Refusal {
    Refusal::new(
        Code::ConnectorNotSignedIn,
        format!("Plugin {plugin}'s connector holds no refresh token: its owner has not signed in."),
    )
    .with_detail("plugin", plugin)
}

fn sign_in_required(plugin: &str, reason: &str) -> Refusal {
    Refusal::new(
        Code::ConnectorSignInRequired,
        format!("The provider refused plugin {plugin}'s sign-in, so its owner must sign in again."),
    )
    .with_detail("plugin", plugin)
    .with_detail("reason", reason)
}

fn unavailable(reason: &str, seconds: i64) -> Refusal {
    Refusal::new(
        Code::ConnectorSignInUnavailable,
        "The provider gave no access token. Try again later.",
    )
    .with_detail("reason", reason)
    .with_detail("retry_after_seconds", seconds)
}

/// The sign-in as one value: a change to its install, client ID, client secret or refresh token
/// makes another.
#[derive(Clone, PartialEq, Eq)]
struct Standing([u8; 32]);

impl Standing {
    fn of(install: &str, client_id: &str, client_secret: &str, refresh_token: &str) -> Standing {
        let mut digest = Sha256::new();
        for part in [install, client_id, client_secret, refresh_token] {
            digest.update((part.len() as u64).to_be_bytes());
            digest.update(part.as_bytes());
        }
        Standing(digest.finalize().into())
    }
}

struct Held {
    token: Secret,
    expires_ms: i64,
    scopes: Vec<String>,
    standing: Standing,
}

struct Backoff {
    standing: Standing,
    until_ms: i64,
    reason: String,
}

#[derive(Default)]
struct Slot {
    held: Option<Held>,
    backoff: Option<Backoff>,
}

impl Slot {
    fn reusable(&self, standing: &Standing, now_ms: i64) -> Option<&Held> {
        self.held
            .as_ref()
            .filter(|held| &held.standing == standing && held.expires_ms - now_ms > REUSE_MARGIN_MS)
    }

    fn waiting(&self, standing: &Standing, now_ms: i64) -> Option<&Backoff> {
        self.backoff
            .as_ref()
            .filter(|backoff| &backoff.standing == standing && backoff.until_ms > now_ms)
    }
}

#[derive(Default)]
struct Entry {
    /// One refresh at a time for a plugin: the callers behind it find what it held.
    flight: Arc<tokio::sync::Mutex<()>>,
    slot: Mutex<Slot>,
}

impl Entry {
    fn slot(&self) -> std::sync::MutexGuard<'_, Slot> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The access tokens held, one slot for each plugin. Nothing here reaches the database.
#[derive(Default)]
pub struct AccessTokens {
    entries: Mutex<HashMap<String, Arc<Entry>>>,
}

impl AccessTokens {
    fn entry(&self, plugin: &str) -> Arc<Entry> {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        entries.entry(plugin.to_string()).or_default().clone()
    }

    /// Drops what is held for a plugin whose connector is gone.
    pub fn forget(&self, plugin: &str) {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(plugin);
    }
}

/// The sign-in a refresh is made from, read from one committed state.
struct Signed {
    plugin: String,
    /// The registration asked about.
    registration: String,
    install: String,
    token_setting: String,
    client_id: String,
    client_secret: Secret,
    refresh_token: Secret,
    token_url: Option<String>,
    local: bool,
}

impl Signed {
    fn standing(&self) -> Standing {
        Standing::of(
            &self.install,
            &self.client_id,
            self.client_secret.expose(),
            self.refresh_token.expose(),
        )
    }
}

/// The sign-in as it stands in `tx`, or `None` where the plugin, its connector or a part of the
/// sign-in is gone.
fn standing_now(
    tx: &Transaction<'_>,
    plugin: &str,
    sealer: &Sealer,
) -> Result<Option<(ForSignIn, Standing)>> {
    let connector = match connector_settings::for_sign_in(tx, plugin) {
        Ok(connector) => connector,
        Err(refusal) if matches!(refusal.code, Code::PluginNotFound | Code::ConnectorNotFound) => {
            return Ok(None);
        }
        Err(refusal) => return Err(refusal),
    };
    let Some(sign_in) = connector.sign_in.clone() else {
        return Ok(None);
    };
    let (Some(id), Some(secret), Some(token)) = (
        connector.text(&sign_in.client_id_setting, sealer)?,
        connector.text(&sign_in.client_secret_setting, sealer)?,
        connector.text(&sign_in.token_setting, sealer)?,
    ) else {
        return Ok(None);
    };
    let standing = Standing::of(&connector.install, &id, &secret, &token);
    Ok(Some((connector, standing)))
}

/// Judges the request and reads the sign-in: the caller, then the registration's plugin and its
/// `sign_in`, then the stored refresh token and client settings, then any refusal by the provider.
async fn read(app: &App, caller: &Caller, registration: &str) -> Result<Signed> {
    let sealer = app.settings.shared_sealer();
    let chosen = app.faults.sign_in_provider();
    let registration = registration.to_string();
    connectors::reading(app, caller, move |tx, caller, _| {
        let found = connectors::find(tx, &registration)?;
        caller.require_own_connector_key(&found.key_id)?;
        let record =
            connector_hosts::record_of_key(tx, &found.key_id)?.ok_or_else(no_plugin_connector)?;
        let plugin = record.plugin;
        let connector = connector_settings::for_sign_in(tx, &plugin)?;
        let sign_in = connector
            .sign_in
            .clone()
            .ok_or_else(|| sign_in::not_declared(&plugin))?;
        let token = connector
            .text(&sign_in.token_setting, &sealer)?
            .ok_or_else(|| not_signed_in(&plugin))?;
        let id = connector.text(&sign_in.client_id_setting, &sealer)?;
        let secret = connector.text(&sign_in.client_secret_setting, &sealer)?;
        let (Some(client_id), Some(client_secret)) = (id.clone(), secret.clone()) else {
            let missing = [
                (&sign_in.client_id_setting, id.is_some()),
                (&sign_in.client_secret_setting, secret.is_some()),
            ]
            .into_iter()
            .filter(|(_, set)| !set)
            .map(|(name, _)| name.clone())
            .collect();
            return Err(sign_in::settings_missing(&plugin, missing));
        };
        if let Some((reason, _)) = sign_in::refusal(tx, &plugin)? {
            return Err(sign_in_required(&plugin, &reason));
        }
        let provider = sign_in::provider(&chosen, &sign_in.provider)?;
        Ok(Signed {
            registration: found.id,
            install: connector.install.clone(),
            token_setting: sign_in.token_setting,
            plugin,
            client_id,
            client_secret: Secret::new(client_secret),
            refresh_token: Secret::new(token),
            token_url: provider.token,
            local: provider.local,
        })
    })
    .await
}

struct Granted {
    access_token: Secret,
    life_ms: i64,
    scopes: Vec<String>,
}

fn granted(object: &Map<String, Value>) -> std::result::Result<Granted, Failure> {
    let access_token = object
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|token| !token.is_empty())
        .ok_or(Failure::UnreadableAnswer)?;
    let life = object
        .get("expires_in")
        .and_then(Value::as_f64)
        .filter(|seconds| LIFE_SECONDS.contains(seconds))
        .ok_or(Failure::UnreadableAnswer)?;
    let scopes = match object.get("scope") {
        None => Vec::new(),
        Some(Value::String(text)) => text.split_whitespace().map(str::to_string).collect(),
        Some(_) => return Err(Failure::UnreadableAnswer),
    };
    match object.get("refresh_token") {
        None => {}
        Some(Value::String(token)) if !token.is_empty() => {}
        Some(_) => return Err(Failure::UnreadableAnswer),
    }
    Ok(Granted {
        access_token: Secret::new(access_token.to_string()),
        life_ms: (life.floor() as i64) * 1000,
        scopes,
    })
}

/// The refresh token a successful answer replaced the one it was sent with by, whether or not the
/// rest of the answer is of use: a provider that rotates has cancelled the old one.
fn rotation(reply: &std::result::Result<Reply, Failure>, used: &str) -> Option<String> {
    match reply.as_ref().ok()?.field("refresh_token") {
        Some(Value::String(token)) if !token.is_empty() && token != used => Some(token.clone()),
        _ => None,
    }
}

enum Judged {
    Granted(Granted),
    /// The provider refused the sign-in with this word.
    Refused(&'static str),
    Failed(Failure),
}

fn judged(reply: std::result::Result<Reply, Failure>) -> Judged {
    let reply = match reply {
        Ok(reply) => reply,
        Err(failure) => return Judged::Failed(failure),
    };
    if reply.status == 200 {
        return match reply.object().and_then(|object| granted(&object)) {
            Ok(granted) => Judged::Granted(granted),
            Err(failure) => Judged::Failed(failure),
        };
    }
    match reply.token_error() {
        Some(word) if matches!(reply.status, 400 | 401) => {
            if OWNER_WORDS.contains(&word) {
                Judged::Refused(word)
            } else {
                Judged::Failed(Failure::TokenError(word))
            }
        }
        _ => Judged::Failed(Failure::Status(reply.status)),
    }
}

fn answer(token: &Secret, expires_ms: i64, scopes: &[String]) -> Result<Value> {
    Ok(json!({
        "access_token": token.expose(),
        "expires_at": Stamp::from_ms(expires_ms)?.text(),
        "scopes": scopes,
    }))
}

fn seconds_left(until_ms: i64, now_ms: i64) -> i64 {
    ((until_ms - now_ms) + 999) / 1000
}

/// Answers the connector's access token: the one held while it has more than five minutes left,
/// else a new one from the provider, which concurrent callers share.
pub async fn get(app: &Arc<App>, caller: &Caller, registration: String) -> Result<Value> {
    let first = read(app, caller, &registration).await?;
    let entry = app.access_tokens.entry(&first.plugin);
    {
        let slot = entry.slot();
        if let Some(held) = slot.reusable(&first.standing(), app.clock.now_ms()) {
            return answer(&held.token, held.expires_ms, &held.scopes);
        }
    }
    let flight = entry.flight.clone().lock_owned().await;
    // The sign-in may have changed, or been refused, while this caller waited.
    let signed = read(app, caller, &registration).await?;
    let standing = signed.standing();
    let now_ms = app.clock.now_ms();
    {
        let mut slot = entry.slot();
        if slot
            .held
            .as_ref()
            .is_some_and(|held| held.standing != standing)
        {
            slot.held = None;
        }
        if let Some(held) = slot.reusable(&standing, now_ms) {
            return answer(&held.token, held.expires_ms, &held.scopes);
        }
        if let Some(backoff) = slot.waiting(&standing, now_ms) {
            return Err(unavailable(
                &backoff.reason,
                seconds_left(backoff.until_ms, now_ms),
            ));
        }
    }
    let app = app.clone();
    tokio::spawn(refresh(
        app,
        caller.clone(),
        entry,
        signed,
        standing,
        flight,
    ))
    .await
    .map_err(|_| Refusal::internal("a connector's access token refresh did not finish"))?
}

/// What the write that settles a refresh found.
struct Settled {
    /// The sign-in as the write left it, where it is the one the refresh began with.
    standing: Option<Standing>,
    /// Why the caller is answered nothing, where it no longer stands.
    ended: Option<Refusal>,
    /// An access token with five minutes or less left.
    short: bool,
}

/// Judges the caller and its registration again, as a request now would be judged.
fn stands(
    tx: &Transaction<'_>,
    caller: &Caller,
    at: &str,
    registration: &str,
    plugin: &str,
) -> Result<()> {
    let caller = caller.current(tx, at)?;
    let found = connectors::find(tx, registration)?;
    caller.require_own_connector_key(&found.key_id)?;
    let record =
        connector_hosts::record_of_key(tx, &found.key_id)?.ok_or_else(no_plugin_connector)?;
    if record.plugin != plugin {
        return Err(no_plugin_connector());
    }
    Ok(())
}

/// What a refusal of `stands` means: the caller is answered it. Any other fault is the write's.
fn ended(outcome: Result<()>) -> Result<Option<Refusal>> {
    match outcome {
        Ok(()) => Ok(None),
        Err(refusal) if refusal.code.status() < 500 => Ok(Some(refusal)),
        Err(fault) => Err(fault),
    }
}

/// How much of an access token's life is left at `now_ms`, counted from `began_ms`, when the
/// request that asked for it was sent.
fn life_left_ms(began_ms: i64, life_ms: i64, now_ms: i64) -> i64 {
    began_ms + life_ms - now_ms
}

/// Runs to its end even if the request that began it is gone, so a refresh token the provider
/// replaced is stored.
async fn refresh(
    app: Arc<App>,
    caller: Caller,
    entry: Arc<Entry>,
    signed: Signed,
    standing: Standing,
    _flight: OwnedMutexGuard<()>,
) -> Result<Value> {
    let began_ms = app.clock.now_ms();
    let form = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("grant_type", "refresh_token")
        .append_pair("refresh_token", signed.refresh_token.expose())
        .append_pair("client_id", &signed.client_id)
        .append_pair("client_secret", signed.client_secret.expose())
        .finish();
    let reply =
        sign_in::ask_token_address(&app, signed.token_url.as_deref(), signed.local, form).await;
    let Signed {
        plugin,
        registration,
        install,
        token_setting,
        client_id,
        client_secret,
        refresh_token,
        ..
    } = signed;
    let sealer = app.settings.shared_sealer();
    let rotated = rotation(&reply, refresh_token.expose());
    let verdict = judged(reply);
    // A refresh token the provider replaced is stored whenever the sign-in is the one the refresh
    // began with, whether or not the caller is answered, since the provider has cancelled the old
    // one. Everything else is judged on the state this write commits.
    let action = match verdict {
        Judged::Refused(_) => REFRESH_FAILED,
        _ => REFRESHED,
    };
    let (named, held) = (plugin.clone(), standing.clone());
    let settled = if rotated.is_none() && matches!(verdict, Judged::Failed(_)) {
        // Nothing to store: the caller is judged as a read.
        let judged_plugin = plugin.clone();
        let outcome = connectors::reading(&app, &caller, move |tx, caller, at| {
            Ok(stands(tx, caller, at, &registration, &judged_plugin))
        })
        .await;
        Settled {
            standing: Some(held.clone()),
            ended: ended(outcome.and_then(|inner| inner))?,
            short: false,
        }
    } else {
        let verdict_for_write = match &verdict {
            Judged::Granted(granted) => Some(granted.life_ms),
            _ => None,
        };
        let refused = match &verdict {
            Judged::Refused(word) => Some(*word),
            _ => None,
        };
        app.write(&Caller::Server, action, move |unit| {
            let tx = unit.tx();
            let current = standing_now(tx, &plugin, &sealer)?;
            let mut settled = Settled {
                standing: None,
                ended: None,
                short: false,
            };
            if let Some((connector, now)) = current.filter(|(_, now)| *now == standing) {
                let mut next = now;
                if let Some(token) = &rotated
                    && connector.store_secret(tx, &token_setting, token, &sealer, &unit.at)?
                {
                    next = Standing::of(&install, &client_id, client_secret.expose(), token);
                }
                if let Some(word) = refused {
                    sign_in::mark_refused(tx, &plugin, word, &unit.at)?;
                    unit.audit("plugin", &plugin, Some(json!({ "outcome": word })))?;
                }
                settled.standing = Some(next);
            }
            settled.ended = ended(stands(tx, &caller, &unit.at, &registration, &plugin))?;
            if let (Some(life_ms), None, Some(next)) =
                (verdict_for_write, &settled.ended, &settled.standing)
            {
                if life_left_ms(began_ms, life_ms, unit.instant.ms()) <= REUSE_MARGIN_MS {
                    settled.short = true;
                } else {
                    let outcome = if *next == standing {
                        "refreshed"
                    } else {
                        "rotated"
                    };
                    unit.audit("plugin", &plugin, Some(json!({ "outcome": outcome })))?;
                }
            }
            Ok(settled)
        })
        .await?
    };
    if matches!(verdict, Judged::Refused(_)) {
        entry.slot().held = None;
    }
    if let Some(refusal) = settled.ended {
        return Err(refusal);
    }
    match verdict {
        Judged::Granted(_) if settled.standing.is_none() => {
            Err(unavailable(&Failure::ChangedSinceStart.word(), 1))
        }
        Judged::Granted(granted) if !settled.short => {
            let expires_ms = began_ms + granted.life_ms;
            let mut slot = entry.slot();
            slot.backoff = None;
            slot.held = Some(Held {
                token: granted.access_token.clone(),
                expires_ms,
                scopes: granted.scopes.clone(),
                standing: settled.standing.unwrap_or(held),
            });
            answer(&granted.access_token, expires_ms, &granted.scopes)
        }
        Judged::Granted(_) => Err(backoff(
            &app,
            &entry,
            settled.standing.unwrap_or(held),
            &Failure::UnreadableAnswer,
        )),
        Judged::Refused(word) => {
            if settled.standing.is_some() {
                Err(sign_in_required(&named, word))
            } else {
                Err(unavailable(&Failure::ChangedSinceStart.word(), 1))
            }
        }
        Judged::Failed(failure) => Err(backoff(
            &app,
            &entry,
            settled.standing.unwrap_or(held),
            &failure,
        )),
    }
}

/// Holds off the provider for a short wait after a failure, and answers it.
fn backoff(app: &App, entry: &Entry, standing: Standing, failure: &Failure) -> Refusal {
    let reason = failure.word();
    entry.slot().backoff = Some(Backoff {
        standing,
        until_ms: app.clock.now_ms() + BACKOFF_MS,
        reason: reason.clone(),
    });
    unavailable(&reason, BACKOFF_MS / 1000)
}
