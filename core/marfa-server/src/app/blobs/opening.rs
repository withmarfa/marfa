use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures_util::FutureExt as _;
use futures_util::future::{BoxFuture, Shared};
use marfa_rules::folder_access;
use tokio::sync::Notify;
use tokio::sync::oneshot::{self, error::TryRecvError};
use tokio::time::{Instant, timeout, timeout_at};

use super::disk::{Disk, Lent, Place};
use super::folder::{self, Folder};
use super::{client_failed, rows, started};
use crate::app::faults::{Faults, HOLD_FOLDER_JUDGE};
use crate::db::Db;
use crate::failure::Failure;

const LOOKED_AT_AFTER: Duration = Duration::from_secs(2);

type Opened = Result<Folder, Failure>;

struct Opening {
    began: Instant,
    recorded: Option<String>,
    answer: oneshot::Receiver<Opened>,
}

#[derive(Default)]
pub struct Late {
    openings: Mutex<HashMap<PathBuf, Opening>>,
    answered: Notify,
    wanted: Mutex<Option<PathBuf>>,
}

impl Late {
    fn openings(&self) -> MutexGuard<'_, HashMap<PathBuf, Opening>> {
        self.openings.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Names the folder the settings want now, so an opening of any other gives up once it answers.
    pub fn want(&self, folder: Option<&Path>) {
        *self.wanted.lock().unwrap_or_else(PoisonError::into_inner) = folder.map(Path::to_path_buf);
    }

    fn wants(&self, folder: &Path) -> bool {
        let wanted = self.wanted.lock().unwrap_or_else(PoisonError::into_inner);
        wanted.as_deref() == Some(folder)
    }

    pub async fn answered(&self) {
        self.answered.notified().await;
    }

    pub fn drop_answered(&self) {
        self.openings()
            .retain(|_, opening| matches!(opening.answer.try_recv(), Err(TryRecvError::Empty)));
    }
}

type Judged = Shared<BoxFuture<'static, Result<(), String>>>;

#[derive(Clone, Default)]
struct Judging(Arc<Mutex<HashMap<PathBuf, Judged>>>);

impl Judging {
    fn checks(&self) -> MutexGuard<'_, HashMap<PathBuf, Judged>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn ask(
        &self,
        root: PathBuf,
        check: impl FnOnce(&Path) -> Result<(), Failure> + Send + 'static,
    ) -> Judged {
        let mut checks = self.checks();
        if let Some(under_way) = checks.get(&root) {
            return under_way.clone();
        }
        let (judging, folder) = (self.clone(), root.clone());
        let judged = tokio::spawn(async move {
            let asked = folder.clone();
            let judged = tokio::task::spawn_blocking(move || check(&asked)).await;
            judging.checks().remove(&folder);
            judged
        })
        .map(|judged| {
            judged
                .flatten()
                .unwrap_or_else(|_| Err(client_failed()))
                .map_err(|failure| failure.message)
        })
        .boxed()
        .shared();
        checks.insert(root, judged.clone());
        judged
    }
}

