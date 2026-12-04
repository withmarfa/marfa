//! The Node-facing shape of `marfa_core`.

mod catalog;
mod errors;
pub mod filters;
mod folders;
mod links;
mod removal;
mod subscription;
mod tables;
mod views;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

pub use catalog::{
    EdgeType, EdgeWrittenFrom, ItemType, ServerCatalog, TypeField, TypeOrigin, TypePlugin,
};
use catalog::{edge_type, item_type};
use errors::{describe, error_object, error_value, failure, record, rethrown};
pub use files::{
    Attach, Attached, Attachment, Attachments, FetchBlob, FetchKept, FileBudget, FileBudgetKind,
    FileCache, KeptFetch, NotHeld, NotHeldReason, PutBlob, Thumbnail,
};
pub use links::{LinkCandidates, LinkPart, LinkParts, LinkState, link_parts};
use napi::bindgen_prelude::*;
use napi_derive::napi;
pub use queue::{
    BlockedReason, Drain, DrainReport, DrainVerdict, FieldRefusal, GrantKind, GrantLevel,
    LastFailure, MissingGrant, QueuedWrite, Refusal, RequestLimit, RowConflict, Verdict, WriteKind,
};
use queue::{queued, report_of};
use reads::item;
pub use reads::{
    Completeness, Edge, Found, Handle, Hydration, Item, ItemDisplay, ItemDisplayInput, ItemState,
    ListFilters, Listing, ReadServerCatalog, SearchFilters, SearchHit, Sort, SortDirection, Status,
    Tier,
};
pub use releases::{Discard, TakeAnswered, Withdraw};
pub use subscription::{Change, Subscription};
use subscription::{Ending, Telling, Told, told_by};
pub use sync::{
    CatchUp, CatchUpReport, Hydrate, HydrateReport, Pin, PinReport, SliceTier, UnregisteredType,
};
use writes::object;
pub use writes::{Draft, EdgeDraft, EdgeEdit, EdgeEnd, EdgeMove, Edit};

/// An unsent write with the kind and verdict recorded by the store's build.
#[napi(object)]
pub struct UnsentWrite {
    pub id: String,
    /// As the store names it, which may be a kind this build does not send.
    pub kind: String,
    pub item_id: Option<String>,
    /// The body it sends, as the store holds it.
    pub body: String,
    /// Omitted while waiting; otherwise the verdict recorded by the store.
    pub verdict: Option<String>,
}

/// The writes a store holds that the server has not taken, and the confirmation `removeStore` takes to lose exactly these.
#[napi(object)]
pub struct UnsentWrites {
    /// In queue order.
    pub writes: Vec<UnsentWrite>,
    /// Opaque; pass it to `removeStore` unchanged.
    pub confirmation: String,
}

/// What `setAsideDamaged` did.
#[napi(object)]
pub struct SetAside {
    /// Where the damaged store now is, with its logs beside it.
    pub set_aside: String,
    /// The writes the new store holds that the server has not taken.
    pub carried: i64,
    /// The writes found in the old queue that could not be read.
    pub unread: i64,
    /// The id of each unread write whose id could be read.
    pub unread_ids: Vec<String>,
    /// Whether every write the old queue holds was found, and every record that decides how a carried write is sent, and of the bytes an earlier set-aside keeps, was read; where not, or where a write did not read, the store set aside may hold more, and every byte the cache held as it was set aside stays until that store is removed or moved from where the set-aside put it.
    pub whole: bool,
    /// The carried writes held blocked `record_unread`, because a record that decides how each is sent could not be read; release one to send it without that record.
    /// Where the store is built from another instance than the one the write was made for, or that one cannot be told, a release holds it `instance_changed` instead.
    pub record_unread: i64,
}

