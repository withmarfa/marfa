use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use rusqlite::Transaction;
use serde_json::json;

use super::disk::Look;
use super::rows::Held;
use super::s3::S3;
use super::store::{self, Answer, Failed, Store};
use super::{App, Hash, Wanted, blob_shortfall, failed, folder_shortfall, rows};
use crate::app::access::Caller;
use crate::app::clock::Stamp;
use crate::app::faults::{HOLD_BLOB_PURGE, Lie};
use crate::app::housekeeping::{Report, Run};
use crate::app::outbound::store::Refused;
use crate::app::refusal::Result;
use crate::app::stored;
use crate::db::Write;
use crate::settings::registry::{
    BLOB_CLEANUP_ENABLED, BLOB_CLEANUP_GRACE_SECONDS, DISK_RESERVE_BYTES,
};

const LEFTOVERS: u64 = 500;
const UNREAD_IN_A_ROW: u32 = 3;
const SOURCE_SILENT: &str = "a store that holds it did not answer";

// What one run read to prove the bytes that no recorded copy names, and the stores it asks no more.
#[derive(Default)]
pub(super) struct Spent {
    unreachable: BTreeSet<String>,
    unread: HashMap<String, u32>,
    limit: Option<u64>,
    bytes: u64,
    found: HashSet<(Hash, String)>,
}

impl Spent {
    // The first read always fits, so a file larger than the limit is read in time.
    fn fits(&self, size: u64) -> bool {
        self.bytes == 0
            || self
                .limit
                .is_none_or(|limit| self.bytes.saturating_add(size) <= limit)
    }

    fn read(&mut self, store_id: &str) {
        self.unread.remove(store_id);
    }

    fn not_read(&mut self, store_id: &str) {
        let in_a_row = self.unread.entry(store_id.to_string()).or_default();
        *in_a_row += 1;
        if *in_a_row >= UNREAD_IN_A_ROW {
            self.unreachable.insert(store_id.to_string());
        }
    }

    fn forget_unread(&mut self) {
        for (store_id, in_a_row) in self.unread.drain() {
            if in_a_row >= UNREAD_IN_A_ROW {
                self.unreachable.remove(&store_id);
            }
        }
    }
}

enum Proof {
    Whole,
    Altered(u64),
    Missing,
}

// Files found altered with no copy recorded, as they were when read. A change to one makes it
// worth another read.
#[derive(Debug, Default)]
pub(super) struct Altered(Mutex<HashMap<(Hash, String), Look>>);

impl Altered {
    fn seen(&self) -> MutexGuard<'_, HashMap<(Hash, String), Look>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn holds(&self, hash: &Hash, store_id: &str, there: &Look) -> bool {
        self.seen().get(&(hash.clone(), store_id.to_string())) == Some(there)
    }

    fn note(&self, hash: &Hash, store_id: &str, there: Look) {
        self.seen()
            .insert((hash.clone(), store_id.to_string()), there);
    }
}

pub fn sweeps(app: &App) -> bool {
    app.settings.live().get(BLOB_CLEANUP_ENABLED)
}

impl App {
    async fn retry_deletion(
        &self,
        store: &Store,
        hash: &Hash,
        spent: &mut Spent,
    ) -> std::result::Result<(), Failed> {
        if self.blobs.gate.unfinished(hash) {
            return Err(Failed::Late);
        }
        let _held = self.blobs.gate.lock(hash).await;
        if self.blobs.gate.unfinished(hash) {
            return Err(Failed::Late);
        }
        self.finish_deletion(store, hash, spent).await
    }

    // The bytes of a registered blob go only once another store has just shown that it holds the
    // blob: the record names copies that can be gone. The caller holds the blob's lock.
    pub(super) async fn finish_deletion(
        &self,
        store: &Store,
        hash: &Hash,
        spent: &mut Spent,
    ) -> std::result::Result<(), Failed> {
        let (looked, id) = (hash.clone(), store.id().to_string());
        let (blob, held, queued) = self
            .db
            .read(move |tx| {
                Ok((
                    rows::find(tx, &looked)?,
                    rows::holders(tx, &looked)?,
                    rows::deletion(tx, &looked, &id)?,
                ))
            })
            .await
            .map_err(failed)?;
        let waiting: Vec<String> = queued
            .into_iter()
            .filter_map(|(object, recorded)| (!recorded).then_some(object))
            .collect();
        if let Some(blob) = blob
            && !waiting.is_empty()
            && !self.held_elsewhere(store, &blob, &held, spent).await
        {
            if held
                .iter()
                .any(|held| held.store_id == store.id() && held.written)
            {
                for object in &waiting {
                    self.deletion_waits(store, hash, object, "no other store holds the file")
                        .await?;
                }
                return Ok(());
            }
            for object in &waiting {
                if !spent.fits(blob.size_bytes) {
                    return Ok(());
                }
                match self.prove(store, &blob, object, spent).await {
                    Ok(Proof::Whole) => return Ok(()),
                    Ok(Proof::Missing) => {}
                    Ok(Proof::Altered(found)) => {
                        let (hash, id) = (hash.clone(), store.id().to_string());
                        let (object, at) = (object.clone(), self.clock.stamp());
                        self.db
                            .write(Write::own(), move |tx| {
                                rows::keep_altered(tx, &hash, &id, &object, found, &at)
                            })
                            .await
                            .map_err(failed)?;
                    }
                    Err(failure) => {
                        // Counted, so one file that does not read yields to the other deletions.
                        self.deletion_waits(store, hash, object, "the bytes did not read")
                            .await?;
                        return Err(failure);
                    }
                }
            }
        }
        self.delete_queued(store, hash).await
    }

    async fn deletion_waits(
        &self,
        store: &Store,
        hash: &Hash,
        object: &str,
        why: &'static str,
    ) -> std::result::Result<(), Failed> {
        let (hash, id, object) = (hash.clone(), store.id().to_string(), object.to_string());
        self.db
            .write(Write::own(), move |tx| {
                rows::deletion_failed(tx, &hash, &id, &object, why)
            })
            .await
            .map_err(failed)
    }

