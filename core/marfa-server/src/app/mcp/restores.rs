//! The restores confirmed through MCP that this process started, so a call that outlasts its
//! wait, or repeats a confirmation, answers the one restore that confirmation started.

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
        held.retain(|_, entry| entry.outcome.borrow().is_none() || entry.keep_until_ms > now_ms);
    }

    pub fn find(&self, key: &str, now_ms: i64) -> Option<Watching> {
        let mut held = self.held();
        Self::sweep(&mut held, now_ms);
        held.get(key).map(|entry| entry.outcome.clone())
    }

    /// Holds a restore under `key` at least until its token expires at `expires_at_ms`, unless
    /// one already holds it.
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

    pub fn forget(&self, key: &str) {
        self.held().remove(key);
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

    #[test]
    fn a_forgotten_restore_lets_its_key_start_again() {
        let restores = Restores::default();
        let _sender = restores.begin("a", 1_000, 0);
        restores.forget("a");
        assert!(restores.find("a", 0).is_none());
        assert!(matches!(restores.begin("a", 1_000, 0), Begun::Started(_)));
    }
}