fn count(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn server_of(url: Option<String>, key: Option<String>) -> Result<Option<marfa_core::Server>> {
    match (url, key) {
        (Some(url), Some(key)) => Ok(Some(marfa_core::Server { url, key })),
        (None, None) => Ok(None),
        _ => Err(Error::new(
            napi::Status::InvalidArg,
            "url and key go together",
        )),
    }
}

/// A local copy of a slice of one server.
#[napi]
pub struct MarfaCore {
    inner: Arc<marfa_core::Core>,
}

/// Raised to end a `hydrate`, `catchUp` or `drain` it was given to, soon after, with an error coded `canceled`.
/// What the call had taken is consistent: an unfinished hydration answers lists and searches marked partial, a catch-up keeps the cursor it reached, and a drain leaves what it had not sent queued. A raised `Stop` stays raised, so a call given one afterwards ends at once.
#[napi]
pub struct Stop {
    flag: Arc<AtomicBool>,
}

#[napi]
impl Stop {
    #[napi(constructor)]
    pub fn new() -> Stop {
        Stop {
            flag: Arc::new(AtomicBool::new(false)),
        }
    }

    #[napi]
    pub fn raise(&self) {
        self.flag.store(true, Ordering::Relaxed);
    }
}

impl Default for Stop {
    fn default() -> Self {
        Stop::new()
    }
}

fn flag_of(stop: Option<&Stop>) -> Arc<AtomicBool> {
    stop.map_or_else(
        || Arc::new(AtomicBool::new(false)),
        |stop| Arc::clone(&stop.flag),
    )
}

#[napi]
impl MarfaCore {
    /// Opens a store another process writes, to read it only: never the writer, never a write, and a path with no store is refused.
    #[napi(factory)]
    pub fn open_reader(env: Env, path: String) -> Result<MarfaCore> {
        let core = marfa_core::Core::open_reader(path).map_err(|error| failure(env, error))?;
        Ok(MarfaCore {
            inner: Arc::new(core),
        })
    }

    /// A number that moves each time another process saves to the store.
    #[napi]
    pub fn data_version(&self, env: Env) -> Result<i64> {
        self.inner
            .data_version()
            .map_err(|error| failure(env, error))
    }

    /// Holds the event stream open on a thread of its own and applies each
    /// event as it arrives: `onChange` for each change, then `onEnd` once, with
    /// the error that ended it (the same error as any call throws), or null
    /// where it was stopped. Neither callback keeps the process alive.
    ///
    /// An `onChange` that throws ends the follow, and `onEnd` is given an error
    /// whose `code` is `listener_threw` and whose message says what it threw.
    ///
    /// Each time it tells `serverReachable` with work queued for a drain, it
    /// drains once, after any drain under way, and tells `queueDrained` or
    /// `queueNotDrained`; `onEnd` follows that drain's end.
    ///
    /// `toldUnreachable` says the caller was last told `serverUnreachable` by
    /// an earlier follow: this one tells `serverReachable` when a stream first
    /// takes an event or goes live, and does not tell `serverUnreachable` again
    /// before.
    #[napi(
        ts_args_type = "onChange: (change: Change) => void, onEnd: (error: (Error & { code: string }) | null) => void, toldUnreachable?: boolean"
    )]
    pub fn follow(
        &self,
        env: Env,
        on_change: Function<Change, ()>,
        on_end: Function<Option<Unknown<'static>>, ()>,
        told_unreachable: Option<bool>,
    ) -> Result<Subscription> {
        let told_unreachable = told_unreachable.unwrap_or(false);
        let stop = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&stop);
        let tell = told_by(env, on_change, on_end, move || {
            flag.store(true, Ordering::Relaxed)
        })?;
        let flag = Arc::clone(&stop);
        let core = Arc::clone(&self.inner);
        std::thread::spawn(move || {
            let result = core.follow(&flag, told_unreachable, |change| {
                tell(Told::Change(change.into()));
            });
            // Let go of the store before saying so: an `onEnd` that opens it
            // again must find the writer's role free.
            drop(core);
            tell(Told::End(result.err()));
        });
        Ok(Subscription {
            ending: Ending::Flag(stop),
        })
    }

    /// Adds a listener to this store's watch, and starts it if it was idle.
    /// However many listeners there are, one source runs: a writer with a
    /// server holds the event stream and tells what `follow` tells, and a
    /// reading handle tells `saved` each time another process saves.
    ///
    /// A hydration or catch-up takes the stream for its duration and gives it
    /// back, and no listener is told of the gap.
    ///
    /// `onChange` is called for each change after the listener joins, which is
    /// first told the outage or failure that holds then; `onEnd` is called
    /// once, last, when the subscription stops, with null, or with the error
    /// that removed the listener.
    ///
    /// A request that reaches the server tells `serverReachable` to a listener
    /// that was told it did not: the follow's, a hydration's or catch-up's that
    /// succeeded, or a drain's that answered a write.
    ///
    /// A follow that fails ends no listener: each is told `watchFailed` once,
    /// and no stream is held until the next hydration or catch-up.
    ///
    /// The first stream the watch has after the server was lost, or after a
    /// drain left a write undelivered, is drained to once, and the drain is
    /// told as `follow` tells it.
    ///
    /// An `onChange` that throws ends its listener, and `onEnd` is given an
    /// error whose `code` is `listener_threw`. Throws `no_server` for a writer
    /// with no server.
    ///
    /// `toldUnreachable` says the listener was last told `serverUnreachable`
    /// by an earlier watch: it is told `serverReachable` once the server is
    /// reached, and not `serverUnreachable` again before.
    #[napi(
        ts_args_type = "onChange: (change: Change) => void, onEnd: (error: (Error & { code: string }) | null) => void, toldUnreachable?: boolean"
    )]
    pub fn watch(
        &self,
        env: Env,
        on_change: Function<Change, ()>,
        on_end: Function<Option<Unknown<'static>>, ()>,
        told_unreachable: Option<bool>,
    ) -> Result<Subscription> {
        let leaving: Arc<OnceLock<Arc<marfa_core::Listening>>> = Arc::new(OnceLock::new());
        let leave = Arc::clone(&leaving);
        let tell = told_by(env, on_change, on_end, move || {
            if let Some(listening) = leave.get() {
                listening.stop();
            }
        })?;
        let listening = self
            .inner
            .watch(told_unreachable.unwrap_or(false), Arc::new(Telling(tell)))
            .map_err(|error| failure(env, error))?;
        let listening = Arc::new(listening);
        let _ = leaving.set(Arc::clone(&listening));
        Ok(Subscription {
            ending: Ending::Listening(listening),
        })
    }

    /// Only the writer creates a missing store. Omit both `url` and `key` for offline use.
    #[napi(factory)]
    pub fn open(
        env: Env,
        path: String,
        url: Option<String>,
        key: Option<String>,
    ) -> Result<MarfaCore> {
        let core = marfa_core::Core::open(path, server_of(url, key)?)
            .map_err(|error| failure(env, error))?;
        Ok(MarfaCore {
            inner: Arc::new(core),
        })
    }

    /// Replaces the store at `path` that `open` refuses with `wrong_schema` by an empty one, and opens it.
    /// Refuses with `reading_handle` while another process writes the store, with `wrong_schema` and its `unsent` count while it holds a write the server has not taken, and with `invalid` where `open` would not refuse it, leaving the store as it is. The new store keeps only the old store's file budget, so pins are lost.
    #[napi(factory)]
    pub fn replace_refused(
        env: Env,
        path: String,
        url: Option<String>,
        key: Option<String>,
    ) -> Result<MarfaCore> {
        let core = marfa_core::Core::replace_refused(path, server_of(url, key)?)
            .map_err(|error| failure(env, error))?;
        Ok(MarfaCore {
            inner: Arc::new(core),
        })
    }

    /// Removes the store at `path`: the store, its log, the bytes it fetched
    /// and its writer lock, and nothing else beside it, unlinking a symbolic
    /// link at any of those names rather than what it leads to.
    ///
    /// A store of any schema is removed, including one `open` refuses with
    /// `wrong_schema`. Close every `MarfaCore` on the store first.
    ///
    /// `confirmation` is the one `readUnsent` gave with the writes the person
    /// was shown and agreed to lose.
    ///
    /// Refuses with `unsent_differs`, leaving the store as it was, unless the
    /// writes it holds that the server has not taken are those, with every
    /// field `readUnsent` shows unchanged.
    ///
    /// The refusal gives how many such writes the store holds as `unsent`,
    /// `null` where they cannot be read; such a store is never removed.
    ///
    /// Refuses with `reading_handle` while another process, or another
    /// `MarfaCore` in this one, writes the store, and with `invalid` for a
    /// folder's store.
    ///
    /// With nothing at `path`, `readUnsent` shows no writes, and removing with
    /// its confirmation takes what a removal stopped part way left there. A
    /// process that only reads the store does not stop the removal and keeps
    /// showing the old copy until it reopens.
    #[napi]
    pub fn remove_store(env: Env, path: String, confirmation: String) -> Result<()> {
        marfa_core::Core::remove_store(path, &confirmation).map_err(|error| failure(env, error))
    }

    /// Like `removeStore`, but accepts loss without a list only for an unreadable or empty queue.
    #[napi]
    pub fn remove_store_losing_all(env: Env, path: String) -> Result<()> {
        marfa_core::Core::remove_store_losing_all(path).map_err(|error| failure(env, error))
    }

    /// Lists the unsent writes of a store of any build, a refused one included, with the confirmation `removeStore` takes; see BINDINGS.md for refusals.
    #[napi]
    pub fn read_unsent(env: Env, path: String) -> Result<UnsentWrites> {
        let unsent = marfa_core::Core::read_unsent(path).map_err(|error| failure(env, error))?;
        Ok(UnsentWrites {
            writes: unsent
                .writes
                .into_iter()
                .map(|write| UnsentWrite {
                    id: write.id,
                    kind: write.kind,
                    item_id: write.item_id,
                    body: write.body,
                    verdict: write.verdict,
                })
                .collect(),
            confirmation: unsent.confirmation,
        })
    }

    /// Reads every page of the store at `path`, and checks each index against its rows.
    /// Refuses with `store_damaged` and its `unsent` count where SQLite cannot read it, `wrong_schema` where another build made it, and `reading_handle` while another process, or another `MarfaCore` in this one, writes it. Changes nothing, and reads the whole file.
    #[napi]
    pub fn check_store(env: Env, path: String) -> Result<()> {
        marfa_core::Core::check_store(path).map_err(|error| failure(env, error))
    }

    /// Sets aside the store at `path`, which `open` refuses with `store_damaged`: moves it and its logs to `<path>.damaged-<n>` beside it (beside the file a symbolic link at `path` leads to), never deleting them, and makes a new store at `path` that carries every write its queue lets be read, under its id and idempotency key, with its body, base version and verdict, and the server and instance it was built from.
    /// Close every `MarfaCore` on the store first; the new store holds no copy, so hydrate it, then drain. Refuses `invalid` for a store that opens as it is or a folder's store, `wrong_schema` for a store another build made, and `reading_handle` while another process writes it; calling again finishes one that stopped part way.
    #[napi]
    pub fn set_aside_damaged(env: Env, path: String) -> Result<SetAside> {
        let done =
            marfa_core::Core::set_aside_damaged(path).map_err(|error| failure(env, error))?;
        Ok(SetAside {
            set_aside: done.set_aside,
            carried: done.carried as i64,
            unread: done.unread as i64,
            unread_ids: done.unread_ids,
            whole: done.whole,
            record_unread: done.record_unread as i64,
        })
    }
}

// A class's methods are listed in `index.d.ts` in the order they are expanded: these modules follow the
// `impl` above in this order, and the blank lines keep rustfmt from sorting them.
mod sync;

mod reads;

mod writes;

mod queue;

mod files;

mod releases;

/// What a debug build lets a test hold and move.
/// A release build has none of it.
#[cfg(debug_assertions)]
pub mod test_controls;

#[cfg(test)]
mod errors_tests;
#[cfg(test)]
mod queue_tests;
#[cfg(test)]
mod reads_tests;
