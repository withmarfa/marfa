use std::collections::BTreeMap;

use super::{Flagged, Folder, state, watch};
use crate::Result;
use crate::model::{BlockedReason, QueuedWrite, WriteKind};

/// The flag of a file whose edit is held because its item changed elsewhere too and Marfa can't keep both.
pub const CONFLICT: &str = "conflict";

/// The flag of a file whose text a conflicted copy holds, until a pull writes the item's text into the file.
pub const COPIED: &str = "copied";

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

    pub(super) fn in_a_copy_said(&self) -> String {
        format!(
            "its item changed somewhere else too, so a conflicted copy keeps your text and what you save of it here. To write the item's text to this file and the copy's text to a file beside it, run `marfa folders push {}`",
            watch::shell_word(&self.root.to_string_lossy()),
        )
    }

    pub(super) fn copied_flags(&self) -> Result<Vec<Flagged>> {
        Ok(state::bound_in_copies(&*self.core.conn()?)?
            .into_iter()
            .filter(|bound| bound.bases.copies().next().is_some())
            .map(|bound| Flagged {
                path: bound.path,
                flag: COPIED,
                reason: self.in_a_copy_said(),
                item: Some(bound.item_id),
                over_limit: false,
            })
            .collect())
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
