use marfa_rules::grammar::type_map_name;
use marfa_rules::pointer::token;
use marfa_rules::validation::extension_scopable;
use serde_json::{Value, json};

use crate::app::refusal::{Refusal, Result};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    None,
    Read,
    Write,
}

impl Level {
    /// Only `read` and `write` grant: any other stored level denies, ahead of a wider entry.
    fn stored(value: &Value) -> Level {
        match value.as_str() {
            Some("write") => Level::Write,
            Some("read") => Level::Read,
            _ => Level::None,
        }
    }

    pub const fn word(self) -> &'static str {
        match self {
            Level::None => "none",
            Level::Read => "read",
            Level::Write => "write",
        }
    }
}

const PROFILE_ROWS: [&str; 4] = ["name", "username", "email", "avatar"];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Map(serde_json::Map<String, Value>);

impl Map {
    pub fn everything() -> Map {
        let mut entries = serde_json::Map::new();
        entries.insert("*".into(), Level::Write.word().into());
        Map(entries)
    }

    pub fn from_stored(entries: serde_json::Map<String, Value>) -> Map {
        Map(entries)
    }

    pub fn to_json(&self) -> Value {
        Value::Object(self.0.clone())
    }

    pub fn remove(&mut self, name: &str) -> bool {
        self.0.shift_remove(name).is_some()
    }

    pub fn grants_any(&self) -> bool {
        self.0
            .values()
            .any(|level| Level::stored(level) > Level::None)
    }

    pub fn grants_write(&self) -> bool {
        self.0
            .values()
            .any(|level| Level::stored(level) == Level::Write)
    }

    pub(super) fn patterns(&self) -> impl Iterator<Item = (&str, Level)> {
        self.0
            .iter()
            .map(|(pattern, level)| (pattern.as_str(), Level::stored(level)))
    }

    fn exact(&self, name: &str) -> Option<Level> {
        self.0.get(name).map(Level::stored)
    }

    /// The exact entry, else the wildcard with the longest root, else `*`.
    /// `core.media.*` covers `core.media` itself.
    fn most_specific(&self, name: &str) -> Level {
        self.by_name(name)
            .or_else(|| self.exact("*"))
            .unwrap_or(Level::None)
    }

    fn by_name(&self, name: &str) -> Option<Level> {
        if let Some(level) = self.exact(name) {
            return Some(level);
        }
        let mut root = name;
        loop {
            if let Some(level) = self.exact(&format!("{root}.*")) {
                return Some(level);
            }
            root = &root[..root.rfind('.')?];
        }
    }

    pub fn writes_by_name(&self, name: &str) -> bool {
        self.by_name(name) == Some(Level::Write)
    }

    pub(super) fn holds_every_name(&self, at: Level) -> bool {
        self.exact("*").is_some_and(|level| level >= at)
            && self.patterns().all(|(_, level)| level >= at)
    }

    fn reads(&self, axis: Axis, name: &str) -> bool {
        axis.level(self, name) >= Level::Read
    }

    /// Redundant grants must not change a credential's reach.
    fn read_patterns(&self, axis: Axis) -> Value {
        let wild = |name: &str| name == "*" || name.ends_with(".*");
        let mut entries: Vec<(&String, bool)> = self
            .0
            .iter()
            .map(|(name, level)| (name, Level::stored(level) >= Level::Read))
            .collect();
        entries.sort_by(|(a, _), (b, _)| {
            wild(b).cmp(&wild(a)).then_with(|| match wild(a) {
                true => a.len().cmp(&b.len()).then_with(|| a.cmp(b)),
                false => a.cmp(b),
            })
        });
        let mut kept = Map::default();
        let mut read = Vec::new();
        for (name, readable) in entries {
            let probe = if name == "*" {
                "reach_probe"
            } else {
                name.strip_suffix(".*").unwrap_or(name)
            };
            if kept.reads(axis, probe) != readable {
                let level = if readable { Level::Read } else { Level::None };
                kept.0.insert(name.clone(), level.word().into());
                read.push((name.clone(), readable));
            }
        }
        read.sort();
        json!(read)
    }

    fn read_exceptions(&self, axis: Axis) -> Value {
        let default = self.reads(axis, "*");
        let mut named: Vec<&String> = self.0.keys().filter(|name| *name != "*").collect();
        named.sort();
        let apart: Vec<(&String, bool)> = named
            .into_iter()
            .map(|name| (name, self.reads(axis, name)))
            .filter(|(_, readable)| *readable != default)
            .collect();
        json!([default, apart])
    }

