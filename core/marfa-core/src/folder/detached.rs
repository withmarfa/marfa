use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use super::{Flagged, Folder, Result, Walked, device, identity, state};
use crate::directory::{Directory, FileType};

const LINK: &str = "link";
const VOLUME: &str = "volume";
const VOLUMES: &str = "folder_volumes";
const HELD: &str =
    "so the files that were in it are held until they are back or `folders held` settles them";

// Each directory where the folder crosses onto another volume, with that volume's `volume_mark`.
pub(super) type Volumes = BTreeMap<String, String>;

// Without the device number, which changes when a volume is mounted again and can pass to another volume.
pub(super) fn volume_mark(top: &Directory) -> String {
    top.metadata()
        .map(|metadata| {
            let (_, inode) = super::landing::identity(&metadata);
            let born = identity::born(&metadata).unwrap_or_default();
            format!("{inode}:{born}")
        })
        .unwrap_or_default()
}

fn recorded(conn: &rusqlite::Connection) -> Result<Volumes> {
    Ok(crate::store::meta_get(conn, VOLUMES)?
        .and_then(|volumes| serde_json::from_str(&volumes).ok())
        .unwrap_or_default())
}

pub(super) fn beneath(path: &str, dir: &str) -> bool {
    path.strip_prefix(dir)
        .is_some_and(|rest| rest.starts_with('/'))
}

fn is_detached(dir: &Flagged) -> bool {
    matches!(dir.flag, LINK | VOLUME)
}

fn why_held(dir: &Flagged, volumes: &Volumes) -> String {
    let what = match (dir.flag, volumes.contains_key(&dir.path)) {
        (LINK, _) => format!("{} became a symbolic link", dir.path),
        (_, true) => format!("another volume was mounted at {}", dir.path),
        (_, false) => format!("the volume at {} was not connected", dir.path),
    };
    format!("{what}, so Marfa cannot tell whether the file was deleted")
}

impl Folder {
    pub(super) fn find_detached<'a>(
        &self,
        walked: &mut Walked,
        missing: impl Iterator<Item = &'a str>,
    ) -> Result<()> {
        let recorded = recorded(&*self.core.conn()?)?;
        let mut looked = HashSet::new();
        for path in missing {
            let Some((dir, _)) = path.rsplit_once('/') else {
                continue;
            };
            if looked.insert(dir)
                && !walked.passed_over(path)
                && let Some(detached) = self.detached(dir, &recorded, &walked.volumes)
            {
                walked.directories.push(detached);
            }
        }
        Ok(())
    }

    fn detached(&self, dir: &str, recorded: &Volumes, mounted: &Volumes) -> Option<Flagged> {
        let ends = dir.match_indices('/').map(|(at, _)| at).chain([dir.len()]);
        for at in ends.map(|end| &dir[..end]) {
            let now = mounted.get(at);
            let (flag, what) = if recorded.get(at) != now {
                let what = match now {
                    Some(_) => "has another volume mounted on it",
                    None => "is on a volume that is not connected",
                };
                (VOLUME, what)
            } else if self.links_at(at) {
                (
                    LINK,
                    "is now a symbolic link, which the folder does not follow",
                )
            } else {
                continue;
            };
            return Some(Flagged {
                path: at.into(),
                flag,
                reason: format!("{what}, {HELD}"),
                item: None,
                over_limit: false,
            });
        }
        None
    }

    fn links_at(&self, dir: &str) -> bool {
        matches!(
            self.root_dir.entry_kind(Path::new(dir)),
            Ok(FileType::Symlink)
        )
    }

    // One transaction: with the volumes recorded and the files not yet held, the next scan would read the files as deleted.
    pub(super) fn hold_detached(&self, walked: &Walked, missing: &[&state::Bound]) -> Result<()> {
        let conn = self.core.conn()?;
        let before = recorded(&conn)?;
        let mut volumes = walked.volumes.clone();
        for (dir, mark) in &before {
            if !volumes.contains_key(dir)
                && (walked.incomplete() || missing.iter().any(|row| beneath(&row.path, dir)))
            {
                volumes.insert(dir.clone(), mark.clone());
            }
        }
        let detached: Vec<&Flagged> = walked
            .directories
            .iter()
            .filter(|dir| is_detached(dir))
            .collect();
        if detached.is_empty() && volumes == before {
            return Ok(());
        }
        let held: HashSet<(String, String)> = state::journaled(&conn)?
            .into_iter()
            .filter(state::Journaled::held)
            .map(|row| (row.path, row.item_id))
            .collect();
        let tx = conn.unchecked_transaction()?;
        for row in missing {
            let Some(dir) = detached.iter().find(|dir| beneath(&row.path, &dir.path)) else {
                continue;
            };
            if row.content_hash == super::removal::PUT_BACK
                || held.contains(&(row.path.clone(), row.item_id.clone()))
            {
                continue;
            }
            state::journal_missing(&tx, &row.path, &row.item_id)?;
            let unsure = state::Unsure::on(
                why_held(dir, &walked.volumes),
                vec![self.root.join(&dir.path)],
            );
            let kept = state::Kept::Unsure(unsure);
            state::journal_keep(&tx, &row.path, &row.item_id, Some(&kept))?;
        }
        if volumes != before {
            let volumes = serde_json::to_string(&volumes)
                .map_err(|error| crate::CoreError::Store(error.to_string()))?;
            crate::store::meta_set(&tx, VOLUMES, &volumes)?;
        }
        tx.commit()?;
        Ok(())
    }

    // Mounting a volume need not raise a file event.
    pub(super) fn attached_again(&self, dir: &Flagged) -> bool {
        match dir.flag {
            LINK => !self.links_at(&dir.path),
            VOLUME => self
                .root_dir
                .child(Path::new(&dir.path), false)
                .is_ok_and(|child| device(&child) != device(&self.root_dir)),
            _ => false,
        }
    }

    pub(super) fn held_detached(&self, unsure: &state::Unsure) -> bool {
        unsure.waits_on.as_ref().is_some_and(|dirs| {
            dirs.iter()
                .any(|dir| dir != &self.root && dir.starts_with(&self.root))
        })
    }
}
