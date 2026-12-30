//! A command that waits out the server's limit runs its work again after each wait. These say what one turn met, and add the turns up into one report.

use std::collections::HashSet;

use serde::Serialize;

use super::{
    CaughtPull, CaughtUp, Drained, FirstSync, Flagged, Folder, PullReport, Restored, ScanReport,
    SendReport, SettingsFileReport, Settled, SyncReport, Synced,
};
use crate::error::CoreError;
use crate::model::{BlockedReason, HydrateReport};
use crate::{Result, store};

/// A limit the server set on this device's requests, which ended the step that met it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Limited {
    /// The wait the server named, held to 300 seconds; `None` where it named none.
    pub retry_after_seconds: Option<u64>,
}

impl Limited {
    /// `None` where the error is not the server's own `429`, which names its contract.
    pub fn by(error: &CoreError) -> Option<Limited> {
        error.is_limit_named().then(|| Limited {
            retry_after_seconds: error.retry_after().map(|wait| wait.as_secs()),
        })
    }
}

/// How far the folder's store has come with what the server answered. Two that differ show that something got through between them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Progress {
    cursor: Option<String>,
    hydration: Option<String>,
    replay: Option<store::LogPosition>,
    owed_reads: usize,
    unchecked_writes: usize,
    judged: usize,
    descents_broken: usize,
}

impl Folder {
    pub fn progress(&self) -> Result<Progress> {
        let conn = self.core.conn()?;
        Ok(Progress {
            cursor: store::meta_get(&conn, store::META_EVENT_CURSOR)?,
            hydration: store::meta_get(&conn, store::META_HYDRATE_RESUME)?,
            replay: store::log_position(&conn)?,
            owed_reads: store::owed_read_backs(&conn)?.len(),
            unchecked_writes: store::restored::unseen_count(&conn)?,
            judged: store::restored::judged_count(&conn)?,
            descents_broken: super::descent::broken_count(&conn)?,
        })
    }
}

/// The report of a folder's work that may be run again once the server takes requests.
pub trait Turn {
    /// The limit that kept this turn from finishing.
    fn limited(&self) -> Option<Limited> {
        None
    }

    /// Whether the server answered a write or a file's bytes. What only the store shows is in [`Progress`].
    fn got_through(&self) -> bool {
        true
    }

    /// Takes in the next turn: what happened adds up, and what stands is as the later turn left it.
    fn absorb(&mut self, later: Self);
}

impl Turn for HydrateReport {
    fn absorb(&mut self, later: Self) {
        *self = later;
    }
}

impl Turn for Option<FirstSync> {
    fn absorb(&mut self, later: Self) {
        *self = later;
    }
}

impl Turn for Synced {
    fn limited(&self) -> Option<Limited> {
        match self {
            Synced::Done(report) => report.limited(),
            Synced::Waiting(_) => None,
        }
    }

    fn got_through(&self) -> bool {
        match self {
            Synced::Done(report) => report.got_through(),
            Synced::Waiting(_) => true,
        }
    }

    fn absorb(&mut self, later: Self) {
        match (self, later) {
            (Synced::Done(report), Synced::Done(later)) => report.absorb(*later),
            (this, later) => *this = later,
        }
    }
}

impl Turn for SyncReport {
    fn limited(&self) -> Option<Limited> {
        // The last step first: its wait is the one still running.
        self.pull
            .as_ref()
            .and_then(Turn::limited)
            .or_else(|| self.catch_up.as_ref().err().and_then(Limited::by))
            .or_else(|| self.drain.limited())
            .or(self.scan.limited)
    }

    fn got_through(&self) -> bool {
        self.drain.got_through() || self.pull.as_ref().is_some_and(Turn::got_through)
    }

