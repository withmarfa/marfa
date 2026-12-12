use std::collections::BTreeSet;

use marfa_rules::connector::{Connector, DEFAULT_TIER, Kinds};

use super::{Caller, Level, Permission};
use crate::app::refusal::{Code, Refusal, Result};

impl Caller {
    pub fn is_connector_key(&self, key_id: &str) -> bool {
        matches!(self, Caller::Key(key) if key.id == key_id)
    }

    pub fn host_id(&self) -> Option<&str> {
        match self {
            Caller::Key(key) if key.grants.permissions.contains(&Permission::ConnectorsHost) => {
                key.made_by.host()
            }
            _ => None,
        }
    }

    pub fn manages_connectors(&self) -> bool {
        self.holds(Permission::ConnectorsManage)
    }

    pub fn require_registering_key(&self) -> Result<()> {
        if matches!(self, Caller::Key(_)) {
            Ok(())
        } else {
            Err(Refusal::new(
                Code::Forbidden,
                "Only a key registers a connector.",
            ))
        }
    }

    pub fn sees_connector(&self, key_id: &str) -> bool {
        self.is_connector_key(key_id) || self.manages_connectors()
    }

    pub fn require_own_connector_key(&self, key_id: &str) -> Result<()> {
        if self.is_connector_key(key_id) {
            Ok(())
        } else {
            Err(Refusal::new(
                Code::Forbidden,
                "Only the connector's own key can do this.",
            ))
        }
    }

