//! SQLite keeps a page that a delete frees in the file for the next insert; only `VACUUM` writes the file again without them. It rewrites the whole store, so it runs only where the file is mostly free pages.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rusqlite::Connection;

use crate::lock::Handle;
use crate::{Core, CoreError, Mover, store, streaming_of};

/// The fewest free pages that are worth a rewrite: 4 MiB at SQLite's default
/// page size of 4 KiB.
pub(crate) const MIN_FREE_PAGES: i64 = 1024;

/// A rewrite of a file that is mostly live frees little and costs the most.
pub(crate) const MIN_FREE_SHARE: (i64, i64) = (1, 2);

pub(crate) const RETRY_AFTER_BUSY: Duration = Duration::from_secs(30);

/// Waited after a failed `VACUUM`, so a failure that stands is not met again at every pass.
pub(crate) const RETRY_AFTER_FAILURE: Duration = Duration::from_secs(15 * 60);

#[cfg(test)]
type RewriteHook = Box<dyn Fn(&mut Connection)>;

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_BEFORE_REWRITE: std::cell::RefCell<Option<RewriteHook>> =
        const { std::cell::RefCell::new(None) };
}

#[derive(Debug)]
pub(crate) enum Reclaim {
    Nothing,
    /// The rule holds and the store was not rewritten now: the copy is not a
    /// writer, is hydrating or catching up, is held by another statement or
    /// reader, is waiting out a refusal, or the caller is stopping. A later
    /// round tries again.
    Skipped,
    /// The store was rewritten without its free pages. Sizes are in bytes, as
    /// the pragmas count them; the file has shrunk too: the log was checkpointed
    /// before this is reported.
    Reclaimed {
        from: u64,
        to: u64,
    },
    Failed(CoreError),
}

pub(crate) fn due(conn: &Connection) -> Result<bool, CoreError> {
    let (pages, free) = pages(conn)?;
    let (numerator, denominator) = MIN_FREE_SHARE;
    Ok(free >= MIN_FREE_PAGES
        && free.saturating_mul(denominator) >= pages.saturating_mul(numerator))
}

fn pages(conn: &Connection) -> Result<(i64, i64), CoreError> {
    let pages = conn.query_row("PRAGMA page_count", [], |row| row.get(0))?;
    let free = conn.query_row("PRAGMA freelist_count", [], |row| row.get(0))?;
    Ok((pages, free))
}

fn bytes(conn: &Connection) -> Result<u64, CoreError> {
    let (pages, _) = pages(conn)?;
    let size: i64 = conn.query_row("PRAGMA page_size", [], |row| row.get(0))?;
    Ok(u64::try_from(pages).unwrap_or(0) * u64::try_from(size).unwrap_or(0))
}

/// As the connection's own file system reports it, so a store opened through a directory is measured in that directory.
fn file_length(conn: &Connection) -> Option<u64> {
    length_of(conn, rusqlite::ffi::SQLITE_FCNTL_FILE_POINTER)
}

/// A reset leaves the log as long as it grew until a truncating checkpoint.
fn log_length(conn: &Connection) -> Option<u64> {
    length_of(conn, rusqlite::ffi::SQLITE_FCNTL_JOURNAL_POINTER)
}

/// Every commit this connection can read is then on the drive itself: SQLite's `fsync` leaves it in the drive's cache on Apple platforms, and this asks the drive to empty that cache. A drive that cannot is given `fsync`. The descriptor is SQLite's own, because closing another on the same file drops its locks.
pub(crate) fn flush_log(conn: &Connection) -> Result<(), CoreError> {
    let synced = with_file(
        conn,
        rusqlite::ffi::SQLITE_FCNTL_JOURNAL_POINTER,
        |file, methods| {
            let sync = methods.xSync?;
            // SAFETY: `with_file` gives a live file and its own methods.
            Some(unsafe { sync(file, rusqlite::ffi::SQLITE_SYNC_FULL) })
        },
    );
    match synced {
        None | Some(rusqlite::ffi::SQLITE_OK) => Ok(()),
        Some(code) => {
            Err(rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(code), None).into())
        }
    }
}

