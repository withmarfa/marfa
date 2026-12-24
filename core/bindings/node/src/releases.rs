use std::sync::Arc;

use napi::bindgen_prelude::*;
use napi_derive::napi;

use crate::{BlockedReason, MarfaCore, QueuedWrite, count, failure, queued, record, rethrown};

pub struct Withdraw {
    core: Arc<marfa_core::Core>,
    id: String,
    failed: Option<marfa_core::CoreError>,
}

#[napi]
impl Task for Withdraw {
    type Output = Vec<String>;
    type JsValue = Vec<String>;

    fn reject(&mut self, env: Env, error: Error) -> Result<Self::JsValue> {
        Err(rethrown(env, self.failed.take(), error))
    }

    fn compute(&mut self) -> Result<Self::Output> {
        self.core
            .withdraw(&self.id)
            .map_err(|error| record(&mut self.failed, error))
    }

    fn resolve(&mut self, _: Env, taken: Self::Output) -> Result<Self::JsValue> {
        Ok(taken)
    }
}

pub struct Discard {
    core: Arc<marfa_core::Core>,
    id: String,
    failed: Option<marfa_core::CoreError>,
}

#[napi]
impl Task for Discard {
    type Output = bool;
    type JsValue = bool;

    fn reject(&mut self, env: Env, error: Error) -> Result<Self::JsValue> {
        Err(rethrown(env, self.failed.take(), error))
    }

    fn compute(&mut self) -> Result<Self::Output> {
        self.core
            .discard(&self.id)
            .map_err(|error| record(&mut self.failed, error))
    }

    fn resolve(&mut self, _: Env, taken: Self::Output) -> Result<Self::JsValue> {
        Ok(taken)
    }
}

pub struct TakeAnswered {
    core: Arc<marfa_core::Core>,
    failed: Option<marfa_core::CoreError>,
}

#[napi]
impl Task for TakeAnswered {
    type Output = Vec<marfa_core::QueuedWrite>;
    type JsValue = Vec<QueuedWrite>;

    fn reject(&mut self, env: Env, error: Error) -> Result<Self::JsValue> {
        Err(rethrown(env, self.failed.take(), error))
    }

    fn compute(&mut self) -> Result<Self::Output> {
        self.core
            .take_answered()
            .map_err(|error| record(&mut self.failed, error))
    }

    fn resolve(&mut self, env: Env, taken: Self::Output) -> Result<Self::JsValue> {
        taken.into_iter().map(|write| queued(env, write)).collect()
    }
}

#[napi]
impl MarfaCore {
    /// Sends a blocked or dead write again.
    /// It keeps its idempotency key unless it was blocked `key_spent`, `conflict_unresolved` or `ancestor_unavailable`, which go under a fresh one. Answers whether the row was one a release applies to.
    #[napi]
    pub fn release(&self, env: Env, id: String) -> Result<bool> {
        self.inner.release(&id).map_err(|error| failure(env, error))
    }

    /// Releases the named write only while it is blocked for the given reason.
    #[napi]
    pub fn release_if_blocked(&self, env: Env, id: String, reason: BlockedReason) -> Result<bool> {
        self.inner
            .release_if_blocked(&id, reason.into())
            .map_err(|error| failure(env, error))
    }

    /// Releases every write blocked for one reason, and says how many.
    #[napi]
    pub fn release_reason(&self, env: Env, reason: BlockedReason) -> Result<i64> {
        let released = self
            .inner
            .release_reason(reason.into())
            .map_err(|error| failure(env, error))?;
        Ok(count(released as u64))
    }

    /// Reads rows back off the JavaScript thread; returns every withdrawn ID.
    #[napi(ts_return_type = "Promise<string[]>")]
    pub fn withdraw(&self, id: String) -> AsyncTask<Withdraw> {
        AsyncTask::new(Withdraw {
            core: Arc::clone(&self.inner),
            id,
            failed: None,
        })
    }

    /// Clears the writes the server has answered, and says how many went.
    /// A refused write that carried content stays until it is discarded.
    #[napi]
    pub fn forget_answered(&self, env: Env) -> Result<i64> {
        Ok(count(
            self.inner
                .forget_answered()
                .map_err(|error| failure(env, error))? as u64,
        ))
    }

    /// Clears only the named writes, under the rules `forgetAnswered` keeps, and says how many went.
    /// An id that names no write, or one not answered, is ignored.
    #[napi]
    pub fn forget_answered_ids(&self, env: Env, ids: Vec<String>) -> Result<i64> {
        Ok(count(
            self.inner
                .forget_answered_ids(&ids)
                .map_err(|error| failure(env, error))? as u64,
        ))
    }

    /// Clears what `forgetAnswered` clears and returns each write it took, as `queue` showed it, in one step: two callers taking at once never both get one answer, and none is cleared unreturned.
    /// A refused write that carried content stays until it is discarded.
    #[napi(ts_return_type = "Promise<Array<QueuedWrite>>")]
    pub fn take_answered(&self) -> AsyncTask<TakeAnswered> {
        AsyncTask::new(TakeAnswered {
            core: Arc::clone(&self.inner),
            failed: None,
        })
    }

    /// Takes a refused write out of the queue, with the content it carried.
    /// Answers whether the row was one a discard takes: refused, and with no write still waiting on it, or a create refused onto a row its natural key names that no read has found.
    /// In a synced directory's store, the next pull then writes the item over the file, or removes the file where its item has left the folder.
    #[napi(ts_return_type = "Promise<boolean>")]
    pub fn discard(&self, id: String) -> AsyncTask<Discard> {
        AsyncTask::new(Discard {
            core: Arc::clone(&self.inner),
            id,
            failed: None,
        })
    }
}
