use super::classify::{
    Classified, classify, failure_of, not_the_writes, print_unfilled, put_verdict, refine,
    refused_when_moved, tell,
};
use super::ends::{Failed, ends_taking_an_answer, failed};
use super::outgoing::Sent;
use super::read_back::Unreadable;
use super::resend::{self, Judged};
use super::rows;
use super::send::{Pass, answer_fault, park_for_credential};
use super::settle::{
    Settled, committed, finish_counted, found_answer, receipt_key, settle, verdict_of,
};
use super::stuck::{Met, Suspect, Turn, count_failure, set_aside};
use super::walk::{Flow, Going, Step, Walk, step};
use crate::http::Answer;
use crate::model::{BlockedReason, QueuedWrite, Verdict, WriteKind};
use crate::store;
use crate::{Core, Result, telemetry};

impl Walk<'_> {
    pub(super) fn take(
        &mut self,
        pass: &mut Pass<'_>,
        going: &Going,
        sent: Sent,
        turn: &Turn,
    ) -> Step<()> {
        let row = &going.row;
        let sent = step!(self.landed_before(pass, going, sent)?);
        if let Ok(answer) = &sent.answer {
            pass.report.waited(answer.retry_after_seconds);
        }
        let kept = if sent.applied {
            None
        } else {
            crate::kept_rows::answered(pass.core, row, &sent.answer)?
        };
        if let Some(kept) = kept {
            let verdict = match kept {
                crate::kept_rows::Answered::Done => Verdict::Accepted,
                crate::kept_rows::Answered::Blocked => Verdict::Blocked,
            };
            self.answers.insert(row.id.clone(), Some(verdict));
            pass.report.answered += 1;
            return Ok(Err(Flow::Next));
        }
        if !sent.applied && print_unfilled(&*pass.core.conn()?, row, &sent.answer)? {
            let mut conn = pass.core.conn()?;
            let tx = conn.transaction()?;
            // The server keeps the refusal under the key it was sent with.
            crate::row_writes::spend_key(&tx, &row.id)?;
            store::mark_unsent(&tx, &row.id)?;
            store::note_last_failure(&tx, &row.id, &failure_of(&sent.answer))?;
            tx.commit()?;
            drop(conn);
            self.postpone(pass, &row.id);
            return Ok(Err(Flow::Next));
        }
        let recovered = if sent.applied {
            crate::recovery::Answered::Ordinary
        } else {
            match crate::recovery::answered(pass.core, pass.http, pass.stop, row, &sent.answer)? {
                crate::recovery::Answered::Ordinary => {
                    crate::recovery::copy_answered(pass.core, row, &sent.answer)?
                }
                recovered => recovered,
            }
        };
        match recovered {
            crate::recovery::Answered::Again => {
                self.postpone(pass, &row.id);
                return Ok(Err(Flow::Next));
            }
            crate::recovery::Answered::Copied => {
                self.answers
                    .insert(row.id.clone(), Some(Verdict::Conflicted));
                pass.report.answered += 1;
                return Ok(Err(Flow::Next));
            }
            crate::recovery::Answered::Met => {
                self.answers.remove(&row.id);
                pass.report.answered += 1;
                return Ok(Err(Flow::Next));
            }
            crate::recovery::Answered::Ordinary | crate::recovery::Answered::Blocked => {}
        }
        let class = if matches!(recovered, crate::recovery::Answered::Blocked) {
            Classified::Block(crate::recovery::BLOCKED)
        } else if sent.applied {
            Classified::Success
        } else {
            let class = refine(
                row,
                &going.payload,
                &sent.answer,
                classify(&sent.answer),
                sent.resent,
            );
            refused_when_moved(&*pass.core.conn()?, row, class)?
        };
        let environmental = class == Classified::Environmental;
        let mut settled = settle_answer(pass, row, &sent, class, turn)?;
        let answer = sent.answer;
        // A split batch and a write waiting for its bytes were answered too, so each gets through.
        if matches!(turn, Turn::Test)
            && answer.is_ok()
            && !environmental
            && !settled.stops_the_drain
            && let Some(stuck) = self.suspect.as_mut()
        {
            stuck.test_got_through();
        }
        if settled.again {
            self.go_again(pass, row, settled, turn);
            return Ok(Err(Flow::Next));
        }
        if settled.bytes_again {
            self.answers.insert(row.id.clone(), settled.verdict);
            self.waiting.insert(row.id.clone());
            pass.report.held += 1;
            return Ok(Err(Flow::Next));
        }
        let met = if environmental && !not_the_writes(&answer) {
            count_failure(pass.core, row, &answer, turn)?
        } else {
            Met::Nothing
        };
        self.record(pass, row, &mut settled, &answer, turn)?;
        let mut carry_on = matches!(met, Met::Stuck);
        if carry_on {
            self.suspect = Some(Suspect::new(row, self.cursor - 1, &settled, pass.report));
        }
        if let (Met::Again(failure), Turn::Resend(stuck)) = (&met, turn) {
            set_aside(pass.core, stuck, failure, pass.report, &mut self.answers)?;
            carry_on = true;
        }
        if settled.stops_the_drain {
            let refusal = answer.as_ref().ok().map(Answer::server_answer);
            park_for_credential(pass.core, pass.report, refusal)?;
            return Ok(Err(Flow::End));
        }
        if settled.unavailable.is_some() && !carry_on {
            if settled.verdict.is_none() {
                pass.report.undelivered += 1;
            }
            pass.report.unavailable = settled.unavailable;
            pass.report.limited = settled.limited;
        }
        if matches!(turn, Turn::Test)
            && !environmental
            && let Err(error) = &answer
            && let Some(stuck) = &self.suspect
            && pass.report.unavailable.is_none()
        {
            pass.report.unavailable = Some(format!(
                "the write {} could not be sent to test {}, so nothing more was sent: {error}",
                row.id, stuck.id
            ));
        }
        Ok(Ok(()))
    }

    // A create that names the edges it read, sent again once the server keeps no answer under its key, meets the edges its own first send made.
    fn landed_before(&mut self, pass: &mut Pass<'_>, going: &Going, sent: Sent) -> Step<Sent> {
        let stale = sent
            .answer
            .as_ref()
            .is_ok_and(|answer| answer.status == 409 && answer.code == "version_conflict");
        if !stale
            || !sent.resent
            || going.row.kind != WriteKind::CreateItem
            || going.body.get("read_edges").is_none()
        {
            return Ok(Ok(sent));
        }
        // Read by its natural key, so that all the create sent is compared.
        let mut keyed = going.body.clone();
        if let Some(body) = keyed.as_object_mut() {
            body.shift_remove("id");
        }
        let own = self.lookups.own.clone().flatten();
        let judged = resend::judge(
            pass.core,
            pass.http,
            pass.stop,
            pass.reach,
            &going.row,
            &keyed,
            own.as_deref(),
        );
        match judged {
            Ok(Judged::Applied(Some(found))) => {
                let (answer, shape) = found_answer(&going.row, sent.shape, Some(found));
                Ok(Ok(Sent {
                    answer: Ok(answer),
                    shape,
                    resent: true,
                    applied: true,
                }))
            }
            Ok(_) => Ok(Ok(sent)),
            Err(error) => match failed(error) {
                Failed::Fatal(error) => Err(error),
                Failed::Unanswered(error) => {
                    telemetry::degraded!(&error);
                    pass.report.unavailable_for(Unreadable::by(&error));
                    self.postpone(pass, &going.row.id);
                    Ok(Err(Flow::Next))
                }
                Failed::Refused(_) => Ok(Ok(sent)),
            },
        }
    }

    fn go_again(&mut self, pass: &mut Pass<'_>, row: &QueuedWrite, settled: Settled, turn: &Turn) {
        self.turn_again(row, turn);
        for entry in settled.joined {
            self.answers.insert(entry.id.clone(), entry.verdict);
            if tell(pass.report, entry) {
                pass.report.answered += 1;
            }
        }
    }

    pub(super) fn turn_again(&mut self, row: &QueuedWrite, turn: &Turn) {
        match turn {
            Turn::Test => {
                self.tested.remove(&row.id);
            }
            Turn::Walk => self.cursor -= 1,
            Turn::Resend(_) => {}
        }
    }

    fn record(
        &mut self,
        pass: &mut Pass<'_>,
        row: &QueuedWrite,
        settled: &mut Settled,
        answer: &std::result::Result<Answer, crate::error::CoreError>,
        turn: &Turn,
    ) -> Result<()> {
        let report = &mut *pass.report;
        if answer.is_ok() && (settled.unavailable.is_none() || settled.verdict.is_some()) {
            report.answered += 1;
        } else if answer.is_err() && settled.unavailable.is_none() {
            report.unmade += 1;
        }
        report.waited(settled.retry_after_seconds);
        self.answers.insert(row.id.clone(), settled.verdict);
        if row.kind == WriteKind::UploadBlob && settled.verdict == Some(Verdict::Accepted) {
            self.uploads += 1;
        }
        if row.kind == WriteKind::CreateItem
            && let Some(target) = store::meta_get(&*pass.core.conn()?, &receipt_key(&row.id))?
                .and_then(|receipt| receipt.strip_prefix("land:").map(str::to_string))
        {
            self.landing.insert(row.id.clone(), target);
        }
        // A credential refusal can hide a receipt for a committed write.
        // Its followers must keep their bodies unsent until that receipt arrives.
        let credential_block = settled.verdict == Some(Verdict::Blocked)
            && settled.reason.as_deref() == Some(BlockedReason::CredentialRefused.as_str());
        if settled.verdict.is_none() || credential_block {
            self.waiting.insert(row.id.clone());
        }
        for id in &settled.withdrawn {
            self.answers.insert(id.clone(), Some(Verdict::Blocked));
            self.waiting.insert(id.clone());
        }
        for (other, verdict, reason) in &settled.also {
            self.answers.insert(other.id.clone(), Some(*verdict));
            if *verdict == Verdict::Blocked {
                self.waiting.insert(other.id.clone());
            }
            report.unsent += 1;
            report.verdicts.push(verdict_of(
                other,
                &Settled::plain(Some(*verdict), Some(reason.clone()), other.refusals),
                None,
            ));
        }
        if let Some(source) = &settled.unclaimed
            && !report.unclaimed_sources.contains(source)
        {
            report.unclaimed_sources.push(source.clone());
        }
        // Read again: a create's answer can have moved the copy onto the
        // server's row, and the id minted here would name nothing.
        let settled_row = store::queued_write(&*pass.core.conn()?, &row.id)?;
        let answered = settled_row.as_ref().unwrap_or(row);
        put_verdict(
            report,
            turn.replacing(),
            verdict_of(answered, settled, answered.answer.as_deref()),
        );
        for entry in std::mem::take(&mut settled.joined) {
            self.answers.insert(entry.id.clone(), entry.verdict);
            let verdict = entry.verdict;
            if verdict.is_none() {
                self.waiting.insert(entry.id.clone());
            }
            if !tell(report, entry) {
                continue;
            }
            if verdict.is_some() || settled.unavailable.is_none() && answer.is_ok() {
                report.answered += 1;
            } else if settled.unavailable.is_some() {
                report.undelivered += 1;
            } else {
                report.unmade += 1;
            }
        }
        Ok(())
    }
}

