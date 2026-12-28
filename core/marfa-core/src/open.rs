use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::Connection;

use crate::directory_vfs;
use crate::files::{keep_relocated_origin, write_down_renewals};
use crate::{
    Core, CoreError, DEFAULT_CATCH_UP_IDLE, Handle, INCOMING_GRACE, Result, Server, SetAside,
    UnsentWrite, UnsentWrites, blob, damage, directory, file_cache, http, lock, owner_only,
    remove_name, store, streams::Stream, watch,
};

impl Core {
    #[cfg(test)]
    pub(crate) fn open_directory(
        state: &directory::Directory,
        store_label: &Path,
        server: Option<Server>,
    ) -> Result<Core> {
        let lock = Arc::new(Self::claim_directory(state)?);
        Self::open_claimed(state, store_label, server, lock)
    }

    #[cfg(unix)]
    pub(crate) fn claim_directory(state: &directory::Directory) -> Result<lock::WriterLock> {
        lock::WriterLock::claim_directory(&directory_vfs::DirectoryVfs::new(state.file())?)
    }

    #[cfg(unix)]
    pub(crate) fn open_claimed(
        state: &directory::Directory,
        store_label: &Path,
        server: Option<Server>,
        lock: Arc<lock::WriterLock>,
    ) -> Result<Core> {
        damage::refuse_emptied_in(state, store_label)?;
        let vfs = directory_vfs::DirectoryVfs::new(state.file())?;
        let writer = lock.handle() == Handle::Writer;
        let (conn, cache) = if writer {
            let cache = blob::Cache::anchored(state, store_label, true)?;
            (store::open_directory(&vfs, store_label)?, cache)
        } else {
            // A blob folder error must not hide a schema mismatch from folder status.
            let conn = store::read_directory(&vfs, store_label)?;
            (conn, blob::Cache::anchored(state, store_label, false)?)
        };
        Self::from_connection(conn, server, lock, Some(cache)).map(Core::swept)
    }

    #[cfg(unix)]
    pub(crate) fn read_directory(state: &directory::Directory, store_label: &Path) -> Result<Core> {
        Self::open_claimed(
            state,
            store_label,
            None,
            Arc::new(lock::WriterLock::reader()),
        )
    }

    #[cfg(not(unix))]
    pub(crate) fn claim_directory(_state: &directory::Directory) -> Result<lock::WriterLock> {
        Err(CoreError::Invalid(
            "folder directory capabilities are unavailable on this platform".into(),
        ))
    }

    #[cfg(not(unix))]
    pub(crate) fn open_claimed(
        _state: &directory::Directory,
        _store_label: &Path,
        _server: Option<Server>,
        _lock: Arc<lock::WriterLock>,
    ) -> Result<Core> {
        Err(CoreError::Invalid(
            "folder directory capabilities are unavailable on this platform".into(),
        ))
    }

    #[cfg(not(unix))]
    pub(crate) fn read_directory(
        _state: &directory::Directory,
        _store_label: &Path,
    ) -> Result<Core> {
        Err(CoreError::Invalid(
            "folder directory capabilities are unavailable on this platform".into(),
        ))
    }

    /// Only the writer creates a missing store; the first request to a changed origin verifies the recorded instance.
    pub fn open(path: impl AsRef<Path>, server: Option<Server>) -> Result<Core> {
        let given = path.as_ref();
        let path = &lock::linked(given)?;
        // Claimed before the store is opened: a second opener that read the
        // store first would act as a writer until it found out it was not.
        let lock = lock::WriterLock::claim(Some(path))?;
        let cache = blob::Cache::beside(path);
        let conn = if lock.handle() == Handle::Writer {
            damage::refuse_unfinished(path)?;
            owner_only(path)?;
            store::open(path)?
        } else {
            store::open_to_read(path)?
        };
        Self::from_connection(conn, server, Arc::new(lock), Some(cache))
            .map(Core::swept)
            .map_err(|error| damage::at_path(error, given))
    }

    /// Reads every page of the store at `path` and checks each index against its rows, so it takes longer the larger the store. Refuses with `StoreDamaged`, `WrongSchema` or `ReadingHandle`.
    pub fn check_store(path: impl AsRef<Path>) -> Result<()> {
        let given = path.as_ref();
        let path = &lock::linked(given)?;
        let lock = lock::WriterLock::claim(Some(path))?;
        lock.refuse_unless_writer()?;
        if path.symlink_metadata().is_err() {
            return Err(CoreError::Invalid(format!(
                "{} holds no store to check",
                given.display()
            )));
        }
        damage::check(path)
    }