    async fn held_elsewhere(
        &self,
        store: &Store,
        blob: &super::Blob,
        held: &[Held],
        spent: &mut Spent,
    ) -> bool {
        for other in self.blobs.attached() {
            let Some(copy) = held.iter().find(|held| {
                held.store_id == other.id() && held.store_id != store.id() && held.vouches()
            }) else {
                continue;
            };
            if spent.unreachable.contains(other.id()) {
                continue;
            }
            match self.blobs.answer_of(&other, &blob.hash, &copy.object).await {
                Ok(Answer::Holds(size)) if size == blob.size_bytes => {
                    spent.read(other.id());
                    if self.blobs.is_itself(&other).await {
                        return true;
                    }
                }
                Ok(_) => spent.read(other.id()),
                Err(failure) => {
                    tracing::warn!(
                        ?failure,
                        store = other.kind(),
                        "A store did not say whether it holds a file whose deletion waits"
                    );
                    if matches!(failure, Failed::Late) {
                        self.judge_unread(&other, spent).await;
                    }
                }
            }
        }
        false
    }

    // Reads the bytes, and records them as the store's copy when they are whole. The caller holds
    // the blob's lock.
    async fn prove(
        &self,
        store: &Store,
        blob: &super::Blob,
        object: &str,
        spent: &mut Spent,
    ) -> std::result::Result<Proof, Failed> {
        let altered = match self.reread(store, object, blob).await {
            Ok(altered) => altered,
            Err(_) if !self.stands(store).await => return Err(Failed::Late),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Proof::Missing),
            Err(error) => {
                spent.not_read(store.id());
                return Err(Failed::Io(error));
            }
        };
        spent.read(store.id());
        spent.bytes = spent.bytes.saturating_add(blob.size_bytes);
        if let Some(found) = altered {
            return Ok(Proof::Altered(found));
        }
        let (hash, id, kind) = (blob.hash.clone(), store.id().to_string(), store.kind());
        let object = object.to_string();
        let recorded = self
            .write(&Caller::Server, "blob.copy_found", move |unit| {
                let recorded = rows::record_copy(unit.tx(), &hash, &id, &object, true, &unit.at)?;
                if recorded != rows::Recorded::Copy {
                    return Ok(false);
                }
                rows::verified(unit.tx(), &hash, &id, &object, &unit.at)?;
                let details = json!({ "store_id": id, "kind": kind });
                unit.audit("blob", hash.as_str(), Some(details))?;
                Ok(true)
            })
            .await
            .map_err(failed)?;
        if recorded {
            let id = store.id().to_string();
            spent.found.insert((blob.hash.clone(), id));
        }
        Ok(Proof::Whole)
    }

    async fn judge_unread(&self, store: &Store, spent: &mut Spent) {
        if self.stands(store).await {
            spent.not_read(store.id());
        } else {
            spent.unreachable.insert(store.id().to_string());
        }
    }

    // Asked after a failed read, because one file can fail in a store that answers for the others.
    async fn stands(&self, store: &Store) -> bool {
        match store {
            Store::Disk(disk) | Store::Folder(disk) => {
                let held = disk.within(self.blobs.check(), 0, |disk| disk.hold().map(|_| ()));
                held.await.is_ok()
            }
            Store::S3(_) => self.blobs.is_itself(store).await,
        }
    }

    async fn find_copyless(&self, run: &Run, limit: u64, spent: &mut Spent) -> Result<()> {
        let copyless = self.db.read(move |tx| rows::copyless(tx, limit)).await?;
        for blob in copyless {
            if !run.go_on().await {
                break;
            }
            let hash = &blob.hash;
            for store in self.blobs.attached() {
                let (Store::Disk(disk) | Store::Folder(disk)) = &store else {
                    continue;
                };
                if spent.unreachable.contains(store.id()) || self.blobs.gate.unfinished(hash) {
                    continue;
                }
                let _held = self.blobs.gate.lock(hash).await;
                if self.blobs.gate.unfinished(hash) {
                    continue;
                }
                let looked = hash.clone();
                let there =
                    disk.within(self.blobs.check(), 0, move |disk| disk.judged_look(&looked));
                let there = match there.await {
                    Ok(Some(there)) if there.size == blob.size_bytes => there,
                    Ok(_) => continue,
                    Err(_) => {
                        self.judge_unread(&store, spent).await;
                        continue;
                    }
                };
                if self.blobs.altered.holds(hash, store.id(), &there)
                    || !spent.fits(blob.size_bytes)
                {
                    continue;
                }
                match self.prove(&store, &blob, "", spent).await {
                    Ok(Proof::Altered(_)) => self.blobs.altered.note(hash, store.id(), there),
                    Ok(Proof::Whole | Proof::Missing) => {}
                    Err(Failed::Late) => {
                        spent.unreachable.insert(store.id().to_string());
                    }
                    Err(Failed::Io(error)) => {
                        tracing::warn!(%error, store = store.kind(), "A file no copy is recorded of was not read");
                    }
                }
            }
        }
        Ok(())
    }

    async fn retry_deletions(
        &self,
        run: &Run,
        limit: u64,
        unregistered_only: bool,
        spent: &mut Spent,
    ) -> Result<()> {
        let queued = self
            .db
            .read(move |tx| rows::pending_deletions(tx, limit, unregistered_only))
            .await?;
        let mut tried = HashSet::new();
        for (hash, store_id) in queued {
            if !run.go_on().await {
                break;
            }
            if spent.unreachable.contains(&store_id) || self.blobs.gate.unfinished(&hash) {
                continue;
            }
            if !tried.insert((hash.clone(), store_id.clone())) {
                continue;
            }
            let Some(store) = self.blobs.store(&store_id) else {
                continue;
            };
            match self.retry_deletion(&store, &hash, spent).await {
                Ok(()) => {}
                Err(Failed::Late) => {
                    spent.unreachable.insert(store_id);
                }
                Err(Failed::Io(error)) => {
                    tracing::warn!(%error, store = store.kind(), "A queued blob deletion failed");
                }
            }
        }
        Ok(())
    }
}

