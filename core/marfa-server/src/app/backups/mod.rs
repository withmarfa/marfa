//! Backup manifests name hash-addressed archive parts. File bytes live in the store.

pub mod adopt;
mod destination;
mod found;
mod health;
mod names;
pub(crate) mod parts;
mod records;
pub mod restore;
mod stock;
pub(crate) mod wording;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use bytes::Bytes;
use futures_util::StreamExt;
use futures_util::stream;
use rusqlite::Transaction;
use serde_json::{Value, json};
use tokio::sync::Mutex;

use super::App;
use super::access::{Caller, Permission};
use super::archive::{self, Out, Parted};
use super::blobs::folder::{self as backup_folder, Area, Folder};
use super::blobs::restore::Readable;
use super::blobs::store::{ByteStream, Store, file_stream, given};
use super::blobs::upkeep::{Replicated, replicate_one};
use super::blobs::{
    Attached, BLOB_FOLDER, Blob, Hash, Retry, Wanted, folder_shortfall, no_working_file, unsettled,
};
use super::clock::Stamp;
use super::faults::{HOLD_BACKUP_PUT, HOLD_BACKUP_READ};
use super::housekeeping::{self, Progress, Report, Run};
use super::refusal::{Code, Refusal, Result};
use crate::db::Write;
use crate::settings::registry::BACKUP_INTERVAL_SECONDS;

use super::blobs::s3::{names_one_object, refused_one_object};
#[cfg(test)]
pub(super) use destination::folder_not_there;
use destination::{Destination, on_folder};
pub use found::survey_folder;
pub use health::{BackupHealth, StoreFault};
pub use names::{Listing, doomed, instance_of, name_of, parse};
use parts::{Manifest, Part};
use records::{
    State, files_waiting, forget_failure_in_store, forget_refused, hold, newest_backup, reconcile,
    record_failure, record_put, refuse, refused, settle, state,
};
pub use records::{changes, held, put_back_changes};
use stock::Stock;
use wording::counted;

pub const FOLDER: &str = backup_folder::BACKUPS;
pub const PARTS: &str = backup_folder::PARTS;
const MANIFEST_READS: usize = 8;
const REPLICATION: &str = "blob-replicate";
const BACKUP: &str = "backup";

#[derive(Debug, Default)]
pub struct Backups {
    /// Serializes backup writes, folder adoption, and restore reads of backup parts.
    running: Mutex<()>,
    restoring: AtomicBool,
    adopting: AtomicBool,
    /// Set while a look at the backup folder is in flight, which a mount that hangs holds.
    looking: Arc<AtomicBool>,
    // Of the backup that holds `running`.
    pub(super) progress: Progress,
    // The file the backup waits for a copy of, which `blob-replicate` may be the one to copy.
    copying: Arc<std::sync::Mutex<Option<Hash>>>,
    /// Manifests this process began to write and saw fail, which may still land: a write that
    /// timed out can finish after its answer. No part is deleted while one is neither found nor
    /// forgotten.
    unsettled: std::sync::Mutex<BTreeSet<String>>,
}

impl Backups {
    fn unsettled(&self) -> std::sync::MutexGuard<'_, BTreeSet<String>> {
        self.unsettled
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn wait_for_copy(&self, hash: &Hash) {
        *self
            .copying
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(hash.clone());
    }

    pub(super) fn followed(&self, hash: &Hash, bytes: ByteStream) -> ByteStream {
        let (progress, copying, hash) = (self.progress.clone(), self.copying.clone(), hash.clone());
        bytes
            .inspect(move |_| {
                let copying = copying
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if copying.as_ref() == Some(&hash) {
                    progress.tick();
                }
            })
            .boxed()
    }

    fn holder(&self) -> Holder {
        if self.restoring.load(Ordering::Acquire) {
            Holder::Restore
        } else if self.adopting.load(Ordering::Acquire) {
            Holder::Adopt
        } else {
            Holder::Backup
        }
    }
}

#[derive(Clone, Copy)]
enum Holder {
    Backup,
    Adopt,
    Restore,
}

struct Flagged<'a>(&'a AtomicBool);

impl<'a> Flagged<'a> {
    fn begin(flag: &'a AtomicBool) -> Flagged<'a> {
        flag.store(true, Ordering::Release);
        Flagged(flag)
    }
}

impl Drop for Flagged<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

async fn settle_attempts(app: &Arc<App>, destination: &Destination) -> Result<()> {
    let store = destination.id().to_string();
    let looked = store.clone();
    let (pending, withdrawn) = app
        .db
        .read(move |tx| {
            let pending = tx
                .prepare_cached("SELECT 1 FROM backups WHERE store_id = ?1 AND confirmed = 0")?
                .exists([&looked])?;
            Ok((pending, refused(tx, &looked)?))
        })
        .await?;
    if !pending {
        return Ok(());
    }
    for name in &withdrawn {
        withdraw(app, destination, name).await;
    }
    let listed = destination.list_in(Area::Backups, &app.instance_id).await;
    let listed = destination.told("checking the last backup", listed).await?;
    let now = app.clock.instant();
    app.db
        .write(Write::own(), move |tx| {
            settle(
                tx,
                &store,
                listed.into_iter().map(|(name, _)| name),
                &withdrawn,
                now,
            )
        })
        .await
}

fn no_backup_destination() -> Refusal {
    Refusal::new(
        Code::NoBackupDestination,
        "This instance keeps no backups, because it has nowhere to put them. Set backup_path to \
         a folder, or object_store_bucket to an object store, to keep them.",
    )
}

fn running(holder: Holder) -> Refusal {
    let message = match holder {
        Holder::Restore => "A restore is reading a backup; try again once it ends.",
        Holder::Adopt => "An adopt of the backup folder is running; try again once it ends.",
        Holder::Backup => "A backup is running; try again once it ends.",
    };
    Refusal::new(Code::HousekeepingJobRunning, message)
}

pub fn scheduled(app: &App) -> bool {
    let settings = app.settings.live();
    Wanted::of(&settings) != Wanted::Disk && settings.get(BACKUP_INTERVAL_SECONDS) > 0
}

fn listed(instance: &str, name: &str, created_at: Stamp, size: u64) -> Value {
    json!({
        "name": name,
        "instance_id": instance,
        "created_at": created_at,
        "size_bytes": size,
    })
}

enum Outcome {
    Put {
        instance: String,
        name: String,
        taken: Stamp,
        size: u64,
        sent: u64,
        removed: usize,
        unremoved: usize,
        parts_removed: usize,
        lost: Vec<String>,
        waiting: u64,
    },
    Unchanged,
    Running {
        holder: Holder,
    },
}

impl Outcome {
    /// A housekeeping report holds only numbers, flags and text.
    fn report(&self) -> Value {
        match self {
            Outcome::Put {
                name,
                size,
                sent,
                removed,
                unremoved,
                parts_removed,
                lost,
                waiting,
                ..
            } => json!({
                "outcome": "put",
                "backup": name,
                "size_bytes": size,
                "sent_bytes": sent,
                "parts_removed": parts_removed,
                "removed": removed,
                "unremoved": unremoved,
                "blobs_lost": lost.len(),
                "blobs_waiting": waiting,
            }),
            other => other.to_json(),
        }
    }

