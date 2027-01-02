//! The object store: one object per write of a blob, under `<prefix>/blobs/<hex>/<write>`, a
//! marker object at `<prefix>/blobs/.marfa-store` that holds the store's id, and whole objects
//! such as backups elsewhere under `<prefix>`.

use std::future::Future;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use bytes::Bytes;
use futures_util::stream::BoxStream;
use futures_util::{StreamExt, TryStreamExt};
use object_store::aws::{AmazonS3, AmazonS3Builder};
use object_store::client::{HttpError, HttpErrorKind};
use object_store::list::{PaginatedListOptions, PaginatedListStore};
use object_store::path::Path;
use object_store::signer::Signer;
use object_store::{
    Attribute, Attributes, BackoffConfig, GetOptions, GetRange, MultipartUpload, ObjectStore,
    ObjectStoreExt, PutMultipartOptions, PutOptions, PutPayload, RetryConfig, RetryError,
};
use tokio::task::JoinSet;
use tokio::time::Instant;
use uuid::Uuid;

use super::hash::Hash;
use super::storage_class::{Class, Classed, Classes, InArchiveTier, Restored};
use super::store::Answer;
use crate::app::faults::Faults;
use crate::app::outbound::store::{self as outbound, Guarded, METADATA_ENDPOINT, Refused};
use crate::settings::Snapshot;
use crate::settings::registry::{
    ALLOW_PRIVATE_ADDRESSES, OBJECT_STORE_ACCESS_KEY_ID, OBJECT_STORE_BUCKET,
    OBJECT_STORE_ENDPOINT, OBJECT_STORE_PATH_STYLE, OBJECT_STORE_PREFIX, OBJECT_STORE_REGION,
    OBJECT_STORE_SECRET_ACCESS_KEY,
};
use crate::settings::sealed::Secret;

/// The object store the settings name; its endpoint and secret are never logged.
#[derive(Clone, PartialEq, Eq)]
pub struct ObjectStoreSettings {
    pub bucket: String,
    pub region: String,
    pub endpoint: Option<String>,
    pub access_key_id: Option<String>,
    pub secret_access_key: Option<Secret>,
    pub path_style: bool,
    pub prefix: String,
    pub private_allowed: bool,
}

impl std::fmt::Debug for ObjectStoreSettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.locator())
    }
}

impl ObjectStoreSettings {
    pub fn locator(&self) -> String {
        format!("s3://{}/{}", self.bucket, self.prefix)
    }

    pub fn unaddressable(&self) -> Option<Unaddressable> {
        match (&self.endpoint, self.path_style) {
            (Some(endpoint), false) => virtual_host(&self.bucket, endpoint).err(),
            _ => None,
        }
    }

    pub fn of(settings: &Snapshot) -> Result<Option<ObjectStoreSettings>, Vec<&'static str>> {
        let unreadable = settings.unreadable();
        let bucket = settings.get(OBJECT_STORE_BUCKET);
        if bucket.is_some() || unreadable.contains(&OBJECT_STORE_BUCKET.entry.key) {
            let keys: Vec<&'static str> = [
                OBJECT_STORE_BUCKET.entry.key,
                OBJECT_STORE_REGION.entry.key,
                OBJECT_STORE_ENDPOINT.entry.key,
                OBJECT_STORE_PATH_STYLE.entry.key,
                OBJECT_STORE_PREFIX.entry.key,
                OBJECT_STORE_ACCESS_KEY_ID.entry.key,
                OBJECT_STORE_SECRET_ACCESS_KEY.entry.key,
            ]
            .into_iter()
            .filter(|key| unreadable.contains(key))
            .collect();
            if !keys.is_empty() {
                return Err(keys);
            }
        }
        let Some(bucket) = bucket else {
            return Ok(None);
        };
        let endpoint = settings.get(OBJECT_STORE_ENDPOINT);
        Ok(Some(ObjectStoreSettings {
            bucket,
            region: settings
                .get(OBJECT_STORE_REGION)
                .unwrap_or_else(|| "us-east-1".to_string()),
            path_style: endpoint.is_none() || settings.get(OBJECT_STORE_PATH_STYLE),
            endpoint,
            access_key_id: settings.get(OBJECT_STORE_ACCESS_KEY_ID),
            secret_access_key: settings.get(OBJECT_STORE_SECRET_ACCESS_KEY),
            prefix: settings
                .get(OBJECT_STORE_PREFIX)
                .unwrap_or_else(|| "marfa".to_string()),
            private_allowed: settings.get(ALLOW_PRIVATE_ADDRESSES),
        }))
    }
}

const PART: usize = 8 * 1024 * 1024;
const PARTS_IN_FLIGHT: usize = 2;
const ABORT_DEADLINE: Duration = Duration::from_secs(15);
const MARKER: &str = ".marfa-store";
pub const BLOBS: &str = "blobs";

fn blob_path(prefix: &str, object: &str) -> Path {
    Path::from(format!("{prefix}/{BLOBS}/{object}"))
}

pub fn blob_key(locator: &str, object: &str) -> Option<(String, String)> {
    let (bucket, prefix) = locator.strip_prefix("s3://")?.split_once('/')?;
    Some((bucket.to_string(), blob_path(prefix, object).to_string()))
}
const WRITER: &str = "marfa-store";

#[derive(Debug)]
pub struct S3 {
    id: String,
    locator: String,
    prefix: String,
    client: AmazonS3,
    guarded: Arc<Guarded>,
    unmarked: AtomicBool,
}

fn etag(raw: &str) -> String {
    raw.trim_start_matches("W/").trim_matches('"').to_string()
}

fn failed(error: object_store::Error) -> io::Error {
    io::Error::from(error)
}

fn is_missing(error: &object_store::Error) -> bool {
    matches!(error, object_store::Error::NotFound { .. })
}

