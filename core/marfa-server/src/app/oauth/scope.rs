//! The scope grammar. A literal that does not parse grants nothing but is kept as stored, since
//! dropping it would narrow a grant by a change of grammar.

use std::collections::{BTreeSet, HashSet};

use marfa_rules::builtin;
use marfa_rules::grammar::{platform_root, type_pattern};
use marfa_rules::validation::extension_scopable;
use serde_json::{Map as Entries, Value};

use crate::app::access::{Axis, Grants, Level, Map, Permission, key_reach, sign_in_reach};
use crate::app::catalog::Catalog;
use crate::app::vendors::{is_vendor, vendor_of};

pub const OFFLINE_ACCESS: &str = "offline_access";

const ALL: &str = "*";
const CONTENT: &str = "content";
const EDGE: &str = "edge";
const EXTENSION: &str = "extension";
const METADATA: &str = "metadata";
const PROFILE: &str = "profile";
const MOST_NAME_BYTES: usize = 128;

const NOT_CONTENT: [&str; 2] = ["system", "marfa"];
const APP: &str = "app";

/// The roots a permission lives under, and the one word no publisher may use. Anything under
/// one of these that is not a permission is no scope, so `keys.note:read` can never mean a type.
const CLAIMED_ROOTS: [&str; 13] = [
    "audit",
    "backups",
    "blobs",
    "config",
    "connectors",
    "grants",
    "instance",
    "items",
    "keys",
    "schema",
    "sign_ins",
    "space",
    "webhooks",
];

const STANDING_ROOTS: [&str; 3] = ["app", "core", "user"];

const STANDING_ITEM_ROOTS: [&str; 1] = ["common"];

const PERMISSIONS: [Permission; 14] = [
    Permission::WebhooksManage,
    Permission::SchemaWrite,
    Permission::ConfigManage,
    Permission::AuditRead,
    Permission::ItemsPurge,
    Permission::KeysMint,
    Permission::GrantsManage,
    Permission::InstanceRead,
    Permission::InstanceMaintain,
    Permission::ConnectorsManage,
    Permission::BlobsManage,
    Permission::BackupsManage,
    Permission::SignInsManage,
    Permission::KeysManage,
];

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Verb {
    Read,
    Write,
}

impl Verb {
    const BOTH: [Verb; 2] = [Verb::Read, Verb::Write];

