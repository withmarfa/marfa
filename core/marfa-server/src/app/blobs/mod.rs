pub mod carry;
mod digests;
pub mod disk;
pub mod folder;
mod hash;
pub mod link;
mod opening;
pub mod range;
pub mod references;
pub mod removal;
pub mod restore;
mod room;
mod rows;
pub mod s3;
pub mod storage_class;
pub mod store;
pub mod threads;
pub mod upkeep;

use std::fs::File;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use arc_swap::ArcSwap;
use futures_util::StreamExt;
use marfa_rules::folder_access::{self, Access};
use serde_json::json;
use uuid::Uuid;

use super::App;
use super::access::{Caller, Permission};
use super::catalog::{self, Snapshot};
use super::faults::{
    FAIL_BLOB_DELETE, FAIL_BLOB_READ, FAIL_BLOB_WRITE, FAIL_STORES_RECORD, FAIL_STORES_RECORD_LOST,
    Faults, HOLD_BLOB_DELETE, HOLD_BLOB_HAS, HOLD_BLOB_READ, HOLD_BLOB_WRITE, HOLD_FOLDER_SETTLE,
    HOLD_STORES_RECORD, HOLD_STORES_SWAP, Lie,
};
use super::refusal::{Code, Refusal, Result};
use super::unit::Unit;
use super::{backups, housekeeping, provenance, stored};
use crate::db::{Db, Write, io_refusal};
use crate::failure::Failure;
use crate::settings::registry::Snapshot as Settings;
use crate::settings::registry::{BACKUP_PATH, BLOB_MIN_COPIES, DISK_RESERVE_BYTES};
use crate::telemetry::caught;
use disk::{Claim, Disk, Place, Staged};
pub use disk::{MARKER, Scratch, Taken, lock_blobs, take_blob_folder};
pub use folder::Folder;
pub use hash::Hash;
use opening::Folders;
pub use restore::stored_size;
pub use room::{Room, bytes_in_words, copy_shortfall, folder_shortfall, room, shortfall};
use rows::Held;
pub use rows::{
    CopyRecord, Damaged, DamagedKept, Lender, OrphanPage, Place as KeptPlace, StoreRecord,
    archived_count, find as blob_record, held_in, kept_damaged, last_beside_disk, registered,
};
pub use s3::ObjectStoreSettings;
use s3::{Marker, S3, Unaddressable};
pub use store::ByteStream;
use store::{Answer, CHECK_DEADLINE, Failed, Gate, Store};

pub const DEFAULT_TYPE: &str = "application/octet-stream";
const REPLICATE: &str = "blob-replicate";
const ORPHANS_CURSOR: &str = "blob-orphans";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Blob {
    pub hash: Hash,
    pub mime_type: String,
    pub size_bytes: u64,
}

#[derive(Debug)]
pub struct Found {
    pub blob: Blob,
    held: Vec<Held>,
    recorded: bool,
}

impl Found {
    fn object_in(&self, store: &Store) -> Option<&str> {
        self.held
            .iter()
            .find(|held| held.store_id == store.id())
            .map(|held| held.object.as_str())
    }
}

pub struct Opened {
    file: File,
    spool: Option<Staged>,
}

impl Opened {
    pub fn file(&self) -> &File {
        &self.file
    }

    pub fn close(self) {
        if let Some(spool) = self.spool {
            spool.discard();
        }
    }
}

pub struct Link {
    pub url: String,
    pub ttl_seconds: u64,
}

