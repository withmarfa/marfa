//! What ending a sign-in would end, read once for the MCP tool and for both HTTP routes.

use rusqlite::Transaction;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use super::sign_ins::{self, Held};
use crate::app::access::{Caller, Permission};
use crate::app::catalog::{self, Catalog, Snapshot};
use crate::app::mcp::{app_data, revoke, webhook};
use crate::app::oauth::grants::{self, Ending};
use crate::app::oauth::store::Consent;
use crate::app::refusal::{Code, Refusal, Result};
use crate::app::unit::Unit;
use crate::app::webhooks::Subscription;
use crate::app::{App, keys, vendor_data, webhooks};
use arc_swap::ArcSwap;

/// Which door asks: each finds what it names the way its real call does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Door {
    Mcp,
    Grants,
    SignIns,
}

impl Door {
    fn paged(self) -> &'static str {
        match self {
            Door::Mcp => app_data::TOOL,
            Door::Grants | Door::SignIns => vendor_data::PAGED_CLI,
        }
    }
}

pub struct AppEnding {
    pub sign_in: Value,
    pub scopes: Vec<String>,
    pub webhooks: Vec<Value>,
    /// With `remove_data`, every webhook the removal deletes, whoever made it.
    pub webhooks_dropped: Option<Vec<Value>>,
    pub keys: Option<Vec<Value>>,
    pub keys_held: usize,
    pub data: Option<Vec<Value>>,
    pub shared: bool,
    pub token_chains: usize,
    pub ends_caller: bool,
}

pub enum Reading {
    Browser { sign_in: Value, digest: String },
    App { app: Box<AppEnding>, digest: String },
    Key { sign_in: Value, digest: String },
}

impl Reading {
    pub fn digest(&self) -> &str {
        match self {
            Reading::Browser { digest, .. }
            | Reading::App { digest, .. }
            | Reading::Key { digest, .. } => digest,
        }
    }

    fn kind(&self) -> &'static str {
        match self {
            Reading::Browser { .. } => "browser",
            Reading::App { .. } => "app",
            Reading::Key { .. } => "key",
        }
    }

    /// The dry run's answer: everything the reading holds, whole.
    pub fn answer(self) -> Value {
        let mut body = Map::new();
        body.insert("kind".into(), self.kind().into());
        let digest = self.digest().to_string();
        match self {
            Reading::Browser { sign_in, .. } | Reading::Key { sign_in, .. } => {
                body.insert("sign_in".into(), sign_in);
            }
            Reading::App { app, .. } => {
                let app = *app;
                body.insert("sign_in".into(), app.sign_in);
                body.insert("scopes".into(), json!(app.scopes));
                body.insert("webhooks".into(), Value::Array(app.webhooks));
                if let Some(dropped) = app.webhooks_dropped {
                    body.insert("webhooks_dropped".into(), Value::Array(dropped));
                }
                match app.keys {
                    Some(keys) => body.insert("keys".into(), Value::Array(keys)),
                    None => body.insert("keys_kept".into(), app.keys_held.into()),
                };
                if let Some(data) = app.data {
                    body.insert("data".into(), Value::Array(data));
                }
                body.insert("token_chains".into(), app.token_chains.into());
                body.insert("ends_this_connection".into(), app.ends_caller.into());
            }
        }
        body.insert("confirm".into(), digest.into());
        Value::Object(body)
    }
}

pub(crate) fn hashed(value: &Value) -> String {
    hex::encode(Sha256::digest(value.to_string().as_bytes()))
}

fn sorted(mut list: Vec<String>) -> Vec<String> {
    list.sort_unstable();
    list
}

/// What both HTTP routes and the preview of either say of a browser or a key.
pub fn only_an_app(ending: Ending) -> Refusal {
    let flag = if ending.revoke_keys {
        "revoke_keys"
    } else {
        "remove_data"
    };
    Refusal::validation(format!(
        "{flag} applies only to an app; this ID names a browser or a key."
    ))
}

pub fn only_an_app_in_mcp() -> Refusal {
    Refusal::validation(
        "revoke_keys and remove_data apply only to an app; this ID names a browser or a passkey.",
    )
}

fn webhook_json(hook: &Subscription) -> Value {
    json!({
        "id": hook.id,
        "url": hook.url,
        "events": hook.events,
        "type_filter": hook.type_filter,
        "active": hook.active,
    })
}

fn bound(hooks: &[Subscription]) -> Vec<(String, String)> {
    let mut bound: Vec<(String, String)> = hooks
        .iter()
        .map(|hook| (hook.id.clone(), webhook::held_digest(hook)))
        .collect();
    bound.sort_unstable();
    bound
}

fn ends_caller(caller: &Caller, consent: &Consent, revoke_keys: bool) -> bool {
    match caller {
        Caller::App { grant, .. } => grant.client_id == consent.client_id,
        Caller::Key(key) => {
            revoke_keys && key.oauth_client_id.as_deref() == Some(consent.client_id.as_str())
        }
        _ => false,
    }
}

