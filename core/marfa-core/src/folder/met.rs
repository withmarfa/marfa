use rusqlite::Connection;
use serde_json::Value;

use super::lines::{self, BoundFiles};
use super::state::{self, Change, Line};
use super::{ATTACHMENT_EDGE, LINK_EDGE, Settings, fields, render, settings_file};
use crate::Result;
use crate::body::resolve::Names;
use crate::wire::WireEdge;
use marfa_rules::catalog::{Catalog, End};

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
                if stamped && !left_out_by_pull(tx, catalog, &bound, &line)? {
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

// Whether a pull now leaves the line out because the body shows it (`folder-documents/body-edge-not-repeated`),
// read as `Folder::render_with` reads it. Where a pull could not render the file, the mark stays.
fn left_out_by_pull(
    tx: &Connection,
    catalog: &Catalog,
    bound: &state::Bound,
    line: &Line,
) -> Result<bool> {
    if !matches!(
        (line.edge_type.as_str(), line.end),
        (LINK_EDGE, End::From) | (ATTACHMENT_EDGE, End::To)
    ) {
        return Ok(false);
    }
    let Some(item) = crate::store::item_by_id(tx, &bound.item_id)? else {
        return Ok(true);
    };
    let body = item
        .properties
        .get(fields::body_field(catalog, &item.r#type))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let embeds = render::embedded_items(tx, &item, &bound.path, body, catalog)?;
    if line.edge_type == LINK_EDGE {
        if embeds.contains(&line.other) {
            return Ok(true);
        }
        let names = Names::load(tx, catalog, &BoundFiles)?;
        return Ok(lines::body_links(tx, &item, body, catalog, &names)?.contains(&line.other));
    }
    if !embeds.contains(&line.other) {
        return Ok(false);
    }
    let Some(settings) = settings(tx, catalog)? else {
        return Ok(true);
    };
    // A pull decides a folder narrowed beneath a file from that file on disk, which the clear cannot read: keep the mark.
    if settings.pending_beneath().is_some() {
        return Ok(true);
    }
    let held =
        crate::folder_settings::held_among(tx, &settings, std::slice::from_ref(&line.other))?;
    Ok(!held.contains(&line.other))
}

// The folder's settings as `Folder::settings` reads them; `None` where a pull could not read them either.
fn settings(tx: &Connection, catalog: &Catalog) -> Result<Option<Settings>> {
    let Some(folder) = crate::store::meta_get(tx, settings_file::META_FOLDER)? else {
        return Ok(None);
    };
    let Some(item) = crate::store::item_by_id(tx, &folder)? else {
        return Ok(None);
    };
    Ok(Settings::of(&item)
        .and_then(|settings| settings.check_types(catalog).map(|()| settings))
        .ok())
}