fn settle_answer(
    pass: &mut Pass<'_>,
    row: &QueuedWrite,
    sent: &Sent,
    class: Classified,
    turn: &Turn,
) -> Result<Settled> {
    let landed = matches!(class, Classified::Landed { .. } | Classified::Delivered);
    let taken = match answer_fault(row) {
        Some(error) => Err(error),
        None if row.kind.rows() => {
            rows::settle(pass.core, pass.stop, row, &sent.answer, class, sent.resent)
        }
        None => settle(
            pass.core,
            pass.stop,
            row,
            &sent.answer,
            class,
            sent.shape,
            pass.reach,
        ),
    };
    let error = match taken {
        Ok(settled) => return Ok(settled),
        Err(error) => error,
    };
    // A verdict is committed before the read it owes, and that read can end the
    // pass, as a changed reach does. The drain began by clearing every verdict a
    // row is sent with, so one held now is this answer's, and is told.
    if let Some(current) = store::queued_write(&*pass.core.conn()?, &row.id)?
        && current.verdict.is_some()
    {
        tell_committed(pass, row, &current, sent, landed, turn)?;
        return Err(error);
    }
    if ends_taking_an_answer(&error) {
        return Err(error);
    }
    count_untaken(
        pass.core,
        row,
        &sent.answer,
        format!("the copy could not take the answer: {error}"),
    )
}