/// Token chains are left out of the digest: an app refreshes them as it works.
fn app_reading(
    tx: &Transaction<'_>,
    catalog: &Catalog,
    (caller, door): (&Caller, Door),
    sign_in: Value,
    consent: &Consent,
    (ending, at): (Ending, &str),
) -> Result<Reading> {
    let revoke_keys = ending.revoke_keys;
    let scopes = sorted(consent.scopes.literals().to_vec());
    let destinations = sorted(grants::destinations(tx, consent)?);
    let version = grants::item_version(tx, consent)?;
    let hooks = webhooks::of_grant(tx, &consent.grant_id)?;
    let held = keys::all_of_app(tx, &consent.client_id, at)?;
    let bound_keys = revoke_keys.then(|| {
        let mut bound: Vec<(String, String)> = held
            .iter()
            .map(|key| (key.id.clone(), revoke::digest_of(key)))
            .collect();
        bound.sort_unstable();
        bound
    });
    let held_data = ending
        .remove_data
        .then(|| {
            vendor_data::held_of_client(tx, catalog, caller, &consent.client_id, (at, door.paged()))
        })
        .transpose()?;
    let (data, dropping) = match held_data {
        Some(held) => (Some(held.data), Some(held.dropping)),
        None => (None, None),
    };
    let digest = hashed(&json!({
        "client_id": consent.client_id,
        "revoke_keys": revoke_keys,
        "remove_data": ending.remove_data,
        "version": version,
        "scopes": scopes,
        "destinations": destinations,
        "webhooks": bound(&hooks),
        "webhooks_dropped": dropping.as_deref().map(bound),
        "keys": bound_keys,
        "data": data.as_ref().map(|held| {
            held.iter()
                .map(|(one, used)| json!([one.digest, used.to_json()]))
                .collect::<Vec<_>>()
        }),
    }));
    let app = AppEnding {
        sign_in,
        scopes: consent.scopes.literals().to_vec(),
        webhooks: hooks.iter().map(webhook_json).collect(),
        webhooks_dropped: dropping.map(|hooks| hooks.iter().map(webhook_json).collect()),
        keys: revoke_keys.then(|| {
            held.iter()
                .map(|key| json!({ "id": key.id, "label": key.label, "source": key.source }))
                .collect()
        }),
        keys_held: held.len(),
        shared: data
            .iter()
            .flatten()
            .any(|(_, used)| !used.still_used_by.is_empty()),
        data: data.map(|held| {
            held.iter()
                .map(|(one, used)| {
                    let mut listed = one.to_json();
                    listed["still_used_by"] = used.to_json()["still_used_by"].take();
                    listed
                })
                .collect()
        }),
        token_chains: grants::token_chains(tx, consent)?,
        ends_caller: ends_caller(caller, consent, revoke_keys),
    };
    Ok(Reading::App {
        app: Box::new(app),
        digest,
    })
}

pub fn read(
    tx: &Transaction<'_>,
    catalog: &Catalog,
    caller: &Caller,
    (door, id, ending): (Door, &str, Ending),
    (at, days): (&str, u64),
) -> Result<Reading> {
    let for_app = ending.revoke_keys || ending.remove_data;
    match sign_ins::held(tx, caller, door, id, at, days)? {
        Held::Browser { .. } if for_app && door == Door::Mcp => Err(only_an_app_in_mcp()),
        Held::Browser { .. } | Held::Key { .. } if for_app && door != Door::Mcp => {
            Err(only_an_app(ending))
        }
        Held::Browser {
            shown,
            token_digest,
        } => Ok(Reading::Browser {
            sign_in: shown.to_json(),
            digest: hashed(&json!(["browser", id, token_digest])),
        }),
        Held::App { shown, consent } => {
            if ending.remove_data {
                caller.require(Permission::ItemsPurge)?;
            }
            app_reading(
                tx,
                catalog,
                (caller, door),
                shown.to_json(),
                &consent,
                (ending, at),
            )
        }
        Held::Key { shown, key } => Ok(Reading::Key {
            sign_in: shown.to_json(),
            digest: hashed(&json!(["key", id, revoke::digest_of(&key)])),
        }),
    }
}

/// The write holds what the dry run showed, or nothing ends.
pub(crate) fn require_confirmed(
    unit: &Unit<'_, '_>,
    cache: &ArcSwap<Catalog>,
    (door, id, ending): (Door, &str, Ending),
    confirm: Option<&str>,
    days: u64,
) -> Result<()> {
    let Some(confirm) = confirm else {
        return Ok(());
    };
    let catalog = catalog::current(cache, unit.tx(), Snapshot::Pending)?;
    let reading = read(
        unit.tx(),
        &catalog,
        &unit.caller,
        (door, id, ending),
        (&unit.at, days),
    )?;
    if reading.digest() == confirm {
        return Ok(());
    }
    Err(Refusal::new(
        Code::ConfirmationStale,
        "What the dry run showed has changed. Nothing was ended. Run it again with dry_run=true to see what would end now.",
    ))
}

pub async fn preview(
    app: &App,
    caller: &Caller,
    (door, id, asked): (Door, String, Ending),
) -> Result<Reading> {
    let caller = caller.clone();
    let at = app.clock.stamp();
    let days = sign_ins::inactivity_days(app);
    let cache = app.catalog_handle();
    app.db
        .read(move |tx| {
            let caller = caller.current(tx, &at)?;
            let catalog = catalog::current(&cache, tx, Snapshot::Committed)?;
            read(tx, &catalog, &caller, (door, &id, asked), (&at, days))
        })
        .await
}