fn is_silent(error: &object_store::Error) -> bool {
    use http::StatusCode;
    std::iter::successors(std::error::Error::source(error), |cause| cause.source()).any(|cause| {
        if let Some(answered) = cause.downcast_ref::<RetryError>() {
            return answered.status().is_some_and(|status| {
                status.is_server_error()
                    || [StatusCode::REQUEST_TIMEOUT, StatusCode::TOO_MANY_REQUESTS]
                        .contains(&status)
            });
        }
        if let Some(http) = cause.downcast_ref::<HttpError>() {
            return matches!(
                http.kind(),
                HttpErrorKind::Connect
                    | HttpErrorKind::Timeout
                    | HttpErrorKind::Request
                    | HttpErrorKind::Interrupted
            );
        }
        // object_store 0.14.3 gives a connection closed before the request was sent as `Unknown`.
        cause
            .downcast_ref::<hyper::Error>()
            .is_some_and(hyper::Error::is_canceled)
    })
}

const OBJECT_CODES: [&str; 1] = ["InvalidObjectState"];

const FORBIDDEN: &str = "non-2xx status code: 403 Forbidden:";

/// Whether the store's answer to a read names the one object, not the store: a `403` whose body's
/// first error code is one of `OBJECT_CODES`. Any other answer, or none, is not.
pub fn names_one_object(error: &io::Error) -> bool {
    let Some(said) = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<object_store::Error>())
        .and_then(std::error::Error::source)
        .map(ToString::to_string)
    else {
        return false;
    };
    said.split_once(FORBIDDEN)
        .and_then(|(_, body)| body.split_once("<Code>"))
        .and_then(|(_, rest)| rest.split_once("</Code>"))
        .is_some_and(|(code, _)| OBJECT_CODES.contains(&code))
}

/// Whether the store answered a read with a refusal of that request, not of the store: a client
/// error other than a timeout or a throttle. It answered, so other objects can still be read.
pub fn refused_one_object(error: &io::Error) -> bool {
    const SAID: &str = "non-2xx status code: ";
    let Some(said) = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<object_store::Error>())
        .and_then(std::error::Error::source)
        .map(ToString::to_string)
    else {
        return false;
    };
    said.split_once(SAID)
        .and_then(|(_, rest)| rest.get(..3))
        .and_then(|status| status.parse::<u16>().ok())
        .is_some_and(|status| (400..500).contains(&status) && ![408, 429].contains(&status))
}

type Checked<'a> = Option<(&'a mut super::store::Hasher, &'a Hash, u64)>;

fn seen(checked: &mut Checked<'_>, chunk: &Bytes) {
    if let Some((hasher, _, _)) = checked {
        hasher.update(chunk);
    }
}

fn verify(checked: &Checked<'_>) -> io::Result<()> {
    match checked {
        Some((hasher, hash, size)) => hasher.matches(hash, *size),
        None => Ok(()),
    }
}

fn stalled() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "the object store stalled")
}

async fn within_deadline<T>(
    deadline: Instant,
    work: impl Future<Output = io::Result<T>>,
) -> io::Result<T> {
    tokio::time::timeout_at(deadline, work)
        .await
        .unwrap_or_else(|_| Err(stalled()))
}

/// Aborts an unfinished multipart upload, within a bound of its own, so its parts are not left
/// in the bucket.
async fn abort(upload: &mut dyn MultipartUpload) {
    match tokio::time::timeout(ABORT_DEADLINE, upload.abort()).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => tracing::warn!(%error, "An unfinished upload was not aborted"),
        Err(_) => tracing::warn!("An unfinished upload's abort did not end in time"),
    }
}

/// A multipart upload's parts: each `PART` bytes but the last, at most `PARTS_IN_FLIGHT` sent
/// at once. The upload stays with the caller, so it can still be aborted.
#[derive(Default)]
struct Parts {
    buffer: Vec<Bytes>,
    buffered: usize,
    tasks: JoinSet<object_store::Result<()>>,
}

impl Parts {
    async fn put(&mut self, upload: &mut dyn MultipartUpload, mut bytes: Bytes) -> io::Result<()> {
        while !bytes.is_empty() {
            let room = PART - self.buffered;
            if bytes.len() < room {
                self.buffered += bytes.len();
                self.buffer.push(bytes);
                return Ok(());
            }
            self.buffer.push(bytes.split_to(room));
            self.send(upload, PARTS_IN_FLIGHT).await?;
        }
        Ok(())
    }

    async fn send(&mut self, upload: &mut dyn MultipartUpload, in_flight: usize) -> io::Result<()> {
        while self.tasks.len() >= in_flight {
            self.next().await?;
        }
        let part = PutPayload::from_iter(std::mem::take(&mut self.buffer));
        self.buffered = 0;
        self.tasks.spawn(upload.put_part(part));
        Ok(())
    }

    async fn next(&mut self) -> io::Result<()> {
        match self.tasks.join_next().await {
            Some(Ok(sent)) => sent.map_err(failed),
            Some(Err(_)) => Err(io::Error::other("a part's upload ended early")),
            None => Ok(()),
        }
    }

    async fn finish(&mut self, upload: &mut dyn MultipartUpload) -> io::Result<()> {
        if !self.buffer.is_empty() {
            self.send(upload, PARTS_IN_FLIGHT).await?;
        }
        while !self.tasks.is_empty() {
            self.next().await?;
        }
        Ok(())
    }
}

#[derive(Debug)]
pub enum Marker {
    Id(String),
    None,
    Silent(io::Error),
    Refused(io::Error),
    Archived,
}

