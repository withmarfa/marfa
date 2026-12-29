use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use axum::body::{Body, Bytes, HttpBody};
use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::Response;
use futures_util::StreamExt;
use http_body::{Frame, SizeHint};
use http_body_util::BodyExt;
use serde_json::{Map, Value, json};
use tokio::sync::mpsc;

use super::answer::{Answer, Stopped, json_answer, refusal_answer};
use super::body::{JsonBody, linger};
use super::query;
use super::trash::{limit_of, named_in};
use crate::app::App;
use crate::app::access::{Caller, Permission};
use crate::app::blobs::fetch::{self, Failed, Reason};
use crate::app::blobs::range::{self, Slice};
use crate::app::blobs::{Blob, ByteStream, DEFAULT_TYPE, Found, Hash, Intake, link};
use crate::app::refusal::{Code, Refusal};
use crate::app::types::missing_field;

const QUEUED: usize = 2;
const ORPHANS_PAGE: i64 = 50;
pub(super) const SANDBOX: &str = "sandbox; default-src 'none'";

pub fn is_upload(request: &Request) -> bool {
    request.method() == axum::http::Method::POST && request.uri().path() == "/blobs"
}

fn media_type(headers: &HeaderMap) -> Result<String, Refusal> {
    let sent = headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split([';', ',']).next())
        .map_or("", str::trim);
    if sent.eq_ignore_ascii_case("multipart/form-data") {
        return Err(Refusal::validation(
            "Send the raw bytes as the body; multipart/form-data is not taken.",
        )
        .with_detail("field", "content-type"));
    }
    Ok(if sent.is_empty() { DEFAULT_TYPE } else { sent }.to_string())
}

fn declared_length(headers: &HeaderMap) -> Option<u64> {
    headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse().ok())
}

pub async fn upload(State(app): State<Arc<App>>, caller: Caller, request: Request) -> Answer {
    app.check_upload(&caller).await?;
    query::only(request.uri(), &[])?;
    let (parts, mut body) = request.into_parts();
    let mime_type = media_type(&parts.headers)?;
    let declared = declared_length(&parts.headers);
    if body.is_end_stream() || declared == Some(0) {
        return Err(empty().into());
    }
    let mut intake = app.begin_upload(declared, mime_type).await?;
    let idle = app.upload_idle();
    if let Err(stopped) = received(&mut body, &mut intake, idle).await {
        intake.discard().await;
        if matches!(&stopped, Stopped::Refused(refusal) if refusal.code != Code::RequestTimeout) {
            linger(&mut body, idle).await;
        }
        return Err(stopped);
    }
    let blob = app.finish_upload(&caller, intake).await?;
    Ok(json_answer(StatusCode::CREATED, &stored(&blob)))
}

fn stored(blob: &Blob) -> Value {
    json!({
        "hash": blob.hash.as_str(),
        "mime_type": blob.mime_type,
        "size_bytes": blob.size_bytes,
    })
}

fn address_in(body: &Map<String, Value>) -> Result<&str, Refusal> {
    body.get("url")
        .ok_or_else(|| missing_field("url"))?
        .as_str()
        .ok_or_else(|| Refusal::validation("url must be a string.").with_detail("field", "url"))
}

fn not_fetched(reason: &Reason) -> Refusal {
    let refused = |code| Refusal::new(code, reason.message());
    let unfetched = || refused(Code::FileNotFetched).with_detail("reason", reason.word());
    match reason {
        Reason::BadUrl | Reason::LongUrl => {
            refused(Code::ValidationError).with_detail("field", "url")
        }
        Reason::RateLimited(seconds) => {
            refused(Code::RateLimited).with_detail("retry_after_seconds", *seconds)
        }
        Reason::Status(status) => unfetched().with_detail("status", *status),
        _ => unfetched(),
    }
}

pub async fn upload_from_address(
    State(app): State<Arc<App>>,
    caller: Caller,
    uri: Uri,
    body: JsonBody,
) -> Answer {
    app.check_upload(&caller).await?;
    query::only(&uri, &[])?;
    let body = body.object(&["url"]).await?;
    let fetched = fetch::file(&app, &caller, address_in(&body)?, None)
        .await
        .map_err(|failed| match failed {
            Failed::Not(reason) => not_fetched(&reason),
            Failed::Refused(refusal) => refusal,
        })?;
    let mut answer = stored(&fetched.blob);
    if let Some(name) = fetched.file_name {
        answer["filename"] = name.into();
    }
    Ok(json_answer(StatusCode::CREATED, &answer))
}

