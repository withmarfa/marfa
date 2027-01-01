use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::Value;

use super::conflicts::{ConflictSettled, ConflictsSettled, stands_off};
use super::{CoreError, Folder, document, fields, held, joined, landing, placement, state, watch};
use crate::Result;
use crate::body::embed::blob_ref_of;
use crate::model::{ItemState, QueuedWrite, Verdict, WriteKind};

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
    /// None where the bytes it holds can't be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    #[serde(skip)]
    pub(super) write: QueuedWrite,
    #[serde(skip)]
    holds: Holds,
    // Whether the folder has let go of the item's file. Until then the file may only have moved.
    #[serde(skip)]
    let_go: bool,
}

#[derive(Debug, Clone, PartialEq)]
enum Holds {
    Text(String),
    Bytes(Option<PathBuf>),
}

impl LeftChange {
    /// The item and its change, in words a person reads.
    pub fn said(&self) -> String {
        let title = self.title.as_ref().map(|title| format!("“{title}”"));
        let name = title.or_else(|| self.path.clone()).unwrap_or_default();
        let size = self.bytes.map(|bytes| format!(" ({bytes} bytes)"));
        format!(
            "{name} ({}) has no file here, but Marfa keeps a change of it{} that the server didn't take: {}",
            self.item,
            size.unwrap_or_default(),
            self.reason
        )
    }

    fn named(&self, name: &str) -> bool {
        name == self.item || self.let_go && held::names_held(name, &self.item)
    }
}

impl Folder {
    /// The left changes of the folder at `root`, oldest first, read without asking a watch for the folder.
    pub fn left_of(root: impl AsRef<Path>) -> Result<Vec<LeftChange>> {
        let folder = Folder::reading(root.as_ref())?;
        folder.refuse_if_gone()?;
        folder.left_listed()
    }

    pub(super) fn left_listed(&self) -> Result<Vec<LeftChange>> {
        let mut left = self.left_changes()?;
        left.retain(|left| left.let_go);
        Ok(left)
    }

