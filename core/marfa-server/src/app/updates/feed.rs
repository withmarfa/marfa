use std::fs::File;
use std::io::{Read, Write};
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use serde_json::Value;
use sha2::{Digest, Sha256};
use tokio::runtime::Handle;
use ureq::http::{HeaderMap, Response, header};
use url::Url;

use super::release::DOWNLOADS;
use crate::app::faults::{Faults, ReleaseFeed, ReleaseProof};
use crate::app::outbound::{self, Asker, Policy, Reach, To, UserAgent};

/// GitHub's address for the latest release.
pub const LATEST: &str = "https://api.github.com/repos/withmarfa/marfa/releases/latest";

pub fn latest_address(feed: ReleaseFeed) -> Option<String> {
    match feed {
        ReleaseFeed::Public => Some(LATEST.to_string()),
        ReleaseFeed::At(address) => Some(address),
        ReleaseFeed::Nowhere => None,
    }
}

// A release build, which has no hooks, must ask GitHub; this fails its compilation otherwise.
#[cfg(not(feature = "test-hooks"))]
const _: () = {
    let feed = Faults.release_feed();
    assert!(matches!(feed, ReleaseFeed::Public));
    std::mem::forget(feed);
};

/// The hosts a request may start at, and those a redirect may lead to.
pub struct Hosts {
    first: &'static [&'static str],
    then: &'static [&'static str],
    // Whether a 403 is also read for a limit its message names.
    limit_in_message: bool,
}

/// GitHub's answers about releases.
pub const CHECK_HOSTS: Hosts = Hosts {
    first: &["api.github.com"],
    then: &["api.github.com"],
    limit_in_message: true,
};

/// A release's files, which GitHub redirects to its asset host.
pub const RELEASE_HOSTS: Hosts = Hosts {
    first: &["github.com"],
    then: &["release-assets.githubusercontent.com"],
    limit_in_message: false,
};

fn githubs(host: &str) -> bool {
    [CHECK_HOSTS.first, RELEASE_HOSTS.first, RELEASE_HOSTS.then]
        .iter()
        .any(|hosts| hosts.contains(&host))
}

const MOST_HOPS: usize = 4;
const MOST_ADDRESSES: usize = 16;
const MAX_HEADER_BYTES: usize = 16 * 1024;
const CHUNK: usize = 64 * 1024;
const MAX_REFUSAL_BYTES: u64 = 64 * 1024;

// What GitHub's headers say of a limit, in whole seconds:
// https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api
#[derive(Debug, PartialEq, Eq)]
pub struct Limit {
    status: u16,
    retry_after: Option<i64>,
    resets_at: Option<i64>,
    answered_at: Option<i64>,
}

impl Limit {
    fn read(status: u16, headers: &HeaderMap) -> Option<Limit> {
        let text = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
        let seconds = |name: &str| {
            let count = text(name)?.trim().parse::<u64>().ok()?;
            Some(i64::try_from(count).unwrap_or(i64::MAX))
        };
        let refused = match status {
            429 => true,
            403 => {
                headers.contains_key("retry-after") || seconds("x-ratelimit-remaining") == Some(0)
            }
            _ => false,
        };
        refused.then(|| Limit {
            status,
            retry_after: seconds("retry-after"),
            resets_at: seconds("x-ratelimit-reset"),
            answered_at: text("date")
                .and_then(|date| httpdate::parse_http_date(date.trim()).ok())
                .and_then(|date| date.duration_since(UNIX_EPOCH).ok())
                .and_then(|since| i64::try_from(since.as_secs()).ok()),
        })
    }

    // GitHub's secondary limit can answer 403 with no header for it, only a message, by the same page as above.
    fn said(response: &mut Response<ureq::Body>) -> Option<Limit> {
        let mut body = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(MAX_REFUSAL_BYTES + 1)
            .read_to_end(&mut body)
            .ok()?;
        if body.len() as u64 > MAX_REFUSAL_BYTES {
            return None;
        }
        let body: Value = serde_json::from_slice(&body).ok()?;
        let message = body["message"].as_str()?.to_ascii_lowercase();
        message.contains("rate limit").then_some(Limit {
            status: 403,
            retry_after: None,
            resets_at: None,
            answered_at: None,
        })
    }

