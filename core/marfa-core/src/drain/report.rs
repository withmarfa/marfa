use serde::Serialize;

use super::classify::held_to_most;
use super::read_back::Unreadable;
use crate::Result;
use crate::error::CoreError;
use crate::model::{Refusal, RowConflict, Verdict, WriteKind};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DrainReport {
    pub answered: usize,
    pub held: usize,
    /// Includes uploads whose bytes cannot be opened, even when set aside.
    pub undelivered: usize,
    /// Writes given a verdict without being sent: refused for a write they waited on or for bytes no longer held, or settled by another write's answer.
    pub unsent: usize,
    /// Writes whose request could not be made, such as a header the transport would not build. Each is counted against its write and waits for the next drain, or is dead at the ceiling. With `answered`, `held`, `undelivered` and `unsent`, every write the pass came to; the writes a refused credential parks are counted in `stopped`.
    pub unmade: usize,
    pub unavailable: Option<String>,
    #[serde(skip)]
    pub limited: bool,
    /// Also holds rows settled without being sent, by another write's answer.
    pub verdicts: Vec<DrainVerdict>,
    /// Set when a refused credential parks the queue. An answer on another
    /// contract ends the drain as an error instead.
    pub stopped: Option<String>,
    #[serde(skip)]
    pub refused_by: Option<Box<crate::error::ServerAnswer>>,
    /// Reported because `credential_refused` alone reads as a key that no
    /// longer works.
    pub unclaimed_sources: Vec<String>,
    /// The longest `Retry-After` of the pass, not the last: a caller waits
    /// once for the whole pass.
    pub retry_after_seconds: Option<u64>,
}

impl DrainReport {
    pub(crate) fn empty() -> DrainReport {
        DrainReport {
            answered: 0,
            held: 0,
            undelivered: 0,
            unsent: 0,
            unmade: 0,
            unavailable: None,
            limited: false,
            verdicts: Vec::new(),
            stopped: None,
            refused_by: None,
            unclaimed_sources: Vec::new(),
            retry_after_seconds: None,
        }
    }

    pub(super) fn unavailable_for(&mut self, why: Unreadable) {
        self.unavailable = Some(why.reason);
        self.limited = why.limited;
        self.waited(why.retry_after_seconds);
    }

    pub(super) fn waited(&mut self, wait: Option<u64>) {
        if let Some(wait) = held_to_most(wait) {
            self.retry_after_seconds =
                Some(self.retry_after_seconds.map_or(wait, |held| held.max(wait)));
        }
    }

    pub(super) fn server_takes_writes(&self) -> bool {
        self.unavailable.is_none() && self.stopped.is_none() && self.retry_after_seconds.is_none()
    }

    pub(super) fn has_nothing_left(&self) -> bool {
        self.server_takes_writes() && self.undelivered == 0 && self.unmade == 0
    }

    pub(crate) fn absorb(&mut self, later: DrainReport) {
        self.answered += later.answered;
        self.unsent += later.unsent;
        self.unmade += later.unmade;
        self.held = later.held;
        self.undelivered = later.undelivered;
        self.unavailable = later.unavailable;
        self.limited = later.limited;
        self.verdicts.extend(later.verdicts);
        self.stopped = later.stopped;
        self.refused_by = later.refused_by;
        for source in later.unclaimed_sources {
            if !self.unclaimed_sources.contains(&source) {
                self.unclaimed_sources.push(source);
            }
        }
        self.retry_after_seconds = self.retry_after_seconds.max(later.retry_after_seconds);
    }
}

#[derive(Debug)]
pub(crate) struct Cut<T = DrainReport> {
    pub error: CoreError,
    pub settled: Box<T>,
}

impl From<CoreError> for Cut {
    fn from(error: CoreError) -> Cut {
        Cut {
            error,
            settled: Box::new(DrainReport::empty()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DrainVerdict {
    pub id: String,
    pub kind: WriteKind,
    /// An edge write's source; otherwise the item written to.
    pub item_id: Option<String>,
    pub edge_id: Option<String>,
    /// `None` where the write was sent and not answered.
    pub verdict: Option<Verdict>,
    pub reason: Option<String>,
    pub refusal: Option<Refusal>,
    pub conflicted_copy_id: Option<String>,
    pub refusals: i64,
    /// Set by either the `Idempotency-Replayed` header or the answer's
    /// `acknowledged`.
    pub replayed: bool,
    pub merged_fields: Vec<String>,
    /// What a `conflicted` row write replaced unseen.
    pub conflicts: Vec<RowConflict>,
}

impl DrainVerdict {
    pub fn outcome(&self) -> Result<Option<crate::model::Outcome>> {
        crate::model::Outcome::of(
            self.verdict,
            self.reason.as_deref(),
            self.conflicted_copy_id.as_deref(),
            self.merged_fields.clone(),
            &self.conflicts,
            self.refusal.as_ref(),
        )
    }
}