enum Copy {
    Made { from: String, object: String },
    Skipped(String),
    Unanswered(String),
    Unreadable,
    TargetSilent,
}

/// Places one blob in `target` from the first holder that answers, `target`'s held copy included.
/// An object store's copy goes to a new object, queued for deletion until it is recorded.
async fn copy_to(
    app: &App,
    target: &Store,
    holders: &[Held],
    blob: &super::Blob,
    unreachable: &mut BTreeSet<String>,
    shared: &mut Option<bool>,
) -> Result<Copy> {
    let blobs = &app.blobs;
    let mut unanswered: Option<String> = None;
    for source in blobs.attached() {
        let id = source.id().to_string();
        let Some(held) = holders.iter().find(|held| held.store_id == id) else {
            continue;
        };
        if unreachable.contains(&id) {
            unanswered.get_or_insert_with(|| SOURCE_SILENT.to_string());
            continue;
        }
        let bytes = match blobs
            .open_bytes(&source, &blob.hash, &held.object, 0, blob.size_bytes)
            .await
        {
            Ok(bytes) => bytes,
            Err(Failed::Late) => {
                if !app.stands(&source).await {
                    unreachable.insert(id);
                }
                unanswered.get_or_insert_with(|| SOURCE_SILENT.to_string());
                continue;
            }
            Err(Failed::Io(error)) => {
                tracing::warn!(%error, store = source.kind(), "A store did not open a blob to copy");
                // A failed read says nothing of the bytes the store holds.
                if error.kind() != io::ErrorKind::NotFound {
                    unanswered.get_or_insert_with(|| told(&source, Act::Read, &error));
                }
                continue;
            }
        };
        let bytes = app.backups.followed(&blob.hash, bytes);
        let (mut bytes, owed) = store::given(store::idle_limited(bytes, blobs.check()));
        let (hash, size, mime_type) = (blob.hash.clone(), blob.size_bytes, blob.mime_type.clone());
        let deadline = store::write_deadline(blobs.check(), size);
        let (written, object) = match target {
            Store::Disk(disk) | Store::Folder(disk) => {
                let (kept, store_id) = (hash.clone(), target.id().to_string());
                let taking = app
                    .db
                    .read(move |tx| room_taken(tx, &kept, &store_id, size))
                    .await?;
                let short = match target {
                    Store::Folder(folder) => folder_shortfall(app, folder, shared, taking).await,
                    _ => {
                        let reserve = app.settings.live().get(DISK_RESERVE_BYTES);
                        let faults = app.faults.clone();
                        disk.within(blobs.check(), 0, move |disk| {
                            Ok(blob_shortfall(&faults, disk, reserve, taking)
                                .map(|short| short.reason()))
                        })
                        .await
                    }
                };
                let Ok(short) = short else {
                    return Ok(Copy::TargetSilent);
                };
                if let Some(why) = short {
                    tracing::warn!(
                        store = target.kind(),
                        "A store has no room for a blob's copy"
                    );
                    return Ok(Copy::Skipped(why));
                }
                if matches!(target, Store::Folder(_)) {
                    bytes = super::folder::filling(bytes, app.faults.clone());
                }
                let healed = matches!(target, Store::Disk(_));
                let (disk, faults) = (disk.clone(), app.faults.clone());
                let written = blobs
                    .writing(&blob.hash, tokio::time::sleep(deadline), async move {
                        let name = hash.clone();
                        store::place_on_disk(disk, hash, size, bytes).await?;
                        if healed {
                            faults.heal(name.as_str(), true);
                        }
                        Ok(())
                    })
                    .await;
                (written, String::new())
            }
            Store::S3(s3) => {
                let object = S3::new_key(&hash);
                let (queued, at, to) = (hash.clone(), app.clock.stamp(), s3.id().to_string());
                let named = object.clone();
                app.db
                    .write(Write::own(), move |tx| {
                        rows::queue_deletion(tx, &queued, &to, &named, &at)
                    })
                    .await?;
                let (s3, named) = (s3.clone(), object.clone());
                let limit = store::stall_limit(store::write_deadline(blobs.check(), size));
                let written = blobs
                    .writing(&blob.hash, tokio::time::sleep(deadline), async move {
                        s3.write(&named, &hash, &mime_type, size, bytes, limit)
                            .await
                    })
                    .await;
                (written, object)
            }
        };
        return Ok(match written {
            Ok(()) => Copy::Made { from: id, object },
            Err(failure) if owed.load(Ordering::Acquire) => {
                tracing::warn!(
                    ?failure,
                    store = source.kind(),
                    "A store stopped giving a blob's bytes"
                );
                let why = match failure {
                    Failed::Late => {
                        if !app.stands(&source).await {
                            unreachable.insert(id);
                        }
                        SOURCE_SILENT.to_string()
                    }
                    Failed::Io(error) => told(&source, Act::Read, &error),
                };
                unanswered.get_or_insert(why);
                continue;
            }
            Err(Failed::Late) => Copy::TargetSilent,
            Err(Failed::Io(error)) => {
                tracing::warn!(%error, store = target.kind(), "A blob's copy was not written");
                if error.kind() == io::ErrorKind::InvalidData {
                    continue;
                }
                Copy::Skipped(told(target, Act::Write, &error))
            }
        });
    }
    Ok(match unanswered {
        Some(why) => Copy::Unanswered(why),
        None => Copy::Unreadable,
    })
}

// The write renames over the bytes kept at the blob's place, so their room comes back.
fn room_taken(tx: &Transaction<'_>, hash: &Hash, store_id: &str, size: u64) -> Result<u64> {
    Ok(size.saturating_sub(rows::kept_bytes(tx, hash, store_id, "")?))
}