fn length_of(conn: &Connection, op: std::ffi::c_int) -> Option<u64> {
    with_file(conn, op, |file, methods| {
        let size_of = methods.xFileSize?;
        let mut size: i64 = 0;
        // SAFETY: `with_file` gives a live file and its own methods.
        let code = unsafe { size_of(file, &mut size) };
        if code != rusqlite::ffi::SQLITE_OK {
            return None;
        }
        u64::try_from(size).ok()
    })
}

/// `None` where the store has no such file, as one held in memory has none.
fn with_file<T>(
    conn: &Connection,
    op: std::ffi::c_int,
    act: impl FnOnce(*mut rusqlite::ffi::sqlite3_file, &rusqlite::ffi::sqlite3_io_methods) -> Option<T>,
) -> Option<T> {
    let mut file: *mut rusqlite::ffi::sqlite3_file = std::ptr::null_mut();
    // SAFETY: `conn.handle()` is live for the borrow. SQLite stores the handle
    // of a file it keeps open as long as the connection in `file`, and `act`
    // is done with it and its methods before the borrow ends.
    unsafe {
        let rc = rusqlite::ffi::sqlite3_file_control(
            conn.handle(),
            c"main".as_ptr(),
            op,
            std::ptr::from_mut(&mut file).cast(),
        );
        if rc != rusqlite::ffi::SQLITE_OK {
            return None;
        }
        act(file, file.as_ref()?.pMethods.as_ref()?)
    }
}

/// In WAL mode `VACUUM` leaves the main file as long as it was until a checkpoint lands, while `page_count` already reports the new size.
fn checkpoint_owed(conn: &Connection) -> Result<bool, CoreError> {
    let Some(length) = file_length(conn) else {
        return Ok(false);
    };
    let size: i64 = conn.query_row("PRAGMA page_size", [], |row| row.get(0))?;
    let size = u64::try_from(size).unwrap_or(0);
    let threshold = u64::try_from(MIN_FREE_PAGES).unwrap_or(0) * size;
    Ok(length >= bytes(conn)?.saturating_add(threshold))
}

/// The log's file stays as long as it grew after a reset and the frame count until the next write resets it, so a log copied into the main file but not truncated counts either way; in a store not in WAL mode SQLite answers -1.
fn log_large(conn: &Connection) -> Result<bool, CoreError> {
    let size: i64 = conn.query_row("PRAGMA page_size", [], |row| row.get(0))?;
    let threshold = u64::try_from(MIN_FREE_PAGES.saturating_mul(size)).unwrap_or(0);
    if log_length(conn).is_some_and(|length| length >= threshold) {
        return Ok(true);
    }
    let log: i64 = match conn.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |row| row.get(1)) {
        Ok(log) => log,
        Err(error) if busy(&error) => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    Ok(u64::try_from(log.saturating_mul(size + WAL_FRAME_HEADER)).unwrap_or(0) >= threshold)
}

const WAL_FRAME_HEADER: i64 = 24;

const WAL_HEADER: u64 = 32;

const CONNECTION_WAIT: Duration = Duration::from_secs(5);

pub(crate) fn without_waiting<T>(
    conn: &Connection,
    work: impl FnOnce() -> Result<T, CoreError>,
) -> Result<T, CoreError> {
    conn.busy_timeout(Duration::ZERO)?;
    let result = work();
    let restored = conn.busy_timeout(CONNECTION_WAIT);
    let value = result?;
    restored?;
    Ok(value)
}

/// `true` only when all of it went: a reader holding an older view stops the checkpoint short, which SQLite reports in the result row, not as an error.
pub(crate) fn checkpointed(conn: &Connection) -> Result<bool, CoreError> {
    match conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, i64>(1)?,
            row.get::<_, i64>(2)?,
        ))
    }) {
        Ok((blocked, log, done)) => Ok(blocked == 0 && log == done),
        Err(error) if busy(&error) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn empty_log_past(conn: &Connection, pages: i64) -> Result<(), CoreError> {
    let size: i64 = conn.query_row("PRAGMA page_size", [], |row| row.get(0))?;
    let most = u64::try_from(pages * (size + WAL_FRAME_HEADER)).unwrap_or(0) + WAL_HEADER;
    if log_length(conn).is_none_or(|length| length <= most) {
        return Ok(());
    }
    without_waiting(conn, || {
        // The truncating checkpoint shuts other writers out for as long as it runs, so the copying and its flushes go before it.
        conn.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |_| Ok(()))?;
        checkpointed(conn).map(drop)
    })
}