fn attributes(mime_type: &str, hash: &Hash, store_id: &str) -> Attributes {
    let mut attributes = Attributes::new();
    attributes.insert(
        Attribute::Metadata(WRITER.into()),
        store_id.to_string().into(),
    );
    attributes.insert(Attribute::ContentType, mime_type.to_string().into());
    attributes.insert(
        Attribute::ContentDisposition,
        format!("attachment; filename=\"{}\"", hash.hex()).into(),
    );
    attributes
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unaddressable {
    Bucket,
    Address,
    Host,
    Long,
}

impl Unaddressable {
    pub fn key(self) -> &'static str {
        match self {
            Unaddressable::Bucket => OBJECT_STORE_BUCKET.entry.key,
            Unaddressable::Address | Unaddressable::Host | Unaddressable::Long => {
                OBJECT_STORE_ENDPOINT.entry.key
            }
        }
    }

    pub fn reason(self) -> &'static str {
        match self {
            Unaddressable::Bucket => {
                "object_store_path_style is false, so the bucket goes before the host of \
                 object_store_endpoint, and object_store_bucket must then be labels of 1 to 63 \
                 lowercase letters, digits and hyphens, joined by dots, none starting or ending \
                 with a hyphen; set object_store_path_style to true to keep this bucket"
            }
            Unaddressable::Address => {
                "object_store_path_style is false, so the bucket goes before the host of \
                 object_store_endpoint, which must then be a name, not an IP address; set \
                 object_store_path_style to true to reach the store at an address"
            }
            Unaddressable::Host => {
                "object_store_path_style is false, so the bucket goes before the host of \
                 object_store_endpoint, which must then be labels of 1 to 63 characters joined \
                 by dots, with at most one dot at its end"
            }
            Unaddressable::Long => {
                "object_store_path_style is false, so the bucket goes before the host of \
                 object_store_endpoint, and the two together, without a dot at the end, are \
                 longer than the 253 characters a host name may be"
            }
        }
    }
}

const LABEL_LONGEST: usize = 63;
const HOST_LONGEST: usize = 253;

fn is_label(label: &str) -> bool {
    (1..=LABEL_LONGEST).contains(&label.len())
        && label
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && !label.starts_with('-')
        && !label.ends_with('-')
}

/// The endpoint with the bucket before its host. Given a custom endpoint and virtual-host
/// requests, the client takes the endpoint as one that already names the bucket.
pub fn virtual_host(bucket: &str, endpoint: &str) -> Result<String, Unaddressable> {
    if !bucket.split('.').all(is_label) {
        return Err(Unaddressable::Bucket);
    }
    let mut url = url::Url::parse(endpoint).map_err(|_| Unaddressable::Address)?;
    let Some(url::Host::Domain(host)) = url.host() else {
        return Err(Unaddressable::Address);
    };
    let named = format!("{bucket}.{host}");
    // One dot at the end names the root, which a resolver does not count.
    let counted = named.strip_suffix('.').unwrap_or(&named);
    if !counted
        .split('.')
        .all(|label| (1..=LABEL_LONGEST).contains(&label.len()))
    {
        return Err(Unaddressable::Host);
    }
    if counted.len() > HOST_LONGEST {
        return Err(Unaddressable::Long);
    }
    url.set_host(Some(&named))
        .map_err(|_| Unaddressable::Bucket)?;
    Ok(url.as_str().trim_end_matches('/').to_string())
}

impl S3 {
    fn builder(settings: &ObjectStoreSettings) -> io::Result<AmazonS3Builder> {
        let retry = RetryConfig {
            backoff: BackoffConfig::default(),
            max_retries: 2,
            retry_timeout: Duration::from_secs(10),
        };
        let mut builder = AmazonS3Builder::new()
            // object_store 0.14.3 signs the path as written, and SigV4 signs a colon escaped; do not drop the replace.
            .with_bucket_name(settings.bucket.replace(':', "%3A"))
            .with_region(&settings.region)
            .with_retry(retry)
            .with_metadata_endpoint(METADATA_ENDPOINT);
        if let Some(endpoint) = &settings.endpoint {
            builder = builder
                .with_endpoint(if settings.path_style {
                    endpoint.clone()
                } else {
                    virtual_host(&settings.bucket, endpoint)
                        .map_err(|why| io::Error::other(why.reason()))?
                })
                .with_virtual_hosted_style_request(!settings.path_style);
        }
        if let Some(key) = &settings.access_key_id {
            builder = builder.with_access_key_id(key);
        }
        if let Some(secret) = &settings.secret_access_key {
            builder = builder.with_secret_access_key(secret.expose());
        }
        Ok(builder)
    }

    pub fn new(settings: &ObjectStoreSettings, id: String, faults: &Arc<Faults>) -> io::Result<S3> {
        let guarded = Arc::<Guarded>::default();
        let connector = outbound::connector(
            settings.private_allowed,
            settings.endpoint.as_deref(),
            faults,
            &guarded,
        );
        Ok(S3 {
            id,
            locator: settings.locator(),
            prefix: settings.prefix.clone(),
            client: outbound::build(S3::builder(settings)?, Classed(connector)).map_err(failed)?,
            guarded,
            unmarked: AtomicBool::new(false),
        })
    }

    pub fn named(self, id: String) -> S3 {
        S3 { id, ..self }
    }

    pub fn refused(&self) -> Option<Refused> {
        self.guarded.refused()
    }

    pub fn refusal(&self) -> Option<String> {
        self.refused().map(|refused| {
            format!(
                "The object store cannot be used: {}. Until it can, no file is copied there, no \
                 backup is taken and no file is purged.",
                refused.reason()
            )
        })
    }

    // The last answer about the marker: the bucket holds none, or another store's. A request that
    // failed says neither.
    pub fn unmarked(&self) -> bool {
        self.unmarked.load(Ordering::Acquire)
    }

