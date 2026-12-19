use rusqlite::Transaction;

use super::{Caller, Permission, standing_holder, unauthorized};
use crate::app::attention::RAISED;
use crate::app::clock::Stamp;
use crate::app::oauth;
use crate::app::oauth::scope::ScopeSet;
use crate::app::refusal::Result;
use crate::app::webhooks::{Subscription, open_secret};
use crate::settings::sealed::Sealer;

/// An app's subscriptions are managed by its grant, whichever token saved them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Maker {
    Key(String),
    Grant(String),
}

/// What a subscription reads as: its key, or its app's grant with the chain that holds it, if
/// known, and the scopes it may still read with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Owner {
    Key(String),
    App {
        grant_id: String,
        chain_id: Option<String>,
        scopes: ScopeSet,
    },
}

impl Owner {
    pub fn maker(&self) -> Maker {
        match self {
            Owner::Key(id) => Maker::Key(id.clone()),
            Owner::App { grant_id, .. } => Maker::Grant(grant_id.clone()),
        }
    }
}

impl Caller {
    pub fn webhook_maker(&self) -> Result<Maker> {
        self.require(Permission::WebhooksManage)?;
        match self {
            Caller::Key(key) => Ok(Maker::Key(key.id.clone())),
            Caller::App { grant, .. } => Ok(Maker::Grant(grant.grant_id.clone())),
            Caller::Local(_) | Caller::Owner(_) | Caller::Server => Err(unauthorized()),
        }
    }

    /// An app's token saves a subscription to its own refresh chain, at its scopes within the grant
    /// and the chain's newest token.
    pub fn webhook_owner(&self, tx: &Transaction<'_>, at: &str) -> Result<Owner> {
        self.require(Permission::WebhooksManage)?;
        match self {
            Caller::Key(key) => Ok(Owner::Key(key.id.clone())),
            Caller::App { grant, .. } => {
                let (chain_id, held) = grant.via.chain().ok_or_else(unauthorized)?;
                let scopes = oauth::saved_scopes(tx, &grant.grant_id, chain_id, held, at)?
                    .ok_or_else(unauthorized)?;
                Ok(Owner::App {
                    grant_id: grant.grant_id.clone(),
                    chain_id: Some(chain_id.to_string()),
                    scopes,
                })
            }
            Caller::Local(_) | Caller::Owner(_) | Caller::Server => Err(unauthorized()),
        }
    }

    pub fn webhook_reach(&self) -> Result<Option<Maker>> {
        if self.reaches_every_webhook() {
            return Ok(None);
        }
        self.webhook_redelivery_reach()
    }

    pub fn webhook_redelivery_reach(&self) -> Result<Option<Maker>> {
        self.require(Permission::WebhooksManage)?;
        match self {
            Caller::Local(_) => Ok(None),
            Caller::Owner(_) | Caller::Server => Err(unauthorized()),
            Caller::Key(_) | Caller::App { .. } => self.webhook_maker().map(Some),
        }
    }

    pub fn reaches_every_webhook(&self) -> bool {
        match self {
            Caller::Local(_) => self.holds(Permission::WebhooksManage),
            Caller::Key(_) | Caller::App { .. } => {
                self.holds(Permission::WebhooksManage) && self.holds(Permission::KeysManage)
            }
            Caller::Owner(_) | Caller::Server => false,
        }
    }
}

/// An app's subscription goes on while its grant stands, after its chain has ended.
pub fn standing_subscriber(
    tx: &Transaction<'_>,
    subscription: &Subscription,
    at: &str,
) -> Result<Option<Caller>> {
    let caller = match &subscription.owner {
        Owner::Key(id) => standing_holder(tx, &Maker::Key(id.clone()), at)?,
        Owner::App {
            grant_id,
            chain_id,
            scopes,
        } => oauth::held_caller(tx, grant_id, chain_id.as_deref(), scopes, at)?,
    };
    Ok(caller.filter(|caller| caller.holds(Permission::WebhooksManage)))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listener {
    pub webhook_id: String,
    pub maker: Maker,
    pub url: String,
    pub secret: String,
    pub expires_at: Option<Stamp>,
}

pub fn attention_listeners(
    tx: &Transaction<'_>,
    sealer: &Sealer,
    subscriptions: Vec<Subscription>,
    at: &str,
) -> Vec<Listener> {
    subscriptions
        .into_iter()
        .filter(|subscription| {
            subscription.active && subscription.events.iter().any(|name| name == RAISED)
        })
        .filter_map(|subscription| match listening(tx, &subscription, at) {
            Ok(Some(expires_at)) => Some(Listener {
                secret: open_secret(sealer, &subscription)?.expose().to_owned(),
                webhook_id: subscription.id,
                maker: subscription.owner.maker(),
                url: subscription.url,
                expires_at,
            }),
            Ok(None) => None,
            Err(refused) => {
                tracing::warn!(error = %refused, "A webhook's maker could not be read");
                None
            }
        })
        .collect()
}

fn listening(
    tx: &Transaction<'_>,
    subscription: &Subscription,
    at: &str,
) -> Result<Option<Option<Stamp>>> {
    let Some(caller) = standing_subscriber(tx, subscription, at)?.filter(Caller::reads_attention)
    else {
        return Ok(None);
    };
    Ok(Some(match &caller {
        Caller::Key(key) => key.expires_at.as_deref().map(Stamp::read).transpose()?,
        _ => None,
    }))
}
