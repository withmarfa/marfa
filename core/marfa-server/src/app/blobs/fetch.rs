//! Fetches untrusted URLs through public, pinned addresses, judging each redirect as the first.

mod file_name;

use std::future::Future;
use std::io::Read;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::runtime::Handle;
use tokio::sync::watch;
use ureq::http::{HeaderMap, Response, Uri, header};
use url::Url;

use crate::app::App;
use crate::app::access::Caller;
use crate::app::limiter::{FILE_FETCHES, Lane, retry_seconds};
use crate::app::outbound::{self, Asker, Policy, Reach, To, Unsaid, UserAgent};
use crate::app::provenance;
use crate::app::refusal::Refusal;
use crate::settings::registry::{
    FILE_FETCH_ENABLED, FILE_FETCH_MAX_BYTES, FILE_FETCH_TIMEOUT_SECONDS, RATE_LIMIT_ENABLED,
};

use super::{Blob, Blobs, DEFAULT_TYPE};

pub(super) const AT_ONCE: usize = 4;
pub(super) const AT_ONCE_EACH: usize = 2;
const PER_WINDOW: u64 = 30;
const MOST_REDIRECTS: usize = 5;

const CHUNK: usize = 64 * 1024;
const MAX_HEADER_BYTES: usize = 16 * 1024;
const MOST_ADDRESSES: usize = 16;
// The longest name DNS holds, RFC 1035 section 2.3.4.
const MAX_HOST: usize = 253;
// `http` 1 takes a URI of at most 65,534 bytes.
const MAX_ADDRESS: usize = 65_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reason {
    BadUrl,
    LongUrl,
    NotPublic,
    Redirect,
    Timeout,
    Unreachable,
    TooLarge,
    Encoded,
    Empty,
    Status(u16),
    Busy,
    Disabled,
    Stopped,
    RateLimited(i64),
}

impl Reason {
    pub fn word(&self) -> &'static str {
        match self {
            Reason::BadUrl | Reason::LongUrl => "bad_url",
            Reason::NotPublic => "not_public",
            Reason::Redirect => "redirect",
            Reason::Timeout => "timeout",
            Reason::Unreachable => "unreachable",
            Reason::TooLarge => "too_large",
            Reason::Encoded => "encoded",
            Reason::Empty => "empty",
            Reason::Status(_) => "status",
            Reason::Busy => "busy",
            Reason::Disabled => "disabled",
            Reason::Stopped => "stopped",
            Reason::RateLimited(_) => "rate_limited",
        }
    }

    pub fn message(&self) -> String {
        match self {
            Reason::BadUrl => "The address must be http or https, with a host and no user name or password.".to_string(),
            Reason::LongUrl => "The address is longer than 65,000 characters.".to_string(),
            Reason::NotPublic => {
                "The address names or redirects to a host that is not on the public internet, so the file was not fetched."
                    .to_string()
            }
            Reason::Redirect => {
                "The address redirects more than five times, or to something that is not a web address. Send the address the file is at."
                    .to_string()
            }
            Reason::Timeout => "The host took too long to send the file.".to_string(),
            Reason::Unreachable => "The server could not reach the host, or could not read a whole file from it."
                .to_string(),
            Reason::TooLarge => "The file is larger than this instance fetches.".to_string(),
            Reason::Encoded => {
                "The host sent the file in an encoding this instance does not undo.".to_string()
            }
            Reason::Empty => "The host sent an empty file.".to_string(),
            Reason::Status(status) => format!("The host answered {status} instead of the file."),
            Reason::Busy => {
                "As many files are being fetched as may be at once, for this credential or for the instance. Try again shortly."
                    .to_string()
            }
            Reason::Disabled => "This instance does not fetch files from web addresses. The owner can turn fetching on."
                .to_string(),
            Reason::Stopped => {
                "The server stopped before the whole file arrived. Try again shortly.".to_string()
            }
            Reason::RateLimited(_) => {
                "This credential has fetched as many files as it may for now.".to_string()
            }
        }
    }
}

pub enum Failed {
    Not(Reason),
    Refused(Refusal),
}