    fn absorb(&mut self, later: Self) {
        let earlier = std::mem::replace(self, later);
        self.hydrated = self.hydrated.take().or(earlier.hydrated);
        self.rebuilt = self.rebuilt.take().or(earlier.rebuilt);
        self.beneath = self.beneath.take().or(earlier.beneath);
        self.settings.absorb(&earlier.settings);
        // The pull tells every hold again.
        self.scan.follow(earlier.scan, &HashSet::new());
        self.drain.follow(earlier.drain);
        self.scan.untrash(&mut self.drain);
        follow_caught(&mut self.catch_up, earlier.catch_up);
        match (&mut self.pull, earlier.pull) {
            (Some(pull), Some(earlier)) => pull.follow(&earlier),
            (none, earlier) => *none = none.take().or(earlier),
        }
    }
}

impl Turn for SendReport {
    fn limited(&self) -> Option<Limited> {
        self.drain.limited().or(self.scan.limited)
    }

    fn got_through(&self) -> bool {
        self.drain.got_through()
    }

    fn absorb(&mut self, later: Self) {
        let earlier = std::mem::replace(self, later);
        self.hydrated = self.hydrated.take().or(earlier.hydrated);
        self.rebuilt = self.rebuilt.take().or(earlier.rebuilt);
        self.settings.absorb(&earlier.settings);
        self.scan.follow(earlier.scan, &self.standing);
        self.drain.follow(earlier.drain);
        self.scan.untrash(&mut self.drain);
    }
}

impl Turn for CaughtPull {
    fn limited(&self) -> Option<Limited> {
        self.pull
            .limited
            .or_else(|| self.catch_up.as_ref().err().and_then(Limited::by))
    }

    fn got_through(&self) -> bool {
        self.pull.got_through()
    }

    fn absorb(&mut self, later: Self) {
        let earlier = std::mem::replace(self, later);
        follow_caught(&mut self.catch_up, earlier.catch_up);
        self.pull.follow(&earlier.pull);
    }
}

impl Turn for PullReport {
    fn limited(&self) -> Option<Limited> {
        self.limited
    }

    fn got_through(&self) -> bool {
        self.written + self.rewritten + self.moved + self.removed > 0
    }

    fn absorb(&mut self, later: Self) {
        let earlier = std::mem::replace(self, later);
        self.follow(&earlier);
    }
}

impl Turn for Restored {
    fn limited(&self) -> Option<Limited> {
        self.pull.limited
    }

    fn got_through(&self) -> bool {
        self.pull.got_through()
    }

    fn absorb(&mut self, later: Self) {
        let earlier = std::mem::replace(self, later);
        self.put_back += earlier.put_back;
        self.restored += earlier.restored;
        self.moved.extend(earlier.moved);
        self.unsure.extend(earlier.unsure);
        self.pull.follow(&earlier.pull);
    }
}

impl Turn for Settled {
    fn limited(&self) -> Option<Limited> {
        self.limited
    }

    fn got_through(&self) -> bool {
        !self.written_back.is_empty()
    }

    fn absorb(&mut self, later: Self) {
        self.written_back.extend(later.written_back);
        self.not_written_back = later.not_written_back;
        self.flagged.extend(later.flagged);
        self.limited = later.limited;
    }
}

impl Flagged {
    /// Whether the flag tells what a pass did, which no later pass says again, rather than how the file stands.
    fn told_once(&self) -> bool {
        matches!(self.flag, "kept" | "behind")
    }
}

pub(super) fn tell_first(flagged: &mut Vec<Flagged>, earlier: Vec<Flagged>) {
    flagged.retain(|file| {
        !earlier
            .iter()
            .any(|told| told.path == file.path && told.flag == file.flag)
    });
    flagged.splice(0..0, earlier);
}

