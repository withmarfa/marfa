//! Placed bytes stay unrecorded and queued for deletion until the restore's write records them.

use std::collections::HashSet;
use std::io;
use std::sync::Arc;

use futures_util::StreamExt;

use super::disk::{Disk, Staged};
use super::files::{CHUNK, Files};
use super::folder::Folder;
use super::s3::names_one_object;
use super::store::{self, Answer, Failed, Held, Store};
use super::{App, Blob, Hash, REPLICATE, Scratch, discarded, room, rows, unavailable, unwritable};
use crate::app::faults::{Faults, HOLD_BLOB_HAS, Lie};
use crate::app::refusal::{Refusal, Result};
use crate::db::Write;
use crate::settings::registry::DISK_RESERVE_BYTES;

#[derive(Clone)]
pub struct Spool {
    disk: Files,
    faults: Arc<Faults>,
    reserve: u64,
}

// Each call blocks, on a thread that is not one of the folder's.
impl Spool {
    pub fn room(&self, incoming: u64) -> Result<()> {
        let (faults, reserve) = (self.faults.clone(), self.reserve);
        self.disk
            .wait(move |disk| Ok(room(&faults, disk, reserve, incoming)))
            .map_err(unwritable)?
    }

    pub fn scratch(&self) -> Result<Scratch> {
        self.disk.wait(Disk::scratch).map_err(unwritable)
    }

    pub fn stage(&self) -> Result<Arriving> {
        Ok(Arriving {
            staged: Some(self.disk.wait(Disk::stage).map_err(unwritable)?),
            unwritten: Vec::new(),
        })
    }
}

pub struct Arriving {
    staged: Option<Staged>,
    unwritten: Vec<u8>,
}

impl Arriving {
    pub fn append(&mut self, spool: &Spool, bytes: &[u8]) -> Result<()> {
        self.unwritten.extend_from_slice(bytes);
        if self.unwritten.len() >= CHUNK {
            self.staged = Some(self.written(spool)?);
        }
        Ok(())
    }

    fn written(&mut self, spool: &Spool) -> Result<Staged> {
        let mut staged = self
            .staged
            .take()
            .ok_or_else(|| Refusal::internal("a restored file was used after it failed"))?;
        let bytes = std::mem::take(&mut self.unwritten);
        let (faults, reserve) = (spool.faults.clone(), spool.reserve);
        let written = spool.disk.wait(move |disk| {
            Ok(room(&faults, disk, reserve, 0)
                .and_then(|()| staged.append(&bytes).map_err(unwritable))
                .map(|()| staged))
        });
        written.map_err(unwritable)?
    }

    pub fn seal(mut self, spool: &Spool) -> Result<Sealed> {
        let mut staged = self.written(spool)?;
        spool
            .disk
            .wait(move |_| {
                Ok(Sealed {
                    hash: staged.seal()?,
                    size: staged.size(),
                    staged,
                })
            })
            .map_err(unwritable)
    }
}

pub struct Sealed {
    staged: Staged,
    pub hash: Hash,
    pub size: u64,
}

