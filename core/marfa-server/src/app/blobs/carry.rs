use std::collections::BTreeSet;
use std::io;

use futures_util::StreamExt;
use futures_util::future::join_all;
use rusqlite::Transaction;
use serde_json::json;

use super::disk::Scratch;
use super::rows::{self, Held};
use super::store::{self, Answer, ByteStream, Failed, Hasher, Store};
use super::upkeep::Spent;
use super::{App, Blob, Hash, unavailable};
use crate::app::access::Caller;
use crate::app::faults::{FAIL_BLOB_READ, FAIL_BLOB_READ_SHORT, HOLD_BLOB_READ, Lie};
use crate::app::refusal::{Refusal, Result};

const CHECKS_AT_ONCE: usize = 8;

#[derive(Clone, Debug)]
pub struct Carried {
    pub blob: Blob,
    held: Vec<Held>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Copy {
    Whole(String),
    Missing,
}

pub struct Bytes {
    pub stream: ByteStream,
    store: Store,
    object: String,
}

pub fn carried(tx: &Transaction<'_>, caller: &Caller, hash: &Hash) -> Result<Option<Carried>> {
    let Some(blob) = rows::find(tx, hash)? else {
        return Ok(None);
    };
    if !caller.may_read_blob(rows::lenders(tx, hash))? {
        return Ok(None);
    }
    Ok(Some(Carried {
        blob,
        held: rows::holders(tx, hash)?,
    }))
}

pub fn readable(tx: &Transaction<'_>, caller: &Caller, hash: &Hash) -> Result<bool> {
    caller.may_read_blob(rows::lenders(tx, hash))
}

impl App {
    /// Which recorded copy each blob is whole in. A store that fails is no evidence the copy is
    /// gone, so a blob it alone could hold refuses the export.
    pub async fn whole_copies(&self, carried: &[Carried]) -> Result<Vec<Copy>> {
        let mut silent = BTreeSet::new();
        let mut answers = Vec::with_capacity(carried.len());
        for chunk in carried.chunks(CHECKS_AT_ONCE) {
            let mut checks = Vec::with_capacity(chunk.len());
            for one in chunk {
                checks.push(self.whole_copy(one));
            }
            for (copy, failed) in join_all(checks).await {
                if copy == Copy::Missing && !failed.is_empty() {
                    return Err(unavailable());
                }
                silent.extend(failed);
                answers.push(copy);
            }
        }
        if !silent.is_empty() {
            tracing::warn!(
                stores = silent.len(),
                "A store did not answer for a blob an export carries"
            );
        }
        Ok(answers)
    }

    async fn whole_copy(&self, carried: &Carried) -> (Copy, Vec<String>) {
        let mut failed = Vec::new();
        for store in self.blobs.attached() {
            let Some(held) = carried.held.iter().find(|held| held.store_id == store.id()) else {
                continue;
            };
            match self
                .blobs
                .answer_of(&store, &carried.blob.hash, &held.object)
                .await
            {
                Ok(Answer::Holds(size)) if size == carried.blob.size_bytes => {
                    return (Copy::Whole(store.id().to_string()), failed);
                }
                Ok(_) => {}
                Err(failure) => {
                    tracing::warn!(
                        store = store.kind(),
                        ?failure,
                        "A store did not answer for a copy"
                    );
                    failed.push(store.id().to_string());
                }
            }
        }
        (Copy::Missing, failed)
    }

    /// The bytes of a listed blob, from `preferred` or any store whose recorded copy is whole,
    /// read from the record as it stands now.
    pub async fn carried_bytes(&self, blob: &Blob, preferred: &str) -> Result<Bytes> {
        let hash = blob.hash.clone();
        let (record, held) = self
            .db
            .read(move |tx| Ok((rows::find(tx, &hash)?, rows::holders(tx, &hash)?)))
            .await?;
        if record.as_ref().map(|found| found.size_bytes) != Some(blob.size_bytes) {
            return Err(gone(blob));
        }
        let mut stores = self.blobs.attached();
        stores.sort_by_key(|store| store.id() != preferred);
        for store in stores {
            let Some(held) = held.iter().find(|held| held.store_id == store.id()) else {
                continue;
            };
            match self.blobs.answer_of(&store, &blob.hash, &held.object).await {
                Ok(Answer::Holds(size)) if size == blob.size_bytes => {}
                Ok(_) => continue,
                Err(failure) => {
                    tracing::warn!(
                        store = store.kind(),
                        ?failure,
                        "A store did not answer for a copy"
                    );
                    continue;
                }
            }
            match self
                .blobs
                .open_bytes(&store, &blob.hash, &held.object, 0, blob.size_bytes)
                .await
            {
                Ok(stream) => {
                    let stream = if self.faults.fail(FAIL_BLOB_READ_SHORT, None) {
                        store::ended_short(stream, blob.size_bytes)
                    } else {
                        stream
                    };
                    return Ok(Bytes {
                        stream: store::idle_limited(stream, self.blobs.check()),
                        store,
                        object: held.object.clone(),
                    });
                }
                Err(failure) => {
                    tracing::warn!(
                        store = store.kind(),
                        ?failure,
                        "A store did not open a copy"
                    );
                }
            }
        }
        Err(gone(blob))
    }

