use std::collections::BTreeMap;

use marfa_rules::body::Typed;

use super::bases::InCopy;
use super::lines::{self, EdgeWork, Part};
use super::{
    BoundFiles, Catalog, Flagged, Folder, Map, Resolver, ScanReport, embeds, fields, state,
    title_of, watch,
};
use crate::Result;
use crate::model::{BlockedReason, QueuedWrite, WriteKind};

/// The flag of a file whose edit is held because its item changed elsewhere too and Marfa can't keep both.
pub const CONFLICT: &str = "conflict";

/// The flag of a file whose text a conflicted copy holds, until a pull writes the item's text into the file.
pub const COPIED: &str = "copied";

/// The flag of a file whose text no conflicted copy holds any more, since the one that did is in the bin or purged.
pub const UNCOPIED: &str = "uncopied";

pub(super) const UNCOPIED_LEFT: &str = "the conflicted copy that held your text is in the bin or purged, so outside the bin it is only here, and the next scan sends it to a new one";

// Whether a conflicted copy is in the bin or purged. One the store has never read stands as the answer that named it said.
fn lost(conn: &rusqlite::Connection, copy: &InCopy) -> Result<bool> {
    Ok(crate::store::item_by_id(conn, &copy.item)?.is_none()
        && (copy.lost
            || crate::store::in_bin(conn, &copy.item)?
            || crate::store::purged(conn, &copy.item)?))
}

