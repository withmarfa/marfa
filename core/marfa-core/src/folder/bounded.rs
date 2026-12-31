use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, MutexGuard, mpsc};
use std::time::{Duration, Instant};

use crate::priority::inheriting;

pub(super) const WAIT: Duration = Duration::from_secs(2);
pub(super) const MOMENT: Duration = Duration::from_millis(250);

static ASKING: Mutex<Vec<(PathBuf, Instant)>> = Mutex::new(Vec::new());
static ANSWERED: Condvar = Condvar::new();

fn asking() -> MutexGuard<'static, Vec<(PathBuf, Instant)>> {
    ASKING
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn out_since(asking: &[(PathBuf, Instant)], dir: &Path) -> Option<Instant> {
    asking
        .iter()
        .find(|(asked, _)| asked == dir)
        .map(|(_, since)| *since)
}

struct Out(PathBuf);

impl Drop for Out {
    fn drop(&mut self) {
        asking().retain(|(asked, _)| asked != &self.0);
        ANSWERED.notify_all();
    }
}

// A look the system never answers keeps its thread, so only one look per directory is out at once.
pub(super) fn look<T: Send + 'static>(
    dir: &Path,
    look: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    look_within(WAIT, dir, look)
}

pub(super) fn look_within<T: Send + 'static>(
    wait: Duration,
    dir: &Path,
    look: impl FnOnce() -> T + Send + 'static,
) -> Option<T> {
    let mut out = asking();
    while let Some(since) = out_since(&out, dir) {
        let left = (since + wait).checked_duration_since(Instant::now())?;
        out = ANSWERED
            .wait_timeout(out, left)
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .0;
    }
    out.push((dir.to_path_buf(), Instant::now()));
    drop(out);
    let held = Out(dir.to_path_buf());
    let (answer, answered) = mpsc::sync_channel(1);
    let started = std::thread::Builder::new()
        .name("marfa-folder-look".into())
        .spawn(inheriting(move || {
            #[cfg(debug_assertions)]
            crate::fault::hold(|| format!("folder-look:{}", held.0.display()));
            let _ = answer.send(look());
            drop(held);
        }));
    if started.is_err() {
        return None;
    }
    answered.recv_timeout(wait).ok()
}

#[cfg(all(test, debug_assertions))]
pub(super) fn out(dir: &Path) -> bool {
    out_since(&asking(), dir).is_some()
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use super::*;

    #[test]
    fn a_directory_that_does_not_answer_holds_one_thread_and_answers_once_it_does() {
        let dir = Path::new("/a-volume-that-does-not-answer");
        let point = format!("folder-look:{}", dir.display());
        crate::fault::arm(&point);
        let asked = Instant::now();
        assert_eq!(look(dir, || 1), None);
        assert!(asked.elapsed() >= WAIT);
        let again = Instant::now();
        assert_eq!(look(dir, || 2), None);
        assert_eq!(look(dir, || 3), None);
        assert!(
            again.elapsed() < WAIT,
            "a later look waited again on a look already out past the wait"
        );
        assert_eq!(
            crate::fault::waiting(&point),
            1,
            "a second look was started"
        );
        // The witness: another directory answers meanwhile.
        assert_eq!(look(Path::new("/another"), || 4), Some(4));
        crate::fault::release(&point);
        let answered = Instant::now();
        while out(dir) {
            assert!(answered.elapsed() < WAIT * 10, "the held look never ended");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(look(dir, || 5), Some(5));
    }

    #[test]
    fn a_look_that_panics_leaves_the_directory_free_to_look_at_again() {
        let dir = Path::new("/a-look-that-panics");
        assert_eq!(look(dir, || -> u8 { panic!("the look failed") }), None);
        assert_eq!(look(dir, || 1), Some(1));
    }
}
