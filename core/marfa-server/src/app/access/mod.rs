//! Every decision of reach is made here; nothing else reads a map or names a permission as text.
//! A decision takes the state it decides on, so a write can make it inside its own transaction.

mod blobs;
mod connectors;
mod edges;
mod items;
mod jobs;
mod levers;
mod maps;
mod overview;
mod profile;
pub mod reach;
mod schema;
mod tools;
mod transfers;
mod vendors;
mod webhooks;
mod writers;

use rusqlite::Transaction;
use serde_json::{Value, json};

use super::auth::session::{self, Session};
use super::clock::Stamp;
use super::config;
use super::keys::{self, Key};
use super::oauth;
use super::oauth::offer::Reach;
use super::refusal::{Code, Refusal, Result};
use super::sources;
pub use connectors::Mapped;
pub use items::printable;
pub use jobs::Setting;
pub use levers::{Holding, Levers, OwnLevers, Standing, report_unread};
pub use maps::{Axis, Level, Map};
pub use overview::Described;
pub use schema::{Door, SchemaKind, grant_scope};
pub use tools::AdminTask;
pub use transfers::{Holder, Shown, standing_transfer_holder};
pub use vendors::{
    app_key_reach, as_stored, bind_app_key, bind_sign_in, key_reach, named_by, reach_of, reaching,
    sign_in_reach, unknown_maker_reach,
};
pub use webhooks::{
    Listener, Maker, Owner, attention_listeners, standing_owner, standing_subscriber,
};
pub use writers::types_without_writer;

macro_rules! permissions {
    ($($variant:ident = $wire:literal;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Permission {
            $($variant,)*
        }

        impl Permission {
            pub const ALL: [Permission; 15] = [$(Permission::$variant,)*];

            pub const fn word(self) -> &'static str {
                match self {
                    $(Permission::$variant => $wire,)*
                }
            }

            pub fn from_word(word: &str) -> Option<Permission> {
                match word {
                    $($wire => Some(Permission::$variant),)*
                    _ => None,
                }
            }
        }
    };
}