    /// The writes the store at `path` holds that the server has not taken, whatever build made it, with the confirmation `remove_store` takes to lose exactly these. Refuses with `ReadingHandle`, `StoreDamaged` or `Store`.
    pub fn read_unsent(path: impl AsRef<Path>) -> Result<UnsentWrites> {
        let given = path.as_ref();
        let path = &lock::linked(given)?;
        // A store made after this check is still guarded by the confirmation.
        if path.symlink_metadata().is_err() && lock::lock_path(path).symlink_metadata().is_err() {
            damage::refuse_unfinished(path)?;
            return Ok(UnsentWrites {
                confirmation: store::confirmation(&[]),
                writes: Vec::new(),
            });
        }
        // Here, not in `claim_unsent`, so a removal losing all still takes it.
        damage::refuse_emptied(path)?;
        let writes = match Self::claim_unsent(path, false)? {
            Unsent::Held(_, writes) => writes,
            Unsent::NoFolder => Some(Vec::new()),
        };
        let writes = writes.ok_or_else(|| {
            CoreError::Store(format!(
                "the queue of {} cannot be read: set it aside if it is damaged (`marfa device set-aside`, or `setAsideDamaged` in a binding), which names each write it cannot read",
                given.display()
            ))
        })?;
        Ok(UnsentWrites {
            confirmation: store::confirmation(&writes),
            writes,
        })
    }

