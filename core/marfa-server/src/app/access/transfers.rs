use super::{Caller, Holder, Permission};
use crate::app::oauth::scope::{ScopeSet, common};

impl Caller {
    pub fn may_use_transfer(&self, holder: &Holder, maintains: bool) -> bool {
        self.is_holder(holder) || (maintains && self.holds(Permission::InstanceMaintain))
    }

    pub fn narrows_transfer(&self, holder: &Holder) -> Option<ScopeSet> {
        let (Holder::Chain { scopes: held, .. }, Caller::App { grant, .. }) = (holder, self) else {
            return None;
        };
        if !self.is_holder(holder) {
            return None;
        }
        let (_, own) = grant.via.chain()?;
        let narrowed = common(held, own);
        (!narrowed.same_literals(held)).then_some(narrowed)
    }
}
