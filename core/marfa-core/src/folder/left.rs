use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{Map, Value};

use super::conflicts::{ConflictSettled, ConflictsSettled, stands_off};
use super::{CoreError, Folder, document, fields, held, joined, landing, placement, state, watch};
use crate::Result;
use crate::body::embed::blob_ref_of;
use crate::model::{BlockedReason, ItemState, QueuedWrite, Verdict, WriteKind};

/// A change of an item that the server didn't take and no push sends by itself, where no file of the folder is the item's.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LeftChange {
    pub item: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The path the item has in the folder. Another item's file can be there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub reason: String,
    /// The size of the text or file the change holds. None where its bytes can't be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    #[serde(skip)]
    pub(super) write: QueuedWrite,
    // Empty where the copy no longer holds the item.
    #[serde(skip)]
    r#type: String,
    // The path of the item's file, where its deletion is on hold.
    #[serde(skip)]
    held_at: Option<String>,
}

impl LeftChange {
    /// The item and its change, in words a person reads.
    pub fn said(&self) -> String {
        let name = match (&self.title, &self.path) {
            (Some(title), _) => format!("“{title}” ({})", self.item),
            (None, Some(path)) => format!("{path} ({})", self.item),
            (None, None) => self.item.clone(),
        };
        let size = self.bytes.map(|bytes| format!(" ({})", sized(bytes)));
        format!(
            "{name} has no file here, but Marfa keeps a change of it{} that the server didn't take: {}",
            size.unwrap_or_default(),
            self.reason
        )
    }

    fn named(&self, name: &str) -> bool {
        let at = self.held_at.as_deref();
        held::names_held(name, &self.item) || at.is_some_and(|at| held::names_held(name, at))
    }
}

fn sized(bytes: u64) -> String {
    match bytes {
        1 => "1 byte".into(),
        0..1_000 => format!("{bytes} bytes"),
        1_000..1_000_000 => format!("{:.1} KB", bytes as f64 / 1e3),
        _ => format!("{:.1} MB", bytes as f64 / 1e6),
    }
}

enum Holds {
    Text(String),
    Bytes(Option<PathBuf>),
}

// Which bound files count as gone.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Gone {
    // Its deletion is on hold, so a scan looked for it.
    OnHold,
    // No file is at its path, which a move since the last scan does too.
    FromDisk,
}

