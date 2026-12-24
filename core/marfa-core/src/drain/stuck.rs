use std::collections::{HashMap, HashSet};

use super::address::{Readiness, held_back, readiness};
use super::classify::{failure_of, rate_limited, tell};
use super::pages::{edge_type, edge_types_replaced};
use super::report::{DrainReport, DrainVerdict};
use super::rows::{self, Standing};
use super::settle::{Settled, move_edits_back, verdict_of};
use crate::error::CoreError;
use crate::http::Answer;
use crate::model::{BlockedReason, LastFailure, QueuedWrite, Verdict, WriteKind};
use crate::store;
use crate::{Core, Result};

// A write that keeps failing alone is tested by sending another: where that gets through it is sent
// once more, and set aside if it fails again (`queue-and-verdicts/stuck-write-resent`).
const ENVIRONMENTAL_STREAK: i64 = 3;

const STREAK_FLOOR_MILLIS: i64 = 5 * 60 * 1000;

pub(super) fn long_enough(streak: &store::Streak) -> bool {
    streak.count >= ENVIRONMENTAL_STREAK
        && store::now_millis() - streak.began_ms >= STREAK_FLOOR_MILLIS
}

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

    pub(super) fn test_got_through(&mut self) {
        self.phase = Phase::Resending;
    }

    // Not released, withdrawn or answered since.
    pub(super) fn same_attempt_as(&self, now: &QueuedWrite) -> bool {
        now.verdict.is_none() && now.idempotency_key == self.key
    }
}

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
        Phase::Testing => match next_test(core, &stuck, all, cursor, tested, standing)? {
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

struct Choice {
    at: usize,
    sent: Option<i64>,
    // For an edge create that unanswered creates ahead of it would replace: the send by which they and the suspect had each first failed.
    replaced_since: Option<i64>,
}

// The write sent least recently, so the test moves through the queue and a stuck write cannot hold it for good
// (`queue-and-verdicts/stuck-write-tested`, `queue-and-verdicts/stuck-write-test-replaced`).
fn next_test(
    core: &Core,
    stuck: &Suspect,
    all: &[QueuedWrite],
    from: usize,
    tested: &HashSet<String>,
    standing: &Standing<'_>,
) -> Result<Option<usize>> {
    let suspected = store::first_failed_send(&*core.conn()?, &stuck.id)?;
    let mut ahead = standing.waiting.clone();
    let mut replaced: HashMap<&str, i64> = HashMap::new();
    let mut ready: Vec<Choice> = Vec::new();
    for (at, queued) in all.iter().enumerate() {
        if standing
            .answers
            .get(&queued.id)
            .and_then(Option::as_ref)
            .is_some()
        {
            continue;
        }
        let conn = core.conn()?;
        if at >= from && !tested.contains(&queued.id) {
            let row = store::queued_write(&conn, &queued.id)?.unwrap_or_else(|| queued.clone());
            if row.verdict.is_none()
                && matches!(
                    readiness(
                        &row,
                        standing.rows,
                        standing.answers,
                        &ahead,
                        standing.landing,
                        held_back(&conn, &row)?,
                    ),
                    Readiness::Ready
                )
                && crate::body::rule::lost_body(&conn, &row)?.is_none()
            {
                ready.push(Choice {
                    at,
                    sent: store::last_sent_seq(&conn, &row.id)?,
                    replaced_since: edge_type(&row)
                        .filter(|_| row.kind == WriteKind::CreateEdge)
                        .and_then(|kind| replaced.get(kind))
                        .copied(),
                });
            }
            // Chosen or not, a later write on the same subject is not sent ahead
            // of it.
            ahead.insert(queued.id.clone());
        }
        for kind in edge_types_replaced(queued) {
            let since = replaced.entry(kind).or_insert(suspected);
            *since = store::first_failed_send(&conn, &queued.id)?.max(*since);
        }
    }
    let others = ready
        .iter()
        .filter(|choice| choice.replaced_since.is_none())
        .map(|choice| choice.sent)
        .min();
    // `None` orders before every number, and the first of equals is taken, so a
    // tie stays in queue order.
    Ok(ready
        .iter()
        .min_by_key(|choice| {
            let waits = choice
                .replaced_since
                .is_some_and(|since| others.is_some_and(|sent| sent <= Some(since)));
            (waits, choice.sent)
        })
        .map(|choice| choice.at))
}

pub(super) fn leave_waiting(stuck: &Suspect, report: &mut DrainReport) {
    report.undelivered += 1;
    if report.unavailable.is_none() {
        report.unavailable = Some(stuck.unavailable.clone());
        report.limited = stuck.limited;
    }
}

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
    store::note_first_failure(&*core.conn()?, &row.id)?;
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
