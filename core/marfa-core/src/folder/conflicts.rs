use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use marfa_rules::body::Typed;
use rusqlite::Connection;
use serde::Serialize;

use super::bases::{Apart, Bases, Generation, How, InCopy, Mapped, Since, print_at};
use super::lines::{self, EdgeWork, Part};
use super::{
    BoundFiles, Catalog, CoreError, Flagged, Folder, Hold, Item, ItemState, Map, Resolver,
    ScanReport, Unsure, Value, basing, bytes_of, embeds, fields, landing, shown, state, title_of,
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
    /// Whether it was a left change, which `path` names by its item's ID.
    #[serde(skip)]
    pub left: bool,
}

#[derive(Clone)]
struct Conflicted {
    path: String,
    // The item the file is bound to: its own, or the conflicted copy the server refused to make.
    bound_to: String,
    item: String,
    // None for a file in no conflict, as one whose latest save was refused.
    why: Option<String>,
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

pub(super) fn refused_copy(row: &QueuedWrite) -> bool {
    row.kind == WriteKind::CreateItem && stands_off(row).is_some()
}

// What the item held at the version a refused edit names, as the refusal says.
fn ancestor(row: &QueuedWrite) -> Option<(i64, Map<String, Value>)> {
    let refusal: Value = serde_json::from_str(row.answer.as_deref()?).ok()?;
    let ancestor = &refusal["ancestor"];
    let held = ancestor["properties"].as_object()?;
    Some((ancestor["version"].as_i64()?, held.clone()))
}

// Whether a person can send the refused change again, or take it back. A hold that refused one sends it by itself.
fn resends(refused: &state::Refused) -> bool {
    use state::Change::{AddTag, Edit, RemoveTag, State};
    matches!(refused.change, Edit | AddTag(_) | RemoveTag(_) | State(_))
        && !super::held_by_removal(refused)
}

// Queues each refused tag and state again, and lets go of one the item has by now.
fn send_again(tx: &Connection, item: &Item, bound: &mut state::Bound) -> Result<()> {
    let (again, kept) = std::mem::take(&mut bound.writes.refused)
        .into_iter()
        .partition(|one| resends(one) && one.change != state::Change::Edit);
    bound.writes.refused = kept;
    let again: Vec<state::Refused> = again;
    for refused in again {
        let id = &item.id;
        let queued = match &refused.change {
            state::Change::AddTag(tag) if !item.tags.contains(tag) => {
                crate::write::add_tag_in(tx, id, tag)?
            }
            state::Change::RemoveTag(tag) if item.tags.contains(tag) => {
                crate::write::remove_tag_in(tx, id, tag)?
            }
            state::Change::State(state) if *state != item.state => {
                let kind = WriteKind::TransitionItem;
                crate::write::transition_in(tx, id, kind, *state, Some(item.state), "{}")?
            }
            _ => continue,
        };
        bound.writes.queued.push(state::Queued {
            id: queued.id,
            save: refused.save,
            line: None,
            default: false,
        });
    }
    Ok(())
}

fn outside_bin(tx: &Connection, id: &str) -> Result<Item> {
    basing::server_item(tx, id)?
        .filter(|item| item.version > 0 && item.state != ItemState::Trashed)
        .ok_or_else(|| {
            CoreError::Invalid("its item is in the bin or gone; restore the item first".into())
        })
}

// Why the latest save of a file whose item the server holds was refused, by the server or by this device.
pub(super) fn refused_save(conn: &Connection, bound: &state::Bound) -> Result<Option<String>> {
    let held = bound.held.as_ref().map(Hold::shown);
    let held = held.filter(|(flag, _)| *flag == "refused");
    let refused = || bound.writes.refused.iter().rev().find(|one| resends(one));
    let why = held.map(|(_, why)| why);
    let Some(why) = why.or_else(|| Some(refused()?.reason.clone())) else {
        return Ok(None);
    };
    let item = basing::server_item(conn, &bound.item_id)?;
    Ok(item.filter(|item| item.version > 0).map(|_| why))
}

struct LetGo {
    // The item's own, where the file was bound to a copy the server refused.
    bound: state::Bound,
    edits: Vec<QueuedWrite>,
    // The fields the edits change. None where no version is known to be the one the text was edited from.
    fields: Option<BTreeSet<String>>,
    // Another file here that is the item's, which a pull wrote once this one had left its path.
    beside: Option<String>,
}

// Takes the edits that hold the file's text back out of the queue and out of the file's binding, each read in the transaction that replaces it.
fn let_go(tx: &Connection, file: &Conflicted) -> Result<LetGo> {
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
    let every = refused_copy || file.why.is_none();
    let held_at = rows.iter().filter_map(ancestor).collect();
    // What a refused save changed is in no edit.
    let shows = bound.bases.latest().map(|latest| latest.apart.iter());
    let owed = shows.into_iter().flatten().filter(|(_, apart)| apart.owed);
    let mut fields: BTreeSet<String> = owed.map(|(field, _)| field.clone()).collect();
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
        if held || every || asked.iter().any(|field| fields.contains(field)) {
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
    let fields = (!refused_copy && !bound.unproven()).then_some(fields);
    let mut beside = None;
    if refused_copy {
        beside = state::bound_to_item(tx, &file.item)?.map(|own| own.path);
        Folder::unbind_item_at(tx, &file.path, &file.bound_to)?;
        bound = state::Bound {
            item_id: file.item.clone(),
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
    bound.held = None;
    let refused = |refused: &state::Refused| refused.change != state::Change::Edit;
    bound.writes.refused.retain(refused);
    Ok(LetGo {
        bound,
        edits,
        fields,
        beside,
    })
}

impl Folder {
    pub(super) fn settles(&self, text: &str, path: &str) -> String {
        let (dir, path) = (self.root.to_string_lossy(), watch::shell_word(path));
        let dir = watch::shell_word(&dir);
        format!("`marfa folders conflicts {dir} --use-{text}={path}`")
    }

    pub(super) fn in_conflict_said(&self, path: &str, why: &str) -> String {
        let dir = watch::shell_word(&self.root.to_string_lossy());
        format!(
            "{why}. The item keeps the other text, and this file holds yours. To take the item's text, run {}; Marfa keeps yours, and `marfa folders kept {dir}` lists it. To replace the item's text with yours, run {}",
            self.settles("item", path),
            self.settles("file", path),
        )
    }

    pub(super) fn refused_said(&self, bound: &state::Bound, why: &str) -> String {
        let path = &bound.path;
        let latest = bound.writes.refused.iter().rev().find(|one| resends(one));
        let here = bound.held.as_ref().is_some_and(Hold::local_refusal);
        let send = match !here && latest.is_some_and(|one| one.write.is_some()) {
            true => format!(" To send it as it is, run {}.", self.settles("file", path)),
            false => String::new(),
        };
        format!(
            "its latest save was refused: {}. Correct the file and push it again.{send} To take the item's text, run {}; Marfa keeps yours, and `marfa folders kept {}` lists it",
            why.trim_end_matches('.'),
            self.settles("item", path),
            watch::shell_word(&self.root.to_string_lossy()),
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
            // folder-files/delete-conflicted-save-restores: a deleted file shows no more links for its copy.
            let deleted = !self.is_file(self.root.join(&bound.path))
                && state::journaled_at(&*self.core.conn()?, &bound.path, &bound.item_id)?.is_some();
            let (Some(copy), true) = (copy, held && !deleted) else {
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
                unchanged: false,
                links: Vec::new(),
                front: Map::new(),
                had_links: bound.links,
                had_embeds: bound.embeds,
                had_unattached: bound.writes.unattached,
                had_lines: Vec::new(),
                had_front: None,
                held: String::new(),
                ask_again: BTreeSet::new(),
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
                    .filter_map(|embed| embeds::on_disk(&bound.path, embed, &files))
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
                    why: Some(why),
                };
                files.insert(bound.path, file);
            }
        };
        for row in crate::store::edits_in_conflict(&conn)? {
            let item = row.item_id.as_deref().unwrap_or_default();
            for bound in state::every_bound_to_item(&conn, item)? {
                // `left_changes` lists it.
                if state::gone_on_hold(&conn, &bound.path, item)? {
                    continue;
                }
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
        let flagged = |file: ConflictedFile| Flagged {
            path: file.path,
            flag: CONFLICT,
            reason: file.reason,
            item: Some(file.item),
            over_limit: false,
        };
        Ok(self.conflicts()?.into_iter().map(flagged).collect())
    }

    fn conflicts(&self) -> Result<Vec<ConflictedFile>> {
        let listed = |file: Conflicted| {
            Some(ConflictedFile {
                reason: self.in_conflict_said(&file.path, &file.why?),
                path: file.path,
                item: file.item,
            })
        };
        Ok(self.conflicted()?.into_iter().filter_map(listed).collect())
    }

    /// The files of the folder at `root` in conflict, in path order, read without asking a watch for the folder.
    pub fn conflicts_of(root: impl AsRef<Path>) -> Result<Vec<ConflictedFile>> {
        let folder = Folder::reading(root.as_ref())?;
        folder.refuse_if_gone()?;
        folder.conflicts()
    }

    /// Settles each file in conflict that `paths` name, as `held_named` reads them, with the text the person chose, and changes no other file. Either text also settles a file that a path names itself and whose latest save was refused, and the item's takes out a left change that its item's ID names, with a copy kept. What can't be settled is said.
    pub fn settle_conflicts(
        &self,
        paths: &[String],
        text: ConflictText,
    ) -> Result<ConflictsSettled> {
        self.refuse_if_gone()?;
        self.refuse_while_stopped()?;
        self.resume()?;
        // By the paths the person was shown, before a scan finds what moved.
        let known = self.conflicted()?;
        let known = paths.iter().map(|name| self.named(name, text, &known));
        let known = known.collect::<Result<Vec<_>>>()?;
        self.scan_for_moves()?;
        let unread = self.exchange()?;
        // A copy cut off while it is built again tells nothing of an item.
        crate::store::refuse_unless_usable(&*self.core.conn()?)?;
        let mut done = ConflictsSettled::default();
        let left = match text {
            ConflictText::Item => self.take_left_out(paths, unread.as_deref(), &mut done)?,
            ConflictText::File => Default::default(),
        };
        let mut chosen = BTreeMap::new();
        let conflicted = self.conflicted()?;
        for (name, mut files) in paths.iter().zip(known) {
            if files.is_empty() {
                files = self.named(name, text, &conflicted)?;
            }
            if files.is_empty() && !left.contains(name) {
                done.not_settled
                    .push(Unsure::why(name, "nothing there is in conflict"));
            }
            for file in files {
                let file = self.as_now(file, &conflicted)?;
                chosen.insert(file.path.clone(), file);
            }
        }
        let files = chosen.into_values().collect();
        match text {
            ConflictText::Item => self.take_items_text(files, unread.as_deref(), &mut done),
            ConflictText::File => self.send_files_text(files, unread, &mut done)?,
        }
        Ok(done)
    }

    fn named(
        &self,
        name: &str,
        text: ConflictText,
        conflicted: &[Conflicted],
    ) -> Result<Vec<Conflicted>> {
        let named = |file: &&Conflicted| super::held::names_held(name, &file.path);
        let mut files: Vec<Conflicted> = conflicted.iter().filter(named).cloned().collect();
        if files.is_empty() {
            let conn = self.core.conn()?;
            // To say that the item of one is in the bin.
            let binned = |bound: &state::Bound| {
                text == ConflictText::File && bound.writes.refused.iter().any(resends)
            };
            if let Some(bound) = state::bound_at(&conn, name)?
                && (binned(&bound) || refused_save(&conn, &bound)?.is_some())
            {
                files.push(Conflicted {
                    path: bound.path,
                    bound_to: bound.item_id.clone(),
                    item: bound.item_id,
                    why: None,
                });
            }
        }
        Ok(files)
    }

    fn as_now(&self, file: Conflicted, conflicted: &[Conflicted]) -> Result<Conflicted> {
        let same = conflicted.iter().filter(|now| now.item == file.item);
        if let Some(now) = same.min_by_key(|now| now.bound_to != file.bound_to) {
            return Ok(now.clone());
        }
        let bound = state::bound_to_item(&*self.core.conn()?, &file.item)?;
        Ok(Conflicted {
            path: bound.map_or(file.path, |bound| bound.path),
            bound_to: file.item.clone(),
            why: None,
            ..file
        })
    }

    // An edit sent before can't be withdrawn until it has its answer. Answers why the server couldn't be reached.
    fn exchange(&self) -> Result<Option<String>> {
        let exchanged = self.drain_rebuilding(&mut None).and_then(|drained| {
            if drained.report.unavailable.is_none() {
                self.catch_up()?;
            }
            Ok(drained.report.unavailable)
        });
        match exchanged {
            Err(error) if error.is_environmental() || matches!(error, CoreError::NoServer) => {
                Ok(Some(error.to_string()))
            }
            exchanged => exchanged,
        }
    }

    fn missing(&self, path: &str) -> CoreError {
        let dir = watch::shell_word(&self.root.to_string_lossy());
        CoreError::Invalid(format!(
            "no file is at {path}, and Marfa can't tell where it went, so it keeps your change; put the file back, or run `marfa folders push {dir}`. If you deleted it, `marfa folders held {dir}` settles it once its deletion is on hold"
        ))
    }

    fn take_items_text(
        &self,
        files: Vec<Conflicted>,
        unread: Option<&str>,
        done: &mut ConflictsSettled,
    ) {
        for file in files {
            let (kept, beside) = match self.keep_text(&file) {
                Ok(kept) => kept,
                Err(error) => {
                    done.leave(file.path, error);
                    continue;
                }
            };
            landing::crash_if_named(&self.root.join(&file.path), "crash-after-edits-let-go");
            let written = match beside {
                Some(_) => Ok(None),
                None => self.write_alone(&file.item, unread.is_none()),
            };
            let waits = written.unwrap_or_else(|error| {
                Some(format!("the next push writes the item's text ({error})"))
            });
            let stale = |why| {
                format!(
                    "the server can't be reached, so this is the text last read from it, and the next push brings any later one ({why})"
                )
            };
            done.settled.push(ConflictSettled {
                path: beside.unwrap_or(file.path),
                kept: Some(kept),
                waits: waits.or_else(|| unread.map(stale)),
                left: false,
            });
        }
    }

    // Takes the file away where the item has another here, whose path it answers beside the kept text's.
    fn keep_text(&self, file: &Conflicted) -> Result<(String, Option<String>)> {
        let (_, edge_types) = &self.edge_catalog()?;
        let Some(now) = self.read_now(&file.path, edge_types)? else {
            return Err(self.missing(&file.path));
        };
        let (dir, name) = file.path.rsplit_once('/').unwrap_or(("", &file.path));
        let settled = self.core.queueing(|tx| {
            let LetGo {
                mut bound, beside, ..
            } = let_go(tx, file)?;
            // The kept text frees the file: the folder can write over these bytes or remove them as its own.
            bound.written_hash = Some(now.hash.clone());
            bound.content_hash.clone_from(&now.hash);
            // An editor still open on this text saves over it: that save is judged by what the file shows now.
            let shown = || now.document().presentation();
            bound.presentation = bound
                .presentation
                .and_then(|_| now.unreadable.is_none().then(shown));
            bound.writes.misread = false;
            bound.writes.refused.retain(|refused| !resends(refused));
            if beside.is_none() {
                state::bind(tx, &bound)?;
            }
            // On disk before the edits are gone, and only once nothing can refuse to let them go: a stop here leaves a text too many, never none.
            let bytes = now.source.as_deref().unwrap_or_default();
            let kept = self.keep_bytes(tx, dir, name, bytes)?;
            landing::crash_if_named(&now.path, "crash-after-text-kept");
            Ok((kept, beside))
        })?;
        if settled.1.is_some() {
            let failed = |error: std::io::Error| CoreError::Io(error.to_string());
            let kept = |found: &[u8]| state::hash(found) == now.hash;
            let removed = self.remove_file(&*self.core.conn()?, &now.path, kept);
            removed.and_then(|_| self.flush_landed()).map_err(failed)?;
            self.settle_retained()?;
        }
        Ok(settled)
    }

    // Again where another change of the item, or a save the file held by then, put the file in conflict anew.
    fn send_files_text(
        &self,
        mut files: Vec<Conflicted>,
        mut unread: Option<String>,
        done: &mut ConflictsSettled,
    ) -> Result<()> {
        for more in [true, true, false] {
            let mut chosen = Vec::new();
            for file in files {
                let ready = match file.why {
                    Some(_) => self.stand_on_newest(&file),
                    None => self.stand_refused(&file),
                };
                match ready {
                    Err(error) => done.leave(file.path, error),
                    Ok(()) => chosen.push(file),
                }
            }
            files = Vec::new();
            if chosen.is_empty() {
                break;
            }
            self.scan_for_moves()?;
            if unread.is_none() {
                unread = self
                    .exchange()
                    .unwrap_or_else(|error| Some(error.to_string()));
            }
            let conflicted = self.conflicted()?;
            for file in chosen {
                let file = self.as_now(file, &conflicted)?;
                if more && file.why.is_some() {
                    files.push(file);
                    continue;
                }
                match self.sent(&file, unread.as_deref()) {
                    Ok(waits) => done.settled.push(ConflictSettled {
                        path: file.path,
                        kept: None,
                        waits,
                        left: false,
                    }),
                    Err(error) => done.leave(file.path, error),
                }
            }
        }
        Ok(())
    }

    // What a later push still does for the text the person chose, or why it isn't on its way.
    fn sent(&self, file: &Conflicted, unread: Option<&str>) -> Result<Option<String>> {
        if file.why.is_some() {
            return Err(CoreError::Invalid(
                "its item changed again each time Marfa sent the text; try again".into(),
            ));
        }
        let conn = self.core.conn()?;
        let bound = state::bound_at(&conn, &file.path)?
            .filter(|bound| bound.item_id == file.item)
            .ok_or_else(|| self.missing(&file.path))?;
        if let Some(why) = refused_save(&conn, &bound)? {
            return Err(CoreError::Invalid(self.refused_said(&bound, &why)));
        }
        if let Some(held) = bound.held.as_ref().filter(|held| held.unproven()) {
            return Err(CoreError::Invalid(held.shown().1));
        }
        let edits = |row: &QueuedWrite| row.kind == WriteKind::UpdateItem;
        let waits = bound.untaken()
            || crate::store::waiting_writes_for_item(&conn, &file.item)?
                .iter()
                .any(edits);
        let why = unread.map(|why| format!(" ({why})")).unwrap_or_default();
        Ok(waits.then(|| format!("the next push sends its text{why}")))
    }

    // Has the scan that follows send a refused save again. The refusal stays until the server answers.
    fn stand_refused(&self, file: &Conflicted) -> Result<()> {
        self.core.queueing(|tx| {
            let Some(mut bound) =
                state::bound_at(tx, &file.path)?.filter(|bound| bound.item_id == file.item)
            else {
                return Ok(());
            };
            let refused = bound.writes.refused.iter().any(resends);
            if !refused && refused_save(tx, &bound)?.is_none() {
                return Ok(());
            }
            if !self.is_file(self.root.join(&file.path)) {
                return Err(self.missing(&file.path));
            }
            let item = outside_bin(tx, &file.item)?;
            send_again(tx, &item, &mut bound)?;
            if refused_save(tx, &bound)?.is_some() {
                bound.content_hash = state::UNTAKEN.into();
            }
            state::bind(tx, &bound)
        })
    }

    // Records the item as it is now as what the file showed of each field in conflict, in the step that withdraws the edits: a scan then sends the file's text as an edit of that version, also after a stop here.
    fn stand_on_newest(&self, file: &Conflicted) -> Result<()> {
        let (catalog, edge_types) = &self.edge_catalog()?;
        let Some(now) = self.read_now(&file.path, edge_types)? else {
            return Err(self.missing(&file.path));
        };
        if let Some(why) = &now.unreadable {
            return Err(CoreError::Invalid(why.clone()));
        }
        let document = now.document();
        self.core.queueing(|tx| {
            let LetGo {
                mut bound,
                edits,
                fields,
                beside,
            } = let_go(tx, file)?;
            if let Some(own) = beside {
                let item = self.settles("item", &file.path);
                return Err(CoreError::Invalid(format!(
                    "its item has the file {own} here too; put your text in that one, then run {item} for this one"
                )));
            }
            let item = outside_bin(tx, &file.item)?;
            let print = print_at(tx, &item.id, item.version)?;
            let shows = || -> BTreeSet<String> {
                if bytes_of(&item, catalog).is_some() {
                    return BTreeSet::new();
                }
                let front = fields::read(&document.front, edge_types).unwrap_or_default();
                let mut fields: BTreeSet<_> =
                    front.properties.into_iter().map(|(field, _)| field).collect();
                fields.insert(fields::body_field(catalog, &item.r#type).into());
                fields
            };
            let bases = &mut bound.bases;
            let mapped = match now.line {
                Some(line) => bases.for_line(line),
                None => bases.for_no_line(),
            };
            let (read, fields) = match (mapped, fields) {
                (Mapped::Waiting, Some(fields)) => (None, fields),
                (Mapped::Identified(read), Some(fields)) => (Some(read.clone()), fields),
                (Mapped::Unknown, _) | (_, None) => {
                    bases.held.clear();
                    bases.twice.clear();
                    let read = Generation::written(item.version, print.clone(), now.line);
                    (Some(read), shows())
                }
            };
            // As the latest, since a scan judges what is owed with that one.
            if let Some(read) = read {
                let read = Generation {
                    how: How::Written,
                    read_back: true,
                    on: None,
                    ..read
                };
                bases.add_written(read, Since::Nothing);
            }
            let newest = Apart {
                version: item.version,
                fingerprint: print,
                held: None,
                owed: true,
                copy: None,
            };
            bases.owe(fields.into_iter().map(|field| (field, newest.clone())).collect());
            if bytes_of(&item, catalog).is_none() {
                bound
                    .presentation
                    .get_or_insert_with(|| document.presentation());
            }
            bound.content_hash = state::UNTAKEN.into();
            let asks = |key: &str| {
                edits
                    .iter()
                    .any(|edit| edit.kind == WriteKind::UpdateItem && edit.body[key].is_string())
            };
            shown::ask_again(tx, &item, now.line, asks)?;
            send_again(tx, &item, &mut bound)?;
            state::bind(tx, &bound)
        })?;
        landing::crash_if_named(&now.path, "crash-after-edits-let-go");
        Ok(())
    }
}

impl ConflictsSettled {
    pub(super) fn leave(&mut self, path: String, error: CoreError) {
        let why = match error {
            CoreError::Invalid(why) => why,
            error => error.to_string(),
        };
        self.not_settled.push(Unsure::why(path, why));
    }
}
