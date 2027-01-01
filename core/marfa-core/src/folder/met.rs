use rusqlite::Connection;
use serde_json::Value;

use super::lines::{self, BoundFiles};
use super::state::{self, Change, Line};
use super::{ATTACHMENT_EDGE, Folder, LINK_EDGE, Settings, fields, render, settings_file};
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
        for mut record in state::records_of(tx, item)? {
            let path = record.written_at().to_string();
            let bound = &mut record.bound;
            let mut met = false;
            let mut kept = Vec::with_capacity(bound.writes.refused.len());
            for refused in std::mem::take(&mut bound.writes.refused) {
                let stamped = matches!(&refused.change, Change::Edge { line: shown, shown: true } if *shown == line)
                    && refused
                        .after
                        .as_ref()
                        .is_some_and(|after| after.instance == instance && after.head < position);
                if stamped && !left_out_by_pull(tx, catalog, (item, &path), &line)? {
                    met = true;
                } else {
                    kept.push(refused);
                }
            }
            if met {
                bound.writes.refused = kept;
                record.keep_writes(tx)?;
            }
        }
    }
    Ok(())
}

impl Folder {
    /// folder-sync/refused-link-edge-met: read at a pull, as the edge can reach the copy before the refusal does.
    pub(super) fn settle_links_met(&self) -> Result<()> {
        let records = state::records_refused(&*self.core.conn()?)?;
        for mut record in records {
            let catalog = crate::catalog::load(&*self.core.conn()?)?;
            let path = record.written_at().to_string();
            let bound = &mut record.bound;
            let before = bound.writes.refused.len();
            for refused in std::mem::take(&mut bound.writes.refused) {
                let met = matches!(&refused.change, Change::Edge { line, shown: true }
                    if !bound.lines.contains(line)
                        && self.holds_edge(&bound.item_id, line)?
                        && left_out_by_pull(
                            &*self.core.conn()?,
                            &catalog,
                            (&bound.item_id, &path),
                            line,
                        )?);
                if !met {
                    bound.writes.refused.push(refused);
                }
            }
            if bound.writes.refused.len() < before {
                record.keep_writes(&*self.core.conn()?)?;
            }
        }
        Ok(())
    }
}

// Whether a pull now leaves the line out because the body shows it (`folder-documents/body-edge-not-repeated`),
// read as `Folder::render_with` reads it. Where a pull could not render the file, the mark stays.
fn left_out_by_pull(
    tx: &Connection,
    catalog: &Catalog,
    (item_id, path): (&str, &str),
    line: &Line,
) -> Result<bool> {
    if !matches!(
        (line.edge_type.as_str(), line.end),
        (LINK_EDGE, End::From) | (ATTACHMENT_EDGE, End::To)
    ) {
        return Ok(false);
    }
    let Some(item) = crate::store::item_by_id(tx, item_id)? else {
        return Ok(true);
    };
    let body = item
        .properties
        .get(fields::body_field(catalog, &item.r#type))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let embeds = render::embedded_items(tx, &item, path, body, catalog)?;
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