pub enum Kept {
    Bucket { s3: Arc<S3>, prefix: String },
    Folder(Arc<Folder>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wanted {
    Disk,
    Bucket(ObjectStoreSettings),
    Folder(PathBuf),
    Unreadable(Vec<&'static str>),
    Unaddressable(Unaddressable),
}

impl Wanted {
    fn folder(&self) -> Option<&Path> {
        match self {
            Wanted::Folder(root) => Some(root),
            _ => None,
        }
    }

    pub fn of(settings: &Settings) -> Wanted {
        match ObjectStoreSettings::of(settings) {
            Ok(Some(bucket)) => {
                return match bucket.unaddressable() {
                    Some(why) => Wanted::Unaddressable(why),
                    None => Wanted::Bucket(bucket),
                };
            }
            Ok(None) => {}
            Err(keys) => return Wanted::Unreadable(keys),
        }
        if settings.unreadable().contains(&BACKUP_PATH.entry.key) {
            return Wanted::Unreadable(vec![BACKUP_PATH.entry.key]);
        }
        match settings.get(BACKUP_PATH) {
            Some(folder) => Wanted::Folder(PathBuf::from(folder)),
            None => Wanted::Disk,
        }
    }

    fn unusable(&self, why: &str) -> String {
        let place = match self {
            Wanted::Folder(_) => "backup folder",
            Wanted::Unreadable(keys) if keys.contains(&BACKUP_PATH.entry.key) => "backup folder",
            _ => "object store",
        };
        format!(
            "{}. Until the {place} can be used, no file is copied there, no backup is taken and no \
             file is purged.",
            why.trim_end_matches('.')
        )
    }

    pub(crate) fn destination_kind(&self) -> Option<&'static str> {
        match self {
            Wanted::Disk => None,
            Wanted::Folder(_) => Some("folder"),
            Wanted::Unreadable(keys) if keys.contains(&BACKUP_PATH.entry.key) => Some("folder"),
            Wanted::Bucket(_) | Wanted::Unreadable(_) | Wanted::Unaddressable(_) => Some("bucket"),
        }
    }
}

pub struct Beside<'a> {
    pub wanted: Wanted,
    pub instance: &'a str,
    pub kept: Vec<(&'static str, PathBuf)>,
}

pub struct Attached {
    wanted: Wanted,
    s3: Option<Arc<S3>>,
    folder: Option<Arc<Folder>>,
    trouble: Option<String>,
    folder_access: Option<Access>,
    asks: u64,
}

impl Attached {
    pub fn trouble(&self) -> Option<(Option<Access>, String)> {
        // The listing macOS held can return while the rest of the opening waits for the disk.
        if self.folder_access == Some(Access::Asking)
            && let Some(root) = self.wanted.folder()
            && !folder_access::first_listing_waits(root)
        {
            return Some((None, self.wanted.unusable(&silent(root).message)));
        }
        self.trouble
            .clone()
            .map(|trouble| (self.folder_access, trouble))
    }

    pub fn kept(&self) -> Option<Kept> {
        match (&self.s3, &self.folder, &self.wanted) {
            (Some(s3), _, Wanted::Bucket(settings)) => Some(Kept::Bucket {
                s3: s3.clone(),
                prefix: settings.prefix.clone(),
            }),
            (None, Some(folder), _) => Some(Kept::Folder(folder.clone())),
            _ => None,
        }
    }

    pub(crate) fn is(&self, wanted: &Wanted) -> bool {
        self.wanted == *wanted && self.trouble.is_none()
    }

    fn let_go(&self) -> Vec<Weak<disk::Area>> {
        self.folder
            .as_ref()
            .map_or_else(Vec::new, |folder| folder.let_go())
    }

    fn recorded(&self) -> Vec<(String, &'static str, String)> {
        let folder = self.folder.iter().map(|folder| {
            let files = folder.files();
            (
                files.id().to_string(),
                "folder",
                files.root().display().to_string(),
            )
        });
        let s3 = self
            .s3
            .iter()
            .map(|s3| (s3.id().to_string(), "s3", s3.locator().to_string()));
        folder.chain(s3).collect()
    }

    fn troubled(wanted: Wanted, failure: Failure) -> Attached {
        Attached {
            trouble: Some(wanted.unusable(&failure.message)),
            wanted,
            s3: None,
            folder: None,
            asks: 0,
            folder_access: failure.folder_access,
        }
    }
}

pub struct Blobs {
    disk: Arc<Disk>,
    attached: ArcSwap<Attached>,
    folder_opened: bool,
    following: tokio::sync::Mutex<()>,
    asked: AtomicBool,
    asks: AtomicU64,
    /// The stores record may not name the store in use. Changed only under `following`.
    record_doubted: AtomicBool,
    settings_doubted: AtomicU64,
    folders: Folders,
    refused: Arc<tokio::sync::Notify>,
    gate: Arc<Gate>,
    faults: Arc<Faults>,
    signer: link::Signer,
}

fn started(error: impl std::fmt::Display) -> Failure {
    Failure::start(error.to_string())
}

fn folder_missing(root: &Path, why: &str) -> Failure {
    Failure::start(format!(
        "The blob folder {} is missing or holds no store marker, and the copy record names \
         copies there{why}. Mount or restore it, then start again.",
        root.display()
    ))
}

/// With `unfilled`, only a store the server kept copies in may refill the folder.
async fn object_store(
    db: &Db,
    settings: &ObjectStoreSettings,
    unfilled: Option<&Path>,
) -> std::result::Result<S3, Failure> {
    let refused =
        |what: String| Failure::start(format!("The object store {} {what}", settings.locator()));
    let bucket = S3::new(settings, String::new(), db.faults()).map_err(started)?;
    let marker = match tokio::time::timeout(CHECK_DEADLINE, bucket.marker()).await {
        Ok(marker) => marker,
        Err(_) => Marker::Silent(io::Error::new(io::ErrorKind::TimedOut, "no answer in time")),
    };
    let unknown = ", and the object store is not one the server has kept copies in";
    match marker {
        Marker::Id(id) => {
            if let Some(root) = unfilled {
                let named = id.clone();
                let kept_copies = db
                    .read(move |tx| rows::object_store_kept_copies(tx, &named))
                    .await
                    .map_err(started)?;
                if !kept_copies {
                    return Err(folder_missing(root, unknown));
                }
            }
            Ok(bucket.named(id))
        }
        Marker::None => {
            if let Some(root) = unfilled {
                return Err(folder_missing(root, unknown));
            }
            let s3 = bucket.named(Uuid::now_v7().to_string());
            match tokio::time::timeout(CHECK_DEADLINE, s3.mark()).await {
                Ok(Ok(())) => Ok(s3),
                Ok(Err(error)) => Err(refused(format!(
                    "holds no store marker and took none: {}",
                    upkeep::object_store_said(&error)
                ))),
                Err(_) => Err(refused(
                    "holds no store marker and took none in time".to_string(),
                )),
            }
        }
        Marker::Silent(_) | Marker::Refused(_)
            if unfilled.is_none()
                && let Some(why) = bucket.refused() =>
        {
            let locator = settings.locator();
            let recorded = db
                .read(move |tx| rows::object_store_at(tx, &locator))
                .await
                .map_err(started)?;
            match recorded {
                // Health and the store list read the refusal from the store itself.
                Some(id) => Ok(bucket.named(id)),
                None => Err(refused(format!("cannot be reached: {}", why.reason()))),
            }
        }
        Marker::Silent(error) => {
            if let Some(root) = unfilled {
                let why = match bucket.refused() {
                    Some(why) => format!(", and the object store is refused: {}", why.reason()),
                    None => ", and the object store did not answer".to_string(),
                };
                return Err(folder_missing(root, &why));
            }
            let locator = settings.locator();
            let recorded = db
                .read(move |tx| rows::object_store_at(tx, &locator))
                .await
                .map_err(started)?;
            match recorded {
                Some(id) => {
                    tracing::warn!(%error, "The object store did not answer; its copies wait");
                    Ok(bucket.named(id))
                }
                None => Err(refused(format!(
                    "did not answer: {}",
                    upkeep::object_store_said(&error)
                ))),
            }
        }
        Marker::Archived => {
            let key = bucket.marker_key();
            if let Some(root) = unfilled {
                return Err(folder_missing(
                    root,
                    &format!(", and the object store's marker {key} is archived"),
                ));
            }
            Err(refused(format!(
                "did not say which store it is: its marker {key} is in an archived storage \
                 class, and no read of it answers until it is restored. Restore it, then start \
                 again."
            )))
        }
        Marker::Refused(error) => {
            tracing::warn!(%error, "The object store did not say which store it is");
            Err(refused(format!(
                "did not say which store it is: {}",
                upkeep::object_store_said(&error)
            )))
        }
    }
}

const FOLDER_DEADLINE: Duration = Duration::from_secs(30);
const FOLDER_START_WAIT: Duration = Duration::from_secs(3);
pub const LET_GO_WAIT: Duration = Duration::from_millis(300);
const REFUSED_LOOK_EVERY: Duration = Duration::from_secs(5);

fn does_not_read(keys: &[&str]) -> Failure {
    Failure::start(format!(
        "The stored {} {}",
        keys.join(", "),
        if keys.len() == 1 {
            "setting does not read"
        } else {
            "settings do not read"
        }
    ))
}

fn unaddressable(why: Unaddressable) -> Failure {
    Failure::start(format!(
        "The stored object store settings cannot be used: {}",
        why.reason()
    ))
}

fn silent(root: &Path) -> Failure {
    Failure::start(format!(
        "The backup folder {} did not answer in time",
        root.display()
    ))
}

fn client_failed() -> Failure {
    Failure::start("The store's client failed while the store was being opened")
}

/// Takes the store `wanted` names. One that cannot be used, for any reason, is attached as
/// trouble and never refused, so no store setting can keep the server from starting.
async fn attach(db: &Db, wanted: Wanted, folders: &Folders, folder_wait: Duration) -> Attached {
    match caught(taking(db, wanted.clone(), folders, folder_wait)).await {
        Ok(attached) => attached,
        Err(_) => Attached::troubled(wanted, client_failed()),
    }
}

async fn taking(db: &Db, wanted: Wanted, folders: &Folders, folder_wait: Duration) -> Attached {
    folders.late.want(wanted.folder());
    match &wanted {
        Wanted::Disk => Attached {
            wanted,
            s3: None,
            folder: None,
            trouble: None,
            folder_access: None,
            asks: 0,
        },
        Wanted::Unreadable(keys) => {
            let failure = does_not_read(keys);
            Attached::troubled(wanted, failure)
        }
        Wanted::Unaddressable(why) => {
            let failure = unaddressable(*why);
            Attached::troubled(wanted, failure)
        }
        Wanted::Bucket(settings) => match object_store(db, settings, None).await {
            Ok(s3) => Attached {
                s3: Some(Arc::new(s3)),
                wanted,
                folder: None,
                trouble: None,
                folder_access: None,
                asks: 0,
            },
            Err(failure) => Attached::troubled(wanted, failure),
        },
        Wanted::Folder(root) => match folders.open(db, root, folder_wait).await {
            Some(Ok(opened)) => Attached {
                folder: Some(Arc::new(opened)),
                wanted,
                s3: None,
                trouble: None,
                folder_access: None,
                asks: 0,
            },
            Some(Err(failure)) => Attached::troubled(wanted, failure),
            None => {
                let late = silent(root);
                Attached::troubled(wanted, late)
            }
        },
    }
}

/// A store setting that does not read or cannot make the store's host does not refuse the start:
/// only a running server can correct it.
async fn refilling(db: &Db, wanted: Wanted, root: &Path) -> std::result::Result<Attached, Failure> {
    let failure = match &wanted {
        Wanted::Bucket(settings) => match caught(object_store(db, settings, Some(root))).await {
            Ok(Ok(s3)) => {
                return Ok(Attached {
                    s3: Some(Arc::new(s3)),
                    wanted,
                    folder: None,
                    trouble: None,
                    folder_access: None,
                    asks: 0,
                });
            }
            Ok(Err(refused)) => return Err(refused),
            Err(_) => client_failed(),
        },
        Wanted::Unreadable(keys) => does_not_read(keys),
        Wanted::Unaddressable(why) => unaddressable(*why),
        Wanted::Disk | Wanted::Folder(_) => return Err(folder_missing(root, "")),
    };
    Ok(Attached::troubled(wanted, failure))
}

type StoreRows = Vec<(String, &'static str, String)>;

fn store_rows(disk: &Disk, attached: &Attached) -> StoreRows {
    std::iter::once((
        disk.id().to_string(),
        "disk",
        disk.root().display().to_string(),
    ))
    .chain(attached.recorded())
    .collect()
}

fn write_stores(tx: &rusqlite::Transaction<'_>, rows: &StoreRows, at: &str) -> Result<()> {
    if let Some((id, _, _)) = rows.iter().find(|(_, kind, _)| *kind != "disk") {
        match rows::last_beside_disk(tx)? {
            Some((last, true)) if last == *id => {}
            last => {
                let another = last.is_some_and(|(last, _)| last != *id);
                backups::store_taken(tx, another, at)?;
            }
        }
    }
    for (id, kind, locator) in rows {
        rows::attach(tx, id, kind, locator, at)?;
    }
    let kept: Vec<&str> = rows.iter().map(|(id, _, _)| id.as_str()).collect();
    rows::detach_others(tx, &kept, at)
}

enum Recorded {
    At(u64),
    Superseded,
}

impl Blobs {
    /// The folder is changed only once nothing refuses the start; `held` is its
    /// lock if taken.
    ///
    /// A store beside the disk that cannot be used is reported, not refused,
    /// unless the blob folder is empty and a store whose settings read must
    /// refill it.
    ///
    /// An empty folder the record names copies in that no store refills is left
    /// as it is, since the disk may yet be mounted there, and the recorded
    /// store stays in use.
    pub async fn open(
        db: &Db,
        (root, held): (&Path, Option<disk::Taken>),
        Beside {
            wanted,
            instance,
            kept,
        }: Beside<'_>,
        secret: &str,
        faults: Arc<Faults>,
        at: String,
    ) -> std::result::Result<Blobs, Failure> {
        let signer = link::Signer::derive(secret).map_err(started)?;
        let folder = root.to_path_buf();
        let found = tokio::task::spawn_blocking(move || Disk::probe(&folder, Place::Blobs))
            .await
            .map_err(started)??;
        let recorded = if found == disk::Found::Marked {
            None
        } else {
            let locator = root.display().to_string();
            db.read(move |tx| rows::disk_with_copies_at(tx, &locator))
                .await
                .map_err(started)?
        };
        let folders = Folders::new(instance, kept);
        let (attached, away) = match recorded {
            Some(id) => {
                let attached = refilling(db, wanted, root).await?;
                let away = attached.trouble.is_some().then_some(id);
                (attached, away)
            }
            None => (attach(db, wanted, &folders, FOLDER_START_WAIT).await, None),
        };
        if let Some(trouble) = &attached.trouble {
            tracing::error!("{trouble}");
        }
        let folder_opened = away.is_none();
        let disk = Arc::new(match away {
            Some(id) => Disk::unmounted(id, root.to_path_buf(), Place::Blobs),
            None => {
                let folder = root.to_path_buf();
                tokio::task::spawn_blocking(move || Disk::open(&folder, Place::Blobs, held))
                    .await
                    .map_err(started)??
            }
        });
        let rows = store_rows(&disk, &attached);
        db.write(Write::own(), move |tx| write_stores(tx, &rows, &at))
            .await
            .map_err(started)?;
        Ok(Blobs {
            disk,
            attached: ArcSwap::from_pointee(attached),
            folder_opened,
            following: tokio::sync::Mutex::new(()),
            asked: AtomicBool::new(false),
            asks: AtomicU64::new(0),
            record_doubted: AtomicBool::new(false),
            settings_doubted: AtomicU64::new(0),
            folders,
            refused: Arc::default(),
            gate: Arc::new(Gate::default()),
            faults,
            signer,
        })
    }

    pub fn folder_opened(&self) -> bool {
        self.folder_opened
    }

    pub fn folder_reachable(&self) -> bool {
        self.disk.reachable()
    }

    pub fn folder_unwritable(&self) -> Option<String> {
        self.disk.unwritable().map(|unwritable| unwritable.why)
    }

    pub fn folder_shared(&self) -> Option<String> {
        self.disk.shared()
    }

    pub fn with_folder<T>(&self, run: impl FnOnce(&File) -> T) -> Option<T> {
        self.disk.with_dir(run)
    }

    pub fn follows(&self, wanted: &Wanted) -> bool {
        self.attached.load().is(wanted)
    }

    pub fn settled(&self) -> bool {
        !self.record_doubted.load(Ordering::SeqCst)
            && self.settings_doubted.load(Ordering::SeqCst) == 0
    }

    pub fn doubt_settings(&self) {
        self.settings_doubted.fetch_add(1, Ordering::SeqCst);
    }

    /// Held while the store in use changes, or while its record is replaced.
    pub(crate) async fn changing(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.following.lock().await
    }

    /// The caller must hold `changing`.
    pub(crate) fn doubt_record(&self) {
        self.record_doubted.store(true, Ordering::SeqCst);
    }

    /// The store beside the disk in use now, to be held to the end of whatever reads it.
    pub fn attachment(&self) -> Arc<Attached> {
        self.attached.load_full()
    }

    pub(crate) fn stores_in_use(&self, wanted: &Wanted) -> Result<Arc<Attached>> {
        let attached = self.attachment();
        if attached.wanted != *wanted {
            return Err(unsettled());
        }
        Ok(attached)
    }

    fn refused_folder(&self) -> Option<PathBuf> {
        let attached = self.attached.load();
        match (&attached.wanted, attached.folder_access) {
            (Wanted::Folder(root), Some(Access::Refused)) => Some(root.clone()),
            _ => None,
        }
    }

    pub fn trouble(&self) -> Option<String> {
        self.attachment().trouble().map(|(_, trouble)| trouble)
    }

    pub fn check(&self) -> Duration {
        self.faults.store_check_deadline().unwrap_or(CHECK_DEADLINE)
    }

    pub fn s3(&self) -> Option<Arc<S3>> {
        self.attached.load().s3.clone()
    }

    pub fn refused(&self) -> Option<Arc<S3>> {
        self.s3().filter(|s3| s3.refused().is_some())
    }

    pub fn folder(&self) -> Option<Arc<Folder>> {
        self.attached.load().folder.clone()
    }

    pub fn kept(&self) -> Option<Kept> {
        self.attached.load().kept()
    }

    pub async fn let_go(&self) {
        let (disk, folder) = (self.disk.clone(), self.folder());
        let letting = tokio::task::spawn_blocking(move || {
            disk.let_go();
            if let Some(folder) = folder {
                folder.let_go();
            }
        });
        if tokio::time::timeout(LET_GO_WAIT, letting).await.is_err() {
            tracing::warn!("A folder of files did not answer, so the stop does not wait for it");
        }
    }

    async fn let_go_of(&self, old: Arc<Attached>) {
        let lent = self.folders.lent.clone();
        let letting = tokio::task::spawn_blocking(move || lent.keep(old.let_go()));
        let _ = tokio::time::timeout(self.check(), letting).await;
    }

    pub(crate) async fn judge_folder(
        &self,
        root: PathBuf,
        wait: Duration,
        faults: Arc<Faults>,
    ) -> Option<std::result::Result<(), Failure>> {
        self.folders.judge(root, wait, faults).await
    }

    pub fn replace_folder_store(
        tx: &rusqlite::Transaction<'_>,
        old: &str,
        id: &str,
        locator: &str,
        at: &str,
    ) -> Result<usize> {
        let forgotten = rows::forget_store(tx, old, at)?;
        rows::attach(tx, id, "folder", locator, at)?;
        Ok(forgotten)
    }

    pub fn copies_in(tx: &rusqlite::Transaction<'_>, store: &str) -> Result<i64> {
        rows::copies_in(tx, store)
    }

    pub fn leftovers_in(tx: &rusqlite::Transaction<'_>, store: &str) -> Result<(i64, i64)> {
        rows::leftovers_in(tx, store)
    }

    pub fn unkept_among<'a>(
        tx: &rusqlite::Transaction<'_>,
        hashes: impl IntoIterator<Item = &'a str>,
    ) -> Result<i64> {
        rows::unkept_among(tx, hashes)
    }

    pub fn attached_folder(tx: &rusqlite::Transaction<'_>) -> Result<Option<String>> {
        rows::attached_folder(tx)
    }

    pub fn check_adoptable(
        tx: &rusqlite::Transaction<'_>,
        app: &App,
        root: &Path,
        old: &str,
    ) -> Result<()> {
        let named = Wanted::of(&app.settings.candidate(&stored::rows(tx)?));
        let recorded = rows::attached_folder(tx)?;
        if named == Wanted::Folder(root.to_path_buf()) && recorded.as_deref() == Some(old) {
            return Ok(());
        }
        Err(Refusal::new(
            Code::Conflict,
            "The backup folder changed while it was being adopted, so nothing was adopted. Try \
             again.",
        ))
    }

    pub fn backup_store_id(&self) -> Option<String> {
        let attached = self.attached.load();
        match (&attached.s3, &attached.folder) {
            (Some(s3), _) => Some(s3.id().to_string()),
            (None, Some(folder)) => Some(folder.files().id().to_string()),
            (None, None) => None,
        }
    }

    pub fn replicates(&self) -> bool {
        let attached = self.attached.load();
        attached.s3.is_some() || attached.folder.is_some()
    }

    pub(crate) fn lie_for(&self, store: &Store, hash: &Hash) -> Option<Lie> {
        match store {
            Store::Disk(_) => self.faults.lie(hash.as_str()),
            Store::Folder(_) | Store::S3(_) => None,
        }
    }

    fn attached(&self) -> Vec<Store> {
        let attached = self.attached.load();
        std::iter::once(Store::Disk(self.disk.clone()))
            .chain(
                attached
                    .folder
                    .iter()
                    .map(|folder| Store::Folder(folder.files().clone())),
            )
            .chain(attached.s3.iter().map(|s3| Store::S3(s3.clone())))
            .collect()
    }

    fn store(&self, id: &str) -> Option<Store> {
        self.attached().into_iter().find(|store| store.id() == id)
    }

    /// Object-store confirmations require the writer's store id.
    async fn answer_of(
        &self,
        store: &Store,
        hash: &Hash,
        object: &str,
    ) -> std::result::Result<Answer, Failed> {
        let asked = async {
            self.faults.hold(HOLD_BLOB_HAS, None).await;
            match store {
                Store::Disk(disk) | Store::Folder(disk) => {
                    match self.lie_for(store, hash) {
                        Some(Lie::Lost) => return Ok(Answer::Missing),
                        Some(Lie::Unreadable) => return Err(store::unreadable()),
                        Some(Lie::Damaged) | None => {}
                    }
                    let hash = hash.clone();
                    let size = disk.run(move |disk| disk.judged_size(&hash)).await?;
                    Ok(size.map_or(Answer::Missing, Answer::Holds))
                }
                Store::S3(s3) => s3.answer_for(object).await,
            }
        };
        match tokio::time::timeout(self.check(), asked).await {
            Ok(answer) => answer.map_err(Failed::Io),
            Err(_) => Err(Failed::Late),
        }
    }

    async fn open_bytes(
        &self,
        store: &Store,
        hash: &Hash,
        object: &str,
        first: u64,
        length: u64,
    ) -> std::result::Result<ByteStream, Failed> {
        let opened = async {
            self.faults.hold(HOLD_BLOB_READ, None).await;
            if self.faults.fail(FAIL_BLOB_READ, None) {
                return Err(io::Error::other("the store failed the read"));
            }
            match store {
                Store::Disk(disk) | Store::Folder(disk) => {
                    let lie = self.lie_for(store, hash);
                    match lie {
                        Some(Lie::Lost) => return Err(io::ErrorKind::NotFound.into()),
                        Some(Lie::Unreadable) => return Err(store::unreadable()),
                        Some(Lie::Damaged) | None => {}
                    }
                    let hash = hash.clone();
                    let file = disk.run(move |disk| disk.open_blob(&hash)).await?;
                    let bytes = store::file_stream(file, first, length, disk.threads());
                    if lie == Some(Lie::Damaged) && first == 0 {
                        return Ok(store::first_byte_changed(bytes));
                    }
                    Ok(bytes)
                }
                Store::S3(s3) => s3.read(object, first, length).await,
            }
        };
        match tokio::time::timeout(self.check(), opened).await {
            Ok(answer) => answer.map_err(Failed::Io),
            Err(_) => Err(Failed::Late),
        }
    }

    async fn open_file(&self, disk: &Arc<Disk>, hash: &Hash) -> std::result::Result<File, Failed> {
        let opened = async {
            self.faults.hold(HOLD_BLOB_READ, None).await;
            if self.faults.fail(FAIL_BLOB_READ, None) {
                return Err(io::Error::other("the store failed the read"));
            }
            match self.faults.lie(hash.as_str()) {
                Some(Lie::Lost) => return Err(io::ErrorKind::NotFound.into()),
                Some(Lie::Unreadable) => return Err(store::unreadable()),
                Some(Lie::Damaged) | None => {}
            }
            let hash = hash.clone();
            disk.run(move |disk| disk.open_blob(&hash)).await
        };
        match tokio::time::timeout(self.check(), opened).await {
            Ok(answer) => answer.map_err(Failed::Io),
            Err(_) => Err(Failed::Late),
        }
    }

    /// Kept only if the spooled bytes hash to the blob's name.
    async fn spool(
        &self,
        store: &Store,
        blob: &Blob,
        object: &str,
    ) -> std::result::Result<Opened, Failed> {
        let (hash, size) = (blob.hash.clone(), blob.size_bytes);
        let bytes = self.open_bytes(store, &hash, object, 0, size).await?;
        let mut bytes = store::idle_limited(bytes, self.check());
        let disk = self.disk.clone();
        let spooled = async move {
            let mut staged = tokio::task::spawn_blocking(move || disk.stage())
                .await
                .map_err(io::Error::other)??;
            while let Some(chunk) = bytes.next().await {
                let chunk = chunk?;
                if staged.size().saturating_add(chunk.len() as u64) > size {
                    return Err(store::not_the_blob());
                }
                staged =
                    tokio::task::spawn_blocking(move || staged.append(&chunk).map(|()| staged))
                        .await
                        .map_err(io::Error::other)??;
            }
            tokio::task::spawn_blocking(move || {
                if staged.seal()? != hash || staged.size() != size {
                    return Err(store::not_the_blob());
                }
                let file = staged.reopen()?;
                Ok(Opened {
                    file,
                    spool: Some(staged),
                })
            })
            .await
            .map_err(io::Error::other)?
        };
        let limit = store::stall_limit(store::write_deadline(self.check(), size));
        store::within(limit, spooled).await.map_err(Failed::Io)
    }

    async fn answers_for(
        &self,
        store: &Store,
        hash: &Hash,
        object: &str,
    ) -> std::result::Result<(), Failed> {
        let asked = async {
            self.faults.hold(HOLD_BLOB_READ, None).await;
            if self.faults.fail(FAIL_BLOB_READ, None) {
                return Err(io::Error::other("the store failed the read"));
            }
            let size = match store {
                Store::Disk(disk) | Store::Folder(disk) => {
                    match self.lie_for(store, hash) {
                        Some(Lie::Lost) => return Err(io::ErrorKind::NotFound.into()),
                        Some(Lie::Unreadable) => return Err(store::unreadable()),
                        Some(Lie::Damaged) | None => {}
                    }
                    let hash = hash.clone();
                    disk.run(move |disk| disk.size_of(&hash)).await?
                }
                Store::S3(s3) => s3.size_of(object).await?,
            };
            size.map(|_| ())
                .ok_or_else(|| io::ErrorKind::NotFound.into())
        };
        match tokio::time::timeout(self.check(), asked).await {
            Ok(answer) => answer.map_err(Failed::Io),
            Err(_) => Err(Failed::Late),
        }
    }

    async fn holding(&self, store: &Store, hash: &Hash) -> (bool, bool) {
        let asked = async {
            match store {
                Store::Disk(disk) | Store::Folder(disk) => {
                    let hash = hash.clone();
                    disk.run(move |disk| {
                        disk.rehash(&hash, false)
                            .map(|found| found.map(|(_, found)| found == hash))
                    })
                    .await
                }
                Store::S3(s3) => {
                    let objects = s3.objects_of(hash).await?;
                    if objects.is_empty() {
                        return Ok(None);
                    }
                    for (object, size) in objects {
                        let mut bytes = s3.read(&object, 0, size).await?;
                        let mut hasher = store::Hasher::default();
                        while let Some(chunk) = bytes.next().await {
                            hasher.update(&chunk?);
                        }
                        if hasher.matches(hash, size).is_ok() {
                            return Ok(Some(true));
                        }
                    }
                    Ok(Some(false))
                }
            }
        };
        match tokio::time::timeout(self.check(), asked).await {
            Ok(Ok(Some(intact))) => (true, intact),
            Ok(Ok(None)) => (false, false),
            Ok(Err(error)) => {
                tracing::warn!(%error, store = store.kind(), "A store did not say what it holds");
                (false, false)
            }
            Err(_) => (false, false),
        }
    }

    /// Whether the store is the object store in use and its bucket holds no marker of it.
    fn astray(&self, store_id: &str) -> bool {
        self.s3()
            .is_some_and(|s3| s3.id() == store_id && s3.unmarked())
    }

    /// Asks an attached object store for its marker, and answers its id unless it is itself. A
    /// request that passes ends a refusal by the address rules.
    async fn ask_marker(&self) -> Option<String> {
        let s3 = self.s3()?;
        let id = s3.id().to_string();
        (!self.is_itself(&Store::S3(s3)).await).then_some(id)
    }

    pub(crate) async fn is_itself(&self, store: &Store) -> bool {
        // A folder answers for its copies only as itself (`Disk::judged`).
        let Store::S3(s3) = store else {
            return true;
        };
        let answer = match tokio::time::timeout(self.check(), s3.is_itself()).await {
            Ok(answer) => answer,
            Err(_) => Err(io::Error::new(io::ErrorKind::TimedOut, "no answer in time")),
        };
        match answer {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(%error, "The object store did not answer as itself; nothing is struck there");
                false
            }
        }
    }

    /// Writes a blob's bytes to a store on a task that outlasts the wait for it.
    async fn writing<W>(&self, hash: &Hash, size: u64, work: W) -> std::result::Result<(), Failed>
    where
        W: Future<Output = io::Result<()>> + Send + 'static,
    {
        let faults = self.faults.clone();
        let deadline = store::write_deadline(self.check(), size);
        self.gate
            .outlast(hash, deadline, async move {
                faults.hold(HOLD_BLOB_WRITE, None).await;
                if faults.fail(FAIL_BLOB_WRITE, None) {
                    return Err(io::ErrorKind::StorageFull.into());
                }
                work.await
            })
            .await
    }

    /// Runs on a task that outlasts the wait for it.
    async fn delete(
        &self,
        store: &Store,
        hash: &Hash,
        object: &str,
    ) -> std::result::Result<(), Failed> {
        let (faults, store, blob) = (self.faults.clone(), store.clone(), hash.clone());
        let object = object.to_string();
        let deadline = self.check();
        self.gate
            .outlast(hash, deadline, async move {
                faults.hold(HOLD_BLOB_DELETE, None).await;
                if faults.fail(FAIL_BLOB_DELETE, None) {
                    return Err(io::Error::other("the store failed the delete"));
                }
                match store {
                    Store::Disk(disk) => {
                        let gone = blob.clone();
                        disk.run(move |disk| disk.delete(&gone)).await?;
                        faults.heal(blob.as_str(), false);
                        Ok(())
                    }
                    Store::Folder(disk) => disk.run(move |disk| disk.delete(&blob)).await,
                    Store::S3(s3) => {
                        store::within(store::stall_limit(deadline), s3.delete(&object)).await
                    }
                }
            })
            .await
    }
}

fn not_found() -> Refusal {
    Refusal::new(Code::BlobNotFound, "Blob not found")
}

fn copy_not_found() -> Refusal {
    Refusal::new(
        Code::BlobCopyNotFound,
        "No attached store with that id holds a copy of this blob.",
    )
}

fn held_by_backup() -> Refusal {
    Refusal::new(
        Code::CopyHeldByBackup,
        "A backup kept in this object store names the blob, so its copy there stays until \
         thinning deletes every such backup.",
    )
}

/// Refuses the drop of a copy in `store_id` that a backup kept there names.
fn keep_held(tx: &rusqlite::Transaction<'_>, hash: &Hash, store_id: &str) -> Result<()> {
    if crate::app::backups::held(tx, store_id, std::slice::from_ref(hash))?.is_empty() {
        Ok(())
    } else {
        Err(held_by_backup())
    }
}

/// The copies but the one in `store_id` that count toward the minimum: those this server wrote.
fn own_others(holders: &[rows::Held], store_id: &str) -> usize {
    holders
        .iter()
        .filter(|held| held.store_id != store_id && held.written)
        .count()
}

fn below(live: usize, min_copies: u64) -> Refusal {
    Refusal::new(
        Code::CopiesBelowMinimum,
        "Dropping this copy would leave fewer copies than the instance keeps.",
    )
    .with_detail("live", live)
    .with_detail("min_copies", min_copies)
}

fn unrecorded() -> Refusal {
    Refusal::new(
        Code::BlobStoreUnavailable,
        "The store the settings name could not be recorded as in use, so the server kept the one \
         it had; try again.",
    )
}

pub(crate) fn unsettled() -> Refusal {
    Refusal::new(
        Code::BlobStoreUnavailable,
        "The stores in use are not known to be the ones the settings name; try again.",
    )
}

pub(crate) fn unavailable() -> Refusal {
    Refusal::new(
        Code::BlobStoreUnavailable,
        "The blob store did not answer; try again later.",
    )
}

fn insufficient() -> Refusal {
    Refusal::new(
        Code::InsufficientStorage,
        "The volume the blobs are kept on has no room.",
    )
}

pub const WORKING_FILES_REFUSED: &str =
    "The blob folder cannot take working files now; try again later.";

pub fn out_of_room(error: &io::Error) -> Option<Refusal> {
    matches!(
        error.kind(),
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded
    )
    .then(insufficient)
}

/// A write that ran out of room is `507`; any other failure is the store's.
fn unwritable(error: io::Error) -> Refusal {
    if let Some(refusal) = out_of_room(&error) {
        return refusal;
    }
    tracing::error!(%error, "A blob write failed");
    unavailable()
}

fn no_working_file(error: io::Error) -> Refusal {
    if let Some(refusal) = out_of_room(&error) {
        return refusal;
    }
    tracing::error!(%error, "A working file was not made");
    Refusal::new(Code::BlobStoreUnavailable, WORKING_FILES_REFUSED)
}

fn joined<T>(outcome: std::result::Result<T, tokio::task::JoinError>) -> Result<T> {
    outcome.map_err(|error| Refusal::internal(&format!("a blob task did not finish: {error}")))
}

/// A disconnected caller abandons its wait without cancelling the work.
async fn owned<T: Send + 'static>(
    work: impl Future<Output = Result<T>> + Send + 'static,
) -> Result<T> {
    joined(tokio::spawn(provenance::carried(work)).await)?
}

