use rusqlite::Transaction;

use super::{Caller, Permission, standing_holder, unauthorized};
use crate::app::auth::session;
use crate::app::clock::Stamp;
use crate::app::config;
use crate::app::refusal::Result;

/// Whoever started a transfer, found again at every request the transfer sends.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Holder {
    Key(String),
    Grant(String),
    Session(String),
    Local,
}

impl Caller {
    pub fn transfer_holder(&self) -> Result<Holder> {
        match self {
            Caller::Key(key) => Ok(Holder::Key(key.id.clone())),
            Caller::App { grant, .. } => Ok(Holder::Grant(grant.grant_id.clone())),
            Caller::Owner(session) => Ok(Holder::Session(session.id.clone())),
            Caller::Local(_) => Ok(Holder::Local),
            Caller::Server => Err(unauthorized()),
        }
    }

    pub fn may_use_transfer(&self, holder: &Holder, maintains: bool) -> bool {
        self.transfer_holder().is_ok_and(|own| own == *holder)
            || (maintains && self.holds(Permission::InstanceMaintain))
    }
}

/// None once the credential has ended: a key revoked or expired, a grant withdrawn, a session signed out.
pub fn standing_transfer_holder(
    tx: &Transaction<'_>,
    holder: &Holder,
    at: &str,
) -> Result<Option<Caller>> {
    Ok(match holder {
        Holder::Key(id) => standing_holder(tx, &super::Maker::Key(id.clone()), at)?,
        Holder::Grant(id) => standing_holder(tx, &super::Maker::Grant(id.clone()), at)?,
        Holder::Session(id) => match session::live_by_id(tx, id, Stamp::read(at)?)? {
            Some(mut found) => {
                found.standing = config::standing(tx, None)?;
                Some(Caller::Owner(Box::new(found)))
            }
            None => None,
        },
        Holder::Local => Some(Caller::Local(config::standing(tx, None)?)),
    })
}