permissions! {
    AuditRead = "audit.read";
    BackupsManage = "backups.manage";
    BlobsManage = "blobs.manage";
    ConfigManage = "config.manage";
    ConnectorsHost = "connectors.host";
    ConnectorsManage = "connectors.manage";
    GrantsManage = "grants.manage";
    InstanceMaintain = "instance.maintain";
    InstanceRead = "instance.read";
    ItemsPurge = "items.purge";
    KeysManage = "keys.manage";
    KeysMint = "keys.mint";
    SchemaWrite = "schema.write";
    SignInsManage = "sign_ins.manage";
    WebhooksManage = "webhooks.manage";
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Grants {
    pub permissions: Vec<Permission>,
    pub maps: [Map; 5],
    pub sources: Vec<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Beyond {
    Scope(Part),
    Source(String),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Part {
    Map {
        axis: Axis,
        name: String,
        level: Level,
    },
    Permission(Permission),
}

impl Part {
    pub fn scope(&self) -> String {
        match self {
            Part::Map { axis, name, level } => axis.scope(name, *level),
            Part::Permission(permission) => permission.word().to_string(),
        }
    }

    fn named(&self) -> String {
        let words = match self {
            Part::Permission(permission) => oauth::words::power(permission.word())
                .map_or(permission.word(), |power| power.title)
                .to_string(),
            Part::Map { axis, name, level } => {
                let gives = |reach| oauth::words::gives(reach, &axis.pattern(name), None, *level);
                let (verb, object) = match axis {
                    Axis::Type => gives(Reach::Type),
                    Axis::Edge => gives(Reach::Edge),
                    Axis::Metadata => gives(Reach::Metadata),
                    Axis::Profile => gives(Reach::Profile),
                    Axis::Extension => gives(Reach::Extension),
                };
                format!("{verb} {object}")
            }
        };
        format!("\"{words}\" ({})", self.scope())
    }

    fn refused(&self, code: Code, then: &str) -> Refusal {
        let refusal = Refusal::new(
            code,
            format!(
                "This reaches {}, which you do not hold. {then}",
                self.named()
            ),
        );
        match self {
            Part::Map { axis, name, level } => {
                refusal.with_detail("grant", schema::grant(*axis, name, *level))
            }
            Part::Permission(_) => refusal,
        }
    }
}

fn source_refused(source: String) -> Refusal {
    Refusal::new(
        Code::Forbidden,
        format!("You cannot grant the source {source}."),
    )
    .with_detail("source", source)
}

impl Permission {
    /// Whether a key or an app may be given this: `connectors.host` is given only to a host's key.
    pub const fn grantable(self) -> bool {
        !matches!(self, Permission::ConnectorsHost)
    }
}

impl Grants {
    pub fn everything() -> Grants {
        Grants {
            permissions: Permission::ALL
                .into_iter()
                .filter(|permission| permission.grantable())
                .collect(),
            maps: std::array::from_fn(|_| Map::everything()),
            sources: Vec::new(),
        }
    }

    pub fn map(&self, axis: Axis) -> &Map {
        &self.maps[axis as usize]
    }

    pub fn holds(&self, permission: Permission) -> bool {
        self.permissions.contains(&permission)
    }

    pub fn first_scope_beyond(&self, wanted: &Grants) -> Option<Part> {
        [
            Axis::Extension,
            Axis::Type,
            Axis::Edge,
            Axis::Metadata,
            Axis::Profile,
        ]
        .into_iter()
        .find_map(|axis| {
            axis.first_beyond(self.map(axis), wanted.map(axis))
                .map(|(name, level)| Part::Map { axis, name, level })
        })
        .or_else(|| {
            wanted
                .permissions
                .iter()
                .find(|permission| !self.holds(**permission))
                .map(|permission| Part::Permission(*permission))
        })
    }

    pub fn first_beyond(&self, own: &str, wanted: &Grants) -> Option<Beyond> {
        self.first_scope_beyond(wanted)
            .map(Beyond::Scope)
            .or_else(|| first_source(wanted, |source| self.holds_source(own, source)))
    }

    fn holds_source(&self, own: &str, source: &str) -> bool {
        source == own || self.sources.iter().any(|claim| claim == source)
    }
}

fn first_source(wanted: &Grants, granted: impl Fn(&str) -> bool) -> Option<Beyond> {
    wanted
        .sources
        .iter()
        .find(|source| !granted(source))
        .map(|source| Beyond::Source(source.clone()))
}

fn narrows_only(beyond: Beyond, why: &str) -> Refusal {
    match beyond {
        Beyond::Scope(part) => Refusal::new(
            Code::Forbidden,
            format!(
                "This gives the key {}, which it does not hold, and {why}",
                part.named()
            ),
        )
        .with_detail("required_scope", part.scope()),
        Beyond::Source(source) => Refusal::new(
            Code::Forbidden,
            format!("This gives the key the source {source}, which it does not hold, and {why}"),
        )
        .with_detail("source", source),
    }
}

fn outlives(wanted: Option<&str>, limit: Option<&str>) -> bool {
    match (wanted, limit) {
        (_, None) => false,
        (None, Some(_)) => true,
        (Some(wanted), Some(limit)) => wanted > limit,
    }
}

fn longer_life(limit: Option<&str>) -> Refusal {
    let refusal = Refusal::new(Code::Forbidden, "A key can't outlive what it is held to.");
    match limit {
        Some(limit) => refusal.with_detail("expires_at", limit),
        None => refusal,
    }
}

fn requires(permission: Permission) -> Refusal {
    Refusal::new(
        Code::Forbidden,
        format!(
            "This operation requires the {} permission.",
            permission.word()
        ),
    )
    .with_detail("required_scope", permission.word())
}

#[derive(Debug)]
pub struct Change<'a> {
    pub grants: &'a Grants,
    pub stored: &'a Grants,
    pub life: Option<Option<&'a str>>,
    pub levers: Option<Option<&'a Levers>>,
    pub narrow_only: bool,
}

pub struct ConnectorRestore {
    pub plugins: Vec<String>,
    pub settings: Vec<String>,
    pub mappings: Vec<String>,
    pub states: Vec<String>,
    pub agreements: Vec<String>,
    pub purged_links: Vec<String>,
    /// The types of the items a connector would act on.
    pub types: Vec<String>,
}

#[derive(Clone, Debug)]
pub enum Caller {
    Local(Standing),
    Key(Box<Key>),
    Owner(Box<Session>),
    App {
        key: Box<Key>,
        grant: Box<oauth::Granted>,
    },
    /// Outlives any request that started the work, so what a job does stands on no credential.
    Server,
}

fn live_app(tx: &Transaction<'_>, token_id: &str, at: &str) -> Result<Option<Caller>> {
    Ok(match oauth::live_by_id(tx, token_id, at)? {
        Some(Caller::App { mut key, grant }) => {
            key.standing = config::standing(tx, None)?;
            Some(Caller::App { key, grant })
        }
        _ => None,
    })
}

fn current_app(
    tx: &Transaction<'_>,
    key: &Key,
    grant: &oauth::Granted,
    at: &str,
) -> Result<Option<Caller>> {
    match &grant.via {
        oauth::Via::Chain { chain_id, scopes } => oauth::chain_caller(tx, chain_id, scopes, at),
        oauth::Via::Grant { chain_id, scopes } => {
            oauth::held_caller(tx, &grant.grant_id, chain_id.as_deref(), scopes, at)
        }
        oauth::Via::Token { .. } => live_app(tx, &key.id, at),
    }
}

impl Caller {
    pub fn local() -> Caller {
        Caller::Local(Standing::default())
    }

    /// Asked of a key that has since ended, it refuses as a request bearing that key would.
    pub fn current(&self, tx: &Transaction<'_>, at: &str) -> Result<Caller> {
        match self {
            Caller::Local(_) => Ok(Caller::Local(config::standing(tx, None)?)),
            Caller::Server => Ok(Caller::Server),
            Caller::Key(held) => match keys::live_by_id(tx, &held.id, at)? {
                Some(mut key) => {
                    key.by_type_map = held.by_type_map;
                    Ok(Caller::Key(Box::new(standing_key(tx, key)?)))
                }
                None => Err(match keys::expired_at(tx, &held.id, at)? {
                    Some(end) => expired(&end),
                    None => unauthorized(),
                }),
            },
            Caller::Owner(session) => {
                let mut session = session::live_by_id(tx, &session.id, Stamp::read(at)?)?
                    .ok_or_else(unauthorized)?;
                session.standing = config::standing(tx, None)?;
                Ok(Caller::Owner(Box::new(session)))
            }
            Caller::App { key, grant } => current_app(tx, key, grant, at)?.ok_or_else(unauthorized),
        }
    }

    pub fn is_local(&self) -> bool {
        matches!(self, Caller::Local(_))
    }

    pub fn session(&self) -> Option<&Session> {
        match self {
            Caller::Owner(session) => Some(session),
            _ => None,
        }
    }

    pub fn require_recent(&self, at: &str) -> Result<()> {
        match self.session() {
            Some(session) if !session.is_recent(Stamp::read(at)?) => {
                Err(Refusal::needs_recent_sign_in())
            }
            _ => Ok(()),
        }
    }

    pub fn require_settings_restore(&self, settings: &[String]) -> Result<()> {
        if settings.is_empty() || self.holds(Permission::ConfigManage) {
            return Ok(());
        }
        Err(Refusal::new(
            Code::Forbidden,
            format!(
                "Restoring this archive would store settings, which requires the config.manage permission: {}.",
                settings.join(", ")
            ),
        )
        .with_detail("required_scope", Permission::ConfigManage.word())
        .with_detail("settings", settings.to_vec()))
    }

    pub fn require_connector_restore(&self, storing: &ConnectorRestore) -> Result<()> {
        let ConnectorRestore {
            plugins,
            settings,
            mappings,
            states,
            agreements,
            purged_links,
            types,
        } = storing;
        let kept = |names: &[String], what: &str| -> Vec<String> {
            names.iter().map(|name| format!("{name} {what}")).collect()
        };
        let named: Vec<String> = [
            plugins.clone(),
            settings.clone(),
            kept(mappings, "mapping"),
            kept(states, "state"),
            kept(agreements, "agreements"),
            kept(purged_links, "purged links"),
            kept(types, "items"),
        ]
        .concat();
        if named.is_empty() || self.holds(Permission::ConnectorsManage) {
            return Ok(());
        }
        Err(Refusal::new(
            Code::Forbidden,
            format!(
                "Restoring this archive would install a plugin's connector or store a connector's settings, mapping, state, agreements or purged links, or items a connector acts on, which requires the connectors.manage permission: {}.",
                named.join(", ")
            ),
        )
        .with_detail("required_scope", Permission::ConnectorsManage.word())
        .with_detail("plugins", plugins.clone())
        .with_detail("connector_settings", settings.clone())
        .with_detail("connector_mappings", mappings.clone())
        .with_detail("connector_states", states.clone())
        .with_detail("connector_agreements", agreements.clone())
        .with_detail("connector_purged_links", purged_links.clone())
        .with_detail("connector_types", types.clone()))
    }

    /// A key has no sign-in to renew, so it is refused rather than challenged.
    pub fn require_step_up(&self, permission: Permission, at: &str) -> Result<()> {
        match self {
            Caller::Local(_) => Ok(()),
            Caller::Owner(_) => self.require(permission),
            Caller::Key(_) => {
                self.require(permission)?;
                Err(Refusal::app_sign_in_required())
            }
            Caller::Server => Err(Refusal::app_sign_in_required()),
            Caller::App { grant, .. } => {
                self.require(permission)?;
                let now = Stamp::read(at)?;
                let recent = grant
                    .authenticated_at
                    .is_some_and(|signed_in| session::recent(signed_in, now));
                if recent {
                    Ok(())
                } else {
                    Err(Refusal::insufficient_user_authentication(
                        session::RECENT_SECONDS,
                    ))
                }
            }
        }
    }

    pub fn app_made(&self) -> bool {
        match self {
            Caller::App { .. } => true,
            Caller::Key(key) => key.made_by != crate::app::keys::Maker::Owner,
            Caller::Local(_) | Caller::Owner(_) | Caller::Server => false,
        }
    }

    pub fn key(&self) -> Option<&Key> {
        match self {
            Caller::Local(_) | Caller::Owner(_) | Caller::Server => None,
            Caller::Key(key) | Caller::App { key, .. } => Some(key),
        }
    }

    /// A browser session holds nothing: it acts only on the sign-in pages, as the owner.
    pub fn holds(&self, permission: Permission) -> bool {
        match self {
            Caller::Local(_) | Caller::Server => true,
            Caller::Owner(_) => false,
            Caller::Key(key) | Caller::App { key, .. } => key.grants.holds(permission),
        }
    }

    pub fn require(&self, permission: Permission) -> Result<()> {
        if self.holds(permission) {
            Ok(())
        } else {
            Err(requires(permission))
        }
    }

    pub fn require_local(&self) -> Result<()> {
        if self.is_local() {
            Ok(())
        } else {
            Err(Refusal::needs_local(
                "Only the private local command can do this.",
            ))
        }
    }

    pub fn require_owner(&self) -> Result<()> {
        if matches!(self, Caller::Local(_) | Caller::Owner(_)) {
            Ok(())
        } else {
            Err(Refusal::new(Code::Forbidden, "Only the owner can do this."))
        }
    }

    pub fn require_passkeys(&self) -> Result<()> {
        match self {
            Caller::Owner(_) => Ok(()),
            _ => self.require(Permission::SignInsManage),
        }
    }

    pub fn manages_keys(&self) -> bool {
        self.holds(Permission::KeysManage)
    }

    pub fn require_key_door(&self) -> Result<()> {
        if self.manages_keys() {
            Ok(())
        } else {
            self.require(Permission::KeysMint)
        }
    }

    pub fn reaches(&self, target: &Key) -> bool {
        match self {
            Caller::Local(_) | Caller::Server => true,
            Caller::Owner(_) => false,
            Caller::Key(key) | Caller::App { key, .. } => {
                key.id == target.id
                    || key.grants.holds(Permission::KeysManage)
                    || key
                        .grants
                        .first_beyond(&key.source, &target.grants)
                        .is_none()
            }
        }
    }

    pub fn whole_set(&self) -> Grants {
        match self {
            Caller::Local(_) | Caller::Server => Grants::everything(),
            Caller::Owner(_) => Grants::default(),
            Caller::Key(key) | Caller::App { key, .. } => key.grants.clone(),
        }
    }

    pub fn stored_set(&self) -> Grants {
        match self {
            Caller::Key(key) | Caller::App { key, .. } => {
                let mut stored = key.grants.clone();
                if let Some(types) = &key.stored_types {
                    stored.maps[Axis::Type as usize] = types.clone();
                }
                stored
            }
            Caller::Local(_) | Caller::Owner(_) | Caller::Server => self.whole_set(),
        }
    }

    /// A key may not store more than the caller stores, whatever either reaches now.
    pub fn check_stored_ceiling(&self, wanted: &Grants) -> Result<()> {
        let held = match self {
            Caller::Local(_) | Caller::Server => return Ok(()),
            Caller::Owner(_) => Grants::default(),
            Caller::Key(key) => as_stored(key),
            Caller::App { key, .. } => key.grants.clone(),
        };
        match held.first_scope_beyond(wanted) {
            Some(part) => Err(self.refused(Beyond::Scope(part))),
            None => Ok(()),
        }
    }

    pub fn check_ceiling(&self, wanted: &Grants) -> Result<()> {
        let nothing = Grants::default();
        let held = match self {
            Caller::Local(_) | Caller::Server => return Ok(()),
            Caller::Owner(_) => &nothing,
            Caller::Key(key) | Caller::App { key, .. } => &key.grants,
        };
        let beyond = held
            .first_scope_beyond(wanted)
            .map(Beyond::Scope)
            .or_else(|| first_source(wanted, |source| self.may_grant(source)));
        beyond.map_or(Ok(()), |beyond| Err(self.refused(beyond)))
    }

    fn refused(&self, beyond: Beyond) -> Refusal {
        let part = match beyond {
            Beyond::Scope(part) => part,
            Beyond::Source(source) => return source_refused(source),
        };
        let then = self.way_to_hold().map_or_else(
            || "Ask for less.".to_string(),
            |way| format!("Ask for less, or {way}."),
        );
        part.refused(Code::Forbidden, &then)
            .with_detail("required_scope", part.scope())
    }

    fn way_to_hold(&self) -> Option<&'static str> {
        match self {
            Caller::App { .. } => Some("sign in again asking for it"),
            Caller::Key(_) => Some("use a key that holds it"),
            Caller::Local(_) | Caller::Owner(_) | Caller::Server => None,
        }
    }

    pub fn check_life(&self, wanted: Option<&str>) -> Result<()> {
        let limit = self.key().and_then(|key| key.expires_at.as_deref());
        if outlives(wanted, limit) {
            Err(longer_life(limit))
        } else {
            Ok(())
        }
    }

    pub fn holds_source(&self, source: &str) -> bool {
        match self {
            Caller::Local(_) | Caller::Server => true,
            Caller::Owner(_) => false,
            Caller::Key(key) | Caller::App { key, .. } => {
                key.grants.holds_source(&key.source, source)
            }
        }
    }

    pub fn names_imports(&self) -> bool {
        matches!(self, Caller::Key(_) | Caller::App { .. })
    }

    pub fn may_grant(&self, source: &str) -> bool {
        self.holds_source(source) || (self.manages_keys() && !sources::reserved(source))
    }

    pub fn check_own_source(&self, source: &str, claimed_elsewhere: bool) -> Result<()> {
        if claimed_elsewhere && !self.may_grant(source) {
            Err(source_refused(source.to_string()))
        } else {
            Ok(())
        }
    }

    /// Whoever takes a held source as its own takes over what a connector keeps there.
    pub fn check_held_source(&self, source: &str, held: bool) -> Result<()> {
        if held && !self.manages_keys() {
            Err(requires(Permission::KeysManage).with_detail("source", source))
        } else {
            Ok(())
        }
    }

    pub fn check_update(&self, target: &Key, change: &Change<'_>) -> Result<()> {
        if change.levers.is_some() {
            self.require(Permission::ConfigManage)?;
        }
        let limit = target.expires_at.as_deref();
        let app_made = target.oauth_client_id.is_some();
        let widening = target
            .grants
            .first_beyond(&target.source, change.grants)
            .or_else(|| as_stored(target).first_beyond(&target.source, change.stored));
        let widens = widening.is_some();
        let lengthens = change.life.is_some_and(|wanted| outlives(wanted, limit));
        if let Some(beyond) = widening {
            let why = if app_made {
                Some("a key an app made can only be narrowed.")
            } else if change.narrow_only {
                Some("narrow_only refuses a widening.")
            } else if !self.is_local() && !self.holds(Permission::KeysMint) {
                Some("keys.manage only narrows a key. Widening a key needs keys.mint.")
            } else {
                None
            };
            if let Some(why) = why {
                return Err(narrows_only(beyond, why));
            }
        }
        if lengthens && (change.narrow_only || (app_made && !self.manages_keys())) {
            return Err(longer_life(limit));
        }
        if change.narrow_only
            && change
                .levers
                .is_some_and(|levers| !target.levers.already(levers))
        {
            return Err(Refusal::new(
                Code::Forbidden,
                "narrow_only refuses a change to enforcement_override.",
            )
            .with_detail("field", "enforcement_override"));
        }
        if self.is_local() {
            return Ok(());
        }
        if !widens && self.manages_keys() {
            return match change.life {
                Some(wanted) if lengthens => self.check_life(wanted),
                _ => Ok(()),
            };
        }
        self.require(Permission::KeysMint)?;
        self.check_ceiling(change.grants)?;
        self.check_stored_ceiling(change.stored)?;
        match change.life {
            Some(wanted) => self.check_life(wanted),
            None if widens => self.check_life(limit),
            None => Ok(()),
        }
    }

    pub fn sees_source(&self, source: &str) -> bool {
        self.manages_keys() || self.may_grant(source)
    }

    pub fn require_may_name(&self, source: &str) -> Result<()> {
        if self.sees_source(source) {
            Ok(())
        } else {
            Err(requires(Permission::KeysManage))
        }
    }

    pub fn audit_id(&self) -> Option<String> {
        match self {
            Caller::Local(_) => Some("local:process".to_string()),
            Caller::Server => None,
            Caller::Key(key) => Some(key.id.clone()),
            Caller::App { grant, .. } => Some(grant.grant_id.clone()),
            Caller::Owner(session) => Some(format!("owner:{}", session.id)),
        }
    }

    pub fn actor(&self) -> Value {
        match self {
            Caller::Local(_) => json!({ "kind": "local", "id": "local", "name": "Local command" }),
            Caller::Server => json!({ "kind": "server", "id": "server", "name": "Marfa" }),
            Caller::Key(key) => json!({ "kind": "key", "id": key.id, "name": key.shown_name() }),
            Caller::Owner(session) => {
                json!({ "kind": "browser", "id": session.id, "name": session.name() })
            }
            Caller::App { key, grant } => {
                json!({ "kind": "app", "id": grant.grant_id, "name": key.shown_name() })
            }
        }
    }
}

fn standing_key(tx: &Transaction<'_>, mut key: Key) -> Result<Key> {
    bind_app_key(tx, &mut key)?;
    key.mapped = if key.by_type_map {
        None
    } else {
        super::mapping::reach(tx, &key.source)?
    };
    key.standing = match &key.levers {
        OwnLevers::Unread(text) => {
            report_unread(&key.id, text);
            Standing::closed()
        }
        own => config::standing(tx, own.readable())?,
    };
    Ok(key)
}

fn live_key(tx: &Transaction<'_>, id: &str, at: &str) -> Result<Option<Caller>> {
    keys::live_by_id(tx, id, at)?
        .map(|key| Ok(Caller::Key(Box::new(standing_key(tx, key)?))))
        .transpose()
}

pub fn unauthorized() -> Refusal {
    Refusal::new(Code::Unauthorized, "A valid credential is required.")
}

/// Told only to a request bearing the key's own secret.
pub fn expired(at: &str) -> Refusal {
    Refusal::new(
        Code::Unauthorized,
        format!("This key expired at {at}. Use a key that has not expired."),
    )
    .with_detail("expired_at", at)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn map(axis: Axis, value: Value) -> Map {
        axis.from_body(&value).expect("a good map")
    }

    fn key(id: &str, source: &str, permissions: &[Permission], sources: &[&str]) -> Key {
        Key {
            id: id.into(),
            label: id.into(),
            source: source.into(),
            default_tier: "library".into(),
            oauth_client_id: None,
            made_by: crate::app::keys::Maker::Owner,
            grants: Grants {
                permissions: permissions.to_vec(),
                maps: Default::default(),
                sources: sources.iter().map(ToString::to_string).collect(),
            },
            stored_types: None,
            levers: OwnLevers::Unset,
            standing: Standing::default(),
            mapped: None,
            by_type_map: false,
            created_at: String::new(),
            expires_at: None,
            last_used_at: None,
        }
    }

    fn with_map(mut key: Key, axis: Axis, value: Value) -> Key {
        key.grants.maps[axis as usize] = map(axis, value);
        key
    }

    #[test]
    fn an_apps_sign_in_stands_for_fifteen_minutes_and_the_challenge_says_so() {
        const NOW: i64 = 1_800_000_000_000;
        const FIFTEEN_MINUTES_MS: i64 = 900_000;
        let at = |ms: i64| Stamp::from_ms(ms).unwrap().text();
        let app = Caller::App {
            key: Box::new(key("app", "mine", &[Permission::BackupsManage], &[])),
            grant: Box::new(oauth::Granted {
                client_id: "client".into(),
                owner_id: "owner".into(),
                grant_id: "grant".into(),
                authenticated_at: Some(Stamp::from_ms(NOW).unwrap()),
                via: oauth::Via::Grant {
                    chain_id: None,
                    scopes: oauth::scope::ScopeSet::default(),
                },
            }),
        };
        let step_up = |ms: i64| app.require_step_up(Permission::BackupsManage, &at(ms));
        step_up(NOW).unwrap();
        step_up(NOW + FIFTEEN_MINUTES_MS).unwrap();
        let refused = step_up(NOW + FIFTEEN_MINUTES_MS + 1).unwrap_err();
        assert_eq!(refused.code, Code::InsufficientUserAuthentication);
        assert_eq!(
            refused.details.and_then(|d| d.get("max_age").cloned()),
            Some(json!(900))
        );
    }

    #[test]
    fn guidance_takes_an_apps_recent_sign_in_or_a_key_the_owner_made() {
        const NOW: i64 = 1_800_000_000_000;
        const FIFTEEN_MINUTES_MS: i64 = 900_000;
        let at = |ms: i64| Stamp::from_ms(ms).unwrap().text();
        let signed_in = |permissions: &[Permission]| Caller::App {
            key: Box::new(app_key(key("app", "mine", permissions, &[]))),
            grant: Box::new(oauth::Granted {
                client_id: "client".into(),
                owner_id: "owner".into(),
                grant_id: "grant".into(),
                authenticated_at: Some(Stamp::from_ms(NOW).unwrap()),
                via: oauth::Via::Grant {
                    chain_id: None,
                    scopes: oauth::scope::ScopeSet::default(),
                },
            }),
        };
        let writer = signed_in(&[Permission::SchemaWrite]);
        let write =
            |caller: &Caller, ms: i64| caller.require_guidance(None, Some("Use it."), &at(ms));

        write(&writer, NOW).unwrap();
        write(&writer, NOW + FIFTEEN_MINUTES_MS).unwrap();
        for late in [NOW + FIFTEEN_MINUTES_MS + 1, NOW - 1] {
            let refused = write(&writer, late).unwrap_err();
            assert_eq!(refused.code, Code::InsufficientUserAuthentication);
            assert_eq!(refusal_detail(&refused, "max_age"), Some(json!(900)));
        }
        let stale = at(NOW + FIFTEEN_MINUTES_MS + 1);
        writer
            .require_guidance(Some("Kept."), Some("Kept."), &stale)
            .unwrap();
        writer
            .require_guidance(Some("Kept."), None, &at(NOW))
            .unwrap();
        assert_eq!(
            writer
                .require_guidance(Some("Kept."), None, &stale)
                .unwrap_err()
                .code,
            Code::InsufficientUserAuthentication
        );

        let lacking = write(&signed_in(&[]), NOW + FIFTEEN_MINUTES_MS + 1).unwrap_err();
        assert_eq!(lacking.code, Code::Forbidden);
        assert_eq!(
            refusal_detail(&lacking, "required_scope"),
            Some(json!("schema.write"))
        );

        let owners = Caller::Key(Box::new(key("o", "o", &[Permission::SchemaWrite], &[])));
        write(&owners, NOW).unwrap();
        write(&Caller::local(), NOW).unwrap();
        let mut minted = key("m", "m", &[Permission::SchemaWrite], &[]);
        minted.made_by = crate::app::keys::Maker::App("client".into());
        let mut unknown = key("u", "u", &[Permission::SchemaWrite], &[]);
        unknown.made_by = crate::app::keys::Maker::Unknown;
        for refused in [
            app_key(key("a", "a", &[Permission::SchemaWrite], &[])),
            minted,
            unknown,
        ] {
            let refused = write(&Caller::Key(Box::new(refused)), NOW).unwrap_err();
            assert_eq!(refused.code, Code::Forbidden);
            assert_eq!(
                refusal_detail(&refused, "changes"),
                Some(json!(["guidance"]))
            );
        }
    }

    fn grants_of(value: Value) -> Grants {
        let mut grants = Grants::default();
        grants.maps[Axis::Type as usize] = map(Axis::Type, value);
        grants
    }

    fn type_level(grants: &Grants, name: &str) -> Level {
        Axis::Type.level(grants.map(Axis::Type), name)
    }

    #[test]
    fn an_apps_sign_in_reaches_its_own_vendors_and_only_the_app_data_its_grant_names() {
        let own = ["app.mine".to_string()];
        let held = sign_in_reach(
            &grants_of(json!({ "*": "write", "app.*": "none", "app.other.*": "read" })),
            &own,
        );
        assert_eq!(type_level(&held, "app.mine.setting"), Level::Write);
        assert_eq!(type_level(&held, "app.other.setting"), Level::Read);
        assert_eq!(type_level(&held, "app.third.setting"), Level::None);

        let reader = sign_in_reach(&grants_of(json!({ "core.note": "read" })), &own);
        assert_eq!(type_level(&reader, "app.mine.setting"), Level::Read);
        assert_eq!(type_level(&reader, "app.third.setting"), Level::None);

        let every_app = sign_in_reach(&grants_of(json!({ "app.*": "write" })), &own);
        assert_eq!(type_level(&every_app, "app.mine.setting"), Level::Write);
        assert_eq!(type_level(&every_app, "app.other.setting"), Level::Write);
    }

    fn wide_key() -> Grants {
        grants_of(json!({ "*": "write" }))
    }

    #[test]
    fn a_key_an_app_made_reaches_app_data_only_as_its_map_names_it_there_within_its_apps_live_grant()
     {
        let own = ["app.mine".to_string()];
        let content = grants_of(json!({ "*": "write", "app.*": "none" }));
        let every_app = grants_of(json!({ "*": "write", "app.*": "write" }));

        let unnamed = key_reach(&wide_key(), Some(&content), &own);
        assert_eq!(type_level(&unnamed, "app.mine.setting"), Level::None);
        assert_eq!(type_level(&unnamed, "core.note"), Level::Write);
        let unnamed = key_reach(&wide_key(), Some(&every_app), &own);
        assert_eq!(type_level(&unnamed, "app.mine.setting"), Level::None);
        assert_eq!(type_level(&unnamed, "app.other.setting"), Level::None);
        let disconnected = key_reach(&wide_key(), None, &own);
        assert_eq!(type_level(&disconnected, "app.mine.setting"), Level::None);

        let old = grants_of(json!({ "*": "write", "app.*": "write" }));
        let reach = key_reach(&old, Some(&content), &own);
        assert_eq!(type_level(&reach, "app.mine.setting"), Level::Write);
        assert_eq!(type_level(&reach, "app.other.setting"), Level::None);
        let reach = key_reach(&old, Some(&every_app), &own);
        assert_eq!(type_level(&reach, "app.other.setting"), Level::Write);

        let narrow = grants_of(json!({ "core.note": "read", "app.*": "read" }));
        let reach = key_reach(&narrow, Some(&every_app), &own);
        assert_eq!(type_level(&reach, "app.other.setting"), Level::Read);
        assert_eq!(type_level(&reach, "app.mine.setting"), Level::Read);

        let asked = grants_of(json!({ "app.mine.*": "write" }));
        let reader = grants_of(json!({ "*": "read" }));
        let reach = key_reach(&asked, Some(&reader), &own);
        assert_eq!(type_level(&reach, "app.mine.setting"), Level::Read);
        let reach = key_reach(&asked, Some(&content), &own);
        assert_eq!(type_level(&reach, "app.mine.setting"), Level::Write);
        let reach = key_reach(&asked, None, &own);
        assert_eq!(type_level(&reach, "app.mine.setting"), Level::Write);
        let moved = key_reach(&asked, Some(&content), &[]);
        assert_eq!(type_level(&moved, "app.mine.setting"), Level::None);

        let named = grants_of(json!({ "*": "read", "app.mine.setting": "write" }));
        let reach = key_reach(&named, Some(&reader), &own);
        assert_eq!(type_level(&reach, "app.mine.setting"), Level::Read);
        assert_eq!(type_level(&reach, "app.mine.other"), Level::None);

        let mine = grants_of(json!({ "*": "write", "app.mine.*": "write" }));
        let fenced_grant = grants_of(json!({ "*": "write", "app.mine.secret": "none" }));
        let reach = key_reach(&mine, Some(&fenced_grant), &own);
        assert_eq!(type_level(&reach, "app.mine.secret"), Level::None);
        assert_eq!(type_level(&reach, "app.mine.setting"), Level::Write);
        let fenced = grants_of(json!({
            "*": "write",
            "app.mine.*": "write",
            "app.mine.secret": "none",
        }));
        let reach = key_reach(&fenced, Some(&content), &own);
        assert_eq!(type_level(&reach, "app.mine.secret"), Level::None);
        assert_eq!(type_level(&reach, "app.mine.setting"), Level::Write);

        let exact = grants_of(json!({ "*": "read", "app.other.setting": "read" }));
        let granted =
            grants_of(json!({ "*": "read", "app.*": "none", "app.other.setting": "read" }));
        let reach = key_reach(&exact, Some(&granted), &own);
        assert_eq!(type_level(&reach, "app.other.setting"), Level::Read);
        assert_eq!(type_level(&reach, "app.other.else"), Level::None);
    }

    #[test]
    fn a_kept_key_an_app_made_reaches_its_own_vendor_as_its_map_names_it_there() {
        let own = ["app.mine".to_string()];
        let stored = grants_of(json!({ "core.note": "read", "app.*": "write" }));
        let kept = key_reach(&stored, None, &own);
        assert_eq!(type_level(&kept, "app.mine.setting"), Level::Write);
        assert_eq!(type_level(&kept, "app.other.setting"), Level::None);
        let reader = grants_of(json!({ "core.note": "read" }));
        let reach = key_reach(&stored, Some(&reader), &own);
        assert_eq!(type_level(&reach, "app.mine.setting"), Level::Read);
        assert_eq!(type_level(&reach, "app.other.setting"), Level::None);
    }

    #[test]
    fn an_entry_that_covers_no_type_gives_a_key_an_app_made_nothing_under_app() {
        let own = ["app.mine".to_string()];
        let mut odd = Grants::default();
        odd.maps[Axis::Type as usize] = Map::from_stored(serde_json::Map::from_iter([(
            "core.note?".to_string(),
            json!("write"),
        )]));
        let writer = grants_of(json!({ "*": "write" }));
        for grant in [Some(&writer), None] {
            let reach = key_reach(&odd, grant, &own);
            assert_eq!(type_level(&reach, "app.mine.setting"), Level::None);
            assert_eq!(type_level(&reach, "core.note"), Level::None);
        }
    }

    #[test]
    fn a_key_of_unknown_maker_reaches_only_what_its_map_names_under_app_and_no_vendor_an_app_holds()
    {
        let held = ["app.held".to_string()];
        let stored = grants_of(json!({
            "*": "write",
            "app.*": "write",
            "app.held.setting": "write",
            "app.held.*": "write",
            "app.mine.setting": "read",
        }));
        let reach = unknown_maker_reach(&stored, &held);
        assert_eq!(type_level(&reach, "app.held.setting"), Level::None);
        assert_eq!(type_level(&reach, "app.held.other"), Level::None);
        assert_eq!(type_level(&reach, "app.mine.setting"), Level::Read);
        assert_eq!(type_level(&reach, "app.unheld.setting"), Level::Write);
        assert_eq!(type_level(&reach, "core.note"), Level::Write);
        for narrow in [json!({ "core.note": "write" }), json!({ "*": "write" })] {
            let reach = unknown_maker_reach(&grants_of(narrow), &held);
            assert_eq!(type_level(&reach, "app.unheld.setting"), Level::None);
            assert_eq!(type_level(&reach, "app.held.setting"), Level::None);
        }
    }

    #[test]
    fn a_key_of_unknown_maker_moves_no_vendor_and_changes_no_guidance() {
        let mut unknown = key(
            "old",
            "old",
            &[Permission::GrantsManage, Permission::SchemaWrite],
            &[],
        );
        unknown.made_by = crate::app::keys::Maker::Unknown;
        let owners = key(
            "owner",
            "owner",
            &[Permission::GrantsManage, Permission::SchemaWrite],
            &[],
        );
        let unknown = Caller::Key(Box::new(unknown));
        let owners = Caller::Key(Box::new(owners));
        owners
            .require_vendor_move("2026-01-01T00:00:00.000Z")
            .unwrap();
        owners.require_guidance(None, Some("Use it."), "").unwrap();
        assert_eq!(
            unknown
                .require_vendor_move("2026-01-01T00:00:00.000Z")
                .unwrap_err()
                .code,
            Code::Forbidden
        );
        assert_eq!(
            unknown
                .require_guidance(None, Some("Use it."), "")
                .unwrap_err()
                .code,
            Code::Forbidden
        );
        unknown
            .require_guidance(Some("Kept."), Some("Kept."), "")
            .unwrap();
        assert_eq!(unknown.maker(), crate::app::keys::Maker::Unknown);
    }

    #[test]
    fn a_vendor_with_no_type_is_judged_by_the_entry_that_covers_all_its_types() {
        let judged = |types: Value, under: &[&str], removing: bool| {
            let under: Vec<String> = under.iter().map(ToString::to_string).collect();
            app(with_map(key("k", "mine", &[], &[]), Axis::Type, types))
                .require_vendor_types("app.acme", &under, removing, false)
        };
        for (types, reads, writes) in [
            (json!({}), false, false),
            (json!({ "app.acme.a": "write" }), false, false),
            (json!({ "app.acme.*": "read" }), true, false),
            (json!({ "app.*": "write" }), true, true),
            (
                json!({ "app.*": "write", "app.acme.*": "none" }),
                false,
                false,
            ),
        ] {
            assert_eq!(judged(types.clone(), &[], false).is_ok(), reads, "{types}");
            assert_eq!(judged(types.clone(), &[], true).is_ok(), writes, "{types}");
        }
        judged(json!({ "app.acme.a": "write" }), &["app.acme.a"], true).unwrap();
        Caller::Local(Standing::default())
            .require_vendor_types("app.acme", &[], true, false)
            .unwrap();
    }

    #[test]
    fn a_credential_cannot_write_a_system_type_whatever_its_map_says() {
        let wide = with_map(
            key("wide", "mine", &[], &[]),
            Axis::Type,
            json!({ "*": "write" }),
        );
        let app = Caller::App {
            key: Box::new(wide.clone()),
            grant: Box::new(oauth::Granted {
                client_id: "client".into(),
                owner_id: "owner".into(),
                grant_id: "grant".into(),
                authenticated_at: None,
                via: oauth::Via::Grant {
                    chain_id: None,
                    scopes: oauth::scope::ScopeSet::default(),
                },
            }),
        };
        for credential in [Caller::Key(Box::new(wide)), app] {
            let refused = credential
                .require_type("system.connection", Level::Write)
                .unwrap_err();
            assert_eq!(refused.code, Code::TypeNotPermitted);
            credential.require_type("core.note", Level::Write).unwrap();
            credential.require_type("system.view", Level::Read).unwrap();
        }
        for direct in [Caller::local(), Caller::Server] {
            direct
                .require_type("system.connection", Level::Write)
                .unwrap();
        }
    }

    #[test]
    fn a_credential_reads_system_connection_items_only_with_grants_manage() {
        let every = |permissions: &[Permission]| {
            Caller::Key(Box::new(with_map(
                key("k", "mine", permissions, &[]),
                Axis::Type,
                json!({ "*": "read" }),
            )))
        };
        let plain = every(&[]);
        assert!(plain.may_read_type("core.note"));
        assert!(plain.may_read_type("system.folder"));
        assert!(!plain.may_read_type("system.connection"));
        assert!(!plain.may_read_every_type());
        let refused = plain
            .require_type("system.connection", Level::Read)
            .unwrap_err();
        assert_eq!(refused.code, Code::Forbidden);
        assert_eq!(
            refused
                .details
                .and_then(|d| d.get("required_scope").cloned()),
            Some(json!("grants.manage"))
        );

        let manager = every(&[Permission::GrantsManage]);
        assert!(manager.may_read_type("system.connection"));
        assert!(manager.may_read_every_type());
        manager
            .require_type("system.connection", Level::Read)
            .unwrap();
        let unmapped = Caller::Key(Box::new(key("m", "mine", &[Permission::GrantsManage], &[])));
        assert!(!unmapped.may_read_type("system.connection"));
        assert_eq!(
            unmapped
                .require_type("system.connection", Level::Read)
                .unwrap_err()
                .code,
            Code::TypeNotPermitted
        );
        for direct in [Caller::local(), Caller::Server] {
            assert!(direct.may_read_type("system.connection"));
            assert!(direct.may_read_every_type());
        }
    }

    #[test]
    fn a_key_reaches_what_holds_nothing_beyond_it() {
        use Permission::{AuditRead, KeysManage, KeysMint};
        let minter = |sources: &[&str]| key("minter", "mine", &[KeysMint], sources);
        let wide_types = |key: Key| with_map(key, Axis::Type, json!({ "*": "write" }));
        let bare = key("target", "t", &[], &[]);
        for (name, caller, target, reached) in [
            ("nothing is within reach", minter(&[]), bare.clone(), true),
            (
                "itself",
                minter(&[]),
                key("minter", "mine", &[KeysMint], &[]),
                true,
            ),
            (
                "a wider self",
                key("minter", "mine", &[], &[]),
                wide_types(key("minter", "mine", &[], &[])),
                true,
            ),
            (
                "a permission beyond it",
                minter(&[]),
                key("t", "t", &[AuditRead], &[]),
                false,
            ),
            (
                "the same permission",
                minter(&[]),
                key("t", "t", &[KeysMint], &[]),
                true,
            ),
            (
                "a wider type map",
                minter(&[]),
                wide_types(bare.clone()),
                false,
            ),
            (
                "a wider edge map",
                minter(&[]),
                with_map(bare.clone(), Axis::Edge, json!({ "about": "read" })),
                false,
            ),
            (
                "a wider extension map",
                minter(&[]),
                with_map(bare.clone(), Axis::Extension, json!({ "x": "read" })),
                false,
            ),
            (
                "a wider metadata map",
                minter(&[]),
                with_map(bare.clone(), Axis::Metadata, json!({ "types": "write" })),
                false,
            ),
            (
                "a wider profile map",
                minter(&[]),
                with_map(bare.clone(), Axis::Profile, json!({ "name": "read" })),
                false,
            ),
            (
                "a claim it can't grant",
                minter(&[]),
                key("t", "t", &[], &["theirs"]),
                false,
            ),
            (
                "a claim of its own source",
                minter(&[]),
                key("t", "t", &[], &["mine"]),
                true,
            ),
            (
                "a claim it holds",
                minter(&["ours"]),
                key("t", "t", &[], &["ours"]),
                true,
            ),
            (
                "a claim differing in case",
                minter(&["ours"]),
                key("t", "t", &[], &["Ours"]),
                false,
            ),
            (
                "a wider key, through keys.manage",
                key("m", "m", &[KeysManage], &[]),
                wide_types(key("t", "t", &[AuditRead], &["x"])),
                true,
            ),
            (
                "a target carved out of what the caller denies",
                with_map(
                    minter(&[]),
                    Axis::Type,
                    json!({ "*": "write", "core.note": "none" }),
                ),
                with_map(bare.clone(), Axis::Type, json!({ "*": "read" })),
                false,
            ),
            (
                "a target that carries the caller's denial",
                with_map(
                    minter(&[]),
                    Axis::Type,
                    json!({ "*": "write", "core.note": "none" }),
                ),
                with_map(
                    bare.clone(),
                    Axis::Type,
                    json!({ "*": "read", "core.note": "none" }),
                ),
                true,
            ),
        ] {
            assert_eq!(
                Caller::Key(Box::new(caller)).reaches(&target),
                reached,
                "{name}"
            );
        }
        assert!(Caller::local().reaches(&wide_types(key("t", "t", &[KeysManage], &["x"]))));
    }

    #[test]
    fn a_stored_map_holds_a_childs_pattern_only_where_it_covers_every_type_the_pattern_matches() {
        let mut parent = app_key(key("parent", "oauth:client", &[], &[]));
        parent.made_by = crate::app::keys::Maker::App("client".into());
        let parent = with_map(
            parent,
            Axis::Type,
            json!({ "core.note": "write", "app.v.a": "write", "app.v.b": "write" }),
        );
        let stored = |value: Value| vendors::named_by(&parent.made_by, &map(Axis::Type, value));
        let child = |value: Value| {
            let mut grants = Grants::default();
            grants.maps[Axis::Type as usize] = stored(value);
            grants
        };
        let caller = Caller::Key(Box::new(parent.clone()));
        for (wanted, refused) in [
            (json!({ "app.v.*": "write" }), true),
            (json!({ "app.v.*": "read" }), true),
            (json!({ "app.*": "read" }), true),
            (json!({ "app.v.a.*": "write" }), true),
            (json!({ "app.v.a": "write", "core.note": "read" }), false),
            (json!({ "app.v.b": "read" }), false),
        ] {
            assert_eq!(
                caller.check_stored_ceiling(&child(wanted.clone())).is_err(),
                refused,
                "{wanted}"
            );
        }
    }

    #[test]
    fn a_ceiling_refusal_names_the_part_in_the_approval_pages_words_and_what_to_do() {
        let held = key("k", "mine", &[], &[]);
        let (as_key, as_app) = (Caller::Key(Box::new(held.clone())), app(held));
        let wanting = |axis: Axis, name: &str| {
            let mut wanted = Grants::default();
            wanted.maps[axis as usize] = map(axis, json!({ name: "write" }));
            wanted
        };
        let make_keys = Grants {
            permissions: vec![Permission::KeysMint],
            ..Grants::default()
        };
        for (wanted, named, scope, grant) in [
            (
                wanting(Axis::Type, "app.*"),
                "\"Read and edit every app’s own data\" (app.*:write)",
                "app.*:write",
                json!({ "kind": "type", "name": "app.*", "level": "write" }),
            ),
            (
                wanting(Axis::Type, "*"),
                "\"Read and edit all your items\" (*:write)",
                "*:write",
                json!({ "kind": "type", "name": "*", "level": "write" }),
            ),
            (
                wanting(Axis::Edge, "*"),
                "\"Read and edit links between items\" (edge.*:write)",
                "edge.*:write",
                json!({ "kind": "edge_type", "name": "*", "level": "write" }),
            ),
            (
                wanting(Axis::Extension, "*"),
                "\"Read and edit details apps keep on your items\" (extension.*:write)",
                "extension.*:write",
                json!({ "kind": "extension", "name": "*", "level": "write" }),
            ),
            (
                wanting(Axis::Extension, "app.cursor"),
                "\"Read and edit details kept under app.cursor\" (extension.app.cursor:write)",
                "extension.app.cursor:write",
                json!({ "kind": "extension", "name": "app.cursor", "level": "write" }),
            ),
            (
                wanting(Axis::Extension, "my notes"),
                "\"Read and edit details kept under my notes\" (extension.*:write)",
                "extension.*:write",
                json!({ "kind": "extension", "name": "my notes", "level": "write" }),
            ),
            (
                wanting(Axis::Metadata, "*"),
                "\"Read and edit definitions on your server\" (metadata:write)",
                "metadata:write",
                json!({ "kind": "metadata", "name": "*", "level": "write" }),
            ),
            (
                wanting(Axis::Profile, "*"),
                "\"See and edit your name\" (profile.name:write)",
                "profile.name:write",
                json!({ "kind": "profile", "name": "name", "level": "write" }),
            ),
            (
                make_keys,
                "\"Make keys\" (keys.mint)",
                "keys.mint",
                Value::Null,
            ),
        ] {
            for (caller, then) in [
                (&as_key, "Ask for less, or use a key that holds it."),
                (&as_app, "Ask for less, or sign in again asking for it."),
            ] {
                let refused = caller.check_ceiling(&wanted).unwrap_err();
                assert_eq!(
                    refused.message,
                    format!("This reaches {named}, which you do not hold. {then}")
                );
                assert_eq!(
                    refusal_detail(&refused, "required_scope"),
                    Some(json!(scope))
                );
                assert_eq!(refusal_detail(&refused, "grant").unwrap_or_default(), grant);
                let stored = caller.check_stored_ceiling(&wanted).unwrap_err();
                assert_eq!(stored.message, refused.message);
            }
        }
    }

    fn app(key: Key) -> Caller {
        Caller::App {
            key: Box::new(key),
            grant: Box::new(oauth::Granted {
                client_id: "client".into(),
                owner_id: "owner".into(),
                grant_id: "grant".into(),
                authenticated_at: None,
                via: oauth::Via::Grant {
                    chain_id: None,
                    scopes: oauth::scope::ScopeSet::default(),
                },
            }),
        }
    }

    fn app_key(mut key: Key) -> Key {
        key.source = "oauth:client".into();
        key.oauth_client_id = Some("client".into());
        key.made_by = crate::app::keys::Maker::App("client".into());
        key
    }

    fn refusal_detail(refusal: &Refusal, name: &str) -> Option<Value> {
        refusal.details.as_ref().and_then(|d| d.get(name).cloned())
    }

    #[test]
    fn an_update_is_held_to_the_caller_and_to_the_key() {
        use Permission::{AuditRead, ConfigManage, KeysManage, KeysMint, WebhooksManage};
        let target = key("t", "t", &[AuditRead], &[]);
        let wider = key("t", "t", &[AuditRead, KeysMint], &[]).grants;
        let beyond_minter = key("t", "t", &[AuditRead, WebhooksManage], &[]).grants;
        let nothing = Grants::default();
        let change = |grants, narrow_only| Change {
            grants,
            stored: grants,
            life: None,
            levers: None,
            narrow_only,
        };
        let held = |permissions: &[Permission]| {
            let mut all = vec![AuditRead];
            all.extend_from_slice(permissions);
            key("c", "c", &all, &[])
        };
        let mut made_by_an_app = target.clone();
        made_by_an_app.oauth_client_id = Some("client".into());
        let local = Caller::local();
        let plain = Caller::Key(Box::new(held(&[])));
        let manager = Caller::Key(Box::new(held(&[KeysManage])));
        let minter = Caller::Key(Box::new(held(&[KeysMint])));
        let both = Caller::Key(Box::new(held(&[KeysManage, KeysMint])));
        let app_manager = app(app_key(held(&[KeysManage])));
        let app_minter = app(app_key(held(&[KeysMint])));
        let app_both = app(app_key(held(&[KeysManage, KeysMint])));
        for (name, caller, target, grants, narrow_only, allowed) in [
            ("local widens", &local, &target, &wider, false, true),
            ("local, narrow_only", &local, &target, &wider, true, false),
            (
                "local, a key an app made",
                &local,
                &made_by_an_app,
                &wider,
                false,
                false,
            ),
            (
                "a key holding neither",
                &plain,
                &target,
                &nothing,
                false,
                false,
            ),
            ("manage narrows", &manager, &target, &nothing, false, true),
            (
                "manage alone widens",
                &manager,
                &target,
                &wider,
                false,
                false,
            ),
            ("mint narrows", &minter, &target, &nothing, false, true),
            (
                "mint widens within itself",
                &minter,
                &target,
                &wider,
                false,
                true,
            ),
            (
                "mint widens beyond itself",
                &minter,
                &target,
                &beyond_minter,
                false,
                false,
            ),
            (
                "both widen within the caller",
                &both,
                &target,
                &wider,
                false,
                true,
            ),
            (
                "both widen beyond the caller",
                &both,
                &target,
                &beyond_minter,
                false,
                false,
            ),
            ("both narrow", &both, &target, &nothing, false, true),
            ("both, narrow_only", &both, &target, &wider, true, false),
            (
                "both, a key an app made",
                &both,
                &made_by_an_app,
                &wider,
                false,
                false,
            ),
            (
                "both narrow a key an app made",
                &both,
                &made_by_an_app,
                &nothing,
                false,
                true,
            ),
            (
                "an app's manage alone widens",
                &app_manager,
                &target,
                &wider,
                false,
                false,
            ),
            (
                "an app's manage narrows",
                &app_manager,
                &target,
                &nothing,
                false,
                true,
            ),
            (
                "an app's mint widens",
                &app_minter,
                &target,
                &wider,
                false,
                true,
            ),
            (
                "an app's mint and manage widen",
                &app_both,
                &target,
                &wider,
                false,
                true,
            ),
            (
                "an app's both widen beyond it",
                &app_both,
                &target,
                &beyond_minter,
                false,
                false,
            ),
        ] {
            assert_eq!(
                caller
                    .check_update(target, &change(grants, narrow_only))
                    .is_ok(),
                allowed,
                "{name}"
            );
        }

        let refused = manager
            .check_update(&target, &change(&wider, false))
            .unwrap_err();
        assert_eq!(refused.code, Code::Forbidden);
        assert!(
            refused.message.contains("keys.manage only narrows"),
            "{}",
            refused.message
        );
        assert!(
            !refused.message.contains("you do not hold"),
            "{}",
            refused.message
        );
        assert_eq!(
            refusal_detail(&refused, "required_scope"),
            Some(json!("keys.mint"))
        );
        let claiming = key("t", "t", &[AuditRead], &["theirs"]).grants;
        let refused = manager
            .check_update(&target, &change(&claiming, false))
            .unwrap_err();
        assert!(
            refused.message.contains("keys.manage only narrows"),
            "{}",
            refused.message
        );
        assert_eq!(refusal_detail(&refused, "source"), Some(json!("theirs")));
        let refused = minter
            .check_update(&target, &change(&beyond_minter, false))
            .unwrap_err();
        assert!(
            refused.message.contains("which you do not hold"),
            "{}",
            refused.message
        );
        assert_eq!(
            refusal_detail(&refused, "required_scope"),
            Some(json!("webhooks.manage"))
        );

        let levers = Levers::from_row("{}").unwrap();
        let naming_levers = Change {
            grants: &target.grants,
            stored: &target.grants,
            life: None,
            levers: Some(Some(&levers)),
            narrow_only: false,
        };
        assert!(minter.check_update(&target, &naming_levers).is_err());
        let holder = Caller::Key(Box::new(key(
            "h",
            "h",
            &[KeysMint, ConfigManage, AuditRead],
            &[],
        )));
        assert!(holder.check_update(&target, &naming_levers).is_ok());
        let narrow = Change {
            narrow_only: true,
            ..naming_levers
        };
        assert!(holder.check_update(&target, &narrow).is_err());
    }

    #[test]
    fn keys_manage_grants_any_source_the_server_does_not_keep() {
        use Permission::{KeysManage, KeysMint};
        let claiming = |sources: &[&str]| key("w", "w", &[], sources).grants;
        let minter = Caller::Key(Box::new(key("n", "n", &[KeysMint], &["ours"])));
        let both = Caller::Key(Box::new(key("b", "b", &[KeysManage, KeysMint], &[])));
        let app_both = app(app_key(key("a", "a", &[KeysManage, KeysMint], &[])));
        let at = Stamp::from_ms(0).unwrap();
        let browser = Caller::Owner(Box::new(Session {
            id: "s".into(),
            owner_id: "owner".into(),
            created_at: at,
            last_used_at: at,
            expires_at: at,
            user_agent: None,
            standing: Standing::default(),
        }));
        for (name, caller, source, granted) in [
            ("mint, its own source", &minter, "n", true),
            ("mint, its claim", &minter, "ours", true),
            ("mint, another source", &minter, "theirs", false),
            ("manage, another source", &both, "theirs", true),
            (
                "manage, a connector's source",
                &both,
                "connector:github",
                true,
            ),
            ("manage, an app's source", &both, "oauth:client", false),
            ("manage, a restored source", &both, "Restored:device", false),
            ("an app's manage, another source", &app_both, "theirs", true),
            (
                "an app's manage, its own app's source",
                &app_both,
                "oauth:client",
                true,
            ),
            (
                "an app's manage, another app's source",
                &app_both,
                "oauth:other",
                false,
            ),
            ("a browser session", &browser, "theirs", false),
            ("local authority", &Caller::local(), "theirs", true),
        ] {
            assert_eq!(caller.may_grant(source), granted, "{name}");
            assert_eq!(
                caller.check_ceiling(&claiming(&[source])).is_ok(),
                granted,
                "{name}"
            );
        }
        assert!(!both.holds_source("theirs"));
        assert!(both.holds_source("b"));
        assert!(both.sees_source("oauth:client"));

        for (name, caller) in [("a key", &minter), ("an app", &app_both)] {
            assert!(caller.names_imports(), "{name}");
            assert!(!caller.holds_source("import:core.note/notes"), "{name}");
            assert!(!caller.may_grant("import:core.note/notes"), "{name}");
            assert!(
                caller
                    .check_ceiling(&claiming(&["import:core.note/notes"]))
                    .is_err(),
                "{name}"
            );
        }
        assert!(!both.may_grant("import:core.note/notes"));
        assert!(!browser.names_imports());
        assert!(!Caller::local().names_imports());
    }

    #[test]
    fn a_widening_update_is_held_to_the_callers_life() {
        use Permission::{AuditRead, KeysManage, KeysMint};
        let held_until = |id: &str, permissions: &[Permission], end: Option<&str>| {
            let mut key = key(id, id, permissions, &[]);
            key.expires_at = end.map(Into::into);
            key
        };
        let expiring = |id: &str, end: Option<&str>| {
            let mut key = key(id, id, &[KeysMint, AuditRead], &[]);
            key.expires_at = end.map(Into::into);
            key
        };
        let wider = key("t", "t", &[AuditRead, KeysMint], &[]).grants;
        let narrower = Grants::default();
        let change = |grants, life| Change {
            grants,
            stored: grants,
            life,
            levers: None,
            narrow_only: false,
        };
        let minter = Caller::Key(Box::new(expiring("w", Some("2030"))));
        let lasting = Caller::Key(Box::new(expiring("l", None)));
        let both = Caller::Key(Box::new(held_until(
            "b",
            &[KeysManage, KeysMint, AuditRead],
            Some("2030"),
        )));
        let manager = Caller::Key(Box::new(held_until("m", &[KeysManage, AuditRead], None)));
        let open = key("t", "t", &[AuditRead], &[]);
        let mut shorter = open.clone();
        shorter.expires_at = Some("2029".into());
        let app_made = app_key(shorter.clone());
        let app_manager = app(app_key(held_until("a", &[KeysManage, AuditRead], None)));
        let expiring_manager = Caller::Key(Box::new(held_until(
            "e",
            &[KeysManage, AuditRead],
            Some("2030"),
        )));
        for (caller, target, grants, life, allowed) in [
            (&minter, &open, &wider, None, false),
            (&minter, &open, &wider, Some(None), false),
            (&minter, &open, &wider, Some(Some("2030")), true),
            (&minter, &open, &narrower, None, true),
            (&minter, &open, &open.grants, None, true),
            (&minter, &shorter, &wider, None, true),
            (&lasting, &open, &wider, None, true),
            (&both, &open, &wider, None, false),
            (&both, &open, &wider, Some(Some("2030")), true),
            (&both, &open, &wider, Some(Some("2031")), false),
            (
                &both,
                &shorter,
                &shorter.grants,
                Some(Some("2029-06")),
                true,
            ),
            (&both, &open, &narrower, Some(None), true),
            (&manager, &shorter, &shorter.grants, Some(None), true),
            (&manager, &shorter, &wider, Some(None), false),
            (
                &manager,
                &shorter,
                &shorter.grants,
                Some(Some("2028")),
                true,
            ),
            (&manager, &open, &narrower, Some(Some("2028")), true),
            (&manager, &app_made, &app_made.grants, Some(None), true),
            (&app_manager, &app_made, &app_made.grants, Some(None), true),
            (&lasting, &app_made, &app_made.grants, Some(None), false),
            (&lasting, &shorter, &shorter.grants, Some(None), true),
            (
                &expiring_manager,
                &shorter,
                &shorter.grants,
                Some(Some("2030")),
                true,
            ),
            (
                &expiring_manager,
                &shorter,
                &shorter.grants,
                Some(Some("2031")),
                false,
            ),
            (
                &expiring_manager,
                &shorter,
                &shorter.grants,
                Some(None),
                false,
            ),
            (
                &expiring_manager,
                &open,
                &narrower,
                Some(Some("2031")),
                true,
            ),
        ] {
            assert_eq!(
                caller.check_update(target, &change(grants, life)).is_ok(),
                allowed,
                "{:?} {:?} {life:?}",
                target.expires_at,
                grants.permissions
            );
        }
    }

    #[test]
    fn a_life_is_held_to_what_limits_it() {
        for (wanted, limit, longer) in [
            (None, None, false),
            (Some("2030"), None, false),
            (None, Some("2030"), true),
            (Some("2031"), Some("2030"), true),
            (Some("2030"), Some("2030"), false),
            (Some("2029"), Some("2030"), false),
        ] {
            assert_eq!(outlives(wanted, limit), longer, "{wanted:?} {limit:?}");
        }
    }

    #[test]
    fn a_blob_is_read_only_through_a_row_that_lends_it_and_that_the_caller_may_read() {
        use crate::app::blobs::Lender;

        fn reads<const N: usize>(caller: &Caller, lenders: [Lender; N]) -> bool {
            caller.may_read_blob(lenders.map(Ok)).unwrap()
        }

        let note = || Lender::Item {
            type_id: "core.note".into(),
        };
        let link = |from_type: &str| Lender::Edge {
            edge_type: "core.links".into(),
            from_type: from_type.into(),
        };
        let extension = |item_type: &str| Lender::Extension {
            namespace: "acme".into(),
            item_type: item_type.into(),
        };
        let reader = |types: Value, edges: Value, extensions: Value| {
            let key = with_map(key("r", "mine", &[], &[]), Axis::Type, types);
            let key = with_map(key, Axis::Edge, edges);
            Caller::Key(Box::new(with_map(key, Axis::Extension, extensions)))
        };
        let notes = json!({ "core.note": "read" });
        let nothing = json!({});
        let every_edge = json!({ "*": "read" });

        let narrow = reader(notes.clone(), nothing.clone(), nothing.clone());
        assert!(reads(&narrow, [note()]));
        assert!(!reads(&narrow, []));
        assert!(!reads(
            &narrow,
            [Lender::Item {
                type_id: "core.file".into()
            }]
        ));
        assert!(!reads(&narrow, [link("core.note")]));
        assert!(!reads(&narrow, [extension("core.note")]));

        let edges = reader(notes.clone(), every_edge.clone(), nothing.clone());
        assert!(reads(&edges, [link("core.note")]));
        assert!(!reads(&edges, [link("core.file")]));

        let extensions = reader(notes, nothing.clone(), json!({ "acme": "read" }));
        assert!(reads(&extensions, [extension("core.note")]));
        assert!(!reads(&extensions, [extension("core.file")]));

        let manager = key("m", "mine", &[Permission::BlobsManage], &[]);
        for every in [Caller::Key(Box::new(manager)), Caller::local()] {
            assert!(reads(&every, []));
        }

        let unread = || Err(Refusal::internal("unread"));
        assert!(narrow.may_read_blob([Ok(note()), unread()]).unwrap());
        assert!(narrow.may_read_blob([unread(), Ok(note())]).is_err());
    }

    #[test]
    fn a_permission_is_known_by_its_word_alone() {
        assert_eq!(
            Permission::from_word("keys.mint"),
            Some(Permission::KeysMint)
        );
        assert_eq!(Permission::from_word("KEYS.MINT"), None);
        assert_eq!(Permission::from_word("*"), None);
        for permission in Permission::ALL {
            assert_eq!(Permission::from_word(permission.word()), Some(permission));
        }
    }
}
