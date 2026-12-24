//! How long a parent chain may be.

use std::collections::HashSet;

use super::{Registry, text};
use crate::catalog::MAX_PARENT_WALK;

/// The most ancestors a type may have, counting the subtype levels below it that would move with it.
pub const MAX_REGISTRATION_CHAIN_DEPTH: usize = 10;

pub const CIRCULAR_INHERITANCE: &str = "Circular inheritance detected";

pub fn parent_chain_fault(
    registry: &Registry,
    type_id: &str,
    parent: &str,
    descendant_depth: usize,
) -> Option<String> {
    chain_fault(
        registry,
        type_id,
        parent,
        descendant_depth,
        MAX_REGISTRATION_CHAIN_DEPTH,
    )
}

/// `parent_chain_fault` for a restored type, whose parent the instance may hold at a greater depth than the archive did: only a chain that a reader cannot walk is one.
pub fn restored_chain_fault(registry: &Registry, type_id: &str, parent: &str) -> Option<String> {
    chain_fault(registry, type_id, parent, 0, MAX_PARENT_WALK - 1)
}

fn chain_fault(
    registry: &Registry,
    type_id: &str,
    parent: &str,
    descendant_depth: usize,
    most: usize,
) -> Option<String> {
    let mut current = parent;
    let mut depth = 0;
    loop {
        depth += 1;
        if depth + descendant_depth > most {
            return Some(if descendant_depth > 0 {
                format!(
                    "Inheritance chain exceeds maximum depth of {most}: this type carries {descendant_depth} level(s) of subtypes, which count toward the limit"
                )
            } else {
                format!("Inheritance chain exceeds maximum depth of {most}")
            });
        }
        if current == type_id {
            return Some(CIRCULAR_INHERITANCE.into());
        }
        let Some(held) = registry.get(current) else {
            return Some(if current == parent {
                format!("Parent type \"{parent}\" not found")
            } else {
                format!(
                    "Parent type \"{parent}\" resolves, but its own ancestor \"{current}\" does not"
                )
            });
        };
        current = text(held, "parent")?;
    }
}

pub fn descendant_depth(registry: &Registry, id: &str) -> usize {
    let mut deepest = 0;
    let mut stack: Vec<(String, usize, HashSet<String>)> =
        vec![(id.to_string(), 0, HashSet::from([id.to_string()]))];
    while let Some((at, depth, path)) = stack.pop() {
        deepest = deepest.max(depth);
        for child in registry.children_of(&at) {
            if path.contains(child) {
                continue;
            }
            let mut below = path.clone();
            below.insert(child.to_string());
            stack.push((child.to_string(), depth + 1, below));
        }
    }
    deepest
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn registry(rows: &[serde_json::Value]) -> Registry {
        Registry::new(rows.iter().filter_map(|row| row.as_object().cloned()))
    }

    #[test]
    fn a_parent_that_closes_a_loop_or_is_missing_is_named() {
        let held = registry(&[
            json!({"id": "user.a", "parent": "user.b", "fields": {}}),
            json!({"id": "user.b", "fields": {}}),
        ]);
        assert_eq!(
            parent_chain_fault(&held, "user.b", "user.a", 0).as_deref(),
            Some("Circular inheritance detected")
        );
        assert_eq!(
            parent_chain_fault(&held, "user.c", "user.zz", 0).as_deref(),
            Some("Parent type \"user.zz\" not found")
        );
        assert_eq!(parent_chain_fault(&held, "user.c", "user.a", 0), None);
    }

    #[test]
    fn the_levels_below_a_type_count_toward_the_limit() {
        let mut rows = vec![json!({"id": "user.t0", "fields": {}})];
        for level in 1..=9 {
            rows.push(json!({"id": format!("user.t{level}"), "parent": format!("user.t{}", level - 1), "fields": {}}));
        }
        let held = registry(&rows);
        assert_eq!(parent_chain_fault(&held, "user.new", "user.t9", 0), None);
        assert!(parent_chain_fault(&held, "user.new", "user.t9", 1).is_some());
        assert_eq!(descendant_depth(&held, "user.t0"), 9);
    }

    #[test]
    fn a_restored_chain_is_refused_only_where_a_reader_cannot_walk_it() {
        let mut rows = vec![json!({"id": "user.t1", "fields": {}})];
        for level in 2..=64 {
            rows.push(json!({"id": format!("user.t{level}"), "parent": format!("user.t{}", level - 1), "fields": {}}));
        }
        let held = registry(&rows);
        let (catalog, _) = crate::catalog::Catalog::from_rows(held.rows().values());
        assert!(parent_chain_fault(&held, "user.t12", "user.t11", 0).is_some());
        assert_eq!(restored_chain_fault(&held, "user.t64", "user.t63"), None);
        assert!(catalog.resolved("user.t64").is_ok());
        assert!(restored_chain_fault(&held, "user.t65", "user.t64").is_some());
        let looped = registry(&[
            json!({"id": "user.a", "parent": "user.b", "fields": {}}),
            json!({"id": "user.b", "parent": "user.c", "fields": {}}),
            json!({"id": "user.c", "parent": "user.b", "fields": {}}),
        ]);
        for (id, parent) in [
            ("user.a", "user.b"),
            ("user.b", "user.c"),
            ("user.a", "user.gone"),
        ] {
            assert!(restored_chain_fault(&looped, id, parent).is_some(), "{id}");
        }
    }
}
