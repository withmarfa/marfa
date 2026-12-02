//! Where backups go, and the reads and writes the destination answers.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;

use super::FOLDER;
use super::parts::{self, Manifest};
use crate::app::App;
use crate::app::archive;
use crate::app::blobs::folder::{self as backup_folder, Area, Folder};
use crate::app::blobs::s3::S3;
use crate::app::blobs::storage_class::Class;
use crate::app::blobs::store::ByteStream;
use crate::app::blobs::upkeep::object_store_said;
use crate::app::blobs::{self, Attached, Kept, unsettled};
use crate::app::refusal::{Code, Refusal, Result};

const LIST_DEADLINE: Duration = Duration::from_secs(30);

/// A part as the destination lists it.
#[derive(Clone, Debug)]
pub(super) struct Stored {
    pub(super) size: u64,
    /// The ETag an object store lists it with, or the stamp a backup folder gives it.
    pub(super) tag: Option<String>,
    pub(super) class: Class,
}

pub(super) fn folder_not_there(folder: &Folder) -> String {
    format!(
        "The backup folder {} is not there, or does not hold this instance's files. Mount the \
         disk it is on, then try again. If that disk was replaced, run `marfa backups folder \
         adopt` to start afresh on the one there now.",
        folder.root().display()
    )
}

/// Why a backup folder whose files area holds only an adopt's claim cannot make it the marker.
pub(super) fn claim_waits(untaken: &std::io::Error) -> String {
    format!(
        "it holds the claim of the adopt that recorded its store, which waits to become its \
         marker: {untaken}"
    )
}

/// A file the destination holds, as one read of it answers.
pub(super) struct Got {
    pub(super) size: u64,
    /// The ETag or stamp of the bytes this read answers.
    pub(super) tag: Option<String>,
    pub(super) bytes: ByteStream,
}

/// Where backups go: the object store or the backup folder.
#[derive(Clone)]
pub(crate) enum Destination {
    Bucket(Arc<S3>),
    Folder(Arc<Folder>),
}

impl Destination {
    pub(super) fn of(attached: &Attached) -> Option<Destination> {
        match attached.kept()? {
            Kept::Bucket { s3, .. } => Some(Destination::Bucket(s3)),
            Kept::Folder(folder) => Some(Destination::Folder(folder)),
        }
    }

    /// The backup folder's lock, which a backup keeps until it ends. An object store has none.
    pub(super) async fn lock(&self) -> Result<Option<backup_folder::Lock>> {
        let Destination::Folder(folder) = self else {
            return Ok(None);
        };
        let held = folder.clone();
        blocking(move || held.hold())
            .await
            .map(Some)
            .map_err(|error| self.unreachable("taking the backup folder", &error))
    }

    /// For an attachment of a named store, which is never a missing destination.
    pub(super) fn required(attached: &Attached) -> Result<Destination> {
        Destination::of(attached).ok_or_else(|| match attached.trouble() {
            Some(trouble) => Refusal::new(Code::BlobStoreUnavailable, trouble.to_string()),
            None => unsettled(),
        })
    }

    /// The id of the store the backups' files are held in.
    pub(super) fn id(&self) -> String {
        match self {
            Destination::Bucket(bucket) => bucket.id().to_string(),
            Destination::Folder(folder) => folder.files().id().to_string(),
        }
    }

