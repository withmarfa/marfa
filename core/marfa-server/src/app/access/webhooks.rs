use rusqlite::Transaction;

use super::{Caller, Holder, Permission, standing_of_holder, unauthorized};
use crate::app::attention::RAISED;
use crate::app::clock::Stamp;
use crate::app::refusal::{Refusal, Result};
use crate::app::webhooks::Subscription;

/// An app's subscriptions are managed by its grant, and each is held by one refresh chain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Maker {
    Key(String),
    Grant(String),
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

    pub fn webhook_holder(&self) -> Result<Holder> {
        self.require(Permission::WebhooksManage)?;
        self.holder()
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

pub fn standing_subscriber(
    tx: &Transaction<'_>,
    subscription: &Subscription,
    at: &str,
) -> Result<Option<Caller>> {
    let held = &subscription.holder;
    let caller = match (&subscription.maker, held) {
        (Maker::Key(made), Holder::Key(id)) if made == id => standing_of_holder(tx, held, at)?,
        (Maker::Grant(grant_id), Holder::Chain { .. }) => standing_of_holder(tx, held, at)?.filter(
            |caller| matches!(caller, Caller::App { grant, .. } if grant.grant_id == *grant_id),
        ),
        _ => return Err(Refusal::unread("a webhook's holder is not its maker's")),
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
                webhook_id: subscription.id,
                maker: subscription.maker,
                url: subscription.url,
                secret: subscription.secret,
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
