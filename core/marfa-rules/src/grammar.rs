use crate::error::RuleError;

pub const GRAMMAR: &str = "a type is two or more lowercase dotted segments, each a letter followed by letters, digits, hyphens and underscores, at most 128 characters, with exactly three under `app.`, two or more under `common.`, and none under a root Marfa reserves for permissions or scopes or under `space`";

/// The root of the shared types a plugin brings.
pub const COMMON_ROOT: &str = "common";

/// A type identifier, or a namespace under `.*`. The bare `*` is no pattern.
pub fn type_pattern(name: &str) -> Result<bool, RuleError> {
    let segment = |part: &str| {
        let mut characters = part.chars();
        characters
            .next()
            .is_some_and(|first| first.is_ascii_lowercase())
            && characters.all(|rest| {
                rest.is_ascii_lowercase() || rest.is_ascii_digit() || rest == '-' || rest == '_'
            })
    };
    if name.len() > 128 {
        return Ok(false);
    }
    if let Some(root) = name.strip_suffix(".*") {
        return Ok(!root.is_empty() && root.split('.').all(segment));
    }
    let segments: Vec<&str> = name.split('.').collect();
    if segments.len() < 2 || !segments.iter().all(|part| segment(part)) {
        return Ok(false);
    }
    Ok(holds_types(segments[0]) && (segments[0] != "app" || segments.len() == 3))
}

fn holds_types(root: &str) -> bool {
    matches!(
        root,
        "app" | "core" | "system" | "user" | "marfa" | COMMON_ROOT
    ) || !crate::builtin::RESERVED_TYPE_ROOTS.contains(&root)
}

/// Whether a type map may name it: `*`, a type identifier, or a wildcard over a root a type can take.
pub fn type_map_name(name: &str) -> Result<bool, RuleError> {
    Ok(name == "*" || (type_pattern(name)? && name.split('.').next().is_some_and(holds_types)))
}

pub fn type_id(name: &str) -> Result<bool, RuleError> {
    Ok(!name.ends_with(".*") && type_pattern(name)?)
}

/// Whether the identifier is under `common`, whose types only installing a plugin registers.
pub fn is_common(name: &str) -> bool {
    name.split('.').next() == Some(COMMON_ROOT)
}

pub fn platform_root(name: &str) -> Option<&'static str> {
    match name.split('.').next() {
        Some("core") => Some("core"),
        Some("system") => Some("system"),
        Some("marfa") => Some("marfa"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_common_type_takes_two_or_more_segments_and_a_lookalike_root_stays_ordinary() {
        for name in [
            "common.ticket",
            "common.ticket.spike",
            "common.*",
            "common.ticket.*",
            "common-pub.ticket",
        ] {
            assert_eq!(type_pattern(name), Ok(true), "{name}");
        }
        for name in ["common", "common.Ticket", "common..ticket"] {
            assert_eq!(type_pattern(name), Ok(false), "{name}");
        }
        assert_eq!(type_id("common.ticket"), Ok(true));
        assert_eq!(type_id("common.*"), Ok(false));
    }

    #[test]
    fn a_type_map_names_only_what_an_item_type_can_match() {
        for name in [
            "*",
            "core.note",
            "core.media.*",
            "system.*",
            "app.*",
            "app.acme.*",
            "app.acme.widget",
            "common.*",
            "user.nothing-here",
            "acme.*",
        ] {
            assert_eq!(type_map_name(name), Ok(true), "{name}");
        }
        for name in [
            "",
            "note",
            "write",
            "Core.Note",
            "core.*.x",
            "**",
            "app.acme",
            "app.cursor notes",
            "extension app.cursor",
            "edge.x",
            "edge.*",
            "extension.*",
            "extension.app.cursor",
            "keys.*",
            "space.*",
            "profile.name",
            "metadata",
        ] {
            assert_eq!(type_map_name(name), Ok(false), "{name}");
        }
    }

    #[test]
    fn common_is_a_root_no_publisher_may_take_and_no_platform_root() {
        assert!(
            crate::builtin::reserved_type_roots()
                .unwrap()
                .iter()
                .any(|root| root == "common")
        );
        assert_eq!(platform_root("common.ticket"), None);
    }
}
