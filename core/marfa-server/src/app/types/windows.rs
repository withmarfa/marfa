use std::collections::BTreeSet;

use marfa_rules::plugin::Narrowing;
use marfa_rules::schema::{Obj, Registry, chain, with_set_stored};
use serde_json::Value;

use crate::app::catalog::{Catalog, Origin};
use crate::app::items::expiry::window_in;
use crate::app::items::thinning::{Policy, policy_in};

// A type outlives its plugin's removal, so the bundle installed now can be of another version than the type.
pub fn installed_as<'a>(catalog: &Catalog, bundle: Option<&'a Obj>, id: &str) -> Option<&'a Obj> {
    let bundle = bundle?;
    let Origin::Plugin { version, .. } = &catalog.provenance.get(id)?.origin else {
        return None;
    };
    if bundle.get("version")?.as_str()? != version {
        return None;
    }
    bundle
        .get("types")?
        .as_array()?
        .iter()
        .filter_map(Value::as_object)
        .find(|held| held.get("id").and_then(Value::as_str) == Some(id))
}

pub fn install_lessens(
    defaults: Policy,
    held: &Registry,
    definitions: &[Obj],
    planned: &[Obj],
) -> Vec<(String, Narrowing)> {
    let next = with_set_stored(held, planned);
    let mut family = BTreeSet::new();
    for id in definitions.iter().filter_map(id_of) {
        family.insert(id);
        family.extend(next.descendants(id).into_iter().filter_map(id_of));
    }
    let stored = family.into_iter().filter(|id| held.contains(id));
    let mut found: Vec<_> = stored
        .flat_map(|id| lessened(defaults, held, &next, id))
        .collect();
    // The caller keeps the first of a type and path, and a type's own loss is said before one below it.
    found.sort_by_key(|(below, _, _)| *below);
    found
        .into_iter()
        .map(|(_, changed, narrowing)| (changed, narrowing))
        .collect()
}

fn id_of(row: &Obj) -> Option<&str> {
    row.get("id")?.as_str()
}

fn lessened(
    defaults: Policy,
    before: &Registry,
    after: &Registry,
    id: &str,
) -> Vec<(bool, String, Narrowing)> {
    let mut found: Vec<(&str, &str)> = Vec::new();
    if let (Some(held), Some(next)) = (
        policy_in(defaults, before, id),
        policy_in(defaults, after, id),
    ) {
        let members = held.lessened_by(&next).into_iter();
        found.extend(members.map(|member| ("version_policy", member)));
    }
    if let Some(days) = window_in(after, id)
        && window_in(before, id).is_none_or(|held| days < held)
    {
        found.push(("retention_policy", "feed_days"));
    }
    found
        .into_iter()
        .map(|(policy, member)| {
            let path = format!("{policy}.{member}");
            let changed = changed_on(before, after, id, policy, member);
            let below = changed != id;
            let message = if below {
                format!("{path} makes {id} keep less, which a newer version cannot do")
            } else {
                format!("{path} keeps less, which a newer version cannot do")
            };
            (below, changed, Narrowing { path, message })
        })
        .collect()
}

fn changed_on(before: &Registry, after: &Registry, id: &str, policy: &str, member: &str) -> String {
    let own = |types: &Registry, at: &str| {
        let value = types.get(at)?.get(policy)?.get(member)?;
        Some(value.clone())
    };
    chain(after, id)
        .unwrap_or_default()
        .iter()
        .rev()
        .filter_map(|row| row.get("id").and_then(Value::as_str))
        .find(|at| own(before, at) != own(after, at))
        .unwrap_or(id)
        .to_string()
}
