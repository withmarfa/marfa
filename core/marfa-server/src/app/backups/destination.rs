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
use crate::app::blobs::store::{ByteStream, Store};
use crate::app::blobs::upkeep::object_store_said;
use crate::app::blobs::{self, Attached, Kept, unsettled};
use crate::app::refusal::{Code, Refusal, Result};
use crate::failure::Failure;

const LIST_DEADLINE: Duration = Duration::from_secs(30);
const LOOK_DEADLINE: Duration = Duration::from_secs(5);

#[derive(Clone, Debug)]
pub(super) struct Stored {
    pub(super) size: u64,
    pub(super) tag: Option<String>,
    pub(super) class: Class,
}

pub(in crate::app) fn folder_not_there(folder: &Folder) -> String {
    format!(
        "The backup folder {} is not there, or does not hold this instance's files. Mount the \
         disk it is on, then try again. If that disk was replaced, run `marfa backups folder \
         adopt` to start afresh on the one there now.",
        folder.root().display()
    )
}

fn folder_failed(folder: &Folder, what: &str, why: &str) -> Refusal {
    Refusal::new(
        Code::BlobStoreUnavailable,
        format!(
            "The backup folder {} failed while {what}: {why}",
            folder.root().display()
        ),
    )
}

pub(super) fn folder_withheld(held: Failure) -> Refusal {
    Refusal::new(Code::BlobStoreUnavailable, held.message)
}

pub(super) fn claim_waits(untaken: &std::io::Error) -> String {
    format!(
        "it holds the claim of the adopt that recorded its store, which waits to become its \
         marker: {untaken}"
    )
}

pub(super) struct Got {
    pub(super) size: u64,
    pub(super) tag: Option<String>,
    pub(super) bytes: ByteStream,
}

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
        let held = on_folder(folder, Folder::hold).await;
        self.told("taking the backup folder", held).await.map(Some)
    }

    pub(super) fn required(attached: &Attached) -> Result<Destination> {
        Destination::of(attached).ok_or_else(|| match attached.trouble() {
            Some((_, trouble)) => Refusal::new(Code::BlobStoreUnavailable, trouble),
            None => unsettled(),
        })
    }

    pub(super) fn id(&self) -> String {
        match self {
            Destination::Bucket(bucket) => bucket.id().to_string(),
            Destination::Folder(folder) => folder.files().id().to_string(),
        }
    }

    // What a bucket without the store's marker lists is not what the server kept there.
    pub(super) async fn astray(&self, app: &App) -> bool {
        let Destination::Bucket(s3) = self else {
            return false;
        };
        app.blobs.is_itself(&Store::S3(s3.clone())).await;
        s3.unmarked()
    }

    pub(super) fn kind(&self) -> &'static str {
        match self {
            Destination::Bucket(_) => "bucket",
            Destination::Folder(_) => "folder",
        }
    }

    pub(super) async fn told<T>(&self, what: &str, answer: std::io::Result<T>) -> Result<T> {
        match answer {
            Ok(answer) => Ok(answer),
            Err(error) => Err(self.unreachable(what, &error).await),
        }
    }

    /// The refusal for a store that did not take part, naming no address; the log has the error.
    pub(super) async fn unreachable(&self, what: &str, error: &std::io::Error) -> Refusal {
        tracing::warn!(%error, kind = self.kind(), "The destination did not take part in a backup");
        match self {
            Destination::Bucket(_) => self.failed_while(what, object_store_said(error)).await,
            Destination::Folder(folder) if error.kind() == std::io::ErrorKind::TimedOut => {
                match backup_folder::refused(folder.root()).await {
                    Some(held) => folder_withheld(held),
                    None => folder_failed(folder, what, &error.to_string()),
                }
            }
            Destination::Folder(_) => self.failed_while(what, &error.to_string()).await,
        }
    }

    pub(super) async fn failed_while(&self, what: &str, why: &str) -> Refusal {
        let folder = match self {
            Destination::Bucket(_) => {
                let message = format!("The object store failed while {what}: {why}.");
                return Refusal::new(Code::BlobStoreUnavailable, message);
            }
            Destination::Folder(folder) => folder,
        };
        if let Some(held) = backup_folder::refused(folder.root()).await {
            return folder_withheld(held);
        }
        let look = folder.run(|folder| Ok(folder.disk().reach()));
        match blobs::store::within(LOOK_DEADLINE, look).await {
            Ok(Err(None)) => Refusal::new(Code::BlobStoreUnavailable, folder_not_there(folder)),
            Ok(Err(Some(untaken))) => folder_failed(folder, what, &claim_waits(&untaken)),
            Ok(Ok(())) | Err(_) => folder_failed(folder, what, why),
        }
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
                let instance = instance.to_string();
                let listed =
                    on_folder(folder, move |folder| folder.list_in(area, &instance)).await?;
                Ok(listed
                    .into_iter()
                    .map(|(name, size, stamp)| (name, size, Some(stamp), Class::AtOnce))
                    .collect())
            }
        }
    }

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
    /// answers until it is restored; `None` where it holds none. It waits at most `limit`.
    pub(super) async fn archived(
        &self,
        instance: &str,
        name: &str,
        class: Class,
        limit: Duration,
    ) -> std::io::Result<Option<bool>> {
        match (self, class) {
            (Destination::Bucket(bucket), Class::Tiered) => {
                let key = key_of(Area::Parts, instance, name);
                blobs::store::within(limit, bucket.in_archive_tier(&key)).await
            }
            _ => Ok(Some(class == Class::Archived)),
        }
    }

    pub(super) async fn list_all(&self) -> std::io::Result<Vec<(Vec<String>, u64)>> {
        match self {
            Destination::Bucket(bucket) => {
                blobs::store::within(LIST_DEADLINE, bucket.list_under(FOLDER)).await
            }
            Destination::Folder(folder) => on_folder(folder, Folder::list_all).await,
        }
    }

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
                let (instance, name) = (instance.to_string(), name.to_string());
                on_folder(folder, move |folder| {
                    let opened = folder.open_in(area, &instance, &name)?;
                    Ok(opened.map(|(size, stamp, file)| (size, stamp, folder.disk().file(file))))
                })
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
                let (size, stamp) = blobs::store::within(limit, written.place()).await?;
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
                let name = name.to_string();
                on_folder(folder, move |folder| folder.delete(area, &name)).await
            }
        }
    }
}

/// Runs blocking work on a folder within the time a listing is given.
pub(super) async fn on_folder<T: Send + 'static>(
    folder: &Arc<Folder>,
    work: impl FnOnce(&Folder) -> std::io::Result<T> + Send + 'static,
) -> std::io::Result<T> {
    blobs::store::within(LIST_DEADLINE, folder.run(work)).await
}

fn key_of(area: Area, instance: &str, name: &str) -> String {
    format!("{}/{instance}/{name}", area.name())
}