async fn written_by_target(app: &App, target: &Store, blob: &super::Blob, object: &str) -> bool {
    if matches!(target, Store::Disk(_) | Store::Folder(_)) {
        return true;
    }
    match app.blobs.answer_of(target, &blob.hash, object).await {
        Ok(Answer::Holds(size)) if size == blob.size_bytes => app.blobs.is_itself(target).await,
        answer => {
            tracing::warn!(
                ?answer,
                "The object store did not answer for the copy it took"
            );
            false
        }
    }
}

pub enum Replicated {
    Copied,
    Passed,
    Failed(String),
    // No store that holds the blob gave its bytes, and one of them failed or did not answer.
    Unanswered(String),
    Unreadable,
}

struct InTarget {
    holders: Vec<Held>,
    copied: bool,
    waits: bool,
}

async fn in_target(app: &App, target: &Store, hash: &Hash) -> Result<InTarget> {
    let (hash, id) = (hash.clone(), target.id().to_string());
    app.db
        .read(move |tx| {
            let holders = rows::holders(tx, &hash)?;
            Ok(InTarget {
                copied: holders
                    .iter()
                    .any(|held| held.store_id == id && held.written),
                holders,
                waits: rows::deletion(tx, &hash, &id)?
                    .iter()
                    .any(|(_, recorded)| !recorded),
            })
        })
        .await
}

async fn clear_target(app: &App, target: &Store, hash: &Hash, unreachable: &mut BTreeSet<String>) {
    if let Err(failure) = app
        .finish_deletion(target, hash, &mut Spent::default())
        .await
    {
        tracing::warn!(?failure, "Bytes in a store copied to wait for a later run");
        if matches!(failure, Failed::Late) {
            unreachable.insert(target.id().to_string());
        }
    }
}

pub async fn replicate_one(
    app: &App,
    target: &Store,
    blob: &super::Blob,
    unreachable: &mut BTreeSet<String>,
    shared: &mut Option<bool>,
) -> Result<Replicated> {
    let hash = blob.hash.clone();
    let target_id = target.id().to_string();
    if unreachable.contains(&target_id) || app.blobs.gate.unfinished(&hash) {
        return Ok(Replicated::Passed);
    }
    let _held = app.blobs.gate.lock(&hash).await;
    if app.blobs.gate.unfinished(&hash) {
        return Ok(Replicated::Passed);
    }
    let mut found = in_target(app, target, &hash).await?;
    // A write to an object store goes to a new object, so writes that keep failing would pile up.
    let clears = matches!(target, Store::S3(_));
    if clears && found.waits && !found.copied {
        clear_target(app, target, &hash, unreachable).await;
        found = in_target(app, target, &hash).await?;
    }
    if found.copied {
        return Ok(Replicated::Passed);
    }
    let mut made = if clears && found.waits {
        Copy::Skipped("an earlier copy there is still being deleted".to_string())
    } else {
        copy_to(app, target, &found.holders, blob, unreachable, shared).await?
    };
    if let Copy::Made { object, .. } = &made
        && !written_by_target(app, target, blob, object).await
    {
        made = Copy::TargetSilent;
    }
    let (from, object) = match made {
        Copy::Made { from, object } => (from, object),
        Copy::Skipped(_) | Copy::Unanswered(_) | Copy::Unreadable | Copy::TargetSilent => {
            let failed = match made {
                Copy::Skipped(why) => Replicated::Failed(why),
                Copy::Unanswered(why) => Replicated::Unanswered(why),
                Copy::Unreadable => Replicated::Unreadable,
                _ => {
                    unreachable.insert(target_id.clone());
                    let why = if app.blobs.astray(&target_id) {
                        NOT_MARKED
                    } else {
                        "the store did not answer in time"
                    };
                    Replicated::Failed(why.to_string())
                }
            };
            let (hash, to) = (hash.clone(), target_id.clone());
            app.db
                .write(Write::own(), move |tx| rows::copy_failed(tx, &hash, &to))
                .await?;
            return Ok(failed);
        }
    };
    let (recorded_hash, to) = (hash.clone(), target_id.clone());
    let recorded = app
        .write(&Caller::Server, "blob.copy_replicated", move |unit| {
            let blob = recorded_hash;
            let recorded = rows::record_copy(unit.tx(), &blob, &to, &object, true, &unit.at)?;
            if recorded == rows::Recorded::Copy {
                unit.audit(
                    "blob",
                    blob.as_str(),
                    Some(json!({ "from": from, "store_id": to })),
                )?;
                return Ok(true);
            }
            rows::queue_deletion(unit.tx(), &blob, &to, &object, &unit.at)?;
            Ok(false)
        })
        .await?;
    // What earlier writes and drops left there, and this copy when it was not recorded.
    clear_target(app, target, &hash, unreachable).await;
    Ok(if recorded {
        Replicated::Copied
    } else {
        Replicated::Failed("the copy was not recorded".to_string())
    })
}

pub(crate) fn object_store_said(error: &io::Error) -> &'static str {
    if let Some(refused) = Refused::in_chain(error) {
        return refused.reason();
    }
    match error.kind() {
        io::ErrorKind::TimedOut => "the object store did not answer in time",
        io::ErrorKind::NotFound => "the bucket or the file was not found",
        io::ErrorKind::PermissionDenied => {
            "the object store refused access with the access key and secret it was given"
        }
        _ => "the object store refused or failed the request, and the server's log has the detail",
    }
}

#[derive(Clone, Copy)]
enum Act {
    Read,
    Write,
}

fn told(store: &Store, act: Act, error: &io::Error) -> String {
    match store {
        Store::S3(_) => object_store_said(error).into(),
        _ => folder_said(act, error),
    }
}

