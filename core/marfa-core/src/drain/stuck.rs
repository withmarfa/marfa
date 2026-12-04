//! A write that fails on its own, again and again, while the server may be taking others. It is
//! tested by sending another write: where that gets through, the first is sent once more, and set
//! aside if it fails again (`queue-and-verdicts/stuck-write-resent`).

use std::collections::{HashMap, HashSet};

use super::address::{Readiness, held_back, readiness};
use super::classify::{failure_of, rate_limited, tell};
use super::report::{DrainReport, DrainVerdict};
use super::rows::{self, Standing};
use super::settle::{Settled, move_edits_back, verdict_of};
use crate::error::CoreError;
use crate::http::Answer;
use crate::model::{BlockedReason, LastFailure, QueuedWrite, Verdict, WriteKind};
use crate::store;
use crate::{Core, Result};

const ENVIRONMENTAL_STREAK: i64 = 3;

const STREAK_FLOOR_MILLIS: i64 = 5 * 60 * 1000;

pub(super) fn long_enough(streak: &store::Streak) -> bool {
    streak.count >= ENVIRONMENTAL_STREAK
        && store::now_millis() - streak.began_ms >= STREAK_FLOOR_MILLIS
}

// What the walk comes to a write for.
pub(super) enum Turn {
    Walk,
    // Sent to test the suspect.
    Test,
    // The suspect, sent again after a test got through.
    Resend(Suspect),
}

impl Turn {
    // Where the report holds the verdict this turn's takes the place of.
    pub(super) fn replacing(&self) -> Option<usize> {
        match self {
            Turn::Resend(stuck) => Some(stuck.verdict_at),
            Turn::Walk | Turn::Test => None,
        }
    }
}

enum Phase {
    Testing,
    Resending,
}

pub(super) struct Suspect {
    pub(super) id: String,
    key: String,
    at: usize,
    unavailable: String,
    limited: bool,
    verdict_at: usize,
    phase: Phase,
}

impl Suspect {
    pub(super) fn new(
        row: &QueuedWrite,
        at: usize,
        settled: &Settled,
        report: &DrainReport,
    ) -> Suspect {
        Suspect {
            id: row.id.clone(),
            key: row.idempotency_key.clone(),
            at,
            unavailable: settled.unavailable.clone().unwrap_or_default(),
            limited: settled.limited,
            verdict_at: report
                .verdicts
                .iter()
                .position(|told| told.id == row.id)
                .unwrap_or(report.verdicts.len() - 1),
            phase: Phase::Testing,
        }
    }

    // The one change of phase: a test got through, so the suspect goes again.
    pub(super) fn test_got_through(&mut self) {
        self.phase = Phase::Resending;
    }

    // Not released, withdrawn or answered since.
    pub(super) fn same_attempt_as(&self, now: &QueuedWrite) -> bool {
        now.verdict.is_none() && now.idempotency_key == self.key
    }
}

// The write the suspect calls for next, with its place in the queue: itself again, or one to test it with.
pub(super) fn next_turn(
    core: &Core,
    suspect: &mut Option<Suspect>,
    all: &[QueuedWrite],
    cursor: usize,
    tested: &mut HashSet<String>,
    standing: &Standing<'_>,
    report: &mut DrainReport,
) -> Result<Option<(usize, Turn)>> {
    let Some(stuck) = suspect.take() else {
        return Ok(None);
    };
    match stuck.phase {
        Phase::Resending => Ok(Some((stuck.at, Turn::Resend(stuck)))),
        Phase::Testing => match next_test(core, all, cursor, tested, standing)? {
            Some(at) => {
                *suspect = Some(stuck);
                tested.insert(all[at].id.clone());
                Ok(Some((at, Turn::Test)))
            }
            None => {
                leave_waiting(&stuck, report);
                Ok(None)
            }
        },
    }
}

// The write's streak does not decide, so the test moves through the queue and a stuck write cannot hold it for good.
fn next_test(
    core: &Core,
    all: &[QueuedWrite],
    from: usize,
    tested: &HashSet<String>,
    standing: &Standing<'_>,
) -> Result<Option<usize>> {
    let mut ahead = standing.waiting.clone();
    let mut ready: Vec<(Option<i64>, usize, QueuedWrite)> = Vec::new();
    for (at, candidate) in all.iter().enumerate().skip(from) {
        if tested.contains(&candidate.id)
            || standing
                .answers
                .get(&candidate.id)
                .and_then(Option::as_ref)
                .is_some()
        {
            continue;
        }
        let current = store::queued_write(&*core.conn()?, &candidate.id)?;
        let candidate = current.as_ref().unwrap_or(candidate);
        if candidate.verdict.is_none()
            && matches!(
                readiness(
                    candidate,
                    standing.rows,
                    standing.answers,
                    &ahead,
                    standing.landing,
                    held_back(&*core.conn()?, candidate)?,
                ),
                Readiness::Ready
            )
        {
            let sent = store::last_sent_seq(&*core.conn()?, &candidate.id)?;
            ready.push((sent, at, candidate.clone()));
        }
        // Chosen or not, a later write on the same subject is not sent ahead
        // of it.
        ahead.insert(candidate.id.clone());
    }
    // `None` orders before every number, and the sort is stable, so a tie
    // stays in queue order.
    ready.sort_by_key(|candidate| candidate.0);
    for (_, at, candidate) in ready {
        if crate::body::rule::lost_body(&*core.conn()?, &candidate)?.is_none() {
            return Ok(Some(at));
        }
    }
    Ok(None)
}

