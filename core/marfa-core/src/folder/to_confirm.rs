//! What waits for the person to confirm it, and the digest that binds an answer to what they were shown.

use rusqlite::Connection;
use serde::Serialize;
use sha2::{Digest, Sha256};

use super::health::part;
use super::{Folder, removal, state};
use crate::Result;
use crate::error::CoreError;

/// Which paused files a confirm answers for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConfirmKind {
    /// Files gone from the disk, and files left in place whose items left elsewhere.
    Removals,
    /// New files that the addition threshold holds back.
    Additions,
    /// Both. A confirm can ask for it; a status never reports it.
    Every,
}

impl ConfirmKind {
    pub(super) fn takes(self, kind: ConfirmKind) -> bool {
        self == ConfirmKind::Every || self == kind
    }
}

/// The paused files of one kind that no confirm has answered for yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ToConfirm {
    pub kind: ConfirmKind,
    pub count: usize,
    /// Of a removal, the files gone from the disk. A confirm moves the item of each to the bin, unless the file moved or may have moved to another folder.
    pub gone: usize,
    /// Of a removal, the files a confirm takes off the disk because their items left elsewhere.
    pub taken_away: usize,
    /// Opaque: a SHA-256 in hex that differs whenever a file joins or leaves, or holds another item.
    pub digest: String,
}

impl Folder {
    /// One entry for each kind that waits.
    pub fn to_confirm(&self) -> Result<Vec<ToConfirm>> {
        to_confirm(&*self.core.conn()?)
    }
}

pub(super) fn to_confirm(conn: &Connection) -> Result<Vec<ToConfirm>> {
    let disk = state::unanswered(conn, state::Removal::Disk)?;
    let pull = state::unanswered(conn, state::Removal::Pull)?;
    let additions = state::paused_additions(conn)?;
    let mut removals = Sha256::new();
    for file in removal::missing_at(conn, &disk)? {
        entry(&mut removals, "disk", &file.path, &file.item_id);
    }
    for path in &pull {
        let item = state::bound_at(conn, path)?.map_or_else(String::new, |bound| bound.item_id);
        entry(&mut removals, "pull", path, &item);
    }
    let mut added = Sha256::new();
    for path in &additions {
        entry(&mut added, "addition", path, "");
    }
    let mut waiting = vec![
        ToConfirm {
            kind: ConfirmKind::Removals,
            count: disk.len() + pull.len(),
            gone: disk.len(),
            taken_away: pull.len(),
            digest: hex::encode(removals.finalize()),
        },
        ToConfirm {
            kind: ConfirmKind::Additions,
            count: additions.len(),
            gone: 0,
            taken_away: 0,
            digest: hex::encode(added.finalize()),
        },
    ];
    waiting.retain(|waits| waits.count > 0);
    Ok(waiting)
}

fn entry(digest: &mut Sha256, pause: &str, path: &str, item: &str) {
    for field in [pause, path, item] {
        part(digest, field.as_bytes());
    }
}

// folder-guards/confirm-digest-changed
pub(super) fn refuse_unless_shown(
    conn: &Connection,
    kind: ConfirmKind,
    digest: Option<&str>,
) -> Result<()> {
    let Some(shown) = digest else {
        return Ok(());
    };
    let waiting = to_confirm(conn)?;
    let answers: Vec<&str> = waiting
        .iter()
        .filter(|waits| kind.takes(waits.kind))
        .map(|waits| waits.digest.as_str())
        .collect();
    if answers == [shown] {
        return Ok(());
    }
    let now: Vec<String> = waiting
        .iter()
        .map(|waits| {
            let what = match waits.kind {
                ConfirmKind::Additions => "new file(s)",
                _ => "file(s) of a removal",
            };
            format!("{} {what} (digest {})", waits.count, waits.digest)
        })
        .collect();
    Err(CoreError::Validation {
        server: None,
        code: "pause_changed".into(),
        message: format!(
            "what waits is not what the digest was given for, so nothing was changed; {}",
            if now.is_empty() {
                "nothing waits to be confirmed now".into()
            } else {
                format!("now {} wait", now.join(" and "))
            }
        ),
        details: Some(Box::new(serde_json::json!({ "to_confirm": waiting }))),
    })
}