    pub const fn word(self) -> &'static str {
        match self {
            Verb::Read => "read",
            Verb::Write => "write",
        }
    }

    fn from_word(word: &str) -> Option<Verb> {
        match word {
            "read" => Some(Verb::Read),
            "write" => Some(Verb::Write),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MetadataPart {
    Types,
    EdgeTypes,
}

impl MetadataPart {
    const ALL: [MetadataPart; 2] = [MetadataPart::Types, MetadataPart::EdgeTypes];

    pub const fn word(self) -> &'static str {
        match self {
            MetadataPart::Types => "types",
            MetadataPart::EdgeTypes => "edge_types",
        }
    }

    fn from_word(word: &str) -> Option<MetadataPart> {
        Self::ALL.into_iter().find(|part| part.word() == word)
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ProfileRow {
    Name,
    Username,
    Email,
    Avatar,
}

impl ProfileRow {
    const ALL: [ProfileRow; 4] = [
        ProfileRow::Name,
        ProfileRow::Username,
        ProfileRow::Email,
        ProfileRow::Avatar,
    ];

    pub const fn word(self) -> &'static str {
        match self {
            ProfileRow::Name => "name",
            ProfileRow::Username => "username",
            ProfileRow::Email => "email",
            ProfileRow::Avatar => "avatar",
        }
    }

    fn from_word(word: &str) -> Option<ProfileRow> {
        Self::ALL.into_iter().find(|row| row.word() == word)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Scope {
    Type {
        pattern: String,
        verb: Verb,
    },
    Edge {
        pattern: String,
        verb: Verb,
    },
    Extension {
        namespace: String,
        verb: Verb,
    },
    Metadata {
        part: Option<MetadataPart>,
        verb: Verb,
    },
    Content(Verb),
    Profile {
        row: Option<ProfileRow>,
        verb: Verb,
    },
    Permission(Permission),
    OfflineAccess,
}

impl Scope {
    pub fn parse(literal: &str) -> Option<Scope> {
        if literal == OFFLINE_ACCESS {
            return Some(Scope::OfflineAccess);
        }
        if let Some(permission) = Permission::from_word(literal).filter(|held| held.grantable()) {
            return Some(Scope::Permission(permission));
        }
        let (name, verb) = literal.rsplit_once(':')?;
        let verb = Verb::from_word(verb)?;
        let (root, rest) = match name.split_once('.') {
            Some((root, rest)) => (root, Some(rest)),
            None => (name, None),
        };
        match (root, rest) {
            (CONTENT, None) => Some(Scope::Content(verb)),
            (METADATA, None) => Some(Scope::Metadata { part: None, verb }),
            (METADATA, Some(part)) => Some(Scope::Metadata {
                part: Some(MetadataPart::from_word(part)?),
                verb,
            }),
            (PROFILE, None) => Some(Scope::Profile { row: None, verb }),
            (PROFILE, Some(row)) => Some(Scope::Profile {
                row: Some(ProfileRow::from_word(row)?),
                verb,
            }),
            (EDGE, Some(pattern)) if edge_pattern(pattern) => Some(Scope::Edge {
                pattern: pattern.to_string(),
                verb,
            }),
            (EXTENSION, Some(namespace)) if namespace == ALL || extension_scopable(namespace) => {
                Some(Scope::Extension {
                    namespace: namespace.to_string(),
                    verb,
                })
            }
            (CONTENT | EDGE | EXTENSION, _) => None,
            (root, _) if CLAIMED_ROOTS.contains(&root) => None,
            (ALL, None) => Some(Scope::Type {
                pattern: ALL.to_string(),
                verb,
            }),
            _ => type_pattern(name).unwrap_or(false).then(|| Scope::Type {
                pattern: name.to_string(),
                verb,
            }),
        }
    }

    pub fn literal(&self) -> String {
        match self {
            Scope::Type { pattern, verb } => format!("{pattern}:{}", verb.word()),
            Scope::Edge { pattern, verb } => format!("{EDGE}.{pattern}:{}", verb.word()),
            Scope::Extension { namespace, verb } => {
                format!("{EXTENSION}.{namespace}:{}", verb.word())
            }
            Scope::Metadata { part: None, verb } => format!("{METADATA}:{}", verb.word()),
            Scope::Metadata {
                part: Some(part),
                verb,
            } => format!("{METADATA}.{}:{}", part.word(), verb.word()),
            Scope::Content(verb) => format!("{CONTENT}:{}", verb.word()),
            Scope::Profile { row: None, verb } => format!("{PROFILE}:{}", verb.word()),
            Scope::Profile {
                row: Some(row),
                verb,
            } => format!("{PROFILE}.{}:{}", row.word(), verb.word()),
            Scope::Permission(permission) => permission.word().to_string(),
            Scope::OfflineAccess => OFFLINE_ACCESS.to_string(),
        }
    }

    pub fn offers_types(&self) -> bool {
        matches!(self, Scope::Content(_))
            || matches!(self, Scope::Type { pattern, .. } if pattern == ALL)
    }
}

fn edge_pattern(pattern: &str) -> bool {
    if pattern == ALL {
        return true;
    }
    if pattern.len() > MOST_NAME_BYTES {
        return false;
    }
    let id = pattern.strip_suffix(".*").unwrap_or(pattern);
    let tail = |part: &str| {
        !part.is_empty()
            && part.bytes().all(|byte| {
                byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"-_".contains(&byte)
            })
    };
    let mut parts = id.split('.');
    parts
        .next()
        .is_some_and(|first| first.starts_with(|c: char| c.is_ascii_lowercase()) && tail(first))
        && parts.all(tail)
}

pub fn data_alone(refreshes: bool) -> ScopeSet {
    let mut set = ScopeSet::default();
    for verb in Verb::BOTH {
        set.insert(&Scope::Content(verb).literal());
    }
    for verb in Verb::BOTH {
        let pattern = ALL.to_string();
        set.insert(&Scope::Edge { pattern, verb }.literal());
    }
    if refreshes {
        set.insert(OFFLINE_ACCESS);
    }
    set
}

#[derive(Clone, Debug, Default)]
pub struct ScopeSet {
    order: Vec<String>,
    seen: HashSet<String>,
}

impl PartialEq for ScopeSet {
    fn eq(&self, other: &ScopeSet) -> bool {
        self.order == other.order
    }
}

impl Eq for ScopeSet {}

impl ScopeSet {
    /// Only a space separates (RFC 6749 section 3.3), so a tab or a newline stays inside a
    /// literal, which then parses to nothing.
    pub fn parse(text: &str) -> ScopeSet {
        text.split(' ').filter(|part| !part.is_empty()).collect()
    }

    pub fn literals(&self) -> &[String] {
        &self.order
    }

    pub fn contains(&self, literal: &str) -> bool {
        self.seen.contains(literal)
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    pub fn to_text(&self) -> String {
        self.order.join(" ")
    }

    pub fn insert(&mut self, literal: &str) {
        if self.seen.insert(literal.to_string()) {
            self.order.push(literal.to_string());
        }
    }

    pub fn without(&self, literal: &str) -> ScopeSet {
        self.order
            .iter()
            .map(String::as_str)
            .filter(|held| *held != literal)
            .collect()
    }

    pub fn same_literals(&self, other: &ScopeSet) -> bool {
        self.seen == other.seen
    }

    pub fn scopes(&self) -> impl Iterator<Item = Scope> + '_ {
        self.order.iter().filter_map(|text| Scope::parse(text))
    }
}

impl<'a> FromIterator<&'a str> for ScopeSet {
    fn from_iter<I: IntoIterator<Item = &'a str>>(literals: I) -> ScopeSet {
        let mut set = ScopeSet::default();
        for literal in literals {
            set.insert(literal);
        }
        set
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unregistered<'p> {
    Types(&'p str),
    Edges(&'p str),
}

/// Read at call time, so a type registered while the server runs is grantable with no restart.
#[derive(Clone, Debug, Default)]
pub struct Registries {
    types: BTreeSet<String>,
    edge_types: BTreeSet<String>,
}

impl Registries {
    pub fn new<'a>(
        types: impl IntoIterator<Item = &'a str>,
        edge_types: impl IntoIterator<Item = &'a str>,
    ) -> Registries {
        Registries {
            types: types.into_iter().map(str::to_string).collect(),
            edge_types: edge_types.into_iter().map(str::to_string).collect(),
        }
    }

    pub fn of(catalog: &Catalog) -> Registries {
        Registries::new(
            catalog.provenance.keys().map(String::as_str),
            catalog.edge_kinds().map(|edge| edge.id.as_str()),
        )
    }

    pub fn unregistered_vendor<'p>(&self, pattern: &'p str) -> Option<Unregistered<'p>> {
        let (registered, own, edge) = match pattern.strip_prefix("edge.") {
            Some(own) => (&self.edge_types, own, true),
            None => (&self.types, pattern, false),
        };
        let vendor = own.strip_suffix(".*").filter(|vendor| is_vendor(vendor))?;
        let any = registered.iter().any(|id| {
            id.strip_prefix(vendor)
                .is_some_and(|rest| rest.starts_with('.'))
        });
        match (any, edge) {
            (true, _) => None,
            (false, true) => Some(Unregistered::Edges(vendor)),
            (false, false) => Some(Unregistered::Types(vendor)),
        }
    }

    pub fn allowed(&self) -> ScopeSet {
        let mut allowed = ScopeSet::default();
        let mut add = |scope: Scope| allowed.insert(&scope.literal());
        for verb in Verb::BOTH {
            add(Scope::Metadata { part: None, verb });
            for part in MetadataPart::ALL {
                add(Scope::Metadata {
                    part: Some(part),
                    verb,
                });
            }
            add(Scope::Profile { row: None, verb });
            for row in ProfileRow::ALL {
                add(Scope::Profile {
                    row: Some(row),
                    verb,
                });
            }
        }
        for permission in PERMISSIONS {
            add(Scope::Permission(permission));
        }
        for verb in Verb::BOTH {
            add(Scope::Content(verb));
            add(Scope::Type {
                pattern: ALL.to_string(),
                verb,
            });
            add(Scope::Edge {
                pattern: ALL.to_string(),
                verb,
            });
            add(Scope::Extension {
                namespace: ALL.to_string(),
                verb,
            });
            for root in self.roots() {
                add(Scope::Type {
                    pattern: format!("{root}.*"),
                    verb,
                });
                add(Scope::Edge {
                    pattern: format!("{root}.*"),
                    verb,
                });
            }
            for root in STANDING_ITEM_ROOTS {
                add(Scope::Type {
                    pattern: format!("{root}.*"),
                    verb,
                });
            }
            for id in &self.types {
                add(Scope::Type {
                    pattern: id.clone(),
                    verb,
                });
            }
            for id in &self.edge_types {
                add(Scope::Edge {
                    pattern: id.clone(),
                    verb,
                });
            }
        }
        add(Scope::OfflineAccess);
        allowed
    }

    pub fn narrow(&self, asked: &ScopeSet) -> Narrowed {
        let allowed = self.allowed();
        let (kept, dropped): (Vec<&String>, Vec<&String>) = asked
            .literals()
            .iter()
            .partition(|literal| allowed.contains(literal) || grantable_unlisted(literal));
        Narrowed {
            kept: kept.into_iter().map(String::as_str).collect(),
            dropped: dropped.into_iter().cloned().collect(),
        }
    }

    pub fn namespace_write(&self, axis: Axis, name: &str) -> Option<String> {
        let (root, _) = name.split_once('.')?;
        let verb = Verb::Write;
        let literal_of = |pattern: String| match axis {
            Axis::Type => Some(Scope::Type { pattern, verb }.literal()),
            Axis::Edge => Some(Scope::Edge { pattern, verb }.literal()),
            _ => None,
        };
        let own = vendor_of(name)
            .filter(|vendor| is_vendor(vendor))
            .and_then(|vendor| literal_of(format!("{vendor}.*")));
        let wide = literal_of(format!("{root}.*"))?;
        own.or_else(|| self.allowed().contains(&wide).then_some(wide))
    }

    /// Discovery takes no credential, so a type or root the owner made stays out of it, and is still in `allowed`.
    pub fn published(&self) -> ScopeSet {
        let shipped_edges: HashSet<&str> = builtin::shipped_edge_types()
            .unwrap_or_default()
            .iter()
            .filter_map(|edge| edge.get("id").and_then(Value::as_str))
            .collect();
        Registries::new(
            self.types
                .iter()
                .map(String::as_str)
                .filter(|id| builtin::ships(id).unwrap_or(false)),
            self.edge_types
                .iter()
                .map(String::as_str)
                .filter(|id| shipped_edges.contains(id)),
        )
        .allowed()
    }

    pub fn choosable_types(&self) -> Vec<&str> {
        self.types
            .iter()
            .map(String::as_str)
            .filter(|id| !platform_root(id).is_some_and(|root| NOT_CONTENT.contains(&root)))
            .filter(|id| id.split('.').next() != Some(APP))
            .filter(|id| type_pattern(id).unwrap_or(false))
            .collect()
    }

    fn roots(&self) -> BTreeSet<&str> {
        let publishers = self
            .types
            .iter()
            .filter(|id| platform_root(id).is_none())
            .filter_map(|id| id.split('.').next())
            .filter(|root| !STANDING_ITEM_ROOTS.contains(root));
        STANDING_ROOTS.into_iter().chain(publishers).collect()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Narrowed {
    pub kept: ScopeSet,
    pub dropped: Vec<String>,
}

// A vendor's wildcard or an extension namespace, which nothing registers before it is granted.
fn grantable_unlisted(literal: &str) -> bool {
    match Scope::parse(literal) {
        Some(Scope::Type { pattern, .. } | Scope::Edge { pattern, .. }) => {
            pattern.strip_suffix(".*").is_some_and(is_vendor)
        }
        Some(Scope::Extension { .. }) => true,
        _ => false,
    }
}

fn raise(entries: &mut Entries<String, Value>, name: &str, verb: Verb) {
    let wider = entries.get(name).and_then(Value::as_str) == Some(Verb::Write.word());
    if !wider {
        entries.insert(name.to_string(), Value::from(verb.word()));
    }
}

pub fn to_grants(granted: &ScopeSet) -> Grants {
    let (mut content, mut all) = (None, None);
    for scope in granted.scopes() {
        match scope {
            Scope::Content(verb) => content = content.max(Some(verb)),
            Scope::Type { pattern, verb } if pattern == ALL => all = all.max(Some(verb)),
            _ => {}
        }
    }
    let mut types = Entries::new();
    if let Some(verb) = content {
        types.insert(ALL.to_string(), Value::from(verb.word()));
        let not_content = all.map_or(Level::None.word(), Verb::word);
        for root in NOT_CONTENT {
            types.insert(format!("{root}.*"), Value::from(not_content));
        }
    }
    if content.is_some() || all.is_some() {
        types.insert(format!("{APP}.*"), Value::from(Level::None.word()));
    }
    let mut edges = Entries::new();
    let mut extensions = Entries::new();
    let mut metadata = Entries::new();
    let mut profile = Entries::new();
    let mut permissions = Vec::new();
    for scope in granted.scopes() {
        match scope {
            Scope::Type { pattern, verb } => raise(&mut types, &pattern, verb),
            Scope::Edge { pattern, verb } => raise(&mut edges, &pattern, verb),
            Scope::Extension { namespace, verb } => raise(&mut extensions, &namespace, verb),
            Scope::Metadata { part, verb } => {
                raise(&mut metadata, part.map_or(ALL, MetadataPart::word), verb);
            }
            Scope::Profile { row, verb } => {
                raise(&mut profile, row.map_or(ALL, ProfileRow::word), verb);
            }
            Scope::Permission(permission) if !permissions.contains(&permission) => {
                permissions.push(permission);
            }
            Scope::Permission(_) | Scope::Content(_) | Scope::OfflineAccess => {}
        }
    }
    let mut grants = Grants {
        permissions,
        ..Grants::default()
    };
    for (axis, entries) in [
        (Axis::Type, types),
        (Axis::Edge, edges),
        (Axis::Extension, extensions),
        (Axis::Metadata, metadata),
        (Axis::Profile, profile),
    ] {
        grants.maps[axis as usize] = Map::from_stored(entries);
    }
    grants
}

pub fn first_uncovered(held: &ScopeSet, wanted: &ScopeSet) -> Option<String> {
    let ceiling = to_grants(held);
    let whole = ceiling.first_scope_beyond(&to_grants(wanted)).is_none();
    wanted.literals().iter().find_map(|literal| {
        let covered = match Scope::parse(literal) {
            None | Some(Scope::OfflineAccess) => held.contains(literal),
            Some(_) => {
                whole
                    || ceiling
                        .first_scope_beyond(&to_grants(&[literal.as_str()].into_iter().collect()))
                        .is_none()
            }
        };
        (!covered).then(|| literal.clone())
    })
}

pub fn grants_beyond(held: &ScopeSet, stored: &Grants, own: &[String]) -> bool {
    let grant = to_grants(held);
    sign_in_reach(&grant, own)
        .first_scope_beyond(&key_reach(stored, Some(&grant), own))
        .is_some()
}

pub fn covers(held: &ScopeSet, required: &str) -> bool {
    first_uncovered(held, &[required].into_iter().collect()).is_none()
}

/// The literals of either set that the other covers, so it reaches no more than each.
pub fn common(held: &ScopeSet, other: &ScopeSet) -> ScopeSet {
    // Coverage is of effective access, so `*:write core.*:read` does not cover its own `*:write`
    // literal: a set the other covers whole is kept whole, or a literal-by-literal pass drops it.
    if first_uncovered(held, other).is_none() {
        return other.clone();
    }
    if first_uncovered(other, held).is_none() {
        return held.clone();
    }
    let mut set: ScopeSet = held
        .literals()
        .iter()
        .map(String::as_str)
        .filter(|literal| covers(other, literal))
        .collect();
    for literal in other.literals() {
        if covers(held, literal) {
            set.insert(literal);
        }
    }
    set
}

/// A union would let `core.*:read` lower a held `*:write`, so a literal that takes away
/// something held stays out, and a held literal that hides what `added` reaches goes.
pub fn combined(held: &ScopeSet, added: &ScopeSet) -> ScopeSet {
    let held_reach = to_grants(held);
    let mut set = held.clone();
    for literal in added.literals() {
        let mut with = set.clone();
        with.insert(literal);
        if to_grants(&with).first_beyond("", &held_reach).is_none() {
            set = with;
        }
    }
    let added_reach = to_grants(added);
    loop {
        let reach = to_grants(&set);
        if reach.first_beyond("", &added_reach).is_none() {
            return set;
        }
        let hiding = set.literals().iter().find(|literal| {
            let rest = set.without(literal);
            let wider = to_grants(&rest);
            wider.first_beyond("", &reach).is_none()
                && reach.first_beyond("", &wider).is_some()
                && rest
                    .literals()
                    .iter()
                    .all(|kept| covers(held, kept) || covers(added, kept))
        });
        match hiding {
            Some(literal) => set = set.without(literal),
            None => return set,
        }
    }
}

pub fn needs_recent_sign_in(approved: &ScopeSet, held: &ScopeSet) -> bool {
    first_uncovered(held, approved).is_some()
}

pub fn chosen_within(named: &ScopeSet, chosen: &ScopeSet, offered: &[&str]) -> bool {
    let wide: ScopeSet = named
        .literals()
        .iter()
        .map(String::as_str)
        .filter(|literal| Scope::parse(literal).is_some_and(|scope| scope.offers_types()))
        .collect();
    chosen.literals().iter().all(|literal| {
        matches!(
            Scope::parse(literal),
            Some(Scope::Type { pattern, .. })
                if offered.contains(&pattern.as_str()) && covers(&wide, literal)
        )
    })
}

pub fn with_named_reads(approved: &ScopeSet, named: &ScopeSet) -> ScopeSet {
    let mut issued = approved.clone();
    for literal in approved.literals() {
        if let Some(level) = literal.strip_suffix(":write") {
            let read = format!("{level}:read");
            if named.contains(&read) {
                issued.insert(&read);
            }
        }
    }
    issued
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn set(text: &str) -> ScopeSet {
        ScopeSet::parse(text)
    }

    fn registries() -> Registries {
        Registries::new(
            [
                "core.note",
                "core.media.photo",
                "system.folder",
                "marfa.job",
                "user.recipe",
                "acme.widget",
            ],
            ["links_to", "core.depends_on"],
        )
    }

    #[test]
    fn naming_no_scope_reaches_items_and_links_and_nothing_else() {
        let allowed = registries().allowed();
        let default = data_alone(true);
        assert!(default.literals().iter().all(|l| allowed.contains(l)));
        assert!(to_grants(&default).permissions.is_empty());
        let text = default.to_text();
        assert_eq!(level(&text, Axis::Type, "core.note"), Level::Write);
        assert_eq!(level(&text, Axis::Type, "user.recipe"), Level::Write);
        for system in ["system.view", "system.folder", "system.connection"] {
            assert_eq!(level(&text, Axis::Type, system), Level::None, "{system}");
        }
        assert_eq!(level(&text, Axis::Edge, "links_to"), Level::Write);
        assert_eq!(level(&text, Axis::Metadata, "types"), Level::None);
        assert_eq!(level(&text, Axis::Profile, "name"), Level::None);
        // The witness: what an app may be granted reaches the rest.
        let every = allowed.to_text();
        assert_eq!(to_grants(&allowed).permissions.len(), PERMISSIONS.len());
        assert_eq!(level(&every, Axis::Type, "system.view"), Level::Write);
        assert_eq!(level(&every, Axis::Metadata, "types"), Level::Write);
        assert_eq!(level(&every, Axis::Profile, "name"), Level::Write);
        assert_eq!(data_alone(false), default.without(OFFLINE_ACCESS));
    }

    #[test]
    fn what_two_sets_hold_in_common_reaches_no_more_than_either() {
        let wide = set("core.note:write offline_access");
        let narrow = set("core.note:read offline_access");
        assert!(common(&wide, &narrow).same_literals(&narrow));
        assert!(common(&narrow, &wide).same_literals(&narrow));
        assert_eq!(common(&wide, &wide), wide);
        let named = set("core.note:write user.recipe:read");
        assert!(common(&set("content:write"), &named).same_literals(&named));
        assert!(common(&set("core.note:write"), &set("user.recipe:write")).is_empty());
        let narrowed = common(&wide, &narrow);
        assert!(common(&narrowed, &wide).same_literals(&narrowed));
        assert!(!narrowed.same_literals(&wide));
        assert_eq!(
            level(&common(&wide, &narrow).to_text(), Axis::Type, "core.note"),
            Level::Read
        );
        let lowered = set("*:write core.*:read offline_access");
        assert!(common(&lowered, &lowered).same_literals(&lowered));
        let fewer = set("*:write core.*:read");
        assert!(common(&lowered, &fewer).same_literals(&fewer));
        assert!(common(&fewer, &lowered).same_literals(&fewer));
        assert_eq!(
            level(
                &common(&lowered, &lowered).to_text(),
                Axis::Type,
                "user.recipe"
            ),
            Level::Write
        );
    }

    #[test]
    fn a_namespace_wildcard_is_named_only_where_an_app_can_be_granted_it() {
        let held = registries();
        // The witness: roots a type sits under, and the standing ones, have a wildcard.
        assert_eq!(
            held.namespace_write(Axis::Type, "acme.thing").as_deref(),
            Some("acme.*:write")
        );
        assert_eq!(
            held.namespace_write(Axis::Edge, "acme.relates").as_deref(),
            Some("edge.acme.*:write")
        );
        assert_eq!(
            held.namespace_write(Axis::Edge, "user.relates").as_deref(),
            Some("edge.user.*:write")
        );
        assert_eq!(held.namespace_write(Axis::Type, "unheard.recipe"), None);
        assert_eq!(held.namespace_write(Axis::Edge, "unheard.relates"), None);
        assert_eq!(held.namespace_write(Axis::Edge, "relates"), None);
        assert_eq!(held.namespace_write(Axis::Metadata, "acme.thing"), None);
    }

    #[test]
    fn a_vendor_namespace_is_grantable_whether_or_not_anything_sits_under_it() {
        let held = Registries::new(["app.acme.widget"], ["app.acme.owns"]);
        let asked = set("app.*:write app.acme.*:read app.other.*:write edge.app.other.*:read");
        assert_eq!(held.narrow(&asked).kept, asked);
        let refused = set("app.acme.widget.*:write app.Acme.*:write app..*:write \
             edge.app.a.b.*:write app.other:write other.vendor.*:write");
        assert_eq!(held.narrow(&refused).dropped, refused.literals());
        assert!(!held.allowed().contains("app.other.*:write"));
        let text = "app.acme.*:write";
        assert_eq!(level(text, Axis::Type, "app.acme.later"), Level::Write);
        assert_eq!(level(text, Axis::Type, "app.acmeco.gadget"), Level::None);
        assert_eq!(level(text, Axis::Type, "app.other.thing"), Level::None);
        assert_eq!(level(text, Axis::Type, "user.recipe"), Level::None);
    }

    #[test]
    fn a_new_app_type_names_its_vendor_namespace_whether_or_not_anything_sits_under_it() {
        let held = Registries::new(["app.acme.widget"], []);
        for (name, scope) in [
            ("app.acme.gizmo", "app.acme.*:write"),
            ("app.fresh.gizmo", "app.fresh.*:write"),
            ("app.Fresh.gizmo", "app.*:write"),
        ] {
            assert_eq!(
                held.namespace_write(Axis::Type, name).as_deref(),
                Some(scope),
                "{name}"
            );
        }
        assert_eq!(
            held.namespace_write(Axis::Edge, "app.fresh.relates")
                .as_deref(),
            Some("edge.app.fresh.*:write")
        );
    }

    fn level(granted: &str, axis: Axis, name: &str) -> Level {
        axis.level(to_grants(&set(granted)).map(axis), name)
    }

    #[test]
    fn neither_content_nor_everything_reaches_app_data_a_scope_does_not_name() {
        for granted in ["content:write", "*:write", "content:write *:write"] {
            assert_eq!(level(granted, Axis::Type, "core.note"), Level::Write);
            assert_eq!(
                level(granted, Axis::Type, "app.acme.setting"),
                Level::None,
                "{granted}"
            );
        }
        let one = "content:write app.acme.*:read";
        assert_eq!(level(one, Axis::Type, "app.acme.setting"), Level::Read);
        assert_eq!(level(one, Axis::Type, "app.other.setting"), Level::None);
        let every = "content:read app.*:write";
        assert_eq!(level(every, Axis::Type, "app.other.setting"), Level::Write);
        assert!(!covers(&set("content:write *:write"), "app.acme.*:read"));
        assert!(covers(
            &set("content:write app.acme.*:read"),
            "app.acme.setting:read"
        ));
    }

    #[test]
    fn every_form_of_the_grammar_parses_and_reads_back() {
        for literal in [
            "*:read",
            "*:write",
            "core.*:read",
            "core.media.*:write",
            "core.note:read",
            "acme.widget:write",
            "app.acme.thing:read",
            "keysmith.note:read",
            "contented.note:read",
            "edge.*:read",
            "edge.core.*:write",
            "edge.links_to:read",
            "edge.a.b-c.d_e:write",
            "metadata:read",
            "metadata:write",
            "metadata.types:read",
            "metadata.edge_types:write",
            "content:read",
            "content:write",
            "profile:read",
            "profile:write",
            "profile.name:write",
            "profile.username:write",
            "profile.email:read",
            "profile.avatar:read",
            "extension.*:read",
            "extension.*:write",
            "extension.app.cursor:read",
            "extension.App_1.2-x:write",
            "extension.core.notes:read",
            "offline_access",
        ] {
            let scope = Scope::parse(literal).unwrap_or_else(|| panic!("{literal} did not parse"));
            assert_eq!(scope.literal(), literal);
        }
        for permission in Permission::ALL {
            let parsed = permission
                .grantable()
                .then_some(Scope::Permission(permission));
            assert_eq!(Scope::parse(permission.word()), parsed);
        }
    }

    #[test]
    fn the_order_of_the_permissions_lists_every_permission() {
        let listed: HashSet<&str> = PERMISSIONS.iter().map(|p| p.word()).collect();
        let every: HashSet<&str> = Permission::ALL
            .iter()
            .filter(|p| p.grantable())
            .map(|p| p.word())
            .collect();
        assert_eq!(listed, every);
    }

    #[test]
    fn what_the_grammar_does_not_state_is_no_scope() {
        for literal in [
            "",
            ":",
            "read",
            "*",
            "*:",
            "*:delete",
            "*:none",
            "core.note",
            "core.note:",
            "core:read",
            "core.Note:read",
            "core.*.note:read",
            "core.**:read",
            "*.note:read",
            "app.two:read",
            "schema.*:read",
            "schema.write:read",
            "keys:read",
            "keys.note:read",
            "space.*:read",
            "space.note:write",
            "content.*:read",
            "content.note:read",
            "content:delete",
            "metadata.*:read",
            "metadata.other:read",
            "metadata.types.more:read",
            "profile.other:read",
            "profile.*:read",
            "edge:read",
            "edge.:read",
            "edge.*.note:read",
            "edge.a.*.b:read",
            "edge.A:read",
            "edge.1a:read",
            "edge.a..b:read",
            "extension:read",
            "extension.:read",
            "extension.app.cursor.*:read",
            "extension.app.*:write",
            "extension.*.*:read",
            "extension.*:delete",
            "extension.a..b:read",
            "extension.my notes:read",
            "extension.caf\u{e9}:read",
            "extension.core:read",
            "extension.marfa:write",
            "extension.system:read",
            "notes",
            "profile",
            "core.*:read core.*:write",
            "core.note:read\n",
            " core.note:read",
        ] {
            assert_eq!(Scope::parse(literal), None, "{literal:?}");
        }
    }

    #[test]
    fn an_extension_scope_fills_the_extension_map_and_no_other() {
        let granted = "extension.*:read extension.app.cursor:write";
        assert_eq!(level(granted, Axis::Extension, "app.cursor"), Level::Write);
        assert_eq!(level(granted, Axis::Extension, "other"), Level::Read);
        assert_eq!(level(granted, Axis::Extension, "my notes"), Level::Read);
        let grants = to_grants(&set(granted));
        for axis in [Axis::Type, Axis::Edge, Axis::Metadata, Axis::Profile] {
            assert!(!grants.map(axis).grants_any(), "{axis:?}");
        }
        assert_eq!(
            level(
                "*:write content:write app.*:write",
                Axis::Extension,
                "app.cursor"
            ),
            Level::None
        );
        assert!(covers(
            &set("extension.*:write"),
            "extension.app.cursor:read"
        ));
        assert!(!covers(
            &set("extension.app.cursor:write"),
            "extension.*:read"
        ));
        assert!(!covers(
            &set("extension.app:write"),
            "extension.app.cursor:read"
        ));
        let lowered = "extension.*:write extension.app.cursor:read";
        assert_eq!(level(lowered, Axis::Extension, "app.cursor"), Level::Read);
    }

    #[test]
    fn a_namespace_is_grantable_by_name_and_never_listed() {
        let held = registries();
        let longest = format!("extension.{}:read", "n".repeat(128));
        let asked = set(&format!(
            "extension.app.cursor:read extension.*:write {longest}"
        ));
        assert_eq!(held.narrow(&asked).kept, asked);
        let longer = format!("extension.{}:read", "n".repeat(129));
        assert_eq!(held.narrow(&set(&longer)).dropped, [longer.as_str()]);
        for listed in [held.allowed(), held.published()] {
            let named: Vec<&String> = listed
                .literals()
                .iter()
                .filter(|literal| literal.starts_with("extension."))
                .collect();
            assert_eq!(named, ["extension.*:read", "extension.*:write"]);
        }
        assert!(!data_alone(true).to_text().contains("extension"));
    }

    #[test]
    fn a_type_kept_under_a_root_no_type_can_take_is_not_offered() {
        let held = Registries::new(["extension.widget", "core.note"], []);
        assert_eq!(held.choosable_types(), ["core.note"]);
    }

    #[test]
    fn a_list_keeps_each_literal_once_in_first_named_order() {
        let parsed = set("b:read  a.b:read b:read offline_access a.b:read nonsense");
        assert_eq!(
            parsed.literals(),
            ["b:read", "a.b:read", "offline_access", "nonsense"]
        );
        assert_eq!(parsed.to_text(), "b:read a.b:read offline_access nonsense");
        assert_eq!(set("core.note:read\tcore.note:write").literals().len(), 1);
    }

    #[test]
    fn allowed_follows_the_registries_and_published_leaves_out_what_the_owner_made() {
        let before = registries();
        assert!(!before.allowed().contains("user.fresh:read"));
        let after = Registries::new(
            before
                .types
                .iter()
                .map(String::as_str)
                .chain(["user.fresh", "ownroot.thing"]),
            ["fresh_edge"],
        );
        let allowed = after.allowed();
        for literal in [
            "user.fresh:read",
            "user.fresh:write",
            "ownroot.thing:write",
            "ownroot.*:read",
            "edge.ownroot.*:write",
            "edge.fresh_edge:read",
        ] {
            assert!(allowed.contains(literal), "{literal} is not allowed");
        }
        let published = after.published();
        assert!(!published.is_empty());
        for literal in [
            "user.fresh:read",
            "ownroot.thing:write",
            "ownroot.*:read",
            "edge.fresh_edge:read",
        ] {
            assert!(!published.contains(literal), "{literal} is published");
        }
        for literal in [
            "*:read",
            "core.*:read",
            "user.*:read",
            "content:write",
            "offline_access",
            "schema.write",
            "profile.username:read",
            "profile.email:read",
            "metadata.edge_types:write",
        ] {
            assert!(published.contains(literal), "{literal} is not published");
        }
    }

    #[test]
    fn a_shipped_type_is_published_and_every_published_literal_parses() {
        let shipped: Vec<String> = builtin::shipped_types()
            .expect("shipped types")
            .iter()
            .map(|row| row["id"].as_str().expect("id").to_string())
            .collect();
        let edges: Vec<String> = builtin::shipped_edge_types()
            .expect("shipped edge types")
            .iter()
            .map(|edge| edge["id"].as_str().expect("id").to_string())
            .collect();
        let live = Registries::new(
            shipped.iter().map(String::as_str),
            edges.iter().map(String::as_str),
        );
        let published = live.published();
        assert_eq!(published, live.allowed());
        assert!(published.contains(&format!("{}:read", shipped[0])));
        assert!(published.contains(&format!("edge.{}:write", edges[0])));
        for literal in published.literals() {
            let scope = Scope::parse(literal).unwrap_or_else(|| panic!("{literal} did not parse"));
            assert_eq!(&scope.literal(), literal);
        }
    }

    #[test]
    fn a_vendor_wildcard_is_unregistered_per_axis() {
        let registries = Registries::new(["app.acme.widget"], ["app.other.owns"]);
        assert_eq!(registries.unregistered_vendor("app.acme.*"), None);
        assert_eq!(
            registries.unregistered_vendor("edge.app.acme.*"),
            Some(Unregistered::Edges("app.acme"))
        );
        assert_eq!(registries.unregistered_vendor("edge.app.other.*"), None);
        assert_eq!(
            registries.unregistered_vendor("app.other.*"),
            Some(Unregistered::Types("app.other"))
        );
        for no_vendor in [
            "app.*",
            "*",
            "core.*",
            "app.acme.widget",
            "edge.*",
            "common.*",
        ] {
            assert_eq!(
                registries.unregistered_vendor(no_vendor),
                None,
                "{no_vendor}"
            );
        }
    }

    #[test]
    fn a_grant_may_reach_common_before_any_common_type_exists() {
        let none = Registries::new([], []);
        let narrowed = none.narrow(&set("common.*:read common.*:write"));
        assert_eq!(
            narrowed.kept.literals(),
            ["common.*:read", "common.*:write"]
        );
        assert!(narrowed.dropped.is_empty());
        let witness = none.narrow(&set("nowhere.*:read"));
        assert_eq!(witness.dropped, ["nowhere.*:read"]);
    }

    #[test]
    fn common_is_offered_for_item_types_and_for_no_edge_type() {
        for allowed in [
            Registries::new([], []).allowed(),
            Registries::new(["common.ticket"], []).allowed(),
        ] {
            for offered in ["common.*:read", "common.*:write", "edge.user.*:read"] {
                assert!(allowed.contains(offered), "{offered} is not offered");
            }
            for withheld in ["edge.common.*:read", "edge.common.*:write"] {
                assert!(!allowed.contains(withheld), "{withheld} is offered");
            }
        }
    }

    #[test]
    fn unknown_literals_are_narrowed_away_beside_what_can_be_granted() {
        let narrowed = registries().narrow(&set("notes profile core.note:read no.such:read"));
        assert_eq!(narrowed.kept.literals(), ["core.note:read"]);
        assert_eq!(narrowed.dropped, ["notes", "profile", "no.such:read"]);
        assert!(!registries().allowed().contains("profile"));
    }

    #[test]
    fn a_type_scope_is_judged_as_a_key_is() {
        assert_eq!(
            level("core.note:read", Axis::Type, "core.note"),
            Level::Read
        );
        assert_eq!(
            level("core.note:read", Axis::Type, "core.page"),
            Level::None
        );
        assert_eq!(level("core.*:write", Axis::Type, "core.note"), Level::Write);
        assert_eq!(
            level("core.note:read core.note:write", Axis::Type, "core.note"),
            Level::Write
        );
        assert_eq!(
            level("core.note:write core.note:read", Axis::Type, "core.note"),
            Level::Write
        );
        assert_eq!(
            level("edge.links_to:read", Axis::Edge, "links_to"),
            Level::Read
        );
        assert_eq!(level("metadata:read", Axis::Metadata, "types"), Level::Read);
        assert_eq!(
            level("metadata.types:write", Axis::Metadata, "types"),
            Level::Write
        );
        assert_eq!(
            level("metadata.types:write", Axis::Metadata, "edge_types"),
            Level::None
        );
        assert_eq!(
            level("profile:write", Axis::Profile, "username"),
            Level::Read
        );
        assert_eq!(
            level(
                "profile:write profile.username:write",
                Axis::Profile,
                "username"
            ),
            Level::Write
        );
        assert_eq!(level("profile:write", Axis::Profile, "email"), Level::Write);
        assert_eq!(level("profile:write", Axis::Profile, "name"), Level::Write);
        assert!(to_grants(&set("keys.mint offline_access")).holds(Permission::KeysMint));
    }

    #[test]
    fn the_content_category_reaches_no_system_type_unless_one_is_named() {
        for row in builtin::shipped_types().expect("shipped types") {
            let id = row["id"].as_str().expect("id");
            let expected = if id.starts_with("system.") {
                Level::None
            } else {
                Level::Read
            };
            assert_eq!(level("content:read", Axis::Type, id), expected, "{id}");
        }
        assert_eq!(
            level(
                "content:read system.folder:read",
                Axis::Type,
                "system.folder"
            ),
            Level::Read
        );
        assert_eq!(level("*:read", Axis::Type, "system.folder"), Level::Read);
    }

    #[test]
    fn a_content_write_beside_all_data_write_reaches_system_types_at_write() {
        assert_eq!(
            level("content:write *:write", Axis::Type, "system.connection"),
            Level::Write
        );
    }

    #[test]
    fn a_content_read_beside_all_data_read_reaches_system_types_at_read() {
        assert_eq!(
            level("*:read content:read", Axis::Type, "system.connection"),
            Level::Read
        );
        assert_eq!(
            level("*:read content:write", Axis::Type, "marfa.thing"),
            Level::Read
        );
        assert_eq!(
            level("*:read content:write", Axis::Type, "core.note"),
            Level::Write
        );
    }

    fn picked(picks: &[usize]) -> ScopeSet {
        let allowed = registries().allowed();
        let literals = allowed.literals();
        picks
            .iter()
            .map(|pick| literals[pick % literals.len()].as_str())
            .collect()
    }

    #[test]
    fn combining_all_data_read_with_all_data_and_content_write_reaches_nothing_new() {
        let (held, added) = (picked(&[26]), picked(&[173, 172]));
        let both = combined(&held, &added);
        let (held_reach, added_reach, reach) =
            (to_grants(&held), to_grants(&added), to_grants(&both));
        let case = format!(
            "{} + {} = {}",
            held.to_text(),
            added.to_text(),
            both.to_text()
        );
        assert!(reach.first_beyond("", &held_reach).is_none(), "{case}");
        for name in [
            "core.note",
            "core.task",
            "system.connection",
            "marfa.thing",
            "acme.x",
        ] {
            let most = Axis::Type
                .level(held_reach.map(Axis::Type), name)
                .max(Axis::Type.level(added_reach.map(Axis::Type), name));
            assert!(
                Axis::Type.level(reach.map(Axis::Type), name) <= most,
                "{name}: {case}"
            );
        }
    }

    #[test]
    fn combining_all_data_with_content_reaches_nothing_new() {
        let (held, added) = ("*:read", "content:write *:write");
        let both = combined(&set(held), &set(added)).to_text();
        let most = level(held, Axis::Type, "system.connection").max(level(
            added,
            Axis::Type,
            "system.connection",
        ));
        assert!(
            level(&both, Axis::Type, "system.connection") <= most,
            "{both}"
        );
    }

    #[test]
    fn the_content_category_reaches_no_marfa_type_shipped_or_not() {
        for id in ["marfa.never-shipped", "marfa.other.deeper"] {
            assert!(!builtin::ships(id).unwrap_or(false), "{id}");
            assert_eq!(level("content:read", Axis::Type, id), Level::None, "{id}");
            assert_eq!(level("content:write", Axis::Type, id), Level::None, "{id}");
            assert_eq!(
                level(&format!("content:read {id}:read"), Axis::Type, id),
                Level::Read,
                "{id}"
            );
        }
        assert_eq!(
            level("*:read", Axis::Type, "marfa.never-shipped"),
            Level::Read
        );
    }

    #[test]
    fn coverage_is_of_effective_access_and_not_of_literals() {
        for (held, required, covered) in [
            ("core.*:read", "core.note:read", true),
            ("core.note:read", "core.*:read", false),
            ("core.note:write", "core.note:read", true),
            ("core.note:read", "core.note:write", false),
            ("*:read", "core.*:read", true),
            ("*:read", "content:read", true),
            ("content:read", "*:read", false),
            ("content:read", "core.note:read", true),
            ("content:read", "system.folder:read", false),
            ("content:write", "content:read", true),
            ("content:read", "content:write", false),
            ("core.note:read core.page:read", "content:read", false),
            ("*:write core.*:read", "*:write", false),
            ("*:write core.*:read", "core.note:write", false),
            ("*:write", "*:write", true),
            ("metadata:read", "metadata.types:read", true),
            ("metadata.types:read", "metadata:read", false),
            ("profile:read", "profile.email:read", true),
            ("profile.name:read", "profile:read", false),
            (
                "profile.name:read profile.username:read profile.email:read profile.avatar:read",
                "profile:read",
                true,
            ),
            ("edge.*:read", "edge.links_to:read", true),
            ("edge.links_to:read", "edge.*:read", false),
            ("keys.mint", "keys.mint", true),
            ("keys.manage", "keys.mint", false),
            ("offline_access", "offline_access", true),
            ("*:write", "offline_access", false),
            ("mystery:thing", "mystery:thing", true),
            ("*:write", "mystery:thing", false),
        ] {
            assert_eq!(covers(&set(held), required), covered, "{held} / {required}");
        }
    }

    #[test]
    fn removing_an_overriding_entry_that_would_widen_a_wildcard_is_beyond_the_grant() {
        let held = set("content:read");
        assert_eq!(
            first_uncovered(&held, &set("*:read")).as_deref(),
            Some("*:read")
        );
        assert_eq!(first_uncovered(&set("*:read"), &held), None);
        assert_eq!(
            first_uncovered(&set("*:read content:read"), &set("*:read")),
            None
        );
        assert_eq!(
            first_uncovered(&set("core.*:read offline_access"), &set("core.note:read")),
            None
        );
        assert_eq!(
            first_uncovered(&set("core.*:read"), &set("core.note:read offline_access")).as_deref(),
            Some("offline_access")
        );
    }

    #[test]
    fn a_set_with_a_narrower_read_beside_a_wildcard_covers_itself() {
        let held = set("*:write core.*:read");
        assert_eq!(first_uncovered(&held, &held), None);
        assert!(!needs_recent_sign_in(&held, &held));
        assert_eq!(
            first_uncovered(&held, &set("*:write")).as_deref(),
            Some("*:write")
        );
        assert!(needs_recent_sign_in(&set("*:write"), &held));
    }

    #[test]
    fn combining_is_by_effective_access_not_by_literal() {
        for (held, added, name, expected) in [
            ("*:write", "core.*:read", "core.note", Level::Write),
            ("core.*:read", "*:write", "core.note", Level::Write),
            (
                "*:write core.*:read",
                "*:write core.*:read",
                "core.note",
                Level::Read,
            ),
            (
                "*:write core.*:read",
                "core.note:write",
                "core.task",
                Level::Read,
            ),
            (
                "core.note:write",
                "*:write core.*:read",
                "core.task",
                Level::Read,
            ),
            ("*:read", "content:read", "system.connection", Level::Read),
            ("content:read", "*:read", "system.connection", Level::Read),
            ("*:read", "content:write", "system.connection", Level::Read),
        ] {
            let both = combined(&set(held), &set(added)).to_text();
            assert_eq!(
                level(&both, Axis::Type, name),
                expected,
                "{held} + {added} = {both}"
            );
        }
        assert_eq!(
            combined(
                &set("core.note:read"),
                &set("core.note:write offline_access")
            )
            .to_text(),
            "core.note:read core.note:write offline_access"
        );
    }

    #[test]
    fn the_read_named_beside_a_write_stays_for_every_kind_of_level() {
        for (approved, named, expected) in [
            (
                "core.note:write",
                "core.note:read core.note:write",
                "core.note:write core.note:read",
            ),
            (
                "content:write",
                "content:read content:write",
                "content:write content:read",
            ),
            (
                "edge.*:write",
                "edge.*:read edge.*:write",
                "edge.*:write edge.*:read",
            ),
            (
                "metadata:write",
                "metadata:read metadata:write",
                "metadata:write metadata:read",
            ),
            (
                "profile.name:write",
                "profile.name:read profile.name:write",
                "profile.name:write profile.name:read",
            ),
            ("core.note:write", "core.note:write", "core.note:write"),
            ("keys.mint", "keys.mint core.note:read", "keys.mint"),
        ] {
            let issued = with_named_reads(&set(approved), &set(named));
            assert_eq!(issued.to_text(), set(expected).to_text(), "{approved}");
        }
    }

    #[test]
    fn anything_the_standing_consent_does_not_cover_needs_a_recent_sign_in() {
        let none = ScopeSet::default();
        for literal in [
            "core.note:read",
            "*:read",
            "edge.*:read",
            "metadata:read",
            "content:read",
            "profile:read",
            "offline_access",
            "core.note:write",
            "edge.*:write",
            "metadata:write",
            "content:write",
            "profile.name:write",
            "keys.mint",
            "mystery:thing",
        ] {
            assert!(needs_recent_sign_in(&set(literal), &none), "{literal}");
        }
        let held = set("core.*:read offline_access");
        for (approved, needs) in [
            ("core.note:read offline_access", false),
            ("core.*:read", false),
            ("core.note:read core.task:write", true),
            ("core.note:read user.recipe:read", true),
        ] {
            assert_eq!(
                needs_recent_sign_in(&set(approved), &held),
                needs,
                "{approved}"
            );
        }
        assert!(needs_recent_sign_in(
            &set("core.note:read offline_access"),
            &set("core.*:read")
        ));
        assert!(!needs_recent_sign_in(
            &set("core.note:write keys.mint"),
            &set("core.*:write keys.mint")
        ));
    }

    #[test]
    fn a_choice_stays_within_what_was_named_and_offered() {
        let offered = ["core.note", "core.page"];
        let named = set("*:read schema.write");
        assert!(chosen_within(&named, &set("core.note:read"), &offered));
        assert!(chosen_within(
            &set("*:write"),
            &set("core.note:write core.page:read"),
            &offered
        ));
        for beyond in [
            "core.note:write",
            "core.unheard:read",
            "core.*:read",
            "system.connection:read",
            "keys.mint",
        ] {
            assert!(!chosen_within(&named, &set(beyond), &offered), "{beyond}");
        }
        assert!(chosen_within(
            &set("content:read"),
            &set("core.note:read"),
            &offered
        ));
        assert!(!chosen_within(
            &set("content:read"),
            &set("core.note:write"),
            &offered
        ));
        assert!(!chosen_within(
            &set("edge.*:read"),
            &set("core.note:read"),
            &offered
        ));
    }

    #[test]
    fn a_write_brings_the_read_only_where_the_request_named_it() {
        assert_eq!(
            with_named_reads(
                &set("core.note:write"),
                &set("core.note:read core.note:write")
            ),
            set("core.note:write core.note:read")
        );
        assert_eq!(
            with_named_reads(&set("core.note:write"), &set("core.note:write")),
            set("core.note:write")
        );
    }

    #[test]
    fn the_choosable_types_leave_out_system_marfa_and_app() {
        assert_eq!(
            registries().choosable_types(),
            [
                "acme.widget",
                "core.media.photo",
                "core.note",
                "user.recipe"
            ]
        );
    }

    fn scopeish() -> impl Strategy<Value = String> {
        prop_oneof![
            any::<String>(),
            "[a-z.*:_-]{0,24}",
            "(core|edge|extension|metadata|profile|content|keys|schema|space)(\\.[a-zA-Z*_]{0,8}){0,3}:(read|write|none)",
        ]
    }

    proptest! {
        #[test]
        fn nothing_panics_and_what_parses_reads_back_the_same(text in scopeish()) {
            if let Some(scope) = Scope::parse(&text) {
                prop_assert_eq!(scope.literal(), text.clone());
            }
            let list = ScopeSet::parse(&text);
            let _ = to_grants(&list);
            let _ = registries().narrow(&list);
            let _ = needs_recent_sign_in(&list, &ScopeSet::default());
        }

        #[test]
        fn a_refused_literal_stays_refused_in_another_spelling(
            literal in prop_oneof![
                Just("content.*:read"),
                Just("schema.*:read"),
                Just("notes"),
                Just("space.*:write"),
            ],
            spelling in 0usize..5,
        ) {
            let changed = match spelling {
                0 => literal.to_uppercase(),
                1 => format!("{literal}\u{0}"),
                2 => format!("{literal}%20"),
                3 => literal.replace(':', "%3A"),
                _ => format!("\t{literal}"),
            };
            prop_assert_eq!(Scope::parse(literal), None);
            prop_assert_eq!(Scope::parse(&changed), None);
        }

        #[test]
        fn narrowing_never_keeps_what_is_not_allowed_and_loses_nothing(text in scopeish()) {
            let asked = ScopeSet::parse(&text);
            let allowed = registries().allowed();
            let narrowed = registries().narrow(&asked);
            prop_assert!(
                narrowed
                    .kept
                    .literals()
                    .iter()
                    .all(|l| allowed.contains(l) || grantable_unlisted(l))
            );
            prop_assert_eq!(
                narrowed.kept.literals().len() + narrowed.dropped.len(),
                asked.literals().len()
            );
        }

        #[test]
        fn any_set_covers_itself(
            picks in proptest::collection::vec(0usize..200, 1..6),
        ) {
            let allowed = registries().allowed();
            let literals = allowed.literals();
            let held: ScopeSet = picks
                .iter()
                .map(|pick| literals[pick % literals.len()].as_str())
                .collect();
            prop_assert_eq!(first_uncovered(&held, &held), None);
            prop_assert!(!needs_recent_sign_in(&held, &held));
        }

        #[test]
        fn combining_keeps_what_was_held_and_reaches_nothing_new(
            first in proptest::collection::vec(0usize..200, 0..5),
            second in proptest::collection::vec(0usize..200, 0..5),
        ) {
            let allowed = registries().allowed();
            let literals = allowed.literals();
            let pick = |picks: &[usize]| -> ScopeSet {
                picks
                    .iter()
                    .map(|pick| literals[pick % literals.len()].as_str())
                    .collect()
            };
            let (held, added) = (pick(&first), pick(&second));
            let both = combined(&held, &added);
            let (held_reach, added_reach, reach) =
                (to_grants(&held), to_grants(&added), to_grants(&both));
            prop_assert!(reach.first_beyond("", &held_reach).is_none());
            for name in ["core.note", "core.task", "system.connection", "marfa.thing", "acme.x"] {
                let level = reach.map(Axis::Type);
                let most = Axis::Type
                    .level(held_reach.map(Axis::Type), name)
                    .max(Axis::Type.level(added_reach.map(Axis::Type), name));
                prop_assert!(Axis::Type.level(level, name) <= most, "{name}");
            }
        }
    }
}