impl From<Refusal> for Failed {
    fn from(refusal: Refusal) -> Failed {
        Failed::Refused(refusal)
    }
}

pub struct Fetched {
    pub blob: Blob,
    pub file_name: Option<String>,
}

/// Paths and queries can contain secrets; log only lengths and a path hash.
fn audited(url: &Url) -> Value {
    let host = match (url.host_str(), url.port()) {
        (Some(host), Some(port)) => format!("{host}:{port}"),
        (Some(host), None) => host.to_string(),
        (None, _) => String::new(),
    };
    json!({
        "scheme": url.scheme(),
        "host": host,
        "path_length": url.path().len(),
        "path_sha256": hex::encode(Sha256::digest(url.path().as_bytes())),
        "query_length": url.query().map_or(0, str::len),
    })
}

fn checked(url: Option<Url>) -> Result<Url, Reason> {
    let url = url.ok_or(Reason::BadUrl)?;
    let plain = matches!(url.scheme(), "http" | "https")
        && url.host_str().is_some_and(|host| host.len() <= MAX_HOST)
        && url.username().is_empty()
        && url.password().is_none();
    if !plain {
        return Err(Reason::BadUrl);
    }
    if url.as_str().len() > MAX_ADDRESS {
        return Err(Reason::LongUrl);
    }
    // The client's own reading of an address refuses a little that `url` takes.
    url.as_str()
        .parse::<Uri>()
        .map_err(|_| Reason::BadUrl)
        .map(|_| url)
}

// Shared by the thread that makes a fetch and the task that records it.
#[derive(Default)]
struct Course(Mutex<Standing>);

#[derive(Default)]
struct Standing {
    redirects: Vec<Url>,
    settled: bool,
}

impl Course {
    fn standing(&self) -> MutexGuard<'_, Standing> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // Refused once the fetch is settled, so its record names every host it was led to.
    fn redirected(&self, from: &Url, headers: &HeaderMap) -> Result<Url, Reason> {
        let to = headers
            .get(header::LOCATION)
            .and_then(|location| std::str::from_utf8(location.as_bytes()).ok())
            .and_then(|location| from.join(location).ok());
        let mut standing = self.standing();
        if standing.settled {
            return Err(Reason::Stopped);
        }
        if standing.redirects.len() == MOST_REDIRECTS {
            return Err(Reason::Redirect);
        }
        let to = checked(to).map_err(|_| Reason::Redirect)?;
        standing.redirects.push(to.clone());
        Ok(to)
    }

    // Whoever settles the fetch decides its outcome: the thread before it stores the file, or the
    // server's stop.
    fn settle(&self) -> bool {
        !std::mem::replace(&mut self.standing().settled, true)
    }
}

struct Limits {
    max_bytes: u64,
    deadline: Instant,
}

impl Limits {
    fn time_left(&self) -> Result<Duration, Reason> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            Err(Reason::Timeout)
        } else {
            Ok(left)
        }
    }
}

fn media_type_of(headers: &HeaderMap) -> Option<String> {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .map(|essence| essence.trim().to_ascii_lowercase())
        .filter(|essence| !essence.is_empty())
}

fn still_encoded(headers: &HeaderMap) -> bool {
    let left = headers.get_all(header::CONTENT_ENCODING).iter();
    left.flat_map(|value| value.as_bytes().split(|&byte| byte == b','))
        .map(<[u8]>::trim_ascii)
        .any(|coding| !coding.is_empty() && !coding.eq_ignore_ascii_case(b"identity"))
}

// A stop does not wait for a fetch's thread, and a `tokio` 1 timer polled after the runtime shuts
// down panics, so the stop is polled first.
fn waited<T>(
    handle: &Handle,
    mut stopping: watch::Receiver<bool>,
    work: impl Future<Output = T>,
) -> Result<T, Reason> {
    handle.block_on(async {
        tokio::select! {
            biased;
            _ = stopping.wait_for(|stopping| *stopping) => Err(Reason::Stopped),
            done = work => Ok(done),
        }
    })
}

struct Fetch<'a> {
    app: &'a Arc<App>,
    handle: &'a Handle,
    caller: &'a Caller,
    limits: Limits,
    course: &'a Course,
}