    fn claim_unsent(path: &Path, refuse_folders: bool) -> Result<Unsent> {
        let holder = path
            .parent()
            .filter(|holder| !holder.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        if !holder.is_dir() {
            return Ok(Unsent::NoFolder);
        }
        let path = &lock::linked(path)?;
        let lock = lock::WriterLock::claim(Some(path))?;
        lock.refuse_unless_writer()?;
        if refuse_folders {
            store::refuse_folders(path)?;
        }
        // The missing store a stopped set-aside leaves is no store with no writes.
        damage::refuse_unfinished(path)?;
        let writes = match path.metadata() {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(Vec::new()),
            _ => store::removal_writes(path),
        };
        Ok(Unsent::Held(lock, writes))
    }

    /// Moves a store SQLite cannot read to `<store>.damaged-<n>`, never deleting it, and makes a new store at `path` carrying every write the old queue lets be read. The new store holds no copy: a drain sends nothing until it is hydrated.
    /// Refuses with `Invalid`, `WrongSchema` or `ReadingHandle`; a set-aside that stopped part way is finished by asking again.
    pub fn set_aside_damaged(path: impl AsRef<Path>) -> Result<SetAside> {
        let path = &lock::linked(path.as_ref())?;
        let lock = lock::WriterLock::claim(Some(path))?;
        lock.refuse_unless_writer()?;
        damage::set_aside(path)
    }

    fn swept(self) -> Core {
        if self.handle() != Handle::Writer {
            return self;
        }
        // Left to a later open where it fails: it commits the floor with the
        // rows it lets go, so a failed run leaves both as they were.
        if let Ok(conn) = self.conn() {
            let _ = store::prune_edge_changes(&conn, store::EDGE_CHANGES_KEPT);
        }
        if let Some(cache) = &self.cache {
            let attachments = self
                .conn()
                .ok()
                .and_then(|conn| store::kept_attachments(&conn).ok());
            cache.sweep_incoming(INCOMING_GRACE, attachments.as_ref());
            if let Ok(conn) = self.conn() {
                let _ = damage::forget_gone_keeps(&conn, |name| cache.beside_store(name));
            }
        }
        self
    }

    /// Replaces a store `open` refuses with `wrong_schema` by an empty one of this build's shape and opens it as the writer, so what only the old store held, such as pins, is lost: read it first. The file budget setting and the blob cache are kept.
    /// Refuses with `Invalid` or `StoreDamaged`, and while another process holds the writer role or the store holds a write the server has not taken.
    pub fn replace_refused(path: impl AsRef<Path>, server: Option<Server>) -> Result<Core> {
        let given = path.as_ref();
        let path = &lock::linked(given)?;
        // Held from the count to the returned core, so no write can be
        // queued between the count and the replacement.
        let lock = lock::WriterLock::claim(Some(path))?;
        lock.refuse_unless_writer()?;
        // A server `open` would refuse is refused here, before the store goes.
        if let Some(server) = &server {
            http::Http::new(&server.url, &server.key)?;
        }
        store::refuse_folders(path)?;
        damage::refuse_unfinished(path)?;
        if path.symlink_metadata().is_err() {
            return Err(CoreError::Invalid(format!(
                "{} holds no store to replace",
                given.display()
            )));
        }
        match store::refusal(path)? {
            Some(CoreError::WrongSchema {
                unsent: Some(0), ..
            }) => {}
            Some(refused) => return Err(refused),
            None => {
                return Err(CoreError::Invalid(format!(
                    "{} opens as it is, so there is nothing to replace",
                    given.display()
                )));
            }
        }
        let budget = store::refused_file_budget(path);
        let conn = store::replace(path)?;
        // The budget is a setting the new store can do without, so a write
        // that fails leaves the default and does not undo a replacement
        // that is done.
        if let Some(setting) = budget
            && let Some(text) = setting.to_stored()
        {
            let _ = store::meta_set(&conn, file_cache::META_BUDGET, &text);
        }
        let cache = blob::Cache::beside(path);
        Self::from_connection(conn, server, Arc::new(lock), Some(cache)).map(Core::swept)
    }

    /// Removes the store file, its logs, the folder of fetched bytes beside it and its writer lock; a symbolic link at one of those names is removed, never what it leads to. `confirmation` is what `read_unsent` gave with the writes the person agreed to lose.
    /// The writes are read and the store removed under one hold of the writer lock. Refuses with `ReadingHandle`, `UnsentDiffers`, `Invalid` or `StoreDamaged`.
    pub fn remove_store(path: impl AsRef<Path>, confirmation: &str) -> Result<()> {
        Self::remove_agreed(path.as_ref(), Some(confirmation))
    }

    /// Like `remove_store`, but accepts loss without a list only for an unreadable or empty queue.
    pub fn remove_store_losing_all(path: impl AsRef<Path>) -> Result<()> {
        Self::remove_agreed(path.as_ref(), None)
    }

    fn remove_agreed(path: &Path, agreed: Option<&str>) -> Result<()> {
        let differs = |held: Option<Vec<UnsentWrite>>| match agreed {
            None => match held {
                Some(held) if !held.is_empty() => Err(CoreError::UnsentDiffers {
                    path: path.display().to_string(),
                    unsent: Some(held.len() as u64),
                }),
                _ => Ok(()),
            },
            Some(agreed)
                if held
                    .as_deref()
                    .is_some_and(|held| store::confirmation(held) == agreed) =>
            {
                Ok(())
            }
            Some(_) => Err(CoreError::UnsentDiffers {
                path: path.display().to_string(),
                unsent: held.map(|held| held.len() as u64),
            }),
        };
        // Held from the read of the writes until the lock's own name is gone,
        // so no process can queue or change a write after the read, or make a
        // store at the path that the removal would then take.
        let (lock, held) = match Self::claim_unsent(path, true)? {
            Unsent::NoFolder => return differs(Some(Vec::new())),
            Unsent::Held(lock, held) => (lock, held),
        };
        differs(held)?;
        // The store goes after the fetched bytes, so a removal that stops
        // between the two leaves the store, and asking again finishes it. The
        // other order would leave bytes that a new store at the path adopts.
        remove_name(&blob::Cache::dir_beside(path))?;
        store::remove(path)?;
        remove_name(&lock::lock_path(path))?;
        drop(lock);
        Ok(())
    }

    /// Never claims the writer role, so a helper started before the app cannot lock the app out of its own store. Refuses a path where no store has been made.
    pub fn open_reader(path: impl AsRef<Path>) -> Result<Core> {
        let path = &lock::linked(path.as_ref())?;
        let conn = store::open_to_read(path)?;
        let removing = Arc::default();
        store::Removals::serve(&removing, &conn)?;
        Ok(Core {
            conn: Arc::new(Mutex::new(conn)),
            http: None,
            cache: Some(blob::Cache::beside(path)),
            catch_up_idle: DEFAULT_CATCH_UP_IDLE,
            lock: Arc::new(lock::WriterLock::opened_to_read()),
            streaming: Stream::default(),
            draining: Mutex::new(()),
            removing,
            watch: watch::Watch::new(),
            renewals: Arc::default(),
            reclaim_held_until: Mutex::default(),
            long_logs: AtomicUsize::default(),
            late_edges: AtomicUsize::default(),
            flushed: Mutex::default(),
            tables_owed: AtomicBool::new(false),
            send_check: Default::default(),
            damage_seen: damage::seen(),
        })
    }

    pub fn open_in_memory(server: Option<Server>) -> Result<Core> {
        let lock = lock::WriterLock::claim(None)?;
        Self::from_connection(store::open_in_memory()?, server, Arc::new(lock), None)
    }

    pub fn handle(&self) -> Handle {
        self.lock.handle()
    }

    /// Used when the server refuses the credential with a `401`; each
    /// refused call is sent again once.
    pub fn renew_credential_with(&self, renew: http::Renew) {
        if let Some(http) = &self.http {
            http.renew_with(renew);
        }
    }

    pub fn with_catch_up_idle(mut self, idle: Duration) -> Core {
        self.catch_up_idle = idle;
        self
    }

    fn from_connection(
        conn: Connection,
        server: Option<Server>,
        lock: Arc<lock::WriterLock>,
        cache: Option<blob::Cache>,
    ) -> Result<Core> {
        let damage_seen = damage::seen();
        let mut http = match server {
            Some(server) => Some(http::Http::new(&server.url, &server.key)?),
            None => None,
        };
        let relocation = (|| -> Result<_> {
            let relocation = if let Some(http) = &http
                && let Some(expected) = store::meta_get(&conn, store::META_SERVER_ORIGIN)?
                && expected != http.origin()
            {
                Some((expected, store::meta_get(&conn, store::META_INSTANCE_ID)?))
            } else {
                None
            };
            if lock.handle() == Handle::Writer {
                keep_writer_origin(&conn, http.as_ref().map(http::Http::origin).as_deref())?;
            }
            if lock.handle() == Handle::Writer
                && store::never_synced(&conn)?
                && store::catalog_version(&conn)?.is_none()
            {
                store::hold_local_catalog_alone(&conn)?;
            }
            Ok(relocation)
        })()
        .inspect_err(|_| damage::keep_log_if_met(&conn, damage_seen))?;
        let removing = Arc::default();
        store::Removals::serve(&removing, &conn)?;
        let conn = Arc::new(Mutex::new(conn));
        let renewals = Arc::new(Mutex::new(Vec::new()));
        if let Some(http) = &http {
            let db = Arc::clone(&conn);
            let pending = Arc::clone(&renewals);
            let writes = lock.handle() == Handle::Writer;
            http.on_renewed(Box::new(move |from, to| {
                if !writes {
                    return;
                }
                pending
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push((store::credential_digest(from), store::credential_digest(to)));
                // Not waited for: a call can be renewed while its caller
                // holds the connection, and every drain writes it down as
                // it starts and as it ends.
                if let Ok(conn) = db.try_lock() {
                    let _ = write_down_renewals(&conn, &pending);
                }
            }));
        }
        if let Some((expected_origin, expected_instance)) = relocation {
            let http = http.as_mut().expect("relocation has a server");
            let db = Arc::downgrade(&conn);
            let origin = http.origin();
            let recorded_origin = expected_origin.clone();
            let recorded_instance = expected_instance.clone();
            let claim = Arc::downgrade(&lock);
            http.relocating(
                expected_origin,
                expected_instance,
                Box::new(move |stopped| {
                    let (Some(db), Some(claim)) = (db.upgrade(), claim.upgrade()) else {
                        return Err(CoreError::Canceled);
                    };
                    keep_relocated_origin(
                        &db,
                        &claim,
                        &recorded_origin,
                        recorded_instance.as_deref(),
                        &origin,
                        stopped,
                    )
                }),
                Arc::new((Arc::clone(&conn), Arc::clone(&lock))),
            );
        }
        Ok(Core {
            conn,
            http: http.map(Arc::new),
            cache,
            catch_up_idle: DEFAULT_CATCH_UP_IDLE,
            lock,
            streaming: Stream::default(),
            draining: Mutex::new(()),
            removing,
            watch: watch::Watch::new(),
            renewals,
            reclaim_held_until: Mutex::default(),
            long_logs: AtomicUsize::default(),
            late_edges: AtomicUsize::default(),
            flushed: Mutex::default(),
            tables_owed: AtomicBool::new(false),
            send_check: Default::default(),
            damage_seen,
        })
    }
}

/// The open fails when this cannot be recorded (`device/writer-origin-unrecorded`).
fn keep_writer_origin(conn: &Connection, origin: Option<&str>) -> Result<()> {
    if store::meta_get(conn, store::META_WRITER_ORIGIN)?.as_deref() == origin {
        return Ok(());
    }
    match origin {
        Some(origin) => store::meta_set(conn, store::META_WRITER_ORIGIN, origin),
        None => store::meta_delete(conn, store::META_WRITER_ORIGIN),
    }
}

enum Unsent {
    NoFolder,
    Held(lock::WriterLock, Option<Vec<UnsentWrite>>),
}