    pub fn unmarked_reason(&self) -> Option<String> {
        self.unmarked().then(|| {
            format!(
                "The object store {} does not hold this store's marker, {}, so it is not the one \
                 the server keeps copies and backups in: it was emptied, or its address reaches \
                 another bucket. Correct the object store settings or put its contents back. If \
                 they are gone, restart the server, which then takes the bucket as a new store \
                 and copies every file to it. Until then no file is copied there and no file is \
                 purged.",
                self.locator,
                self.marker_path()
            )
        })
    }

    pub fn fault(&self) -> Option<String> {
        self.refusal().or_else(|| self.unmarked_reason())
    }

    fn marker_path(&self) -> Path {
        self.blob_path(MARKER)
    }

    pub async fn marker(&self) -> Marker {
        let found = match self.client.get(&self.marker_path()).await {
            Ok(found) => found.bytes().await,
            Err(error) => Err(error),
        };
        match found {
            Ok(text) => match Uuid::parse_str(String::from_utf8_lossy(&text).trim()) {
                Ok(id) => Marker::Id(id.to_string()),
                Err(_) => Marker::Refused(io::Error::other(
                    "the store's marker does not hold a store id",
                )),
            },
            Err(error) if is_missing(&error) => Marker::None,
            Err(error) if is_silent(&error) => Marker::Silent(failed(error)),
            Err(error) => {
                let error = failed(error);
                if names_one_object(&error) {
                    Marker::Archived
                } else {
                    Marker::Refused(error)
                }
            }
        }
    }

    pub fn marker_key(&self) -> String {
        self.marker_path().to_string()
    }

    pub async fn mark(&self) -> io::Result<()> {
        self.client
            .put(
                &self.marker_path(),
                PutPayload::from(self.id.clone().into_bytes()),
            )
            .await
            .map(|_| ())
            .map_err(failed)
    }

