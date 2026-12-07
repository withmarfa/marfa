use rusqlite::Transaction;

use super::{Caller, Permission, standing_holder, unauthorized};
use crate::app::refusal::Result;

/// Whoever started a transfer, found again at every request the transfer sends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Holder {
    Key(String),
    Grant(String),
}

impl Caller {
    /// Only a credential the item API accepts can hold a transfer: its requests go through that API.
    pub fn transfer_holder(&self) -> Result<Holder> {
        match self {
            Caller::Key(key) => Ok(Holder::Key(key.id.clone())),
            Caller::App { grant, .. } => Ok(Holder::Grant(grant.grant_id.clone())),
            Caller::Owner(_) | Caller::Local(_) | Caller::Server => Err(unauthorized()),
        }
    }

    pub fn may_use_transfer(&self, holder: &Holder, maintains: bool) -> bool {
        self.transfer_holder().is_ok_and(|own| own == *holder)
            || (maintains && self.holds(Permission::InstanceMaintain))
    }
}

/// None once the credential has ended: a key revoked or expired, a grant withdrawn.
pub fn standing_transfer_holder(
    tx: &Transaction<'_>,
    holder: &Holder,
    at: &str,
) -> Result<Option<Caller>> {
    match holder {
        Holder::Key(id) => standing_holder(tx, &super::Maker::Key(id.clone()), at),
        Holder::Grant(id) => standing_holder(tx, &super::Maker::Grant(id.clone()), at),
    }
}
