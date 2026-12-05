//! The restores this process started on an MCP confirmation, one per credential and token.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::watch;

use super::confirm::LIFE_MS;
use crate::app::archive::restore::Restoring;
use crate::app::refusal::Result;

pub type Outcome = Arc<Result<Restoring>>;
pub type Watching = watch::Receiver<Option<Outcome>>;

struct Entry {
    outcome: Watching,
    keep_until_ms: i64,
}

#[derive(Default)]
pub struct Restores {
    held: Mutex<HashMap<String, Entry>>,
}

/// A restore this process starts, or the one that already holds its key.
pub enum Begun {
    Started(watch::Sender<Option<Outcome>>),
    Running(Watching),
}

impl Restores {
    fn held(&self) -> std::sync::MutexGuard<'_, HashMap<String, Entry>> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn sweep(held: &mut HashMap<String, Entry>, now_ms: i64) {
        held.retain(|_, entry| match entry.outcome.borrow().as_ref() {
            Some(_) => entry.keep_until_ms > now_ms,
            // The restore's task ended without an outcome: a panic or a shutdown.
            None => entry.outcome.has_changed().is_ok(),
        });
    }

    pub fn find(&self, key: &str, now_ms: i64) -> Option<Watching> {
        let mut held = self.held();
        Self::sweep(&mut held, now_ms);
        held.get(key).map(|entry| entry.outcome.clone())
    }

    /// Holds a restore under `key` until at least `expires_at_ms`, unless one already holds it.
    pub fn begin(&self, key: &str, expires_at_ms: i64, now_ms: i64) -> Begun {
        let mut held = self.held();
        Self::sweep(&mut held, now_ms);
        if let Some(entry) = held.get(key) {
            return Begun::Running(entry.outcome.clone());
        }
        let (sender, outcome) = watch::channel(None);
        held.insert(
            key.to_string(),
            Entry {
                outcome,
                keep_until_ms: expires_at_ms,
            },
        );
        Begun::Started(sender)
    }

    /// Keeps a finished restore's outcome for as long as a fresh token would last.
    pub fn finished(&self, key: &str, now_ms: i64) {
        if let Some(entry) = self.held().get_mut(key) {
            entry.keep_until_ms = entry.keep_until_ms.max(now_ms.saturating_add(LIFE_MS));
        }
    }

    pub fn forget(&self, key: &str, watched: &Watching) {
        // Only the restore `watched` watches: another may have started under the key since.
        let mut held = self.held();
        if held
            .get(key)
            .is_some_and(|entry| entry.outcome.same_channel(watched))
        {
            held.remove(key);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_key_holds_one_restore_until_its_outcome_outlives_the_token() {
        let restores = Restores::default();
        let Begun::Started(sender) = restores.begin("a", 1_000, 0) else {
            panic!("the first restore did not start");
        };
        assert!(matches!(restores.begin("a", 1_000, 10), Begun::Running(_)));
        assert!(
            restores.find("a", 5_000).is_some(),
            "a running restore was swept"
        );
        sender
            .send(Some(Arc::new(Ok(Restoring::Done(json!({}))))))
            .unwrap();
        restores.finished("a", 5_000);
        assert!(restores.find("a", 5_000 + LIFE_MS - 1).is_some());
        assert!(restores.find("a", 5_000 + LIFE_MS).is_none());
        assert!(matches!(
            restores.begin("a", 1_000, 5_000 + LIFE_MS),
            Begun::Started(_)
        ));
    }

    fn started(restores: &Restores) -> watch::Sender<Option<Outcome>> {
        let Begun::Started(sender) = restores.begin("a", 1_000, 0) else {
            panic!("the restore did not start");
        };
        sender
    }

    #[test]
    fn a_forgotten_restore_lets_its_key_start_again() {
        let restores = Restores::default();
        let sender = started(&restores);
        restores.forget("a", &sender.subscribe());
        assert!(restores.find("a", 0).is_none());
        assert!(matches!(restores.begin("a", 1_000, 0), Begun::Started(_)));
    }

    #[test]
    fn forgetting_a_refused_restore_leaves_the_one_started_after_it() {
        let restores = Restores::default();
        let first = started(&restores);
        let x = restores.find("a", 0).unwrap();
        let y = restores.find("a", 0).unwrap();
        first
            .send(Some(Arc::new(Err(crate::app::refusal::Refusal::internal(
                "refused",
            )))))
            .unwrap();
        restores.forget("a", &x);
        let _second = started(&restores);
        restores.forget("a", &y);
        assert!(
            matches!(restores.begin("a", 1_000, 0), Begun::Running(_)),
            "a watcher of the refused restore removed the running one"
        );
    }

    #[test]
    fn a_restore_whose_task_ended_without_an_outcome_is_swept() {
        let restores = Restores::default();
        drop(started(&restores));
        assert!(restores.find("a", 0).is_none());
    }

    #[test]
    fn a_finished_restore_is_kept_after_its_task_ends() {
        let restores = Restores::default();
        let sender = started(&restores);
        sender
            .send(Some(Arc::new(Ok(Restoring::Done(json!({}))))))
            .unwrap();
        restores.finished("a", 0);
        drop(sender);
        assert!(restores.find("a", 1).is_some());
    }
}
