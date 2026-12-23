//! A write is on the drive before it is sent. A power cut that takes back a create the server holds takes its binding too, so the next scan sends the file again as another item.

use crate::error::CoreError;
use crate::model::QueuedWrite;
use crate::{Core, Result, reclaim, row_writes, store};

/// What the last full flush covered. A write's queue number is never given again, but a write can take a new key or have its body decided as it is sent, and keeps its number.
#[derive(Default)]
pub(crate) struct Flushed {
    seq: i64,
    changes: usize,
}

#[cfg(test)]
type FlushHook = Box<dyn Fn()>;

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_AFTER_FLUSH: std::cell::RefCell<Option<FlushHook>> =
        const { std::cell::RefCell::new(None) };
}

impl Core {
    /// Called with the writes about to be sent and what marks them sent committed. One flush covers everything committed before it, so a drain makes one for each time writes were queued, given a new key or had a body decided, however many it sends.
    pub(super) fn flush_before_sending<'a>(
        &self,
        conn: &rusqlite::Connection,
        writes: impl IntoIterator<Item = &'a QueuedWrite>,
    ) -> Result<()> {
        let mut flushed = self.flushed.lock().map_err(|_| CoreError::poisoned())?;
        let changes = row_writes::changed_in_place();
        if flushed.changes == changes && writes.into_iter().all(|write| write.seq <= flushed.seq) {
            return Ok(());
        }
        let seq = store::queue_seq(conn)?;
        reclaim::flush_log(conn)?;
        *flushed = Flushed { seq, changes };
        #[cfg(test)]
        TEST_AFTER_FLUSH.with_borrow(|hook| {
            if let Some(hook) = hook {
                hook();
            }
        });
        Ok(())
    }
}
