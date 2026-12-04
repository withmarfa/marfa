use super::listings::listed_tier;
use crate::Result;
use crate::error::CoreError;
use crate::http::Http;
use crate::model::SliceTier;
use crate::slice::SliceQuery;
use crate::store;
use marfa_rules::wire::WireCatalog;

pub(super) fn declared_query(query: &SliceQuery, edge_types: &[String]) -> Result<()> {
    query.check()?;
    if query.relational()? {
        return Err(CoreError::Invalid(
            "a slice's query narrows by edges or another row, which a working copy cannot yet be narrowed by; hydrate with its states alone".into(),
        ));
    }
    if query.beneath.is_some()
        && !edge_types
            .iter()
            .any(|edge_type| edge_type == crate::filter::PARENT_OF)
    {
        return Err(CoreError::Invalid(format!(
            "a slice's query searches beneath an item, which needs the {} edges held whole",
            crate::filter::PARENT_OF
        )));
    }
    Ok(())
}

/// Asked before anything is cleared: the server refuses an unreadable filter only on listing (`device/hydrate-query-refused`).
pub(super) fn refuse_unlisted_query(
    http: &Http,
    types: &[String],
    tier: SliceTier,
    query: &SliceQuery,
) -> Result<()> {
    let Some(declared) = types.first() else {
        return Ok(());
    };
    let listing = (declared != store::EVERY_TYPE).then_some(declared.as_str());
    http.lists_narrowed(listing, listed_tier(listing, tier), &query.listing(false))
}

pub(super) fn declared_types(types: &[String]) -> Result<Vec<String>> {
    let mut declared = Vec::new();
    for raw in types {
        let name = raw.trim();
        if name != store::EVERY_TYPE && !marfa_rules::grammar::type_pattern(name)? {
            return Err(CoreError::Invalid(format!(
                "not a type to declare: {raw:?}; {}, or a namespace under .*",
                marfa_rules::grammar::GRAMMAR
            )));
        }
        if !declared.iter().any(|seen| seen == name) {
            declared.push(name.to_string());
        }
    }
    if declared.is_empty() {
        return Err(CoreError::Invalid("declare at least one type".into()));
    }
    if declared.iter().any(|name| name == store::EVERY_TYPE)
        && declared
            .iter()
            .any(|name| name != store::EVERY_TYPE && !store::is_hidden(name))
    {
        return Err(CoreError::Invalid(format!(
            "`{}` is every type but the hidden ones (system.* and app.*), so it stands beside hidden types only: leave out the other types, or name the types without it",
            store::EVERY_TYPE
        )));
    }
    Ok(declared)
}

/// Asked before the copy is cleared, since the listing refuses an unreadable type only then. A credential that is not a key cannot read its own map, so the first page of each named type is probed.
pub(super) fn refuse_unreadable(
    http: &Http,
    types: &[String],
    tier: SliceTier,
    catalog: &WireCatalog,
    probe: bool,
) -> Result<Option<Option<String>>> {
    let named: Vec<&str> = types
        .iter()
        .map(String::as_str)
        .filter(|name| *name != store::EVERY_TYPE && !name.ends_with(".*"))
        .collect();
    if named.is_empty() {
        return Ok(None);
    }
    let key = http.current_key()?;
    let learned = key.as_ref().and_then(|key| {
        key.get("source")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
    });
    let mut said = None;
    let unreadable: Vec<&str> = match &key {
        Some(key) => named
            .into_iter()
            .filter(|name| !reads_under(key, name, catalog))
            .collect(),
        None if !probe => Vec::new(),
        None => {
            let mut refused = Vec::new();
            for name in named {
                match http.lists(name, listed_tier(Some(name), tier)) {
                    Err(CoreError::Forbidden { code, server, .. })
                        if code == "type_not_permitted" =>
                    {
                        said = said.or(server);
                        refused.push(name);
                    }
                    Err(error) => return Err(error),
                    Ok(_) => {}
                }
            }
            refused
        }
    };
    if unreadable.is_empty() {
        return Ok(Some(learned));
    }
    Err(CoreError::Forbidden {
        server: said,
        code: "type_not_permitted".into(),
        message: format!(
            "this credential cannot read {}, nor any type under it, so a slice naming it would hold none of it: hydrate with a credential that reads it, or leave it out",
            unreadable.join(", ")
        ),
    })
}

fn reads_under(key: &serde_json::Value, name: &str, catalog: &WireCatalog) -> bool {
    use crate::folder::placement::reads;
    reads(key, name)
        || catalog.types.iter().any(|candidate| {
            candidate.id != name && under(catalog, &candidate.id, name) && reads(key, &candidate.id)
        })
}

fn under(catalog: &WireCatalog, id: &str, root: &str) -> bool {
    if id.starts_with(&format!("{root}.")) {
        return true;
    }
    let mut current = id;
    for _ in 0..64 {
        let Some(parent) = catalog
            .types
            .iter()
            .find(|entry| entry.id == current)
            .and_then(|entry| entry.parent.as_deref())
        else {
            return false;
        };
        if parent == root {
            return true;
        }
        current = parent;
    }
    false
}

/// Before the copy is cleared: the listing refuses an unregistered type only once the copy is gone.
pub(super) fn refuse_unheld(
    catalog: &WireCatalog,
    types: &[String],
    edge_types: &[String],
) -> Result<()> {
    if let Some(unheld) = types.iter().find(|name| {
        *name != store::EVERY_TYPE
            && !name.ends_with(".*")
            && !catalog.types.iter().any(|held| &held.id == *name)
    }) {
        return Err(CoreError::UnknownType {
            server: None,
            message: format!(
                "the server holds no type {unheld}, so a slice naming it would hold none of it: register it, or leave it out"
            ),
        });
    }
    if let Some(unheld) = edge_types.iter().find(|name| {
        !catalog
            .edge_types
            .iter()
            .any(|held| held.get("id").and_then(|id| id.as_str()) == Some(name.as_str()))
    }) {
        return Err(CoreError::UnknownType {
            server: None,
            message: format!(
                "the server holds no edge type {unheld}, so a slice holding it whole would hold none of it: register it, or leave it out"
            ),
        });
    }
    Ok(())
}

/// A comma is refused because the listing reads one as a list of types.
pub(super) fn declared_edge_types(edge_types: &[String]) -> Result<Vec<String>> {
    let mut declared: Vec<String> = Vec::new();
    for raw in edge_types {
        let name = raw.trim();
        if name.is_empty()
            || name == "*"
            || name.contains(char::is_whitespace)
            || name.contains(',')
        {
            return Err(CoreError::Invalid(format!(
                "not an edge type to hold whole: {raw:?}"
            )));
        }
        if !declared.iter().any(|seen| seen == name) {
            declared.push(name.to_string());
        }
    }
    Ok(declared)
}
