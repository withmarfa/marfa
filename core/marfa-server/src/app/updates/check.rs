use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::oneshot;
use url::Url;

use super::feed::{CHECK_HOSTS, Failed, Feed, latest_address};
use super::release::{self, Asset, Latest};
use crate::app::App;
use crate::app::housekeeping::{self, Report, Run};
use crate::app::refusal::{Refusal, Result};
use crate::settings::registry::UPDATE_CHECK_ENABLED;

pub const JOB: &str = "release-check";

const ANSWER_BYTES: u64 = 1 << 20;
const TIME: Duration = Duration::from_secs(15);

const LIMITED: &str =
    "GitHub's limit on requests from the server's network address refused the check";

const RETRY_MS: i64 = 15 * 60_000;
const LIMIT_LEAST_MS: i64 = 60_000;
const LIMIT_MARGIN_MS: i64 = 5_000;

pub fn enabled(app: &App) -> bool {
    app.settings.live().get(UPDATE_CHECK_ENABLED)
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Kept {
    pub checked_at: Option<String>,
    pub version: Option<String>,
    pub published_at: Option<String>,
    pub archive_url: Option<String>,
    pub archive_bytes: Option<u64>,
    pub checksums_url: Option<String>,
    pub checksums_bytes: Option<u64>,
    pub failed_at: Option<String>,
    pub error: Option<String>,
}

impl Kept {
    fn found(latest: Latest, at: String) -> Kept {
        Kept {
            checked_at: Some(at),
            version: Some(latest.version),
            published_at: Some(latest.published_at),
            archive_url: latest.archive.as_ref().map(|asset| asset.url.clone()),
            archive_bytes: latest.archive.map(|asset| asset.bytes),
            checksums_url: latest.checksums.as_ref().map(|asset| asset.url.clone()),
            checksums_bytes: latest.checksums.map(|asset| asset.bytes),
            failed_at: None,
            error: None,
        }
    }

    fn is_whole(&self) -> bool {
        let both = |a: bool, b: bool| a == b;
        both(self.version.is_some(), self.published_at.is_some())
            && both(self.version.is_some(), self.checked_at.is_some())
            && both(self.archive_url.is_some(), self.archive_bytes.is_some())
            && both(self.checksums_url.is_some(), self.checksums_bytes.is_some())
            && both(self.failed_at.is_some(), self.error.is_some())
            && (self.version.is_some()
                || (self.archive_url.is_none() && self.checksums_url.is_none()))
    }

    pub fn latest(&self) -> Option<Latest> {
        let asset = |url: &Option<String>, bytes: Option<u64>| {
            Some(Asset {
                url: url.clone()?,
                bytes: bytes?,
            })
        };
        Some(Latest {
            version: self.version.clone()?,
            published_at: self.published_at.clone()?,
            archive: asset(&self.archive_url, self.archive_bytes),
            checksums: asset(&self.checksums_url, self.checksums_bytes),
        })
    }
}

// A limit's message takes the next check from the schedule as it is read, so that it cannot disagree with `next_check_at`.
pub fn message(reason: &str, next_check_at: Option<&str>) -> String {
    match next_check_at {
        Some(next) if reason == LIMITED => format!("{reason}. The server checks again at {next}."),
        _ => reason.to_string(),
    }
}

pub fn kept_in(tx: &rusqlite::Transaction<'_>) -> Result<Kept> {
    housekeeping::last_result(tx, JOB)?.map_or_else(
        || Ok(Kept::default()),
        |text| {
            serde_json::from_str::<Kept>(&text)
                .ok()
                .filter(Kept::is_whole)
                .ok_or_else(|| {
                    Refusal::internal("the stored result of the release check does not read")
                })
        },
    )
}

pub async fn kept(app: &App) -> Result<Kept> {
    app.db.read(kept_in).await
}

pub async fn kept_and_next(app: &App) -> Result<(Kept, Option<String>)> {
    app.db
        .read(|tx| Ok((kept_in(tx)?, housekeeping::next_run_at(tx, JOB)?)))
        .await
}

enum Missed {
    Unfetched(Failed),
    Unread(String),
}

impl Missed {
    fn words(&self) -> String {
        match self {
            Missed::Unfetched(Failed::Limited(_)) => LIMITED.to_string(),
            Missed::Unfetched(failed) => failed.words(),
            Missed::Unread(why) => why.clone(),
        }
    }

    fn wait_ms(&self, now_ms: i64, interval_ms: i64) -> i64 {
        let wait = match self {
            Missed::Unfetched(Failed::Limited(limit)) => {
                limit.wait_ms(now_ms).map_or(RETRY_MS, |wait| {
                    wait.saturating_add(LIMIT_MARGIN_MS).max(LIMIT_LEAST_MS)
                })
            }
            Missed::Unfetched(
                Failed::Unreachable
                | Failed::TimedOut
                | Failed::NotPublic
                | Failed::Status(500..=599),
            ) => RETRY_MS,
            Missed::Unfetched(_) | Missed::Unread(_) => interval_ms,
        };
        wait.min(interval_ms)
    }
}

fn ask(feed: &Feed, address: &str) -> std::result::Result<Latest, Missed> {
    let url = Url::parse(address)
        .map_err(|_| Missed::Unread("the release address does not read".to_string()))?;
    let body = feed
        .document(&url, ANSWER_BYTES, TIME, &CHECK_HOSTS)
        .map_err(Missed::Unfetched)?;
    release::read_latest(&body, release::platform(), &feed.downloads())
        .map_err(|why| Missed::Unread(why.to_string()))
}

pub async fn job(app: Arc<App>, run: Run) -> Result<Report> {
    // A fresh release can repair an unreadable result.
    let before = kept(&app).await;
    let unchanged = |kept: Kept| Report::done(json!(kept));
    let Some(address) = latest_address(app.faults.release_feed()) else {
        return before.map(unchanged);
    };
    if !enabled(&app) {
        return before.map(unchanged);
    }
    let feed = Feed::new(app.faults.clone());
    let (answer, answered) = oneshot::channel();
    std::thread::Builder::new()
        .name("marfa-release-check".to_string())
        .spawn(move || {
            let _ = answer.send(ask(&feed, &address));
        })
        .map_err(|_| Refusal::internal("the release check's thread did not start"))?;
    let found = tokio::select! {
        found = answered => found
            .unwrap_or_else(|_| Err(Missed::Unread("the check did not finish".to_string()))),
        () = run.stopped() => {
            run.leave_unfinished();
            return before.map(unchanged);
        }
    };
    let now = app.clock.instant();
    let (after, next_at) = match found {
        Ok(latest) => (
            Kept::found(latest, now.text()),
            now.plus_ms(run.interval_ms)?,
        ),
        Err(missed) => {
            let next_at = now.plus_ms(missed.wait_ms(now.ms(), run.interval_ms))?;
            let why = missed.words();
            if !matches!(&before, Ok(Kept { error: Some(error), .. }) if *error == why) {
                tracing::warn!("The check for a new release failed: {why}");
            }
            let after = Kept {
                failed_at: Some(now.text()),
                error: Some(why),
                ..before?
            };
            (after, next_at)
        }
    };
    Ok(Report {
        next_at: Some(next_at),
        ..Report::done(json!(after))
    })
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Mutex;

    use super::*;
    use crate::app::access::Caller;
    use crate::log::Capture;
    use crate::settings::{Environment, Settings};

    #[tokio::test]
    async fn a_check_that_keeps_failing_is_logged_once_for_each_reason() {
        let capture = Capture::start();
        let dir = tempfile::tempdir().unwrap();
        let (database, blobs, socket) = (
            dir.path().join("marfa.db"),
            dir.path().join("blobs"),
            dir.path().join("s.sock"),
        );
        let pairs = [
            ("MARFA_DATABASE_PATH", database.to_str().unwrap()),
            ("MARFA_BLOB_PATH", blobs.to_str().unwrap()),
            ("MARFA_CONTROL_SOCKET", socket.to_str().unwrap()),
            ("MARFA_TEST_HOOKS", "true"),
        ];
        let settings = Settings::read(Environment::from_pairs(&pairs)).unwrap();
        let app = App::start(settings).await.unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/latest", listener.local_addr().unwrap());
        let head = Arc::new(Mutex::new(String::new()));
        let answering = head.clone();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let _ = stream.read(&mut [0u8; 2048]);
                let head = answering.lock().unwrap().clone();
                let _ = write!(
                    stream,
                    "HTTP/1.1 {head}Content-Length: 0\r\nConnection: close\r\n\r\n"
                );
            }
        });
        app.faults.set("release-feed", Some(&address)).unwrap();
        let failing = async |answer: &str| {
            *head.lock().unwrap() = answer.to_string();
            let ended = housekeeping::run_now(&app, &Caller::Server, JOB)
                .await
                .unwrap();
            assert_eq!(ended.outcome, "succeeded");
            let warned = capture
                .log()
                .matches("The check for a new release failed")
                .count();
            let (kept, next) = kept_and_next(&app).await.unwrap();
            (warned, (kept.error.unwrap(), next.unwrap()))
        };

        assert_eq!(failing("500 X\r\n").await.0, 1);
        assert_eq!(failing("500 X\r\n").await.0, 1);
        let (warned, sooner) = failing("429 X\r\nRetry-After: 600\r\n").await;
        assert_eq!(warned, 2, "the witness: another reason is logged");
        let (warned, later) = failing("429 X\r\nRetry-After: 1200\r\n").await;
        assert_ne!(sooner.1, later.1, "the witness: the next check moved");
        assert_eq!(sooner.0, later.0, "the stored reason holds no time");
        assert_eq!(warned, 2);
        assert_eq!(failing("500 X\r\n").await.0, 3);
    }
}
