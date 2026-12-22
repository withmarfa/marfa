use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use marfa_rules::folder_access;
use tokio::sync::Notify;
use tokio::sync::oneshot::{self, error::TryRecvError};
use tokio::time::{Instant, timeout, timeout_at};

use super::disk::Lent;
use super::folder::{self, Folder};
use super::threads::Threads;
use super::{client_failed, rows, started};
use crate::db::Db;
use crate::failure::Failure;

const JUDGED_AT_ONCE: usize = 4;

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
}

impl Late {
    fn openings(&self) -> MutexGuard<'_, HashMap<PathBuf, Opening>> {
        self.openings.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub async fn answered(&self) {
        self.answered.notified().await;
    }

    pub fn drop_answered(&self) {
        self.openings()
            .retain(|_, opening| matches!(opening.answer.try_recv(), Err(TryRecvError::Empty)));
    }
}

// An opening of a folder that does not answer keeps its thread, so a retry waits for that same
// opening and starts none of its own.
pub struct Folders {
    instance: String,
    kept: Arc<Vec<(&'static str, PathBuf)>>,
    pub lent: Arc<Lent>,
    pub late: Arc<Late>,
    judging: Threads,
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
            judging: Threads::at_most(JUDGED_AT_ONCE),
        }
    }

    pub async fn judge(&self, root: PathBuf, wait: Duration) -> Option<Result<(), Failure>> {
        let kept = self.kept.clone();
        let judged = self.judging.run(move || Ok(outside(&root, &kept)));
        let judged = timeout(wait, judged).await.ok()?;
        Some(judged.unwrap_or_else(|_| Err(client_failed())))
    }

    // `None` for a folder that does not answer in `wait`. A refusal because macOS is asking
    // leaves the opening under way.
    pub async fn open(&self, db: &Db, root: &Path, wait: Duration) -> Option<Opened> {
        let locator = folder::area_in(root, &self.instance).display().to_string();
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
            if opening.recorded == recorded {
                return Some(answer.unwrap_or_else(|| Err(client_failed())));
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
                let root = root.clone();
                tokio::task::spawn_blocking(move || {
                    if let Some(refused) = folder_access::refused(&root) {
                        return Err(folder::withheld_as(&root, &refused));
                    }
                    outside(&root, &kept)?;
                    Folder::open(&root, &instance, named, &lent)
                })
                .await
                .unwrap_or_else(|_| Err(client_failed()))
            };
            let _ = answer.send(opened);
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