// Whether the file shows text that only a lost conflicted copy held.
pub(super) fn uncopied(conn: &rusqlite::Connection, bound: &state::Bound) -> Result<bool> {
    for copy in bound.bases.copies() {
        if lost(conn, copy)? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn in_conflict(row: &QueuedWrite) -> bool {
    row.kind == WriteKind::UpdateItem
        && row.blocked_reason() == Some(BlockedReason::ConflictUnresolved)
}

impl Folder {
    // `held` are the file's edits held for the conflict, oldest first.
    pub(super) fn in_conflict_said(&self, held: &[String]) -> String {
        let dir = watch::shell_word(&self.root.to_string_lossy());
        let store = watch::shell_word(
            &self
                .root
                .join(super::STATE_DIR)
                .join("core.sqlite")
                .to_string_lossy(),
        );
        let first = held.first().map_or("", String::as_str);
        let again = match held.get(1..) {
            Some(rest) if !rest.is_empty() => format!(" and again for {}", rest.join(", ")),
            _ => String::new(),
        };
        format!(
            "its item changed somewhere else too, and Marfa can't keep both texts. The item keeps the other text, and this file holds yours. To settle it, copy your text to another place, then run `marfa folders pause {dir}`, then `marfa device --db {store} withdraw {first}`{again}, then `marfa folders resume {dir}`, then `marfa folders push {dir}`. The file then holds the item's text, and you can add yours to it"
        )
    }

    // The flag of a file whose text went to a conflicted copy, and its words.
    pub(super) fn copied_said(
        &self,
        conn: &rusqlite::Connection,
        bound: &state::Bound,
    ) -> Result<Option<(&'static str, String)>> {
        if bound.bases.copies().next().is_none() {
            return Ok(None);
        }
        let push = format!(
            "`marfa folders push {}`",
            watch::shell_word(&self.root.to_string_lossy())
        );
        const REST: &str = "writes the item's text to this file and the copy's text to a file beside it. It also writes every other change the server holds into this directory";
        Ok(Some(if uncopied(conn, bound)? {
            (
                UNCOPIED,
                format!(
                    "its item changed somewhere else too, and the conflicted copy that held your text is in the bin or purged, so outside the bin your text is only in this file. {push} sends your text to a new conflicted copy, then {REST}"
                ),
            )
        } else {
            (
                COPIED,
                format!(
                    "its item changed somewhere else too, so a conflicted copy keeps your text and what you save of it here. {push} {REST}"
                ),
            )
        }))
    }

    pub(super) fn copied_flags(&self) -> Result<Vec<Flagged>> {
        let conn = self.core.conn()?;
        let mut flagged = Vec::new();
        for bound in state::records_in_copies(&conn)?
            .into_iter()
            .map(|record| record.bound)
        {
            if let Some((flag, reason)) = self.copied_said(&conn, &bound)? {
                flagged.push(Flagged {
                    path: bound.path,
                    flag,
                    reason,
                    item: Some(bound.item_id),
                    over_limit: false,
                });
            }
        }
        Ok(flagged)
    }

    /// The conflicted copy that holds the body the file at `path` shows.
    pub(super) fn copy_with_body(&self, path: &str, catalog: &Catalog) -> Result<Option<String>> {
        let conn = self.core.conn()?;
        let Some(bound) = state::bound_at(&conn, path)? else {
            return Ok(None);
        };
        if bound.bases.copies().next().is_none() {
            return Ok(None);
        }
        let Some(item) = crate::store::item_by_id(&conn, &bound.item_id)? else {
            return Ok(None);
        };
        let body = fields::body_field(catalog, &item.r#type);
        Ok(bound
            .bases
            .latest()
            .and_then(|latest| Some(latest.apart.get(body)?.copy.as_ref()?.item.clone())))
    }

    /// folder-documents/version-copy-links: brings the edges of each conflicted copy that took a document's body to the links and embeds the document shows. Answers whether it queued any.
    pub(super) fn link_copies(&self, flagged: &mut Vec<Flagged>) -> Result<bool> {
        let (due, files, now) = {
            let conn = self.core.conn()?;
            let due = state::bound_links_due(&conn)?;
            if due.is_empty() {
                return Ok(false);
            }
            let paths: Vec<String> = state::bound_paths(&conn)?
                .into_iter()
                .map(|(path, _)| path)
                .collect();
            (due, embeds::Files::of(&paths), state::copy_moment(&conn)?)
        };
        let (catalog, edge_types) = &self.edge_catalog()?;
        let mut resolver = Resolver::new(&self.core, catalog, &BoundFiles, &crate::NEVER_STOPPED);
        let mut any = false;
        for bound in due {
            let copy = self.copy_with_body(&bound.path, catalog)?;
            if let Some(copy) = &copy
                && crate::store::restored::conflicted_copy_unread(&*self.core.conn()?, Some(copy))?
            {
                continue;
            }
            let held = match &copy {
                Some(copy) => self.core.get(copy)?.is_some(),
                None => false,
            };
            let (Some(copy), true) = (copy, held) else {
                let conn = self.core.conn()?;
                let mut bound = bound;
                bound.writes.links_due = None;
                state::bind(&conn, &bound)?;
                continue;
            };
            // Bytes the binding does not record are the next scan's to read.
            let Some(file) = self
                .read_now(&bound.path, edge_types)?
                .filter(|file| file.unreadable.is_none() && file.hash == bound.content_hash)
            else {
                continue;
            };
            let own = title_of(&bound.path);
            let mut pending = EdgeWork {
                part: Part::Known,
                path: bound.path.clone(),
                item_id: copy,
                links: Vec::new(),
                front: Map::new(),
                had_links: bound.links,
                had_embeds: bound.embeds,
                had_unattached: bound.writes.unattached,
                had_lines: Vec::new(),
                shown: lines::Shown::new_file(),
                names_original: false,
                embeds: Vec::new(),
                refused_lookups: bound.writes.refused_lookups,
            };
            let mut queued = Vec::new();
            let mut link = |pending: &mut EdgeWork, body: &str| {
                pending.links = marfa_rules::body::links(body);
                // A document's link to itself makes no edge.
                pending.links.retain(|raw| {
                    let name = Typed::new(raw).name;
                    name != bound.item_id && !marfa_rules::names::same(&name, &own)
                });
                pending.embeds = marfa_rules::body::embeds(body)
                    .iter()
                    .filter_map(|embed| {
                        let target = embeds::on_disk(&bound.path, embed, &files)?;
                        Some((embed.raw().to_string(), target))
                    })
                    .collect();
                self.queue_edges(
                    pending,
                    edge_types,
                    catalog,
                    &mut resolver,
                    &mut queued,
                    None,
                )
            };
            let before = bound.writes.links_due.unwrap_or_default();
            if !before.is_empty()
                && let Ok(outcome) = link(&mut pending, &before)
            {
                pending.had_links = outcome.links;
                pending.had_embeds = outcome.embedded;
                pending.had_unattached = outcome.unattached;
            }
            pending.part = Part::Body;
            let judged = link(&mut pending, &file.document().body);
            if let Err(error) = &judged
                && error.is_copy_wide()
            {
                return judged.map(|_| any);
            }
            any |= !queued.is_empty();
            // The copy's own file records them, once it has one.
            let mut report = ScanReport::default();
            self.record_edges(&pending, judged, Vec::new(), &now, &mut report)?;
            flagged.append(&mut report.flagged);
        }
        Ok(any)
    }

    /// Notes each conflicted copy that is lost, and with `resend` has this scan send what it held again (`folder-documents/version-copy-lost`).
    pub(super) fn look_at_copies(&self, resend: bool) -> Result<()> {
        let conn = self.core.conn()?;
        for mut record in state::records_in_copies(&conn)? {
            let was = record.bound.bases.clone();
            let bases = &mut record.bound.bases;
            for copy in bases.copies_mut() {
                copy.lost = lost(&conn, copy)?;
            }
            if resend && bases.copies().any(|copy| copy.lost) {
                bases.owe_lost();
                record.bound.content_hash = state::UNTAKEN.into();
            }
            if record.bound.bases != was {
                record.keep(&conn)?;
            }
        }
        Ok(())
    }

    pub(super) fn conflict_flags(&self) -> Result<Vec<Flagged>> {
        let conn = self.core.conn()?;
        let mut held: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for row in crate::store::edits_in_conflict(&conn)? {
            if let Some(item) = row.item_id {
                held.entry(item).or_default().push(row.id);
            }
        }
        let mut flagged = Vec::new();
        for (item, held) in held {
            for bound in state::every_bound_to_item(&conn, &item)? {
                flagged.push(Flagged {
                    path: bound.path,
                    flag: CONFLICT,
                    reason: self.in_conflict_said(&held),
                    item: Some(item.clone()),
                    over_limit: false,
                });
            }
        }
        flagged.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(flagged)
    }
}