async fn received(body: &mut Body, intake: &mut Intake, idle: Duration) -> Result<(), Stopped> {
    loop {
        match tokio::time::timeout(idle, body.frame()).await {
            Err(_) => {
                return Err(Refusal::new(
                    Code::RequestTimeout,
                    "The body stopped arriving; the upload was ended.",
                )
                .into());
            }
            Ok(None) => return Ok(()),
            Ok(Some(Err(_))) => return Err(Stopped::ClientClosed),
            Ok(Some(Ok(frame))) => {
                if let Ok(data) = frame.into_data() {
                    intake.push(data).await?;
                }
            }
        }
    }
}

fn empty() -> Refusal {
    Refusal::validation("The body is empty; send the bytes to keep.").with_detail("field", "body")
}

pub(super) fn header_of(value: &str) -> HeaderValue {
    HeaderValue::from_str(value).unwrap_or_else(|_| HeaderValue::from_static(DEFAULT_TYPE))
}

struct Reading {
    chunks: mpsc::Receiver<std::io::Result<Bytes>>,
    length: u64,
}

impl HttpBody for Reading {
    type Data = Bytes;
    type Error = std::io::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        context: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, std::io::Error>>> {
        self.chunks
            .poll_recv(context)
            .map(|next| next.map(|chunk| chunk.map(Frame::data)))
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(self.length)
    }
}

pub(super) fn stream(mut bytes: ByteStream, length: u64, idle: Duration) -> Body {
    let (send, chunks) = mpsc::channel(QUEUED);
    tokio::spawn(async move {
        let mut left = length;
        while left > 0 {
            let chunk = match tokio::time::timeout(idle, bytes.next()).await {
                Ok(Some(Ok(chunk))) if chunk.is_empty() => continue,
                Ok(Some(Ok(mut chunk))) => {
                    chunk.truncate(usize::try_from(left).unwrap_or(usize::MAX));
                    Ok(chunk)
                }
                Ok(Some(Err(error))) => Err(error),
                Ok(None) => Err(std::io::ErrorKind::UnexpectedEof.into()),
                Err(_) => Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "the store stopped sending",
                )),
            };
            let count = chunk.as_ref().map_or(0, |bytes| bytes.len() as u64);
            let failed = chunk.is_err();
            if send.send(chunk).await.is_err() || failed {
                return;
            }
            left -= count;
        }
    });
    Body::new(Reading { chunks, length })
}

fn unsatisfiable(size: u64) -> Response {
    let refusal = Refusal::new(
        Code::RangeNotSatisfiable,
        "The range starts past the end of the blob or ends before it starts.",
    )
    .with_detail("size_bytes", size);
    let mut response = refusal_answer(&refusal);
    response
        .headers_mut()
        .insert(header::CONTENT_RANGE, header_of(&format!("bytes */{size}")));
    response
}

async fn serve(app: &App, found: Found, range: Option<&str>, head: bool) -> Answer {
    let size = found.blob.size_bytes;
    let slice = range::of(range, size);
    if slice == Slice::Unsatisfiable {
        return Ok(unsatisfiable(size));
    }
    let (status, first, length) = match slice {
        Slice::Part { first, last } => (StatusCode::PARTIAL_CONTENT, first, last - first + 1),
        _ => (StatusCode::OK, 0, size),
    };
    let body = if head {
        app.check_bytes(&found).await?;
        Body::empty()
    } else {
        let bytes = app.bytes_of(&found, first, length).await?;
        if length == 0 {
            Body::empty()
        } else {
            stream(bytes, length, app.blob_read_idle())
        }
    };
    let mut response = Response::new(body);
    *response.status_mut() = status;
    response.extensions_mut().insert(super::room::Holds(0));
    let hex = found.blob.hash.hex();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, header_of(&found.blob.mime_type));
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(length));
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    headers.insert(
        header::ETAG,
        header_of(&format!("\"{}\"", found.blob.hash.as_str())),
    );
    headers.insert(
        header::CONTENT_DISPOSITION,
        header_of(&format!("attachment; filename=\"{hex}\"")),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(SANDBOX),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if let Slice::Part { first, last } = slice {
        headers.insert(
            header::CONTENT_RANGE,
            header_of(&format!("bytes {first}-{last}/{size}")),
        );
    }
    Ok(response)
}

fn range_of(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::RANGE)
        .and_then(|value| value.to_str().ok())
}

async fn read(
    app: &App,
    caller: &Caller,
    uri: &Uri,
    headers: &HeaderMap,
    hash: &str,
    head: bool,
) -> Answer {
    caller.require_blob_reach()?;
    query::only(uri, &[])?;
    let found = app.find_blob(caller, &Hash::parse(hash)?).await?;
    serve(app, found, range_of(headers), head).await
}

pub async fn download(
    State(app): State<Arc<App>>,
    caller: Caller,
    uri: Uri,
    headers: HeaderMap,
    Path(hash): Path<String>,
) -> Answer {
    read(&app, &caller, &uri, &headers, &hash, false).await
}

pub async fn head(
    State(app): State<Arc<App>>,
    caller: Caller,
    uri: Uri,
    headers: HeaderMap,
    Path(hash): Path<String>,
) -> Answer {
    read(&app, &caller, &uri, &headers, &hash, true).await
}