impl ScanReport {
    // A file the earlier scan queued is unchanged or waiting in this one, so those two counts stay the earlier's. `standing` names the files that are held still, which a scan tells only when it reads them.
    fn follow(&mut self, mut earlier: ScanReport, standing: &HashSet<String>) {
        self.created += earlier.created;
        self.updated += earlier.updated;
        self.renamed += earlier.renamed;
        self.deleted += earlier.deleted;
        self.moved_away += earlier.moved_away;
        self.requeued += earlier.requeued;
        // `folder-setup/own-write-unread`: a turn that ends there has read no file.
        let read = earlier.created + earlier.updated + earlier.unchanged + earlier.waiting > 0;
        if read {
            self.unchanged = earlier.unchanged;
            self.waiting = earlier.waiting;
        }
        self.trashed.splice(0..0, earlier.trashed);
        self.trashed_items.splice(0..0, earlier.trashed_items);
        earlier.flagged.retain(|file| {
            file.told_once()
                || standing.contains(&file.path)
                    && !self.flagged.iter().any(|now| now.path == file.path)
        });
        tell_first(&mut self.flagged, earlier.flagged);
        tell_first(&mut self.warnings, earlier.warnings);
        self.embeds.retain(|embed| !earlier.embeds.contains(embed));
        self.embeds.splice(0..0, earlier.embeds);
        if !self.lookup_answered {
            self.lookup_refused = self.lookup_refused.take().or(earlier.lookup_refused);
        }
    }
}

impl SettingsFileReport {
    fn absorb(&mut self, earlier: &SettingsFileReport) {
        self.sent |= earlier.sent;
        self.written |= earlier.written;
    }
}

impl Drained {
    // Every drain sends a write again that lacks a grant, so its refusal is no progress.
    fn got_through(&self) -> bool {
        let lacks = BlockedReason::CredentialRefused.as_str();
        let verdicts = self.report.verdicts.iter();
        let refused = verdicts.filter(|verdict| verdict.reason.as_deref() == Some(lacks));
        self.report.answered > refused.count()
    }

    fn limited(&self) -> Option<Limited> {
        self.report
            .limited
            .then_some(Limited {
                retry_after_seconds: self.report.retry_after_seconds,
            })
            .or(self.judging.limited)
    }

    pub(super) fn follow(&mut self, mut earlier: Drained) {
        let wait = self.report.retry_after_seconds;
        let judging = std::mem::take(&mut self.judging);
        let told: HashSet<&str> = self
            .report
            .verdicts
            .iter()
            .map(|verdict| verdict.id.as_str())
            .collect();
        earlier
            .report
            .verdicts
            .retain(|verdict| !told.contains(verdict.id.as_str()));
        self.flagged.retain(|file| !earlier.flagged.contains(file));
        earlier.absorb(std::mem::replace(
            self,
            Drained {
                report: crate::DrainReport::empty(),
                gave_way: 0,
                withdrawn: Default::default(),
                flagged: Vec::new(),
                judging: Default::default(),
            },
        ));
        *self = earlier;
        self.report.retry_after_seconds = wait;
        self.judging = judging;
    }
}

impl PullReport {
    /// What the pull says of a file and no later one says again: where it kept a person's file.
    pub fn told_once(&self) -> Vec<Flagged> {
        let told = self.flagged.iter().filter(|file| file.told_once());
        told.cloned().collect()
    }

    fn follow(&mut self, earlier: &PullReport) {
        self.unchanged = self
            .unchanged
            .saturating_sub(earlier.written + earlier.rewritten);
        self.add_writes(earlier);
        self.settings.absorb(&earlier.settings);
    }
}

