use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::Path;

use serde::Serialize;

use super::edge_types::EdgeTypes;
use super::health::Found;
use super::{
    Flagged, Folder, ScanReport, bytes_of, captured_identities, carries_frontmatter, document,
    id_named, identity, is_document, named_by_its_file, near, near_limit, one_per_name, state,
    text_of,
};
use crate::Result;
use crate::model::{ItemState, QueuedWrite, Verdict, WriteKind};
use marfa_rules::catalog::Catalog;

/// The flag of a held file that the person keeps while its place cannot be read. No other flag says so of it.
pub(super) const LEFT_IN_PLACE: &str = "left_in_place";

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FileStatus {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item_id: Option<String>,
    /// `in_step`, `waiting`, `held`, `unmatched`, `unreached` or `outside`. `outside` is a file that is not bound and that the folder does not take: an empty file item, or a file the query holds no type for.
    pub status: &'static str,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub waits: Vec<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub flag: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// The entry of `directories` that holds the file, where its place cannot be read. One the person keeps has no entry there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub directory: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    /// Held as `Hold::OverLimit`: set from the hold's kind, never read back from the words.
    #[serde(skip)]
    pub over_limit: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct StatusReport {
    pub files: Vec<FileStatus>,
    /// The changes that no file here shows, each with why it stands and how to take it out.
    pub left: Vec<super::LeftChange>,
    pub paused: Paused,
    /// What waits for the person to confirm it. A removal that a confirm answered for and left paused is in `paused` alone.
    pub to_confirm: Vec<super::ToConfirm>,
    pub directories: Vec<Flagged>,
    /// What the last read of the folder said the first sync will do, where it waits to be confirmed; `plan` is empty until a read has.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_sync: Option<FirstSyncStatus>,
    /// The path of the file the folder's query narrows beneath while that file has no item to name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub beneath_waiting: Option<String>,
    /// Why `beneath_waiting` still names no item, as the last sync that tried to name it found.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub beneath_waiting_reason: Option<String>,
    /// The person paused the directory's sync. Read by `Folder::status_of` alone.
    pub sync_paused: bool,
    /// How many directories a watch last found it could not watch. Read by `Folder::status_of` alone.
    pub unwatched: u64,
    /// The last sync got no usable answer from the folder's server. Read by `Folder::status_of` alone.
    pub unavailable: bool,
    /// folder-documents/fingerprints-withheld-status: the server gives no fingerprints, so a restore on it is not told apart from the version a file was read from.
    pub fingerprints_withheld: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct FirstSyncStatus {
    pub plan: Option<super::FirstSync>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Paused {
    pub disk: usize,
    pub pull: usize,
    /// New files on the disk that the addition threshold holds back.
    pub additions: usize,
    /// New files on the disk that the query would not hold, in a folder whose
    /// `outside_query` is `hold`.
    pub outside_query: usize,
}

const WAITS: [&str; 11] = [
    "scan",
    "upload",
    "create",
    "edit",
    "tag",
    "state",
    "restore",
    "edge",
    "placement",
    "metadata",
    "delete",
];

impl FileStatus {
    fn new(path: &str, item_id: Option<&str>, status: &'static str) -> FileStatus {
        FileStatus {
            path: path.to_string(),
            item_id: item_id.map(str::to_string),
            status,
            waits: Vec::new(),
            flag: None,
            reason: None,
            directory: None,
            warning: None,
            over_limit: false,
        }
    }

    fn because(mut self, flag: &'static str, reason: impl Into<String>) -> FileStatus {
        self.flag = Some(flag);
        self.reason = Some(reason.into());
        self
    }

    fn unsure(mut self, unsure: &state::Unsure) -> FileStatus {
        self.directory = unsure.away.as_ref().map(|away| away.directory.clone());
        let kept = unsure.away.is_some() && unsure.said().is_none();
        self.because(if kept { LEFT_IN_PLACE } else { "unsure" }, &unsure.reason)
    }

    fn flagged(mut self, flagged: Flagged) -> FileStatus {
        self.over_limit = flagged.over_limit;
        self.because(flagged.flag, flagged.reason)
    }
}

// The files of a removal that waits, each with whether it waits for the person's answer.
fn waiting_removal(
    conn: &rusqlite::Connection,
    removal: state::Removal,
) -> Result<HashMap<String, bool>> {
    let unanswered: HashSet<String> = state::unanswered(conn, removal)?.into_iter().collect();
    let paused = state::paused(conn, removal)?.into_iter();
    Ok(paused
        .map(|path| {
            let asks = unanswered.contains(&path);
            (path, asks)
        })
        .collect())
}

impl Folder {
    fn refused_create(&self, item_id: &str) -> Result<Option<String>> {
        Ok(self
            .refused_creates(item_id, 1)?
            .into_iter()
            .next_back()
            .and_then(|row| row.reason))
    }

    pub(super) fn create_over_limit(&self, item_id: &str) -> Result<Option<super::Hold>> {
        Ok(self
            .refused_creates(item_id, 0)?
            .into_iter()
            .next_back()
            .and_then(|row| super::over_limit_held(row.reason.as_deref()?, row.refusal.as_ref())))
    }

    pub(super) fn refused_creates(&self, item_id: &str, sent: i64) -> Result<Vec<QueuedWrite>> {
        crate::store::read_writes(
            &*self.core.conn()?,
            "WHERE item_id = ?1 AND kind = ?2 AND verdict = ?3 AND sent = ?4",
            rusqlite::params![
                item_id,
                WriteKind::CreateItem.as_str(),
                Verdict::Refused.as_str(),
                sent,
            ],
        )
    }

    /// Writes nothing, so a store opened without holding it answers it.
    pub(super) fn status(&self) -> Result<StatusReport> {
        self.status_reading(None, None)
    }

    pub(super) fn status_reading(
        &self,
        mut reads: Option<&mut super::health::Reads>,
        walked: Option<super::Walked>,
    ) -> Result<StatusReport> {
        self.refuse_if_gone()?;
        #[cfg(debug_assertions)]
        crate::fault::hold(|| format!("folder-status:{}", self.root.display()));
        let settings = self.settings()?;
        let (catalog, edge_types) = {
            let conn = self.core.conn()?;
            crate::store::catalog_scope(&conn, |conn| {
                let catalog = crate::catalog::load(conn)?;
                #[cfg(debug_assertions)]
                crate::fault::hold(|| "folder-status-catalog");
                let edge_types = EdgeTypes::load(conn)?;
                #[cfg(debug_assertions)]
                edge_types.observe_status_types();
                Ok((catalog, edge_types))
            })?
        };
        let lists = settings.lists()?;
        let walked = walked.unwrap_or_else(|| self.walked(&lists));
        let waiting = self.displaced_paths()?;
        let (mut snapshot, disk, pull, unmatched, added, outside, to_confirm) = {
            let conn = self.core.conn()?;
            // One read of the store, so the digests are of the files listed.
            let conn = conn.unchecked_transaction()?;
            (
                // As the next scan settles any write a crash cut off.
                state::every_bound(&conn)?
                    .into_iter()
                    .filter_map(|row| {
                        if waiting.contains(&row.path) {
                            return Some(row);
                        }
                        state::settled(&row, &self.root_dir).unwrap_or(Some(row))
                    })
                    .collect::<Vec<_>>(),
                waiting_removal(&conn, state::Removal::Disk)?,
                waiting_removal(&conn, state::Removal::Pull)?,
                state::unmatched(&conn)?,
                state::paused_additions(&conn)?,
                state::held_outside(&conn)?,
                super::to_confirm::to_confirm(&conn)?,
            )
        };
        let added: HashSet<String> = added.into_iter().collect();
        let outside: HashSet<String> = outside.into_iter().collect();
        let unmatched: HashSet<String> = unmatched.into_iter().collect();
        let queue = self.core.queue()?;
        let waiting = crate::store::current_waiting_writes(&*self.core.conn()?, &queue)?;
        let found = walked
            .files
            .iter()
            .map(|path| identity::relative(&self.root, path))
            .collect::<Result<Vec<String>>>()?;
        let mut named = ScanReport::default();
        let on_disk: HashSet<String> = found.iter().cloned().collect();
        let (paths, keys) = one_per_name(&walked.files, found, &snapshot, &mut named);
        for (at, key) in self.respelled(&snapshot, &on_disk, &keys, &walked)? {
            snapshot[at].path = key;
        }
        let by_path: HashMap<&str, &state::Bound> = snapshot
            .iter()
            .map(|row| (row.path.as_str(), row))
            .collect();
        let marks = captured_identities(&paths, &walked);
        let rows = Rows {
            by_path: &by_path,
            by_mark: snapshot
                .iter()
                .filter_map(|row| Some((row.identity.as_deref()?, row)))
                .collect(),
            marked: marks
                .values()
                .map(identity::Identity::key)
                .chain(
                    walked
                        .unchanged
                        .values()
                        .filter_map(|unchanged| unchanged.identity.clone()),
                )
                .collect(),
            items: Items::default(),
        };
        let (journaled, records) = {
            let conn = self.core.conn()?;
            (state::journaled(&conn)?, state::every_carried(&conn)?)
        };
        let places = self.places(&walked.volumes);
        let mut away: Vec<state::Unsure> = Vec::new();
        let missing: HashMap<(&str, &str), &state::Journaled> = journaled
            .iter()
            .map(|row| ((row.path.as_str(), row.item_id.as_str()), row))
            .collect();
        let limit = catalog.request_limit();
        let mut seen: HashSet<String> = HashSet::new();
        let mut files: Vec<FileStatus> = Vec::new();
        for held in named.flagged {
            seen.insert(held.path.clone());
            let item_id = by_path
                .get(held.path.as_str())
                .map(|row| row.item_id.as_str());
            files.push(FileStatus::new(&held.path, item_id, "held").flagged(held));
        }
        for kept in self
            .unsettled(&walked.kept)?
            .into_iter()
            .map(|(_, flagged)| flagged)
            .chain(self.walked_kept(&walked.kept))
        {
            if seen.insert(kept.path.clone()) {
                files.push(FileStatus::new(&kept.path, None, "held").flagged(kept));
            }
        }
        for (path, key) in paths.iter().zip(&keys) {
            seen.insert(key.clone());
            let captured = walked.opened.get(path);
            let unchanged = walked.unchanged.get(path);
            let found = match unchanged {
                Some(unchanged) => Found::unchanged(self, key, &unchanged.hash),
                None => Found::of(self, key, captured),
            };
            #[cfg(debug_assertions)]
            crate::fault::hold(|| format!("folder-status-read:{}", path.display()));
            if let Some(reads) = reads.as_deref_mut() {
                reads.note(path, &found);
            }
            let file_item = is_document(path)
                && self.file_item_at(
                    path,
                    key,
                    &found,
                    marks
                        .get(path)
                        .map(identity::Identity::key)
                        .or_else(|| unchanged.and_then(|unchanged| unchanged.identity.clone())),
                    &rows,
                    &catalog,
                )?;
            let mut entry = match by_path.get(key.as_str()) {
                Some(bound) => self.bound_status(
                    bound,
                    found.hash().map(str::to_string),
                    &pull,
                    &unmatched,
                    &waiting,
                    (&rows.items, &catalog),
                )?,
                None if added.contains(key) => FileStatus::new(key, None, "held").because(
                    "addition",
                    "is held with a drop of new files that passed the addition threshold, so it is not sent, and any new file that arrives joins the hold until you decide: `folders confirm --additions` sends them, and deleting the files you did not mean to add cancels it",
                ),
                None if outside.contains(key) => FileStatus::new(key, None, "held").because(
                    "outside_query",
                    super::unmatched::HELD_OUTSIDE_REASON,
                ),
                None => self.unbound_status(
                    key,
                    path,
                    found.bytes(),
                    file_item,
                    (&settings, &catalog, &edge_types),
                ),
            };
            // As the scan measures. Sent as JSON, a byte takes at most six, so a file under a sixth of the limit is not read for it.
            let short = captured.is_some_and(|captured| {
                usize::try_from(captured.metadata.borrow().len())
                    .is_ok_and(|len| len.saturating_mul(6) < near(limit))
            });
            entry.warning = (!file_item
                && is_document(path)
                && !short
                && !entry.over_limit
                && unchanged.is_none())
            .then(|| found.bytes())
            .flatten()
            .and_then(|bytes| near_limit(key, text_of(bytes).ok()?, limit))
            .map(|flagged| flagged.reason);
            files.push(entry);
        }
        for row in &journaled {
            if let Some(state::Kept::Unsure(unsure)) = &row.kept
                && !records
                    .iter()
                    .any(|record| record.item_id() == row.item_id && unsure.away.is_some())
                && by_path
                    .get(row.path.as_str())
                    .is_none_or(|bound| bound.item_id != row.item_id)
                && let Some(held) = places.held(&row.path, &state::Volume::Unrecorded, Some(row))
            {
                files.push(FileStatus::new(&row.path, Some(&row.item_id), "held").unsure(&held));
                away.push(held);
            }
        }
        for record in &records {
            let (path, item_id) = (record.carrier(), record.item_id());
            if files.iter().any(|file| file.path == path) {
                continue;
            }
            let row = missing.get(&(path, item_id)).copied();
            if let Some(held) = places.held(path, &record.record().volume, row) {
                files.push(FileStatus::new(path, Some(item_id), "held").unsure(&held));
                away.push(held);
            }
        }
        name_carriers(&records, &mut files);
        for bound in &snapshot {
            if seen.contains(&bound.path) {
                continue;
            }
            let at = Some(bound.item_id.as_str());
            let row = missing
                .get(&(bound.path.as_str(), bound.item_id.as_str()))
                .copied();
            let held = places
                .held(&bound.path, &bound.volume, row)
                .filter(|_| bound.content_hash != super::removal::PUT_BACK);
            // What an earlier scan holds stays held where this walk cannot look.
            let reached = lists.takes(&bound.path) && walked.holder(&bound.path).is_none();
            if let Some(held) = held.filter(|_| reached || row.is_some_and(state::Journaled::held))
            {
                files.push(FileStatus::new(&bound.path, at, "held").unsure(&held));
                away.push(held);
                continue;
            }
            files.push(if !lists.takes(&bound.path) {
                FileStatus::new(&bound.path, at, "unreached")
                    .because("lists", "the folder's lists no longer take it, so it is held rather than deleted")
            } else if let Some(dir) = walked.holder(&bound.path) {
                FileStatus::new(&bound.path, at, "unreached").because(
                    dir.flag,
                    format!("{} {}", display_dir(&dir.path), dir.reason),
                )
            } else if let Some(unanswered) = disk.get(&bound.path) {
                FileStatus::new(&bound.path, at, "held").because(
                    "removal",
                    if *unanswered {
                        "is gone while a large removal waits for your answer, so its item is not deleted: `folders confirm --removals` deletes it, and `folders restore` or putting it back cancels that"
                    } else {
                        "is gone, and a confirm could not decide it yet, so its item is not deleted: the next push or scan judges it again, and putting it back or `folders restore` cancels that"
                    },
                )
            } else if bound.content_hash == super::removal::PUT_BACK {
                FileStatus {
                    waits: vec!["pull"],
                    ..FileStatus::new(&bound.path, at, "waiting")
                }
                .because(
                    "put_back",
                    "is to be written back, so no delete is sent: a pull writes it while the folder's query holds its item, and lets it go once its item is in the bin, purged or in a state the folder does not hold",
                )
            } else if crate::store::items_by_ids(
                &*self.core.conn()?,
                std::slice::from_ref(&bound.item_id),
            )?
            .pop()
            .is_none_or(|item| item.state == ItemState::Trashed)
            {
                FileStatus {
                    waits: vec!["scan"],
                    ..FileStatus::new(&bound.path, at, "waiting")
                }
                .because(
                    "gone",
                    "is gone, and its item is already in the bin or no longer held, so no delete is sent: a scan past the grace lets the file go",
                )
            } else {
                FileStatus {
                    waits: vec!["delete"],
                    reason: places
                        .away(&bound.path, &bound.volume)
                        .map(|away| away.reason),
                    ..FileStatus::new(&bound.path, at, "waiting")
                }
            });
        }
        if let Some(reads) = reads {
            reads.finish(self, &walked);
        }
        let removing = self.taken_unsettled(|| walked.met())?;
        files.retain(|file| !matches!(removing.get(&file.path), Some(None)));
        for file in &mut files {
            if let Some(Some(why)) = removing.get(&file.path) {
                file.status = "held";
                file.waits.clear();
                file.flag = Some(super::pull::REMOVING);
                file.reason = Some(why.clone());
            }
        }
        for (document, attached) in self.unread_attachments()? {
            for file in &mut files {
                if file.status == "in_step" && file.item_id.as_ref() == Some(&document) {
                    file.status = "held";
                    file.flag = Some("attachment");
                    file.reason = Some(format!(
                        "its attached file {attached} has not been read from the server yet, so it is not in the folder; the next push or pull reads it again"
                    ));
                }
            }
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        let additions = files
            .iter()
            .filter(|file| file.flag == Some("addition"))
            .count();
        let outside_query = files
            .iter()
            .filter(|file| file.flag == Some("outside_query"))
            .count();
        Ok(StatusReport {
            files,
            left: self.left_listed()?,
            directories: walked
                .directories
                .into_iter()
                .chain(super::detached::directories(&away))
                .collect(),
            paused: Paused {
                disk: disk.len(),
                pull: pull.len(),
                additions,
                outside_query,
            },
            first_sync: if self.awaiting_confirmation()? {
                Some(FirstSyncStatus {
                    plan: self.first_sync_plan()?,
                })
            } else {
                None
            },
            to_confirm,
            beneath_waiting: self.beneath_waiting(),
            beneath_waiting_reason: self.beneath_waiting_reason()?,
            sync_paused: false,
            unwatched: 0,
            unavailable: false,
            fingerprints_withheld: crate::store::fingerprints_withheld(&*self.core.conn()?)?,
        })
    }

    fn bound_status(
        &self,
        bound: &state::Bound,
        hash: Option<String>,
        pull: &HashMap<String, bool>,
        unmatched: &HashSet<String>,
        waiting: &[QueuedWrite],
        (items, catalog): (&Items, &Catalog),
    ) -> Result<FileStatus> {
        let mut entry = FileStatus::new(&bound.path, Some(&bound.item_id), "held");
        let changed = hash.as_deref() != Some(bound.content_hash.as_str());
        if let Some(unanswered) = pull.get(&bound.path) {
            let purged = crate::store::purged(&*self.core.conn()?, &bound.item_id)?;
            return Ok(entry.because(
                "removal",
                match (unanswered, purged) {
                    (true, true) => "its item was purged, and a large removal waits for your answer, so the file stays: `folders confirm --removals` takes it away; a purged item cannot be restored",
                    (true, false) => "its item left elsewhere, and a large removal waits for your answer, so the file stays: `folders confirm --removals` takes it away, and `folders restore` brings its item back",
                    (false, true) => "its item was purged, and a confirm could not take the file away yet: the next pull judges it again; a purged item cannot be restored",
                    (false, false) => "its item left elsewhere, and a confirm could not take the file away yet: the next pull judges it again",
                },
            ));
        }
        let in_copies = bound.bases.sent_to_copies();
        let edits_file = |row: &&QueuedWrite| {
            row.item_id.as_deref() == Some(bound.item_id.as_str()) || in_copies.contains(&row.id)
        };
        let conflict = waiting
            .iter()
            .filter(edits_file)
            .find_map(super::conflicts::stands_off)
            .map(|why| self.in_conflict_said(&bound.path, &why));
        if conflict.is_none() && items.of(self, &bound.item_id, catalog)?.is_none() {
            if changed {
                return Ok(waits(entry, vec!["scan"]));
            }
            if let Some(held) = self.create_over_limit(&bound.item_id)? {
                return Ok(entry.flagged(Flagged::of(&bound.path, &held)));
            }
            let refused = bound
                .writes
                .refused_state()
                .or_else(|| bound.writes.refused.last());
            return Ok(match refused {
                Some(refused) => entry.because(refused_flag(refused), refused.reason.clone()),
                None => match self.refused_create(&bound.item_id)? {
                    Some(reason) => entry.because(
                        "lost",
                        format!(
                            "the server refused it as {reason}, so nothing is sent while it stays as it is; changed, it goes as a new item"
                        ),
                    ),
                    None => entry.because(
                        "lost",
                        "is bound to an item this copy no longer holds, and unchanged since, so nothing is sent; changed, it goes as a new item",
                    ),
                },
            });
        }
        let refused = super::conflicts::refused_save(&*self.core.conn()?, bound)?;
        // The person can settle a conflict whatever else keeps the latest save back.
        let over = |entry: FileStatus| match (&conflict, &entry.reason) {
            (Some(said), Some(reason)) => {
                let said = format!("{said}. Another change of the file is held too: {reason}");
                entry.because(super::CONFLICT, said)
            }
            (None, Some(reason)) if refused.as_ref() == Some(reason) => FileStatus {
                reason: Some(self.refused_said(bound, reason)),
                ..entry
            },
            _ => entry,
        };
        let text = super::lines::held_text(&*self.core.conn()?, bound)?;
        if let (Some(held), Some(text)) = (&bound.held, text) {
            let mut flagged = Flagged::of(&bound.path, held);
            if let super::lines::Held::Unlinked(id) = text {
                let linked =
                    crate::store::items_by_ids(&*self.core.conn()?, std::slice::from_ref(&id))?
                        .pop();
                let binned = (linked.as_ref()).is_some_and(|item| item.state == ItemState::Trashed);
                let title = linked
                    .and_then(|item| {
                        let field = catalog.title_field(&item.r#type);
                        marfa_rules::display::title_name(&item.properties, field)
                    })
                    .unwrap_or(id);
                flagged.reason.push_str(&if binned {
                    format!("; “{title}”, which it links to, is in the bin, so restore that item, or take out each link that names no item")
                } else {
                    format!("; the link to “{title}” was taken out, and Marfa removes it once every link in the file names an item or is taken out too")
                });
            }
            return Ok(over(entry.flagged(flagged)));
        }
        if let Some(refused) = bound
            .writes
            .refused
            .iter()
            .rev()
            .find(|refused| !matches!(refused.change, state::Change::DefaultEdge { .. }))
        {
            return Ok(over(
                entry.because(refused_flag(refused), refused.reason.clone()),
            ));
        }
        let mut named: Vec<&'static str> = Vec::new();
        if changed || bound.writes.misread {
            named.push("scan");
        }
        if let Some(said) = conflict {
            entry = entry.because(super::CONFLICT, said);
        } else if let Some((flag, said)) = self.copied_said(&*self.core.conn()?, bound)? {
            entry = entry.because(flag, said);
        }
        for row in waiting
            .iter()
            .filter(|row| edits_file(row) || row.to_id.as_deref() == Some(bound.item_id.as_str()))
        {
            named.push(self.wait_of(row));
            if row.verdict == Some(Verdict::Dead) {
                entry = entry.because(
                    "dead",
                    "its current write reached the refusal limit and remains held",
                );
            }
            if let Some(refusal) = &row.refusal {
                let code = refusal.code.as_deref().unwrap_or(&refusal.reason);
                let message = refusal.message.as_deref().unwrap_or(code);
                entry = entry.because("credential_refused", format!("{code}: {message}"));
            }
            for upload in waiting
                .iter()
                .filter(|other| row.depends_on.contains(&other.id))
            {
                named.push(self.wait_of(upload));
                if upload.verdict == Some(Verdict::Dead) {
                    entry = entry.because("dead", "an upload its current write needs reached the refusal limit and remains held");
                }
            }
        }
        if entry.flag.is_none() {
            if let Some(held) = &bound.held {
                entry = entry.flagged(Flagged::of(&bound.path, held));
            } else if let Some(refused) = bound.writes.refused.last() {
                entry = entry.because(refused_flag(refused), refused.reason.clone());
            }
        }
        if !named.is_empty() {
            return Ok(waits(entry, named));
        }
        let status = if unmatched.contains(&bound.item_id) {
            "unmatched"
        } else {
            "in_step"
        };
        Ok(FileStatus { status, ..entry })
    }

    fn unread_attachments(&self) -> Result<Vec<(String, String)>> {
        let conn = self.core.conn()?;
        let mut found = Vec::new();
        for attached in state::unread_ends(&conn)? {
            found.extend(
                crate::store::edges_from(&conn, &attached)?
                    .into_iter()
                    .filter(|edge| edge.edge_type == super::ATTACHMENT_EDGE)
                    .map(|edge| (edge.to_id, edge.from_id)),
            );
        }
        Ok(found)
    }

    fn unbound_status(
        &self,
        key: &str,
        path: &Path,
        bytes: Option<&[u8]>,
        file_item: bool,
        (settings, catalog, edge_types): (&super::Settings, &Catalog, &EdgeTypes),
    ) -> FileStatus {
        let entry = FileStatus::new(key, None, "outside");
        if !is_document(path) && bytes.is_some_and(<[u8]>::is_empty) {
            return entry.because("empty", "it is empty, and a file item holds bytes");
        }
        if is_document(path)
            && !file_item
            && let Some(held) =
                self.held_document(key, path, bytes, (settings, catalog, edge_types))
        {
            return FileStatus::new(key, None, "held").flagged(held);
        }
        if self.pushes(path, settings, catalog) {
            return waits(FileStatus::new(key, None, "waiting"), vec!["scan"]);
        }
        entry.because(
            "query",
            "the query holds no type this file would be, so it is left alone",
        )
    }

    fn file_item_at(
        &self,
        path: &Path,
        key: &str,
        found: &Found<'_>,
        mark: Option<String>,
        rows: &Rows<'_>,
        catalog: &Catalog,
    ) -> Result<bool> {
        let bound = match mark.as_deref().and_then(|mark| rows.by_mark.get(mark)) {
            Some(bound) => Some(*bound),
            None => rows.by_path.get(key).copied().filter(|bound| {
                bound
                    .identity
                    .as_deref()
                    .is_none_or(|identity| !rows.marked.contains(identity))
            }),
        };
        let Some(bound) = bound else {
            return Ok(false);
        };
        if !rows
            .items
            .of(self, &bound.item_id, catalog)?
            .is_some_and(|seen| seen.file)
        {
            return Ok(false);
        }
        let Some(bytes) = found.bytes() else {
            return Ok(false);
        };
        let read = text_of(bytes)
            .ok()
            .filter(|_| carries_frontmatter(path))
            .map(document::read);
        let Some(id) = id_named(path, bytes, read.as_ref()) else {
            return Ok(true);
        };
        Ok(!rows
            .items
            .of(self, &id, catalog)?
            .is_some_and(|seen| seen.named))
    }

    fn held_document(
        &self,
        key: &str,
        path: &Path,
        bytes: Option<&[u8]>,
        (settings, catalog, edge_types): (&super::Settings, &Catalog, &EdgeTypes),
    ) -> Option<Flagged> {
        let unreadable = |reason: &str| Flagged::of(key, &super::Hold::unreadable(reason));
        let text = match super::text_of(bytes?) {
            Ok(text) => text,
            Err(reason) => return Some(unreadable(reason)),
        };
        let document = super::document_of(path, text);
        if super::carries_frontmatter(path)
            && let Some(reason) = document
                .unreadable
                .clone()
                .or_else(|| super::fields::read(&document.front, edge_types).err())
        {
            return Some(unreadable(&reason));
        }
        if self.file_type_of(path, settings, catalog).is_some() {
            return None;
        }
        match super::push::new_document(key, &document, (settings, catalog, edge_types)) {
            Err(held) => Some(held),
            Ok(made) => super::push::admission_hold(catalog, key, &made.draft),
        }
    }

    fn wait_of(&self, row: &QueuedWrite) -> &'static str {
        match row.kind {
            WriteKind::CreateItem => "create",
            WriteKind::UpdateItem => "edit",
            WriteKind::DeleteItem | WriteKind::TrashNamedItem => "delete",
            WriteKind::RestoreItem => "restore",
            WriteKind::TransitionItem => "state",
            WriteKind::AddTag | WriteKind::RemoveTag => "tag",
            WriteKind::CreateEdge | WriteKind::UpdateEdge | WriteKind::DeleteEdge
                if row.to_id.as_deref() == Some(self.folder.as_str()) =>
            {
                "placement"
            }
            WriteKind::CreateEdge | WriteKind::UpdateEdge | WriteKind::DeleteEdge => "edge",
            WriteKind::ReplaceTags | WriteKind::WriteExtension | WriteKind::DeleteExtension => {
                "metadata"
            }
            WriteKind::UploadBlob => "upload",
            WriteKind::WriteRows | WriteKind::UndoRows => "rows",
        }
    }
}

impl StatusReport {
    pub(super) fn inventory_complete(&self) -> bool {
        !self
            .directories
            .iter()
            .any(|entry| matches!(entry.flag, "unreadable" | "gone"))
    }
}

#[derive(Clone, Copy)]
struct Seen {
    file: bool,
    named: bool,
}

#[derive(Default)]
struct Items(RefCell<HashMap<String, Option<Seen>>>);

impl Items {
    fn of(&self, folder: &Folder, id: &str, catalog: &Catalog) -> Result<Option<Seen>> {
        if let Some(seen) = self.0.borrow().get(id) {
            return Ok(*seen);
        }
        let seen = folder.core.get(id)?.map(|item| Seen {
            file: bytes_of(&item, catalog).is_some(),
            named: named_by_its_file(&item, catalog),
        });
        self.0.borrow_mut().insert(id.to_string(), seen);
        Ok(seen)
    }
}

struct Rows<'a> {
    by_path: &'a HashMap<&'a str, &'a state::Bound>,
    by_mark: HashMap<&'a str, &'a state::Bound>,
    marked: HashSet<String>,
    items: Items,
}

fn refused_flag(refused: &state::Refused) -> &'static str {
    match refused.change {
        _ if super::held_by_removal(refused) => "waiting",
        state::Change::DefaultEdge { .. } => super::DEFAULT_EDGE_REFUSED,
        _ => "refused",
    }
}

fn waits(entry: FileStatus, named: Vec<&'static str>) -> FileStatus {
    FileStatus {
        status: "waiting",
        waits: WAITS
            .iter()
            .copied()
            .filter(|word| named.contains(word))
            .collect(),
        ..entry
    }
}

fn display_dir(path: &str) -> String {
    if path.is_empty() {
        "the folder".into()
    } else {
        path.to_string()
    }
}

fn name_carriers(records: &[state::Carried], files: &mut Vec<FileStatus>) {
    for record in records {
        let item_id = record.item_id();
        match files
            .iter_mut()
            .find(|file| {
                file.path == record.carrier()
                    && file.item_id.as_deref().is_none_or(|held| held == item_id)
            }) {
            Some(file) => file.item_id = Some(item_id.to_string()),
            None => files.push(
                FileStatus::new(record.carrier(), Some(item_id), "held").because(
                    "carried",
                    format!(
                        "it held the item whose file was at {} when the folder was last scanned, and it is not read there now; the next scan tells where it went",
                        record.home
                    ),
                ),
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Core, store};
    use marfa_rules::catalog::Indexing;
    use marfa_rules::wire::WireCatalog;
    use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    fn wire_catalog(written_from: &str) -> WireCatalog {
        WireCatalog {
            types: serde_json::from_value(serde_json::json!([{ "id": "core.note", "fields": {} }]))
                .unwrap(),
            edge_types: vec![
                serde_json::json!({ "id": "references", "label": "References", "reverse_label": "Referenced By", "cardinality": "many-to-many", "from_type_constraints": ["*"], "to_type_constraints": ["*"], "cascade_on_delete": "orphan", "property_schema": {}, "shipped": true, "written_from": written_from }),
            ],
        }
    }

    fn folder_of_new_notes(notes: &[&str]) -> (tempfile::TempDir, rusqlite::Connection, Folder) {
        let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let state_dir = dir.path().join(super::super::STATE_DIR);
        std::fs::create_dir(&state_dir).unwrap();
        let path = state_dir.join("core.sqlite");
        let writing = store::open(&path).unwrap();
        store::replace_catalog(&writing, &wire_catalog("from")).unwrap();
        for (key, value) in [
            (store::META_SLICE_TYPES, "[\"core.note\"]"),
            (store::META_SLICE_TIER, "library"),
            (store::META_EVENT_CURSOR, "1"),
            (crate::reach::FENCE, crate::scripted::FENCE),
            (store::META_INSTANCE_ID, crate::scripted::INSTANCE),
        ] {
            store::meta_set(&writing, key, value).unwrap();
        }
        store::upsert_item(
            &writing,
            &store::testing::wire_item(
                "folder",
                "system.folder",
                "active",
                "2026-01-01T00:00:00Z",
                serde_json::json!({ "query": {"types": ["core.note"]} }),
            ),
            None,
            &Indexing::default(),
        )
        .unwrap();
        for note in notes {
            std::fs::write(dir.path().join(note), "new note\n").unwrap();
        }
        let core = Core::open_reader(&path).unwrap();
        let folder = Folder {
            root: dir.path().to_path_buf(),
            folder: "folder".into(),
            core,
            key: std::sync::Mutex::new(None),
            unread_give_ways: std::sync::Mutex::new(Default::default()),
            kept_looked: std::sync::Mutex::new(None),
            unanswered_met: std::sync::atomic::AtomicBool::new(false),
            released: std::sync::Mutex::default(),
            permissions: std::sync::OnceLock::new(),
            refused_renames: std::sync::Mutex::new(Default::default()),
            barred: std::sync::Mutex::new(None),
            health_status: std::sync::Mutex::new(None),
            last_reads: std::sync::Mutex::default(),
            inventory: std::sync::Mutex::default(),
            every_addition: std::sync::atomic::AtomicBool::new(false),
            unwatched: std::sync::atomic::AtomicUsize::new(0),
            heard: Default::default(),
            replaced: None,
            unflushed: Default::default(),
            writers: Default::default(),
            writer_wait: Default::default(),
            root_dir: crate::directory::Directory::open(&dir.path().canonicalize().unwrap())
                .unwrap(),
            store_mark: crate::directory::Directory::open(&state_dir.canonicalize().unwrap())
                .unwrap()
                .entry_identity(std::path::Path::new("core.sqlite"))
                .unwrap(),
            state_dir: crate::directory::Directory::open(&state_dir.canonicalize().unwrap())
                .unwrap(),
        };
        (dir, writing, folder)
    }

    #[test]
    fn only_a_create_the_server_answered_names_a_refusal_of_the_server() {
        let (dir, folder) = super::super::test_support::scanned_folder();
        std::fs::write(dir.path().join("note.md"), "a note\n").unwrap();
        folder.scan().unwrap();
        let create = store::read_writes(
            &folder.core.conn().unwrap(),
            "WHERE kind = ?1",
            [WriteKind::CreateItem.as_str()],
        )
        .unwrap()
        .remove(0);
        let item = create.item_id.clone().unwrap();
        let reason = "the upload it waits for was refused";
        store::record_verdict(
            &folder.core.conn().unwrap(),
            &create.id,
            &store::Answered {
                verdict: Verdict::Refused,
                reason: Some(reason),
                answer: None,
                conflicted_copy_id: None,
            },
        )
        .unwrap();
        assert_eq!(folder.refused_create(&item).unwrap(), None);

        // The witness: the same row, once it went out, is the server's answer.
        store::mark_sent(&folder.core.conn().unwrap(), &create.id).unwrap();
        assert_eq!(
            folder.refused_create(&item).unwrap().as_deref(),
            Some(reason)
        );
    }

    #[test]
    fn status_keeps_the_edge_catalog_from_its_item_catalog_snapshot() {
        let _reads = crate::catalog::uncached();
        let (_dir, writing, folder) = folder_of_new_notes(&["Note.md"]);
        let changed = Arc::new(AtomicBool::new(false));
        let witnessed = changed.clone();
        let mut type_reads = 0;
        let mut conn = folder.core.conn().unwrap();
        // The authorizer sees a statement only as it is prepared, and a
        // cached statement is prepared once.
        conn.set_prepared_statement_cache_capacity(0);
        conn.authorizer(Some(move |ctx: AuthContext<'_>| {
            if matches!(
                ctx.action,
                AuthAction::Read {
                    table_name: "types",
                    column_name: "parent"
                }
            ) {
                type_reads += 1;
            }
            if type_reads >= 2
                && matches!(
                    ctx.action,
                    AuthAction::Read {
                        table_name: "meta",
                        column_name: "value"
                    }
                )
                && !witnessed.swap(true, Ordering::SeqCst)
            {
                store::replace_catalog(&writing, &wire_catalog("unreadable")).unwrap();
            }
            Authorization::Allow
        }))
        .unwrap();
        drop(conn);
        let status = folder.status().unwrap();
        assert!(
            changed.load(Ordering::SeqCst),
            "the concurrent refresh did not run"
        );
        assert_eq!(status.files.len(), 1);
        assert_eq!(
            (status.files[0].path.as_str(), status.files[0].status),
            ("Note.md", "waiting")
        );
        assert!(
            folder.status().is_err(),
            "a later status did not see the unreadable replacement"
        );
    }

    fn catalog_reads_of_a_status(notes: &[&str]) -> usize {
        let _reads = crate::catalog::uncached();
        let (_dir, _writing, folder) = folder_of_new_notes(notes);
        let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = reads.clone();
        folder
            .core
            .conn()
            .unwrap()
            .authorizer(Some(move |ctx: AuthContext<'_>| {
                if matches!(
                    ctx.action,
                    AuthAction::Read {
                        table_name: "types",
                        column_name: "parent"
                    }
                ) {
                    counted.fetch_add(1, Ordering::SeqCst);
                }
                Authorization::Allow
            }))
            .unwrap();
        let status = folder.status().unwrap();
        assert_eq!(status.files.len(), notes.len());
        reads.load(Ordering::SeqCst)
    }

    #[test]
    fn status_judges_every_new_document_against_the_one_catalog_it_loaded() {
        let one = catalog_reads_of_a_status(&["One.md"]);
        assert!(one > 0, "the witness read no catalog");
        assert_eq!(
            catalog_reads_of_a_status(&["One.md", "Two.md", "Three.md"]),
            one,
            "a document loaded the catalog again, so a refresh between two could split the status across revisions"
        );
    }
}
