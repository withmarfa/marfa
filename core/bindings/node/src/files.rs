use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use napi::bindgen_prelude::*;
use napi_derive::napi;

use crate::{
    MarfaCore, QueuedWrite, Stop, Tier, count, failure, flag_of, queued, record, rethrown,
};

/// How the cache of fetched files chooses its budget.
#[napi(string_enum = "snake_case")]
pub enum FileBudgetKind {
    /// The larger of 2 GiB and a tenth of the volume, held to what leaves a twentieth of the volume free and never below 256 MiB.
    Default,
    /// `bytes` bytes.
    Bytes,
    /// No budget: every file fetched stays.
    KeepAll,
}

#[napi(object)]
pub struct FileBudget {
    pub kind: FileBudgetKind,
    /// The byte count, for `bytes` alone: a whole number from zero to `Number.MAX_SAFE_INTEGER`.
    pub bytes: Option<f64>,
}

/// The cache of fetched files as the state report gives it.
#[napi(object)]
pub struct FileCache {
    /// What was chosen.
    pub setting: FileBudget,
    /// The budget in force, in bytes; null while every file fetched is kept.
    pub budget: Option<i64>,
    /// The bytes of the files kept now; null where the cache could not be read.
    pub held: Option<i64>,
    /// Why `held` is unknown; absent when it is known.
    pub held_unreadable: Option<String>,
    /// The bytes `removeFetchedFiles` would take now; absent where the cache or the queue could not be read.
    pub removable: Option<i64>,
    /// The default budget is 2 GiB because the disk could not be read.
    pub volume_unreadable: bool,
    /// Why the files fetched last could not be kept out of backups; absent once a fetched file is marked.
    pub backup_mark_failure: Option<String>,
    /// The files attached to items the copy holds, which stay on the device outside the budget; absent from the start of a hydration until one completes, for a folder's copy, and where the cache could not be read.
    pub attachments: Option<Attachments>,
}

/// Why an attachment's bytes are not held.
#[napi(string_enum = "snake_case")]
pub enum NotHeldReason {
    /// No fetch of them has been asked for since they became an attachment.
    NotFetched,
    /// The volume had no room for them, or for an attachment before them in the same fetch.
    NoRoom,
    /// The server, or the link it gave, could not be reached, or the link stopped sending part way.
    Unreachable,
    /// The server asked for a wait longer than a fetch of attachments makes, before them or an attachment before them in the same fetch.
    RateLimited,
    /// The server holds no bytes by that hash.
    Absent,
    /// The fetch failed otherwise.
    Failed,
    /// The edge is held but its file item is not.
    NotInCopy,
}

/// The attachments not held for one reason.
#[napi(object)]
pub struct NotHeld {
    pub reason: NotHeldReason,
    pub attachments: i64,
    /// The bytes they state, counted once for files that share them.
    pub bytes: i64,
    /// How many of them state no size, so add nothing to `bytes`.
    pub unstated: i64,
}

/// The files attached to items the copy holds.
#[napi(object)]
pub struct Attachments {
    /// The file items whose bytes the cache holds whole.
    pub held: i64,
    /// Their bytes, counted once for files that share them.
    pub held_bytes: i64,
    /// The bytes of partial files of attachments.
    pub partial_bytes: i64,
    /// The attachments whose bytes the cache does not hold whole.
    pub not_held: i64,
    /// The bytes they state, counted once for files that share them.
    pub not_held_bytes: i64,
    pub not_held_by_reason: Vec<NotHeld>,
}

/// What a fetch of the attachments did.
#[napi(object)]
pub struct KeptFetch {
    /// The files whose bytes it fetched, counted once for files that share them.
    pub fetched: i64,
    pub fetched_bytes: i64,
    /// The attachments after it, as the state report gives them.
    pub attachments: Option<Attachments>,
}

/// How a file is attached.
/// Every field has a default: the MIME type from the file's extension, the title from its name, the type from the MIME type.
#[napi(object)]
#[derive(Default)]
pub struct Attachment {
    pub mime_type: Option<String>,
    pub title: Option<String>,
    #[napi(js_name = "type")]
    pub r#type: Option<String>,
    pub tier: Option<Tier>,
}