pub async fn url(
    State(app): State<Arc<App>>,
    caller: Caller,
    uri: Uri,
    Path(hash): Path<String>,
) -> Answer {
    caller.require_blob_reach()?;
    query::only(&uri, &["ttl_seconds"])?;
    let ttl = query::pairs(&uri)?
        .into_iter()
        .find(|(key, _)| key == "ttl_seconds")
        .map(|(_, value)| value);
    let ttl = link::ttl_seconds(ttl.as_deref())?;
    let link = app.mint_link(&caller, &Hash::parse(&hash)?, ttl).await?;
    Ok(json_answer(
        StatusCode::OK,
        &json!({ "url": link.url, "ttl_seconds": link.ttl_seconds }),
    ))
}

pub async fn copies(
    State(app): State<Arc<App>>,
    caller: Caller,
    uri: Uri,
    Path(hash): Path<String>,
) -> Answer {
    caller.require_blob_reach()?;
    query::only(&uri, &[])?;
    let copies = app.blob_copies(&caller, &Hash::parse(&hash)?).await?;
    let data: Vec<_> = copies
        .iter()
        .map(|copy| {
            json!({
                "store_id": copy.store_id,
                "kind": copy.kind,
                "detached": copy.detached,
                "recorded_at": copy.recorded_at,
                "verified_at": copy.verified_at,
            })
        })
        .collect();
    Ok(json_answer(
        StatusCode::OK,
        &json!({ "data": data, "next_cursor": null }),
    ))
}

pub async fn stores(State(app): State<Arc<App>>, caller: Caller, uri: Uri) -> Answer {
    let (stores, min_copies) = app.blob_stores(&caller).await?;
    query::only(&uri, &[])?;
    let data: Vec<_> = stores
        .iter()
        .map(|store| {
            json!({
                "id": store.id,
                "kind": store.kind,
                "locator": store.locator,
                "attached_at": store.attached_at,
                "detached_at": store.detached_at,
                "error": store.error,
            })
        })
        .collect();
    Ok(json_answer(
        StatusCode::OK,
        &json!({ "data": data, "next_cursor": null, "min_copies": min_copies }),
    ))
}

pub async fn orphans(State(app): State<Arc<App>>, caller: Caller, uri: Uri) -> Answer {
    caller.require(Permission::InstanceRead)?;
    query::only(&uri, &["limit", "cursor"])?;
    let limit = limit_of(&uri, ORPHANS_PAGE)?;
    let cursor = named_in(&uri, "cursor")?;
    let (page, next_cursor) = app.blob_orphans(&caller, limit, cursor.as_deref()).await?;
    let data: Vec<_> = page
        .records
        .iter()
        .map(|orphan| {
            json!({
                "hash": orphan.blob.hash.as_str(),
                "mime_type": orphan.blob.mime_type,
                "size_bytes": orphan.blob.size_bytes,
                "reported_at": orphan.reported_at,
            })
        })
        .collect();
    Ok(json_answer(
        StatusCode::OK,
        &json!({
            "data": data,
            "next_cursor": next_cursor,
            "count": page.count,
            "size_bytes": page.size_bytes,
            "found_at": page.found_at,
        }),
    ))
}

pub async fn drop_copy(
    State(app): State<Arc<App>>,
    caller: Caller,
    uri: Uri,
    Path((hash, store)): Path<(String, String)>,
) -> Answer {
    caller.require(Permission::BlobsManage)?;
    query::only(&uri, &[])?;
    app.drop_copy(&caller, &Hash::parse(&hash)?, &store, None)
        .await?;
    Ok(json_answer(StatusCode::OK, &json!({ "ok": true })))
}

async fn fetched(app: &App, uri: &Uri, headers: &HeaderMap, hash: &str, head: bool) -> Answer {
    query::only(uri, &["expires", "signature"])?;
    let pairs = query::pairs(uri)?;
    let value = |name: &str| {
        pairs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    };
    let Some(expires) = value("expires") else {
        return Err(missing_field("expires").into());
    };
    let Some(signature) = value("signature") else {
        return Err(missing_field("signature").into());
    };
    let hash = Hash::parse(hash)?;
    let found = app.find_linked(&hash, expires, signature).await?;
    serve(app, found, range_of(headers), head).await
}

pub async fn fetch(
    State(app): State<Arc<App>>,
    uri: Uri,
    headers: HeaderMap,
    Path(hash): Path<String>,
) -> Answer {
    fetched(&app, &uri, &headers, &hash, false).await
}

pub async fn fetch_head(
    State(app): State<Arc<App>>,
    uri: Uri,
    headers: HeaderMap,
    Path(hash): Path<String>,
) -> Answer {
    fetched(&app, &uri, &headers, &hash, true).await
}