fn follow_caught(
    caught: &mut std::result::Result<CaughtUp, CoreError>,
    earlier: std::result::Result<CaughtUp, CoreError>,
) {
    let (Ok(caught), Ok(earlier)) = (caught, earlier) else {
        return;
    };
    caught.hydrated = caught.hydrated.take().or(earlier.hydrated);
    match (&mut caught.caught_up, earlier.caught_up) {
        (Some(caught), Some(earlier)) => {
            caught.applied += earlier.applied;
            caught.skipped += earlier.skipped;
            caught.read_only_held += earlier.read_only_held;
            caught.catalog_changed |= earlier.catalog_changed;
            caught.tables.whole += earlier.tables.whole;
            caught.tables.pages += earlier.tables.pages;
            caught.tables.rows += earlier.tables.rows;
            for table in earlier.changed_tables {
                if !caught.changed_tables.contains(&table) {
                    caught.changed_tables.push(table);
                }
            }
        }
        (none, earlier) => *none = none.take().or(earlier),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drain::DrainVerdict;
    use crate::model::{Verdict, WriteKind};

    fn limited_error() -> CoreError {
        CoreError::RateLimited {
            code: "rate_limited".into(),
            message: "Too many requests".into(),
            retry_after_seconds: Some(30),
            details: None,
            request_id: None,
        }
    }

    fn told(id: &str, verdict: Option<Verdict>) -> DrainVerdict {
        DrainVerdict {
            id: id.into(),
            kind: WriteKind::CreateItem,
            item_id: None,
            edge_id: None,
            verdict,
            reason: None,
            refusal: None,
            conflicted_copy_id: None,
            refusals: 0,
            replayed: false,
            merged_fields: Vec::new(),
            conflicts: Vec::new(),
        }
    }

    fn flag(path: &str, flag: &'static str, reason: &str) -> Flagged {
        Flagged {
            path: path.into(),
            flag,
            reason: reason.into(),
            item: None,
            over_limit: false,
        }
    }

    fn flags(flagged: &[Flagged]) -> Vec<(&str, &str, &str)> {
        flagged
            .iter()
            .map(|file| (file.path.as_str(), file.flag, file.reason.as_str()))
            .collect()
    }

    fn turn(answered: &[&str], scan: ScanReport, pull: PullReport) -> SyncReport {
        let mut report = crate::DrainReport::empty();
        report.answered = answered.len();
        report.verdicts = answered
            .iter()
            .map(|id| told(id, Some(Verdict::Accepted)))
            .collect();
        SyncReport {
            hydrated: None,
            settings: SettingsFileReport::default(),
            scan,
            drain: Drained {
                report,
                gave_way: 0,
                withdrawn: Default::default(),
                flagged: Vec::new(),
                judging: Default::default(),
            },
            beneath: None,
            rebuilt: None,
            catch_up: Ok(CaughtUp {
                caught_up: None,
                hydrated: None,
            }),
            pull: Some(pull),
        }
    }

    #[test]
    fn turns_add_up_to_what_one_sync_with_no_limit_would_report() {
        let mut first = turn(
            &["one"],
            ScanReport {
                created: 3,
                unchanged: 5,
                ..ScanReport::default()
            },
            PullReport {
                written: 2,
                absent: 4,
                unchanged: 5,
                limited: Some(Limited {
                    retry_after_seconds: Some(30),
                }),
                ..PullReport::default()
            },
        );
        first.drain.report.verdicts.push(told("two", None));
        first.drain.report.undelivered = 2;
        first.drain.report.limited = true;
        first.drain.report.retry_after_seconds = Some(31);
        first.catch_up = Err(limited_error());
        assert!(first.limited().is_some() && first.got_through());
        let second = turn(
            &["two", "three"],
            ScanReport {
                unchanged: 6,
                waiting: 2,
                ..ScanReport::default()
            },
            PullReport {
                written: 4,
                unchanged: 7,
                ..PullReport::default()
            },
        );

        first.absorb(second);

        assert_eq!(first.limited(), None);
        assert_eq!(
            (first.scan.created, first.scan.unchanged, first.scan.waiting),
            (3, 5, 0),
            "a file the first turn queued was counted twice"
        );
        let drain = &first.drain.report;
        assert_eq!(
            (drain.answered, drain.undelivered, drain.retry_after_seconds),
            (3, 0, None)
        );
        let verdicts: Vec<_> = drain
            .verdicts
            .iter()
            .map(|told| (told.id.as_str(), told.verdict))
            .collect();
        assert_eq!(
            verdicts,
            ["one", "two", "three"].map(|id| (id, Some(Verdict::Accepted))),
            "a write sent in both turns kept the first one's lack of an answer"
        );
        assert!(first.catch_up.is_ok());
        let pull = first.pull.unwrap();
        assert_eq!((pull.written, pull.absent, pull.unchanged), (6, 0, 5));
    }

    #[test]
    fn a_turn_that_read_no_file_leaves_the_counts_of_files_to_the_next() {
        let unread = || turn(&[], ScanReport::default(), PullReport::default());
        let read = turn(
            &["one"],
            ScanReport {
                created: 1,
                unchanged: 5,
                waiting: 2,
                ..ScanReport::default()
            },
            PullReport::default(),
        );
        let mut report = unread();
        report.absorb(read);
        report.absorb(unread());
        assert_eq!(
            (
                report.scan.created,
                report.scan.unchanged,
                report.scan.waiting
            ),
            (1, 5, 2)
        );
    }

    #[test]
    fn a_notice_told_once_stays_in_the_report_and_one_of_how_a_file_stands_is_the_last_turn_s() {
        let first = turn(
            &[],
            ScanReport {
                flagged: vec![
                    flag("Old.md", "behind", "a tag not added"),
                    flag("Moved.md", "kept", "moved aside"),
                    flag("Later.md", "waiting", "a removal waits"),
                ],
                warnings: vec![flag("Big.md", "size", "near the limit")],
                embeds: vec![flag("Host.md", "embed", "a path outside")],
                lookup_refused: Some("no title lookup".into()),
                ..ScanReport::default()
            },
            PullReport {
                flagged: vec![
                    flag("Two (2).md", "kept", "a second save"),
                    flag("image.png", "absent", "the limit"),
                ],
                ..PullReport::default()
            },
        );
        let second = turn(
            &[],
            ScanReport {
                // A scan names every file still under a kept name, without the reason the first told.
                flagged: vec![flag("Moved.md", "kept", "left from before")],
                embeds: vec![flag("Host.md", "embed", "a path outside")],
                ..ScanReport::default()
            },
            PullReport::default(),
        );
        let mut report = first;
        report.absorb(second);

        assert_eq!(
            flags(&report.scan.flagged),
            [
                ("Old.md", "behind", "a tag not added"),
                ("Moved.md", "kept", "moved aside")
            ]
        );
        assert_eq!(report.scan.warnings.len(), 1);
        assert_eq!(report.scan.embeds.len(), 1);
        assert!(report.scan.lookup_refused.is_some());
        assert_eq!(
            flags(&report.pull.unwrap().flagged),
            [("Two (2).md", "kept", "a second save")]
        );
    }

    #[test]
    fn a_send_only_report_keeps_the_flag_of_a_file_still_held_and_lets_go_of_one_that_is_not() {
        let sent = |flagged, standing: &[&str]| SendReport {
            hydrated: None,
            settings: SettingsFileReport::default(),
            scan: ScanReport {
                flagged,
                ..ScanReport::default()
            },
            drain: turn(&[], ScanReport::default(), PullReport::default()).drain,
            rebuilt: None,
            standing: standing.iter().map(|path| path.to_string()).collect(),
        };
        let mut report = sent(
            vec![
                flag("Refused.md", "refused", "a tag too long"),
                flag("Waits.md", "refused", "a name matches no item"),
            ],
            &["Refused.md", "Waits.md"],
        );
        report.absorb(sent(Vec::new(), &["Refused.md"]));
        assert_eq!(
            flags(&report.scan.flagged),
            [("Refused.md", "refused", "a tag too long")]
        );
    }

    #[test]
    fn a_turn_names_the_wait_of_the_last_step_the_limit_ended() {
        let named = |seconds| {
            Some(Limited {
                retry_after_seconds: Some(seconds),
            })
        };
        let mut report = turn(&[], ScanReport::default(), PullReport::default());
        assert_eq!(report.limited(), None);
        assert!(!report.got_through());
        report.drain.report.limited = true;
        report.drain.report.retry_after_seconds = Some(50);
        assert_eq!(report.limited(), named(50));
        report.catch_up = Err(limited_error());
        assert_eq!(report.limited(), named(30));
        report.pull = Some(PullReport {
            limited: named(20),
            ..PullReport::default()
        });
        assert_eq!(report.limited(), named(20));
        // Another trouble than the server's own limit is not waited out.
        let mut unreached = turn(&[], ScanReport::default(), PullReport::default());
        unreached.catch_up = Err(CoreError::Network("down".into()));
        unreached.drain.report.unavailable = Some("down".into());
        assert_eq!(unreached.limited(), None);
    }
}