fn tell_committed(
    pass: &mut Pass<'_>,
    row: &QueuedWrite,
    current: &QueuedWrite,
    sent: &Sent,
    landed: bool,
    turn: &Turn,
) -> Result<()> {
    if sent.answer.is_ok() {
        pass.report.answered += 1;
    } else {
        pass.report.unmade += 1;
    }
    put_verdict(
        pass.report,
        turn.replacing(),
        verdict_of(
            current,
            &committed(current, sent.answer.as_ref().ok(), sent.shape, landed),
            current.answer.as_deref(),
        ),
    );
    if row.kind.rows() {
        for member in rows::joined(&*pass.core.conn()?, &row.id)? {
            let settled = committed(&member, None, sent.shape, false);
            tell(
                pass.report,
                verdict_of(&member, &settled, member.answer.as_deref()),
            );
        }
    }
    Ok(())
}

fn count_untaken(
    core: &Core,
    row: &QueuedWrite,
    answer: &std::result::Result<Answer, crate::error::CoreError>,
    reason: String,
) -> Result<Settled> {
    let envelope = answer.as_ref().ok().map(|answer| answer.body.clone());
    if row.kind.rows() {
        let members = rows::joined(&*core.conn()?, &row.id)?;
        let writes: Vec<&QueuedWrite> = std::iter::once(row).chain(&members).collect();
        return rows::counted(core, &writes, envelope.as_deref(), Some(reason), true);
    }
    let refusals = store::count_refusal(&*core.conn()?, &row.id)?;
    let mut settled = finish_counted(core, row, refusals, envelope)?;
    if settled.verdict.is_none() {
        settled.reason = Some(reason);
    }
    Ok(settled)
}