    /// The level `entry` is decided at, a wildcard by itself or a wider entry, never by a narrower one.
    pub(super) fn entry_level(&self, entry: &str) -> Level {
        let Some(mut root) = entry.strip_suffix(".*") else {
            return self.most_specific(entry);
        };
        if let Some(level) = self.exact(entry) {
            return level;
        }
        while let Some(at) = root.rfind('.') {
            root = &root[..at];
            if let Some(level) = self.exact(&format!("{root}.*")) {
                return level;
            }
        }
        self.exact("*").unwrap_or(Level::None)
    }

    fn outside_apps(&self) -> Level {
        self.patterns()
            .filter(|(name, _)| !is_app(name))
            .map(|(_, level)| level)
            .max()
            .unwrap_or(Level::None)
    }

    pub(super) fn for_sign_in(&mut self, own: &[String]) {
        let most = self.outside_apps();
        self.0
            .entry("app.*")
            .or_insert_with(|| Level::None.word().into());
        for vendor in own {
            let name = format!("{vendor}.*");
            let level = self.entry_level(&name).max(most);
            self.0.insert(name, level.word().into());
        }
    }

    pub(super) fn naming_apps(&self) -> Map {
        let mut named = self.clone();
        named
            .0
            .entry("app.*")
            .or_insert_with(|| Level::None.word().into());
        named
    }

    pub(super) fn only_vendors(vendors: &[String]) -> Map {
        let mut entries = serde_json::Map::new();
        entries.insert("app.*".into(), Level::None.word().into());
        for vendor in vendors {
            entries.insert(format!("{vendor}.*"), Level::Write.word().into());
        }
        Map(entries)
    }

    pub(super) fn within_apps(&self, ceiling: &Map) -> Map {
        let mut held = self.clone();
        for name in self
            .0
            .keys()
            .chain(ceiling.0.keys())
            .filter(|name| is_app(name))
        {
            let level = self.entry_level(name).min(ceiling.entry_level(name));
            held.0.insert(name.clone(), level.word().into());
        }
        held
    }

    pub(super) fn without_vendors(&self, vendors: &[String]) -> Map {
        let mut kept = self.clone();
        kept.0.retain(|name, _| {
            !vendors.iter().any(|vendor| {
                name.strip_prefix(vendor.as_str())
                    .is_some_and(|rest| rest.starts_with('.'))
            })
        });
        for vendor in vendors {
            kept.0
                .insert(format!("{vendor}.*"), Level::None.word().into());
        }
        kept
    }

    fn widest(&self, name: &str) -> Level {
        self.exact(name)
            .unwrap_or(Level::None)
            .max(self.exact("*").unwrap_or(Level::None))
    }
}

fn is_app(name: &str) -> bool {
    name.strip_prefix("app")
        .is_some_and(|rest| rest.starts_with('.'))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Type,
    Edge,
    Extension,
    Metadata,
    Profile,
}

impl Axis {
    pub const ALL: [Axis; 5] = [
        Axis::Type,
        Axis::Edge,
        Axis::Extension,
        Axis::Metadata,
        Axis::Profile,
    ];