/// The three writes an attachment is, in the order they go out, and the text that embeds the file in the item's body.
#[napi(object)]
pub struct Attached {
    pub upload: QueuedWrite,
    pub item: QueuedWrite,
    pub edge: QueuedWrite,
    /// `![[title]]`; absent where the file's title cannot name it alone among the item's attachments.
    pub embed: Option<String>,
}

impl From<marfa_core::FileBudget> for FileBudget {
    fn from(budget: marfa_core::FileBudget) -> Self {
        match budget {
            marfa_core::FileBudget::Default => FileBudget {
                kind: FileBudgetKind::Default,
                bytes: None,
            },
            marfa_core::FileBudget::Bytes(bytes) => FileBudget {
                kind: FileBudgetKind::Bytes,
                bytes: Some(count(bytes) as f64),
            },
            marfa_core::FileBudget::KeepAll => FileBudget {
                kind: FileBudgetKind::KeepAll,
                bytes: None,
            },
        }
    }
}

impl From<marfa_core::FileCache> for FileCache {
    fn from(cache: marfa_core::FileCache) -> Self {
        FileCache {
            setting: cache.setting.into(),
            budget: cache.budget.map(count),
            held: cache.held.map(count),
            held_unreadable: cache.held_unreadable,
            removable: cache.removable.map(count),
            volume_unreadable: cache.volume_unreadable,
            backup_mark_failure: cache.backup_mark_failure,
            attachments: cache.attachments.map(Into::into),
        }
    }
}

impl From<marfa_core::NotHeldReason> for NotHeldReason {
    fn from(reason: marfa_core::NotHeldReason) -> Self {
        use marfa_core::NotHeldReason as Why;
        match reason {
            Why::NotFetched => NotHeldReason::NotFetched,
            Why::NoRoom => NotHeldReason::NoRoom,
            Why::Unreachable => NotHeldReason::Unreachable,
            Why::RateLimited => NotHeldReason::RateLimited,
            Why::Absent => NotHeldReason::Absent,
            Why::Failed => NotHeldReason::Failed,
            Why::NotInCopy => NotHeldReason::NotInCopy,
        }
    }
}

impl From<marfa_core::Attachments> for Attachments {
    fn from(found: marfa_core::Attachments) -> Self {
        Attachments {
            held: count(found.held),
            held_bytes: count(found.held_bytes),
            partial_bytes: count(found.partial_bytes),
            not_held: count(found.not_held),
            not_held_bytes: count(found.not_held_bytes),
            not_held_by_reason: found
                .not_held_by_reason
                .into_iter()
                .map(|group| NotHeld {
                    reason: group.reason.into(),
                    attachments: count(group.attachments),
                    bytes: count(group.bytes),
                    unstated: count(group.unstated),
                })
                .collect(),
        }
    }
}

/// The largest whole number a JavaScript number holds exactly.
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

impl TryFrom<FileBudget> for marfa_core::FileBudget {
    type Error = marfa_core::CoreError;

    /// Checked as a JavaScript number, before any conversion: napi's integer conversion truncates a fraction and reads NaN and infinity as zero.
    fn try_from(budget: FileBudget) -> std::result::Result<Self, Self::Error> {
        match (budget.kind, budget.bytes) {
            (FileBudgetKind::Default, None) => Ok(marfa_core::FileBudget::Default),
            (FileBudgetKind::KeepAll, None) => Ok(marfa_core::FileBudget::KeepAll),
            (FileBudgetKind::Bytes, Some(bytes))
                if bytes.fract() == 0.0 && (0.0..=MAX_SAFE_INTEGER).contains(&bytes) =>
            {
                Ok(marfa_core::FileBudget::Bytes(bytes as u64))
            }
            _ => Err(marfa_core::CoreError::Invalid(
                "a file budget is `default` or `keep_all` with no bytes, or `bytes` with a whole count from 0 to Number.MAX_SAFE_INTEGER".to_string(),
            )),
        }
    }
}

/// An item's thumbnail: the image's type and its bytes.
#[napi(object)]
pub struct Thumbnail {
    pub mime_type: String,
    pub bytes: Buffer,
}

