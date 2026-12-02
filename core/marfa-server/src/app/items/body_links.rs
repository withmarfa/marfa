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
    Nothing,
    Ambiguous,
}

/// The ids of the items `copy`'s body links to, once each, in the order of their first link.
/// A link that names no item, or more than one, or the copy itself, names none.
pub(crate) fn named_by_body(
    unit: &Unit<'_, '_>,
    catalog: &Catalog,
    copy: &Item,
) -> Result<Vec<String>> {
    let rules = &catalog.rules;
    let properties = parsed(&copy.properties)?;
    let Some(text) = properties
        .get(rules.body_property(&copy.type_id))
        .and_then(Value::as_str)
    else {
        return Ok(Vec::new());
    };
    let links = body::body_links(text);
    if links.is_empty() || unit.caller.require_reach().is_err() {
        return Ok(Vec::new());
    }
    let tx = unit.tx();
    let reach =
        Reach::within_own(tx, &unit.caller, catalog)?.narrowed(|type_id| !is_hidden(type_id));
    let mut titles = (!reach.is_empty())
        .then(|| Titles::new(tx, &reach, ROWS_TO_SEE_AMBIGUITY))
        .transpose()?;
    let own_key = title_key(rules, &copy.type_id, &properties);
    let mut resolve = |name: &str| -> Result<Named> {
        if is_id(name) {
            let readable = rows::by_id(tx, name)?.is_some_and(|row| {
                matches!(row.state.as_str(), "active" | "archived")
                    && !is_hidden(&row.type_id)
                    && unit.caller.may_read_item(&row.type_id, &row.source)
            });
            return Ok(if readable && name != copy.id {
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
        Ok(match others.as_slice() {
            [] => Named::Nothing,
            // The copy carries its original's title, so a link by that title names the item
            // the body is part of.
            [_] if own_key.as_deref() == Some(key.as_str()) => Named::Nothing,
            [only] => Named::Item(only.clone()),
            _ => Named::Ambiguous,
        })
    };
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
                Named::Ambiguous => continue,
                _ => {}
            }
        }
        if !found.contains(&id) {
            found.push(id);
        }
    }
    Ok(found)
}