fn failed(refused: Refusal) -> Failed {
    Failed::Io(io::Error::other(refused))
}

fn refusal_in(failure: &Failed) -> Option<Refusal> {
    match failure {
        Failed::Io(error) => error.get_ref()?.downcast_ref::<Refusal>().cloned(),
        Failed::Late => None,
    }
}

/// Bytes on the disk that no record names yet, locked against deletion until it is dropped, once the record's write has ended.
struct Placed {
    recording: Recording,
    _held: store::Held,
}

#[derive(Clone)]
pub struct Recording {
    blob: Blob,
    store_id: String,
    replicates: bool,
}

impl Recording {
    pub fn record(
        &self,
        tx: &rusqlite::Transaction<'_>,
        holder: Option<&str>,
        at: &str,
    ) -> Result<Blob> {
        let recorded = rows::record_upload(tx, &self.blob, &self.store_id, holder, at)?;
        rows::deleted(tx, &self.blob.hash, &self.store_id, "")?;
        if self.replicates {
            housekeeping::bring_forward(tx, REPLICATE, at)?;
        }
        Ok(recorded)
    }
}

/// An upload that is arriving. Its file goes when this does, unless `place_upload` placed it.
pub struct Intake {
    staged: Option<Staged>,
    disk: Arc<Disk>,
    faults: Arc<Faults>,
    reserve: u64,
    mime_type: String,
}