impl Fetch<'_> {
    fn waited<T>(&self, work: impl Future<Output = T>) -> Result<T, Reason> {
        waited(self.handle, self.app.stopping(), work)
    }

    /// Every address is judged by the outbound path; only those it keeps may be reached.
    fn resolved(&self, url: &Url) -> Result<Vec<SocketAddr>, Reason> {
        let port = url.port_or_known_default().ok_or(Reason::BadUrl)?;
        let maker = self.caller.credential_handle();
        let time = self.limits.time_left()?;
        let reached = self.waited(async {
            let asker = Asker::FileFetch(&maker);
            let reaching = outbound::reach(&self.app.faults, url, false, asker);
            tokio::time::timeout(time, reaching).await
        })?;
        match reached.map_err(|_| Reason::Timeout)? {
            Reach::Targets { targets, .. } => Ok(targets
                .into_iter()
                .take(MOST_ADDRESSES)
                .map(|target| SocketAddr::new(target.connected, port))
                .collect()),
            Reach::Unresolved => Err(Reason::Unreachable),
            Reach::NoSlot => Err(Reason::Busy),
            Reach::NotPublic => Err(Reason::NotPublic),
        }
    }

    fn asked(&self, url: &Url, unsaid: &Arc<Unsaid>) -> Result<Response<ureq::Body>, Reason> {
        let policy = Policy {
            to: To::Pinned(self.resolved(url)?),
            https_only: false,
            time: self.limits.time_left()?,
            connect_time: None,
            most_header_bytes: MAX_HEADER_BYTES,
            user_agent: UserAgent::Plain,
        };
        outbound::agent_noting(policy, unsaid.clone())
            .get(url.as_str())
            .header(header::ACCEPT_ENCODING, "identity")
            .call()
            .map_err(|error| match error {
                ureq::Error::Timeout(_) => Reason::Timeout,
                _ => Reason::Unreachable,
            })
    }

    // A client of its own asks each address, so nothing one host sets reaches the next.
    fn answered(&self, url: &Url) -> Result<(Response<ureq::Body>, Arc<Unsaid>), Reason> {
        let mut url = url.clone();
        loop {
            let unsaid = Arc::new(Unsaid::default());
            let response = self.asked(&url, &unsaid)?;
            match response.status().as_u16() {
                200..=205 | 207..=299 => return Ok((response, unsaid)),
                301 | 302 | 303 | 307 | 308 => {
                    url = self.course.redirected(&url, response.headers())?;
                }
                status => return Err(Reason::Status(status)),
            }
        }
    }

    fn stored(&self, url: &Url, mime_hint: Option<String>) -> Result<Fetched, Failed> {
        let (mut response, unsaid) = self.answered(url).map_err(Failed::Not)?;
        let headers = response.headers();
        if unsaid.encodings() > 1 || still_encoded(headers) {
            return Err(Failed::Not(Reason::Encoded));
        }
        let max_bytes = self.limits.max_bytes;
        let declared = headers
            .get(header::CONTENT_LENGTH)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse::<u64>().ok());
        if declared.is_some_and(|length| length > max_bytes) {
            return Err(Failed::Not(Reason::TooLarge));
        }
        let media_type = media_type_of(headers)
            .or(mime_hint)
            .unwrap_or_else(|| DEFAULT_TYPE.to_string());
        let file_name = headers
            .get(header::CONTENT_DISPOSITION)
            .and_then(|value| file_name::named_in(value.as_bytes()));
        let mut intake = self
            .waited(self.app.begin_upload(declared, media_type))
            .map_err(Failed::Not)??;
        let mut reader = response.body_mut().as_reader();
        let mut buffer = vec![0u8; CHUNK];
        let mut total: u64 = 0;
        let ended = loop {
            match reader.read(&mut buffer) {
                Ok(0) if unsaid.broken() => break Err(Failed::Not(Reason::Unreachable)),
                Ok(0) if total == 0 => break Err(Failed::Not(Reason::Empty)),
                Ok(0) if self.course.settle() => break Ok(()),
                Ok(0) => break Err(Failed::Not(Reason::Stopped)),
                Ok(count) => {
                    total += count as u64;
                    if total > max_bytes {
                        break Err(Failed::Not(Reason::TooLarge));
                    }
                    let arrived = buffer[..count].to_vec();
                    match self.waited(intake.push(arrived)) {
                        Ok(Ok(())) => {}
                        Ok(Err(refusal)) => break Err(Failed::Refused(refusal)),
                        Err(reason) => break Err(Failed::Not(reason)),
                    }
                }
                Err(_) => {
                    let late = self.limits.time_left().is_err();
                    break Err(Failed::Not(if late {
                        Reason::Timeout
                    } else {
                        Reason::Unreachable
                    }));
                }
            }
        };
        if let Err(failed) = ended {
            // At a stop the upload is dropped, which removes its file too.
            let _ = self.waited(intake.discard());
            return Err(failed);
        }
        let blob = self
            .handle
            .block_on(self.app.finish_upload(self.caller, intake))?;
        Ok(Fetched { blob, file_name })
    }
}

