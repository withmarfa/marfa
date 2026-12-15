use crate::store::Cached;
use rusqlite::{Connection, OptionalExtension};
use serde_json::Value;

use super::state::{self, Change, Line};
use super::{ATTACHMENT_EDGE, LINK_EDGE, bytes_of, fields};
use crate::Result;
use crate::wire::WireEdge;
use marfa_rules::body::{self as text, Typed, is_id};
use marfa_rules::catalog::{Catalog, End};
use marfa_rules::names::folded;
use marfa_rules::resolve::file_names;

/// `folder-sync/refused-edge-line-met`.
pub(crate) fn refusals_met(
    tx: &Connection,
    catalog: &Catalog,
    edge: &WireEdge,
    instance: &str,
    position: u64,
) -> Result<()> {
    for (item, end, other) in [
        (&edge.from_id, End::From, &edge.to_id),
        (&edge.to_id, End::To, &edge.from_id),
    ] {
        let line = Line {
            edge_type: edge.edge_type.clone(),
            end,
            other: other.clone(),
        };
        for mut bound in state::every_bound_to_item(tx, item)? {
            let mut met = false;
            let mut kept = Vec::with_capacity(bound.writes.refused.len());
            for refused in std::mem::take(&mut bound.writes.refused) {
                let stamped = matches!(&refused.change, Change::Edge { line: shown, shown: true } if *shown == line)
                    && refused
                        .after
                        .as_ref()
                        .is_some_and(|after| after.instance == instance && after.head < position);
                if stamped && !repeated_in_body(tx, catalog, &bound, &line)? {
                    met = true;
                } else {
                    kept.push(refused);
                }
            }
            if met {
                bound.writes.refused = kept;
                state::set_writes(tx, &bound.path, &bound.writes)?;
            }
        }
    }
    Ok(())
}

// A pull leaves out a line the item's body already shows (`folder-documents/body-edge-not-repeated`), so a
// mark stays wherever the body the copy holds could name the line's other end.
fn repeated_in_body(
    tx: &Connection,
    catalog: &Catalog,
    bound: &state::Bound,
    line: &Line,
) -> Result<bool> {
    let shown_by_body = matches!(
        (line.edge_type.as_str(), line.end),
        (LINK_EDGE, End::From) | (ATTACHMENT_EDGE, End::To)
    );
    if !shown_by_body {
        return Ok(false);
    }
    if bound.links.contains(&line.other) || bound.embeds.contains(&line.other) {
        return Ok(true);
    }
    let Some(item) = crate::store::item_by_id(tx, &bound.item_id)? else {
        return Ok(true);
    };
    let body = item
        .properties
        .get(fields::body_field(catalog, &item.r#type))
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !text::embeds(body).is_empty() {
        let other = crate::store::item_by_id(tx, &line.other)?;
        if other.is_none_or(|other| bytes_of(&other, catalog).is_some()) {
            return Ok(true);
        }
    }
    for raw in text::links(body) {
        if recorded_to(tx, &item.id, &raw, &line.other)? {
            return Ok(true);
        }
        let typed = Typed::new(&raw);
        for name in [&typed.name, &typed.raw] {
            if names(tx, catalog, name, &line.other)? {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn recorded_to(tx: &Connection, host: &str, raw: &str, other: &str) -> Result<bool> {
    Ok(tx
        .query_row_cached(
            "SELECT 1 FROM body_names WHERE item_id = ?1 AND kind = 'link' AND text = ?2 AND other_id = ?3",
            [host, raw, other],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

fn names(tx: &Connection, catalog: &Catalog, text: &str, id: &str) -> Result<bool> {
    let text = text.trim();
    if text == id {
        return Ok(true);
    }
    if text.is_empty() || is_id(text) {
        return Ok(false);
    }
    let wanted = folded(text);
    let titled = crate::store::item_by_id(tx, id)?.is_some_and(|item| {
        item.properties
            .get(fields::title_field(catalog, &item.r#type))
            .and_then(Value::as_str)
            .is_some_and(|title| folded(title.trim()) == wanted)
    });
    if titled {
        return Ok(true);
    }
    Ok(state::every_bound_to_item(tx, id)?
        .iter()
        .any(|bound| file_names(&bound.path).contains(&wanted)))
}
