use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use super::address::{Readiness, held_back, readiness};
use super::classify::put_verdict;
use super::lookups::Lookups;
use super::read_back::changes_reach;
use super::send::{Pass, refuse_unsent};
use super::settle::{Settled, verdict_of};
use super::stuck::{Suspect, Turn, leave_waiting, next_turn};
use super::{judged, pages, rows};
use crate::Result;
use crate::model::{BlockedReason, QueuedWrite, Verdict};
use crate::store;

// `queue-and-verdicts/page-sent-as-uploads-go`.
const ROUND_UPLOADS: usize = 500;
const ROUND: Duration = Duration::from_secs(5 * 60);

// Where the walk goes when a write is not carried to its next step.
pub(super) enum Flow {
    Next,
    End,
}

pub(super) type Step<T> = Result<std::result::Result<T, Flow>>;

macro_rules! step {
    ($step:expr) => {
        match $step {
            Ok(value) => value,
            Err(flow) => return Ok(Err(flow)),
        }
    };
}

// `row` is read again where deciding the body changed it, so the answer is taken as the answer to what was sent.
pub(super) struct Going {
    pub(super) row: QueuedWrite,
    pub(super) batched: Vec<QueuedWrite>,
    pub(super) payload: String,
    pub(super) body: serde_json::Value,
    pub(super) named: super::address::Named,
}

// `all` and `rows` are the queue as the pass began; `answers` is what it has decided since.
pub(super) struct Walk<'a> {
    pub(super) all: &'a [QueuedWrite],
    pub(super) rows: &'a HashMap<&'a str, &'a QueuedWrite>,
    pub(super) answers: HashMap<String, Option<Verdict>>,
    pub(super) landing: HashMap<String, String>,
    // Sent and unanswered, or held, this pass. A write to the same subject
    // behind one waits for the next pass: once sent under its key, a body
    // cannot be moved onto the answer ahead of it.
    pub(super) waiting: HashSet<String>,
    pub(super) lookups: Lookups,
    pub(super) suspect: Option<Suspect>,
    pub(super) tested: HashSet<String>,
    pub(super) cursor: usize,
    pub(super) uploads: usize,
    // Creates held for the pass after this one.
    deferred: HashSet<String>,
    runs: pages::Runs<'a>,
}

pub(super) fn send_waiting(pass: &mut Pass<'_>) -> Result<()> {
    let all = store::queued_writes(&*pass.core.conn()?)?;
    let rows: HashMap<&str, &QueuedWrite> = all.iter().map(|row| (row.id.as_str(), row)).collect();
    let mut walk = Walk {
        all: &all,
        rows: &rows,
        answers: all
            .iter()
            .map(|row| (row.id.clone(), row.verdict))
            .collect(),
        landing: store::pending_landings(&*pass.core.conn()?)?,
        // `unblock_self_clearing` leaves a later pass the writes the first met
        // a refused credential with.
        waiting: all
            .iter()
            .filter(|row| row.blocked_reason() == Some(BlockedReason::CredentialRefused))
            .map(|row| row.id.clone())
            .chain(pass.reach.unanswered.iter().cloned())
            .collect(),
        lookups: Lookups::new(),
        suspect: None,
        tested: pass.reach.unanswered.clone(),
        cursor: 0,
        uploads: 0,
        deferred: HashSet::new(),
        runs: pages::Runs::default(),
    };
    walk.send_pages(pass)?;
    let began = crate::clock::now();
    loop {
        crate::catch_up::refuse_if_stopped(pass.stop)?;
        if pass.report.stopped.is_some() {
            break;
        }
        if !walk.deferred.is_empty() && walk.round_over(pass, began) {
            pass.reach.cut_short = true;
            break;
        }
        if let Err(Flow::End) = walk.turn(pass)? {
            break;
        }
    }
    // The rest of the queue is the next pass's to send.
    let reached = all[..walk.cursor].iter().map(|row| row.id.as_str());
    pass.reach.unanswered = reached
        .chain(walk.tested.iter().map(String::as_str))
        .chain(walk.waiting.iter().map(String::as_str))
        .filter(|id| matches!(walk.answers.get(*id), Some(None)) && !walk.deferred.contains(*id))
        .map(str::to_string)
        .collect();
    Ok(())
}