    pub async fn is_itself(&self) -> io::Result<()> {
        let marker = self.marker().await;
        if let Marker::Id(_) | Marker::None = &marker {
            let own = matches!(&marker, Marker::Id(id) if *id == self.id);
            self.unmarked.store(!own, Ordering::Release);
        }
        match marker {
            Marker::Id(id) if id == self.id => Ok(()),
            Marker::Id(_) => Err(io::Error::other("the store's marker names another store")),
            Marker::None => Err(io::Error::other("the store holds no marker")),
            Marker::Archived => Err(io::Error::other("the store's marker is archived")),
            Marker::Silent(error) | Marker::Refused(error) => Err(error),
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn locator(&self) -> &str {
        &self.locator
    }

    fn blob_path(&self, object: &str) -> Path {
        blob_path(&self.prefix, object)
    }

    fn path_of(&self, key: &str) -> Path {
        Path::from(format!("{}/{key}", self.prefix))
    }

    /// The name, under the blobs' folder, of a new object for the blob's bytes. No two writes share one,
    /// so a request that lands late can only touch the object it names.
    pub fn new_key(hash: &Hash) -> String {
        format!("{}/{}", hash.hex(), Uuid::now_v7().simple())
    }

    pub async fn size_of(&self, object: &str) -> io::Result<Option<u64>> {
        match self.client.head(&self.blob_path(object)).await {
            Ok(meta) => Ok(Some(meta.size)),
            Err(error) if is_missing(&error) => Ok(None),
            Err(error) => Err(failed(error)),
        }
    }

    pub async fn answer_for(&self, object: &str) -> io::Result<Answer> {
        let options = GetOptions {
            head: true,
            ..GetOptions::default()
        };
        match self.client.get_opts(&self.blob_path(object), options).await {
            Ok(found)
                if found.extensions.get::<InArchiveTier>().is_some()
                    && found.extensions.get::<Restored>().is_none() =>
            {
                Ok(Answer::Archived(found.meta.size))
            }
            Ok(found) => {
                let writer = found.attributes.get(&Attribute::Metadata(WRITER.into()));
                if writer.is_some_and(|writer| writer.as_ref() == self.id) {
                    Ok(Answer::Holds(found.meta.size))
                } else {
                    Ok(Answer::Foreign(found.meta.size))
                }
            }
            Err(error) if is_missing(&error) => Ok(Answer::Missing),
            Err(error) => Err(failed(error)),
        }
    }

    pub async fn objects_of(&self, hash: &Hash) -> io::Result<Vec<(String, u64)>> {
        let root = Path::from(format!("{}/{BLOBS}", self.prefix));
        let under = self.blob_path(hash.hex());
        self.client
            .list(Some(&under))
            .map_ok(move |meta| {
                let name = meta
                    .location
                    .prefix_match(&root)
                    .map(|parts| parts.map(|part| part.as_ref().to_string()))
                    .map(|parts| parts.collect::<Vec<_>>().join("/"))
                    .unwrap_or_default();
                (name, meta.size)
            })
            .try_collect()
            .await
            .map_err(failed)
    }

    pub async fn read(
        &self,
        object: &str,
        first: u64,
        length: u64,
    ) -> io::Result<BoxStream<'static, io::Result<Bytes>>> {
        let options = GetOptions {
            range: Some(GetRange::Bounded(first..first + length)),
            ..GetOptions::default()
        };
        let found = self
            .client
            .get_opts(&self.blob_path(object), options)
            .await
            .map_err(failed)?;
        Ok(found.into_stream().map_err(failed).boxed())
    }

    /// Sends the bytes and keeps them only if they hash to `hash`; a short body is sent
    /// whole, so nothing is placed before it is checked. Fails once it outlasts `limit`.
    pub async fn write(
        &self,
        object: &str,
        hash: &Hash,
        mime_type: &str,
        size: u64,
        bytes: BoxStream<'static, io::Result<Bytes>>,
        limit: Duration,
    ) -> io::Result<()> {
        let deadline = Instant::now() + limit;
        let mut hasher = super::store::Hasher::default();
        let attributes = attributes(mime_type, hash, &self.id);
        let checked = Some((&mut hasher, hash, size));
        self.place(self.blob_path(object), attributes, bytes, deadline, checked)
            .await
            .map(|_| ())
    }

    pub async fn put_whole(
        &self,
        key: &str,
        content_type: &str,
        bytes: BoxStream<'static, io::Result<Bytes>>,
        limit: Duration,
    ) -> io::Result<(u64, Option<String>)> {
        let deadline = Instant::now() + limit;
        let mut attributes = Attributes::new();
        attributes.insert(Attribute::ContentType, content_type.to_string().into());
        attributes.insert(Attribute::Metadata(WRITER.into()), self.id.clone().into());
        self.place(self.path_of(key), attributes, bytes, deadline, None)
            .await
    }

    async fn place(
        &self,
        location: Path,
        attributes: Attributes,
        mut bytes: BoxStream<'static, io::Result<Bytes>>,
        deadline: Instant,
        mut checked: Checked<'_>,
    ) -> io::Result<(u64, Option<String>)> {
        let mut first: Vec<Bytes> = Vec::new();
        let mut held = 0u64;
        let mut ended = false;
        within_deadline(deadline, async {
            while held <= PART as u64 {
                match bytes.next().await {
                    Some(chunk) => {
                        let chunk = chunk?;
                        held += chunk.len() as u64;
                        seen(&mut checked, &chunk);
                        first.push(chunk);
                    }
                    None => {
                        ended = true;
                        break;
                    }
                }
            }
            Ok(())
        })
        .await?;
        if ended {
            verify(&checked)?;
            let options = PutOptions {
                attributes,
                ..PutOptions::default()
            };
            let put = self
                .client
                .put_opts(&location, PutPayload::from_iter(first), options);
            let put = within_deadline(deadline, async { put.await.map_err(failed) }).await?;
            return Ok((held, put.e_tag.as_deref().map(etag)));
        }
        let options = PutMultipartOptions {
            attributes,
            ..PutMultipartOptions::default()
        };
        let begun = self.client.put_multipart_opts(&location, options);
        let mut upload = within_deadline(deadline, async { begun.await.map_err(failed) }).await?;
        let mut parts = Parts::default();
        let sent = within_deadline(deadline, async {
            for chunk in first {
                parts.put(upload.as_mut(), chunk).await?;
            }
            while let Some(chunk) = bytes.next().await {
                let chunk = chunk?;
                held += chunk.len() as u64;
                seen(&mut checked, &chunk);
                parts.put(upload.as_mut(), chunk).await?;
            }
            verify(&checked)?;
            parts.finish(upload.as_mut()).await?;
            upload.complete().await.map_err(failed)
        })
        .await;
        match sent {
            Ok(put) => Ok((held, put.e_tag.as_deref().map(etag))),
            Err(error) => {
                parts.tasks.shutdown().await;
                abort(upload.as_mut()).await;
                Err(error)
            }
        }
    }

    pub async fn list_in(
        &self,
        folder: &str,
    ) -> io::Result<Vec<(String, u64, Option<String>, Class)>> {
        let under = self.path_of(folder);
        let prefix = format!("{under}/");
        let (mut found, mut token) = (Vec::new(), None);
        loop {
            let options = PaginatedListOptions {
                delimiter: Some("/".into()),
                page_token: token.clone(),
                ..PaginatedListOptions::default()
            };
            let page = self
                .client
                .list_paginated(Some(&prefix), options)
                .await
                .map_err(failed)?;
            // Read page by page: merged, the answers would keep only the last page's classes.
            let classes = page.result.extensions.get::<Classes>();
            found.extend(page.result.objects.into_iter().filter_map(|meta| {
                let mut parts = meta.location.prefix_match(&under)?;
                let name = parts.next()?.as_ref().to_string();
                let tag = meta.e_tag.as_deref().map(etag);
                let class = classes.map(|classes| classes.of(&name)).unwrap_or_default();
                parts
                    .next()
                    .is_none()
                    .then_some((name, meta.size, tag, class))
            }));
            // object_store 0.14.3 returns the continuation token as given, and some stores end a listing with an empty one.
            let Some(next) = page.page_token.filter(|next| !next.is_empty()) else {
                return Ok(found);
            };
            if token.as_ref() == Some(&next) {
                return Err(io::Error::other(
                    "the object store gave a listing's continuation token again",
                ));
            }
            token = Some(next);
        }
    }

    pub async fn in_archive_tier(&self, key: &str) -> io::Result<Option<bool>> {
        let options = GetOptions {
            head: true,
            ..GetOptions::default()
        };
        match self.client.get_opts(&self.path_of(key), options).await {
            Ok(found) => Ok(Some(found.extensions.get::<InArchiveTier>().is_some())),
            Err(error) if is_missing(&error) => Ok(None),
            Err(error) => Err(failed(error)),
        }
    }

    pub async fn list_under(&self, folder: &str) -> io::Result<Vec<(Vec<String>, u64)>> {
        let under = self.path_of(folder);
        self.client
            .list(Some(&under))
            .map_ok(|meta| {
                let parts = meta
                    .location
                    .prefix_match(&under)
                    .map(|parts| parts.map(|part| part.as_ref().to_string()).collect())
                    .unwrap_or_default();
                (parts, meta.size)
            })
            .try_collect()
            .await
            .map_err(failed)
    }

    pub async fn get_whole(
        &self,
        key: &str,
    ) -> io::Result<Option<(u64, Option<String>, BoxStream<'static, io::Result<Bytes>>)>> {
        match self.client.get(&self.path_of(key)).await {
            Ok(found) => {
                let size = found.meta.size;
                let tag = found.meta.e_tag.as_deref().map(etag);
                Ok(Some((
                    size,
                    tag,
                    found.into_stream().map_err(failed).boxed(),
                )))
            }
            Err(error) if is_missing(&error) => Ok(None),
            Err(error) => Err(failed(error)),
        }
    }

    pub async fn delete(&self, object: &str) -> io::Result<()> {
        self.remove(&self.blob_path(object)).await
    }

    pub async fn delete_whole(&self, key: &str) -> io::Result<()> {
        self.remove(&self.path_of(key)).await
    }

    async fn remove(&self, location: &Path) -> io::Result<()> {
        match self.client.delete(location).await {
            Ok(()) => Ok(()),
            Err(error) if is_missing(&error) => Ok(()),
            Err(error) => Err(failed(error)),
        }
    }

    pub async fn link(&self, object: &str, ttl: Duration, limit: Duration) -> io::Result<String> {
        let path = self.blob_path(object);
        let signed = self.client.signed_url(http::Method::GET, &path, ttl);
        match tokio::time::timeout(limit, signed).await {
            Ok(signed) => signed.map(|url| url.to_string()).map_err(failed),
            Err(_) => Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "the object store's credentials did not arrive in time",
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::Mutex;

    use async_trait::async_trait;
    use object_store::aws::AwsCredential;
    use object_store::client::{
        HttpClient, HttpConnector, HttpRequest, HttpResponse, HttpResponseBody, HttpService,
    };
    use object_store::{ClientOptions, CredentialProvider};

    use super::*;

    #[derive(Clone, Debug, Default)]
    struct Recorded(Arc<Mutex<Vec<String>>>);

    impl HttpConnector for Recorded {
        fn connect(&self, _options: &ClientOptions) -> object_store::Result<HttpClient> {
            Ok(HttpClient::new(self.clone()))
        }
    }

    #[async_trait]
    impl HttpService for Recorded {
        async fn call(&self, request: HttpRequest) -> Result<HttpResponse, HttpError> {
            self.0.lock().unwrap().push(request.uri().to_string());
            Ok(http::Response::builder()
                .status(http::StatusCode::NOT_FOUND)
                .body(HttpResponseBody::from(String::new()))
                .unwrap())
        }
    }

    fn answered(said: &str) -> io::Error {
        io::Error::other(object_store::Error::Generic {
            store: "S3",
            source: said.to_string().into(),
        })
    }

    #[test]
    fn names_one_object_takes_only_a_403_whose_first_code_is_invalid_object_state() {
        let archived = "Server returned non-2xx status code: 403 Forbidden: <?xml version=\"1.0\" encoding=\"UTF-8\"?><Error><Code>InvalidObjectState</Code><Message>The operation is not valid for the object's storage class</Message></Error>";
        assert!(names_one_object(&answered(archived)));
        assert!(!names_one_object(&answered(
            "Server returned non-2xx status code: 403 Forbidden: the object is in InvalidObjectState"
        )));
        assert!(!names_one_object(&answered(
            "Server returned non-2xx status code: 403 Forbidden: <Error><Code>AccessDenied</Code><Message><Code>InvalidObjectState</Code></Message></Error>"
        )));
        assert!(!names_one_object(&answered(
            "Server returned non-2xx status code: 400 Bad Request: <Error><Code>InvalidObjectState</Code></Error>"
        )));
        assert!(!names_one_object(&io::Error::other(
            "<Code>InvalidObjectState</Code>"
        )));
    }

    #[test]
    fn refused_one_object_takes_a_client_error_that_is_not_a_timeout_or_a_throttle() {
        let said = |status: &str| {
            answered(&format!(
                "Server returned non-2xx status code: {status}: <Error><Code>AccessDenied</Code></Error>"
            ))
        };
        assert!(refused_one_object(&said("403 Forbidden")));
        assert!(refused_one_object(&said("400 Bad Request")));
        assert!(!refused_one_object(&said("429 Too Many Requests")));
        assert!(!refused_one_object(&said("408 Request Timeout")));
        assert!(!refused_one_object(&said("503 Service Unavailable")));
        assert!(!refused_one_object(&io::Error::other("connection reset")));
    }

    fn settings(endpoint: &str, path_style: bool) -> ObjectStoreSettings {
        ObjectStoreSettings {
            bucket: "marfa".to_string(),
            region: "us-east-1".to_string(),
            endpoint: Some(endpoint.to_string()),
            access_key_id: Some("test-key".to_string()),
            secret_access_key: Some(Secret::new("test-secret".to_string())),
            path_style,
            prefix: "files".to_string(),
            private_allowed: false,
        }
    }

    #[tokio::test]
    async fn a_store_on_a_private_address_offers_post_quantum_key_exchange_first() {
        let listener = marfa_tls::testing::Listener::start();
        let settings = ObjectStoreSettings {
            private_allowed: true,
            ..settings(&format!("https://{}", listener.address()), true)
        };
        let s3 = S3::new(&settings, Uuid::now_v7().to_string(), &Arc::default()).unwrap();
        assert!(matches!(s3.marker().await, Marker::Silent(_)));
        listener.offered().assert_post_quantum_first();
    }

    async fn marker_address(settings: &ObjectStoreSettings) -> String {
        let recorded = Recorded::default();
        let client = S3::builder(settings)
            .unwrap()
            .with_http_connector(recorded.clone())
            .build()
            .unwrap();
        let s3 = S3 {
            id: Uuid::now_v7().to_string(),
            locator: settings.locator(),
            prefix: settings.prefix.clone(),
            client,
            guarded: Arc::default(),
            unmarked: AtomicBool::default(),
        };
        assert!(matches!(s3.marker().await, Marker::None));
        let sent = recorded.0.lock().unwrap().clone();
        assert_eq!(sent.len(), 1, "{sent:?}");
        sent[0].clone()
    }

    #[tokio::test]
    async fn a_store_addressed_by_path_names_the_bucket_in_the_path() {
        let sent = marker_address(&settings("https://store.invalid:9000", true)).await;
        assert_eq!(
            sent,
            "https://store.invalid:9000/marfa/files/blobs/.marfa-store"
        );
    }

    #[tokio::test]
    async fn a_store_addressed_by_virtual_host_names_the_bucket_in_the_host() {
        let sent = marker_address(&settings("https://store.invalid:9000", false)).await;
        assert_eq!(
            sent,
            "https://marfa.store.invalid:9000/files/blobs/.marfa-store"
        );
        let sent = marker_address(&settings("http://store.invalid/s3", false)).await;
        assert_eq!(
            sent,
            "http://marfa.store.invalid/s3/files/blobs/.marfa-store"
        );
    }

    #[test]
    fn a_store_addressed_by_virtual_host_at_an_address_is_refused() {
        for endpoint in ["http://203.0.113.7:9000", "http://[2001:db8::7]:9000"] {
            let refused =
                S3::new(&settings(endpoint, false), String::new(), &Arc::default()).unwrap_err();
            assert!(!refused.to_string().contains("203.0.113.7"), "{refused}");
            assert!(!refused.to_string().contains("2001:db8"), "{refused}");
            assert_eq!(
                settings(endpoint, false).unaddressable(),
                Some(Unaddressable::Address)
            );
        }
        assert!(
            S3::new(
                &settings("http://203.0.113.7:9000", true),
                String::new(),
                &Arc::default()
            )
            .is_ok()
        );
        assert_eq!(
            settings("http://203.0.113.7:9000", true).unaddressable(),
            None
        );
    }

    #[test]
    fn only_a_bucket_that_can_be_part_of_a_host_goes_before_it() {
        let host = "https://store.example";
        for bucket in [
            "marfa",
            "my-bucket",
            "my.bucket",
            "a",
            "0x",
            &"b".repeat(63),
        ] {
            assert_eq!(
                virtual_host(bucket, host),
                Ok(format!("https://{bucket}.store.example")),
                "{bucket}"
            );
        }
        for bucket in [
            "tenant:bucket",
            "My_Bucket",
            "Marfa",
            "-marfa",
            "marfa-",
            "my..bucket",
            ".marfa",
            "marfa.",
            "my.-bucket",
            &"b".repeat(64),
        ] {
            assert_eq!(
                virtual_host(bucket, host),
                Err(Unaddressable::Bucket),
                "{bucket}"
            );
        }
        let host = ["a", "b", "c"].map(|letter| letter.repeat(63)).join(".");
        let endpoint = format!("https://{host}.{}", "e".repeat(59));
        assert_eq!(
            virtual_host("d", &endpoint).map(|url| url.len()),
            Ok(8 + 253)
        );
        assert_eq!(virtual_host("dd", &endpoint), Err(Unaddressable::Long));
    }

    #[test]
    fn a_host_is_counted_as_a_resolver_counts_it() {
        let host = ["a", "b", "c"].map(|letter| letter.repeat(63)).join(".");
        let at_limit = format!("{host}.{}", "e".repeat(59));
        assert_eq!(
            virtual_host("d", &format!("https://{at_limit}.")).map(|url| url.len()),
            Ok(8 + 253 + 1),
            "one dot at the end names the root"
        );
        assert_eq!(
            virtual_host("dd", &format!("https://{at_limit}.")),
            Err(Unaddressable::Long)
        );
        let short = format!("{host}.{}", "e".repeat(50));
        for dots in ["..", "...", "........"] {
            assert_eq!(
                virtual_host("d", &format!("https://{short}{dots}")),
                Err(Unaddressable::Host),
                "{dots}"
            );
        }
        for endpoint in [
            "https://s3..store.example",
            "https://.store.example",
            "https://store..example.",
            &format!("https://{}.example", "s".repeat(64)),
        ] {
            assert_eq!(
                virtual_host("marfa", endpoint),
                Err(Unaddressable::Host),
                "{endpoint}"
            );
        }
        assert_eq!(
            virtual_host("marfa", &format!("https://{}.example", "s".repeat(63))),
            Ok(format!("https://marfa.{}.example", "s".repeat(63)))
        );
        assert_eq!(
            virtual_host("marfa", "https://store.example."),
            Ok("https://marfa.store.example.".to_string())
        );
    }

    #[test]
    fn the_endpoint_is_taken_as_the_bare_service_host() {
        assert_eq!(
            virtual_host("s3", "https://s3.store.example"),
            Ok("https://s3.s3.store.example".to_string())
        );
        assert_eq!(
            virtual_host("marfa", "https://marfa.store.example"),
            Ok("https://marfa.marfa.store.example".to_string())
        );
    }

    #[tokio::test]
    async fn a_link_the_store_signs_follows_its_address() {
        let path = S3::new(
            &settings("https://store.invalid:9000", true),
            String::new(),
            &Arc::default(),
        )
        .unwrap();
        let link = url::Url::parse(
            &path
                .link("ab/cd", Duration::from_secs(60), Duration::from_secs(5))
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(link.host_str(), Some("store.invalid"));
        assert!(link.path().starts_with("/marfa/files/"), "{link}");

        let host = S3::new(
            &settings("https://store.invalid:9000", false),
            String::new(),
            &Arc::default(),
        )
        .unwrap();
        let link = url::Url::parse(
            &host
                .link("ab/cd", Duration::from_secs(60), Duration::from_secs(5))
                .await
                .unwrap(),
        )
        .unwrap();
        assert_eq!(link.host_str(), Some("marfa.store.invalid"));
        assert!(link.path().starts_with("/files/"), "{link}");
    }

    async fn hosts_asked() -> (u16, Arc<Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let seen = asked.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut request = vec![0u8; 8192];
                let read = socket.read(&mut request).await.unwrap_or(0);
                let text = String::from_utf8_lossy(&request[..read]).to_string();
                let host = text
                    .lines()
                    .find_map(|line| line.strip_prefix("host: ").or(line.strip_prefix("Host: ")))
                    .unwrap_or_default()
                    .to_string();
                seen.lock().unwrap().push(host);
                let _ = socket
                    .write_all(
                        b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                    )
                    .await;
            }
        });
        (port, asked)
    }

    #[tokio::test]
    async fn a_bucket_host_is_reached_only_where_its_addresses_are_public() {
        let (port, asked) = hosts_asked().await;
        let faults = Arc::new(Faults::default());
        let guarded = settings(&format!("http://store.test:{port}"), false);
        faults
            .set("resolve:marfa.store.test", Some("127.0.0.1"))
            .unwrap();
        let s3 = S3::new(&guarded, String::new(), &faults).unwrap();
        let marker = s3.marker().await;
        assert!(
            matches!(marker, Marker::Silent(_) | Marker::Refused(_)),
            "{marker:?}"
        );
        assert!(asked.lock().unwrap().is_empty());

        faults
            .set("resolve:marfa.store.test", Some("93.184.216.34>127.0.0.1"))
            .unwrap();
        let s3 = S3::new(&guarded, String::new(), &faults).unwrap();
        assert!(matches!(s3.marker().await, Marker::None));
        assert_eq!(*asked.lock().unwrap(), [format!("marfa.store.test:{port}")]);
    }

    #[tokio::test]
    async fn a_store_that_drops_the_connection_or_fails_the_request_is_silent_and_not_refusing() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let answer = |status: &str| format!("HTTP/1.1 {status}\r\ncontent-length: 0\r\n\r\n");
        // The client resumes a body cut short by its etag and range.
        let cut_short = "HTTP/1.1 200 OK\r\netag: \"a\"\r\ncontent-range: bytes 0-35/36\r\ncontent-length: 36\r\n\r\n".to_string();
        let html = "HTTP/1.1 502 Bad Gateway\r\ncontent-type: text/html\r\ncontent-length: 20\r\n\r\n<h1>Bad Gateway</h1>";
        for (said, silent) in [
            (String::new(), true),
            (cut_short, true),
            (html.to_string(), true),
            (answer("500 Internal Server Error"), true),
            (answer("503 Service Unavailable"), true),
            (answer("408 Request Timeout"), true),
            (answer("429 Too Many Requests"), true),
            (answer("400 Bad Request"), false),
            (answer("401 Unauthorized"), false),
            (answer("403 Forbidden"), false),
            (answer("301 Moved Permanently"), false),
            ("SSH-2.0-OpenSSH_9.9\r\n".to_string(), false),
        ] {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let settings = ObjectStoreSettings {
                private_allowed: true,
                ..settings(&format!("http://{}", listener.local_addr().unwrap()), true)
            };
            let bytes = said.clone().into_bytes();
            let store = tokio::spawn(async move {
                while let Ok((mut socket, _)) = listener.accept().await {
                    let _ = socket.read(&mut [0u8; 8192]).await;
                    let _ = socket.write_all(&bytes).await;
                }
            });
            let s3 = S3::new(&settings, String::new(), &Arc::default()).unwrap();
            let marker = s3.marker().await;
            store.abort();
            assert_eq!(
                matches!(marker, Marker::Silent(_)),
                silent,
                "{said:?}: {marker:?}"
            );
            assert_eq!(
                matches!(marker, Marker::Refused(_)),
                !silent,
                "{said:?}: {marker:?}"
            );
        }
    }