    pub const fn field(self) -> &'static str {
        match self {
            Axis::Type => "type_permissions",
            Axis::Edge => "edge_permissions",
            Axis::Extension => "extension_permissions",
            Axis::Metadata => "metadata_permissions",
            Axis::Profile => "profile_permissions",
        }
    }

    pub const fn kind(self) -> &'static str {
        match self {
            Axis::Type => "type",
            Axis::Edge => "edge_type",
            Axis::Extension => "extension",
            Axis::Metadata => "metadata",
            Axis::Profile => "profile",
        }
    }

    pub fn level(self, map: &Map, name: &str) -> Level {
        match self {
            Axis::Type | Axis::Edge => map.most_specific(name),
            Axis::Extension => map
                .exact(name)
                .or_else(|| map.exact("*"))
                .unwrap_or(Level::None),
            Axis::Metadata => map.widest(name),
            Axis::Profile if name == "username" => map
                .exact(name)
                .unwrap_or(Level::None)
                .max(map.exact("*").unwrap_or(Level::None).min(Level::Read)),
            Axis::Profile if PROFILE_ROWS.contains(&name) => map.widest(name),
            Axis::Profile => Level::None,
        }
    }

    /// Equal read authority must yield equal forms regardless of write levels.
    pub fn read_form(self, map: &Map) -> Value {
        match self {
            Axis::Type | Axis::Edge => map.read_patterns(self),
            Axis::Extension | Axis::Metadata => map.read_exceptions(self),
            Axis::Profile => Value::Null,
        }
    }

    fn witnesses(self, held: &Map, wanted: &Map) -> Vec<String> {
        if self == Axis::Profile {
            return PROFILE_ROWS.map(str::to_string).to_vec();
        }
        let mut names = Vec::new();
        for name in wanted.0.keys().chain(held.0.keys()) {
            names.push(name.clone());
            if let Some(root) = name.strip_suffix(".*") {
                names.push(root.to_string());
            }
        }
        names
    }

    pub fn pattern(self, name: &str) -> String {
        match self {
            Axis::Type => name.to_string(),
            Axis::Edge => format!("edge.{name}"),
            Axis::Extension => format!("extension.{name}"),
            Axis::Metadata if name == "*" => "metadata".to_string(),
            Axis::Metadata => format!("metadata.{name}"),
            Axis::Profile => format!("profile.{name}"),
        }
    }

    // A namespace no scope can name is reached through `extension.*`.
    pub fn scope(self, name: &str, level: Level) -> String {
        let name = match self {
            Axis::Extension if !extension_scopable(name) => "*",
            _ => name,
        };
        format!("{}:{}", self.pattern(name), level.word())
    }

    /// A denial in `held` beside its wildcard counts: `wanted` must carry it.
    pub fn first_beyond(self, held: &Map, wanted: &Map) -> Option<(String, Level)> {
        self.witnesses(held, wanted).into_iter().find_map(|name| {
            let want = self.level(wanted, &name);
            (want > self.level(held, &name)).then_some((name, want))
        })
    }

    fn entry_problem(self, name: &str, level: &Value) -> Option<&'static str> {
        let word = level.as_str();
        match self {
            Axis::Type if !matches!(word, Some("read" | "write" | "none")) => {
                Some("The level must be read, write or none.")
            }
            Axis::Type if !type_map_name(name).unwrap_or(false) => Some(
                "The name must be *, a type ID such as core.note or a wildcard such as core.media.*, under a root a type can take.",
            ),
            Axis::Profile if name != "*" && !PROFILE_ROWS.contains(&name) => {
                Some("The name must be name, username, email, avatar or *.")
            }
            Axis::Edge | Axis::Extension | Axis::Metadata | Axis::Profile
                if !matches!(word, Some("read" | "write")) =>
            {
                Some("The level must be read or write.")
            }
            _ => None,
        }
    }

    pub fn from_body(self, value: &Value) -> Result<Map> {
        let field = self.field();
        let Value::Object(entries) = value else {
            return Err(entry_errors(vec![issue(
                &format!("/{field}"),
                "The field must be an object of names and levels.",
            )]));
        };
        let mut errors = Vec::new();
        for (name, level) in entries {
            if let Some(problem) = self.entry_problem(name, level) {
                errors.push(issue(&format!("/{field}/{}", token(name)), problem));
            }
        }
        if errors.is_empty() {
            Ok(Map(entries.clone()))
        } else {
            Err(entry_errors(errors))
        }
    }
}

fn issue(path: &str, message: &str) -> Value {
    json!({ "path": path, "message": message })
}