fn folder_said(act: Act, error: &io::Error) -> String {
    if error.raw_os_error().is_none() {
        return error.to_string();
    }
    let meaning = match (error.kind(), act) {
        (io::ErrorKind::NotFound, Act::Write) => {
            "a folder it writes into is missing, so check that its disk is mounted and unchanged"
        }
        (io::ErrorKind::NotFound, Act::Read) => {
            "a folder it reads from is missing, so check that its disk is mounted and unchanged"
        }
        (io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded, _) => {
            "there is no room left on its disk, so free some space there"
        }
        (io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem, Act::Write) => {
            "the server is not allowed to write there, so check the folder's permissions"
        }
        (io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem, Act::Read) => {
            "the server is not allowed to read there, so check the folder's permissions"
        }
        (_, Act::Write) => "the disk refused the write, so check that it is healthy and writable",
        (_, Act::Read) => "the disk refused the read, so check that it is healthy and readable",
    };
    format!("{meaning} (the system said: {error})")
}

const OBJECT_STORE: &str = "The object store";
const NOT_MARKED: &str = "the bucket does not hold this store's marker";

fn refusal_to_copy(store: &Store, why: &str) -> String {
    let place = match store {
        Store::Disk(_) => "The blob folder",
        Store::Folder(_) => "The backup folder",
        Store::S3(_) => OBJECT_STORE,
    };
    told_at(place, why)
}

fn told_at(place: &str, why: &str) -> String {
    format!("{place} did not take a copy: {why}")
}

pub(crate) fn refused_by_address(refused: Refused) -> String {
    told_at(OBJECT_STORE, refused.reason())
}

fn not_marked() -> String {
    told_at(OBJECT_STORE, NOT_MARKED)
}

// Said by a run of a state the store itself keeps, which can have ended since.
pub(crate) fn said_by_state(said: &str) -> bool {
    said == not_marked()
        || [Refused::Bucket, Refused::Credentials]
            .into_iter()
            .any(|refused| said == refused_by_address(refused))
}

pub async fn replicate(app: Arc<App>, run: Run) -> Result<Report> {
    let unsettled = match app.settle_stores(super::Retry::Settle).await {
        Ok(()) => None,
        Err(refused) => {
            tracing::warn!(%refused, "The stores in use could not be brought to the settings");
            Some(format!(
                "The stores in use are not known to be the ones the settings name. {}",
                refused.message
            ))
        }
    };
    let mut report = copy_missing(&app, &run).await?;
    if let Some(unsettled) = unsettled {
        report.failure = Some(match report.failure.take() {
            Some(refused) => format!("{unsettled} {refused}"),
            None => unsettled,
        });
        report.again = false;
    }
    Ok(report)
}

async fn waiting_for(app: &Arc<App>, named: Wanted) -> Result<u64> {
    let folder = named.folder().map(|root| app.blobs.folders.locator(root));
    app.db
        .read(move |tx| {
            let store = match (&named, folder) {
                (Wanted::Bucket(bucket), _) => rows::object_store_at(tx, &bucket.locator())?,
                (_, Some(folder)) => rows::folder_at(tx, &folder)?,
                _ => rows::last_beside_disk(tx)?.map(|(id, _)| id),
            };
            rows::count_not_in(tx, store.as_deref())
        })
        .await
}

/// Failed copies yield to less-tried copies so one failure cannot monopolize the batch.
async fn copy_missing(app: &Arc<App>, run: &Run) -> Result<Report> {
    let tuning = &app.settings.start.tuning;
    let (batch, batch_bytes) = (
        tuning.blob_replicate_batch,
        tuning.blob_replicate_batch_bytes,
    );
    let attached = app.blobs.attachment();
    if attached.kept().is_none() {
        let remaining = match attached.trouble {
            Some(_) => waiting_for(app, attached.wanted.clone()).await?,
            None => 0,
        };
        return Ok(Report::done(
            json!({ "copied": 0, "bytes": 0, "remaining": remaining }),
        ));
    }
    let missing = app.db.read(move |tx| rows::missing(tx, batch)).await?;
    let mut unreachable = BTreeSet::new();
    let mut shared = None;
    let (mut copied, mut bytes) = (0u64, 0u64);
    let mut refused: BTreeMap<String, String> = BTreeMap::new();
    if let Some(s3) = app.blobs.s3()
        && (s3.refused().is_some() || s3.unmarked() || !missing.is_empty())
        && app.blobs.ask_marker().await.is_some()
        && let Some(why) = s3.refused()
    {
        unreachable.insert(s3.id().to_string());
        refused.insert(s3.id().to_string(), refused_by_address(why));
    }
    for pair in missing {
        if !run.go_on().await {
            break;
        }
        let size = pair.blob.size_bytes;
        if copied > 0 && bytes.saturating_add(size) > batch_bytes {
            break;
        }
        let Some(target) = app.blobs.store(&pair.store_id) else {
            continue;
        };
        if app.blobs.astray(target.id()) {
            refused
                .entry(target.id().to_string())
                .or_insert_with(not_marked);
            continue;
        }
        if app.blobs.gate.unfinished(&pair.blob.hash) {
            refused.entry(target.id().to_string()).or_insert_with(|| {
                refusal_to_copy(&target, "an earlier write to it has not finished")
            });
            continue;
        }
        match replicate_one(app, &target, &pair.blob, &mut unreachable, &mut shared).await? {
            Replicated::Copied => {
                copied += 1;
                bytes = bytes.saturating_add(size);
            }
            Replicated::Failed(why) | Replicated::Unanswered(why) => {
                refused
                    .entry(target.id().to_string())
                    .or_insert_with(|| refusal_to_copy(&target, &why));
            }
            Replicated::Passed | Replicated::Unreadable => {}
        }
    }
    let remaining = app.db.read(rows::missing_count).await?;
    let mut result = json!({ "copied": copied, "bytes": bytes, "remaining": remaining });
    let mut failure = None;
    if copied == 0 && !refused.is_empty() {
        failure = Some(refused.values().cloned().collect::<Vec<_>>().join(" "));
        result["refused"] = json!(refused);
    }
    Ok(Report {
        result,
        again: copied > 0 && remaining > 0,
        next_at: None,
        failure,
    })
}

