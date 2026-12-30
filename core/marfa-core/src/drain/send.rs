use std::sync::atomic::AtomicBool;

use super::address::send_uploads_as;
use super::classify::{limiting, put_verdict, unconfirmed};
use super::read_back::{ReachChange, Unreadable, read_owed_backs, reconcile};
use super::report::DrainReport;
use super::settle::{Settled, receipt_key, verdict_of};
use super::{create_edges, read_limit_refused, walk};
use crate::error::CoreError;
use crate::http::{Answer, Http};
use crate::model::{BlockedReason, QueuedWrite, Verdict};
use crate::store;
use crate::telemetry;
use crate::{Core, Result};

pub(super) struct Pass<'a> {
    pub(super) core: &'a Core,
    pub(super) http: &'a Http,
    pub(super) generation: u64,
    pub(super) stop: &'a AtomicBool,
    pub(super) reach: &'a mut ReachChange,
    pub(super) report: &'a mut DrainReport,
    // Kept across the passes of a drain, so the copy is caught up once.
    pub(super) caught_up: &'a mut bool,
    confirmed: bool,
}

impl<'a> Pass<'a> {
    pub(super) fn new(
        core: &'a Core,
        http: &'a Http,
        generation: u64,
        stop: &'a AtomicBool,
        reach: &'a mut ReachChange,
        report: &'a mut DrainReport,
        caught_up: &'a mut bool,
    ) -> Pass<'a> {
        Pass {
            core,
            http,
            generation,
            stop,
            reach,
            report,
            caught_up,
            confirmed: false,
        }
    }

    // `false` where the server cannot say which instance it is, which the report then says.
    pub(super) fn confirm(&mut self) -> Result<bool> {
        if self.confirmed {
            return Ok(true);
        }
        let result =
            crate::catch_up::refuse_another_instance_until(self.core, self.http, self.stop);
        crate::catch_up::refuse_if_stopped(self.stop)?;
        match result {
            Ok(_) => {
                self.confirmed = true;
                Ok(true)
            }
            Err(error) if error.is_environmental() => {
                self.unconfirmed_by(&error);
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    fn unconfirmed_by(&mut self, error: &CoreError) {
        telemetry::degraded!(error);
        self.report
            .unavailable_for(Unreadable::because(unconfirmed(error), error));
    }

    // A relocation must be admitted before this pass changes local queue verdicts or resolves body dependencies.
    // Same-origin transport has no relocation gate, and an empty pass does not reach this one.
    fn admit_origin(&mut self, waiting: usize) -> Result<bool> {
        match crate::catch_up::ask_unless_stopped(self.stop, self.http, Http::confirm_origin) {
            Ok(()) => Ok(true),
            Err(error) if error.is_environmental() => {
                self.unconfirmed_by(&error);
                self.report.undelivered = waiting;
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    fn unblock_self_clearing(&mut self) -> Result<()> {
        // A refused server leaves the queue as it was, so its release is read
        // before any row changes. Only a pass that has a row to return reads the
        // root here; the rest read it where they send.
        if store::any_self_clearing(&*self.core.conn()?)? {
            self.confirm()?;
        }
        // Left blocked, a self-clearing row would skip a dependency that has
        // since been answered.
        let conn = self.core.conn()?;
        if self.reach.later {
            // Under the credential the first pass was refused with.
            store::unblock_awaiting(&conn)?;
        } else {
            store::unblock_self_clearing(&conn)?;
        }
        Ok(())
    }

    // `false` where reads are owed and the server could not be confirmed: a server that cannot be read cannot be written to either.
    fn make_owed_reads(&mut self, owed: bool) -> Result<bool> {
        if owed && !self.confirm()? {
            return Ok(false);
        }
        if let Some(why) = read_owed_backs(self.core, self.stop, self.reach)? {
            self.report.unavailable_for(why);
        }
        if self.report.unavailable.is_none()
            && let Some(why) = create_edges::read_all(self.core, self.reach, self.stop)?
        {
            self.report.unavailable_for(why);
        }
        Ok(true)
    }

    // A server not confirmed here is not reported: the names wait for the next pass, and a write sent later confirms the instance again.
    fn settle_names(&mut self) -> Result<()> {
        if self.report.unavailable.is_some() || !crate::body::rule::waiting(&*self.core.conn()?)? {
            return Ok(());
        }
        let (unavailable, limited, retry_after) = (
            self.report.unavailable.clone(),
            self.report.limited,
            self.report.retry_after_seconds,
        );
        if self.confirm()? {
            self.core.settle_bodies(self.stop)?;
        } else {
            self.report.unavailable = unavailable;
            self.report.limited = limited;
            self.report.retry_after_seconds = retry_after;
        }
        Ok(())
    }
}

// A catch-up can bring the row an answer's read is owed, and leave the answer to be applied.
pub(crate) fn any_owed(conn: &rusqlite::Connection) -> Result<bool> {
    Ok(!store::owed_read_backs(conn)?.is_empty()
        || store::any_receipt_pending(conn)?
        || create_edges::any_owed(conn)?)
}

pub(super) fn send_queue(pass: &mut Pass<'_>) -> Result<()> {
    let core = pass.core;
    let waiting = store::waiting_writes(&*core.conn()?)?;
    let owed = any_owed(&*core.conn()?)?;
    let names_wait = crate::body::rule::waiting(&*core.conn()?)?;
    let body_answers = crate::body::rule::has_answer_work(&*core.conn()?)?;
    if waiting.is_empty() && !owed && !names_wait && !body_answers {
        // This pass has no work. Return before later reads could observe a
        // concurrent edit and apply its deferred work without admission.
        return read_limit_refused(core, pass.http, pass.stop);
    }
    core.cleared_to_send(pass.stop)?;
    if !pass.admit_origin(waiting.len())? {
        return Ok(());
    }
    pass.unblock_self_clearing()?;
    send_uploads_as(core, pass.http)?;
    let confirmed = pass.make_owed_reads(owed)?;
    // Before the queue is read, so an edge a name now resolves to goes out in
    // this pass, after the writes it waits on.
    crate::body::rule::after_answers(&mut *core.conn()?)?;
    if confirmed {
        pass.settle_names()?;
    }
    walk::send_waiting(pass)?;
    crate::body::rule::after_answers(&mut *core.conn()?)?;
    Ok(())
}

// Told before the read it owes, which can end the pass.
pub(super) fn refuse_unsent(
    pass: &mut Pass<'_>,
    row: &QueuedWrite,
    reason: String,
    answer: Option<String>,
    replacing: Option<usize>,
) -> Result<()> {
    {
        let mut conn = pass.core.conn()?;
        let tx = conn.transaction()?;
        store::record_verdict(
            &tx,
            &row.id,
            &store::Answered {
                verdict: Verdict::Refused,
                reason: Some(&reason),
                answer: answer.as_deref(),
                conflicted_copy_id: None,
            },
        )?;
        if let Some(owed) = store::owed_of(&tx, row)? {
            store::owe_read_back(&tx, &owed)?;
            store::meta_set(&tx, &receipt_key(&row.id), "refused")?;
        }
        tx.commit()?;
    }
    pass.report.unsent += 1;
    put_verdict(
        pass.report,
        replacing,
        verdict_of(
            row,
            &Settled::plain(Some(Verdict::Refused), Some(reason), row.refusals),
            answer.as_deref(),
        ),
    );
    if let Some(unread) = reconcile(pass.core, pass.stop, row, pass.reach)? {
        pass.report.unavailable_for(unread);
    }
    Ok(())
}

pub(super) fn park_for_credential(
    core: &Core,
    report: &mut DrainReport,
    refusal: Option<Box<crate::error::ServerAnswer>>,
) -> Result<()> {
    let parked = store::block_unanswered(&*core.conn()?, BlockedReason::CredentialRefused)?;
    report.refused_by = refusal;
    report.stopped = Some(format!(
        "the server refused the credential, so every queued write is blocked and the drain stopped; {parked} row(s) parked"
    ));
    Ok(())
}

pub(super) fn answer_fault(row: &QueuedWrite) -> Option<CoreError> {
    if crate::fault::named("store-fails-at-answer").as_deref() == Some(row.id.as_str()) {
        return Some(CoreError::Store("disk I/O error".into()));
    }
    if crate::fault::named("store-full-at-answer").as_deref() == Some(row.id.as_str()) {
        return Some(CoreError::StorageFull("database or disk is full".into()));
    }
    answer_fault_on_this_thread()
}

#[cfg(debug_assertions)]
fn answer_fault_on_this_thread() -> Option<CoreError> {
    if crate::fault::fails(|| "store-fails-at-answer") {
        return Some(CoreError::Store("disk I/O error".into()));
    }
    if crate::fault::fails(|| "store-busy-at-answer") {
        return Some(CoreError::StoreBusy("database is locked".into()));
    }
    if crate::fault::fails(|| "renewal-fails-at-answer") {
        let offline = CoreError::Network("offline".into());
        return Some(CoreError::RenewalFailed(Box::new(offline)));
    }
    None
}

#[cfg(not(debug_assertions))]
fn answer_fault_on_this_thread() -> Option<CoreError> {
    None
}

pub(super) fn unavailable(answer: &std::result::Result<Answer, CoreError>) -> Option<String> {
    match answer {
        Err(error) => unavailable_by(error),
        Ok(answer) if !answer.contract_named && !answer.is_success() => Some(format!(
            "an answer of {} naming no contract, taken as from something in front of the server; if it repeats while the server otherwise answers, its refusals are losing the contract header on the way",
            answer.status
        )),
        Ok(answer) => match answer.status {
            429 => Some(limiting(answer.retry_after_seconds)),
            status if crate::error::environmental_status(status) => Some(format!(
                "the server could not take the write now ({}{})",
                answer.status,
                if answer.code.is_empty() {
                    String::new()
                } else {
                    format!(" {}", answer.code)
                }
            )),
            _ => None,
        },
    }
}

pub(super) fn unavailable_by(error: &CoreError) -> Option<String> {
    if error.is_limit_named() {
        return Some(limiting(error.retry_after().map(|wait| wait.as_secs())));
    }
    match error {
        CoreError::RenewalFailed(cause) => unavailable_by(cause),
        CoreError::RenewalUnsure { message, .. } if error.is_environmental() => {
            Some(message.clone())
        }
        CoreError::Io(_) | CoreError::StorageFull(_) => Some(error.to_string()),
        CoreError::Network(_) | CoreError::ConnectionRefused { .. } => {
            Some(format!("the server could not be reached: {error}"))
        }
        CoreError::Unnamed { .. } => Some(error.to_string()),
        CoreError::Server { .. } if error.is_environmental() => Some(format!(
            "the server could not take the request now: {error}"
        )),
        _ => None,
    }
}
