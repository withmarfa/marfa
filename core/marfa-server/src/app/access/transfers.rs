use rusqlite::Transaction;

use super::{Caller, Permission, live_app, standing_holder, unauthorized};
use crate::app::refusal::Result;

/// Whoever started a transfer, found again at every request the transfer sends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Holder {
    Key(String),
    Token(String),
}

impl Caller {
    /// Only a credential the item API accepts can hold a transfer: its requests go through that API.
    pub fn transfer_holder(&self) -> Result<Holder> {
        match self {
            Caller::Key(key) => Ok(Holder::Key(key.id.clone())),
            Caller::App { key, .. } => Ok(Holder::Token(key.id.clone())),
            Caller::Owner(_) | Caller::Local(_) | Caller::Server => Err(unauthorized()),
        }
    }

    pub fn may_use_transfer(&self, holder: &Holder, maintains: bool) -> bool {
        self.transfer_holder().is_ok_and(|own| own == *holder)
            || (maintains && self.holds(Permission::InstanceMaintain))
    }
}

/// The holder as a request presenting its credential would be: None once a key is revoked or
/// expired, or an access token is revoked, expired or its grant withdrawn.
pub fn standing_transfer_holder(
    tx: &Transaction<'_>,
    holder: &Holder,
    at: &str,
) -> Result<Option<Caller>> {
    match holder {
        Holder::Key(id) => standing_holder(tx, &super::Maker::Key(id.clone()), at),
        Holder::Token(id) => live_app(tx, id, at),
    }
}