enum Checked {
    Intact,
    Damaged(u64),
    Missing,
    Unread,
    Silent,
    Unnamed,
    Archived,
}

async fn unread(app: &App, store: &Store, hash: &Hash) -> Checked {
    if !app.stands(store).await {
        return Checked::Silent;
    }
    if let Store::Disk(disk) | Store::Folder(disk) = store {
        let hash = hash.clone();
        let there = disk.within(app.blobs.check(), 0, move |disk| disk.judged_size(&hash));
        if matches!(there.await, Ok(None)) {
            return Checked::Missing;
        }
    }
    Checked::Unread
}

async fn check(app: &App, store: &Store, copy: &rows::ToCheck) -> Checked {
    let blobs = &app.blobs;
    match store {
        Store::Disk(disk) | Store::Folder(disk) => {
            let (hash, lie) = (copy.hash.clone(), blobs.lie_for(store, &copy.hash));
            let read = async {
                blobs
                    .begin_read(lie.filter(|lie| *lie != Lie::Lost))
                    .await?;
                let read = disk.within(blobs.check(), copy.size, move |disk| match lie {
                    Some(Lie::Lost) => disk.hold().map(|_| None),
                    lie => disk.rehash(&hash, lie == Some(Lie::Damaged)),
                });
                Ok::<_, Failed>(read.await?)
            };
            match read.await {
                Ok(Some((size, hash))) if size == copy.size && hash == copy.hash => Checked::Intact,
                Ok(Some((size, _))) => Checked::Damaged(size),
                Ok(None) => Checked::Missing,
                Err(failure) => {
                    tracing::warn!(
                        ?failure,
                        store = store.kind(),
                        "A store did not read a copy"
                    );
                    unread(app, store, &copy.hash).await
                }
            }
        }
        Store::S3(_) => match blobs.answer_of(store, &copy.hash, &copy.object).await {
            Ok(Answer::Holds(size)) if size == copy.size => Checked::Intact,
            Ok(Answer::Foreign(size)) if size == copy.size => {
                tracing::warn!("The object store answered for a copy without naming itself");
                Checked::Unnamed
            }
            Ok(Answer::Holds(size) | Answer::Foreign(size)) => Checked::Damaged(size),
            Ok(Answer::Archived(_)) => Checked::Archived,
            Ok(Answer::Missing) => Checked::Missing,
            Err(failure) => {
                tracing::warn!(?failure, "The object store did not answer for a copy");
                unread(app, store, &copy.hash).await
            }
        },
    }
}

pub async fn integrity(app: Arc<App>, run: Run) -> Result<Report> {
    let tuning = &app.settings.start.tuning;
    let (batch, batch_bytes) = (
        tuning.blob_integrity_batch,
        tuning.blob_integrity_batch_bytes,
    );
    // Half the bytes at most, and the check below always takes its first copy, so that neither
    // keeps the other from its work.
    let mut spent = Spent {
        unreachable: app.blobs.ask_marker().await.into_iter().collect(),
        limit: Some(batch_bytes / 2),
        ..Spent::default()
    };
    app.retry_deletions(&run, batch, false, &mut spent).await?;
    app.find_copyless(&run, batch, &mut spent).await?;
    // Files with no copy recorded never move back in the order, so their failures would leave the
    // store out of every run.
    spent.forget_unread();
    let mut seen = spent.found.clone();
    let (mut verified, mut struck, mut checked, mut unreadable) = (0u64, 0u64, 0u64, 0u64);
    'run: loop {
        let left_out: Vec<String> = spent.unreachable.iter().cloned().collect();
        let limit = batch.saturating_add(seen.len() as u64);
        let copies = app
            .db
            .read(move |tx| rows::to_check(tx, &left_out, limit))
            .await?;
        let before = spent.unreachable.len();
        let mut any = false;
        for copy in copies {
            if !seen.insert((copy.hash.clone(), copy.store_id.clone())) {
                continue;
            }
            any = true;
            if checked + unreadable >= batch || !run.go_on().await {
                break 'run;
            }
            if checked > 0 && spent.bytes.saturating_add(copy.size) > batch_bytes {
                break 'run;
            }
            let Some(store) = app.blobs.store(&copy.store_id) else {
                continue;
            };
            if app.blobs.gate.unfinished(&copy.hash) {
                continue;
            }
            let _held = app.blobs.gate.lock(&copy.hash).await;
            if app.blobs.gate.unfinished(&copy.hash) {
                continue;
            }
            let mut checked_now = check(&app, &store, &copy).await;
            // The marker was there before the first answer, and a strike needs it after too.
            if matches!(checked_now, Checked::Missing | Checked::Damaged(_))
                && !app.blobs.is_itself(&store).await
            {
                checked_now = Checked::Silent;
            }
            if !matches!(checked_now, Checked::Unread) {
                spent.read(&copy.store_id);
            }
            match checked_now {
                Checked::Silent => {
                    spent.unreachable.insert(copy.store_id.clone());
                    break;
                }
                // Its size stays out of the run's bytes, so a large one ends no run.
                Checked::Unread => {
                    let (hash, id, at) = (copy.hash, copy.store_id.clone(), app.clock.stamp());
                    let object = copy.object;
                    let noted = app
                        .db
                        .write(Write::own(), move |tx| {
                            rows::unreadable(tx, &hash, &id, &object, &at)
                        })
                        .await?;
                    unreadable += u64::from(noted);
                    spent.not_read(&copy.store_id);
                    if spent.unreachable.len() > before {
                        break;
                    }
                    continue;
                }
                Checked::Unnamed => {
                    spent.unreachable.insert(copy.store_id.clone());
                }
                Checked::Archived => {
                    let (hash, id, object) = (
                        copy.hash.clone(),
                        copy.store_id.clone(),
                        copy.object.clone(),
                    );
                    let at = app.clock.stamp();
                    app.db
                        .write(Write::own(), move |tx| {
                            rows::archived(tx, &hash, &id, &object, &at)
                        })
                        .await?;
                }
                Checked::Intact => {
                    let (hash, id, object) = (
                        copy.hash.clone(),
                        copy.store_id.clone(),
                        copy.object.clone(),
                    );
                    let at = app.clock.stamp();
                    let stamped = app
                        .db
                        .write(Write::own(), move |tx| {
                            rows::verified(tx, &hash, &id, &object, &at)
                        })
                        .await?;
                    if stamped {
                        verified += 1;
                    }
                }
                Checked::Damaged(_) | Checked::Missing => {
                    let found = match checked_now {
                        Checked::Damaged(size) => Some(size),
                        _ => None,
                    };
                    let (hash, id, kind) = (copy.hash.clone(), copy.store_id.clone(), store.kind());
                    let object = copy.object.clone();
                    let struck_now = app
                        .write(&Caller::Server, "blob.copy_struck", move |unit| {
                            let struck =
                                rows::strike_copy(unit.tx(), &hash, &id, &object, found, &unit.at)?;
                            if struck {
                                unit.audit(
                                    "blob",
                                    hash.as_str(),
                                    Some(json!({ "store_id": id, "kind": kind })),
                                )?;
                            }
                            Ok(struck)
                        })
                        .await?;
                    if struck_now {
                        struck += 1;
                    }
                    if let Err(failure) = app.finish_deletion(&store, &copy.hash, &mut spent).await
                    {
                        tracing::warn!(?failure, "A struck copy's bytes wait for a later run");
                        if matches!(failure, Failed::Late) {
                            spent.unreachable.insert(copy.store_id.clone());
                        }
                    }
                }
            }
            checked += 1;
            spent.bytes = spent.bytes.saturating_add(copy.size);
            if spent.unreachable.len() > before {
                break;
            }
        }
        if spent.unreachable.len() == before || !any {
            break;
        }
    }
    Ok(Report::done(json!({
        "verified": verified + spent.found.len() as u64,
        "struck": struck,
        "bytes": spent.bytes,
        "unreadable": unreadable,
        "unreachable": spent.unreachable.len(),
    })))
}