    // The reset is on GitHub's clock, so it is measured from the answer's own date where that reads.
    pub fn wait_ms(&self, now_ms: i64) -> Option<i64> {
        let ms = |seconds: i64| seconds.saturating_mul(1_000);
        let answered_ms = self.answered_at.map_or(now_ms, ms);
        let to_reset = self.resets_at.map(|at| ms(at).saturating_sub(answered_ms));
        self.retry_after.map(ms).max(to_reset)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Failed {
    Unaddressable,
    Unreachable,
    TimedOut,
    NotPublic,
    Status(u16),
    Limited(Limit),
    Redirected,
    TooLarge,
    Disk(String),
}

impl Failed {
    pub fn words(&self) -> String {
        match self {
            Failed::Unaddressable => "the address is not one this server fetches from".to_string(),
            Failed::Unreachable => "the host could not be reached".to_string(),
            Failed::TimedOut => "the host took too long to answer".to_string(),
            Failed::NotPublic => "the host is at an address that is not public".to_string(),
            Failed::Status(status) | Failed::Limited(Limit { status, .. }) => {
                format!("the host answered {status}")
            }
            Failed::Redirected => {
                "the host redirected too often, or to somewhere this server does not fetch from"
                    .to_string()
            }
            Failed::TooLarge => "the file is larger than a release's files are".to_string(),
            Failed::Disk(why) => format!("the file could not be written: {why}"),
        }
    }
}

pub struct Feed {
    faults: Arc<Faults>,
    handle: Handle,
    stand_in: Option<url::Origin>,
    /// Whether the stand-in may be local; one under a host of GitHub's is judged as GitHub is.
    local: bool,
}

impl Feed {
    /// Built in the runtime; its methods block.
    pub fn new(faults: Arc<Faults>) -> Feed {
        let (stand_in, local) = match faults.release_feed() {
            ReleaseFeed::At(address) => match Url::parse(&address) {
                Ok(url) => (Some(url.origin()), !url.host_str().is_some_and(githubs)),
                Err(_) => (Some(url::Origin::new_opaque()), false),
            },
            ReleaseFeed::Public | ReleaseFeed::Nowhere => (None, false),
        };
        Feed {
            stand_in,
            local,
            faults,
            handle: Handle::current(),
        }
    }

    pub fn release_proof(&self) -> ReleaseProof {
        self.faults.release_proof()
    }

    pub fn downloads(&self) -> String {
        self.stand_in
            .as_ref()
            .map_or_else(|| DOWNLOADS.to_string(), url::Origin::ascii_serialization)
    }

    fn admit(&self, url: &Url, hosts: &[&str]) -> Result<(), Failed> {
        let (scheme, named) = match &self.stand_in {
            Some(origin) => (
                matches!(url.scheme(), "http" | "https"),
                url.origin() == *origin,
            ),
            None => (
                url.scheme() == "https",
                url.host_str().is_some_and(|host| hosts.contains(&host)),
            ),
        };
        let plain = scheme
            && named
            && url.host().is_some()
            && url.username().is_empty()
            && url.password().is_none();
        if plain {
            Ok(())
        } else {
            Err(Failed::Unaddressable)
        }
    }

    fn resolved(&self, url: &Url) -> Result<Vec<SocketAddr>, Failed> {
        let port = url.port_or_known_default().ok_or(Failed::Unaddressable)?;
        match self.handle.block_on(outbound::reach(
            &self.faults,
            url,
            self.local,
            Asker::Release,
        )) {
            Reach::Targets { targets, .. } => Ok(targets
                .into_iter()
                .take(MOST_ADDRESSES)
                .map(|target| SocketAddr::new(target.connected, port))
                .collect()),
            Reach::Unresolved | Reach::NoSlot => Err(Failed::Unreachable),
            Reach::NotPublic => Err(Failed::NotPublic),
        }
    }

    fn open(
        &self,
        start: &Url,
        accept: &str,
        time: Duration,
        hosts: &Hosts,
    ) -> Result<Response<ureq::Body>, Failed> {
        let mut url = start.clone();
        for hop in 0..=MOST_HOPS {
            if hop == 0 {
                self.admit(&url, hosts.first)?;
            } else {
                self.admit(&url, hosts.then)
                    .map_err(|_| Failed::Redirected)?;
            }
            let agent = outbound::agent(Policy {
                to: To::Pinned(self.resolved(&url)?),
                https_only: self.stand_in.is_none(),
                time,
                connect_time: None,
                most_header_bytes: MAX_HEADER_BYTES,
                user_agent: UserAgent::Plain,
            });
            let request = agent
                .get(url.as_str())
                .header(header::ACCEPT, accept)
                .header(header::ACCEPT_ENCODING, "identity");
            let mut response = request.call().map_err(|error| match error {
                ureq::Error::Timeout(_) => Failed::TimedOut,
                ureq::Error::BadUri(_)
                | ureq::Error::Http(_)
                | ureq::Error::RequireHttpsOnly(_) => Failed::Unaddressable,
                _ => Failed::Unreachable,
            })?;
            match response.status().as_u16() {
                200..=299 => return Ok(response),
                301 | 302 | 303 | 307 | 308 => {
                    url = response
                        .headers()
                        .get(header::LOCATION)
                        .and_then(|value| value.to_str().ok())
                        .and_then(|location| url.join(location).ok())
                        .ok_or(Failed::Redirected)?;
                }
                status => {
                    let limit = Limit::read(status, response.headers()).or_else(|| {
                        (status == 403 && hosts.limit_in_message)
                            .then(|| Limit::said(&mut response))
                            .flatten()
                    });
                    return Err(limit.map_or(Failed::Status(status), Failed::Limited));
                }
            }
        }
        Err(Failed::Redirected)
    }

    fn declared(response: &Response<ureq::Body>) -> Option<u64> {
        response
            .headers()
            .get(header::CONTENT_LENGTH)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.parse().ok())
    }

    pub fn document(
        &self,
        url: &Url,
        limit: u64,
        time: Duration,
        hosts: &Hosts,
    ) -> Result<Vec<u8>, Failed> {
        let mut response = self.open(url, "application/vnd.github+json", time, hosts)?;
        if Feed::declared(&response).is_some_and(|length| length > limit) {
            return Err(Failed::TooLarge);
        }
        let mut body = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(limit + 1)
            .read_to_end(&mut body)
            .map_err(|_| Failed::TimedOut)?;
        if body.len() as u64 > limit {
            return Err(Failed::TooLarge);
        }
        Ok(body)
    }

    /// Removes the file if the download fails.
    pub fn file(&self, url: &Url, to: &Path, limit: u64, time: Duration) -> Result<String, Failed> {
        let mut response = self.open(url, "application/octet-stream", time, &RELEASE_HOSTS)?;
        if Feed::declared(&response).is_some_and(|length| length > limit) {
            return Err(Failed::TooLarge);
        }
        let disk = |error: std::io::Error| Failed::Disk(error.to_string());
        let mut file = File::create(to).map_err(disk)?;
        let mut hash = Sha256::new();
        let mut reader = response.body_mut().as_reader();
        let mut buffer = vec![0u8; CHUNK];
        let mut total: u64 = 0;
        let ended = loop {
            match reader.read(&mut buffer) {
                Ok(0) => break Ok(()),
                Ok(count) => {
                    total += count as u64;
                    if total > limit {
                        break Err(Failed::TooLarge);
                    }
                    hash.update(&buffer[..count]);
                    if let Err(error) = file.write_all(&buffer[..count]) {
                        break Err(disk(error));
                    }
                }
                Err(_) => break Err(Failed::TimedOut),
            }
        };
        let ended = ended.and_then(|()| file.sync_all().map_err(disk));
        if let Err(failed) = ended {
            drop(file);
            let _ = std::fs::remove_file(to);
            return Err(failed);
        }
        Ok(hex::encode(hash.finalize()))
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Mutex;

    use super::*;

    #[test]
    fn the_public_release_check_asks_one_address() {
        assert_eq!(
            latest_address(ReleaseFeed::Public).as_deref(),
            Some("https://api.github.com/repos/withmarfa/marfa/releases/latest")
        );
        assert_eq!(latest_address(ReleaseFeed::Nowhere), None);
    }

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_release_file_starts_at_github_and_is_redirected_only_to_its_asset_host() {
        let feed = Feed::new(Arc::default());
        let (first, then) = (RELEASE_HOSTS.first, RELEASE_HOSTS.then);
        let github = "https://github.com/withmarfa/marfa/releases/download/v0.0.75/a.tar.gz";
        let assets =
            "https://release-assets.githubusercontent.com/github-production-release-asset/1/2";
        assert_eq!(feed.admit(&url(github), first), Ok(()));
        assert_eq!(feed.admit(&url(assets), then), Ok(()));
        assert_eq!(feed.admit(&url(assets), first), Err(Failed::Unaddressable));
        assert_eq!(feed.admit(&url(github), then), Err(Failed::Unaddressable));
        for refused in [
            "https://example.com/a.tar.gz",
            "https://github.com.example.com/a.tar.gz",
            "https://evilgithub.com/a.tar.gz",
            "https://objects.githubusercontent.com/a",
            "https://api.github.com/a",
            "https://user@github.com/a.tar.gz",
            "http://github.com/a.tar.gz",
            "https://203.0.113.9/a.tar.gz",
        ] {
            for hosts in [first, then] {
                assert_eq!(
                    feed.admit(&url(refused), hosts),
                    Err(Failed::Unaddressable),
                    "{refused}"
                );
            }
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_release_check_asks_only_githubs_api_host_at_every_hop() {
        let feed = Feed::new(Arc::default());
        let latest = url("https://api.github.com/repos/withmarfa/marfa/releases/latest");
        for hosts in [CHECK_HOSTS.first, CHECK_HOSTS.then] {
            assert_eq!(feed.admit(&latest, hosts), Ok(()));
            for refused in [
                "https://example.com/latest",
                "https://github.com/withmarfa/marfa/releases/latest",
                "https://api.github.com.example.com/latest",
                "http://api.github.com/latest",
            ] {
                assert_eq!(
                    feed.admit(&url(refused), hosts),
                    Err(Failed::Unaddressable),
                    "{refused}"
                );
            }
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_release_file_from_another_host_is_refused_before_anything_is_fetched_or_written() {
        let feed = Feed::new(Arc::default());
        let to = std::env::temp_dir().join(format!("marfa-feed-{}", std::process::id()));
        let _ = std::fs::remove_file(&to);
        let refused = feed.file(
            &url("https://example.com/a.tar.gz"),
            &to,
            1 << 20,
            Duration::from_secs(5),
        );
        assert_eq!(refused, Err(Failed::Unaddressable));
        assert!(!to.exists());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn githubs_hosts_are_reached_only_at_public_addresses() {
        let faults = Arc::new(Faults::default());
        faults
            .set("resolve:api.github.com", Some("127.0.0.1"))
            .unwrap();
        let feed = Arc::new(Feed::new(faults.clone()));
        let ask = |feed: Arc<Feed>| async move {
            tokio::task::spawn_blocking(move || {
                let latest = url("https://api.github.com/repos/withmarfa/marfa/releases/latest");
                feed.document(&latest, 1024, Duration::from_secs(5), &CHECK_HOSTS)
            })
            .await
            .unwrap()
        };
        assert_eq!(ask(feed.clone()).await, Err(Failed::NotPublic));
        faults
            .set("resolve:api.github.com", Some("93.184.216.34>127.0.0.1"))
            .unwrap();
        assert_ne!(
            ask(feed).await,
            Err(Failed::NotPublic),
            "the witness: judged public, the same name is asked"
        );
    }

    fn redirecting(to: impl Fn(u16) -> String + Send + 'static) -> (u16, Arc<Mutex<Vec<String>>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let asked = Arc::new(Mutex::new(Vec::new()));
        let kept = asked.clone();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut head = [0u8; 2048];
                let read = stream.read(&mut head).unwrap_or(0);
                let head = String::from_utf8_lossy(&head[..read]).to_string();
                let path = head.split_whitespace().nth(1).unwrap_or("/").to_string();
                kept.lock().unwrap().push(path);
                let _ = stream.write_all(
                    format!(
                        "HTTP/1.1 302 Found\r\nLocation: {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                        to(port)
                    )
                    .as_bytes(),
                );
            }
        });
        (port, asked)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_fault_stands_in_for_github_and_a_redirect_off_its_origin_is_not_followed() {
        let (port, asked) = redirecting(|port| format!("http://localhost:{port}/elsewhere"));
        let faults = Arc::new(Faults::default());
        let latest = format!("http://127.0.0.1:{port}/latest");
        faults.set("release-feed", Some(&latest)).unwrap();
        let feed = Feed::new(faults);
        assert_eq!(feed.downloads(), format!("http://127.0.0.1:{port}"));
        assert_eq!(feed.admit(&url(&latest), RELEASE_HOSTS.first), Ok(()));
        for refused in [
            format!("http://localhost:{port}/latest"),
            format!("http://127.0.0.1:{}/latest", port.wrapping_add(1)),
            "https://github.com/withmarfa/marfa/releases/download/v0.0.75/a".to_string(),
        ] {
            assert_eq!(
                feed.admit(&url(&refused), RELEASE_HOSTS.first),
                Err(Failed::Unaddressable),
                "{refused}"
            );
        }
        let followed = tokio::task::spawn_blocking(move || {
            feed.document(&url(&latest), 1024, Duration::from_secs(5), &CHECK_HOSTS)
        })
        .await
        .unwrap();
        assert_eq!(followed, Err(Failed::Redirected));
        assert_eq!(*asked.lock().unwrap(), vec!["/latest".to_string()]);

        let (port, asked) = redirecting(|port| format!("http://127.0.0.1:{port}/again"));
        let faults = Arc::new(Faults::default());
        let latest = format!("http://127.0.0.1:{port}/latest");
        faults.set("release-feed", Some(&latest)).unwrap();
        let feed = Feed::new(faults);
        let followed = tokio::task::spawn_blocking(move || {
            feed.document(&url(&latest), 1024, Duration::from_secs(5), &CHECK_HOSTS)
        })
        .await
        .unwrap();
        assert_eq!(followed, Err(Failed::Redirected));
        assert!(
            asked.lock().unwrap().len() > 1,
            "the witness: a redirect on the same origin is followed"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_403_without_a_limits_headers_is_one_only_when_its_message_in_time_says_so() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let latest = format!("http://{}/latest", listener.local_addr().unwrap());
        let answer = Arc::new(Mutex::new(String::new()));
        let answering = answer.clone();
        std::thread::spawn(move || {
            // Held open, so that a body shorter than its length is late and not cut off.
            let mut held = Vec::new();
            for mut stream in listener.incoming().flatten() {
                let _ = stream.read(&mut [0u8; 2048]);
                let _ = stream.write_all(answering.lock().unwrap().as_bytes());
                held.push(stream);
            }
        });
        let faults = Arc::new(Faults::default());
        faults.set("release-feed", Some(&latest)).unwrap();
        let feed = Arc::new(Feed::new(faults));
        let ask = async |body: &str, short_by: usize, hosts: &'static Hosts| {
            *answer.lock().unwrap() = format!(
                "HTTP/1.1 403 Forbidden\r\nContent-Length: {}\r\n\r\n{body}",
                body.len() + short_by
            );
            let (feed, latest) = (feed.clone(), url(&latest));
            tokio::task::spawn_blocking(move || {
                feed.document(&latest, 1024, Duration::from_secs(1), hosts)
            })
            .await
            .unwrap()
        };
        let said = r#"{"message":"You have exceeded a secondary Rate Limit."}"#;
        let limited = ask(said, 0, &CHECK_HOSTS).await;
        assert!(matches!(limited, Err(Failed::Limited(_))), "{limited:?}");

        let long = format!(
            r#"{{"message":"rate limit","more":"{}"}}"#,
            "x".repeat(65_536)
        );
        for (what, body, short_by, hosts) in [
            ("late", said, 1, &CHECK_HOSTS),
            ("too large", long.as_str(), 0, &CHECK_HOSTS),
            ("not JSON", "rate limit", 0, &CHECK_HOSTS),
            (
                "another reason",
                r#"{"message":"Forbidden"}"#,
                0,
                &CHECK_HOSTS,
            ),
            ("not the check's", said, 0, &RELEASE_HOSTS),
        ] {
            let refused = ask(body, short_by, hosts).await;
            assert_eq!(refused, Err(Failed::Status(403)), "{what}");
        }
    }
}