impl Intake {
    /// Removes the file on a blocking task, so that when this returns it is gone.
    pub async fn discard(mut self) {
        if let Some(staged) = self.staged.take() {
            let _ = tokio::task::spawn_blocking(move || staged.discard()).await;
        }
    }

    pub async fn push(&mut self, bytes: impl AsRef<[u8]> + Send + 'static) -> Result<()> {
        let Some(mut staged) = self.staged.take() else {
            return Err(Refusal::internal("an upload was pushed after it finished"));
        };
        let (faults, disk, reserve) = (self.faults.clone(), self.disk.clone(), self.reserve);
        let (staged, outcome) = joined(
            tokio::task::spawn_blocking(move || {
                let outcome = room(&faults, disk.root(), reserve, 0)
                    .and_then(|()| staged.append(bytes.as_ref()).map_err(unwritable));
                (staged, outcome)
            })
            .await,
        )?;
        self.staged = Some(staged);
        outcome
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Retry {
    Trouble,
    Changed,
    Settle,
}

impl App {
    /// A queued follow covers requests made before it reads the settings.
    pub fn ask_stores_to_follow(self: &Arc<App>) {
        self.blobs.asks.fetch_add(1, Ordering::SeqCst);
        let wanted = Wanted::of(&self.settings.live());
        self.blobs.folders.late.want(wanted.folder());
        if !self.blobs.asked.swap(true, Ordering::SeqCst) {
            let app = self.clone();
            tokio::spawn(async move {
                let _ = app.follow_stores(Retry::Changed).await;
            });
        }
    }

    pub(super) fn take_late_folders(self: &Arc<App>) {
        let (app, late) = (Arc::downgrade(self), self.blobs.folders.late.clone());
        let changed = self.blobs.refused.clone();
        tokio::spawn(async move {
            loop {
                let refused = {
                    let Some(app) = app.upgrade() else { return };
                    app.blobs.refused_folder()
                };
                let look_again = async {
                    match refused {
                        Some(root) => {
                            tokio::time::sleep(REFUSED_LOOK_EVERY).await;
                            folder::refused(&root).await.is_none()
                        }
                        None => std::future::pending().await,
                    }
                };
                let taken = tokio::select! {
                    () = late.answered() => true,
                    given = look_again => given,
                    () = changed.notified() => false,
                };
                let Some(app) = app.upgrade() else { return };
                if *app.stop.borrow() {
                    return;
                }
                if !taken {
                    continue;
                }
                if let Err(refused) = app.follow_stores(Retry::Trouble).await {
                    tracing::error!(%refused, "A backup folder that answered late was not taken");
                }
                late.drop_answered();
            }
        });
    }

    pub async fn settle_stores(self: &Arc<App>, retry: Retry) -> Result<()> {
        let doubted = self.blobs.settings_doubted.load(Ordering::SeqCst);
        if doubted > 0 && stored::reload(self).await {
            let _ = self.blobs.settings_doubted.compare_exchange(
                doubted,
                0,
                Ordering::SeqCst,
                Ordering::SeqCst,
            );
        }
        self.follow_stores(retry).await?;
        if self.blobs.settings_doubted.load(Ordering::SeqCst) > 0 {
            return Err(Refusal::new(
                Code::BlobStoreUnavailable,
                "The settings could not be read again after a change of them whose outcome is \
                 not known.",
            ));
        }
        Ok(())
    }

    async fn named_store(self: &Arc<App>) -> Result<Wanted> {
        let rows = self.db.read(stored::rows).await?;
        Ok(Wanted::of(&self.settings.candidate(&rows)))
    }

    async fn record_stores(self: &Arc<App>, attached: &Attached) -> Result<Recorded> {
        self.faults.hold(HOLD_STORES_RECORD, None).await;
        let (app, wanted) = (self.clone(), attached.wanted.clone());
        let usable = attached.trouble.is_none();
        let (rows, at) = (store_rows(&self.blobs.disk, attached), self.clock.stamp());
        let recorded = self
            .db
            .write(Write::own(), move |tx| {
                let named = Wanted::of(&app.settings.candidate(&stored::rows(tx)?));
                if named != wanted {
                    return Ok(Recorded::Superseded);
                }
                let generation = app.settings.generation();
                write_stores(tx, &rows, &at)?;
                if usable {
                    backups::run_a_failed_one_again(tx, &at)?;
                }
                if app.faults.fail(FAIL_STORES_RECORD, None) {
                    return Err(io_refusal());
                }
                Ok(Recorded::At(generation))
            })
            .await?;
        if matches!(recorded, Recorded::At(_)) && self.faults.fail(FAIL_STORES_RECORD_LOST, None) {
            return Err(Refusal {
                commit_failed: true,
                ..io_refusal()
            });
        }
        Ok(recorded)
    }

    /// Settles `claim`, an adopt's own claim on the backup folder, against the record without
    /// letting go of the folder's lock first, so no other server settles it meanwhile. A claim
    /// this does not settle stays held for the next follow.
    pub(crate) async fn settle_claim(&self, folder: &Arc<Folder>, claim: Claim) -> Result<()> {
        folder.hold_unsettled(claim);
        self.settle_folder(folder).await
    }

    pub(crate) async fn settle_folder(&self, folder: &Arc<Folder>) -> Result<()> {
        let deadline = self.blobs.check();
        let late = || async {
            if let Some(held) = folder::refused(folder.root()).await {
                return Refusal::new(Code::BlobStoreUnavailable, held.message);
            }
            Refusal::new(
                Code::BlobStoreUnavailable,
                format!(
                    "The backup folder {} did not answer in time, so the store it holds is not \
                     known. Check that its disk is mounted and answering, then try again.",
                    folder.root().display()
                ),
            )
        };
        if folder.claim_unended() {
            return Err(late().await);
        }
        self.faults.hold(HOLD_FOLDER_SETTLE, None).await;
        let locator = folder.files().root().display().to_string();
        let recorded = self
            .db
            .read(move |tx| rows::folder_at(tx, &locator))
            .await?;
        match folder
            .within(deadline, move |folder| folder.settle(recorded), |()| {})
            .await
        {
            Err(_) => Err(late().await),
            Ok(Ok(())) => Ok(()),
            // The record stays in doubt, so the next follow tries again.
            Ok(Err(error)) => {
                tracing::warn!(%error, "The backup folder's claim by an adopt could not be settled");
                if let Some(held) = folder::refused(folder.root()).await {
                    return Err(Refusal::new(Code::BlobStoreUnavailable, held.message));
                }
                Err(Refusal::new(
                    Code::BlobStoreUnavailable,
                    format!(
                        "The backup folder {} keeps the claim of an adopt that did not finish, \
                         and the claim could not be settled: {error}. Check that the folder is \
                         writable; the server settles it once it can.",
                        folder.root().display()
                    ),
                ))
            }
        }
    }

    /// Its own task keeps cancellation from separating the record and swap.
    async fn follow(self: &Arc<App>, retry: Retry) -> Result<()> {
        let blobs = &self.blobs;
        let _one = blobs.following.lock().await;
        blobs.asked.store(false, Ordering::SeqCst);
        let mut tried: Option<Wanted> = None;
        let mut kept: Option<Arc<Attached>> = None;
        loop {
            // Read before the settings, so an ask after this read is never taken as covered.
            let asks = blobs.asks.load(Ordering::SeqCst);
            let wanted = match self.named_store().await {
                Ok(wanted) => wanted,
                Err(refused) => {
                    if let Some(next) = kept.take() {
                        next.let_go();
                    }
                    blobs.doubt_record();
                    tracing::error!(%refused, "The settings could not be read to follow them");
                    return Err(unrecorded());
                }
            };
            if let Some(stale) = kept.take_if(|next| next.wanted != wanted) {
                stale.let_go();
            }
            let current = blobs.attached.load_full();
            let next = match kept.take() {
                Some(next) => next,
                None if current.wanted == wanted
                    && (current.trouble.is_none()
                        || retry == Retry::Settle
                        || (retry == Retry::Changed && current.asks == asks)
                        || tried.as_ref() == Some(&wanted)) =>
                {
                    if !blobs.record_doubted.load(Ordering::SeqCst) {
                        return Ok(());
                    }
                    if let Some(folder) = &current.folder
                        && let Err(refused) = self.settle_folder(folder).await
                    {
                        tracing::error!(%refused, "The backup folder in use could not be checked against its record");
                        return Err(refused);
                    }
                    match self.record_stores(&current).await {
                        Ok(Recorded::At(_)) => blobs.record_doubted.store(false, Ordering::SeqCst),
                        Ok(Recorded::Superseded) => {}
                        Err(refused) => {
                            tracing::error!(%refused, "The stores in use could not be recorded");
                            return Err(unrecorded());
                        }
                    }
                    continue;
                }
                None => {
                    tried = Some(wanted.clone());
                    let attached = attach(&self.db, wanted, &blobs.folders, FOLDER_DEADLINE).await;
                    Arc::new(Attached { asks, ..attached })
                }
            };
            let generation = match self.record_stores(&next).await {
                Ok(Recorded::At(generation)) => generation,
                Ok(Recorded::Superseded) => {
                    next.let_go();
                    continue;
                }
                Err(refused) => {
                    next.let_go();
                    blobs.doubt_record();
                    tracing::error!(%refused, "The stores in use could not be recorded; the old ones stay");
                    return Err(unrecorded());
                }
            };
            self.faults.hold(HOLD_STORES_SWAP, None).await;
            let swapped = self
                .settings
                .unless_staged(generation, || blobs.attached.swap(next.clone()));
            let Some(old) = swapped else {
                // A change staged after the record may name another store; it is read again.
                blobs.doubt_record();
                kept = Some(next);
                continue;
            };
            blobs.record_doubted.store(false, Ordering::SeqCst);
            if next.folder_access == Some(Access::Refused) {
                blobs.refused.notify_one();
            }
            match &next.trouble {
                Some(trouble) => tracing::error!("{trouble}"),
                None => tracing::info!("The store beside the disk follows the settings"),
            }
            blobs.let_go_of(old).await;
        }
    }

    pub async fn follow_stores(self: &Arc<App>, retry: Retry) -> Result<()> {
        let app = self.clone();
        joined(tokio::spawn(async move { app.follow(retry).await }).await)?
    }

    /// Whether the caller may upload, on the types registered now.
    pub async fn check_upload(&self, caller: &Caller) -> Result<()> {
        let cache = self.catalog_handle();
        let catalog = self
            .db
            .read(move |tx| catalog::current(&cache, tx, Snapshot::Committed))
            .await?;
        caller.require_upload(catalog.provenance.keys().map(String::as_str))
    }

    /// Refuses a body declared too large for the room, then opens a file for it.
    pub async fn begin_upload(&self, declared: Option<u64>, mime_type: String) -> Result<Intake> {
        let reserve = self.settings.live().get(DISK_RESERVE_BYTES);
        let disk = self.blobs.disk.clone();
        let faults = self.faults.clone();
        joined(
            tokio::task::spawn_blocking(move || {
                room(&faults, disk.root(), reserve, declared.unwrap_or(0))?;
                let staged = disk.stage().map_err(unwritable)?;
                Ok(Intake {
                    staged: Some(staged),
                    disk,
                    faults,
                    reserve,
                    mime_type,
                })
            })
            .await,
        )?
    }

    pub fn upload_idle(&self) -> Duration {
        self.settings.start.tuning.upload_idle
    }

    pub fn room(&self) -> Room {
        Room::new(
            self.faults.clone(),
            self.blobs.disk.root().to_path_buf(),
            self.settings.live().get(DISK_RESERVE_BYTES),
        )
    }

    pub fn blob_read_idle(&self) -> Duration {
        self.settings.start.tuning.blob_read_idle
    }

    /// A restore keeps its blob locks until commit, so waiting writers must hear its refusal.
    pub(crate) async fn lock_to_write(&self, hash: &Hash) -> Result<store::Held> {
        tokio::select! {
            biased;
            refusal = self.db.writes_refusing() => Err(refusal),
            held = self.blobs.gate.lock(hash) => Ok(held),
        }
    }

    /// A refusal is answered only once the staged file is gone.
    async fn place_upload(&self, mut intake: Intake) -> Result<Placed> {
        let Some(staged) = intake.staged.take() else {
            return Err(Refusal::internal("an upload finished twice"));
        };
        let spooled = staged.unspool();
        let placed = self.place_staged(staged, &intake.mime_type).await;
        if placed.is_err() {
            let _ = tokio::task::spawn_blocking(move || spooled.run()).await;
        }
        placed
    }

    async fn place_staged(&self, staged: Staged, mime_type: &str) -> Result<Placed> {
        if staged.size() == 0 {
            return Err(
                Refusal::validation("The body is empty; send the bytes to keep.")
                    .with_detail("field", "body"),
            );
        }
        let mut staged = staged;
        let (staged, hash) = joined(
            tokio::task::spawn_blocking(move || staged.seal().map(|hash| (staged, hash))).await,
        )?
        .map_err(unwritable)?;
        let size = staged.size();
        let held = self.lock_to_write(&hash).await?;
        if self.blobs.gate.unfinished(&hash) {
            return Err(unavailable());
        }
        let disk = Store::Disk(self.blobs.disk.clone());
        if let Err(failure) = self.finish_deletion(&disk, &hash).await {
            tracing::warn!(
                ?failure,
                "A queued deletion of an upload's bytes did not finish"
            );
            return Err(refusal_in(&failure).unwrap_or_else(unavailable));
        }
        let (queued, at) = (hash.clone(), self.clock.stamp());
        let disk_id = self.blobs.disk.id().to_string();
        self.db
            .write(Write::own(), move |tx| {
                rows::queue_deletion(tx, &queued, &disk_id, "", &at)
            })
            .await?;
        let (target, placed, faults) = (self.blobs.disk.clone(), hash.clone(), self.faults.clone());
        let mut staged = staged;
        self.blobs
            .writing(&hash, size, async move {
                let name = placed.clone();
                tokio::task::spawn_blocking(move || target.publish(&mut staged, &placed))
                    .await
                    .map_err(io::Error::other)??;
                faults.heal(name.as_str(), true);
                Ok(())
            })
            .await
            .map_err(|failure| match failure {
                Failed::Late => unavailable(),
                Failed::Io(error) => unwritable(error),
            })?;
        Ok(Placed {
            recording: Recording {
                blob: Blob {
                    hash,
                    mime_type: mime_type.to_string(),
                    size_bytes: size,
                },
                store_id: self.blobs.disk.id().to_string(),
                replicates: self.blobs.replicates(),
            },
            _held: held,
        })
    }

    /// Holds the blob lock through the record's commit, even if the caller disconnects.
    pub async fn keep_upload<T, F>(
        self: &Arc<App>,
        caller: &Caller,
        action: &'static str,
        intake: Intake,
        job: F,
    ) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&Unit<'_, '_>, &Recording) -> Result<T> + Send + 'static,
    {
        let (app, caller) = (self.clone(), caller.clone());
        owned(async move {
            let placed = app.place_upload(intake).await?;
            let recording = placed.recording.clone();
            let written = app
                .write(&caller, action, move |unit| job(unit, &recording))
                .await;
            drop(placed);
            written
        })
        .await
    }

    pub async fn finish_upload(self: &Arc<App>, caller: &Caller, intake: Intake) -> Result<Blob> {
        let cache = self.catalog_handle();
        self.keep_upload(caller, "blob.upload", intake, move |unit, recording| {
            let catalog = catalog::current(&cache, unit.tx(), Snapshot::Pending)?;
            unit.caller
                .require_upload(catalog.provenance.keys().map(String::as_str))?;
            let holder = unit.caller.credential_handle();
            let blob = recording.record(unit.tx(), Some(&holder), &unit.at)?;
            unit.audit(
                "blob",
                blob.hash.as_str(),
                Some(json!({ "mime_type": blob.mime_type, "size_bytes": blob.size_bytes })),
            )?;
            Ok(blob)
        })
        .await
    }

    /// The caller holds the blob's lock.
    async fn finish_deletion(&self, store: &Store, hash: &Hash) -> std::result::Result<(), Failed> {
        let (blob, id) = (hash.clone(), store.id().to_string());
        let queued = self
            .db
            .read(move |tx| rows::deletion(tx, &blob, &id))
            .await
            .map_err(failed)?;
        for (object, recorded) in queued {
            let outcome = if recorded {
                Ok(())
            } else {
                self.blobs.delete(store, hash, &object).await
            };
            let (blob, id, gone) = (hash.clone(), store.id().to_string(), object.clone());
            let error = match &outcome {
                Ok(()) => None,
                Err(Failed::Late) => {
                    Some("the store did not finish the delete in time".to_string())
                }
                Err(Failed::Io(error)) => Some(error.to_string()),
            };
            self.db
                .write(Write::own(), move |tx| match &error {
                    None => rows::deleted(tx, &blob, &id, &gone),
                    Some(error) => rows::deletion_failed(tx, &blob, &id, &gone, error),
                })
                .await
                .map_err(failed)?;
            outcome?;
        }
        Ok(())
    }

    pub(crate) fn found_in(
        tx: &rusqlite::Transaction<'_>,
        caller: Option<&Caller>,
        hash: &Hash,
    ) -> Result<Found> {
        let Some(blob) = rows::find(tx, hash)? else {
            return Err(not_found());
        };
        if let Some(caller) = caller
            && !caller.may_read_blob(rows::lenders(tx, hash))?
        {
            return Err(not_found());
        }
        let recorded = !rows::copies(tx, hash)?.is_empty();
        let held = rows::holders(tx, hash)?;
        Ok(Found {
            blob,
            held,
            recorded,
        })
    }

    pub(crate) fn blob_type(tx: &rusqlite::Transaction<'_>, hash: &Hash) -> Result<Option<String>> {
        Ok(rows::find(tx, hash)?.map(|blob| blob.mime_type))
    }

    pub(crate) fn copy_recorded(tx: &rusqlite::Transaction<'_>, hash: &Hash) -> Result<bool> {
        Ok(!rows::holders(tx, hash)?.is_empty())
    }

    pub async fn inspect_stores(&self, hash: Option<&str>) -> Result<serde_json::Value> {
        let hash = hash.map(Hash::parse).transpose()?;
        let mut stores = Vec::new();
        for store in self.blobs.attached() {
            let (holds, intact) = match &hash {
                Some(hash) => self.blobs.holding(&store, hash).await,
                None => (false, false),
            };
            stores.push(json!({
                "id": store.id(),
                "kind": store.kind(),
                "holds": holds,
                "intact": intact,
            }));
        }
        let disk = self.blobs.disk.clone();
        let spool = joined(tokio::task::spawn_blocking(move || disk.spool()).await)?
            .map_err(|error| Refusal::internal(&error.to_string()))?;
        let spool: Vec<_> = spool
            .into_iter()
            .map(|(name, size)| json!({ "name": name, "size": size }))
            .collect();
        Ok(json!({ "stores": stores, "spool": spool }))
    }

    /// A blob the caller may read; one it may not read is answered as an unknown one.
    pub async fn find_blob(&self, caller: &Caller, hash: &Hash) -> Result<Found> {
        let (caller, hash) = (caller.clone(), hash.clone());
        self.db
            .read(move |tx| App::found_in(tx, Some(&caller), &hash))
            .await
    }

    /// A blob the caller uploaded or may read, by the rule that lets a write name a file's bytes.
    pub async fn find_proved_blob(&self, caller: &Caller, hash: &Hash) -> Result<Found> {
        let (caller, hash) = (caller.clone(), hash.clone());
        self.db
            .read(move |tx| App::proved_in(tx, &caller, &hash))
            .await
    }

    /// One answer for a blob that is not held and one the caller has no proof of.
    pub(crate) fn proved_in(
        tx: &rusqlite::Transaction<'_>,
        caller: &Caller,
        hash: &Hash,
    ) -> Result<Found> {
        let blob = rows::find(tx, hash)?;
        let proved = caller.proves_blob(
            blob.is_some(),
            || rows::proved(tx, hash.as_str(), &caller.credential_handle()),
            rows::lenders(tx, hash),
        )?;
        let Some(blob) = blob.filter(|_| proved) else {
            return Err(not_found());
        };
        Ok(Found {
            blob,
            held: rows::holders(tx, hash)?,
            recorded: !rows::copies(tx, hash)?.is_empty(),
        })
    }

    /// A copy only in a detached or silent store is a store that failed, not an unknown blob.
    pub async fn bytes_of(&self, found: &Found, first: u64, length: u64) -> Result<ByteStream> {
        if !found.recorded {
            return Err(not_found());
        }
        for store in self.blobs.attached() {
            let Some(object) = found.object_in(&store) else {
                continue;
            };
            match self
                .blobs
                .open_bytes(&store, &found.blob.hash, object, first, length)
                .await
            {
                Ok(bytes) => return Ok(bytes),
                Err(failure) => {
                    tracing::warn!(
                        store = store.kind(),
                        ?failure,
                        "A store did not open a blob"
                    );
                }
            }
        }
        Err(unavailable())
    }

    pub async fn check_bytes(&self, found: &Found) -> Result<()> {
        if !found.recorded {
            return Err(not_found());
        }
        for store in self.blobs.attached() {
            let Some(object) = found.object_in(&store) else {
                continue;
            };
            match self
                .blobs
                .answers_for(&store, &found.blob.hash, object)
                .await
            {
                Ok(()) => return Ok(()),
                Err(failure) => {
                    tracing::warn!(
                        store = store.kind(),
                        ?failure,
                        "A store did not answer for a blob"
                    );
                }
            }
        }
        Err(unavailable())
    }

    pub async fn open_held(&self, hash: &Hash) -> Result<Option<(Opened, Blob)>> {
        let looked = hash.clone();
        let found = self
            .db
            .read(move |tx| {
                if rows::find(tx, &looked)?.is_none() {
                    return Ok(None);
                }
                App::found_in(tx, None, &looked).map(Some)
            })
            .await?;
        let Some(found) = found.filter(|found| !found.held.is_empty()) else {
            return Ok(None);
        };
        let hash = &found.blob.hash;
        for store in self.blobs.attached() {
            let Some(object) = found.object_in(&store) else {
                continue;
            };
            let opened = match &store {
                Store::Disk(disk) if self.faults.lie(hash.as_str()) != Some(Lie::Damaged) => self
                    .blobs
                    .open_file(disk, hash)
                    .await
                    .map(|file| Opened { file, spool: None }),
                _ => {
                    let reserve = self.settings.live().get(DISK_RESERVE_BYTES);
                    let (faults, disk) = (self.faults.clone(), self.blobs.disk.clone());
                    let size = found.blob.size_bytes;
                    joined(
                        tokio::task::spawn_blocking(move || {
                            room(&faults, disk.root(), reserve, size)
                        })
                        .await,
                    )??;
                    self.blobs.spool(&store, &found.blob, object).await
                }
            };
            match opened {
                Ok(opened) => return Ok(Some((opened, found.blob))),
                Err(failure) => {
                    tracing::warn!(
                        store = store.kind(),
                        ?failure,
                        "A store did not open a blob to read"
                    );
                }
            }
        }
        Err(unavailable())
    }

    pub async fn mint_link(&self, caller: &Caller, hash: &Hash, ttl: u64) -> Result<Link> {
        let found = self.find_blob(caller, hash).await?;
        if let Some(s3) = &self.blobs.s3()
            && let Some(object) = found.object_in(&Store::S3(s3.clone()))
        {
            let lifetime = Duration::from_secs(ttl);
            return match s3.link(object, lifetime, self.blobs.check()).await {
                Ok(url) => Ok(Link {
                    url,
                    ttl_seconds: ttl,
                }),
                Err(error) => {
                    tracing::warn!(%error, "The object store made no link");
                    Err(unavailable())
                }
            };
        }
        let expires_ms = i64::try_from(ttl)
            .ok()
            .and_then(|seconds| seconds.checked_mul(1000))
            .and_then(|ms| self.clock.now_ms().checked_add(ms))
            .ok_or_else(|| Refusal::internal("a link's expiry did not fit"))?;
        let signature = self.blobs.signer.sign(&found.blob.hash, expires_ms)?;
        Ok(Link {
            url: link::url(
                self.addresses().sign_in().origin(),
                &found.blob.hash,
                expires_ms,
                &signature,
            ),
            ttl_seconds: ttl,
        })
    }

    /// A link is checked here and now, whatever happened to the key that minted it.
    pub async fn find_linked(&self, hash: &Hash, expires: &str, signature: &str) -> Result<Found> {
        let expires_ms = expires.parse::<i64>().ok();
        let live = expires_ms.is_some_and(|ms| ms >= self.clock.now_ms());
        let signed = expires_ms.is_some_and(|ms| self.blobs.signer.verifies(hash, ms, signature));
        if !(live && signed) {
            return Err(super::access::unauthorized());
        }
        let hash = hash.clone();
        self.db.read(move |tx| App::found_in(tx, None, &hash)).await
    }

    pub async fn blob_copies(&self, caller: &Caller, hash: &Hash) -> Result<Vec<CopyRecord>> {
        let (caller, hash) = (caller.clone(), hash.clone());
        self.db
            .read(move |tx| {
                App::found_in(tx, Some(&caller), &hash)?;
                rows::copies(tx, &hash)
            })
            .await
    }

    pub async fn blob_stores(&self, caller: &Caller) -> Result<(Vec<StoreRecord>, u64)> {
        caller.require(Permission::InstanceRead)?;
        let mut stores = self.db.read(rows::stores).await?;
        if let Some(s3) = self.blobs.s3()
            && let Some(error) = s3.fault()
        {
            for store in &mut stores {
                if store.id == s3.id() && store.detached_at.is_none() {
                    store.error = Some(error.clone());
                }
            }
        }
        Ok((stores, self.settings.live().get(BLOB_MIN_COPIES)))
    }

    pub async fn blob_orphans(
        &self,
        caller: &Caller,
        limit: i64,
        cursor: Option<&str>,
    ) -> Result<(OrphanPage, Option<String>)> {
        caller.require(Permission::InstanceRead)?;
        let secret = &self.cursor_secret;
        let after = cursor
            .map(|cursor| secret.open_at(ORPHANS_CURSOR, cursor))
            .transpose()?;
        let page = self
            .db
            .read(move |tx| rows::orphans(tx, after.as_ref(), limit))
            .await?;
        let next = page
            .next
            .as_ref()
            .map(|(at, hash)| secret.issue_at(ORPHANS_CURSOR, at, hash))
            .transpose()?;
        Ok((page, next))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use crate::db::migrate::MIGRATIONS;
    use crate::db::{Lock, Options};
    use crate::settings::DatabasePath;
    use crate::settings::sealed::Secret;

    use super::*;

    fn database() -> Db {
        let options = Options {
            path: DatabasePath::Memory,
            write_wait: Duration::from_secs(5),
            readers: 1,
            migrations: MIGRATIONS,
            reserve: 0,
            upgrade_marks: None,
            sealer: std::sync::Arc::new(crate::settings::sealed::Sealer::for_tests()),
        };
        let lock = Lock::take(&options.path)
            .map_err(|failure| failure.message)
            .unwrap();
        Db::open(&options, lock, Arc::default())
            .map_err(|failure| failure.message)
            .unwrap()
    }

    /// A backup folder whose disk stays silent until `answer`: reading a FIFO waits for a writer.
    struct Silent {
        dir: tempfile::TempDir,
        marker: PathBuf,
    }

    impl Silent {
        fn new() -> Silent {
            let dir = tempfile::TempDir::new().unwrap();
            let area = folder::area_in(dir.path(), "instance");
            fs::create_dir_all(&area).unwrap();
            let marker = area.join(MARKER);
            let made = std::process::Command::new("mkfifo").arg(&marker).status();
            assert!(made.unwrap().success());
            Silent { dir, marker }
        }

        fn wanted(&self) -> Wanted {
            Wanted::Folder(self.dir.path().to_path_buf())
        }

        fn answer(&self) {
            use std::io::Write as _;
            use std::os::unix::fs::OpenOptionsExt as _;
            let writer = fs::OpenOptions::new()
                .write(true)
                .custom_flags(libc::O_NONBLOCK)
                .open(&self.marker);
            fs::remove_file(&self.marker).unwrap();
            writer.unwrap().write_all(b"").unwrap();
        }
    }

    const SOON: Duration = Duration::from_millis(100);

    #[tokio::test(flavor = "multi_thread")]
    async fn a_folder_that_does_not_answer_is_opened_once_however_often_it_is_asked() {
        let (silent, db) = (Silent::new(), database());
        let folders = Folders::new("instance", Vec::new());
        for _ in 0..5 {
            let attached = attach(&db, silent.wanted(), &folders, SOON).await;
            assert!(attached.trouble.is_some());
            // Turning away and back joins the opening that is still under way.
            attach(&db, Wanted::Disk, &folders, SOON).await;
        }
        let attached = attach(&db, silent.wanted(), &folders, SOON).await;
        assert!(attached.trouble.is_some());
        assert_eq!(folders.under_way(), 1);

        silent.answer();
        tokio::time::timeout(Duration::from_secs(10), folders.late.answered())
            .await
            .expect("nothing said that the folder answered");
        let attached = attach(&db, silent.wanted(), &folders, SOON).await;
        assert!(attached.trouble.is_none(), "{:?}", attached.trouble);
        assert!(silent.marker.exists());
        assert_eq!(folders.under_way(), 0);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_folder_that_answers_after_the_owner_turned_away_is_not_written_to() {
        let (silent, db) = (Silent::new(), database());
        let folders = Folders::new("instance", Vec::new());
        let attached = attach(&db, silent.wanted(), &folders, SOON).await;
        assert!(attached.trouble.is_some());
        attach(&db, Wanted::Disk, &folders, SOON).await;

        silent.answer();
        tokio::time::timeout(Duration::from_secs(10), async {
            while folders.under_way() > 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the opening did not end");
        assert!(!silent.marker.exists(), "the folder was taken");

        let attached = attach(&db, silent.wanted(), &folders, FOLDER_DEADLINE).await;
        assert!(attached.trouble.is_none(), "{:?}", attached.trouble);
        assert!(silent.marker.exists());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_folder_macos_allowed_that_is_slow_is_never_said_to_be_one_it_asks_about() {
        let (silent, db) = (Silent::new(), database());
        let answers = tempfile::NamedTempFile::new().unwrap();
        let answer = |said: &str| {
            let line = format!("{said} {}\n", silent.dir.path().display());
            fs::write(answers.path(), line).unwrap();
        };
        answer("asking");
        folder_access::stated::set(answers.path());
        let folders = Folders::new("instance", Vec::new());
        let attached = attach(&db, silent.wanted(), &folders, SOON).await;
        // The witness: the same folder, before its first listing returns.
        let (asked, said) = attached.trouble().unwrap();
        assert_eq!(asked, Some(Access::Asking));
        assert!(said.contains("macOS may be asking"), "{said}");

        answer("allowed");
        tokio::time::timeout(Duration::from_secs(10), async {
            while attached.trouble().unwrap().0.is_some() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("a folder whose listing returned was still said to be asked about");
        for found in [attached, attach(&db, silent.wanted(), &folders, SOON).await] {
            let (asked, said) = found.trouble().unwrap();
            assert_eq!(asked, None);
            assert!(said.contains("did not answer in time"), "{said}");
        }

        // Past the time after which the server says why a folder has not opened.
        let answers_late = async {
            tokio::time::sleep(Duration::from_millis(2_500)).await;
            silent.answer();
        };
        let taking = attach(&db, silent.wanted(), &folders, FOLDER_DEADLINE);
        let (attached, ()) = tokio::join!(taking, answers_late);
        assert_eq!(attached.trouble(), None);
    }

    async fn held_by_a_backup(db: &Db, folders: &Folders, root: &Path) -> (Attached, folder::Lock) {
        let wanted = Wanted::Folder(root.to_path_buf());
        let first = attach(db, wanted, folders, FOLDER_DEADLINE).await;
        assert!(first.trouble.is_none(), "{:?}", first.trouble);
        let rows = first.recorded();
        db.write(Write::own(), move |tx| {
            write_stores(tx, &rows, "2026-01-01T00:00:00Z")
        })
        .await
        .unwrap();
        let backup = first.folder.as_ref().unwrap().hold().unwrap();
        (first, backup)
    }

    #[tokio::test]
    async fn a_folder_named_again_after_it_went_away_and_came_back_waits_for_the_old_backup_and_is_taken_after()
     {
        let (db, parent) = (database(), tempfile::tempdir().unwrap());
        let root = parent.path().join("backups");
        fs::create_dir(&root).unwrap();
        let folders = Folders::new("instance", Vec::new());
        let (first, backup) = held_by_a_backup(&db, &folders, &root).await;
        let area = first.folder.as_ref().unwrap().area();
        let away = parent.path().join("away");
        fs::rename(&area, &away).unwrap();
        crate::folder_lock::as_removed(|| {
            assert!(
                first
                    .folder
                    .as_ref()
                    .unwrap()
                    .files()
                    .unwritable()
                    .is_some()
            );
        });
        fs::rename(&away, &area).unwrap();
        folders.lent.keep(first.let_go());

        // The witness: the folder is back and only the backup's lock keeps a store out.
        assert!(disk::Disk::open(&area, disk::Place::BackupFiles, None).is_err());
        let wanted = Wanted::Folder(root.clone());
        let second = attach(&db, wanted, &folders, FOLDER_DEADLINE).await;
        assert!(second.trouble.is_none(), "{:?}", second.trouble);
        let files = second.folder.as_ref().unwrap().files();
        assert!(files.unwritable().is_some_and(|found| found.waits));

        drop(backup);
        // No attachment is troubled, so the next write takes the folder with nothing to retry.
        assert!(second.folder.as_ref().unwrap().hold().is_ok());
    }

    #[tokio::test]
    async fn a_folder_named_again_while_it_is_away_waits_for_the_old_backup_when_it_is_back() {
        let (db, parent) = (database(), tempfile::tempdir().unwrap());
        let root = parent.path().join("backups");
        fs::create_dir(&root).unwrap();
        let folders = Folders::new("instance", Vec::new());
        let (first, backup) = held_by_a_backup(&db, &folders, &root).await;
        let area = first.folder.as_ref().unwrap().area();
        folders.lent.keep(first.let_go());
        let away = parent.path().join("away");
        fs::rename(&area, &away).unwrap();

        let wanted = Wanted::Folder(root.clone());
        let second = attach(&db, wanted, &folders, FOLDER_DEADLINE).await;
        assert!(second.trouble.is_none(), "{:?}", second.trouble);
        fs::rename(&away, &area).unwrap();
        let folder = second.folder.as_ref().unwrap();
        let found = folder.files().unwritable().unwrap();
        assert!(found.waits, "{}", found.why);

        drop(backup);
        assert!(folder.hold().is_ok());
    }

    fn refused_region() -> String {
        let alphabet = b"aenstx01-_";
        let mut names = vec![String::new()];
        for _ in 0..5 {
            names = names
                .iter()
                .flat_map(|name| {
                    alphabet
                        .iter()
                        .map(move |letter| format!("{name}{}", *letter as char))
                })
                .collect();
            if let Some(name) = names
                .iter()
                .find(|name| url::Url::parse(&format!("https://s3.{name}.amazonaws.com/")).is_err())
            {
                return name.clone();
            }
        }
        panic!("the rule refused no name");
    }

    fn signed_settings(region: String) -> ObjectStoreSettings {
        ObjectStoreSettings {
            bucket: "marfa".to_string(),
            region,
            endpoint: None,
            access_key_id: Some("key".to_string()),
            secret_access_key: Some(Secret::new("secret".to_string())),
            path_style: true,
            prefix: "marfa".to_string(),
            private_allowed: false,
        }
    }

    #[tokio::test]
    async fn a_store_client_that_fails_while_attaching_is_reported_trouble() {
        let db = database();
        let wanted = Wanted::Bucket(signed_settings(refused_region()));
        let folders = Folders::new("instance", Vec::new());
        let attached = attach(&db, wanted.clone(), &folders, FOLDER_DEADLINE).await;
        assert!(attached.s3.is_none());
        assert_eq!(attached.wanted, wanted);
        let trouble = attached.trouble.unwrap();
        assert!(trouble.contains("object store"), "{trouble}");
    }

    #[tokio::test]
    async fn a_store_client_that_fails_while_refilling_the_folder_is_reported_trouble() {
        let db = database();
        let wanted = Wanted::Bucket(signed_settings(refused_region()));
        let attached = refilling(&db, wanted, Path::new("/blobs")).await;
        let attached = attached.map_err(|failure| failure.message).unwrap();
        assert!(attached.s3.is_none());
        let trouble = attached.trouble.unwrap();
        assert!(trouble.contains("object store"), "{trouble}");
    }

    fn local_name_settings(private_allowed: bool) -> ObjectStoreSettings {
        ObjectStoreSettings {
            endpoint: Some("http://localhost:1".to_string()),
            private_allowed,
            ..signed_settings("us-east-1".to_string())
        }
    }

    #[tokio::test]
    async fn a_start_over_an_emptied_blob_folder_names_the_address_rules_that_refused_the_store() {
        let db = database();
        let refused = object_store(&db, &local_name_settings(false), Some(Path::new("/blobs")))
            .await
            .unwrap_err();
        assert!(
            refused.message.contains("allow_private_addresses"),
            "{}",
            refused.message
        );
        assert!(
            !refused.message.contains("did not answer"),
            "{}",
            refused.message
        );
        // The witness: with the rules allowing the address, the same store is one that did not answer.
        let silent = object_store(&db, &local_name_settings(true), Some(Path::new("/blobs")))
            .await
            .unwrap_err();
        assert!(
            silent.message.contains("did not answer"),
            "{}",
            silent.message
        );
    }
}
