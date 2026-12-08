use std::sync::Arc;

use rusqlite::{Connection, Transaction};

use super::grants;
use super::scope::{ScopeSet, common, first_uncovered, to_grants};
use super::store::{self, AccessToken, Client, Consent};
use crate::app::App;
use crate::app::access::{Caller, Grants, OwnLevers, Standing, bind_sign_in};
use crate::app::clock::Stamp;
use crate::app::config;
use crate::app::keys::{Key, Maker, digest_of, queue_use};
use crate::app::refusal::Result;

const DEFAULT_TIER: &str = "library";
const USE_EVERY_MS: i64 = 60_000;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Granted {
    pub client_id: String,
    pub owner_id: String,
    pub grant_id: String,
    pub authenticated_at: Option<Stamp>,
    pub via: Via,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Via {
    Token { chain_id: String, scopes: ScopeSet },
    Chain { chain_id: String, scopes: ScopeSet },
    Grant,
}

impl Via {
    pub fn chain(&self) -> Option<(&str, &ScopeSet)> {
        match self {
            Via::Token { chain_id, scopes } | Via::Chain { chain_id, scopes } => {
                Some((chain_id, scopes))
            }
            Via::Grant => None,
        }
    }
}

struct Shape<'c> {
    consent: &'c Consent,
    client: &'c Client,
    id: String,
    scopes: &'c ScopeSet,
    created_at: Stamp,
    authenticated_at: Option<Stamp>,
    via: Via,
}

fn app_caller(tx: &Connection, of: Shape<'_>, standing: Standing) -> Result<Caller> {
    let consent = of.consent;
    let mut key = Key {
        label: grants::named(tx, consent, Some(of.client))?,
        source: grants::source_of(&consent.client_id),
        default_tier: DEFAULT_TIER.to_string(),
        oauth_client_id: Some(consent.client_id.clone()),
        made_by: Maker::App(consent.client_id.clone()),
        grants: to_grants(of.scopes),
        stored_types: None,
        levers: OwnLevers::Unset,
        standing,
        mapped: None,
        by_type_map: false,
        created_at: of.created_at.text(),
        expires_at: None,
        last_used_at: None,
        id: of.id,
    };
    bind_sign_in(tx, &mut key)?;
    let grant = Granted {
        client_id: consent.client_id.clone(),
        owner_id: consent.owner_id.clone(),
        grant_id: consent.grant_id.clone(),
        authenticated_at: of.authenticated_at,
        via: of.via,
    };
    Ok(Caller::App {
        key: Box::new(key),
        grant: Box::new(grant),
    })
}

fn standing_consent(
    tx: &Connection,
    client_id: &str,
    owner_id: &str,
) -> Result<Option<(Consent, Client)>> {
    let consent = store::consent(tx, client_id, owner_id)?;
    Ok(
        match (
            consent.filter(Consent::stands),
            store::client(tx, client_id)?,
        ) {
            (Some(consent), Some(client)) => Some((consent, client)),
            _ => None,
        },
    )
}

/// A token's own scopes are what it reaches, which may be fewer than its grant holds.
fn caller_of(tx: &Connection, token: AccessToken, now: Stamp) -> Result<Option<(Caller, Consent)>> {
    if token.expires_at <= now {
        return Ok(None);
    }
    let Some((consent, client)) = standing_consent(tx, &token.client_id, &token.owner_id)? else {
        return Ok(None);
    };
    let caller = app_caller(
        tx,
        Shape {
            consent: &consent,
            client: &client,
            id: token.id,
            scopes: &token.scopes,
            created_at: token.created_at,
            authenticated_at: Some(token.authenticated_at),
            via: Via::Token {
                chain_id: token.chain_id,
                scopes: token.scopes.clone(),
            },
        },
        Standing::default(),
    )?;
    Ok(Some((caller, consent)))
}

pub fn grant_caller(tx: &Transaction<'_>, grant_id: &str) -> Result<Option<Caller>> {
    let Some(consent) = store::consent_by_grant(tx, grant_id)?.filter(Consent::stands) else {
        return Ok(None);
    };
    let Some(client) = store::client(tx, &consent.client_id)? else {
        return Ok(None);
    };
    let caller = app_caller(
        tx,
        Shape {
            consent: &consent,
            client: &client,
            id: consent.grant_id.clone(),
            scopes: &consent.scopes,
            created_at: consent.created_at,
            authenticated_at: None,
            via: Via::Grant,
        },
        config::standing(tx, None)?,
    )?;
    Ok(Some(caller))
}

/// What work a chain holds reads with: `held`, within the grant, and within the chain's newest
/// access token while that token is live.
fn bounded(
    tx: &Connection,
    consent: &Consent,
    chain_id: Option<&str>,
    held: &ScopeSet,
    now: Stamp,
) -> Result<ScopeSet> {
    let within = common(held, &consent.scopes);
    let Some(chain_id) = chain_id else {
        return Ok(within);
    };
    Ok(
        match store::newest_access_token_of_chain(tx, chain_id)?
            .filter(|token| token.expires_at > now)
        {
            Some(token) => common(&within, &token.scopes),
            None => within,
        },
    )
}

/// The chain an upgrade binds a grant's work to, and the scopes that work keeps: the grant's,
/// within that chain's live access token. None when no grant has this id.
pub fn upgrade_hold(
    tx: &Connection,
    grant_id: &str,
    now: Stamp,
) -> Result<Option<(Option<String>, ScopeSet)>> {
    let Some(consent) = store::consent_by_grant(tx, grant_id)? else {
        return Ok(None);
    };
    let chain_id = store::newest_chain_of_grant(tx, grant_id)?;
    let scopes = bounded(tx, &consent, chain_id.as_deref(), &consent.scopes, now)?;
    Ok(Some((chain_id, scopes)))
}