impl Walk<'_> {
    fn send_pages(&mut self, pass: &mut Pass<'_>) -> Result<()> {
        if pass.report.unavailable.is_some() || pass.reach.changed() {
            return Ok(());
        }
        // No pass follows one that changes the reach, so what it held back would wait for the next drain.
        let defer = !pass.reach.closing
            && !self
                .all
                .iter()
                .any(|row| matches!(self.answers.get(&row.id), Some(None)) && changes_reach(row));
        let (deferred, runs) = pages::send(
            pass,
            &mut pages::Standing {
                all: self.all,
                rows: self.rows,
                answers: &mut self.answers,
                landing: &self.landing,
            },
            defer,
        )?;
        self.runs = runs;
        self.defer(pass, deferred);
        Ok(())
    }

    fn send_run(&mut self, pass: &mut Pass<'_>, first: &str) -> Result<bool> {
        let sent = self.runs.send_from(
            first,
            pass,
            &mut pages::Standing {
                all: self.all,
                rows: self.rows,
                answers: &mut self.answers,
                landing: &self.landing,
            },
        )?;
        let Some(deferred) = sent else {
            return Ok(false);
        };
        self.defer(pass, deferred);
        Ok(true)
    }

    fn defer(&mut self, pass: &mut Pass<'_>, creates: HashSet<String>) {
        self.tested.extend(creates.iter().cloned());
        self.waiting.extend(creates.iter().cloned());
        self.deferred.extend(creates);
        pass.reach.deferred = self.deferred.len();
    }

    // Only where the next pass is sure to run: what this one did not come to is
    // counted there.
    fn round_over(&self, pass: &Pass<'_>, began: Instant) -> bool {
        let due = self.uploads >= ROUND_UPLOADS
            || (self.uploads > 0 && crate::clock::now().saturating_duration_since(began) >= ROUND);
        due && self.suspect.is_none() && pass.report.server_takes_writes() && !pass.reach.changed()
    }

    fn turn(&mut self, pass: &mut Pass<'_>) -> Step<()> {
        let (row, turn) = step!(self.choose(pass)?);
        let row = step!(self.read_again(pass, row, &turn)?);
        step!(self.admit(pass, &row, &turn)?);
        let batched = self.batch(pass, &row)?;
        let going = step!(self.decide_body(pass, row, batched, &turn)?);
        let sendable = step!(self.open(pass, &going, &turn)?);
        let judgment = step!(self.judge(pass, &going, &sendable, &turn)?);
        let sent = step!(self.dispatch(pass, &going, sendable, judgment, &turn)?);
        self.take(pass, &going, sent, &turn)
    }

    fn choose(&mut self, pass: &mut Pass<'_>) -> Step<(QueuedWrite, Turn)> {
        if pass.report.unavailable.is_some()
            && let Some(stuck) = self.suspect.take()
        {
            leave_waiting(&stuck, pass.report);
        }
        let standing = rows::Standing {
            rows: self.rows,
            answers: &self.answers,
            waiting: &self.waiting,
            landing: &self.landing,
        };
        if let Some((at, turn)) = next_turn(
            pass.core,
            &mut self.suspect,
            self.all,
            self.cursor,
            &mut self.tested,
            &standing,
            pass.report,
        )? {
            return Ok(Ok((self.all[at].clone(), turn)));
        }
        let Some(row) = self.all.get(self.cursor) else {
            return Ok(Err(Flow::End));
        };
        if self.send_run(pass, &row.id)? {
            return Ok(Err(Flow::Next));
        }
        self.cursor += 1;
        if self.tested.contains(&row.id) {
            return Ok(Err(Flow::Next));
        }
        Ok(Ok((row.clone(), Turn::Walk)))
    }

    // Read again: an earlier answer this pass can have moved the row onto
    // the one a create landed on.
    fn read_again(
        &mut self,
        pass: &mut Pass<'_>,
        row: QueuedWrite,
        turn: &Turn,
    ) -> Step<QueuedWrite> {
        if self.answers.get(&row.id).and_then(Option::as_ref).is_some() {
            return Ok(Err(Flow::Next));
        }
        if let Turn::Resend(stuck) = turn {
            // Released, withdrawn or answered while the test was out: not the same attempt any more, so nothing is sent for it.
            let same = store::queued_write(&*pass.core.conn()?, &row.id)?
                .is_some_and(|now| stuck.same_attempt_as(&now));
            if !same {
                return Ok(Err(Flow::Next));
            }
        }
        let current = store::queued_write(&*pass.core.conn()?, &row.id)?;
        let answered = current.as_ref().and_then(|now| now.verdict);
        let row = current.unwrap_or(row);
        if row.batched_with.is_some() {
            return Ok(Err(Flow::Next));
        }
        let Some(answered) = answered else {
            return Ok(Ok(row));
        };
        if answered == Verdict::Blocked {
            self.waiting.insert(row.id.clone());
        }
        self.answers.insert(row.id.clone(), Some(answered));
        if answered != Verdict::Blocked {
            pass.report.unsent += 1;
            put_verdict(
                pass.report,
                turn.replacing(),
                verdict_of(
                    &row,
                    &Settled::plain(Some(answered), row.reason.clone(), row.refusals),
                    None,
                ),
            );
        }
        Ok(Err(Flow::Next))
    }

    pub(super) fn postpone(&mut self, pass: &mut Pass<'_>, id: &str) {
        self.waiting.insert(id.to_string());
        pass.report.undelivered += 1;
    }

    fn admit(&mut self, pass: &mut Pass<'_>, row: &QueuedWrite, turn: &Turn) -> Step<()> {
        let waits = held_back(&*pass.core.conn()?, row)?;
        let ready = match readiness(
            row,
            self.rows,
            &self.answers,
            &self.waiting,
            &self.landing,
            waits,
        ) {
            Readiness::Ready => match crate::body::rule::lost_body(&*pass.core.conn()?, row)? {
                Some(reason) => Readiness::RefusedWith(reason),
                None => Readiness::Ready,
            },
            other => other,
        };
        // Ready when first sent this pass: what changed since is not for a send again to decide, so it waits as it was.
        if let Turn::Resend(stuck) = turn
            && !matches!(ready, Readiness::Ready)
        {
            leave_waiting(stuck, pass.report);
            return Ok(Err(Flow::Next));
        }
        match ready {
            Readiness::Held => self.hold(pass, row)?,
            _ if pass.report.unavailable.is_some() => self.postpone(pass, &row.id),
            Readiness::RefusedWith(_) | Readiness::Ready if !pass.confirm()? => {
                self.postpone(pass, &row.id)
            }
            Readiness::RefusedWith(reason) => {
                refuse_unsent(pass, row, reason, None, turn.replacing())?;
                self.answers.insert(row.id.clone(), Some(Verdict::Refused));
            }
            Readiness::Ready => return Ok(Ok(())),
        }
        Ok(Err(Flow::Next))
    }

    // Decided on the verdicts read when the pass began, which a withdraw or a
    // discard since may have answered, or a hydration from another instance
    // blocked (`device/queue-other-instance-held`): their verdict stands.
    fn hold(&mut self, pass: &mut Pass<'_>, row: &QueuedWrite) -> Result<()> {
        #[cfg(debug_assertions)]
        crate::fault::hold(|| format!("drain-holding:{}", row.id));
        let mut conn = pass.core.conn()?;
        let tx = conn.transaction()?;
        let now = store::queued_write(&tx, &row.id)?;
        match now.as_ref().map(|now| (now.verdict, now.reason.as_deref())) {
            None => return Ok(()),
            Some((None, _))
            | Some((Some(Verdict::Blocked), Some(crate::model::AWAITING_DEPENDENCY))) => {}
            Some((answered, _)) => {
                if answered == Some(Verdict::Blocked) {
                    self.waiting.insert(row.id.clone());
                }
                self.answers.insert(row.id.clone(), answered);
                return Ok(());
            }
        }
        store::record_verdict(
            &tx,
            &row.id,
            &store::Answered {
                verdict: Verdict::Blocked,
                reason: Some(crate::model::AWAITING_DEPENDENCY),
                answer: None,
                conflicted_copy_id: None,
            },
        )?;
        tx.commit()?;
        self.answers.insert(row.id.clone(), Some(Verdict::Blocked));
        self.waiting.insert(row.id.clone());
        pass.report.held += 1;
        Ok(())
    }

    fn batch(&mut self, pass: &mut Pass<'_>, row: &QueuedWrite) -> Result<Vec<QueuedWrite>> {
        let after = self
            .all
            .iter()
            .position(|queued| queued.id == row.id)
            .map_or(&self.all[..0], |at| &self.all[at + 1..]);
        let batched = rows::gather(
            pass.core,
            row,
            after,
            &rows::Standing {
                rows: self.rows,
                answers: &self.answers,
                waiting: &self.waiting,
                landing: &self.landing,
            },
        )?;
        // Here rather than as the drain starts, so writes queued ahead are not held.
        if !*pass.caught_up {
            let conn = pass.core.conn()?;
            let mut judging = judged(&conn, row)?;
            for joined in &batched {
                judging = judging || judged(&conn, joined)?;
            }
            drop(conn);
            if judging {
                *pass.caught_up = true;
                pass.core.catch_up_before_rows(pass.stop)?;
            }
        }
        Ok(batched)
    }
}

pub(super) use step;