/// Read from `tx`, since the live settings lag a committed change. While the store they name is
/// not the usable one in use, or the record of the stores or the settings are in doubt, its copies
/// and what backups name there are out of sight, so nothing goes. Unless `surveyed`, a file with a
/// copy where backups go stays.
fn purgeable(tx: &rusqlite::Transaction<'_>, app: &App, surveyed: bool) -> Result<Vec<Hash>> {
    let named = Wanted::of(&app.settings.candidate(&stored::rows(tx)?));
    if !app.blobs.settled()
        || !app.blobs.follows(&named)
        || app.blobs.refused().is_some()
        || app.blobs.s3().is_some_and(|s3| s3.unmarked())
    {
        return Ok(Vec::new());
    }
    let mut found = past_grace(tx, app)?;
    if let Some(store) = app.blobs.backup_store_id()
        && !found.is_empty()
    {
        let held = crate::app::backups::held(tx, &store, &found)?;
        found.retain(|hash| !held.contains(hash));
        if !surveyed {
            let stored: HashSet<String> = rows::held_in(
                tx,
                &store,
                found.iter().map(|hash| hash.as_str().to_string()),
            )?
            .into_iter()
            .collect();
            found.retain(|hash| !stored.contains(hash.as_str()));
        }
    }
    Ok(found)
}

fn grace_cutoff(tx: &rusqlite::Transaction<'_>, app: &App) -> Result<Option<String>> {
    let seeds = app.settings.seeds();
    if !stored::deciding(tx, &seeds, BLOB_CLEANUP_ENABLED)? {
        return Ok(None);
    }
    let grace = stored::deciding(tx, &seeds, BLOB_CLEANUP_GRACE_SECONDS)?;
    Ok(app
        .clock
        .judging()
        .and_then(|now| {
            now.earlier_by(i64::try_from(grace.saturating_mul(1_000)).unwrap_or(i64::MAX))
        })
        .map(Stamp::text))
}

fn past_grace(tx: &rusqlite::Transaction<'_>, app: &App) -> Result<Vec<Hash>> {
    match grace_cutoff(tx, app)? {
        Some(cutoff) => rows::purge_candidates(tx, &cutoff),
        None => Ok(Vec::new()),
    }
}