/// The scopes a token of the grant saves work with. None once the grant has ended.
pub fn saved_scopes(
    tx: &Connection,
    grant_id: &str,
    chain_id: &str,
    held: &ScopeSet,
    at: &str,
) -> Result<Option<ScopeSet>> {
    let Some(consent) = store::consent_by_grant(tx, grant_id)?.filter(Consent::stands) else {
        return Ok(None);
    };
    bounded(tx, &consent, Some(chain_id), held, Stamp::read(at)?).map(Some)
}

/// Stands while the grant does, whether or not the chain has ended.
pub fn held_caller(
    tx: &Transaction<'_>,
    grant_id: &str,
    chain_id: Option<&str>,
    held: &ScopeSet,
    at: &str,
) -> Result<Option<Caller>> {
    let Some(consent) = store::consent_by_grant(tx, grant_id)?.filter(Consent::stands) else {
        return Ok(None);
    };
    let Some(client) = store::client(tx, &consent.client_id)? else {
        return Ok(None);
    };
    let scopes = bounded(tx, &consent, chain_id, held, Stamp::read(at)?)?;
    let caller = app_caller(
        tx,
        Shape {
            consent: &consent,
            client: &client,
            id: consent.grant_id.clone(),
            scopes: &scopes,
            created_at: consent.created_at,
            authenticated_at: None,
            via: Via::Grant,
        },
        config::standing(tx, None)?,
    )?;
    Ok(Some(caller))
}

/// None once the chain can present no unexpired token and refresh no further, or its grant is gone.
pub fn chain_caller(
    tx: &Transaction<'_>,
    chain_id: &str,
    held: &ScopeSet,
    at: &str,
) -> Result<Option<Caller>> {
    let now = Stamp::read(at)?;
    let newest = store::newest_access_token_of_chain(tx, chain_id)?;
    let live = newest.as_ref().filter(|token| token.expires_at > now);
    let refresh =
        store::unspent_refresh_token_of_chain(tx, chain_id)?.filter(|token| token.expires_at > now);
    let (client_id, owner_id, authenticated_at, created_at) = match (live, &refresh) {
        (Some(token), _) => (
            &token.client_id,
            &token.owner_id,
            token.authenticated_at,
            token.created_at,
        ),
        (None, Some(token)) => (
            &token.client_id,
            &token.owner_id,
            token.authenticated_at,
            token.created_at,
        ),
        (None, None) => return Ok(None),
    };
    let Some((consent, client)) = standing_consent(tx, client_id, owner_id)? else {
        return Ok(None);
    };
    // With no live access token the chain stands only on a refresh `token::by_refresh` would take.
    if live.is_none()
        && let Some(token) = &refresh
    {
        let signed_in_since = consent
            .login_after
            .is_none_or(|after| token.authenticated_at.ms() >= after.ms());
        if !signed_in_since || first_uncovered(&consent.scopes, &token.scopes).is_some() {
            return Ok(None);
        }
    }
    let within = common(held, &consent.scopes);
    let scopes = match &newest {
        Some(token) => common(&within, &token.scopes),
        None => within,
    };
    let caller = app_caller(
        tx,
        Shape {
            consent: &consent,
            client: &client,
            id: chain_id.to_string(),
            scopes: &scopes,
            created_at,
            authenticated_at: Some(authenticated_at),
            via: Via::Chain {
                chain_id: chain_id.to_string(),
                scopes: scopes.clone(),
            },
        },
        config::standing(tx, None)?,
    )?;
    Ok(Some(caller))
}

pub fn standing_reach(tx: &Connection, client_id: &str) -> Result<Option<Grants>> {
    Ok(store::standing_consent_of_client(tx, client_id)?.map(|consent| to_grants(&consent.scopes)))
}

pub fn grant_client(tx: &Connection, grant_id: &str) -> Result<Option<(String, Option<String>)>> {
    let Some(consent) = store::consent_by_grant(tx, grant_id)? else {
        return Ok(None);
    };
    let name = store::client(tx, &consent.client_id)?.map(|client| client.name());
    Ok(Some((consent.client_id, name)))
}

pub fn live_by_id(tx: &Connection, id: &str, at: &str) -> Result<Option<Caller>> {
    let Some(token) = store::access_token_by_id(tx, id)? else {
        return Ok(None);
    };
    Ok(caller_of(tx, token, Stamp::read(at)?)?.map(|(caller, _)| caller))
}

pub async fn authenticate(app: &Arc<App>, token: &str) -> Result<Option<Caller>> {
    if !super::tokens::looks_like_access_token(token) {
        return Ok(None);
    }
    let digest = digest_of(&app.settings.start.key_salt, token)?;
    let now = app.clock.instant();
    let found = app
        .db
        .read(move |tx| {
            let Some(token) = store::access_token_by_digest(tx, &digest)? else {
                return Ok(None);
            };
            caller_of(tx, token, now)
        })
        .await?;
    let Some((caller, consent)) = found else {
        return Ok(None);
    };
    let due = consent
        .last_used_at
        .is_none_or(|last| last.ms() <= now.ms() - USE_EVERY_MS);
    if due {
        let client_id = consent.client_id;
        let owner_id = consent.owner_id;
        queue_use(app, &consent.grant_id, move |tx| {
            store::note_consent_used(tx, &client_id, &owner_id, now)
        });
    }
    Ok(Some(caller))
}
