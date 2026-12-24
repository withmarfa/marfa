use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use rusqlite::Connection;
use serde::Serialize;
use serde_json::{Map, Value};

use super::{Flagged, Folder, Unsure, basing, joined, landing, state, watch};
use crate::Result;
use crate::model::{BlockedReason, QueuedWrite, WriteKind};

/// The flag of a file whose edit is held because its item changed elsewhere too and Marfa can't keep both.
pub const CONFLICT: &str = "conflict";

/// A file whose edit is held for a conflict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConflictedFile {
    pub path: String,
    pub item: String,
    pub reason: String,
}

/// Which text a person takes for a file in conflict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictText {
    /// The item's: the held edit goes, and the file's text is kept under a name of its own.
    Item,
    /// The file's: the held edit is sent over the item as the copy holds it.
    File,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct ConflictsSettled {
    /// Files that took their item's text, each with where the text it held is kept.
    pub took_item: Vec<TookItem>,
    /// Files whose held edits go over their items at the next push.
    pub took_file: Vec<String>,
    /// Named files left as they were, each with why.
    pub not_settled: Vec<Unsure>,
    /// The limit that ended the pull which writes the items' text.
    #[serde(skip)]
    pub limited: Option<super::Limited>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TookItem {
    pub path: String,
    /// Where the file's own text is kept, for `folders kept` to list. None where no file was at the path.
    pub kept: Option<String>,
    /// Whether the file holds the item's text already; otherwise the next pull writes it.
    pub written: bool,
}

pub(super) fn in_conflict(row: &QueuedWrite) -> bool {
    row.kind == WriteKind::UpdateItem
        && row.blocked_reason() == Some(BlockedReason::ConflictUnresolved)
}

fn held_of(conn: &Connection, item_id: &str) -> Result<Vec<QueuedWrite>> {
    let mut held = crate::store::waiting_writes_for_item(conn, item_id)?;
    held.retain(in_conflict);
    Ok(held)
}

fn withdraw(conn: &Connection, row: &QueuedWrite) -> Result<()> {
    crate::store::stop_waiting_on(conn, &row.id)?;
    crate::store::withdraw(conn, row, &[])?;
    if let Some(item) = row.item_id.as_deref() {
        crate::store::refollow(conn, item, &row.id)?;
    }
    Ok(())
}

impl Folder {
    /// folder-documents/version-held-one, version-held-rest: folds each file's edits held for a conflict into one, and sends again one that a later edit took a field from. Answers whether it left one to send.
    pub(super) fn fold_held(&self, names: &mut HashMap<String, String>) -> Result<bool> {
        let mut again = false;
        let items = crate::store::items_in_conflict(&*self.core.conn()?)?;
        for item_id in items {
            again |= self
                .core
                .queueing(|tx| fold_file_edits(tx, &item_id, names))?;
        }
        Ok(again)
    }

    pub(super) fn in_conflict_said(&self, path: &str) -> String {
        let command = |take: &str| {
            format!(
                "`marfa folders conflicts {} {take} {}`",
                watch::shell_word(&self.root.to_string_lossy()),
                watch::shell_word(path)
            )
        };
        format!(
            "its item changed somewhere else too, and Marfa can't keep both texts. To take the item's text, run {}; Marfa keeps yours, and `marfa folders kept` lists it. To replace the item's text with yours, run {}",
            command("--use-item"),
            command("--use-file")
        )
    }

    /// Each file whose edit is held for a conflict, with how to settle it.
    pub(super) fn conflict_flags(&self) -> Result<Vec<Flagged>> {
        Ok(self
            .conflicted_files()?
            .into_iter()
            .map(|file| Flagged {
                path: file.path,
                flag: CONFLICT,
                reason: file.reason,
                item: Some(file.item),
                over_limit: false,
            })
            .collect())
    }

    /// The files whose edits are held for a conflict, in path order, read without asking a watch for the folder.
    pub fn conflicted_of(root: impl AsRef<Path>) -> Result<Vec<ConflictedFile>> {
        let folder = Folder::reading(root.as_ref())?;
        folder.refuse_if_gone()?;
        folder.conflicted_files()
    }

    fn conflicted_files(&self) -> Result<Vec<ConflictedFile>> {
        let conn = self.core.conn()?;
        let mut files = Vec::new();
        for item in crate::store::items_in_conflict(&conn)? {
            for bound in state::every_bound_to_item(&conn, &item)? {
                files.push(ConflictedFile {
                    reason: self.in_conflict_said(&bound.path),
                    path: bound.path,
                    item: item.clone(),
                });
            }
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(files)
    }

    /// Settles each file of `paths` whose edit is held for a conflict as the person decides. Any other path is left as it is and said.
    pub fn settle_conflicts(
        &self,
        paths: &[String],
        taking: ConflictText,
    ) -> Result<ConflictsSettled> {
        self.refuse_if_gone()?;
        self.refuse_while_stopped()?;
        let mut settled = ConflictsSettled::default();
        // The person decides against the item as it is now, where the server can say.
        match self.catch_up() {
            Ok(_) => {}
            Err(crate::CoreError::NoServer) => {}
            Err(error) if error.is_environmental() => {
                settled.limited = super::Limited::by(&error);
            }
            Err(error) => return Err(error),
        }
        let mut named = HashSet::new();
        for path in paths.iter().filter(|path| named.insert(path.as_str())) {
            let bound = state::bound_at(&*self.core.conn()?, path)?;
            let held = match &bound {
                Some(bound) => held_of(&*self.core.conn()?, &bound.item_id)?,
                None => Vec::new(),
            };
            let (Some(bound), false) = (bound, held.is_empty()) else {
                settled.not_settled.push(Unsure {
                    path: path.clone(),
                    reason: "it isn't in conflict".into(),
                });
                continue;
            };
            match taking {
                ConflictText::File => {
                    self.core.queueing(|tx| send_over(tx, &bound.item_id))?;
                    settled.took_file.push(path.clone());
                }
                ConflictText::Item => match self.let_go_for_item(&bound)? {
                    Ok(kept) => settled.took_item.push(TookItem {
                        path: path.clone(),
                        kept,
                        written: false,
                    }),
                    Err(reason) => settled.not_settled.push(Unsure {
                        path: path.clone(),
                        reason,
                    }),
                },
            }
        }
        if settled.took_item.is_empty() {
            return Ok(settled);
        }
        let pulled = self.pull()?;
        settled.limited = settled.limited.or(pulled.limited);
        let conn = self.core.conn()?;
        for took in &mut settled.took_item {
            took.written = state::bound_at(&conn, &took.path)?
                .is_some_and(|bound| bound.written_hash.as_ref() == Some(&bound.content_hash));
        }
        Ok(settled)
    }

    /// Keeps the file's text apart, withdraws its held edits and leaves the file for a pull to write over, or says why not.
    fn let_go_for_item(
        &self,
        bound: &state::Bound,
    ) -> Result<std::result::Result<Option<String>, String>> {
        let path = self.root.join(&bound.path);
        let bytes = match self.read(&path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Ok(Err(format!("Marfa can't read it ({error})"))),
        };
        if crate::store::waiting_writes_for_item(&*self.core.conn()?, &bound.item_id)?
            .iter()
            .any(|row| row.kind == WriteKind::UpdateItem && row.verdict.is_none())
        {
            return Ok(Err(
                "another change to it waits to be sent; run `marfa folders push`, then try again"
                    .into(),
            ));
        }
        // On disk before the record that lets the file be written over: a stop between leaves one copy too many, never none.
        let kept = match &bytes {
            Some(bytes) => match self.keep_text(&bound.path, bytes) {
                Ok(kept) => Some(kept),
                Err(error) => return Ok(Err(format!("Marfa can't keep its text ({error})"))),
            },
            None => None,
        };
        self.core.queueing(|tx| {
            let mut withdrawn = Vec::new();
            for row in held_of(tx, &bound.item_id)?.iter().rev() {
                withdraw(tx, row)?;
                withdrawn.push(row.id.clone());
            }
            for mut record in state::records_of(tx, &bound.item_id)? {
                let file = &mut record.bound;
                for id in &withdrawn {
                    file.bases.remove_sent(id);
                }
                file.writes
                    .queued
                    .retain(|queued| !withdrawn.contains(&queued.id));
                if file.path == bound.path {
                    file.held = None;
                    file.written_hash = None;
                    file.writes.misread = false;
                    // The text is kept, so nothing the record says of it holds the pull back.
                    file.presentation = None;
                    if let Some(bytes) = &bytes {
                        file.content_hash = state::hash(bytes);
                    }
                }
                record.keep(tx)?;
            }
            if let Some(kept) = &kept {
                state::set_retained(tx, kept)?;
            }
            crate::row_writes::flush(tx)
        })?;
        Ok(Ok(kept.map(|row| joined(&row.aside, &row.retained.kept))))
    }

    fn keep_text(&self, path: &str, bytes: &[u8]) -> std::io::Result<state::Retained> {
        let (place, name) = path.rsplit_once('/').unwrap_or(("", path));
        let dir = self.place_dir(place)?;
        let at = landing::identity(&dir.metadata()?);
        Ok(state::Retained {
            dir: place.into(),
            dir_at: at,
            aside: place.into(),
            aside_at: at,
            retained: landing::keep_text(&dir, name, bytes)?,
            base: None,
        })
    }
}

/// Each held edit is read again here, so one released or answered since is left alone.
fn fold_file_edits(
    tx: &Connection,
    item_id: &str,
    names: &mut HashMap<String, String>,
) -> Result<bool> {
    let mut again = false;
    for mut record in state::records_of(tx, item_id)? {
        let bound = &mut record.bound;
        let ids: Vec<String> = bound.writes.queued.iter().map(|q| q.id.clone()).collect();
        let mut held = crate::store::queued_writes_named(tx, &ids)?;
        held.retain(in_conflict);
        let Some((first, later)) = held.split_first() else {
            continue;
        };
        let mut edit = crate::store::open_edit(tx, first)?;
        for row in later {
            edit.lay(crate::store::open_edit(tx, row)?);
        }
        if let Some(item) = basing::server_item(tx, item_id)? {
            edit.let_go_of_held(&item.properties);
        }
        if later.is_empty() && !edit.trimmed {
            continue;
        }
        let gone: Vec<&QueuedWrite> = match edit.is_empty() {
            true => held.iter().collect(),
            false => later.iter().collect(),
        };
        let fields: BTreeSet<String> = basing::named_by(&Value::Object(edit.body.clone()));
        if !edit.is_empty() {
            crate::store::set_payload(tx, &first.id, &Value::Object(edit.body).to_string())?;
            bound.bases.fold_sent(&first.id, &ids_of(later), &fields);
            state::fold_queued(&mut bound.writes, &first.id, &ids_of(later));
            names.extend(later.iter().map(|row| (row.id.clone(), first.id.clone())));
        } else {
            for row in &gone {
                bound.bases.remove_sent(&row.id);
            }
            bound
                .writes
                .queued
                .retain(|queued| !gone.iter().any(|row| row.id == queued.id));
        }
        for row in gone.iter().rev() {
            withdraw(tx, row)?;
        }
        if edit.trimmed && gone.len() < held.len() {
            again |= crate::store::release_by_id(tx, &first.id, &mut HashSet::new())?;
        }
        crate::store::put_back(tx, first)?;
        record.keep(tx)?;
        crate::row_writes::flush(tx)?;
    }
    Ok(again)
}

fn ids_of(rows: &[QueuedWrite]) -> Vec<String> {
    rows.iter().map(|row| row.id.clone()).collect()
}

/// Sends the item's held edits over it as the copy holds it now.
fn send_over(tx: &Connection, item_id: &str) -> Result<()> {
    let Some(item) = basing::server_item(tx, item_id)? else {
        return Ok(());
    };
    let print = super::bases::print_at(tx, item_id, item.version)?;
    let held = held_of(tx, item_id)?;
    for row in &held {
        let mut edit = crate::store::open_edit(tx, row)?;
        // What the edit names as an older version held it can't be told from a change, so only what collided goes over the item.
        let collided = colliding(row);
        if crate::store::read_of(tx, &row.id)?.is_none() && !collided.is_empty() {
            let rest = edit.keep_only(&collided);
            send_beside(tx, row, rest)?;
        }
        let read: Map<String, Value> = basing::named_by(&Value::Object(edit.body.clone()))
            .into_iter()
            .map(|field| {
                let value = item.properties.get(&field).cloned();
                (field, value.unwrap_or(Value::Null))
            })
            .collect();
        edit.body.insert("version".into(), item.version.into());
        crate::store::set_payload(tx, &row.id, &Value::Object(edit.body).to_string())?;
        crate::store::set_base(tx, &row.id, item.version, print.as_deref())?;
        crate::store::record_read(tx, &row.id, &serde_json::json!({ "properties": read }))?;
        crate::store::release_by_id(tx, &row.id, &mut HashSet::new())?;
    }
    if let Some(last) = held.last() {
        crate::store::put_back(tx, last)?;
    }
    crate::row_writes::flush(tx)
}

/// The fields the server's refusal of a held edit names as changed on both sides.
fn colliding(row: &QueuedWrite) -> BTreeSet<String> {
    let answer: Value = row
        .answer
        .as_deref()
        .and_then(|answer| serde_json::from_str(answer).ok())
        .unwrap_or_default();
    answer["conflicting_fields"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|field| field.as_str().map(str::to_string))
        .collect()
}

/// Queues the rest of a held edit on the version it names, where the server lands what is a change of it.
fn send_beside(tx: &Connection, row: &QueuedWrite, rest: Map<String, Value>) -> Result<()> {
    let (Some(item_id), Some(version)) = (row.item_id.as_deref(), row.base_version) else {
        return Ok(());
    };
    if rest.is_empty() {
        return Ok(());
    }
    let edit = crate::model::Edit {
        properties: rest,
        base_version: Some(version),
        ..Default::default()
    };
    let catalog = crate::catalog::load(tx)?;
    let queued =
        crate::write::queue_update(tx, &catalog, item_id, &edit, &[], crate::Based::AsRead)?;
    let print = crate::store::base_fingerprint(tx, &row.id)?;
    crate::store::set_base_fingerprint(tx, &queued.id, print.as_deref())?;
    for mut record in state::records_of(tx, item_id)? {
        let writes = &mut record.bound.writes;
        if let Some(beside) = writes
            .queued
            .iter()
            .find(|entry| entry.id == row.id)
            .cloned()
        {
            writes.queued.push(state::Queued {
                id: queued.id.clone(),
                line: None,
                ..beside
            });
            record.keep(tx)?;
        }
    }
    Ok(())
}