    fn to_json(&self) -> Value {
        match self {
            Outcome::Put {
                instance,
                name,
                taken,
                size,
                sent,
                removed,
                unremoved,
                lost,
                waiting,
                ..
            } => json!({
                "outcome": "put",
                "backup": listed(instance, name, *taken, *size),
                "sent_bytes": sent,
                "removed": removed,
                "unremoved": unremoved,
                "blobs_lost": lost,
                "blobs_waiting": waiting,
            }),
            Outcome::Unchanged => json!({ "outcome": "unchanged" }),
            Outcome::Running { .. } => json!({ "outcome": "running" }),
        }
    }
}

const STANDS_STILL: &str = "No backup was taken, because an earlier one stopped making progress \
     and has not ended. If it does not end, restart the server.";

pub async fn job(app: Arc<App>, run: Run) -> Result<Report> {
    let began = app.blobs.attachment();
    let mut outcome = back_up(&app, false, None).await;
    if outcome.is_err() {
        // A run that failed in the store it began with says nothing of one taken meanwhile.
        let settled = app.follow_stores(Retry::Settle).await.is_ok();
        let now = app.blobs.attachment();
        if settled && now.trouble().is_none() && !Arc::ptr_eq(&began, &now) {
            outcome = back_up(&app, false, None).await;
        }
    }
    let outcome = outcome?;
    let stuck = matches!(
        outcome,
        Outcome::Running {
            holder: Holder::Backup
        }
    ) && run.stands_still(&app.backups.progress);
    Ok(Report {
        failure: stuck.then(|| STANDS_STILL.to_string()),
        ..Report::done(outcome.report())
    })
}

/// Past one part, so a multipart upload has begun before `backup:put` holds.
const HELD_AFTER: u64 = 16 * 1024 * 1024;

/// Holds a backup at `backup:put` once: as soon as more than `HELD_AFTER` bytes of its parts are
/// in hand, else with every byte of the last part it stores in hand, before the destination takes
/// that part whole, else before its manifest is written.
#[derive(Clone)]
struct Held {
    faults: Arc<super::faults::Faults>,
    sent: Arc<AtomicU64>,
    held: Arc<AtomicBool>,
}

impl Held {
    fn new(app: &App) -> Held {
        Held {
            faults: app.faults.clone(),
            sent: Arc::default(),
            held: Arc::default(),
        }
    }

    fn watch(&self, bytes: ByteStream, last: bool) -> ByteStream {
        stream::unfold((bytes, self.clone()), move |(mut bytes, held)| async move {
            let chunk = bytes.next().await;
            let due = match &chunk {
                Some(Ok(chunk)) => {
                    let len = chunk.len() as u64;
                    held.sent.fetch_add(len, Ordering::AcqRel) + len > HELD_AFTER
                }
                Some(Err(_)) => false,
                None => last,
            };
            if due {
                held.once().await;
            }
            chunk.map(|chunk| (chunk, (bytes, held)))
        })
        .boxed()
    }

    async fn once(&self) {
        if !self.held.swap(true, Ordering::AcqRel) {
            self.faults.hold(HOLD_BACKUP_PUT, None).await;
        }
    }
}

impl App {
    /// The destination the live settings name, which no attachment can stand in for.
    fn named_destination(&self) -> Result<Wanted> {
        match Wanted::of(&self.settings.live()) {
            Wanted::Disk => Err(no_backup_destination()),
            wanted => Ok(wanted),
        }
    }

    /// Whether the settings name a destination that the server has not taken yet.
    pub(crate) fn destination_opening(&self) -> bool {
        self.named_destination()
            .is_ok_and(|wanted| self.blobs.stores_in_use(&wanted).is_err() && self.blobs.settled())
    }

    /// The settings are read again after the follow, which may outlast several changes to them.
    async fn backup_stores(self: &Arc<App>) -> Result<Arc<Attached>> {
        let wanted = self.named_destination()?;
        let current = self.blobs.attachment();
        if current.is(&wanted) && self.blobs.settled() {
            return Ok(current);
        }
        let followed = self.follow_stores(Retry::Trouble).await;
        let wanted = self.named_destination()?;
        followed?;
        if !self.blobs.settled() {
            return Err(unsettled());
        }
        self.blobs.stores_in_use(&wanted)
    }

    async fn destination(self: &Arc<App>) -> Result<Destination> {
        let attached = self.backup_stores().await?;
        Destination::required(&attached)
    }

    pub async fn list_backups(self: &Arc<App>, caller: &Caller) -> Result<Vec<Value>> {
        caller.require(Permission::BackupsManage)?;
        let destination = self.destination().await?;
        let found = destination.list_all().await;
        let found = destination.told("listing the backups", found).await?;
        let withdrawn = self.refused_in(&destination).await?;
        let mut backups: Vec<(Stamp, String, String, u64)> = found
            .into_iter()
            .filter_map(|(parts, size)| match parts.as_slice() {
                [instance, name] if instance == &self.instance_id && withdrawn.contains(name) => {
                    None
                }
                [instance, name] if instance_of(instance) => {
                    Some((parse(name)?, instance.clone(), name.clone(), size))
                }
                _ => None,
            })
            .collect();
        backups.sort_by(|a, b| b.cmp(a));
        let (destination, idle) = (&destination, self.blob_read_idle());
        Ok(stream::iter(backups)
            .map(|(created_at, instance, name, size)| async move {
                let size = match destination.manifest(&instance, &name, idle).await {
                    Ok(Some((length, Ok(manifest)))) => manifest.size(length),
                    _ => size,
                };
                listed(&instance, &name, created_at, size)
            })
            .buffered(MANIFEST_READS)
            .collect()
            .await)
    }

    async fn refused_in(&self, destination: &Destination) -> Result<HashSet<String>> {
        let store = destination.id();
        self.db.read(move |tx| refused(tx, &store)).await
    }

