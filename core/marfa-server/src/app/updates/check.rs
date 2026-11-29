//! The `release-check` housekeeping job.

use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::oneshot;
use url::Url;

use super::feed::{CHECK_HOSTS, Feed};
use super::release::{self, Asset, Latest};
use crate::app::App;
use crate::app::faults::ReleaseFeed;
use crate::app::housekeeping::{self, Report, Run};
use crate::app::refusal::{Refusal, Result};
use crate::settings::registry::UPDATE_CHECK_ENABLED;

pub const JOB: &str = "release-check";

const LATEST: &str = "https://api.github.com/repos/withmarfa/marfa/releases/latest";
const ANSWER_BYTES: u64 = 1 << 20;
const TIME: Duration = Duration::from_secs(15);

pub fn enabled(app: &App) -> bool {
    app.settings.live().get(UPDATE_CHECK_ENABLED)
}

/// What the job keeps between runs, as flat values.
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

    /// A stored release, and a stored failure, are each whole or absent.
    fn is_whole(&self) -> bool {
        let both = |a: bool, b: bool| a == b;
        both(self.version.is_some(), self.published_at.is_some())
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

fn ask(feed: &Feed, address: &str) -> std::result::Result<Latest, String> {
    let url = Url::parse(address).map_err(|_| "the release address does not read".to_string())?;
    let body = feed
        .document(&url, ANSWER_BYTES, TIME, &CHECK_HOSTS)
        .map_err(|failed| failed.words())?;
    release::read_latest(&body, release::platform(), &feed.downloads()).map_err(str::to_string)
}

pub async fn job(app: Arc<App>, run: Run) -> Result<Report> {
    // A fresh release can repair an unreadable result.
    let before = kept(&app).await;
    let unchanged = |kept: Kept| Report::done(json!(kept));
    let address = match app.faults.release_feed() {
        ReleaseFeed::Public => LATEST.to_string(),
        ReleaseFeed::At(address) => address,
        ReleaseFeed::Nowhere => return before.map(unchanged),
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
        found = answered => found.unwrap_or_else(|_| Err("the check did not finish".to_string())),
        () = run.stopped() => return before.map(unchanged),
    };
    let at = app.clock.stamp();
    let after = match found {
        Ok(latest) => Kept::found(latest, at),
        Err(message) => {
            tracing::warn!("The check for a new release failed: {message}");
            Kept {
                failed_at: Some(at),
                error: Some(message),
                ..before?
            }
        }
    };
    Ok(unchanged(after))
}