pub(super) fn leave_waiting(stuck: &Suspect, report: &mut DrainReport) {
    report.undelivered += 1;
    if report.unavailable.is_none() {
        report.unavailable = Some(stuck.unavailable.clone());
        report.limited = stuck.limited;
    }
}

// What a write's failure for the environment counts toward.
pub(super) enum Met {
    Nothing,
    // Failed long enough on the walk to be tested.
    Stuck,
    // The suspect failed the same way when sent again.
    Again(LastFailure),
}

pub(super) fn count_failure(
    core: &Core,
    row: &QueuedWrite,
    answer: &std::result::Result<Answer, CoreError>,
    turn: &Turn,
) -> Result<Met> {
    let failure = failure_of(answer);
    if rate_limited(answer) {
        store::note_last_failure(&*core.conn()?, &row.id, &failure)?;
        return Ok(Met::Nothing);
    }
    if matches!(turn, Turn::Resend(_)) {
        return Ok(Met::Again(failure));
    }
    let streak = store::count_environmental(&*core.conn()?, &row.id, &failure)?;
    // A write sent to test another that meets the failure as well
    // ends the pass, however long its own run.
    Ok(if matches!(turn, Turn::Walk) && long_enough(&streak) {
        Met::Stuck
    } else {
        Met::Nothing
    })
}

pub(super) fn set_aside(
    core: &Core,
    stuck: &Suspect,
    failure: &LastFailure,
    report: &mut DrainReport,
    answers: &mut HashMap<String, Option<Verdict>>,
) -> Result<()> {
    let set_aside = block_failing_alone(core, &stuck.id, &stuck.key, failure)?;
    for (at, write) in set_aside.iter().enumerate() {
        answers.insert(write.id.clone(), Some(Verdict::Blocked));
        report.answered += 1;
        if at == 0 {
            if let Some(entry) = report.verdicts.get_mut(stuck.verdict_at) {
                *entry = failing_alone(write);
            }
        } else if !tell(report, failing_alone(write)) {
            // Told undelivered when the batch first met the failure this pass.
            report.undelivered = report.undelivered.saturating_sub(1);
        }
    }
    Ok(())
}

pub(super) fn failing_alone(write: &QueuedWrite) -> DrainVerdict {
    verdict_of(
        write,
        &Settled::plain(
            Some(Verdict::Blocked),
            Some(BlockedReason::FailingAlone.as_str().into()),
            write.refusals,
        ),
        None,
    )
}

// A verdict belongs only to the attempt that met the failure.
pub(super) fn block_failing_alone(
    core: &Core,
    id: &str,
    key: &str,
    failure: &LastFailure,
) -> Result<Vec<QueuedWrite>> {
    let mut conn = core.conn()?;
    let tx = conn.transaction()?;
    let Some(row) = store::queued_write(&tx, id)?
        .filter(|row| row.verdict.is_none() && row.idempotency_key == key)
    else {
        return Ok(Vec::new());
    };
    // The server may hold the batch under its key, so its writes stay together.
    let members = if row.kind == WriteKind::WriteRows {
        rows::joined(&tx, &row.id)?
    } else {
        Vec::new()
    };
    store::note_last_failure(&tx, &row.id, failure)?;
    for write in std::iter::once(&row).chain(&members) {
        store::record_verdict(
            &tx,
            &write.id,
            &store::Answered {
                verdict: Verdict::Blocked,
                reason: Some(BlockedReason::FailingAlone.as_str()),
                answer: None,
                conflicted_copy_id: None,
            },
        )?;
    }
    // The later edit read this edit's optimistic fields, which will not reach
    // the server until a person releases it.
    move_edits_back(&tx, &row)?;
    crate::row_writes::flush(&tx)?;
    let mut set_aside = Vec::with_capacity(members.len() + 1);
    for write in std::iter::once(&row).chain(&members) {
        set_aside.push(store::queued_write(&tx, &write.id)?.unwrap_or_else(|| write.clone()));
    }
    tx.commit()?;
    Ok(set_aside)
}