    // With those whose file may only have moved since the last scan.
    pub(super) fn left_changes(&self) -> Result<Vec<LeftChange>> {
        let conn = self.core.conn()?;
        let mut rows = crate::store::queued_writes(&conn)?;
        rows.retain(|row| {
            matches!(row.kind, WriteKind::CreateItem | WriteKind::UpdateItem)
                && (row.withdrawable() || row.verdict == Some(Verdict::Refused))
        });
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        let (records, _) = state::every_record_readable(&conn)?;
        let copies = records.iter().flat_map(|one| one.bases.sent_to_copies());
        let copies: HashSet<String> = copies.collect();
        let catalog = crate::catalog::load(&conn)?;
        let mut left = Vec::new();
        for row in rows {
            let Some(item) = row.item_id.clone() else {
                continue;
            };
            let bound = state::bound_to_item(&conn, &item)?;
            let here = |bound: &state::Bound| self.is_file(self.root.join(&bound.path));
            if copies.contains(&row.id)
                || state::is_carried(&conn, &item)?
                || bound.as_ref().is_some_and(here)
            {
                continue;
            }
            // Unlike `item_by_id`, answers one in the bin too.
            let held = crate::store::items_by_ids(&conn, std::slice::from_ref(&item))?.pop();
            let binned = (held.as_ref()).is_some_and(|held| held.state == ItemState::Trashed);
            let r#type = held.map(|held| held.r#type).unwrap_or_default();
            let edges = crate::store::edges_from(&conn, &item)?;
            let placed = edges.iter().find(|edge| edge.to_id == self.folder);
            let holds = self.held_by(&row, &r#type, &catalog)?;
            left.push(LeftChange {
                reason: self.left_reason(&row, &item, binned),
                title: row.body["properties"].as_object().and_then(|changed| {
                    marfa_rules::display::title_name(changed, catalog.title_field(&r#type))
                }),
                path: placed.and_then(placement::path_of).map(str::to_string),
                bytes: match &holds {
                    Holds::Text(text) => Some(text.len() as u64),
                    Holds::Bytes(at) => at.as_ref().and_then(|at| Some(at.metadata().ok()?.len())),
                },
                item,
                write: row,
                holds,
                let_go: bound.is_none(),
            });
        }
        Ok(left)
    }

    fn left_reason(&self, row: &QueuedWrite, item: &str, binned: bool) -> String {
        let conflict = stands_off(row);
        let restore = match binned && conflict.is_some() {
            true => " Restore the item to get the file back with your text.",
            false => "",
        };
        let refusal = row.refusal.as_ref();
        let refused = || match refusal {
            Some(refusal) if refusal.trashed => Some("its item was in the bin".into()),
            refusal => refusal.and_then(|refusal| refusal.message.clone()),
        };
        let why = conflict.or_else(refused).or_else(|| row.reason.clone());
        let why = why.unwrap_or_else(|| "the server kept refusing it".into());
        let dir = watch::shell_word(&self.root.to_string_lossy());
        format!(
            "{}.{restore} To take the change out of this folder, run {}; Marfa keeps a copy of it, and `marfa folders kept {dir}` lists it",
            why.trim_end_matches('.'),
            self.settles("item", item),
        )
    }

    // Everything the change says, since none of it is on a server. `held` is empty where the copy no longer holds the item.
    fn held_by(
        &self,
        row: &QueuedWrite,
        held: &str,
        catalog: &marfa_rules::catalog::Catalog,
    ) -> Result<Holds> {
        let r#type = row.body["type"].as_str().unwrap_or(held);
        let mut front = row.body["properties"].as_object().cloned();
        let front = front.get_or_insert_default();
        let untyped = || {
            front
                .get("blob_ref")?
                .as_str()
                .filter(|_| r#type.is_empty())
        };
        if let Some(blob) = blob_ref_of(catalog, r#type, front).or_else(untyped) {
            return Ok(Holds::Bytes(self.core.cache()?.held(blob)?));
        }
        let body = front.remove(fields::body_field(catalog, r#type));
        for own in ["type", "tier", "occurred_at", "tags"] {
            if let Some(value) = row.body.get(own).filter(|value| !value.is_null()) {
                front.insert(own.into(), value.clone());
            }
        }
        let body = body.as_ref().and_then(Value::as_str).unwrap_or_default();
        Ok(Holds::Text(document::canonical(front, body)?))
    }

    // Takes out each left change that `asked` names, and answers the names that named one.
    pub(super) fn take_left_out(
        &self,
        asked: &[String],
        unread: Option<&str>,
        done: &mut ConflictsSettled,
    ) -> Result<HashSet<String>> {
        let mut named = HashSet::new();
        // The newest first: a write put back shows what the one before it held.
        for left in self.left_changes()?.into_iter().rev() {
            let by = asked.iter().filter(|name| left.named(name));
            let by: Vec<_> = by.cloned().collect();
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
        let refused = |why: String| Err(CoreError::Invalid(why));
        if let Some(why) = unread {
            return refused(format!(
                "the server can't be reached, so Marfa can't tell what the item holds now ({why})"
            ));
        }
        let bytes = match &left.holds {
            Holds::Text(text) => text.clone().into_bytes(),
            Holds::Bytes(Some(at)) => {
                std::fs::read(at).map_err(|error| CoreError::Io(error.to_string()))?
            }
            Holds::Bytes(None) => return refused("Marfa can't read the bytes it holds".into()),
        };
        let path = left.path.as_deref().unwrap_or(&left.item);
        let target = path.rsplit_once('/').map_or(path, |(_, name)| name);
        let keep = |tx: &rusqlite::Transaction| self.keep_bytes(tx, "", target, &bytes);
        // In a file before the change is gone: a stop between leaves a copy too many, never none.
        let kept = self.core.queueing(keep)?;
        landing::crash_if_named(&self.root.join(&left.item), "crash-after-text-kept");
        let write = &left.write.id;
        let out = match left.write.verdict {
            Some(Verdict::Refused) => self.core.discard(write)?,
            _ => !self.core.withdraw(write)?.is_empty(),
        };
        if !out {
            return refused(format!(
                "another change waits on it; push, then try again. A copy of it is in {kept}"
            ));
        }
        let conn = self.core.conn()?;
        if let Some(mut bound) = state::bound_to_item(&conn, &left.item)? {
            bound.bases.remove_sent(write);
            bound.writes.queued.retain(|queued| queued.id != *write);
            state::bind(&conn, &bound)?;
        }
        Ok(kept)
    }

    // Keeps `bytes` in `dir` as a text only the owner's discard deletes. Answers its path.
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
