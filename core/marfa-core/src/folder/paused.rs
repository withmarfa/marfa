use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::Folder;
use crate::error::CoreError;
use crate::{Result, store};

const PAUSE_LOOK: Duration = Duration::from_secs(1);

const POLL: Duration = Duration::from_millis(100);

pub(super) const META_PAUSED: &str = "folder_paused";

pub(crate) fn paused(conn: &rusqlite::Connection) -> Result<bool> {
    Ok(store::meta_get(conn, META_PAUSED)?.is_some())
}

impl Folder {
    /// Whether the directory's sync is paused.
    pub fn is_paused(&self) -> Result<bool> {
        paused(&*self.core.conn()?)
    }

    /// Whether the directory at `root` is paused, read without claiming it.
    pub fn paused_at(root: impl AsRef<std::path::Path>) -> bool {
        match Folder::reading(root.as_ref()) {
            Ok(folder) => folder.is_paused().unwrap_or(false),
            Err(error) => super::every::paused_unopened(root.as_ref(), &error),
        }
    }

    /// Waits, holding no folder, until the directory at `root` is no longer
    /// paused or is gone, and answers `true`; answers `false` where `stop` is
    /// set first. The command line's watch and a watch an app runs through a
    /// binding share it, so each waits out a pause the same way.
    pub fn wait_resumed(root: &Path, stop: &AtomicBool) -> bool {
        resumed(root, stop, PAUSE_LOOK)
    }

    /// Pauses the directory's sync; `false` where it was paused already.
    pub fn pause_sync(&self) -> Result<bool> {
        let conn = self.core.conn()?;
        if paused(&conn)? {
            return Ok(false);
        }
        store::meta_set(&conn, META_PAUSED, &store::now_iso())?;
        drop(conn);
        self.report_pause();
        Ok(true)
    }

    /// Lets the directory's sync go on; `false` where it was not paused.
    pub fn resume_sync(&self) -> Result<bool> {
        let conn = self.core.conn()?;
        if !paused(&conn)? {
            return Ok(false);
        }
        store::meta_delete(&conn, META_PAUSED)?;
        drop(conn);
        self.report_pause();
        Ok(true)
    }

    fn report_pause(&self) {
        self.health_observe(false, true, None, None, false);
        self.health_send();
    }

    /// Refused `CopyExpired` with the reason `server_restored` once the folder's server was found rolled back, and `SyncPaused` while paused.
    pub(super) fn refuse_while_stopped(&self) -> Result<()> {
        self.refuse_if_restored()?;
        if self.is_paused()? {
            return Err(CoreError::SyncPaused);
        }
        Ok(())
    }

    /// Whether the folder stopped because its server was rolled back to an earlier point; only `folders remove` lets it go.
    pub fn is_restored(&self) -> Result<bool> {
        store::restored::found_rolled_back(&*self.core.conn()?)
    }

    pub(super) fn refuse_if_restored(&self) -> Result<()> {
        if self.is_restored()? {
            return Err(store::restored::server_restored());
        }
        Ok(())
    }

    /// Stops the folder for good where `error` says the server's event log went back to an earlier point.
    pub(super) fn stopped_if_rolled_back(&self, error: CoreError) -> CoreError {
        let CoreError::CopyExpired { reason, .. } = &error else {
            return error;
        };
        if crate::catch_up::divergence(reason) != Some(crate::model::HydrateRestart::HeadPastLog) {
            return error;
        }
        match self
            .core
            .conn()
            .and_then(|conn| store::restored::rolled_back(&conn))
        {
            Ok(Some(stopped)) => stopped,
            _ => error,
        }
    }
}

fn resumed(root: &Path, stop: &AtomicBool, look: Duration) -> bool {
    let mut looked = Instant::now();
    loop {
        if stop.load(Ordering::SeqCst) {
            return false;
        }
        if looked.elapsed() >= look {
            looked = Instant::now();
            if !Folder::is_at(root) || !Folder::paused_at(root) {
                return true;
            }
        }
        std::thread::sleep(POLL.min(look));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folder::{STATE_DIR, settings_file};

    const QUICK: Duration = Duration::from_millis(20);

    fn bound_dir() -> tempfile::TempDir {
        let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let state = dir.path().join(STATE_DIR);
        std::fs::create_dir_all(&state).unwrap();
        let core = crate::Core::open(state.join("core.sqlite"), None).unwrap();
        settings_file::bind(&core, "01a00000-0000-7000-8000-000000000001").unwrap();
        dir
    }

    #[test]
    fn a_wait_for_a_pause_ends_only_when_the_directory_resumes_or_goes_or_the_watch_stops() {
        let dir = bound_dir();
        let root = dir.path().to_path_buf();
        assert!(Folder::open(&root, None).unwrap().pause_sync().unwrap());

        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| resumed(&root, &stop, QUICK));
            std::thread::sleep(10 * QUICK);
            assert!(
                !waiting.is_finished(),
                "ended while the directory was paused"
            );
            stop.store(true, Ordering::SeqCst);
            assert!(!waiting.join().unwrap(), "a stop is not a resume");
        });

        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| resumed(&root, &stop, QUICK));
            std::thread::sleep(10 * QUICK);
            assert!(!waiting.is_finished());
            assert!(Folder::open(&root, None).unwrap().resume_sync().unwrap());
            assert!(waiting.join().unwrap());
        });

        assert!(Folder::open(&root, None).unwrap().pause_sync().unwrap());
        std::fs::remove_dir_all(root.join(STATE_DIR)).unwrap();
        assert!(resumed(&root, &AtomicBool::new(false), QUICK));
    }
}