/// The attempt and its record are one task, so a caller who goes away still leaves the record.
pub async fn file(
    app: &Arc<App>,
    caller: &Caller,
    raw: &str,
    mime_hint: Option<String>,
) -> Result<Fetched, Failed> {
    let running = app.blobs.fetching.clone().read_owned().await;
    let (app, caller, raw) = (app.clone(), caller.clone(), raw.to_string());
    tokio::spawn(provenance::carried(async move {
        let _running = running;
        let parsed = checked(Url::parse(&raw).ok());
        let course = Arc::new(Course::default());
        let outcome = match (app.check_upload(&caller).await, &parsed) {
            (Err(refusal), _) => Err(refusal.into()),
            (Ok(()), Ok(url)) => until_stopped(&app, &caller, url, mime_hint, &course).await,
            (Ok(()), Err(reason)) => Err(Failed::Not(reason.clone())),
        };
        let details = match &parsed {
            Ok(url) => audited(url),
            Err(_) => json!({ "address_length": raw.chars().count() }),
        };
        record(&app, &caller, details, &course, &outcome).await;
        outcome
    }))
    .await
    .unwrap_or_else(|_| Err(Refusal::internal("a file fetch did not finish").into()))
}

async fn until_stopped(
    app: &Arc<App>,
    caller: &Caller,
    url: &Url,
    mime_hint: Option<String>,
    course: &Arc<Course>,
) -> Result<Fetched, Failed> {
    let mut stopping = app.stopping();
    let mut attempt = std::pin::pin!(attempt(app, caller, url, mime_hint, course));
    tokio::select! {
        biased;
        outcome = &mut attempt => return outcome,
        _ = stopping.wait_for(|stopping| *stopping) => {}
    }
    if course.settle() {
        Err(Failed::Not(Reason::Stopped))
    } else {
        attempt.await
    }
}

async fn attempt(
    app: &Arc<App>,
    caller: &Caller,
    url: &Url,
    mime_hint: Option<String>,
    course: &Arc<Course>,
) -> Result<Fetched, Failed> {
    let live = app.settings.live();
    if !live.get(FILE_FETCH_ENABLED) {
        return Err(Failed::Not(Reason::Disabled));
    }
    if live.get(RATE_LIMIT_ENABLED) {
        let lane = Lane::credential(
            FILE_FETCHES,
            &caller.credential_handle(),
            PER_WINDOW,
            live.rate_limit_window_ms(),
        );
        if let Some(wait) = app.limiter.admit(app.clock.now_ms(), &[lane]) {
            return Err(Failed::Not(Reason::RateLimited(retry_seconds(wait))));
        }
    }
    let place = (app.blobs.fetches)
        .take(&caller.credential_handle())
        .ok_or(Failed::Not(Reason::Busy))?;
    let limits = Limits {
        max_bytes: live.get(FILE_FETCH_MAX_BYTES),
        deadline: Instant::now() + Duration::from_secs(live.get(FILE_FETCH_TIMEOUT_SECONDS)),
    };
    let (app, caller, url, course) = (app.clone(), caller.clone(), url.clone(), course.clone());
    let handle = Handle::current();
    let joined = tokio::task::spawn_blocking(provenance::carried_blocking(move || {
        let _place = place;
        Fetch {
            app: &app,
            handle: &handle,
            caller: &caller,
            limits,
            course: &course,
        }
        .stored(&url, mime_hint)
    }))
    .await;
    joined.unwrap_or_else(|_| Err(Refusal::internal("a file fetch did not finish").into()))
}