    #[tokio::test]
    async fn a_connection_closed_before_the_request_was_sent_is_silent() {
        let (near, _far) = tokio::io::duplex(64);
        let near = hyper_util::rt::TokioIo::new(near);
        let (mut sender, connection) = hyper::client::conn::http1::handshake(near).await.unwrap();
        drop(connection);
        let request = http::Request::new(String::new());
        let closed = sender.send_request(request).await.unwrap_err();
        assert!(is_silent(&object_store::Error::Generic {
            store: "S3",
            source: Box::new(HttpError::new(HttpErrorKind::Unknown, closed)),
        }));
    }

    #[derive(Debug)]
    struct Unanswered;

    impl CredentialProvider for Unanswered {
        type Credential = AwsCredential;

        fn get_credential<'a, 'b>(
            &'a self,
        ) -> Pin<Box<dyn Future<Output = object_store::Result<Arc<AwsCredential>>> + Send + 'b>>
        where
            'a: 'b,
            Self: 'b,
        {
            Box::pin(std::future::pending())
        }
    }

    #[tokio::test]
    async fn a_link_waiting_on_credentials_fails_within_its_limit() {
        let client = AmazonS3Builder::new()
            .with_bucket_name("marfa")
            .with_region("us-east-1")
            .with_credentials(Arc::new(Unanswered))
            .build()
            .unwrap();
        let s3 = S3 {
            id: Uuid::now_v7().to_string(),
            locator: "s3://marfa/marfa".to_string(),
            prefix: "marfa".to_string(),
            client,
            guarded: Arc::default(),
            unmarked: AtomicBool::default(),
        };
        let limit = Duration::from_millis(50);
        let link = s3.link("a/b", Duration::from_secs(60), limit);
        let answer = tokio::time::timeout(limit * 40, link).await;
        assert!(
            matches!(&answer, Ok(Err(error)) if error.kind() == io::ErrorKind::TimedOut),
            "{answer:?}"
        );
    }
}
