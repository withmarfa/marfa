//! The items the links in an item's body name, resolved as a device resolves them: by id, else by a
//! title that names one item the writer may list.

use marfa_rules::body::{self, Typed, is_id};
use marfa_rules::names;
use serde_json::Value;

use super::rows::{self, Titles};
use super::{Item, is_hidden, parsed, title_key};
use crate::app::catalog::Catalog;
use crate::app::query::Reach;
use crate::app::refusal::Result;
use crate::app::unit::Unit;

/// The copy may hold the title too, so three rows show that two others do.
const ROWS_TO_SEE_AMBIGUITY: i64 = 3;

enum Named {
    Item(String),
    /// The item the body is part of.
    Own,
    Nothing,
    Ambiguous,
}

/// What the links in a keep-both copy's body and in the bodies its edges were made from name.
pub(crate) struct CopyLinks {
    /// The items the copy's own body names.
    pub named: Vec<String>,
    /// The items the original's body before the write, or the body the write was made against,
    /// names and the copy's body does not.
    pub dropped: Vec<String>,
}

/// The copy's links, and the links of `original` and of `base_body` that the copy's body dropped.
pub(crate) fn copy_links(
    unit: &Unit<'_, '_>,
    catalog: &Catalog,
    copy: &Item,
    original: &Item,
    base_body: Option<&str>,
) -> Result<CopyLinks> {
    let rules = &catalog.rules;
    let text_of = |item: &Item| -> Result<String> {
        Ok(parsed(&item.properties)?
            .get(rules.body_property(&item.type_id))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string())
    };
    let (own, held) = (text_of(copy)?, text_of(original)?);
    let texts = [own.as_str(), held.as_str(), base_body.unwrap_or_default()];
    let mut named = named_by_bodies(unit, catalog, copy, &original.id, &texts)?.into_iter();
    let (own, held, base) = (
        named.next().unwrap_or_default(),
        named.next().unwrap_or_default(),
        named.next().unwrap_or_default(),
    );
    let mut dropped: Vec<String> = Vec::new();
    for id in held.into_iter().chain(base) {
        if !own.contains(&id) && !dropped.contains(&id) {
            dropped.push(id);
        }
    }
    Ok(CopyLinks {
        named: own,
        dropped,
    })
}

/// For each of `texts`, the ids of the items its links name, once each, in the order of their first
/// link, as a device reads the same body on `original`. A link that names no item, or more than one,
/// or the item the body is part of, names none.
pub(crate) fn named_by_bodies(
    unit: &Unit<'_, '_>,
    catalog: &Catalog,
    copy: &Item,
    original: &str,
    texts: &[&str],
) -> Result<Vec<Vec<String>>> {
    let rules = &catalog.rules;
    let links: Vec<_> = texts.iter().map(|text| body::body_links(text)).collect();
    if links.iter().all(Vec::is_empty) || unit.caller.require_reach().is_err() {
        return Ok(vec![Vec::new(); texts.len()]);
    }
    let properties = parsed(&copy.properties)?;
    let tx = unit.tx();
    let reach =
        Reach::within_own(tx, &unit.caller, catalog)?.narrowed(|type_id| !is_hidden(type_id));
    let mut titles = (!reach.is_empty())
        .then(|| Titles::new(tx, &reach, ROWS_TO_SEE_AMBIGUITY))
        .transpose()?;
    let own_key = title_key(rules, &copy.type_id, &properties);
    let mut resolve = |name: &str| -> Result<Named> {
        if is_id(name) {
            if name == copy.id || name == original {
                return Ok(Named::Own);
            }
            let readable = rows::by_id(tx, name)?.is_some_and(|row| {
                matches!(row.state.as_str(), "active" | "archived")
                    && unit.caller.may_read_item(&row.type_id, &row.source)
            });
            return Ok(if readable {
                Named::Item(name.to_string())
            } else {
                Named::Nothing
            });
        }
        let (Some(key), Some(titles)) = (names::title_key(name), titles.as_mut()) else {
            return Ok(Named::Nothing);
        };
        let others: Vec<String> = titles
            .of(&key)?
            .into_iter()
            .map(|row| row.id)
            .filter(|id| *id != copy.id)
            .collect();
        // The copy stands in for the item the body is part of, which holds its own title.
        let host_holds =
            own_key.as_deref() == Some(key.as_str()) || others.iter().any(|id| id == original);
        let rest: Vec<&String> = others.iter().filter(|id| *id != original).collect();
        Ok(match (rest.as_slice(), host_holds) {
            ([], false) => Named::Nothing,
            ([], true) => Named::Own,
            ([only], false) => Named::Item((*only).clone()),
            _ => Named::Ambiguous,
        })
    };
    let mut named = Vec::with_capacity(links.len());
    for links in links {
        let mut found: Vec<String> = Vec::new();
        for link in links {
            let typed = Typed::new(&link.target);
            if typed.name.is_empty() {
                continue;
            }
            let Named::Item(id) = resolve(&typed.name)? else {
                continue;
            };
            if typed.raw != typed.name && !is_id(&typed.name) {
                match resolve(&typed.raw)? {
                    Named::Item(whole) if whole != id => continue,
                    Named::Own | Named::Ambiguous => continue,
                    _ => {}
                }
            }
            if !found.contains(&id) {
                found.push(id);
            }
        }
        named.push(found);
    }
    Ok(named)
}
