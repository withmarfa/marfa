use serde::{Deserialize, Serialize};

use super::Folder;
use crate::error::CoreError;
use crate::model::{Verdict, WriteKind};
use crate::{Result, store};

pub(super) const META_FIRST_SYNC: &str = "folder_first_sync";

/// What a folder's first sync will do, read from the folder as it stands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FirstSync {
    /// Files it will write into the directory. Not those `left` counts.
    pub write: usize,
    /// Files in the directory it will send, as new items or as the edits of
    /// the items they name.
    pub send: usize,
    /// Of the files it will write, those whose path a file it sends already
    /// has. Both end up in the folder, and one of the two takes a number in
    /// its name; none is written over.
    pub beside: usize,
    /// Items whose file it will not write, because a file it does not send
    /// is at the path: one it holds back, or one it takes no part in. That
    /// file stays as it is and no number is added.
    pub left: usize,
}

impl FirstSync {
    fn nothing(&self) -> bool {
        *self == FirstSync::default()
    }
}

/// What a sync of a folder came to.
#[derive(Debug, Clone)]
pub enum Synced {
    /// The sync ran.
    Done(Box<super::SyncReport>),
    /// The folder's first sync waits to be confirmed, so nothing was written
    /// or sent.
    Waiting(FirstSync),
}

impl Folder {
    /// Whether the folder's first sync waits to be confirmed. A folder that
    /// waits writes nothing and sends nothing.
    pub fn awaiting_confirmation(&self) -> Result<bool> {
        Ok(store::meta_get(&*self.core.conn()?, META_FIRST_SYNC)?.is_some())
    }

    /// The plan the last read of the folder made, while its first sync waits.
    pub fn first_sync_plan(&self) -> Result<Option<FirstSync>> {
        Ok(store::meta_get(&*self.core.conn()?, META_FIRST_SYNC)?
            .and_then(|json| serde_json::from_str(&json).ok())
            .flatten())
    }

    pub(super) fn refuse_while_waiting(&self) -> Result<()> {
        if self.awaiting_confirmation()? {
            return Err(CoreError::FirstSyncWaiting);
        }
        Ok(())
    }

    pub(super) fn wait_for_confirmation(&self) -> Result<()> {
        store::meta_set(
            &*self.core.conn()?,
            META_FIRST_SYNC,
            &serde_json::to_string(&None::<FirstSync>)?,
        )
    }

    /// Lets the first sync go. Answers whether it waited.
    pub fn confirm_first_sync(&self) -> Result<bool> {
        self.refuse_while_stopped()?;
        let conn = self.core.conn()?;
        let waited = store::meta_get(&conn, META_FIRST_SYNC)?.is_some();
        store::meta_delete(&conn, META_FIRST_SYNC)?;
        Ok(waited)
    }

    /// Reads the folder for what its first sync will do, writing nothing into
    /// the directory and sending nothing. `None` says the plan holds nothing to
    /// ask about, which confirms it.
    pub fn plan_first_sync(&self) -> Result<Option<FirstSync>> {
        self.refuse_if_gone()?;
        self.refuse_while_stopped()?;
        self.resume()?;
        self.check_beneath_file()?;
        match self.catch_up() {
            Ok(_) => {}
            Err(error) if error.is_environmental() => {}
            Err(error) => return Err(error),
        }
        self.scan()?;
        let send = self
            .core
            .queue()?
            .iter()
            .filter(|write| matches!(write.verdict, None | Some(Verdict::Blocked)))
            .filter(|write| matches!(write.kind, WriteKind::CreateItem | WriteKind::UpdateItem))
            .count();
        let mut pulled = super::PullPlan::default();
        self.pull_into(Some(&mut pulled), &mut super::PullReport::default(), None)?;
        let plan = FirstSync {
            write: pulled.write,
            send,
            beside: pulled.beside,
            left: pulled.left,
        };
        if plan.nothing() {
            self.confirm_first_sync()?;
            super::state::gate_additions(&*self.core.conn()?)?;
            return Ok(None);
        }
        store::meta_set(
            &*self.core.conn()?,
            META_FIRST_SYNC,
            &serde_json::to_string(&Some(plan))?,
        )?;
        Ok(Some(plan))
    }
}

pub(crate) fn waiting(conn: &rusqlite::Connection) -> Result<bool> {
    Ok(store::meta_get(conn, META_FIRST_SYNC)?.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stored_plan_without_a_count_of_files_left_reads_as_no_plan() {
        let stored = r#"{"write":2,"send":1,"beside":0}"#;
        assert!(serde_json::from_str::<FirstSync>(stored).is_err());
        let whole = r#"{"write":2,"send":1,"beside":0,"left":1}"#;
        assert_eq!(
            serde_json::from_str::<FirstSync>(whole).unwrap(),
            FirstSync {
                write: 2,
                send: 1,
                beside: 0,
                left: 1
            }
        );
    }
}
