use marfa_rules::schema::OWN_TABLE_TYPE;
use rusqlite::Transaction;

use super::{Caller, Permission, standing_holder, unauthorized};
use crate::app::oauth::scope::{ScopeSet, common};
use crate::app::refusal::Result;
use crate::app::{items, oauth};

/// Whoever started a transfer, found again at every request the transfer sends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Holder {
    Key(String),
    Chain { id: String, scopes: ScopeSet },
}

impl Caller {
    /// Only a credential the item API accepts can hold a transfer: its requests go through that API.
    pub fn transfer_holder(&self) -> Result<Holder> {
        match self {
            Caller::Key(key) => Ok(Holder::Key(key.id.clone())),
            Caller::App { grant, .. } => match grant.via.chain() {
                Some((id, scopes)) => Ok(Holder::Chain {
                    id: id.to_string(),
                    scopes: scopes.clone(),
                }),
                None => Err(unauthorized()),
            },
            Caller::Owner(_) | Caller::Local(_) | Caller::Server => Err(unauthorized()),
        }
    }

    /// A chain holds a transfer at its scopes within the grant and the chain's newest live token.
    pub fn queued_transfer_holder(&self, tx: &Transaction<'_>, at: &str) -> Result<Holder> {
        match (self.transfer_holder()?, self) {
            (Holder::Chain { id, scopes }, Caller::App { grant, .. }) => {
                let scopes = oauth::saved_scopes(tx, &grant.grant_id, &id, &scopes, at)?
                    .ok_or_else(unauthorized)?;
                Ok(Holder::Chain { id, scopes })
            }
            (holder, _) => Ok(holder),
        }
    }

    fn holds_transfer(&self, holder: &Holder) -> bool {
        match (self.transfer_holder(), holder) {
            (Ok(Holder::Key(own)), Holder::Key(id)) => own == *id,
            (Ok(Holder::Chain { id: own, .. }), Holder::Chain { id, .. }) => own == *id,
            _ => false,
        }
    }

    pub fn may_use_transfer(&self, holder: &Holder, maintains: bool) -> bool {
        self.holds_transfer(holder) || (maintains && self.holds(Permission::InstanceMaintain))
    }

    pub fn narrows_transfer(&self, holder: &Holder) -> Option<ScopeSet> {
        let (Holder::Chain { scopes: held, .. }, Caller::App { grant, .. }) = (holder, self) else {
            return None;
        };
        if !self.holds_transfer(holder) {
            return None;
        }
        let (_, own) = grant.via.chain()?;
        let narrowed = common(held, own);
        (!narrowed.same_literals(held)).then_some(narrowed)
    }

    pub fn chain_id(&self) -> Option<&str> {
        match self {
            Caller::App { grant, .. } => grant.via.chain().map(|(id, _)| id),
            _ => None,
        }
    }

    /// The holder of a transfer this caller holds, as it stands now and within the narrowest scopes either has. None once it has ended.
    pub fn transfer_reader(
        &self,
        tx: &Transaction<'_>,
        holder: &Holder,
        at: &str,
    ) -> Result<Option<Caller>> {
        let judged = match (holder, self.narrows_transfer(holder)) {
            (Holder::Chain { id, .. }, Some(scopes)) => Holder::Chain {
                id: id.clone(),
                scopes,
            },
            (holder, _) => holder.clone(),
        };
        standing_transfer_holder(tx, &judged, at)
    }

    /// Whether this caller may read every record a transfer's preview, report or file shows.
    pub fn may_read_shown(&self, tx: &Transaction<'_>, shown: &[Shown]) -> Result<bool> {
        for held in shown {
            let readable = match held {
                Shown::Type(type_id) => self.may_read_type(type_id),
                Shown::Item(id) => items::type_and_source_of(tx, id)?
                    .is_some_and(|(type_id, source)| self.may_read_item(&type_id, &source)),
                Shown::OwnTable => self.may_read_item(OWN_TABLE_TYPE, self.own_source()),
            };
            if !readable {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// What a transfer's preview, report or file holds records of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shown {
    Type(String),
    Item(String),
    /// A table made for the file, under the holder's own source.
    OwnTable,
}

/// None once the credential has ended: a key revoked or expired, a chain that can present no
/// token, or the chain's grant withdrawn.
pub fn standing_transfer_holder(
    tx: &Transaction<'_>,
    holder: &Holder,
    at: &str,
) -> Result<Option<Caller>> {
    match holder {
        Holder::Key(id) => standing_holder(tx, &super::Maker::Key(id.clone()), at),
        Holder::Chain { id, scopes } => oauth::chain_caller(tx, id, scopes, at),
    }
}