    pub async fn run_backup(self: &Arc<App>, caller: &Caller) -> Result<Value> {
        caller.require(Permission::BackupsManage)?;
        let (app, asker) = (self.clone(), caller.clone());
        let outcome = tokio::spawn(async move { back_up(&app, true, Some(asker)).await })
            .await
            .map_err(|_| Refusal::internal("a backup's task ended early"))??;
        match outcome {
            Outcome::Running { holder } => Err(running(holder)),
            outcome => Ok(outcome.to_json()),
        }
    }
}
fn gone(tx: &Transaction<'_>, asker: &Caller, at: &str) -> Result<Option<Refusal>> {
    match asker
        .current(tx, at)
        .and_then(|now| now.require(Permission::BackupsManage))
    {
        Ok(()) => Ok(None),
        Err(refusal) if matches!(refusal.code, Code::Unauthorized | Code::Forbidden) => {
            Ok(Some(refusal))
        }
        Err(error) => Err(error),
    }
}

async fn gone_now(app: &App, asker: &Caller) -> Result<Option<Refusal>> {
    let (asker, at) = (asker.clone(), app.clock.stamp());
    app.db.read(move |tx| gone(tx, &asker, &at)).await
}

/// Deletes the manifest of refused backup `name`, then forgets it; a failure leaves both to the
/// next run.
async fn withdraw(app: &Arc<App>, destination: &Destination, name: &str) {
    if let Err(error) = destination
        .delete(Area::Backups, &app.instance_id, name)
        .await
    {
        tracing::error!(%error, backup = %name, "A refused backup's manifest was not deleted");
        return;
    }
    let (store, forgotten) = (destination.id(), name.to_string());
    if let Err(error) = app
        .db
        .write(Write::own(), move |tx| {
            forget_refused(tx, &store, &forgotten)
        })
        .await
    {
        tracing::error!(error = %error.message, backup = %name, "A refused backup was not forgotten");
    }
}

async fn refuse_if_gone(app: &App, store: String, name: String, asker: Caller) {
    let at = app.clock.stamp();
    let marked = app
        .db
        .write(Write::own(), move |tx| {
            if gone(tx, &asker, &at)?.is_some() {
                refuse(tx, &store, &name)?;
            }
            Ok(())
        })
        .await;
    if let Err(error) = marked {
        tracing::error!(error = %error.message, "A refused backup was not marked refused");
    }
}

/// Whether the last run leaves a scheduled run of an unchanged instance nothing to add: it put a
/// whole backup, or one without files that no store gives whole yet. A run that put none is run
/// again.
async fn nothing_to_add(app: &App, held: &State) -> Result<bool> {
    if held.failures == 0 {
        return Ok(true);
    }
    let Some(lost) = &held.lost else {
        return Ok(false);
    };
    let Ok(lost) = serde_json::from_str::<Vec<String>>(lost) else {
        tracing::warn!("The files the last backup was put without do not read, so one is taken");
        return Ok(false);
    };
    // Bytes that come back change nothing the database counts, so each file is asked for.
    for hash in lost {
        let Ok(hash) = Hash::parse(&hash) else {
            tracing::warn!("A file the last backup was put without does not read, so one is taken");
            return Ok(false);
        };
        if app.given_again(&hash).await? {
            return Ok(false);
        }
        app.backups.progress.tick();
    }
    Ok(true)
}

async fn back_up(app: &Arc<App>, forced: bool, asker: Option<Caller>) -> Result<Outcome> {
    let destination = app.destination().await?;
    let Ok(_running) = app.backups.running.try_lock() else {
        return Ok(Outcome::Running {
            holder: app.backups.holder(),
        });
    };
    app.backups.progress.tick();
    // The backup's record would wait behind the restore's write hold.
    if forced && let Some(refusal) = app.db.writes_held() {
        return Err(refusal);
    }
    let store = destination.id();
    let (held, newest, withdrawn) = app
        .db
        .read(move |tx| Ok((state(tx)?, newest_backup(tx, &store)?, refused(tx, &store)?)))
        .await?;
    let current = held.backed_up == Some(held.changes)
        && held.backed_up_version == Some(archive::VERSION as i64)
        && newest.is_some()
        && newest == held.last_backup;
    if !forced && current && nothing_to_add(app, &held).await? {
        for name in &withdrawn {
            withdraw(app, &destination, name).await;
        }
        return Ok(Outcome::Unchanged);
    }
    bring_replication_forward(app).await;
    // Kept to the end of the run, whatever the settings name by then.
    let (_lock, taken) = match destination.lock().await {
        Ok(lock) => (lock, put(app, &destination, asker.as_ref()).await),
        Err(refused) => (None, Err(refused)),
    };
    match taken {
        Ok(Put {
            at,
            name,
            size,
            sent,
            changes,
            lost,
            manifest,
            mut stock,
        }) => {
            let store = destination.id();
            let (recorded, without) = (name.clone(), lost.clone());
            let (standing, now) = (asker.clone(), app.clock.stamp());
            let kept = app
                .db
                .write(Write::own(), move |tx| {
                    if let Some(asker) = &standing
                        && let Some(refusal) = gone(tx, asker, &now)?
                    {
                        refuse(tx, &store, &recorded)?;
                        return Ok(Err(refusal));
                    }
                    record_put(tx, &store, changes, &recorded, at, &without)?;
                    Ok(Ok(files_waiting(tx, &store, &recorded)?))
                })
                .await?;
            let waiting = match kept {
                Ok(waiting) => waiting.unwrap_or(0),
                Err(refusal) => {
                    withdraw(app, &destination, &name).await;
                    return Err(refusal);
                }
            };
            let ((removed, unremoved), parts_removed) = if destination.astray(app).await {
                ((0, 0), 0)
            } else {
                (
                    thin(app, &destination, at).await,
                    prune(app, &destination, &manifest, &mut stock).await,
                )
            };
            stock.rehash_due(app, &destination).await;
            Ok(Outcome::Put {
                instance: app.instance_id.clone(),
                name,
                taken: at,
                size,
                sent,
                removed,
                unremoved,
                parts_removed,
                lost,
                waiting,
            })
        }
        Err(refused) => {
            let gone = match &asker {
                Some(asker) => gone_now(app, asker).await.ok().flatten(),
                None => None,
            };
            // The asker's own refusal is not a failed run; any other failure is, even for them.
            let theirs =
                gone.is_some() && matches!(refused.code, Code::Unauthorized | Code::Forbidden);
            if !theirs {
                let (message, at) = (refused.message.to_string(), app.clock.instant());
                let (store, now) = (destination.id(), app.clock.stamp());
                let in_store = refused.code == Code::BlobStoreUnavailable
                    && !refused.message.starts_with(BLOB_FOLDER);
                if let Err(error) = app
                    .db
                    .write(Write::own(), move |tx| {
                        let last = super::blobs::last_beside_disk(tx)?;
                        if in_store && last.is_some_and(|(last, _)| last != store) {
                            return housekeeping::bring_forward_idle(tx, BACKUP, &now);
                        }
                        record_failure(tx, &message, at, in_store)
                    })
                    .await
                {
                    tracing::error!(%error, "A failed backup was not recorded");
                }
            }
            Err(gone.unwrap_or(refused))
        }
    }
}

pub fn run_a_failed_one_again(tx: &Transaction<'_>, at: &str) -> Result<()> {
    let job = housekeeping::last_run(tx, BACKUP)?;
    if state(tx)?.failures > 0 || job.is_some_and(|run| run.failure.is_some()) {
        housekeeping::bring_forward_idle(tx, BACKUP, at)?;
    }
    Ok(())
}

/// A failure in a store stays with it, so `another` store does not inherit it. The job's own
/// failure may be of settings that named no usable store, so it goes whichever store is taken.
pub fn store_taken(tx: &Transaction<'_>, another: bool, at: &str) -> Result<()> {
    run_a_failed_one_again(tx, at)?;
    housekeeping::forget_failure(tx, BACKUP)?;
    if another {
        forget_failure_in_store(tx)?;
    }
    Ok(())
}

async fn bring_replication_forward(app: &Arc<App>) {
    let at = app.clock.stamp();
    let brought = app
        .db
        .write(Write::own(), move |tx| {
            housekeeping::bring_forward(tx, REPLICATION, &at)
        })
        .await;
    if let Err(error) = brought {
        tracing::warn!(%error, "A backup did not bring replication forward");
    }
}

/// Stores each part the destination does not hold, checks every part the backup names is there
/// whole, and only then writes its manifest, so a listed backup names only parts that are there.
/// In the backup folder the parts are stored only once every file the backup names has a copy
/// there or is known to be lost.
async fn put(app: &Arc<App>, destination: &Destination, asker: Option<&Caller>) -> Result<Put> {
    settle_attempts(app, destination).await?;
    if let Destination::Folder(folder) = destination {
        let cleared = on_folder(folder, Folder::clear_leftovers).await;
        destination
            .told("clearing what an earlier backup left", cleared)
            .await?;
    }
    let mut stock = Stock::load(app, destination).await?;
    let reuse = reusable(app, destination, &mut stock).await;
    let began = std::time::Instant::now();
    let mut taken = app.backup_archive(&destination.id(), reuse).await?;
    app.faults.hold(HOLD_BACKUP_READ, None).await;
    let read_ms = began.elapsed().as_millis() as u64;
    if let Some(asker) = asker
        && let Some(refusal) = gone_now(app, asker).await?
    {
        return Err(refusal);
    }
    let (at, changes) = (taken.created_at, taken.changes);
    let name = name_of(at);
    let (files, in_store) = (
        std::mem::take(&mut taken.files),
        std::mem::take(&mut taken.in_store),
    );
    let held: HashSet<&String> = in_store.iter().collect();
    let uncopied: Vec<String> = files
        .iter()
        .filter(|hash| !held.contains(hash))
        .cloned()
        .collect();
    hold(app, &destination.id(), &name, files, in_store).await?;
    let copied = uncopied.len();
    let mut shared = None;
    let lost = match destination {
        Destination::Bucket(_) => readable_nowhere(app, uncopied).await?,
        Destination::Folder(folder) => {
            copy_files(app, destination, folder, uncopied, &mut shared).await?
        }
    };
    let Parted { archive, parts } = taken.parts(app, &lost).await?;
    let pause = Held::new(app);
    let mut storing = HashSet::new();
    let mut first = HashSet::new();
    let mut incoming = 0u64;
    for (at, Out { part, bytes }) in parts.iter().enumerate() {
        if let Some(sealed) = bytes
            && !stock.whole(app, destination, part).await?
            && first.insert(&part.sha256)
        {
            storing.insert(at);
            incoming = incoming.saturating_add(sealed.size);
        }
    }
    let manifest = Manifest::new(archive, parts.iter().map(|out| out.part.clone()).collect());
    let written = manifest.to_bytes()?;
    if let Destination::Folder(folder) = destination {
        let taking = incoming.saturating_add(written.len() as u64);
        let short = folder_shortfall(app, &folder.files(), &mut shared, taking).await;
        if let Some(why) = destination.told("writing the backup", short).await? {
            return Err(destination.failed_while("writing the backup", &why).await);
        }
    }
    let last = storing.iter().max().copied();
    let mut sent = 0u64;
    for (at, Out { part, bytes }) in parts.into_iter().enumerate() {
        if let Some(sealed) = bytes
            && storing.contains(&at)
        {
            let bytes = file_stream(sealed.file(), 0, sealed.size);
            let (bytes, owed) = given(bytes);
            let progress = app.backups.progress.clone();
            let bytes = parts::checked(bytes, &part).inspect(move |_| progress.tick());
            let bytes = pause.watch(bytes.boxed(), last == Some(at));
            let stored = destination
                .put(
                    app,
                    Area::Parts,
                    &parts::name_of(&part.sha256),
                    sealed.size,
                    bytes,
                )
                .await;
            let stored = match stored {
                Err(error) if parts::Changed::is(&error) => {
                    return Err(Refusal::internal(
                        "a part of the backup changed on the server's disk before it was stored",
                    ));
                }
                Err(error) if owed.load(Ordering::Acquire) => return Err(no_working_file(error)),
                stored => stored,
            };
            let (_, tag) = destination
                .told("storing a part of the backup", stored)
                .await?;
            stock.stored(app, &part, tag).await?;
            app.backups.progress.tick();
            sent += part.size_bytes;
        }
    }
    pause.once().await;
    stock
        .relist(app, destination, "checking the backup's parts")
        .await?;
    let mut absent = Vec::new();
    for part in &manifest.parts {
        if !stock.whole(app, destination, part).await? {
            absent.push(parts::name_of(&part.sha256));
        }
    }
    absent.sort();
    absent.dedup();
    if !absent.is_empty() {
        let why = format!(
            "{} the backup names {} not there whole once stored: {}",
            counted(absent.len(), "part", "parts"),
            if absent.len() == 1 { "is" } else { "are" },
            absent.join(", ")
        );
        return Err(destination
            .failed_while("checking the backup's parts", &why)
            .await);
    }
    let length = written.len() as u64;
    let body = stream::once(async move { Ok(Bytes::from(written)) }).boxed();
    if let Err(error) = destination
        .put(app, Area::Backups, &name, length, body)
        .await
    {
        app.backups.unsettled().insert(name.clone());
        if let Some(asker) = asker {
            refuse_if_gone(app, destination.id(), name, asker.clone()).await;
        }
        return Err(destination
            .unreachable("writing the backup's manifest", &error)
            .await);
    }
    let size = manifest.size(length);
    tracing::info!(
        backup = %name,
        destination = destination.kind(),
        size,
        sent,
        copied,
        lost = lost.len(),
        hashed = stock.hashed(),
        read_ms,
        put_ms = began.elapsed().as_millis() as u64 - read_ms,
        "A backup was put"
    );
    Ok(Put {
        at,
        name,
        size,
        sent,
        changes,
        lost,
        manifest,
        stock,
    })
}

/// The parts of rows the last backup put names that the destination holds whole, by their mark. A
/// part is taken again only where its tables' mark is unchanged, so a failure here costs only
/// reading the rows again.
async fn reusable(
    app: &Arc<App>,
    destination: &Destination,
    stock: &mut Stock,
) -> HashMap<String, Part> {
    let last = match app.db.read(|tx| Ok(state(tx)?.last_backup)).await {
        Ok(Some(last)) => last,
        Ok(None) => return HashMap::new(),
        Err(error) => {
            tracing::warn!(error = %error.message, "The last backup was not looked up, so every row is read");
            return HashMap::new();
        }
    };
    let read = destination
        .manifest(&app.instance_id, &last, app.blob_read_idle())
        .await;
    let manifest = match read {
        Ok(Some((_, Ok(manifest)))) => manifest,
        Ok(Some((_, Err(why)))) => {
            tracing::warn!(backup = %last, %why, "The last backup's manifest does not read, so every row is read");
            return HashMap::new();
        }
        Ok(None) => return HashMap::new(),
        Err(error) => {
            tracing::warn!(%error, "The last backup's manifest was not read, so every row is read");
            return HashMap::new();
        }
    };
    let mut reuse = HashMap::new();
    for part in manifest.parts {
        let Some(mark) = part.mark.clone().filter(|_| part.entry == archive::ROWS) else {
            continue;
        };
        match stock.whole(app, destination, &part).await {
            Ok(true) => {
                reuse.insert(mark, part);
            }
            Ok(false) => {}
            Err(error) => {
                tracing::warn!(error = %error.message, "A part of the last backup was not checked, so every row is read");
                return HashMap::new();
            }
        }
    }
    reuse
}

/// A manifest that failed to write can still land, so its absence blocks pruning, and so does any
/// manifest that is not read, as an archived one is not: no part goes while one may name it. The
/// parts the readable manifests name are checked all the same, unless the store does not answer.
async fn prune(
    app: &Arc<App>,
    destination: &Destination,
    put: &Manifest,
    stock: &mut Stock,
) -> usize {
    let own = app.instance_id.clone();
    let listed = match destination.list_in(Area::Backups, &own).await {
        Ok(listed) => listed,
        Err(error) => {
            tracing::warn!(%error, "The backups were not listed, so no part was deleted");
            return 0;
        }
    };
    let looked = destination.id().to_string();
    let read = app
        .db
        .read(move |tx| {
            let recorded: HashSet<String> = tx
                .prepare_cached("SELECT name FROM backups WHERE store_id = ?1")?
                .query_map([&looked], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            Ok((recorded, found::parts_held(tx, &looked)?))
        })
        .await;
    let (recorded, found) = match read {
        Ok(read) => read,
        Err(error) => {
            tracing::warn!(error = %error.message, "The recorded backups were not read, so no part was deleted");
            return 0;
        }
    };
    let unsettled: BTreeSet<String> = {
        let mut unsettled = app.backups.unsettled();
        unsettled.retain(|name| recorded.contains(name));
        unsettled.clone()
    };
    let names: BTreeSet<String> = listed
        .into_iter()
        .map(|(name, _)| name)
        .chain(recorded)
        .chain(found.keys().cloned())
        .filter(|name| parse(name).is_some())
        .collect();
    let mut named: HashMap<String, Part> = put
        .parts
        .iter()
        .map(|part| (part.sha256.clone(), part.clone()))
        .collect();
    let mut archived = Vec::new();
    let mut unread = false;
    for name in names {
        app.backups.progress.tick();
        match destination
            .manifest(&own, &name, app.blob_read_idle())
            .await
        {
            Ok(Some((_, Ok(manifest)))) => {
                for part in manifest.parts {
                    named.entry(part.sha256.clone()).or_insert(part);
                }
                app.backups.unsettled().remove(&name);
            }
            Ok(None) if unsettled.contains(&name) => {
                tracing::warn!(backup = %name, "A backup whose manifest failed to write may still land, so no part is deleted");
                unread = true;
            }
            Ok(None) => {}
            Ok(Some((_, Err(why)))) => {
                tracing::warn!(backup = %name, %why, "A backup's manifest does not read, so no part is deleted");
                unread = true;
            }
            Err(error) if names_one_object(&error) => {
                tracing::warn!(backup = %name, "A backup's manifest is archived, so no part is deleted");
                archived.push(name);
                unread = true;
            }
            Err(error) if refused_one_object(&error) => {
                tracing::warn!(%error, backup = %name, "A backup's manifest was refused, so no part is deleted");
                unread = true;
            }
            Err(error) => {
                tracing::warn!(%error, backup = %name, "A backup's manifest was not read, so no part was deleted");
                return 0;
            }
        }
    }
    let store = destination.id().to_string();
    let noted = archived.clone();
    if let Err(error) = app
        .db
        .write(Write::own(), move |tx| {
            records::note_archived(tx, &store, &noted)
        })
        .await
    {
        tracing::warn!(error = %error.message, "The backups found archived were not recorded");
    }
    for part in named.values() {
        if let Err(error) = stock.whole(app, destination, part).await {
            tracing::warn!(error = %error.message, "A part a backup names was not checked");
            if error.code == Code::BlobStoreUnavailable {
                break;
            }
        }
    }
    if unread {
        return 0;
    }
    let kept: HashSet<String> = named
        .into_keys()
        .chain(found.into_values().flatten())
        .collect();
    let mut deleted = 0;
    let unnamed: Vec<String> = stock
        .listed()
        .keys()
        .filter(|sha256| !kept.contains(*sha256))
        .cloned()
        .collect();
    for sha256 in unnamed {
        app.backups.progress.tick();
        stock.unnamed(&sha256);
        match destination
            .delete(Area::Parts, &own, &parts::name_of(&sha256))
            .await
        {
            Ok(()) => {
                stock.deleted(&sha256);
                deleted += 1;
            }
            Err(error) => {
                tracing::warn!(%error, "A part no backup names was not deleted");
            }
        }
    }
    if let Err(error) = stock.forget_others(app, kept).await {
        tracing::warn!(error = %error.message, "What the server recorded of deleted parts was not forgotten");
    }
    deleted
}

struct Put {
    at: Stamp,
    name: String,
    size: u64,
    sent: u64,
    changes: i64,
    lost: Vec<String>,
    manifest: Manifest,
    stock: Stock,
}

fn purged_while_taken(hash: &str) -> Refusal {
    Refusal::new(
        Code::Conflict,
        format!(
            "The file {hash} the backup names was purged while the backup was taken; the next \
             run takes it again."
        ),
    )
}

/// Of `hashes`, those no attached store answers that it holds whole. A file purged since the
/// archive was read refuses the run, so the next one takes it again.
async fn readable_nowhere(app: &Arc<App>, hashes: Vec<String>) -> Result<Vec<String>> {
    let mut lost = Vec::new();
    for hash in hashes {
        let Ok(parsed) = Hash::parse(&hash) else {
            continue;
        };
        let looked = hash.clone();
        if !app
            .db
            .read(move |tx| super::blobs::registered(tx, &looked))
            .await?
        {
            return Err(purged_while_taken(&hash));
        }
        if app.readable(&parsed).await? == Readable::Nowhere {
            lost.push(hash);
        }
        app.backups.progress.tick();
    }
    Ok(lost)
}

/// Copies each file to the backup folder that has no copy recorded there, and answers those no
/// store could give. Any other file that is not copied fails the backup.
async fn copy_files(
    app: &Arc<App>,
    destination: &Destination,
    folder: &Arc<Folder>,
    hashes: Vec<String>,
    shared: &mut Option<bool>,
) -> Result<Vec<String>> {
    let target = Store::Folder(folder.files());
    let mut unreachable = std::collections::BTreeSet::new();
    let mut lost = Vec::new();
    for hash in hashes {
        let looked = hash.clone();
        let blob: Option<Blob> = app
            .db
            .read(move |tx| match Hash::parse(&looked) {
                Ok(parsed) => super::blobs::blob_record(tx, &parsed),
                Err(_) => Ok(None),
            })
            .await?;
        let Some(blob) = blob else {
            return Err(purged_while_taken(&hash));
        };
        app.backups.wait_for_copy(&blob.hash);
        let copied = replicate_one(app, &target, &blob, &mut unreachable, shared).await?;
        app.backups.progress.tick();
        let (why, unanswered) = match copied {
            Replicated::Copied | Replicated::Passed => ("another task holds it".to_string(), false),
            Replicated::Unreadable => {
                lost.push(hash);
                continue;
            }
            Replicated::Failed(why) => (why, false),
            Replicated::Unanswered(why) => (why, true),
        };
        let (store, looked) = (target.id().to_string(), hash.clone());
        let held = app
            .db
            .read(move |tx| Ok(!super::blobs::held_in(tx, &store, [looked])?.is_empty()))
            .await?;
        if !held && unanswered {
            let message = format!("{BLOB_FOLDER} failed while copying the file {hash}: {why}");
            return Err(Refusal::new(Code::BlobStoreUnavailable, message));
        }
        if !held {
            return Err(destination
                .failed_while(&format!("copying the file {hash}"), &why)
                .await);
        }
    }
    Ok(lost)
}

/// Only names it listed in its own folder, could read as a backup and recorded putting are
/// deleted.
async fn thin(app: &Arc<App>, destination: &Destination, taken: Stamp) -> (usize, usize) {
    let listed = match destination.list_in(Area::Backups, &app.instance_id).await {
        Ok(listed) => listed,
        Err(error) => {
            tracing::warn!(%error, "The backups were not listed for thinning");
            return (0, 0);
        }
    };
    let looked = destination.id().to_string();
    let (put, withdrawn): (HashSet<String>, HashSet<String>) = match app
        .db
        .read(move |tx| {
            let put = tx
                .prepare_cached("SELECT name FROM backups WHERE store_id = ?1")?
                .query_map([&looked], |row| row.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            Ok((put, refused(tx, &looked)?))
        })
        .await
    {
        Ok(read) => read,
        Err(error) => {
            tracing::warn!(%error, "The recorded backups were not read for thinning");
            return (0, 0);
        }
    };
    // A refused backup's manifest is not a backup thinning keeps or judges by.
    let names: Vec<String> = listed
        .into_iter()
        .map(|(name, _)| name)
        .filter(|name| !withdrawn.contains(name))
        .collect();
    if let Err(error) = found::survey(app, destination, &names, Some(taken)).await {
        tracing::warn!(%error, "The backups this instance did not record were not read");
    }
    let mut deleted = HashSet::new();
    let (mut removed, mut unremoved) = (0, 0);
    for name in doomed(&names, taken)
        .into_iter()
        .filter(|name| put.contains(name))
    {
        app.backups.progress.tick();
        match destination
            .delete(Area::Backups, &app.instance_id, &name)
            .await
        {
            Ok(()) => {
                deleted.insert(name);
                removed += 1;
            }
            Err(error) => {
                tracing::warn!(%error, backup = %name, "An old backup was not deleted");
                unremoved += 1;
            }
        }
    }
    let store = destination.id().to_string();
    let listed: HashSet<String> = names.into_iter().collect();
    if let Err(error) = app
        .db
        .write(Write::own(), move |tx| {
            reconcile(tx, &store, &listed, &deleted, Some(taken))
        })
        .await
    {
        tracing::warn!(%error, "The files of deleted backups are held until the next backup");
    }
    (removed, unremoved)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use rusqlite::{OptionalExtension, params};

    use super::records::tests::{HOUR_MS, hash};
    use super::records::{OMISSIONS, begin};
    use super::*;

    #[tokio::test]
    async fn the_object_store_path_refuses_a_file_purged_since_its_read_and_counts_one_held_nowhere_as_lost()
     {
        let dir = tempfile::TempDir::new().unwrap();
        let (database, blobs, socket) = (
            dir.path().join("marfa.db"),
            dir.path().join("blobs"),
            dir.path().join("s.sock"),
        );
        let pairs = [
            ("MARFA_DATABASE_PATH", database.to_str().unwrap()),
            ("MARFA_BLOB_PATH", blobs.to_str().unwrap()),
            ("MARFA_CONTROL_SOCKET", socket.to_str().unwrap()),
        ];
        let settings =
            crate::settings::Settings::read(crate::settings::Environment::from_pairs(&pairs))
                .unwrap();
        let app = App::start(settings).await.unwrap();
        let (held_nowhere, purged) = (hash('a'), hash('b'));
        let recorded = held_nowhere.as_str().to_string();
        app.db
            .write(Write::own(), move |tx| {
                tx.execute(
                    "INSERT INTO blobs (hash, mime_type, size_bytes, recorded_at) \
                     VALUES (?1, 'text/plain', 1, '2026-01-01T00:00:00.000Z')",
                    [&recorded],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let lost = readable_nowhere(&app, vec![held_nowhere.as_str().to_string()])
            .await
            .unwrap();
        assert_eq!(lost, [held_nowhere.as_str()]);

        let refused = readable_nowhere(
            &app,
            vec![
                held_nowhere.as_str().to_string(),
                purged.as_str().to_string(),
            ],
        )
        .await
        .unwrap_err();
        assert_eq!(refused.code, Code::Conflict);
        assert!(
            refused.message.contains(purged.as_str()),
            "{}",
            refused.message
        );
    }

    #[cfg(feature = "test-hooks")]
    #[tokio::test]
    async fn thinning_judges_a_found_backup_the_listing_omits_by_the_backup_just_put_not_the_clock()
    {
        let (dir, folder) = (
            tempfile::TempDir::new().unwrap(),
            tempfile::TempDir::new().unwrap(),
        );
        let (database, blobs, socket) = (
            dir.path().join("marfa.db"),
            dir.path().join("blobs"),
            dir.path().join("s.sock"),
        );
        let pairs = [
            ("MARFA_DATABASE_PATH", database.to_str().unwrap()),
            ("MARFA_BLOB_PATH", blobs.to_str().unwrap()),
            ("MARFA_CONTROL_SOCKET", socket.to_str().unwrap()),
            ("MARFA_TEST_HOOKS", "true"),
            ("MARFA_BACKUP_PATH", folder.path().to_str().unwrap()),
            ("MARFA_BACKUP_INTERVAL_SECONDS", "31536000"),
        ];
        let settings =
            crate::settings::Settings::read(crate::settings::Environment::from_pairs(&pairs))
                .unwrap();
        let app = App::start(settings).await.unwrap();
        app.clock.pause(true);
        let put = |app: Arc<App>| async move {
            match back_up(&app, true, None).await.unwrap() {
                Outcome::Put { name, taken, .. } => (name, taken),
                _ => panic!("no backup was put"),
            }
        };
        let (missing, _) = put(app.clone()).await;
        app.clock.advance(1).unwrap();
        put(app.clone()).await;
        let destination = app.destination().await.unwrap();
        let (store, found) = (destination.id(), missing.clone());
        app.db
            .write(Write::own(), move |tx| {
                tx.execute(
                    "INSERT INTO found_backups (store_id, name, files_read, omissions) \
                     VALUES (?1, ?2, 1, 2)",
                    params![store, found],
                )?;
                tx.execute("DELETE FROM backups WHERE name = ?1", [&found])?;
                Ok(())
            })
            .await
            .unwrap();
        destination
            .delete(Area::Backups, &app.instance_id, &missing)
            .await
            .unwrap();

        app.clock.advance(23 * HOUR_MS as u64 - 1).unwrap();
        let (_, taken) = put(app.clone()).await;
        app.clock.advance(2 * HOUR_MS as u64).unwrap();
        thin(&app, &destination, taken).await;
        let omissions = || {
            let (store, found) = (destination.id(), missing.clone());
            app.db.read(move |tx| {
                Ok(tx
                    .prepare_cached(
                        "SELECT omissions FROM found_backups WHERE store_id = ?1 AND name = ?2",
                    )?
                    .query_row(params![store, found], |row| row.get(0))
                    .optional()?)
            })
        };
        assert_eq!(
            omissions().await.unwrap(),
            Some(4),
            "{missing} at {taken:?}"
        );

        app.clock.advance(10 * HOUR_MS as u64).unwrap();
        found::survey_folder(&app).await.unwrap();
        assert_eq!(
            omissions().await.unwrap(),
            Some(5),
            "{missing} at {taken:?}"
        );

        put(app.clone()).await;
        assert_eq!(omissions().await.unwrap(), None);
    }

    #[cfg(feature = "test-hooks")]
    async fn backing_up_to_a_folder() -> (tempfile::TempDir, tempfile::TempDir, Arc<App>) {
        let (dir, folder) = (
            tempfile::TempDir::new().unwrap(),
            tempfile::TempDir::new().unwrap(),
        );
        let (database, blobs, socket) = (
            dir.path().join("marfa.db"),
            dir.path().join("blobs"),
            dir.path().join("s.sock"),
        );
        let pairs = [
            ("MARFA_DATABASE_PATH", database.to_str().unwrap()),
            ("MARFA_BLOB_PATH", blobs.to_str().unwrap()),
            ("MARFA_CONTROL_SOCKET", socket.to_str().unwrap()),
            ("MARFA_TEST_HOOKS", "true"),
            ("MARFA_BACKUP_PATH", folder.path().to_str().unwrap()),
            ("MARFA_BACKUP_INTERVAL_SECONDS", "31536000"),
        ];
        let settings =
            crate::settings::Settings::read(crate::settings::Environment::from_pairs(&pairs))
                .unwrap();
        let app = App::start(settings).await.unwrap();
        app.clock.pause(true);
        (dir, folder, app)
    }

    #[cfg(feature = "test-hooks")]
    #[tokio::test]
    async fn a_lost_file_whose_hash_does_not_read_leaves_a_backup_to_take() {
        let (_dir, _folder, app) = backing_up_to_a_folder().await;
        let held = |lost: &str| State {
            failures: 1,
            lost: Some(lost.to_string()),
            ..State::default()
        };
        assert!(nothing_to_add(&app, &held("[]")).await.unwrap());
        assert!(
            !nothing_to_add(&app, &held("[\"not a hash\"]"))
                .await
                .unwrap()
        );
    }

    #[cfg(feature = "test-hooks")]
    async fn refused_but_not_deleted(app: &Arc<App>, folder: &std::path::Path) -> (String, String) {
        let kept = match back_up(app, true, None).await.unwrap() {
            Outcome::Put { name, .. } => name,
            _ => panic!("no backup was put"),
        };
        app.clock.advance(HOUR_MS as u64).unwrap();
        let late = name_of(app.clock.instant());
        let own = folder.join(Area::Backups.name()).join(&app.instance_id);
        std::fs::copy(own.join(&kept), own.join(&late)).unwrap();
        let (store, refused_name) = (app.destination().await.unwrap().id(), late.clone());
        app.db
            .write(Write::own(), move |tx| {
                begin(tx, &store, &refused_name)?;
                refuse(tx, &store, &refused_name)
            })
            .await
            .unwrap();
        let read = app
            .destination()
            .await
            .unwrap()
            .manifest(&app.instance_id, &late, app.blob_read_idle())
            .await
            .unwrap();
        assert!(
            matches!(read, Some((_, Ok(_)))),
            "the refused manifest does not read"
        );
        (kept, late)
    }

    #[cfg(feature = "test-hooks")]
    #[tokio::test]
    async fn a_refused_backup_whose_delete_failed_is_not_listed() {
        let (_dir, folder, app) = backing_up_to_a_folder().await;
        let (kept, late) = refused_but_not_deleted(&app, folder.path()).await;

        let listed: Vec<String> = app
            .list_backups(&Caller::local())
            .await
            .unwrap()
            .into_iter()
            .map(|backup| backup["name"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(listed, [kept], "{late} was listed");
    }

    #[cfg(feature = "test-hooks")]
    #[tokio::test]
    async fn a_refused_backup_whose_delete_failed_cannot_be_restored() {
        let (_dir, folder, app) = backing_up_to_a_folder().await;
        let (_, late) = refused_but_not_deleted(&app, folder.path()).await;

        let refused = app
            .restore_backup(
                &Caller::local(),
                app.clock.stamp(),
                &app.instance_id.clone(),
                &late,
                false,
                None,
            )
            .await
            .unwrap_err();
        assert_eq!(refused.code, Code::BackupNotFound, "{}", refused.message);
    }

    #[cfg(feature = "test-hooks")]
    #[tokio::test]
    async fn a_refused_backup_whose_delete_failed_is_gone_after_a_scheduled_run_with_no_changes() {
        let (_dir, folder, app) = backing_up_to_a_folder().await;
        let (kept, late) = refused_but_not_deleted(&app, folder.path()).await;

        let outcome = back_up(&app, false, None).await.unwrap();
        assert!(
            matches!(outcome, Outcome::Unchanged),
            "{}",
            outcome.to_json()
        );
        let destination = app.destination().await.unwrap();
        let listed: Vec<String> = destination
            .list_in(Area::Backups, &app.instance_id)
            .await
            .unwrap()
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert_eq!(listed, [kept], "{late} is still in the folder");
        let store = destination.id();
        let refused_now = app.db.read(move |tx| refused(tx, &store)).await.unwrap();
        assert!(refused_now.is_empty(), "{refused_now:?}");
    }

    #[cfg(feature = "test-hooks")]
    #[tokio::test]
    async fn a_refused_manifest_still_listed_does_not_count_toward_forgetting_a_found_backup() {
        let (_dir, folder, app) = backing_up_to_a_folder().await;
        let put = |app: Arc<App>| async move {
            match back_up(&app, true, None).await.unwrap() {
                Outcome::Put { name, taken, .. } => (name, taken),
                _ => panic!("no backup was put"),
            }
        };
        let (kept, first) = put(app.clone()).await;
        app.clock.advance(48 * HOUR_MS as u64).unwrap();
        let (newest, second) = put(app.clone()).await;
        let (found, late) = (
            name_of(first.plus_ms(1).unwrap()),
            name_of(first.plus_ms(2).unwrap()),
        );
        let own = folder
            .path()
            .join(Area::Backups.name())
            .join(&app.instance_id);
        std::fs::copy(own.join(&kept), own.join(&late)).unwrap();
        let store = app.destination().await.unwrap().id();
        let (looked, named, refused_name) = (store.clone(), found.clone(), late.clone());
        app.db
            .write(Write::own(), move |tx| {
                tx.execute(
                    "INSERT INTO found_backups (store_id, name, files_read, omissions) \
                     VALUES (?1, ?2, 1, ?3)",
                    params![looked, named, OMISSIONS - 1],
                )?;
                begin(tx, &looked, &refused_name)?;
                refuse(tx, &looked, &refused_name)
            })
            .await
            .unwrap();
        let omissions = || {
            let (store, found) = (store.clone(), found.clone());
            app.db.read(move |tx| {
                Ok(tx
                    .prepare_cached(
                        "SELECT omissions FROM found_backups WHERE store_id = ?1 AND name = ?2",
                    )?
                    .query_row(params![store, found], |row| row.get::<_, i64>(0))
                    .optional()?)
            })
        };

        found::survey_folder(&app).await.unwrap();
        assert_eq!(
            omissions().await.unwrap(),
            Some(OMISSIONS),
            "the refused manifest counted"
        );

        let (looked, named) = (store.clone(), late.clone());
        app.db
            .write(Write::own(), move |tx| {
                tx.execute(
                    "UPDATE backups SET refused = 0 WHERE store_id = ?1 AND name = ?2",
                    params![looked, named],
                )?;
                Ok(())
            })
            .await
            .unwrap();
        let listing = [newest, late.clone(), kept.clone()];
        found::survey(
            &app,
            &app.destination().await.unwrap(),
            &listing,
            Some(second),
        )
        .await
        .unwrap();
        assert_eq!(
            omissions().await.unwrap(),
            None,
            "a later backup that day does not thin it"
        );
    }

    #[cfg(feature = "test-hooks")]
    #[tokio::test]
    async fn a_cancelled_backup_lets_its_folder_go() {
        let (_dir, folder, app) = backing_up_to_a_folder().await;
        let area = folder
            .path()
            .join(backup_folder::FILES)
            .join(&app.instance_id);
        app.faults.set("hold:backup:put", None).unwrap();
        let running = app.clone();
        let taking = tokio::spawn(async move { back_up(&running, true, None).await.map(drop) });
        tokio::time::timeout(Duration::from_secs(60), async {
            while !app.faults.list().iter().any(|fault| fault.waiting > 0) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the backup never reached its hold");
        app.blobs.let_go().await;
        assert!(crate::app::blobs::lock_blobs(&area).is_err());

        taking.abort();
        assert!(taking.await.unwrap_err().is_cancelled());
        assert!(crate::app::blobs::lock_blobs(&area).is_ok());
    }

    #[tokio::test]
    async fn a_stop_lets_its_backup_folder_go_while_the_database_is_still_in_use() {
        let (_dir, folder, app) = backing_up_to_a_folder().await;
        let area = folder
            .path()
            .join(backup_folder::FILES)
            .join(&app.instance_id);
        assert!(crate::app::blobs::lock_blobs(&area).is_err());
        let (end, held) = std::sync::mpsc::channel::<()>();
        let (begin, begun) = tokio::sync::oneshot::channel();
        let writing = app.clone();
        let writing = tokio::spawn(async move {
            let write = writing.db.write(Write::own(), move |_| {
                let _ = begin.send(());
                let _ = held.recv();
                Ok(())
            });
            write.await
        });
        begun.await.unwrap();
        assert!(!app.close_within(Duration::from_millis(100)).await);
        assert!(crate::app::blobs::lock_blobs(&area).is_ok());
        drop(end);
        writing.await.unwrap().unwrap();
    }
}