// Work on a folder that does not answer keeps its thread, so asking again waits for the opening or
// the check of that folder already under way and starts none of its own.
pub struct Folders {
    instance: String,
    kept: Arc<Vec<(&'static str, PathBuf)>>,
    pub lent: Arc<Lent>,
    pub late: Arc<Late>,
    judging: Judging,
}

fn outside(root: &Path, kept: &[(&'static str, PathBuf)]) -> Result<(), Failure> {
    let kept: Vec<(&str, &Path)> = kept
        .iter()
        .map(|(what, path)| (*what, path.as_path()))
        .collect();
    folder::outside(root, &kept)
}

async fn asked_about(root: &Path) -> Option<Failure> {
    let looked = root.to_path_buf();
    let asking = tokio::task::spawn_blocking(move || folder_access::asking(&looked)).await;
    Some(folder::withheld_as(root, &asking.ok()??))
}

impl Folders {
    pub fn new(instance: &str, kept: Vec<(&'static str, PathBuf)>) -> Folders {
        Folders {
            instance: instance.to_string(),
            kept: Arc::new(kept),
            lent: Arc::default(),
            late: Arc::default(),
            judging: Judging::default(),
        }
    }

    /// `None` when the folder did not answer within `wait`.
    pub async fn judge(
        &self,
        root: PathBuf,
        wait: Duration,
        faults: Arc<Faults>,
    ) -> Option<Result<(), Failure>> {
        let kept = self.kept.clone();
        let judged = self.judging.ask(root, move |root| {
            faults.hold_blocking(HOLD_FOLDER_JUDGE);
            outside(root, &kept)
        });
        let judged = timeout(wait, judged).await.ok()?;
        Some(judged.map_err(Failure::start))
    }

    pub fn locator(&self, root: &Path) -> String {
        folder::area_in(root, &self.instance).display().to_string()
    }

    /// `None` when the folder did not answer within `wait`, or the settings name it no more. A
    /// refusal because macOS is asking leaves the opening under way.
    pub async fn open(&self, db: &Db, root: &Path, wait: Duration) -> Option<Opened> {
        let locator = self.locator(root);
        let recorded = match db.read(move |tx| rows::folder_at(tx, &locator)).await {
            Ok(recorded) => recorded,
            Err(refused) => return Some(Err(started(refused))),
        };
        let earlier = self.late.openings().remove(root);
        let mut opening = earlier.unwrap_or_else(|| self.begin(root, recorded.clone()));
        loop {
            let look = opening.began + wait.min(LOOKED_AT_AFTER);
            let mut answered = timeout_at(look, &mut opening.answer).await;
            let mut asking = None;
            if answered.is_err() {
                asking = asked_about(root).await;
                if asking.is_none() {
                    answered = timeout_at(opening.began + wait, &mut opening.answer).await;
                }
            }
            let answer = match answered {
                Ok(answer) => answer.ok(),
                Err(_) => {
                    // The opening looks for itself here under this same lock once it has answered.
                    let mut openings = self.late.openings();
                    match opening.answer.try_recv() {
                        Ok(answer) => Some(answer),
                        Err(TryRecvError::Closed) => None,
                        Err(TryRecvError::Empty) => {
                            openings.insert(root.to_path_buf(), opening);
                            return asking.map(Err);
                        }
                    }
                }
            };
            match answer {
                Some(answer) if opening.recorded == recorded => return Some(answer),
                None if !self.late.wants(root) => return None,
                // A folder opened on another record holds its lock, which the next opening takes.
                answer => drop(answer),
            }
            opening = self.begin(root, recorded.clone());
        }
    }

    #[cfg(test)]
    pub fn under_way(&self) -> usize {
        Arc::strong_count(&self.kept) - 1
    }

    fn begin(&self, root: &Path, recorded: Option<String>) -> Opening {
        let (answer, answered) = oneshot::channel();
        let (root, instance) = (root.to_path_buf(), self.instance.clone());
        let (kept, lent, late) = (self.kept.clone(), self.lent.clone(), self.late.clone());
        let named = recorded.clone();
        tokio::spawn(async move {
            let opened = {
                let (root, late) = (root.clone(), late.clone());
                tokio::task::spawn_blocking(move || {
                    if let Some(refused) = folder_access::refused(&root) {
                        return Err(folder::withheld_as(&root, &refused));
                    }
                    outside(&root, &kept)?;
                    let area = folder::area_in(&root, &instance);
                    let found = Disk::probe(&area, Place::BackupFiles)?;
                    if !late.wants(&root) {
                        return Ok(None);
                    }
                    Folder::open(&root, &instance, found, named, &lent).map(Some)
                })
                .await
                .unwrap_or_else(|_| Err(client_failed()))
            };
            match opened.transpose() {
                Some(opened) => drop(answer.send(opened)),
                None => drop(answer),
            }
            if late.openings().contains_key(&root) {
                late.answered.notify_one();
            }
        });
        Opening {
            began: Instant::now(),
            recorded,
            answer: answered,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;

    use super::*;

    const SOON: Duration = Duration::from_millis(100);

    #[tokio::test]
    async fn a_folder_that_does_not_answer_is_judged_once_and_never_keeps_another_from_its_refusal()
    {
        let dir = tempfile::TempDir::new().unwrap();
        let (data, link) = (dir.path().join("data"), dir.path().join("link"));
        std::fs::create_dir(&data).unwrap();
        std::os::unix::fs::symlink(&data, &link).unwrap();
        let folders = Folders::new("instance", vec![("data directory", data)]);
        let judge = |root: PathBuf, wait| folders.judge(root, wait, Arc::default());
        let silent = |at: usize| dir.path().join(format!("silent{at}"));
        let (answer, held) = mpsc::channel::<()>();
        let (held, begun) = (Arc::new(Mutex::new(held)), Arc::new(AtomicUsize::new(0)));
        for at in 0..8 {
            for _ in 0..3 {
                let (held, begun) = (held.clone(), begun.clone());
                let judged = folders.judging.ask(silent(at), move |_| {
                    begun.fetch_add(1, Ordering::SeqCst);
                    let _ = held.lock().map(|held| held.recv());
                    Ok(())
                });
                assert!(timeout(SOON, judged).await.is_err());
            }
        }
        assert_eq!(begun.load(Ordering::SeqCst), 8);
        assert!(judge(silent(0), SOON).await.is_none());
        let inside = judge(link.join("backups"), Duration::from_secs(10)).await;
        assert!(matches!(inside, Some(Err(_))), "{inside:?}");

        drop(answer);
        let judged = judge(silent(0), Duration::from_secs(10)).await;
        assert!(matches!(judged, Some(Ok(()))), "{judged:?}");
        while !folders.judging.checks().is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}