    pub async fn judge_damaged(&self, bytes: Bytes, blob: &Blob) -> Result<()> {
        let Bytes { store, object, .. } = bytes;
        let _held = self.lock_to_write(&blob.hash).await?;
        if self.blobs.gate.unfinished(&blob.hash) {
            return Ok(());
        }
        let found = match self.reread(&store, &object, blob).await {
            Ok(Some(found)) => found,
            Ok(None) => return Ok(()),
            Err(error) => {
                tracing::warn!(%error, store = store.kind(), "A copy was not read again");
                return Ok(());
            }
        };
        if !self.blobs.is_itself(&store).await {
            return Ok(());
        }
        let (hash, id, kind) = (blob.hash.clone(), store.id().to_string(), store.kind());
        self.write(&Caller::Server, "blob.copy_struck", move |unit| {
            if rows::strike_copy(unit.tx(), &hash, &id, &object, Some(found), &unit.at)? {
                unit.audit(
                    "blob",
                    hash.as_str(),
                    Some(json!({ "store_id": id, "kind": kind })),
                )?;
            }
            Ok(())
        })
        .await?;
        if let Err(failure) = self
            .finish_deletion(&store, &blob.hash, &mut Spent::default())
            .await
        {
            tracing::warn!(?failure, "A struck copy's bytes wait for a later run");
        }
        Ok(())
    }

    // A read that fails, or finds no bytes, is an error, not an answer.
    pub(super) async fn reread(
        &self,
        store: &Store,
        object: &str,
        blob: &Blob,
    ) -> io::Result<Option<u64>> {
        let read = async {
            self.faults.hold(HOLD_BLOB_READ, None).await;
            if self.faults.fail(FAIL_BLOB_READ, None) {
                return Err(io::Error::other("the store failed the read"));
            }
            match store {
                Store::Disk(disk) | Store::Folder(disk) => {
                    let lie = self.blobs.lie_for(store, &blob.hash);
                    match lie {
                        Some(Lie::Lost) => return Err(io::ErrorKind::NotFound.into()),
                        Some(Lie::Unreadable) => return Err(store::unreadable()),
                        Some(Lie::Damaged) | None => {}
                    }
                    let hash = blob.hash.clone();
                    let changed = lie == Some(Lie::Damaged);
                    let found = disk.run(move |disk| disk.rehash(&hash, changed)).await?;
                    match found {
                        Some((size, hash)) if size == blob.size_bytes && hash == blob.hash => {
                            Ok(None)
                        }
                        Some((size, _)) => Ok(Some(size)),
                        None => Err(io::ErrorKind::NotFound.into()),
                    }
                }
                Store::S3(s3) => {
                    let size = match self.blobs.answer_of(store, &blob.hash, object).await {
                        Ok(Answer::Holds(size) | Answer::Foreign(size)) => size,
                        Ok(Answer::Missing) => return Err(io::ErrorKind::NotFound.into()),
                        Ok(Answer::Archived(_)) => {
                            return Err(io::Error::other(
                                "the store answered with no bytes to read",
                            ));
                        }
                        Err(Failed::Late) => return Err(io::ErrorKind::TimedOut.into()),
                        Err(Failed::Io(error)) => return Err(error),
                    };
                    if size != blob.size_bytes {
                        return Ok(Some(size));
                    }
                    let mut bytes = s3.read(object, 0, blob.size_bytes).await?;
                    let mut hasher = Hasher::default();
                    let mut read = 0u64;
                    while let Some(chunk) = bytes.next().await {
                        let chunk = chunk?;
                        read += chunk.len() as u64;
                        hasher.update(&chunk);
                    }
                    if read < blob.size_bytes {
                        return Err(io::ErrorKind::UnexpectedEof.into());
                    }
                    Ok(hasher
                        .matches(&blob.hash, blob.size_bytes)
                        .is_err()
                        .then_some(size))
                }
            }
        };
        let limit = store::stall_limit(store::write_deadline(self.blobs.check(), blob.size_bytes));
        match tokio::time::timeout(limit, read).await {
            Ok(answer) => answer,
            Err(_) => Err(io::Error::new(io::ErrorKind::TimedOut, "no answer in time")),
        }
    }

    pub async fn scratch(&self) -> Result<Scratch> {
        let disk = self.blobs.disk.clone();
        tokio::task::spawn_blocking(move || disk.scratch())
            .await
            .map_err(|_| Refusal::internal("a scratch file was not made"))?
            .map_err(super::no_working_file)
    }

    pub fn scratches(&self) -> impl Fn() -> Result<Scratch> + Send + 'static {
        let disk = self.blobs.disk.clone();
        move || disk.scratch().map_err(super::no_working_file)
    }
}

fn gone(blob: &Blob) -> Refusal {
    Refusal::internal(&format!(
        "no attached store holds a recorded copy of {} whole",
        blob.hash.as_str()
    ))
}
