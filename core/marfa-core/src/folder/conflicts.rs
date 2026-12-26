use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use marfa_rules::body::Typed;
use rusqlite::Connection;
use serde::Serialize;

use super::bases::{Apart, Bases, Generation, InCopy, Since, print_at};
use super::edge_types::EdgeTypes;
use super::lines::{self, EdgeWork, Part};
use super::{
    BoundFiles, Catalog, CoreError, Edit, Flagged, Folder, ItemState, Map, Resolver, ScanReport,
    Scanned, Unsure, Value, basing, bytes_of, embeds, fields, joined, landing, state, title_of,
    watch,
};
use crate::Result;
use crate::model::{BlockedReason, QueuedWrite, Verdict, WriteKind};

/// The flag of a file whose text waits because its item holds another and Marfa can't keep both.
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

/// A file that holds the person's text while its item holds another, where Marfa can't keep both.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConflictedFile {
    pub path: String,
    pub item: String,
    pub reason: String,
}

/// Which text settles a file in conflict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictText {
    /// The item's, written to the file once the file's own text is kept.
    Item,
    /// The file's, sent to the item as a change of what it holds now.
    File,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ConflictsSettled {
    pub settled: Vec<ConflictSettled>,
    /// Named files left in conflict or never in it, each with why.
    pub not_settled: Vec<Unsure>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConflictSettled {
    pub path: String,
    /// The path that holds the file's own text, where the item's took its place.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kept: Option<String>,
    /// What a later push still does for the file, and why.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waits: Option<String>,
}

struct Conflicted {
    path: String,
    // The item the file is bound to: its own, or the conflicted copy the server refused to make.
    bound_to: String,
    item: String,
    why: String,
}

// Why a waiting write keeps the person's text from its item until they choose.
pub(super) fn stands_off(row: &QueuedWrite) -> Option<String> {
    match (row.kind, row.blocked_reason()?) {
        (WriteKind::UpdateItem, BlockedReason::ConflictUnresolved) => {
            Some("its item changed somewhere else too, and Marfa can't keep both texts".into())
        }
        (WriteKind::CreateItem, BlockedReason::ServerRestored)
            if row.body.get("conflicted_copy_of").is_some() =>
        {
            let answer: Value = row
                .answer
                .as_deref()
                .and_then(|answer| serde_json::from_str(answer).ok())
                .unwrap_or_default();
            let said = answer["error"]["message"].as_str();
            let said = said.map(|said| format!(" ({said})")).unwrap_or_default();
            Some(format!(
                "Marfa can't tell which version of its item you edited, and the server refused to keep your text as a conflicted copy{said}"
            ))
        }
        _ => None,
    }
}

// What the item held at the version a refused edit names, as the refusal says.
fn ancestor(row: &QueuedWrite) -> Option<(i64, Map<String, Value>)> {
    let refusal: Value = serde_json::from_str(row.answer.as_deref()?).ok()?;
    let ancestor = &refusal["ancestor"];
    let held = ancestor["properties"].as_object()?;
    Some((ancestor["version"].as_i64()?, held.clone()))
}

// Takes the edits that carry the text in conflict out of the queue and out of the file's binding, each read in the transaction that replaces it. Answers the binding, now the item's own where the file was bound to a copy the server refused, the edits, oldest first, and the fields they change.
fn let_go(
    tx: &Connection,
    file: &Conflicted,
) -> Result<(state::Bound, Vec<QueuedWrite>, BTreeSet<String>)> {
    let mut bound = state::bound_at(tx, &file.path)?
        .filter(|bound| bound.item_id == file.bound_to)
        .ok_or_else(|| CoreError::Invalid("the file changed meanwhile; try again".into()))?;
    let queued: Vec<String> = bound.writes.queued.iter().map(|q| q.id.clone()).collect();
    let mut rows = crate::store::waiting_writes_for_item(tx, &file.bound_to)?;
    rows.extend(crate::store::queued_writes_named(tx, &queued)?);
    // The held ones first, which say what fields are in conflict.
    rows.sort_by_key(|row| (stands_off(row).is_none(), row.seq));
    rows.dedup_by_key(|row| row.seq);
    let refused_copy = file.bound_to != file.item;
    let held_at = rows.iter().filter_map(ancestor).collect();
    let mut fields = BTreeSet::new();
    let mut edits = Vec::new();
    for row in rows {
        let held = stands_off(&row).is_some();
        let later = row.kind == WriteKind::UpdateItem
            && queued.contains(&row.id)
            && matches!(row.verdict, None | Some(Verdict::Blocked | Verdict::Dead));
        if !held && !later {
            continue;
        }
        let asked = basing::asked(tx, &row, &held_at)?;
        if held || refused_copy || asked.iter().any(|field| fields.contains(field)) {
            fields.extend(asked);
            edits.push(row);
        }
    }
    edits.sort_by_key(|row| row.seq);
    for row in edits.iter().rev() {
        if row.verdict.is_none() && crate::store::last_sent_seq(tx, &row.id)?.is_some() {
            return Err(CoreError::Invalid(
                "the server has not answered an earlier save of it; push, then try again".into(),
            ));
        }
        let waiting = match row.kind {
            WriteKind::CreateItem => crate::store::held_for(tx, &row.id)?,
            _ => Vec::new(),
        };
        crate::store::stop_waiting_on(tx, &row.id)?;
        crate::store::withdraw(tx, row, &waiting)?;
        crate::store::refollow(tx, row.item_id.as_deref().unwrap_or_default(), &row.id)?;
        bound.bases.remove_sent(&row.id);
        bound.writes.queued.retain(|queued| queued.id != row.id);
    }
    crate::row_writes::flush(tx)?;
    if refused_copy {
        Folder::unbind_item_at(tx, &file.path, &file.bound_to)?;
        bound = state::Bound {
            item_id: file.item.clone(),
            held: None,
            written_hash: None,
            links: Vec::new(),
            embeds: Vec::new(),
            lines: Vec::new(),
            edit_line: None,
            writes: state::Writes::default(),
            bases: Bases::fresh(),
            ..bound
        };
    }
    Ok((bound, edits, fields))
}

impl Folder {
    pub(super) fn in_conflict_said(&self, path: &str, why: &str) -> String {
        let dir = watch::shell_word(&self.root.to_string_lossy());
        let path = watch::shell_word(path);
        format!(
            "{why}. The item keeps the other text, and this file holds yours. To take the item's text, run `marfa folders conflicts {dir} --use-item {path}`; Marfa keeps yours, and `marfa folders kept {dir}` lists it. To replace the item's text with yours, run `marfa folders conflicts {dir} --use-file {path}`"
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

    fn conflicted(&self) -> Result<Vec<Conflicted>> {
        let conn = self.core.conn()?;
        let mut files = BTreeMap::new();
        let mut add = |bound: state::Bound, row: &QueuedWrite| {
            if let Some(why) = stands_off(row) {
                let refused_copy = row.kind == WriteKind::CreateItem;
                let original = bound.bases.copy_of.filter(|_| refused_copy);
                let file = Conflicted {
                    path: bound.path.clone(),
                    item: original.unwrap_or_else(|| bound.item_id.clone()),
                    bound_to: bound.item_id,
                    why,
                };
                files.insert(bound.path, file);
            }
        };
        for row in crate::store::edits_in_conflict(&conn)? {
            let item = row.item_id.as_deref().unwrap_or_default();
            for bound in state::every_bound_to_item(&conn, item)? {
                add(bound, &row);
            }
        }
        for bound in state::bound_to_copies(&conn)? {
            for row in crate::store::waiting_writes_for_item(&conn, &bound.item_id)? {
                add(bound.clone(), &row);
            }
        }
        Ok(files.into_values().collect())
    }

    pub(super) fn conflict_flags(&self) -> Result<Vec<Flagged>> {
        let flagged = |file: Conflicted| Flagged {
            reason: self.in_conflict_said(&file.path, &file.why),
            path: file.path,
            flag: CONFLICT,
            item: Some(file.item),
            over_limit: false,
        };
        Ok(self.conflicted()?.into_iter().map(flagged).collect())
    }

    /// The files of the folder at `root` in conflict, in path order, read without asking a watch for the folder.
    pub fn conflicts_of(root: impl AsRef<Path>) -> Result<Vec<ConflictedFile>> {
        let folder = Folder::reading(root.as_ref())?;
        folder.refuse_if_gone()?;
        let listed = |file: Conflicted| ConflictedFile {
            reason: folder.in_conflict_said(&file.path, &file.why),
            path: file.path,
            item: file.item,
        };
        Ok(folder.conflicted()?.into_iter().map(listed).collect())
    }

    /// Settles each file in conflict that `paths` name, as `held_named` reads them, with the text the person chose, and changes no other file. A file that can't be settled keeps its edits, and is said.
    pub fn settle_conflicts(
        &self,
        paths: &[String],
        text: ConflictText,
    ) -> Result<ConflictsSettled> {
        self.refuse_if_gone()?;
        self.refuse_while_stopped()?;
        let mut done = ConflictsSettled::default();
        // Before anything is sent: judging a held file lets go of one that is not where it was.
        let files = self.conflicts_named(paths, &mut done.not_settled)?;
        // What waits is sent, as a push does: an edit sent before can't be withdrawn until it has its answer.
        let unread = match self.drain().and_then(|_| self.catch_up()) {
            Ok(_) | Err(CoreError::NoServer) => None,
            Err(error) if error.is_environmental() => Some(error),
            Err(error) => return Err(error),
        };
        for file in files {
            let path = file.path.clone();
            let settled = match text {
                ConflictText::Item => self.take_items_text(&file, unread.as_ref()),
                ConflictText::File => self.send_files_text(file),
            };
            match settled {
                Ok(settled) => done.settled.push(settled),
                Err(CoreError::Invalid(why)) => done.not_settled.push(Unsure::why(path, why)),
                Err(error) => {
                    let why = error.to_string();
                    done.not_settled.push(Unsure::why(path, why));
                }
            }
        }
        Ok(done)
    }

    // The files in conflict that `paths` name. One that is not where it was is looked for by a scan, which writes no file and lets no item go.
    fn conflicts_named(
        &self,
        paths: &[String],
        not_settled: &mut Vec<Unsure>,
    ) -> Result<Vec<Conflicted>> {
        let held = |name: &str, file: &Conflicted| super::held::names_held(name, &file.path);
        let named = |files: &[Conflicted]| -> BTreeSet<String> {
            let named = |file: &&Conflicted| paths.iter().any(|name| held(name, file));
            let files = files.iter().filter(named);
            files.map(|file| file.bound_to.clone()).collect()
        };
        let mut files = self.conflicted()?;
        let mut items = named(&files);
        let mut unknown = paths.to_vec();
        unknown.retain(|name| !files.iter().any(|file| held(name, file)));
        let moved = |file: &Conflicted| {
            items.contains(&file.bound_to) && !self.exists(self.root.join(&file.path))
        };
        if !unknown.is_empty() || files.iter().any(moved) {
            self.scan_for_moves()?;
            files = self.conflicted()?;
            items.extend(named(&files));
            unknown.retain(|name| !files.iter().any(|file| held(name, file)));
            let not = |name| Unsure::why(name, "it isn't in conflict");
            not_settled.extend(unknown.into_iter().map(not));
        }
        files.retain(|file| items.contains(&file.bound_to));
        Ok(files)
    }

    fn missing(&self, path: &str) -> CoreError {
        let dir = watch::shell_word(&self.root.to_string_lossy());
        CoreError::Invalid(format!(
            "no file is at {path}, and Marfa can't tell where it went, so it keeps your change; put the file back, or run `marfa folders push {dir}` first"
        ))
    }

    fn take_items_text(
        &self,
        file: &Conflicted,
        unread: Option<&CoreError>,
    ) -> Result<ConflictSettled> {
        let path = self.root.join(&file.path);
        let (_, edge_types) = &self.edge_catalog()?;
        let Some(now) = self.read_now(&file.path, edge_types)? else {
            return Err(self.missing(&file.path));
        };
        // On disk and listed before the edits go: a stop between leaves one text too many, never none.
        let kept = self.keep_text(&file.path, now.source.as_deref().unwrap_or_default())?;
        landing::crash_if_named(&path, "crash-after-text-kept");
        self.core.queueing(|tx| {
            let (mut bound, ..) = let_go(tx, file)?;
            // The kept text frees the file: the folder can write over these bytes or remove them as its own.
            bound.written_hash = Some(now.hash.clone());
            bound.content_hash.clone_from(&now.hash);
            // An editor still open on this text saves over it: that save is judged by what the file shows now.
            let shown = || now.document().presentation();
            bound.presentation = bound
                .presentation
                .and_then(|_| now.unreadable.is_none().then(shown));
            bound.held = None;
            bound.writes.misread = false;
            bound
                .writes
                .refused
                .retain(|refused| refused.change != state::Change::Edit);
            state::bind(tx, &bound)
        })?;
        landing::crash_if_named(&path, "crash-after-edits-let-go");
        let waits = self.write_alone(&file.item).unwrap_or_else(|error| {
            Some(format!("the next push writes the item's text ({error})"))
        });
        let stale = |error| {
            format!(
                "the server can't be reached, so this is the text last read from it, and the next push brings any later one ({error})"
            )
        };
        Ok(ConflictSettled {
            path: file.path.clone(),
            kept: Some(kept),
            waits: waits.or_else(|| unread.map(stale)),
        })
    }

    fn keep_text(&self, path: &str, bytes: &[u8]) -> Result<String> {
        let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
        let kept = self.place_dir(dir).and_then(|place| {
            let at = landing::identity(&place.metadata()?);
            Ok(state::Retained {
                dir: dir.into(),
                dir_at: at,
                aside: dir.into(),
                aside_at: at,
                retained: landing::keep_text(&place, name, bytes)?,
                base: None,
            })
        });
        let kept = kept.map_err(|error| CoreError::Io(error.to_string()))?;
        state::set_retained(&*self.core.conn()?, &kept)?;
        Ok(joined(dir, &kept.retained.kept))
    }

    // Again where a save the file held by then, or a change made elsewhere meanwhile, put it in conflict anew.
    fn send_files_text(&self, mut file: Conflicted) -> Result<ConflictSettled> {
        for _ in 0..3 {
            let sent = self.queue_files_text(&file)?;
            landing::crash_if_named(&self.root.join(&file.path), "crash-after-text-queued");
            let failed = match self.drain() {
                Ok(drained) => drained.report.unavailable,
                Err(error) => Some(error.to_string()),
            };
            let mut files = self.conflicted()?.into_iter();
            if let Some(again) = files.find(|again| again.path == file.path) {
                file = again;
                continue;
            }
            let rows = crate::store::queued_writes_named(&*self.core.conn()?, &sent)?;
            if let Some(row) = rows
                .iter()
                .find(|row| row.verdict == Some(Verdict::Refused))
            {
                let why = row.reason.as_deref().unwrap_or_default();
                return Err(CoreError::Invalid(format!(
                    "the server refused its text ({why})"
                )));
            }
            let unsent = |row: &QueuedWrite| {
                matches!(row.verdict, None | Some(Verdict::Blocked | Verdict::Dead))
            };
            let why = failed.map(|why| format!(" ({why})")).unwrap_or_default();
            return Ok(ConflictSettled {
                path: file.path,
                kept: None,
                waits: rows
                    .iter()
                    .any(unsent)
                    .then(|| format!("the next push sends its text{why}")),
            });
        }
        Err(CoreError::Invalid(
            "its item changed again each time Marfa sent the text; try again".into(),
        ))
    }

    // Queues what the file holds of the fields in conflict on the item as it is now, in the transaction that withdraws the edits it stands for. Answers the edits queued.
    fn queue_files_text(&self, file: &Conflicted) -> Result<Vec<String>> {
        let (catalog, edge_types) = &self.edge_catalog()?;
        let Some(now) = self.read_now(&file.path, edge_types)? else {
            return Err(self.missing(&file.path));
        };
        if let Some(why) = &now.unreadable {
            return Err(CoreError::Invalid(why.clone()));
        }
        if file.bound_to == file.item {
            self.take_in(&now, &file.item, catalog, edge_types)?;
        }
        let document = now.document();
        let sent = self.core.queueing(|tx| {
            let (mut bound, rows, mut fields) = let_go(tx, file)?;
            let item = basing::server_item(tx, &file.item)?
                .filter(|item| item.state != ItemState::Trashed)
                .ok_or_else(|| {
                    CoreError::Invalid(
                        "its item is in the bin or gone; restore the item first".into(),
                    )
                })?;
            let print = print_at(tx, &item.id, item.version)?;
            let newest = Apart {
                version: item.version,
                fingerprint: print.clone(),
                held: None,
                owed: true,
                copy: None,
            };
            let bytes = bytes_of(&item, catalog).is_some();
            let mut shows: Map<String, Value>;
            if bytes {
                let sent = |row: &QueuedWrite| row.body["properties"].as_object().cloned();
                shows = rows.iter().filter_map(sent).flatten().collect();
            } else {
                shows = fields::read(&document.front, edge_types)
                    .unwrap_or_default()
                    .properties;
                let body = fields::body_field(catalog, &item.r#type);
                shows.insert(body.into(), document.body.clone().into());
                bound
                    .presentation
                    .get_or_insert_with(|| document.presentation());
            }
            if let Some(title) = &bound.writes.deferred_title
                && shows.get(&title.field) == Some(&title.shown)
            {
                shows.remove(&title.field);
            }
            if file.bound_to != file.item || bound.unproven() {
                // No version is known to be the one the text was edited from.
                fields = shows.keys().cloned().collect();
                let read = Generation::written(item.version, print.clone(), now.line);
                bound.bases.add_written(read, Since::Nothing);
                bound.held = None;
                bound.content_hash = state::UNTAKEN.into();
            }
            let owed = |field| (field, newest.clone());
            bound.bases.owe(fields.into_iter().map(owed).collect());
            let save = basing::Save {
                bound: &bound,
                path: &file.path,
                item: &item,
                now: &shows,
                line: now.line,
                retitled: None,
            };
            let edited = || rows.iter().filter(|row| row.kind == WriteKind::UpdateItem);
            let own = |key: &str| edited().rev().find_map(|row| row.body[key].as_str());
            let mut beside = Edit {
                r#type: own("type").map(str::to_string),
                tier: crate::model::Tier::parse_wire(own("tier"))?,
                occurred_at: own("occurred_at").map(str::to_string),
                ..Edit::default()
            };
            let changed = basing::changed(tx, &save, (catalog, edge_types))?.filter(|_| !bytes);
            let mut left = BTreeMap::new();
            let mut edits = match changed {
                Some(changed) => {
                    left.clone_from(&changed.left);
                    let moves = ["type", "tier", "occurred_at"].map(own) != [None; 3];
                    changed.edits(&item, print.as_deref(), moves)
                }
                None => vec![basing::Edited {
                    base: (item.version, print),
                    copy: None,
                    properties: shows,
                    clears: Vec::new(),
                    read: None,
                    apart: BTreeMap::new(),
                }],
            };
            // What the file changed of a conflicted copy is an edit of its own already.
            edits.retain(|edited| edited.copy.is_none());
            if edits.is_empty() {
                bound.bases.set_apart(left);
            }
            let uploads: Vec<String> = rows.iter().flat_map(|row| row.depends_on.clone()).collect();
            let uploads = crate::store::queued_writes_named(tx, &uploads)?;
            let uploads: Vec<String> = uploads.into_iter().map(|upload| upload.id).collect();
            let withheld = crate::store::fingerprints_withheld(tx)?;
            bound.writes.save += 1;
            let mut sent = Vec::new();
            for edited in edits {
                let (version, print) = edited.base;
                let edit = Edit {
                    properties: edited.properties,
                    clear_properties: edited.clears,
                    base_version: Some(version),
                    ..std::mem::take(&mut beside)
                };
                let based = crate::Based::AsRead;
                let row =
                    crate::write::queue_update(tx, catalog, &item.id, &edit, &uploads, based)?;
                let print = print.as_deref().filter(|_| !withheld);
                crate::store::set_base_fingerprint(tx, &row.id, print)?;
                if let Some(read) = edited.read {
                    let read = serde_json::json!({ "properties": read });
                    crate::store::record_read(tx, &row.id, &read)?;
                }
                let on = bound.bases.base_of(Some(version));
                let edit = Generation {
                    bytes: Some(now.hash.clone()),
                    read_back: true,
                    apart: edited.apart,
                    ..Generation::sent(&row.id, version, now.line, false)
                };
                bound.bases.add_sent(edit, on);
                bound.writes.queued.push(state::Queued {
                    id: row.id.clone(),
                    save: bound.writes.save,
                    line: Some(now.line.unwrap_or(0)),
                    default: false,
                });
                sent.push(row.id);
            }
            state::bind(tx, &bound)?;
            Ok(sent)
        })?;
        self.take_in(&now, &file.item, catalog, edge_types)?;
        Ok(sent)
    }

    // Queues what a scan of this file alone would.
    fn take_in(
        &self,
        file: &Scanned,
        item: &str,
        catalog: &Catalog,
        edge_types: &EdgeTypes,
    ) -> Result<()> {
        let bound = state::bound_at(&*self.core.conn()?, &file.key)?;
        if bound.as_ref().is_none_or(|bound| bound.took(&file.hash)) {
            return Ok(());
        }
        // The next scan flags what it can't take.
        let (work, flagged) = (&mut Vec::new(), &mut Vec::new());
        self.queue_update(
            item,
            bound.as_ref(),
            file,
            None,
            catalog,
            edge_types,
            work,
            flagged,
        )?;
        self.queue_judged_edges(file, item, catalog, edge_types, flagged)?;
        Ok(())
    }
}