fn entry_errors(errors: Vec<Value>) -> Refusal {
    Refusal::validation("The permissions named are not valid.").with_detail("errors", errors)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(value: Value) -> Map {
        let Value::Object(entries) = value else {
            panic!("a test map is an object");
        };
        Map(entries)
    }

    #[test]
    fn a_type_is_decided_by_its_most_specific_entry() {
        let held = map(json!({
            "*": "read",
            "core.*": "write",
            "core.media.*": "none",
            "core.media.photo": "read",
            "core.note": "none",
            "user.odd": "admin",
        }));
        for (name, level) in [
            ("core.task", Level::Write),
            ("core", Level::Write),
            ("core.media", Level::None),
            ("core.media.video", Level::None),
            ("core.media.photo", Level::Read),
            ("core.media.photo.raw", Level::None),
            ("core.note", Level::None),
            ("core.notes", Level::Write),
            ("Core.task", Level::Read),
            ("system.folder", Level::Read),
            ("user.odd", Level::None),
            ("user.even", Level::Read),
        ] {
            assert_eq!(Axis::Type.level(&held, name), level, "{name}");
        }
    }

    #[test]
    fn removing_an_entry_keeps_the_others_in_their_order() {
        let mut held = map(json!({ "a.one": "read", "a.two": "read", "a.three": "write" }));
        assert!(held.remove("a.one"));
        let left = held.to_json();
        assert!(left.as_object().unwrap().keys().eq(["a.two", "a.three"]));
    }

    #[test]
    fn a_wildcard_covers_names_and_not_a_shared_prefix() {
        let held = map(json!({ "core.media.*": "write" }));
        assert_eq!(Axis::Type.level(&held, "core.media"), Level::Write);
        assert_eq!(Axis::Type.level(&held, "core.media.a.b"), Level::Write);
        assert_eq!(Axis::Type.level(&held, "core.mediaset"), Level::None);
        assert_eq!(Axis::Type.level(&held, "core"), Level::None);
    }

    #[test]
    fn a_stored_name_no_type_has_covers_nothing() {
        let held = map(json!({
            "Core.Note": "read",
            "CORE.MEDIA.*": "none",
            "core.note?": "read",
            "core.media.*?": "read",
            "core.bookmark": "read",
        }));
        for (name, level) in [
            ("core.bookmark", Level::Read),
            ("core.note", Level::None),
            ("core.media", Level::None),
            ("core.media.photo", Level::None),
        ] {
            assert_eq!(Axis::Type.level(&held, name), level, "{name}");
        }
        let held = map(json!({ "*": "read", "CORE.MEDIA.*": "none" }));
        assert_eq!(Axis::Type.level(&held, "core.media.photo"), Level::Read);
    }

    #[test]
    fn every_name_reads_only_under_a_reading_wildcard_that_nothing_narrows() {
        let reads = |held: Value| map(held).holds_every_name(Level::Read);
        assert!(reads(json!({ "*": "read" })));
        assert!(reads(json!({ "*": "write", "core.note": "read" })));
        assert!(!reads(json!({ "*": "write", "core.media.*": "none" })));
        assert!(!reads(json!({ "core.note": "write" })));
        assert!(!reads(json!({})));
        let writes = |held: Value| map(held).holds_every_name(Level::Write);
        assert!(writes(json!({ "*": "write" })));
        assert!(!writes(json!({ "*": "write", "core.note": "read" })));
    }

    #[test]
    fn an_extension_is_read_exactly_and_a_bad_level_denies_ahead_of_the_wildcard() {
        let held = map(json!({ "*": "write", "mine": "read", "bad": "admin", "a.*": "read" }));
        assert_eq!(Axis::Extension.level(&held, "mine"), Level::Read);
        assert_eq!(Axis::Extension.level(&held, "bad"), Level::None);
        assert_eq!(Axis::Extension.level(&held, "other"), Level::Write);
        let none = map(json!({ "a.*": "read" }));
        assert_eq!(Axis::Extension.level(&none, "a.b"), Level::None);
    }

    #[test]
    fn metadata_and_profile_take_the_wider_of_an_entry_and_the_wildcard() {
        let held = map(json!({ "*": "write", "types": "read" }));
        assert_eq!(Axis::Metadata.level(&held, "types"), Level::Write);
        assert_eq!(Axis::Profile.level(&held, "name"), Level::Write);
        assert_eq!(Axis::Profile.level(&held, "age"), Level::None);
    }

    #[test]
    fn the_profile_wildcard_reads_the_username_and_only_its_own_entry_writes_it() {
        let wild = map(json!({ "*": "write" }));
        assert_eq!(Axis::Profile.level(&wild, "username"), Level::Read);
        assert_eq!(Axis::Profile.level(&wild, "email"), Level::Write);
        let named = map(json!({ "*": "read", "username": "write" }));
        assert_eq!(Axis::Profile.level(&named, "username"), Level::Write);
        assert_eq!(Axis::Profile.level(&named, "name"), Level::Read);
    }

    #[test]
    fn the_first_grant_beyond_a_map_is_named() {
        for (axis, held, wanted, beyond) in [
            (
                Axis::Type,
                json!({"core.note":"read"}),
                json!({"*":"write"}),
                Some("*:write"),
            ),
            (
                Axis::Type,
                json!({"*":"read"}),
                json!({"core.note":"read"}),
                None,
            ),
            (
                Axis::Type,
                json!({"*":"read"}),
                json!({"core.note":"write"}),
                Some("core.note:write"),
            ),
            (
                Axis::Type,
                json!({"core.*":"write"}),
                json!({"core.note":"write","core.a.*":"read"}),
                None,
            ),
            (
                Axis::Type,
                json!({"*":"write","core.note":"none"}),
                json!({"*":"read"}),
                Some("core.note:read"),
            ),
            (
                Axis::Type,
                json!({"*":"write","core.note":"none"}),
                json!({"*":"read","core.note":"none"}),
                None,
            ),
            (
                Axis::Type,
                json!({"core.*":"read","core.media.*":"none"}),
                json!({"core.*":"read"}),
                Some("core.media.*:read"),
            ),
            (Axis::Type, json!({}), json!({"core.note":"none"}), None),
            (
                Axis::Type,
                json!({}),
                json!({"user.nothing-here":"read"}),
                Some("user.nothing-here:read"),
            ),
            (
                Axis::Edge,
                json!({"user.*":"read"}),
                json!({"user.blocks":"read"}),
                None,
            ),
            (
                Axis::Edge,
                json!({"about":"read"}),
                json!({"about":"write"}),
                Some("edge.about:write"),
            ),
            (
                Axis::Metadata,
                json!({"types":"write"}),
                json!({"*":"read"}),
                Some("metadata:read"),
            ),
            (
                Axis::Metadata,
                json!({"*":"write"}),
                json!({"types":"write"}),
                None,
            ),
            (
                Axis::Profile,
                json!({"name":"read"}),
                json!({"*":"read"}),
                Some("profile.username:read"),
            ),
            (
                Axis::Profile,
                json!({"*":"write"}),
                json!({"email":"read","avatar":"write"}),
                None,
            ),
            (
                Axis::Extension,
                json!({"mine":"read"}),
                json!({"theirs":"read"}),
                Some("extension.theirs:read"),
            ),
            (
                Axis::Extension,
                json!({}),
                json!({"*":"write"}),
                Some("extension.*:write"),
            ),
            (
                Axis::Extension,
                json!({"app.cursor":"write"}),
                json!({"my notes":"read"}),
                Some("extension.*:read"),
            ),
            (
                Axis::Extension,
                json!({"*":"write"}),
                json!({"my notes":"write","caf\u{e9}":"read"}),
                None,
            ),
        ] {
            assert_eq!(
                axis.first_beyond(&map(held.clone()), &map(wanted.clone()))
                    .map(|(name, level)| axis.scope(&name, level))
                    .as_deref(),
                beyond,
                "{held} against {wanted}"
            );
        }
    }

    #[test]
    fn a_map_in_a_body_is_judged_entry_by_entry() {
        let paths = |axis: Axis, value: Value| match axis.from_body(&value) {
            Ok(_) => Vec::new(),
            Err(refusal) => {
                let details = refusal.details.expect("details");
                details["errors"]
                    .as_array()
                    .expect("errors")
                    .iter()
                    .map(|issue| issue["path"].as_str().expect("path").to_string())
                    .collect()
            }
        };
        assert!(
            paths(
                Axis::Type,
                json!({"*":"none","core.*":"write","user.nothing-here":"read"})
            )
            .is_empty()
        );
        assert_eq!(
            paths(Axis::Type, json!({"core.note":"superadmin"})),
            ["/type_permissions/core.note"]
        );
        assert_eq!(
            paths(
                Axis::Type,
                json!({"Core.Note":"read","edge.x":"read","keys.*":"none","a b/c":"read","app.*":"read"})
            ),
            [
                "/type_permissions/Core.Note",
                "/type_permissions/edge.x",
                "/type_permissions/keys.*",
                "/type_permissions/a b~1c"
            ]
        );
        assert_eq!(
            paths(Axis::Type, json!({"write":["*"]})),
            ["/type_permissions/write"]
        );
        assert_eq!(paths(Axis::Type, json!(["*"])), ["/type_permissions"]);
        assert_eq!(
            paths(Axis::Edge, json!({"about":"none"})),
            ["/edge_permissions/about"]
        );
        assert!(paths(Axis::Profile, json!({"username":"write","email":"write"})).is_empty());
        assert_eq!(
            paths(Axis::Profile, json!({"age":"read"})),
            ["/profile_permissions/age"]
        );
    }
}