pub struct FetchKept {
    core: Arc<marfa_core::Core>,
    stop: Arc<AtomicBool>,
    failed: Option<marfa_core::CoreError>,
}

#[napi]
impl Task for FetchKept {
    type Output = marfa_core::KeptFetch;
    type JsValue = KeptFetch;

    fn reject(&mut self, env: Env, error: Error) -> Result<Self::JsValue> {
        Err(rethrown(env, self.failed.take(), error))
    }

    fn compute(&mut self) -> Result<Self::Output> {
        self.core
            .fetch_kept_until(&self.stop)
            .map_err(|error| record(&mut self.failed, error))
    }

    fn resolve(&mut self, _: Env, fetched: Self::Output) -> Result<Self::JsValue> {
        Ok(KeptFetch {
            fetched: count(fetched.fetched),
            fetched_bytes: count(fetched.fetched_bytes),
            attachments: fetched.attachments.map(Into::into),
        })
    }
}

pub struct PutBlob {
    core: Arc<marfa_core::Core>,
    path: String,
    mime_type: Option<String>,
    failed: Option<marfa_core::CoreError>,
}

#[napi]
impl Task for PutBlob {
    type Output = marfa_core::QueuedWrite;
    type JsValue = QueuedWrite;

    fn reject(&mut self, env: Env, error: Error) -> Result<Self::JsValue> {
        Err(rethrown(env, self.failed.take(), error))
    }

    fn compute(&mut self) -> Result<Self::Output> {
        self.core
            .put_blob(std::path::Path::new(&self.path), self.mime_type.as_deref())
            .map_err(|error| record(&mut self.failed, error))
    }

    fn resolve(&mut self, env: Env, write: Self::Output) -> Result<Self::JsValue> {
        queued(env, write)
    }
}

pub struct Attach {
    core: Arc<marfa_core::Core>,
    id: String,
    path: String,
    attachment: marfa_core::Attachment,
    failed: Option<marfa_core::CoreError>,
}

#[napi]
impl Task for Attach {
    type Output = marfa_core::Attached;
    type JsValue = Attached;

    fn reject(&mut self, env: Env, error: Error) -> Result<Self::JsValue> {
        Err(rethrown(env, self.failed.take(), error))
    }

    fn compute(&mut self) -> Result<Self::Output> {
        self.core
            .attach(&self.id, std::path::Path::new(&self.path), &self.attachment)
            .map_err(|error| record(&mut self.failed, error))
    }

    fn resolve(&mut self, env: Env, attached: Self::Output) -> Result<Self::JsValue> {
        Ok(Attached {
            upload: queued(env, attached.upload)?,
            item: queued(env, attached.item)?,
            edge: queued(env, attached.edge)?,
            embed: attached.embed,
        })
    }
}

pub struct FetchBlob {
    core: Arc<marfa_core::Core>,
    hash: String,
    failed: Option<marfa_core::CoreError>,
}

#[napi]
impl Task for FetchBlob {
    /// Holds the bytes from every trim until the promise resolves: the JavaScript thread may be busy long after the work is done.
    type Output = marfa_core::BlobPath;
    type JsValue = String;

    fn reject(&mut self, env: Env, error: Error) -> Result<Self::JsValue> {
        Err(rethrown(env, self.failed.take(), error))
    }

    fn compute(&mut self) -> Result<Self::Output> {
        self.core
            .blob(&self.hash)
            .map_err(|error| record(&mut self.failed, error))
    }

    fn resolve(&mut self, _: Env, held: Self::Output) -> Result<Self::JsValue> {
        Ok(held.path().to_string_lossy().into_owned())
    }
}

#[napi]
impl MarfaCore {
    /// Holds a file's bytes beside the working copy and queues their upload.
    #[napi(ts_return_type = "Promise<QueuedWrite>")]
    pub fn put_blob(&self, path: String, mime_type: Option<String>) -> AsyncTask<PutBlob> {
        AsyncTask::new(PutBlob {
            core: Arc::clone(&self.inner),
            failed: None,
            path,
            mime_type,
        })
    }

