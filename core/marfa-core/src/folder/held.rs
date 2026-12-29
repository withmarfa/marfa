use std::collections::HashSet;
use std::path::Path;

use serde::Serialize;

use super::scan::Letting;
use super::{Flagged, Folder, Missing, Sweep, Unsure, state};
use crate::Result;

/// A missing file whose deletion is held because Marfa cannot tell whether
/// it was deleted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct HeldFile {
    pub path: String,
    pub item: String,
    /// When this folder first found it missing.
    pub missing_since: String,
    pub reason: String,
    /// The directory whose files are held because their places cannot be read: it is a link, or holds links in place of files, or its volume is not mounted there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub directory: Option<String>,
    /// The person kept a file with a `directory`, so nothing else names it.
    pub kept: bool,
}

/// What the person decides for a held file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Settle {
    /// Send its item's delete, checked against the item's version.
    Trash,
    /// Keep its item and let the folder's file of it go; with `write_back`,
    /// write the file again where the folder's query holds the item. Without,
    /// a file with a `directory` stays the item's file, and stays held.
    Keep { write_back: bool },
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Settled {
    /// Files whose items' deletes are queued, sent at the next push.
    pub trashed: Vec<String>,
    /// Files whose items were already in the bin or gone.
    pub gone: Vec<String>,
    /// Files one other readable folder now holds, whose items stay.
    pub moved: Vec<String>,
    /// Files whose items stay, and which this folder lets go.
    pub kept: Vec<String>,
    /// The kept files that stay their items' files, because their places cannot be read.
    pub left_in_place: Vec<String>,
    /// Kept files the pull wrote again.
    pub written_back: Vec<String>,
    /// Kept files the pull did not write again, each with why.
    pub not_written_back: Vec<Flagged>,
    /// Person's files the pull that writes kept files again moved aside, each with why and where it is.
    pub flagged: Vec<Flagged>,
    /// The limit that ended the pull which writes kept files again.
    #[serde(skip)]
    pub limited: Option<super::Limited>,
    /// Named files left as they were, each with why.
    pub not_settled: Vec<Unsure>,
}

pub(super) fn names_held(name: &str, held: &str) -> bool {
    let name = name.trim_end_matches('/');
    name == "." || name == held || super::detached::beneath(held, name)
}

impl Folder {
    /// `held_files`, read without asking a watch for the folder.
    pub fn held_of(root: impl AsRef<Path>) -> Result<Vec<HeldFile>> {
        Folder::reading(root.as_ref())?.held_files()
    }

    /// The files whose deletion is held for the person, in path order.
    pub fn held_files(&self) -> Result<Vec<HeldFile>> {
        self.refuse_if_gone()?;
        let volumes = super::detached::Volumes::default();
        let places = self.places(&volumes);
        let conn = self.core.conn()?;
        let mut files = Vec::new();
        for row in state::journaled(&conn)?
            .into_iter()
            .filter(state::Journaled::held)
        {
            let Some(held) = places.held(&row.path, &state::Volume::Unrecorded, Some(&row)) else {
                continue;
            };
            files.push(HeldFile {
                path: row.path,
                item: row.item_id,
                missing_since: row.missing_since,
                kept: held.away.as_ref().is_some_and(|away| away.kept),
                directory: held.away.map(|away| away.directory),
                reason: held.reason,
            });
        }
        Ok(files)
    }

    /// The held files that `paths` name: a held file, or every held file
    /// beneath a directory. `.` is the folder's own.
    pub fn held_named(&self, paths: &[String]) -> Result<Vec<HeldFile>> {
        let mut held = self.held_files()?;
        held.retain(|file| paths.iter().any(|path| names_held(path, &file.path)));
        Ok(held)
    }

    /// Settles each held file that `paths` name, as `held_named` reads them, as
    /// the person decides. A file now at its path, or a path that names no held
    /// file, is left as it is and said.
    pub fn settle_held(&self, paths: &[String], settle: Settle) -> Result<Settled> {
        self.refuse_if_gone()?;
        self.refuse_while_stopped()?;
        self.read_own_writes()?;
        let held = self.held_named(paths)?;
        let mut settled = Settled::default();
        let mut chosen: Vec<(String, String)> = Vec::new();
        let mut looked = HashSet::new();
        for name in paths {
            if !held.iter().any(|file| names_held(name, &file.path)) {
                let not = Unsure::why(name, "its deletion is not held");
                settled.not_settled.push(not);
            }
            for file in &held {
                if !names_held(name, &file.path) || !looked.insert((&file.path, &file.item)) {
                    continue;
                }
                let bound = state::bound_at(&*self.core.conn()?, &file.path)?;
                let taken = bound.is_some_and(|bound| bound.item_id != file.item);
                let why = match self.file_at(&self.root.join(&file.path)) {
                    Ok(there) if !there || taken => {
                        chosen.push((file.path.clone(), file.item.clone()));
                        continue;
                    }
                    Ok(_) => {
                        "a file is at its path again, so Marfa leaves it, and the next scan reads it"
                            .into()
                    }
                    Err(error) => format!("its path cannot be checked ({error})"),
                };
                settled.not_settled.push(Unsure::why(&file.path, why));
            }
        }
        match settle {
            Settle::Trash => self.trash_held(&chosen, &mut settled)?,
            Settle::Keep { write_back } => self.keep_held(&chosen, write_back, &mut settled)?,
        }
        Ok(settled)
    }