impl Folder {
    pub(super) fn left_changes(&self, gone: Gone) -> Result<Vec<LeftChange>> {
        let conn = self.core.conn()?;
        let rows = crate::store::read_writes(
            &conn,
            "WHERE kind IN (?1, ?2) AND verdict IN (?3, ?4, ?5)",
            [
                WriteKind::CreateItem.as_str(),
                WriteKind::UpdateItem.as_str(),
                Verdict::Blocked.as_str(),
                Verdict::Dead.as_str(),
                Verdict::Refused.as_str(),
            ],
        )?;
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        let bound = state::every_bound(&conn)?;
        let carried = state::every_carried(&conn)?;
        let records = bound.iter().chain(carried.iter().map(|row| row.record()));
        let copies: HashSet<String> = records
            .flat_map(|record| record.bases.sent_to_copies())
            .collect();
        let carried: HashSet<&str> = carried.iter().map(|row| row.item_id()).collect();
        let bound: HashMap<&str, &state::Bound> = bound
            .iter()
            .map(|bound| (bound.item_id.as_str(), bound))
            .collect();
        let catalog = crate::catalog::load(&conn)?;
        let mut left = Vec::new();
        for row in rows {
            let Some(item) = row.item_id.clone() else {
                continue;
            };
            let unsent = row.withdrawable() || row.verdict == Some(Verdict::Refused);
            if !unsent || copies.contains(&row.id) || carried.contains(item.as_str()) {
                continue;
            }
            let mut held_at = None;
            if let Some(bound) = bound.get(item.as_str()) {
                let held = state::journaled_at(&conn, &bound.path, &item)?
                    .is_some_and(|row| row.held() && row.away().is_none());
                if !held && (gone == Gone::OnHold || self.is_file(self.root.join(&bound.path))) {
                    continue;
                }
                held_at = held.then(|| bound.path.clone());
            }
            // Unlike `item_by_id`, answers one in the bin too.
            let held = crate::store::items_by_ids(&conn, std::slice::from_ref(&item))?.pop();
            let r#type = held.as_ref().map_or("", |held| held.r#type.as_str());
            let none = Map::new();
            let changed = row.body["properties"].as_object().unwrap_or(&none);
            let shown = held.as_ref().map_or(changed, |held| &held.properties);
            let field = catalog.title_field(r#type);
            let title = marfa_rules::display::title_name(changed, field)
                .or_else(|| marfa_rules::display::title_name(shown, field));
            let path = crate::store::edges_from(&conn, &item)?
                .into_iter()
                .find(|edge| edge.to_id == self.folder)
                .and_then(|edge| placement::path_of(&edge).map(str::to_string));
            let binned = held
                .as_ref()
                .is_some_and(|held| held.state == ItemState::Trashed);
            left.push(LeftChange {
                reason: self.left_reason(&row, &item, binned),
                title,
                path,
                bytes: match self.held_by(&row, r#type, &catalog)? {
                    Holds::Text(text) => Some(text.len() as u64),
                    Holds::Bytes(at) => at.and_then(|at| Some(at.metadata().ok()?.len())),
                },
                r#type: r#type.into(),
                item,
                held_at,
                write: row,
            });
        }
        Ok(left)
    }

    /// The left changes of the folder at `root`, oldest first, read without asking a watch for the folder.
    pub fn left_of(root: impl AsRef<Path>) -> Result<Vec<LeftChange>> {
        let folder = Folder::reading(root.as_ref())?;
        folder.refuse_if_gone()?;
        folder.left_changes(Gone::OnHold)
    }

    fn left_reason(&self, row: &QueuedWrite, item: &str, binned: bool) -> String {
        let refusal = row.refusal.as_ref();
        let why = match stands_off(row) {
            Some(why) => why,
            None if refusal.is_some_and(|refusal| refusal.trashed) => {
                "its item was in the bin".into()
            }
            None => refusal
                .and_then(|refusal| refusal.message.clone())
                .or_else(|| row.reason.clone())
                .unwrap_or_else(|| "the server kept refusing it".into()),
        };
        let conflict = row.blocked_reason() == Some(BlockedReason::ConflictUnresolved);
        let restore = match binned && conflict {
            true => " Restore the item to get the file back with your text.",
            false => "",
        };
        let dir = watch::shell_word(&self.root.to_string_lossy());
        format!(
            "{}.{restore} To take the change out of this folder, run {}; Marfa keeps a copy of it, and `marfa folders kept {dir}` lists it",
            why.trim_end_matches('.'),
            self.settles("item", item),
        )
    }

    // Everything the change says, since none of it is on a server.
    fn held_by(
        &self,
        row: &QueuedWrite,
        r#type: &str,
        catalog: &marfa_rules::catalog::Catalog,
    ) -> Result<Holds> {
        let r#type = row.body["type"].as_str().unwrap_or(r#type);
        let mut front = row.body["properties"]
            .as_object()
            .cloned()
            .unwrap_or_default();
        let untyped = || {
            front
                .get("blob_ref")?
                .as_str()
                .filter(|_| r#type.is_empty())
        };
        if let Some(blob) = blob_ref_of(catalog, r#type, &front).or_else(untyped) {
            return Ok(Holds::Bytes(self.core.cache()?.held(blob)?));
        }
        let body = front.remove(fields::body_field(catalog, r#type));
        for own in ["type", "tier", "occurred_at", "tags"] {
            if let Some(value) = row.body.get(own).filter(|value| !value.is_null()) {
                front.insert(own.into(), value.clone());
            }
        }
        let body = body.as_ref().and_then(Value::as_str).unwrap_or_default();
        Ok(Holds::Text(document::canonical(&front, body)?))
    }

    // What to say of a name that is in no conflict.
    pub(super) fn not_in_conflict(&self, name: &str) -> Result<String> {
        let left = self.left_changes(Gone::FromDisk)?;
        let named = |left: &&LeftChange| left.item == name || left.path.as_deref() == Some(name);
        Ok(match left.iter().find(named) {
            Some(left) => format!("no file there is in conflict. {}", left.said()),
            None => "nothing there is in conflict".into(),
        })
    }

    // Takes out each left change that `asked` names, and answers the names that named one.
    pub(super) fn take_left_out(
        &self,
        asked: &[String],
        unread: Option<&str>,
        done: &mut ConflictsSettled,
    ) -> Result<HashSet<String>> {
        let listed = self.left_changes(Gone::OnHold)?;
        let mut named = HashSet::new();
        // The newest first: a write put back shows what the one before it held.
        for left in self.left_changes(Gone::FromDisk)?.into_iter().rev() {
            let on_list = listed.iter().any(|one| one.write.id == left.write.id);
            let names = |name: &&String| **name == left.item || on_list && left.named(name);
            let by: Vec<String> = asked.iter().filter(names).cloned().collect();
            if by.is_empty() {
                continue;
            }
            named.extend(by);
            match self.take_out(&left, unread) {
                Ok(kept) => done.settled.push(ConflictSettled {
                    path: left.item,
                    kept: Some(kept),
                    waits: None,
                    left: true,
                }),
                Err(error) => done.leave(left.item, error),
            }
        }
        Ok(named)
    }

    fn take_out(&self, left: &LeftChange, unread: Option<&str>) -> Result<String> {
        if let Some(why) = unread {
            return Err(CoreError::Invalid(format!(
                "the server can't be reached, so Marfa can't tell what the item holds now ({why})"
            )));
        }
        let row = &left.write;
        let catalog = crate::catalog::load(&*self.core.conn()?)?;
        let failed = |error: std::io::Error| CoreError::Io(error.to_string());
        let bytes = match self.held_by(row, &left.r#type, &catalog)? {
            Holds::Text(text) => text.into_bytes(),
            Holds::Bytes(Some(at)) => std::fs::read(at).map_err(failed)?,
            Holds::Bytes(None) => {
                return Err(CoreError::Invalid(
                    "Marfa can't read the bytes of the change, so it keeps it".into(),
                ));
            }
        };
        let path = left.path.as_deref().unwrap_or(&left.item);
        let target = path.rsplit_once('/').map_or(path, |(_, name)| name);
        let kept = self
            .core
            .queueing(|tx| self.keep_bytes(tx, "", target, &bytes))?;
        landing::crash_if_named(&self.root.join(&left.item), "crash-after-text-kept");
        let out = match row.verdict {
            Some(Verdict::Refused) => self.core.discard(&row.id)?,
            _ => !self.core.withdraw(&row.id)?.is_empty(),
        };
        if !out {
            return Err(CoreError::Invalid(format!(
                "another change waits on it, so Marfa keeps it; push, then try again. A copy of it is in {kept}"
            )));
        }
        if let Some(path) = &left.held_at {
            let conn = self.core.conn()?;
            if let Some(mut bound) = state::bound_at(&conn, path)? {
                bound.bases.remove_sent(&row.id);
                bound.writes.queued.retain(|queued| queued.id != row.id);
                state::bind(&conn, &bound)?;
            }
        }
        Ok(kept)
    }

    /// Keeps `bytes` in `dir` as a text only the owner's discard deletes. Answers its path.
    pub(super) fn keep_bytes(
        &self,
        tx: &rusqlite::Connection,
        dir: &str,
        target: &str,
        bytes: &[u8],
    ) -> Result<String> {
        let failed = |error: std::io::Error| CoreError::Io(error.to_string());
        let place = self.place_dir(dir).map_err(failed)?;
        let at = landing::identity(&place.metadata().map_err(failed)?);
        let kept = state::Retained {
            dir: dir.into(),
            dir_at: at,
            aside: dir.into(),
            aside_at: at,
            retained: landing::keep_text(&place, target, bytes).map_err(failed)?,
            base: None,
        };
        state::set_retained(tx, &kept)?;
        Ok(joined(dir, &kept.retained.kept))
    }
}