#[derive(Clone, Debug)]
pub struct Named {
    pub hash: Hash,
    pub mime_type: Option<String>,
    pub size_bytes: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct Copy {
    blob: Blob,
    store_id: String,
    object: String,
    replaces: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Readable {
    Whole,
    Nowhere,
    Silent,
}

enum Absent {
    Held,
    Found(Copy),
    /// The object store keeps every copy it has of it archived, which no read answers until it
    /// is restored there.
    Archived,
    Missing,
}

pub struct Placed {
    pub copies: Vec<Copy>,
    pub imported: usize,
    pub missing: Vec<String>,
    pub archived: Vec<String>,
    pub replicates: bool,
    _held: Vec<Held>,
}

/// Records each copy, and each blob the instance did not hold. A found object is this server's
/// own only where it queued that object, as it does before every write, and it takes the place
/// of the store's recorded copy that did not answer whole.
pub fn record(
    tx: &rusqlite::Transaction<'_>,
    copies: &[Copy],
    replicates: bool,
    holder: &str,
    at: &str,
) -> Result<()> {
    if replicates && !copies.is_empty() {
        super::housekeeping::bring_forward(tx, REPLICATE, at)?;
    }
    for copy in copies {
        let held = rows::find(tx, &copy.blob.hash)?.is_some();
        if !held && copy.object.is_empty() {
            rows::record_upload(tx, &copy.blob, &copy.store_id, Some(holder), at)?;
            rows::deleted(tx, &copy.blob.hash, &copy.store_id, &copy.object)?;
            continue;
        }
        if !held {
            rows::record_found(tx, &copy.blob, at)?;
        }
        if let Some(silent) = copy
            .replaces
            .as_deref()
            .filter(|silent| *silent != copy.object)
        {
            rows::remove_copy(tx, &copy.blob.hash, &copy.store_id, silent, at)?;
        }
        let written = copy.object.is_empty()
            || rows::queued(tx, &copy.blob.hash, &copy.store_id, &copy.object)?;
        rows::record_copy(
            tx,
            &copy.blob.hash,
            &copy.store_id,
            &copy.object,
            written,
            at,
        )?;
    }
    Ok(())
}

impl Placed {
    /// The files asked for that no store holds, not even archived.
    pub fn nowhere(&self) -> HashSet<String> {
        let archived: HashSet<&String> = self.archived.iter().collect();
        self.missing
            .iter()
            .filter(|hash| !archived.contains(hash))
            .cloned()
            .collect()
    }
}

pub fn unwritten(error: io::Error) -> crate::app::refusal::Refusal {
    unwritable(error)
}

pub fn stored_size(tx: &rusqlite::Transaction<'_>, hash: &Hash) -> Result<Option<u64>> {
    Ok(rows::find(tx, hash)?.map(|blob| blob.size_bytes))
}

impl App {
    pub fn restore_spool(&self) -> Spool {
        Spool {
            disk: self.blobs.disk.clone(),
            faults: self.faults.clone(),
            reserve: self.settings.live().get(DISK_RESERVE_BYTES),
        }
    }

    pub async fn restore_room(&self, declared: u64) -> Result<()> {
        let Spool {
            disk,
            faults,
            reserve,
        } = self.restore_spool();
        disk.within(self.blobs.check(), move |disk| {
            Ok(room(&faults, disk, reserve, declared))
        })
        .await
        .map_err(unwritable)?
    }

    /// Places the carried bytes the disk does not hold whole, and finds the named blobs the
    /// archive does not carry. Every blob named is locked until the result is dropped.
    pub async fn place_restored(
        &self,
        carried: Vec<(Sealed, String)>,
        absent: Vec<Named>,
    ) -> Result<Placed> {
        let mut hashes: Vec<Hash> = carried
            .iter()
            .map(|(sealed, _)| sealed.hash.clone())
            .chain(absent.iter().map(|named| named.hash.clone()))
            .collect();
        hashes.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        hashes.dedup();
        let mut held = Vec::with_capacity(hashes.len());
        for hash in &hashes {
            if self.blobs.gate.unfinished(hash) {
                return Err(unavailable());
            }
            held.push(self.blobs.gate.lock(hash).await);
            if self.blobs.gate.unfinished(hash) {
                return Err(unavailable());
            }
        }
        let disk_id = self.blobs.disk.id().to_string();
        let mut copies = Vec::new();
        let mut placing = Vec::new();
        let imported = carried.len();
        for (sealed, mime_type) in carried {
            let hash = sealed.hash.clone();
            let looked = hash.clone();
            let recorded = self
                .db
                .read(move |tx| rows::holders(tx, &looked))
                .await?
                .iter()
                .any(|copy| copy.store_id == disk_id);
            let whole = recorded && self.disk_holds_whole(&hash).await;
            let blob = Blob {
                hash,
                mime_type,
                size_bytes: sealed.size,
            };
            if recorded && whole {
                let _ = discarded(&self.blobs.disk, sealed.staged).await;
                copies.push(Copy {
                    blob,
                    store_id: disk_id.clone(),
                    object: String::new(),
                    replaces: None,
                });
                continue;
            }
            placing.push((sealed.staged, blob, recorded));
        }
        let queued: Vec<Hash> = placing
            .iter()
            .filter(|(_, _, recorded)| !recorded)
            .map(|(_, blob, _)| blob.hash.clone())
            .collect();
        if !queued.is_empty() {
            let (store_id, at) = (self.blobs.disk.id().to_string(), self.clock.stamp());
            self.db
                .write(Write::own(), move |tx| {
                    for hash in &queued {
                        rows::queue_deletion(tx, hash, &store_id, "", &at)?;
                    }
                    Ok(())
                })
                .await?;
        }
        for (staged, blob, _) in placing {
            self.publish_restored(staged, &blob.hash, blob.size_bytes)
                .await?;
            copies.push(Copy {
                blob,
                store_id: self.blobs.disk.id().to_string(),
                object: String::new(),
                replaces: None,
            });
        }
        let (mut missing, mut archived) = (Vec::new(), Vec::new());
        for named in absent {
            match self.find_absent(&named).await? {
                Absent::Held => {}
                Absent::Found(copy) => copies.push(copy),
                Absent::Archived => {
                    archived.push(named.hash.as_str().to_string());
                    missing.push(named.hash.as_str().to_string());
                }
                Absent::Missing => missing.push(named.hash.as_str().to_string()),
            }
        }
        Ok(Placed {
            copies,
            imported,
            missing,
            archived,
            _held: held,
            replicates: self.blobs.replicates(),
        })
    }

    async fn publish_restored(&self, staged: Staged, hash: &Hash, size: u64) -> Result<()> {
        let (target, placed, faults) = (self.blobs.disk.clone(), hash.clone(), self.faults.clone());
        let mut staged = staged;
        self.blobs
            .writing(hash, size, async move {
                let name = placed.clone();
                target
                    .run(move |disk| disk.publish(&mut staged, &placed))
                    .await?;
                faults.heal(name.as_str(), true);
                Ok(())
            })
            .await
            .map_err(|failure| match failure {
                Failed::Late => unavailable(),
                Failed::Io(error) => unwritable(error),
            })
    }

    async fn disk_holds_whole(&self, hash: &Hash) -> bool {
        let damaged = match self.faults.lie(hash.as_str()) {
            Some(Lie::Lost | Lie::Unreadable) => return false,
            Some(Lie::Damaged) => true,
            None => false,
        };
        let looked = hash.clone();
        let read = self
            .blobs
            .disk
            .run(move |disk| disk.rehash(&looked, damaged));
        matches!(read.await, Ok(Some((_, found))) if &found == hash)
    }

    pub async fn copies_in_folder(
        &self,
        folder: &Arc<Folder>,
        instance: &str,
        absent: Vec<Named>,
    ) -> Result<Vec<(Sealed, String)>> {
        let mut copies = Vec::with_capacity(absent.len());
        for named in absent {
            let (instance, spool) = (instance.to_string(), self.restore_spool());
            let hash = named.hash.clone();
            let read = move |folder: &Folder| -> Result<Option<Sealed>> {
                let unread = |error: io::Error| {
                    crate::app::refusal::Refusal::new(
                        crate::app::refusal::Code::BlobStoreUnavailable,
                        format!(
                            "The backup folder {} failed while reading the file {}: {error}",
                            folder.root().display(),
                            hash.as_str()
                        ),
                    )
                };
                let Some(mut file) = folder.open_copy(&instance, &hash).map_err(unread)? else {
                    return Ok(None);
                };
                let size = file.metadata().map_err(unread)?.len();
                spool.room(size)?;
                let mut arriving = spool.stage()?;
                let mut buffer = vec![0; 256 * 1024];
                loop {
                    let count = io::Read::read(&mut file, &mut buffer).map_err(unread)?;
                    if count == 0 {
                        break;
                    }
                    arriving.append(&spool, &buffer[..count])?;
                }
                let sealed = arriving.seal(&spool)?;
                if sealed.hash != hash {
                    tracing::warn!(
                        hash = hash.as_str(),
                        "A file's copy in the backup folder does not hash to its name"
                    );
                    return Ok(None);
                }
                Ok(Some(sealed))
            };
            let read = folder.run(move |folder| Ok(read(folder))).await;
            let read = read.map_err(|error| Refusal::internal(&error.to_string()))?;
            if let Some(sealed) = read? {
                let mime_type = named
                    .mime_type
                    .unwrap_or_else(|| super::DEFAULT_TYPE.to_string());
                copies.push((sealed, mime_type));
            }
        }
        Ok(copies)
    }

    pub async fn readable(&self, hash: &Hash) -> Result<Readable> {
        self.looked_for(hash, false).await
    }

    /// Whether an attached store gives a lost file's bytes again. A copy on a disk is hashed,
    /// since damage can keep its size; an object store is asked as `readable` asks it.
    pub async fn given_again(&self, hash: &Hash) -> Result<bool> {
        Ok(self.looked_for(hash, true).await? == Readable::Whole)
    }

    async fn looked_for(&self, hash: &Hash, hashing: bool) -> Result<Readable> {
        let looked = hash.clone();
        let (record, holders) = self
            .db
            .read(move |tx| Ok((rows::find(tx, &looked)?, rows::holders(tx, &looked)?)))
            .await?;
        let Some(blob) = record else {
            return Ok(Readable::Nowhere);
        };
        let mut silent = false;
        for copy in &holders {
            let Some(store) = self.blobs.store(&copy.store_id) else {
                continue;
            };
            match self.blobs.answer_of(&store, &blob.hash, &copy.object).await {
                Ok(Answer::Holds(size)) if size == blob.size_bytes => {
                    if !hashing
                        || matches!(store, Store::S3(_))
                        || self.copy_hashes(&store, &blob, &copy.object).await
                    {
                        return Ok(Readable::Whole);
                    }
                }
                Ok(_) => {}
                Err(failure) => {
                    tracing::warn!(
                        ?failure,
                        store = store.kind(),
                        "A store did not answer for a blob"
                    );
                    silent = true;
                }
            }
        }
        Ok(if silent {
            Readable::Silent
        } else {
            Readable::Nowhere
        })
    }

    async fn copy_hashes(&self, store: &Store, blob: &Blob, object: &str) -> bool {
        let opened = self
            .blobs
            .open_bytes(store, &blob.hash, object, 0, blob.size_bytes)
            .await;
        let checked = async {
            let mut bytes = store::idle_limited(opened?, self.blobs.check());
            let mut hasher = store::Hasher::default();
            while let Some(chunk) = bytes.next().await {
                hasher.update(&chunk.map_err(Failed::Io)?);
            }
            hasher
                .matches(&blob.hash, blob.size_bytes)
                .map_err(Failed::Io)
        };
        match checked.await {
            Ok(()) => true,
            Err(failure) => {
                tracing::warn!(
                    ?failure,
                    store = store.kind(),
                    "A lost file's copy did not give its bytes"
                );
                false
            }
        }
    }

    async fn find_absent(&self, named: &Named) -> Result<Absent> {
        match self.readable(&named.hash).await? {
            Readable::Whole => return Ok(Absent::Held),
            Readable::Silent => return Err(unavailable()),
            Readable::Nowhere => {}
        }
        let Some(s3) = self.blobs.s3() else {
            return Ok(Absent::Missing);
        };
        let looked = named.hash.clone();
        let (record, holders) = self
            .db
            .read(move |tx| Ok((rows::find(tx, &looked)?, rows::holders(tx, &looked)?)))
            .await?;
        let check = self.blobs.check();
        let hash = named.hash.clone();
        let faults = self.faults.clone();
        let listed = async {
            faults.hold(HOLD_BLOB_HAS, None).await;
            let mut whole = Vec::new();
            let mut archived = false;
            for (object, size) in s3.objects_of(&hash).await? {
                let named = object
                    .strip_prefix(hash.hex())
                    .and_then(|rest| rest.strip_prefix('/'))
                    .is_some_and(|write| {
                        !write.is_empty() && write.bytes().all(|byte| byte.is_ascii_hexdigit())
                    });
                if !named {
                    continue;
                }
                match s3.answer_for(&object).await? {
                    Answer::Holds(held) if held == size => whole.push((object, size)),
                    Answer::Archived(_) => archived = true,
                    _ => {}
                }
            }
            Ok::<_, io::Error>((whole, archived))
        };
        let silent = || io::Error::new(io::ErrorKind::TimedOut, "no answer in time");
        let listed = tokio::time::timeout(check, listed)
            .await
            .unwrap_or_else(|_| Err(silent()));
        let mut found = None;
        let (mut candidates, mut archived) = listed.map_err(|error| {
            tracing::warn!(%error, "The object store did not answer for a restored blob");
            unavailable()
        })?;
        let (looked, store_id) = (named.hash.clone(), s3.id().to_string());
        let own = self
            .db
            .read(move |tx| rows::queued_objects(tx, &looked, &store_id))
            .await?;
        candidates.sort_by_key(|(object, _)| !own.contains(object));
        for (object, size) in candidates {
            // The read may take as long as its bytes keep arriving; only its start is timed.
            let checked = async {
                let opened = tokio::time::timeout(check, s3.read(&object, 0, size))
                    .await
                    .unwrap_or_else(|_| Err(silent()))?;
                let mut bytes = store::idle_limited(opened, check);
                let mut hasher = store::Hasher::default();
                while let Some(chunk) = bytes.next().await {
                    hasher.update(&chunk?);
                }
                Ok::<_, io::Error>(hasher.matches(&hash, size).is_ok())
            };
            match checked.await {
                Ok(true) => {
                    found = Some((object, size));
                    break;
                }
                Ok(false) => {}
                Err(error) if names_one_object(&error) => archived = true,
                Err(error) => {
                    tracing::warn!(%error, "The object store did not answer for a restored blob");
                    return Err(unavailable());
                }
            }
        }
        let Some((object, size)) = found else {
            return Ok(if archived {
                Absent::Archived
            } else {
                Absent::Missing
            });
        };
        let replaces = holders
            .into_iter()
            .find(|copy| copy.store_id == s3.id())
            .map(|copy| copy.object);
        let blob = match record {
            Some(blob) => blob,
            None => Blob {
                hash: named.hash.clone(),
                mime_type: named
                    .mime_type
                    .clone()
                    .unwrap_or_else(|| super::DEFAULT_TYPE.to_string()),
                size_bytes: size,
            },
        };
        Ok(Absent::Found(Copy {
            blob,
            store_id: s3.id().to_string(),
            object,
            replaces,
        }))
    }
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::*;

    const AT: &str = "2026-01-01T00:00:00.000Z";

    fn blob(letter: &str) -> Blob {
        Blob {
            hash: Hash::parse(&format!("sha256:{}", letter.repeat(64))).unwrap(),
            mime_type: "text/plain".into(),
            size_bytes: 4,
        }
    }

    fn found(blob: &Blob, write: &str) -> Copy {
        Copy {
            blob: blob.clone(),
            store_id: "bucket".into(),
            object: format!("{}/{write}", blob.hash.hex()),
            replaces: None,
        }
    }

    #[test]
    fn a_found_object_takes_the_place_of_a_recorded_copy_that_did_not_answer() {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&conn).unwrap();
        let tx = conn.transaction().unwrap();
        rows::attach(&tx, "bucket", "s3", "s3://bucket/marfa", AT).unwrap();

        let kept = blob("a");
        let silent = found(&kept, "01");
        rows::record_found(&tx, &kept, AT).unwrap();
        rows::record_copy(&tx, &kept.hash, "bucket", &silent.object, true, AT).unwrap();
        let own = Copy {
            replaces: Some(silent.object.clone()),
            ..found(&kept, "02")
        };
        rows::queue_deletion(&tx, &kept.hash, "bucket", &own.object, AT).unwrap();
        record(&tx, std::slice::from_ref(&own), false, "holder", AT).unwrap();
        assert!(!rows::queued(&tx, &kept.hash, "bucket", &own.object).unwrap());
        assert!(rows::queued(&tx, &kept.hash, "bucket", &silent.object).unwrap());
        let held = rows::holders(&tx, &kept.hash).unwrap();
        assert_eq!(held.len(), 1);
        assert_eq!(
            (held[0].object.as_str(), held[0].written),
            (own.object.as_str(), true)
        );

        // Another server's object is recorded as held, and the silent copy this server did not
        // write is only dropped from the record.
        let shared = blob("b");
        let theirs = found(&shared, "03");
        rows::record_found(&tx, &shared, AT).unwrap();
        rows::record_copy(&tx, &shared.hash, "bucket", &theirs.object, false, AT).unwrap();
        let other = Copy {
            replaces: Some(theirs.object.clone()),
            ..found(&shared, "04")
        };
        record(&tx, std::slice::from_ref(&other), false, "holder", AT).unwrap();
        assert!(!rows::queued(&tx, &shared.hash, "bucket", &theirs.object).unwrap());
        let held = rows::holders(&tx, &shared.hash).unwrap();
        assert_eq!(
            (held[0].object.as_str(), held[0].written),
            (other.object.as_str(), false)
        );
    }
}