    pub fn require_connector_key_or_manager(&self, key_id: &str) -> Result<()> {
        if self.sees_connector(key_id) {
            Ok(())
        } else {
            Err(Refusal::new(
                Code::Forbidden,
                "Only the connector's own key or a manager can do this.",
            ))
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Mapped {
    tiers: Vec<(String, String)>,
    /// The enabled target types that are none of the kinds' own types: the key's type map alone
    /// decides those.
    reach: Vec<String>,
    returning: Vec<(String, String)>,
    shared: Vec<String>,
    // Every source a connector holds. Until it is read, no item counts as the owner's.
    held: Option<BTreeSet<String>>,
}

impl Mapped {
    /// Kinds landing on one type at two tiers give it the feed.
    pub fn of(kinds: &Kinds, connector: &Connector) -> Mapped {
        let mut mapped = Mapped::default();
        for kind in &connector.kinds {
            let Some(entry) = kinds.get(&kind.name).filter(|entry| entry.enabled) else {
                continue;
            };
            let target = &entry.target_type;
            if target.split('.').next() == Some("system") {
                continue;
            }
            match mapped.tiers.iter_mut().find(|(held, _)| held == target) {
                Some((_, held)) if *held != entry.tier => *held = DEFAULT_TIER.to_string(),
                Some(_) => {}
                None => mapped.tiers.push((target.clone(), entry.tier.clone())),
            }
            if connector.owns(target) {
                continue;
            }
            if !mapped.reach.contains(target) {
                mapped.reach.push(target.clone());
            }
            if entry.owner_items == Some(true) && !mapped.shared.contains(target) {
                mapped.shared.push(target.clone());
            }
        }
        mapped
    }

    pub fn returning(&mut self, from: String, to: String) {
        let held = (from, to);
        if !self.returning.contains(&held) {
            self.returning.push(held);
        }
    }

    pub fn shares_any(&self) -> bool {
        !self.shared.is_empty()
    }

    pub fn holding(&mut self, held: BTreeSet<String>) {
        self.held = Some(held);
    }

    fn opens(&self, type_id: &str, source: &str) -> bool {
        self.shared.iter().any(|held| held == type_id)
            && self
                .held
                .as_ref()
                .is_some_and(|held| !held.contains(source))
    }

    pub fn writes(&self, type_id: &str) -> bool {
        self.reach.iter().any(|held| held == type_id)
    }

    fn reads(&self, type_id: &str) -> bool {
        self.writes(type_id) || self.returning.iter().any(|(from, _)| from == type_id)
    }

    fn returns(&self, from: &str, to: &str) -> bool {
        self.returning
            .iter()
            .any(|(held, onto)| held == from && onto == to)
    }

    fn tier(&self, type_id: &str) -> &str {
        self.tiers
            .iter()
            .find(|(held, _)| held == type_id)
            .map_or(DEFAULT_TIER, |(_, tier)| tier.as_str())
    }

    fn reaches_any(&self) -> bool {
        !self.reach.is_empty() || !self.returning.is_empty()
    }
}

impl Caller {
    fn mapped(&self, source: &str) -> Option<&Mapped> {
        match self {
            Caller::Key(key) if key.source == source => key.mapped.as_ref(),
            _ => None,
        }
    }

    fn opens_owners(&self, type_id: &str, source: &str) -> bool {
        matches!(self, Caller::Key(key)
            if key.mapped.as_ref().is_some_and(|mapped| mapped.opens(type_id, source)))
    }

    fn mapped_onto(&self, type_id: &str, source: &str) -> bool {
        self.mapped(source)
            .is_some_and(|mapped| mapped.writes(type_id))
            || self.opens_owners(type_id, source)
    }

    pub fn owners_shared(&self) -> Option<(&[String], &BTreeSet<String>)> {
        match self {
            Caller::Key(key) => {
                let mapped = key.mapped.as_ref()?;
                Some((mapped.shared.as_slice(), mapped.held.as_ref()?))
            }
            _ => None,
        }
    }

    pub fn reads_mapped(&self, type_id: &str) -> bool {
        matches!(self, Caller::Key(key)
            if key.mapped.as_ref().is_some_and(|mapped| mapped.reads(type_id)))
    }

    pub fn may_read_item(&self, type_id: &str, source: &str) -> bool {
        self.may_read_type(type_id)
            || self
                .mapped(source)
                .is_some_and(|mapped| mapped.reads(type_id))
            || self.opens_owners(type_id, source)
    }

    pub fn may_hold_agreement(&self, type_id: &str, source: &str) -> bool {
        self.may_read_type(type_id) || self.mapped_onto(type_id, source)
    }

    pub fn moves_back(&self, from: &str, source: &str, to: &str) -> bool {
        self.mapped(source)
            .is_some_and(|mapped| mapped.returns(from, to))
    }

    pub fn require_item_type(&self, type_id: &str, source: &str, level: Level) -> Result<()> {
        if self.mapped_onto(type_id, source) {
            return Ok(());
        }
        self.require_type(type_id, level)
    }

    // The mapping lets a key create only under its own source, never as the owner.
    pub fn require_item_creation(&self, type_id: &str, source: &str) -> Result<()> {
        if source == self.own_source() {
            return self.require_item_type(type_id, source, Level::Write);
        }
        self.require_type(type_id, Level::Write)
    }

    // An item moved to a type the key's type map writes would stay in reach once the choice is off.
    pub fn require_move_onto(&self, from: &str, source: &str, to: &str) -> Result<()> {
        if !self.may_write_type(from)
            && self.opens_owners(from, source)
            && !self.opens_owners(to, source)
        {
            return Err(Refusal::new(
                Code::TypeNotPermitted,
                format!(
                    "This key reaches the item only as the owner's, so it cannot move it to type \"{to}\", where the mapping does not open the owner's items."
                ),
            ));
        }
        self.require_item_type(to, source, Level::Write)
    }

    pub fn require_cascade_onto(&self, type_id: &str, source: &str) -> Result<()> {
        if self.mapped_onto(type_id, source) {
            return Ok(());
        }
        self.require_cascade_to(type_id)
    }

    pub fn by_type_map(&self) -> Caller {
        match self {
            Caller::Key(key) => {
                let mut key = key.clone();
                key.mapped = None;
                key.by_type_map = true;
                Caller::Key(key)
            }
            other => other.clone(),
        }
    }

    pub fn is_plugin_connector(&self) -> bool {
        matches!(self, Caller::Key(key) if key.mapped.is_some())
    }

    pub fn purges_by_source(&self) -> bool {
        self.is_plugin_connector() && !self.holds(Permission::ItemsPurge)
    }

    pub fn require_purge_door(&self) -> Result<()> {
        if self.is_plugin_connector() {
            return Ok(());
        }
        self.require(Permission::ItemsPurge)
    }

    pub fn require_purge_under(&self, source: &str) -> Result<()> {
        if self.purges_by_source() && source == self.own_source() {
            return Ok(());
        }
        self.require(Permission::ItemsPurge)
    }

    pub fn purge_refused(&self) -> Refusal {
        super::requires(Permission::ItemsPurge)
    }

    pub(super) fn mapping_reaches_any(&self) -> bool {
        matches!(self, Caller::Key(key)
            if key.mapped.as_ref().is_some_and(Mapped::reaches_any))
    }

    pub fn tier_for(&self, type_id: &str) -> Option<&str> {
        let key = self.key()?;
        match &key.mapped {
            Some(mapped) if matches!(self, Caller::Key(_)) => Some(mapped.tier(type_id)),
            _ => Some(key.default_tier.as_str()),
        }
    }

    pub fn require_mapping_reader(&self, source: Option<&str>) -> Result<()> {
        let own =
            matches!((self, source), (Caller::Key(key), Some(source)) if key.source == source);
        if own {
            return Ok(());
        }
        self.require(Permission::ConnectorsManage)
    }

    pub fn require_connector_source(&self, source: &str) -> Result<()> {
        if self.is_local() || matches!(self, Caller::Key(key) if key.source == source) {
            Ok(())
        } else {
            Err(Refusal::new(
                Code::Forbidden,
                "Only the connector's own key can do this.",
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::key;
    use super::super::transfers::Shown;
    use super::*;

    #[test]
    fn a_type_read_through_one_source_stays_readable_only_to_that_sources_key_while_its_mapping_reaches_the_type()
     {
        let ticket = "user.ticket";
        let mapped = |reach: &[&str]| Mapped {
            reach: reach.iter().map(ToString::to_string).collect(),
            ..Mapped::default()
        };
        let caller = |reach: &[&str]| {
            let mut key = key("connector", "trk", &[], &[]);
            key.mapped = Some(mapped(reach));
            Caller::Key(Box::new(key))
        };
        let through = |source: &str| Shown::Through {
            type_id: ticket.into(),
            source: source.into(),
        };
        let mut db = rusqlite::Connection::open_in_memory().unwrap();
        let tx = db.transaction().unwrap();
        let reads = |caller: &Caller, shown: Shown| caller.may_read_shown(&tx, &[shown]).unwrap();

        let reaching = caller(&[ticket]);
        assert!(reads(&reaching, through("trk")));
        assert!(!reads(&reaching, through("another")));
        assert!(!reads(&reaching, Shown::Type(ticket.into())));
        assert!(!reads(&caller(&[]), through("trk")));
    }
}