    /// Attaches a file to an item: its upload, a file item naming the bytes, and an `attached-to` edge, three queued writes.
    #[napi(ts_return_type = "Promise<Attached>")]
    pub fn attach(
        &self,
        id: String,
        path: String,
        attachment: Option<Attachment>,
    ) -> AsyncTask<Attach> {
        let attachment = attachment.unwrap_or_default();
        AsyncTask::new(Attach {
            core: Arc::clone(&self.inner),
            failed: None,
            id,
            path,
            attachment: marfa_core::Attachment {
                mime_type: attachment.mime_type,
                title: attachment.title,
                r#type: attachment.r#type,
                tier: attachment.tier.map(Into::into),
            },
        })
    }

    /// Where a blob's bytes are held, fetching them first where this store does not hold them yet.
    /// Refused `bytes_absent` where they can be neither read nor fetched. No trim in this process takes the bytes before the promise resolves; after that a trim may, so open the path at once.
    #[napi(ts_return_type = "Promise<string>")]
    pub fn blob(&self, hash: String) -> AsyncTask<FetchBlob> {
        AsyncTask::new(FetchBlob {
            core: Arc::clone(&self.inner),
            failed: None,
            hash,
        })
    }

    /// The cache of fetched files: its setting, the budget in force and the bytes held.
    #[napi]
    pub fn file_cache(&self, env: Env) -> Result<FileCache> {
        self.inner
            .file_cache()
            .map(Into::into)
            .map_err(|error| failure(env, error))
    }

    /// Chooses the cache's budget, trims to it at once and answers the bytes the trim took.
    /// Refused `invalid` for a budget that is not one, keeping the setting, and refused to a reading handle.
    #[napi]
    pub fn set_file_budget(&self, env: Env, budget: FileBudget) -> Result<i64> {
        marfa_core::FileBudget::try_from(budget)
            .and_then(|budget| self.inner.set_file_budget(budget))
            .map(count)
            .map_err(|error| failure(env, error))
    }

    /// Trims the cache to its budget now and answers the bytes it took.
    /// Refused to a reading handle.
    #[napi]
    pub fn trim_files(&self, env: Env) -> Result<i64> {
        self.inner
            .trim_files()
            .map(count)
            .map_err(|error| failure(env, error))
    }

    /// Removes every file the cache holds that can be fetched again and answers the bytes it took, leaving the budget as it was.
    /// Keeps the files of attachments and reads in progress, the files that queued writes upload or name, and the part of a file a fetch is writing. Takes nothing and fails where the cache, the queue or the attachments cannot be read; refused to a reading handle.
    #[napi]
    pub fn remove_fetched_files(&self, env: Env) -> Result<i64> {
        self.inner
            .remove_fetched_files()
            .map(count)
            .map_err(|error| failure(env, error))
    }

    /// Fetches the bytes of every file attached to an item the copy holds that the cache does not hold whole, smallest first, and answers what it fetched and the attachments after it, resuming the part of one an earlier fetch left.
    /// Waits out a server that asks for a wait of a minute or less, and stops at the first the disk has no room for, once the server cannot be reached, or once it asks for a longer wait. Refused to a reading handle and for a folder's copy.
    #[napi]
    pub fn fetch_kept(&self, stop: Option<&Stop>) -> AsyncTask<FetchKept> {
        AsyncTask::new(FetchKept {
            core: Arc::clone(&self.inner),
            failed: None,
            stop: flag_of(stop),
        })
    }

    /// Whether a blob's bytes are held beside the store, with no request.
    #[napi]
    pub fn blob_held(&self, env: Env, hash: String) -> Result<bool> {
        self.inner
            .blob_held(&hash)
            .map_err(|error| failure(env, error))
    }

    /// The thumbnail an item carries, from the copy with no request; null where its type declares none or it carries none.
    /// An item the copy does not hold throws `not_found` naming `not_held`, and a held value that is not a thumbnail throws `decoding` naming the item.
    #[napi]
    pub fn thumbnail(&self, env: Env, id: String) -> Result<Option<Thumbnail>> {
        Ok(self
            .inner
            .thumbnail(&id)
            .map_err(|error| failure(env, error))?
            .map(|thumbnail| Thumbnail {
                mime_type: thumbnail.mime_type,
                bytes: thumbnail.bytes.into(),
            }))
    }
}
