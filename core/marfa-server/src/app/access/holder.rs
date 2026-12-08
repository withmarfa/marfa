use rusqlite::Transaction;

use super::{Caller, standing_holder, unauthorized};
use crate::app::oauth;
use crate::app::oauth::scope::ScopeSet;
use crate::app::refusal::Result;

/// The credential that started lasting work, found again whenever the work acts: a key, or an
/// app's refresh chain with the scopes it was started under.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Holder {
    Key(String),
    Chain { id: String, scopes: ScopeSet },
}

impl Caller {
    /// Only a key or an app's access token can hold lasting work.
    pub fn holder(&self) -> Result<Holder> {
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

    pub fn is_holder(&self, holder: &Holder) -> bool {
        match (self.holder(), holder) {
            (Ok(Holder::Key(own)), Holder::Key(id)) => own == *id,
            (Ok(Holder::Chain { id: own, .. }), Holder::Chain { id, .. }) => own == *id,
            _ => false,
        }
    }

    pub fn chain_id(&self) -> Option<&str> {
        match self {
            Caller::App { grant, .. } => grant.via.chain().map(|(id, _)| id),
            _ => None,
        }
    }
}

/// None once the credential has ended: a key revoked or expired, a chain that can present no
/// token, or the chain's grant withdrawn.
pub fn standing_of_holder(
    tx: &Transaction<'_>,
    holder: &Holder,
    at: &str,
) -> Result<Option<Caller>> {
    match holder {
        Holder::Key(id) => standing_holder(tx, &super::Maker::Key(id.clone()), at),
        Holder::Chain { id, scopes } => oauth::chain_caller(tx, id, scopes, at),
    }
}