    pub(super) fn kind(&self) -> &'static str {
        match self {
            Destination::Bucket(_) => "bucket",
            Destination::Folder(_) => "folder",
        }
    }

    /// The refusal for a store that did not take part, naming no address; the log has the error.
    pub(super) fn unreachable(&self, what: &str, error: &std::io::Error) -> Refusal {
        tracing::warn!(%error, kind = self.kind(), "The destination did not take part in a backup");
        let why = match self {
            Destination::Bucket(_) => object_store_said(error).to_string(),
            Destination::Folder(_) => error.to_string(),
        };
        self.failed_while(what, &why)
    }

    /// The same refusal for a reason already worded for the owner.
    pub(super) fn failed_while(&self, what: &str, why: &str) -> Refusal {
        let message = match self {
            Destination::Bucket(_) => format!("The object store failed while {what}: {why}."),
            Destination::Folder(folder) => match folder.files().reach() {
                Ok(()) => format!(
                    "The backup folder {} failed while {what}: {why}",
                    folder.root().display()
                ),
                Err(None) => folder_not_there(folder),
                Err(Some(untaken)) => format!(
                    "The backup folder {} failed while {what}: {}",
                    folder.root().display(),
                    claim_waits(&untaken)
                ),
            },
        };
        Refusal::new(Code::BlobStoreUnavailable, message)
    }

    pub(super) fn not_found(&self, instance: &str, name: &str) -> Refusal {
        let place = match self {
            Destination::Bucket(_) => "The object store",
            Destination::Folder(_) => "The backup folder",
        };
        Refusal::new(
            Code::BackupNotFound,
            format!("{place} holds no backup named {name} from instance {instance}."),
        )
    }

    /// The files directly in `instance`'s folder of `area`, by name, with each one's size, the
    /// ETag an object store or the stamp a backup folder lists it with, and its class.
    async fn listed(
        &self,
        area: Area,
        instance: &str,
    ) -> std::io::Result<Vec<(String, u64, Option<String>, Class)>> {
        match self {
            Destination::Bucket(bucket) => {
                let own = format!("{}/{instance}", area.name());
                blobs::store::within(LIST_DEADLINE, bucket.list_in(&own)).await
            }
            Destination::Folder(folder) => {
                let (folder, instance) = (folder.clone(), instance.to_string());
                let listed = blocking(move || folder.list_in(area, &instance)).await?;
                Ok(listed
                    .into_iter()
                    .map(|(name, size, stamp)| (name, size, Some(stamp), Class::AtOnce))
                    .collect())
            }
        }
    }

    /// The files directly in `instance`'s folder of `area`, by name and size.
    pub(super) async fn list_in(
        &self,
        area: Area,
        instance: &str,
    ) -> std::io::Result<Vec<(String, u64)>> {
        Ok(self
            .listed(area, instance)
            .await?
            .into_iter()
            .map(|(name, size, ..)| (name, size))
            .collect())
    }

    /// The parts in `instance`'s folder of parts, by hash.
    pub(super) async fn parts_in(
        &self,
        instance: &str,
    ) -> std::io::Result<HashMap<String, Stored>> {
        Ok(self
            .listed(Area::Parts, instance)
            .await?
            .into_iter()
            .filter_map(|(name, size, tag, class)| {
                let sha256 = parts::parse(&name)?.to_string();
                Some((sha256, Stored { size, tag, class }))
            })
            .collect())
    }

    /// Whether the store keeps the part `name` of `instance`, listed in `class`, where no read
    /// answers until it is restored; `None` where it holds none. A bucket's listing cannot show
    /// a restore, so a `HEAD` decides for an archived or tiered class. It waits at most `limit`.
    pub(super) async fn archived(
        &self,
        instance: &str,
        name: &str,
        class: Class,
        limit: Duration,
    ) -> std::io::Result<Option<bool>> {
        match (self, class) {
            (Destination::Bucket(bucket), Class::Tiered | Class::Archived) => {
                let key = key_of(Area::Parts, instance, name);
                blobs::store::within(limit, bucket.in_archive_tier(&key)).await
            }
            _ => Ok(Some(class == Class::Archived)),
        }
    }

    /// Every backup in an instance's folder, as its folder and name, and its size.
    pub(super) async fn list_all(&self) -> std::io::Result<Vec<(Vec<String>, u64)>> {
        match self {
            Destination::Bucket(bucket) => {
                blobs::store::within(LIST_DEADLINE, bucket.list_under(FOLDER)).await
            }
            Destination::Folder(folder) => {
                let folder = folder.clone();
                blocking(move || folder.list_all()).await
            }
        }
    }

    /// The file `name` in `instance`'s folder of `area`, with its size and the tag of the bytes
    /// it answers.
    pub(super) async fn get(
        &self,
        area: Area,
        instance: &str,
        name: &str,
        idle: Duration,
    ) -> std::io::Result<Option<Got>> {
        let found = match self {
            Destination::Bucket(bucket) => {
                let key = key_of(area, instance, name);
                blobs::store::within(blobs::store::CHECK_DEADLINE, bucket.get_whole(&key)).await?
            }
            Destination::Folder(folder) => {
                let (folder, instance, name) =
                    (folder.clone(), instance.to_string(), name.to_string());
                blocking(move || folder.open_in(area, &instance, &name))
                    .await?
                    .map(|(size, stamp, file)| {
                        let bytes = blobs::store::file_stream(file, 0, size);
                        (size, Some(stamp), bytes)
                    })
            }
        };
        Ok(found.map(|(size, tag, bytes)| Got {
            size,
            tag,
            bytes: blobs::store::idle_limited(bytes, idle),
        }))
    }

    /// The manifest of backup `name` of `instance`, with its size, or why it does not read.
    pub(super) async fn manifest(
        &self,
        instance: &str,
        name: &str,
        idle: Duration,
    ) -> std::io::Result<Option<(u64, std::result::Result<Manifest, String>)>> {
        let Some(Got {
            size, mut bytes, ..
        }) = self.get(Area::Backups, instance, name, idle).await?
        else {
            return Ok(None);
        };
        if size > archive::LINE_CAP as u64 {
            let why = format!("it is larger than {} bytes", archive::LINE_CAP);
            return Ok(Some((size, Err(why))));
        }
        let mut held = Vec::with_capacity(size as usize);
        while let Some(chunk) = bytes.next().await {
            held.extend_from_slice(&chunk?);
            if held.len() as u64 > size {
                return Ok(Some((size, Err("it grew while it was read".into()))));
            }
        }
        Ok(Some((size, Manifest::read(&held))))
    }

    /// Stores `bytes` as `name` in this instance's folder of `area`, whole or not at all, in place
    /// of what is there. Answers the size and the tag the destination gave it.
    pub(super) async fn put(
        &self,
        app: &App,
        area: Area,
        name: &str,
        size: u64,
        bytes: ByteStream,
    ) -> std::io::Result<(u64, Option<String>)> {
        let limit = blobs::store::write_deadline(app.blobs.check(), size);
        match self {
            Destination::Bucket(bucket) => {
                let key = key_of(area, &app.instance_id, name);
                let kind = match area {
                    Area::Backups => "application/json",
                    Area::Parts => "application/gzip",
                };
                bucket.put_whole(&key, kind, bytes, limit).await
            }
            Destination::Folder(folder) => {
                let written = blobs::store::within(
                    limit,
                    backup_folder::write(
                        folder.clone(),
                        area,
                        name.to_string(),
                        bytes,
                        app.faults.clone(),
                    ),
                )
                .await?;
                let (size, stamp) = written.place().await?;
                Ok((size, Some(stamp)))
            }
        }
    }

    pub(super) async fn delete(&self, area: Area, own: &str, name: &str) -> std::io::Result<()> {
        match self {
            Destination::Bucket(bucket) => {
                let key = key_of(area, own, name);
                blobs::store::within(LIST_DEADLINE, bucket.delete_whole(&key)).await
            }
            Destination::Folder(folder) => {
                let (folder, name) = (folder.clone(), name.to_string());
                blocking(move || folder.delete(area, &name)).await
            }
        }
    }
}

/// Runs blocking work on a folder within the time a listing is given.
pub(super) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> std::io::Result<T> + Send + 'static,
) -> std::io::Result<T> {
    blobs::store::within(LIST_DEADLINE, async move {
        tokio::task::spawn_blocking(work)
            .await
            .map_err(std::io::Error::other)?
    })
    .await
}

fn key_of(area: Area, instance: &str, name: &str) -> String {
    format!("{}/{instance}/{name}", area.name())
}