fn busy(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
    )
}

impl Core {
    /// It never waits and never fails its caller: whatever stands in the way is a `Skipped` or a `Failed`. Judged from the store's state alone, so a copy that let its rows go earlier is reclaimed too.
    pub(crate) fn reclaim_space(&self, stopping: &AtomicBool) -> Reclaim {
        if self.handle() != Handle::Writer || stopping.load(Ordering::SeqCst) {
            return Reclaim::Skipped;
        }
        if self.reclaim_held_until.lock().map_or(true, |until| {
            until.is_some_and(|at| crate::clock::now() < at)
        }) {
            return Reclaim::Skipped;
        }
        if matches!(
            streaming_of(&self.streaming).holder,
            Some(Mover::Hydration | Mover::CatchUp | Mover::Fill)
        ) {
            return Reclaim::Skipped;
        }
        // Not `conn()`, which waits: a step of the follow that holds the
        // connection is not held up by this.
        let Ok(mut conn) = self.conn.try_lock() else {
            return Reclaim::Skipped;
        };
        match self.reclaim_in(&mut conn) {
            Ok(reclaim) => reclaim,
            Err(error) => {
                self.hold_off(RETRY_AFTER_FAILURE);
                Reclaim::Failed(error)
            }
        }
    }

    fn reclaim_in(&self, conn: &mut Connection) -> Result<Reclaim, CoreError> {
        let owed = checkpoint_owed(conn)? || without_waiting(conn, || log_large(conn))?;
        let rewrite = due(conn)?;
        if !owed && !rewrite {
            return Ok(Reclaim::Nothing);
        }
        // `VACUUM` is refused inside a transaction, and a store whose
        // hydration has not finished is the hydration's to change.
        if !conn.is_autocommit() || !store::hydration_complete(conn)? {
            return Ok(Reclaim::Skipped);
        }
        let from = file_length(conn).map_or_else(|| bytes(conn), Ok)?;
        // A reader of the store, or a statement of this process, is a try for
        // later: waiting, in the rewrite or in the checkpoint, would hold up
        // the watch and everything else that waits for the connection.
        #[cfg(test)]
        if rewrite {
            TEST_BEFORE_REWRITE.with(|hook| {
                if let Some(hook) = hook.borrow().as_ref() {
                    hook(conn);
                }
            });
        }
        let finished = without_waiting(conn, || {
            if rewrite && let Err(error) = conn.execute_batch("VACUUM") {
                return if busy(&error) {
                    Ok(None)
                } else {
                    Err(error.into())
                };
            }
            checkpointed(conn).map(Some)
        })?;
        // `None`: the rewrite was refused for want of the store. `Some(false)`:
        // the rewrite is in the log, and a reader that still holds an older
        // view keeps the checkpoint from finishing. The file has not shrunk,
        // so nothing is reported; the file is still longer than its pages, so
        // a later round, of this writer or the next, makes the checkpoint.
        if finished != Some(true) {
            self.hold_off(RETRY_AFTER_BUSY);
            return Ok(Reclaim::Skipped);
        }
        // A log truncated beside a file that did not shrink is not reported:
        // the rule is false now, and the watch has nothing to tell.
        let to = file_length(conn).map_or_else(|| bytes(conn), Ok)?;
        Ok(if to < from {
            Reclaim::Reclaimed { from, to }
        } else {
            Reclaim::Nothing
        })
    }

    fn hold_off(&self, wait: Duration) {
        if let Ok(mut until) = self.reclaim_held_until.lock() {
            *until = Some(crate::clock::now() + wait);
        }
    }
}