pub async fn orphans(app: Arc<App>, run: Run) -> Result<Report> {
    if (app.blobs.trouble().is_some() || !app.blobs.settled())
        && let Err(refused) = app.settle_stores(super::Retry::Trouble).await
    {
        tracing::warn!(%refused, "The stores in use could not be brought to the settings");
    }
    let mut spent = Spent {
        unreachable: app.blobs.ask_marker().await.into_iter().collect(),
        ..Spent::default()
    };
    app.retry_deletions(&run, LEFTOVERS, true, &mut spent)
        .await?;
    let looked = app.clone();
    let due = app
        .db
        .read(move |tx| Ok(!past_grace(tx, &looked)?.is_empty()))
        .await?;
    let surveyed = if due {
        match crate::app::backups::survey_folder(&app).await {
            Ok(()) => true,
            Err(error) => {
                tracing::warn!(%error, "Files the object store holds wait for a survey of the backups");
                false
            }
        }
    } else {
        false
    };
    let (live, at, job) = (app.clone(), app.clock.stamp(), run.job);
    let (candidates, kept) = app
        .db
        .write(Write::own(), move |tx| {
            // Chosen before this run reports, so only an earlier run's report is purged.
            let candidates = purgeable(tx, &live, surveyed)?;
            let kept = match grace_cutoff(tx, &live)? {
                Some(_) => rows::UNREAD_ORPHANS.report(tx, job, [])?,
                None => 0,
            };
            rows::report_orphans(tx, &at)?;
            Ok((candidates, kept))
        })
        .await?;
    run.kept_unread(kept);
    let purged = if !candidates.is_empty() && run.go_on().await {
        // The writer's index recheck protects references committed after this scan.
        let hexes: HashSet<String> = candidates
            .iter()
            .map(|hash| hash.hex().to_string())
            .collect();
        let named = app.db.read(move |tx| rows::named(tx, &hexes)).await?;
        app.faults.hold(HOLD_BLOB_PURGE, None).await;
        let live = app.clone();
        let gone = app
            .write(&Caller::Server, "blob.purge", move |unit| {
                let tx = unit.tx();
                let still: HashSet<Hash> = purgeable(tx, &live, surveyed)?.into_iter().collect();
                let chosen: Vec<Hash> = candidates
                    .into_iter()
                    .filter(|hash| still.contains(hash))
                    .collect();
                let mut gone = Vec::new();
                for hash in chosen {
                    if named.contains(hash.hex()) {
                        rows::unreport(tx, &hash)?;
                        continue;
                    }
                    rows::purge(tx, &hash, &unit.at)?;
                    unit.audit("blob", hash.as_str(), Some(json!({})))?;
                    gone.push(hash);
                }
                Ok(gone)
            })
            .await;
        let gone = match gone {
            Ok(gone) => gone,
            Err(refused) => {
                tracing::error!(error = %refused, "An orphan purge did not commit; it is tried again");
                Vec::new()
            }
        };
        let purged = u64::try_from(gone.len()).unwrap_or(u64::MAX);
        for hash in gone {
            for store in app.blobs.attached() {
                if spent.unreachable.contains(store.id()) || app.blobs.gate.unfinished(&hash) {
                    continue;
                }
                if let Err(failure) = app.retry_deletion(&store, &hash, &mut spent).await {
                    tracing::warn!(?failure, "A purged blob's bytes wait for a later run");
                    if matches!(failure, Failed::Late) {
                        spent.unreachable.insert(store.id().to_string());
                    }
                }
            }
        }
        purged
    } else {
        0
    };
    let reported = app.db.read(rows::report_size).await?;
    Ok(Report::done(
        json!({ "reported": reported, "purged": purged }),
    ))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use rusqlite::Connection;

    use super::super::room;
    use super::*;
    use crate::app::faults::{Faults, Volume};

    #[test]
    fn the_bytes_kept_at_a_disk_place_count_as_room_its_copy_gets_back() {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&conn).unwrap();
        let tx = conn.transaction().unwrap();
        let at = "2026-01-01T00:00:00.000Z";
        rows::attach(&tx, "disk", "disk", "/blobs", at).unwrap();
        let (size, reserve) = (10 << 20, 128 << 20);
        let blob = super::super::Blob {
            hash: Hash::parse(&format!("sha256:{}", "e".repeat(64))).unwrap(),
            mime_type: "text/plain".to_string(),
            size_bytes: size,
        };
        rows::record_upload(&tx, &blob, "disk", None, at).unwrap();
        let faults = Faults::default();
        let free = reserve + size / 2;
        faults.set("free:blobs", Some(&free.to_string())).unwrap();
        let short =
            |taking| room::shortfall(&faults, Volume::Blobs, Path::new("."), reserve, taking);

        // The witness: with nothing kept there, the copy would cross the reserve.
        assert!(short(room_taken(&tx, &blob.hash, "disk", size).unwrap()).is_some());
        rows::strike_copy(&tx, &blob.hash, "disk", "", Some(size), at).unwrap();
        assert_eq!(room_taken(&tx, &blob.hash, "disk", size).unwrap(), 0);
        assert!(short(room_taken(&tx, &blob.hash, "disk", size).unwrap()).is_none());
    }

    #[test]
    fn what_a_run_writes_from_a_refusal_by_the_address_rules_is_known_as_one() {
        for refused in [Refused::Bucket, Refused::Credentials] {
            let wrapped = io::Error::other(object_store::Error::Generic {
                store: "S3",
                source: Box::new(refused),
            });
            assert!(said_by_state(&told_at(
                OBJECT_STORE,
                object_store_said(&wrapped)
            )));
        }
        // The witness: the object store's other refusals are not.
        let denied = io::Error::from(io::ErrorKind::PermissionDenied);
        assert!(!said_by_state(&told_at(
            OBJECT_STORE,
            object_store_said(&denied)
        )));
    }

    #[test]
    fn a_folder_failure_is_told_with_what_to_do_and_keeps_the_systems_words() {
        let gone = io::Error::from_raw_os_error(2);
        let said = folder_said(Act::Write, &gone);
        assert!(said.starts_with("a folder it writes into is missing, so check"));
        assert!(said.ends_with(&format!("(the system said: {gone})")));
        let full = folder_said(Act::Write, &io::Error::from_raw_os_error(28));
        assert!(full.starts_with("there is no room left on its disk"));
        let own = io::Error::other("the disk store's folder or marker is missing");
        assert_eq!(folder_said(Act::Write, &own), own.to_string());
        assert_eq!(folder_said(Act::Read, &own), own.to_string());
    }

    #[test]
    fn a_failed_read_is_worded_as_a_read_and_a_failed_write_as_a_write() {
        for (code, read, write) in [
            (
                2,
                "a folder it reads from is missing",
                "a folder it writes into is missing",
            ),
            (
                13,
                "not allowed to read there",
                "not allowed to write there",
            ),
            (5, "the disk refused the read", "the disk refused the write"),
        ] {
            let error = io::Error::from_raw_os_error(code);
            let (r, w) = (
                folder_said(Act::Read, &error),
                folder_said(Act::Write, &error),
            );
            assert!(r.contains(read), "{r}");
            assert!(w.contains(write), "{w}");
            assert!(r.ends_with(&format!("(the system said: {error})")));
            assert!(w.ends_with(&format!("(the system said: {error})")));
        }
        let full = io::Error::from_raw_os_error(28);
        assert!(folder_said(Act::Read, &full).starts_with("there is no room left"));
    }
}