async fn record(
    app: &App,
    caller: &Caller,
    mut details: Value,
    course: &Course,
    outcome: &Result<Fetched, Failed>,
) {
    if let Some(entries) = details.as_object_mut() {
        let redirects: Vec<Value> = course.standing().redirects.iter().map(audited).collect();
        if !redirects.is_empty() {
            entries.insert("redirects".to_string(), redirects.into());
        }
        let (word, extra) = match outcome {
            Ok(fetched) => (
                "fetched",
                Some(("size_bytes", fetched.blob.size_bytes.into())),
            ),
            Err(Failed::Not(reason)) => (
                reason.word(),
                match reason {
                    Reason::Status(status) => Some(("status", (*status).into())),
                    _ => None,
                },
            ),
            Err(Failed::Refused(_)) => ("error", None),
        };
        entries.insert("outcome".to_string(), word.into());
        if let Some((name, value)) = extra {
            entries.insert(name.to_string(), value);
        }
    }
    let written = app
        .audit_attempt(caller, "blob.fetch", "url", details)
        .await;
    if written.is_err() {
        tracing::warn!("A file fetch could not be written to the audit log");
    }
}

impl Blobs {
    pub async fn settle_fetches(&self, budget: Duration) {
        if tokio::time::timeout(budget, self.fetching.write())
            .await
            .is_err()
        {
            tracing::warn!("A file fetch was not recorded before the stop's wait ended");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_only_a_plain_public_style_address() {
        let checked = |raw: &str| checked(Url::parse(raw).ok());
        assert!(checked("http://files.example/a.pdf").is_ok());
        assert!(checked("https://files.example:8443/a?x=1").is_ok());
        for bad in [
            "ftp://files.example/a",
            "file:///etc/passwd",
            "http://user:secret@files.example/a",
            "http://",
            "not an address",
            "http://a{b}.example/a",
            &format!("http://{}/a", "a".repeat(MAX_HOST + 1)),
        ] {
            assert_eq!(checked(bad).unwrap_err(), Reason::BadUrl, "{bad}");
        }
        assert!(checked(&format!("http://{}/a", "a".repeat(MAX_HOST))).is_ok());
        let longest = "http://files.example/".to_string();
        let longest = format!("{longest}{}", "p".repeat(MAX_ADDRESS - longest.len()));
        assert!(checked(&longest).is_ok());
        assert_eq!(
            checked(&format!("{longest}p")).unwrap_err(),
            Reason::LongUrl
        );
    }

    #[test]
    fn a_wait_ends_at_a_stop_with_no_timer_left_for_the_runtime_to_shut_down_under() {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let (stop, stopping) = watch::channel(false);
        let handle = runtime.handle().clone();
        assert_eq!(waited(&handle, stopping.clone(), async { 7 }), Ok(7));
        let (begin, begun) = std::sync::mpsc::channel();
        let waiting = std::thread::spawn(move || {
            waited(&handle, stopping, async {
                begin.send(()).unwrap();
                tokio::time::sleep(Duration::from_secs(60)).await;
            })
        });
        begun.recv().unwrap();
        stop.send_replace(true);
        runtime.shutdown_timeout(Duration::ZERO);
        assert_eq!(waiting.join().unwrap(), Err(Reason::Stopped));
    }

    #[test]
    fn writes_an_address_to_the_log_as_lengths_and_a_hash() {
        let url = Url::parse("http://audit.test:8080/agenda.txt?signature=secret").unwrap();
        let logged = audited(&url);
        assert_eq!(logged["host"], "audit.test:8080");
        assert_eq!(logged["path_length"], "/agenda.txt".len());
        assert_eq!(logged["query_length"], "signature=secret".len());
        assert!(!logged.to_string().contains("secret"));
        assert!(!logged.to_string().contains("agenda"));
    }
}