    fn trash_held(&self, chosen: &[(String, String)], settled: &mut Settled) -> Result<()> {
        let settings = self.settings()?;
        let peers = self.peers();
        let sweep = Sweep::default();
        for (path, item_id) in chosen {
            let missing =
                self.let_go_missing(path, item_id, &settings, &peers, &sweep, Letting::Trash)?;
            let mut not_settled =
                |reason: String| settled.not_settled.push(Unsure::why(path, reason));
            match missing {
                Missing::Deleted => settled.trashed.push(path.clone()),
                Missing::Gone | Missing::Unwalked => settled.gone.push(path.clone()),
                Missing::Moved | Missing::Arriving => settled.moved.push(path.clone()),
                Missing::Changed(reason) => not_settled(reason.into()),
                Missing::Carried => {
                    not_settled("another file carries its identity or item ID".into())
                }
                Missing::BoundAt(at) => {
                    not_settled(format!("its item's file is at {at}, so it is not deleted"))
                }
                Missing::Unsure(reason) => not_settled(reason),
            }
        }
        Ok(())
    }

    fn keep_held(
        &self,
        chosen: &[(String, String)],
        write_back: bool,
        settled: &mut Settled,
    ) -> Result<()> {
        let settings = self.settings()?;
        let members = if write_back {
            self.members(&settings)?
        } else {
            Default::default()
        };
        let mut marked = Vec::new();
        for (path, item_id) in chosen {
            let (held, carried) = {
                let conn = self.core.conn()?;
                let row = state::journaled_at(&conn, path, item_id)?;
                (
                    row.and_then(|row| row.away().cloned()),
                    state::carried(&conn, item_id)?,
                )
            };
            // The folder's place for a carried item is where it was bound.
            let place = carried.as_ref().map_or(path, |carried| &carried.home);
            let at = state::bound_at(&*self.core.conn()?, place)?;
            let taken = at.as_ref().is_some_and(|bound| &bound.item_id != item_id);
            let record = at
                .filter(|_| !taken)
                .or_else(|| carried.as_ref().map(|carried| carried.at(&carried.home)));
            let writes = write_back && {
                let conn = self.core.conn()?;
                members.contains(item_id)
                    && crate::store::items_by_ids(&conn, std::slice::from_ref(item_id))?
                        .pop()
                        .is_some_and(|item| settings.holds_state(item.state))
            };
            let refused = if !writes {
                None
            } else if taken {
                Some("another item's file is at its path")
            } else if !super::plainly_inside(&self.root_dir, place) {
                Some("its path leads out of the folder through a symbolic link")
            } else {
                None
            };
            if let Some(why) = refused {
                settled.not_settled.push(Unsure::why(
                    path,
                    format!("{why}, so it cannot be written again there: `--keep` without `--write-back` keeps its item"),
                ));
                continue;
            }
            settled.kept.push(path.clone());
            if writes {
                let conn = self.core.conn()?;
                let tx = conn.unchecked_transaction()?;
                if let Some(bound) = record {
                    state::bind(
                        &tx,
                        &state::Bound {
                            content_hash: super::removal::PUT_BACK.into(),
                            // The person asks for the file on this computer, so no pull waits for the volume it was on.
                            volume: state::Volume::Unrecorded,
                            ..bound
                        },
                    )?;
                }
                state::journal_clear(&tx, path, item_id)?;
                tx.commit()?;
                marked.push((path, item_id));
                continue;
            }
            if write_back {
                settled.not_written_back.push(Flagged {
                    path: path.clone(),
                    flag: "outside_query",
                    reason:
                        "the folder's query no longer holds its item, so it is not written again"
                            .into(),
                    item: Some(item_id.clone()),
                    over_limit: false,
                });
            }
            if let Some(mut held) = held {
                if let Some(away) = &mut held.away {
                    away.kept = true;
                }
                let kept = state::Kept::Unsure(held);
                state::journal_keep(&*self.core.conn()?, path, item_id, Some(&kept))?;
                settled.left_in_place.push(path.clone());
                continue;
            }
            self.end_placement(item_id, path)?;
            let conn = self.core.conn()?;
            let tx = conn.unchecked_transaction()?;
            Self::unbind_item_at(&tx, path, item_id)?;
            state::journal_clear(&tx, path, item_id)?;
            tx.commit()?;
        }
        if marked.is_empty() {
            return Ok(());
        }
        let pull = self.pull_putting_back()?;
        settled.limited = pull.limited;
        settled.flagged = pull.told_once();
        for (path, item_id) in marked {
            if self.settle_put_back(path, item_id)? {
                settled.written_back.push(path.clone());
                continue;
            }
            settled.not_written_back.push(
                super::removal::flagged_for(&pull.flagged, item_id, path).unwrap_or_else(|| {
                    Flagged {
                        path: path.clone(),
                        flag: "unwritten",
                        reason: "the pull did not write it".into(),
                        item: Some(item_id.clone()),
                        over_limit: false,
                    }
                }),
            );
        }
        Ok(())
    }
}
