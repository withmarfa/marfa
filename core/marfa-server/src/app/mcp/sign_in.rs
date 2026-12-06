use std::sync::Arc;

use rusqlite::Transaction;
use serde_json::{Value, json};

use super::confirm::{self, Bound};
use super::connector::{self, Confirmed};
use crate::app::App;
use crate::app::access::{Caller, Permission};
use crate::app::auth::ending::{self, AppEnding, Door, Reading, hashed, only_an_app_in_mcp};
use crate::app::auth::session::ENDED;
use crate::app::auth::sign_ins;
use crate::app::auth::{Visit, passkeys};
use crate::app::catalog::{self, Catalog, Snapshot};
use crate::app::oauth::grants::{self, Ended, Ending};
use crate::app::refusal::{Code, Refusal, Result};
use crate::app::unit::Unit;

pub const TOOL: &str = "marfa_end_sign_in";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Named {
    SignIn,
    Passkey,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Browser,
    App,
    Passkey,
}

impl Kind {
    pub fn word(self) -> &'static str {
        match self {
            Kind::Browser => "browser",
            Kind::App => "app",
            Kind::Passkey => "passkey",
        }
    }

    fn action(self) -> &'static str {
        match self {
            Kind::Browser => ENDED,
            Kind::App => grants::REVOKED,
            Kind::Passkey => passkeys::REMOVED,
        }
    }

    fn target(self, id: &str, ending: Ending) -> String {
        let named = format!(
            "{} {id} {} {}",
            self.word(),
            ending.revoke_keys,
            ending.remove_data
        );
        confirm::ids_digest(&[named])
    }
}

pub enum Closing {
    Browser { sign_in: Value, digest: String },
    App { app: Box<AppEnding>, digest: String },
    Passkey { passkey: Value, digest: String },
    Key,
}

impl Closing {
    fn kind(&self) -> Option<Kind> {
        match self {
            Closing::Browser { .. } => Some(Kind::Browser),
            Closing::App { .. } => Some(Kind::App),
            Closing::Passkey { .. } => Some(Kind::Passkey),
            Closing::Key => None,
        }
    }

    fn digest(&self) -> Option<&str> {
        match self {
            Closing::Browser { digest, .. }
            | Closing::App { digest, .. }
            | Closing::Passkey { digest, .. } => Some(digest),
            Closing::Key => None,
        }
    }
}

fn closing(
    tx: &Transaction<'_>,
    catalog: &Catalog,
    caller: &Caller,
    (named, id, asked): (Named, &str, Ending),
    (at, days): (&str, u64),
) -> Result<Closing> {
    if named == Named::Passkey {
        let (listed, credential_id) = passkeys::held(tx, caller, id)?;
        if asked.revoke_keys || asked.remove_data {
            return Err(only_an_app_in_mcp());
        }
        let digest = hashed(&json!([listed.id, credential_id, listed.host, listed.name]));
        return Ok(Closing::Passkey {
            passkey: listed.to_json(),
            digest,
        });
    }
    Ok(
        match ending::read(tx, catalog, caller, (Door::Mcp, id, asked), (at, days))? {
            Reading::Browser { sign_in, digest } => Closing::Browser { sign_in, digest },
            Reading::App { app, digest } => Closing::App { app, digest },
            Reading::Key { .. } => Closing::Key,
        },
    )
}

pub async fn preview(
    app: &App,
    caller: &Caller,
    named: Named,
    id: String,
    asked: Ending,
) -> Result<Closing> {
    let caller = caller.clone();
    let at = app.clock.stamp();
    let days = sign_ins::inactivity_days(app);
    let cache = app.catalog_handle();
    app.db
        .read(move |tx| {
            let caller = caller.current(tx, &at)?;
            let catalog = catalog::current(&cache, tx, Snapshot::Committed)?;
            closing(tx, &catalog, &caller, (named, &id, asked), (&at, days))
        })
        .await
}

pub fn token(
    app: &App,
    caller: &Caller,
    id: &str,
    asked: Ending,
    closing: &Closing,
) -> Result<Option<confirm::Token>> {
    let (Some(kind), Some(digest)) = (closing.kind(), closing.digest()) else {
        return Ok(None);
    };
    connector::issue(app, caller, TOOL, &kind.target(id, asked), digest).map(Some)
}

/// A sign-in or passkey that is no longer there reads as gone; a refusal of the caller stands.
pub fn read_now<T>(read: Result<T>) -> Result<Option<T>> {
    match read {
        Ok(found) => Ok(Some(found)),
        Err(Refusal {
            code: Code::SignInNotFound | Code::GrantNotFound | Code::PasskeyNotFound,
            ..
        }) => Ok(None),
        Err(refused) => Err(refused),
    }
}

/// The token's target says which kind the preview found, so the kind is known before anything the call names is read.
pub async fn end_confirmed(
    app: &Arc<App>,
    caller: &Caller,
    (named, id, asked): (Named, String, Ending),
    bound: Bound,
    visit: Visit,
) -> Result<(Option<Kind>, Confirmed<Ended, i64>)> {
    let credential = caller.credential_handle();
    let kinds: &[Kind] = match named {
        Named::SignIn => &[Kind::Browser, Kind::App],
        Named::Passkey => &[Kind::Passkey],
    };
    let mut signed = None;
    for kind in kinds {
        let target = kind.target(&id, asked);
        if app
            .mcp
            .signer
            .holds_target(TOOL, &credential, &target, &bound)?
        {
            signed = Some((*kind, target));
            break;
        }
    }
    let Some((kind, target)) = signed else {
        return Ok((None, Confirmed::Stale));
    };
    let cache = app.catalog_handle();
    let current = cache.clone();
    let days = sign_ins::inactivity_days(app);
    let reading = id.clone();
    let confirmed = connector::confirmed_as(
        app,
        caller,
        (TOOL, kind.action(), target),
        bound,
        move |unit| {
            let read =
                catalog::current(&current, unit.tx(), Snapshot::Pending).and_then(|catalog| {
                    closing(
                        unit.tx(),
                        &catalog,
                        &unit.caller,
                        (named, &reading, asked),
                        (&unit.at, days),
                    )
                });
            Ok(read_now(read)?
                .filter(|closing| closing.kind() == Some(kind))
                .and_then(|closing| closing.digest().map(str::to_string)))
        },
        move |unit: &Unit<'_, '_>| {
            let ended = match kind {
                Kind::Browser => sign_ins::end_in(unit, &cache, &id, Ending::default(), &visit)?,
                Kind::App if unit.caller.holds(Permission::SignInsManage) => {
                    sign_ins::end_in(unit, &cache, &id, asked, &visit)?
                }
                Kind::App => grants::revoke_in(unit, &cache, &id, asked)?,
                Kind::Passkey => {
                    passkeys::remove_in(unit, &id)?;
                    Ended::default()
                }
            };
            let total = i64::try_from(ended.revoked_keys).unwrap_or(i64::MAX);
            Ok((total, ended))
        },
        |_, total| Ok(total),
    )
    .await?;
    if asked.remove_data && matches!(confirmed, Confirmed::Done { .. }) {
        app.publish_catalog().await;
    }
    Ok((Some(kind), confirmed))
}
