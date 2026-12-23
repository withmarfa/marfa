use super::address::{Door, Owned, Sendable, Shape, address, upload};
use super::classify::put_verdict;
use super::ends::{Failed, ends_the_pass, failed};
use super::lookups::payload_to_send;
use super::read_back::Unreadable;
use super::resend::{self, Judged};
use super::rows;
use super::send::{Pass, park_for_credential, refuse_unsent};
use super::settle::{Settled, finish_counted, found_answer, verdict_of};
use super::stuck::{Turn, block_failing_alone, failing_alone, leave_waiting, long_enough};
use super::walk::{Flow, Going, Step, Walk, step};
use crate::Result;
use crate::error::{ContractRefusal, CoreError};
use crate::http::{Answer, INSTANCE_CHANGED};
use crate::model::{LastFailure, QueuedWrite, Verdict, WriteKind};
use crate::store;
use crate::telemetry;

// What was decided of a write before it is sent.
pub(super) struct Judgment {
    // The answer where an earlier send is found to have done what the write asks.
    applied: Option<(Answer, Shape)>,
    // The version a read found, which a send again names.
    resent_at: Option<i64>,
    credential: String,
}

pub(super) struct Sent {
    pub(super) answer: std::result::Result<Answer, CoreError>,
    pub(super) shape: Shape,
    pub(super) resent: bool,
    // Answered by what a read found, with nothing sent.
    pub(super) applied: bool,
}

struct Marked {
    resent: bool,
    named_version: Option<i64>,
    read_revision: Option<String>,
}

// `device/restored-record-unread`.
fn hold_unread(pass: &Pass<'_>, row: &QueuedWrite) -> Result<bool> {
    let mut conn = pass.core.conn()?;
    let tx = conn.transaction()?;
    if !store::restored::let_go_unread(&tx, &row.id)? && !crate::kept_rows::let_go_unread(&tx, row)?
    {
        return Ok(false);
    }
    store::hold_record_unread(&tx, std::slice::from_ref(&row.id))?;
    tx.commit()?;
    Ok(true)
}

impl Walk<'_> {
    pub(super) fn decide_body(
        &mut self,
        pass: &mut Pass<'_>,
        row: QueuedWrite,
        batched: Vec<QueuedWrite>,
        turn: &Turn,
    ) -> Step<Going> {
        let payload = step!(self.payload(pass, &row, &batched)?);
        let body: serde_json::Value = serde_json::from_str(&payload)?;
        let row = if body == row.body {
            row
        } else {
            store::queued_write(&*pass.core.conn()?, &row.id)?
                .ok_or_else(|| CoreError::Store(format!("the queued write {} is gone", row.id)))?
        };
        // Only a write never sent: one sent before may have landed, and goes
        // again under its key for the server to say.
        let limit = store::request_limit(&*pass.core.conn()?)?;
        if row.kind != WriteKind::UploadBlob
            && let Some(over) = crate::model::RequestLimit::over(payload.len(), limit)
            && store::unsent(&*pass.core.conn()?, &row.id)?
        {
            let reason = format!("{}{}", crate::model::OVER_REQUEST_LIMIT_WRITE, over.words());
            store::note_limit_refused(&*pass.core.conn()?)?;
            refuse_unsent(pass, &row, reason, Some(over.stored()), turn.replacing())?;
            self.answers.insert(row.id.clone(), Some(Verdict::Refused));
            return Ok(Err(Flow::Next));
        }
        let named = super::address::Named::of(&*pass.core.conn()?, &row)?;
        Ok(Ok(Going {
            row,
            batched,
            payload,
            body,
            named,
        }))
    }

    fn payload(
        &mut self,
        pass: &mut Pass<'_>,
        row: &QueuedWrite,
        batched: &[QueuedWrite],
    ) -> Step<String> {
        if hold_unread(pass, row)? {
            self.answers.insert(row.id.clone(), Some(Verdict::Blocked));
            pass.report.held += 1;
            return Ok(Err(Flow::Next));
        }
        let prepared = crate::kept_rows::prepare(&*pass.core.conn()?, row)?;
        match prepared {
            Some(crate::kept_rows::Prepared::Send(body)) => return Ok(Ok(body)),
            Some(crate::kept_rows::Prepared::Blocked) => {
                let mut conn = pass.core.conn()?;
                let tx = conn.transaction()?;
                store::record_verdict(
                    &tx,
                    &row.id,
                    &store::Answered {
                        verdict: Verdict::Blocked,
                        reason: Some(crate::recovery::BLOCKED.as_str()),
                        answer: None,
                        conflicted_copy_id: None,
                    },
                )?;
                tx.commit()?;
                self.answers.insert(row.id.clone(), Some(Verdict::Blocked));
                pass.report.held += 1;
                return Ok(Err(Flow::Next));
            }
            None => {}
        }
        match crate::recovery::decide(pass.core, pass.http, pass.stop, row) {
            Ok(Some(crate::recovery::Decided::Send(body))) => return Ok(Ok(body)),
            Ok(Some(crate::recovery::Decided::Kept)) => {
                let mut conn = pass.core.conn()?;
                let tx = conn.transaction()?;
                store::record_verdict(
                    &tx,
                    &row.id,
                    &store::Answered {
                        verdict: Verdict::Blocked,
                        reason: Some(crate::recovery::BLOCKED.as_str()),
                        answer: None,
                        conflicted_copy_id: None,
                    },
                )?;
                crate::recovery::blocked(&tx, row)?;
                tx.commit()?;
                self.answers.insert(row.id.clone(), Some(Verdict::Blocked));
                pass.report.held += 1;
                return Ok(Err(Flow::Next));
            }
            Ok(Some(crate::recovery::Decided::Again)) => {
                self.postpone(pass, &row.id);
                return Ok(Err(Flow::Next));
            }
            Ok(Some(crate::recovery::Decided::Held)) => {
                self.answers.insert(row.id.clone(), Some(Verdict::Accepted));
                pass.report.answered += 1;
                return Ok(Err(Flow::Next));
            }
            Ok(None) => {}
            Err(error) if !matches!(error, CoreError::Unauthorized { .. }) => {
                telemetry::degraded!(&error);
                pass.report.unavailable_for(Unreadable::by(&error));
                self.postpone(pass, &row.id);
                return Ok(Err(Flow::Next));
            }
            Err(error) => return Err(error),
        }
        let decided = payload_to_send(
            pass.core,
            pass.http,
            pass.stop,
            row,
            self.all,
            &mut self.lookups,
        )?;
        Ok(Ok(match decided {
            Ok(_) if row.kind == WriteKind::WriteRows => rows::body(row, batched),
            Ok(_) if row.kind == WriteKind::TrashNamedItem => {
                named_alone(&*pass.core.conn()?, row)?
            }
            Ok(payload) => payload,
            Err(CoreError::Unauthorized { server, .. }) => {
                park_for_credential(pass.core, pass.report, server)?;
                return Ok(Err(Flow::End));
            }
            Err(error) => {
                telemetry::degraded!(&error);
                let mut why = Unreadable::by(&error);
                why.reason = format!(
                    "the server could not say whether a row holds the natural key the create {} carries, so nothing more was sent: {}",
                    row.id, why.reason
                );
                pass.report.unavailable_for(why);
                self.postpone(pass, &row.id);
                return Ok(Err(Flow::Next));
            }
        }))
    }

    // Opened before anything is marked sent, so missing bytes settle as
    // refused rather than failing the pass.
    pub(super) fn open<'w>(
        &mut self,
        pass: &mut Pass<'_>,
        going: &'w Going,
        turn: &Turn,
    ) -> Step<Sendable<'w>> {
        let row = &going.row;
        match address(row, &going.payload, &going.named)? {
            Door::Json(outgoing, shape) => Ok(Ok(Sendable::Json(outgoing, shape))),
            Door::Upload { hash, mime_type } => match pass.core.cache()?.open_held(hash) {
                Ok(bytes) => Ok(Ok(Sendable::Upload { bytes, mime_type })),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    self.refuse_bytes_gone(pass, row, hash, turn)?;
                    Ok(Err(Flow::Next))
                }
                Err(error) => {
                    self.bytes_unopened(pass, row, hash, &error, turn)?;
                    Ok(Err(Flow::Next))
                }
            },
        }
    }

    fn refuse_bytes_gone(
        &mut self,
        pass: &mut Pass<'_>,
        row: &QueuedWrite,
        hash: &str,
        turn: &Turn,
    ) -> Result<()> {
        let reason = format!(
            "the bytes of {hash} are no longer held beside the working copy, so there is nothing to send"
        );
        let mut conn = pass.core.conn()?;
        let tx = conn.transaction()?;
        store::record_refusal(&tx, row, &reason, None, false)?;
        tx.commit()?;
        drop(conn);
        self.answers.insert(row.id.clone(), Some(Verdict::Refused));
        pass.report.unsent += 1;
        put_verdict(
            pass.report,
            turn.replacing(),
            verdict_of(
                row,
                &Settled::plain(Some(Verdict::Refused), Some(reason), row.refusals),
                None,
            ),
        );
        Ok(())
    }

    fn bytes_unopened(
        &mut self,
        pass: &mut Pass<'_>,
        row: &QueuedWrite,
        hash: &str,
        error: &std::io::Error,
        turn: &Turn,
    ) -> Result<()> {
        let reason = format!("the bytes of {hash} could not be opened: {error}");
        let failure = LastFailure::of(None, reason.as_bytes());
        let streak = {
            let conn = pass.core.conn()?;
            let met = store::queued_write(&conn, &row.id)?.and_then(|queued| queued.last_failure);
            if met.is_some_and(|met| met != failure) {
                store::clear_environmental(&conn, &row.id)?;
            }
            store::count_environmental(&conn, &row.id, &failure)?
        };
        if long_enough(&streak) {
            for write in block_failing_alone(pass.core, &row.id, &row.idempotency_key, &failure)? {
                self.answers
                    .insert(write.id.clone(), Some(Verdict::Blocked));
                self.postpone(pass, &write.id);
                put_verdict(pass.report, turn.replacing(), failing_alone(&write));
            }
            return Ok(());
        }
        pass.report.undelivered += 1;
        put_verdict(
            pass.report,
            turn.replacing(),
            verdict_of(row, &Settled::plain(None, Some(reason), row.refusals), None),
        );
        Ok(())
    }

    pub(super) fn judge(
        &mut self,
        pass: &mut Pass<'_>,
        going: &Going,
        sendable: &Sendable<'_>,
        turn: &Turn,
    ) -> Step<Judgment> {
        let (row, body) = (&going.row, &going.body);
        let credential = store::credential_digest(&pass.http.authorization());
        let owes_judging = matches!(sendable, Sendable::Json(..)) && {
            let conn = pass.core.conn()?;
            pass.core.write_down_renewals(&conn)?;
            resend::owed(&conn, row, body, &credential)?
        };
        let mut resent_at = None;
        let found = if !owes_judging {
            None
        } else if pass.reach.changed() {
            self.postpone(pass, &row.id);
            return Ok(Err(Flow::Next));
        } else {
            let own = self.lookups.own.clone().flatten();
            match resend::judge(
                pass.core,
                pass.http,
                pass.stop,
                pass.reach,
                row,
                body,
                own.as_deref(),
            ) {
                Ok(Judged::Applied(found)) => Some(found),
                Ok(Judged::Send { read }) => {
                    if read {
                        resent_at = store::sent_at_version(&*pass.core.conn()?, &row.id)?;
                    }
                    None
                }
                Ok(Judged::Undecided { reason, status }) => {
                    self.undecided(pass, row, reason, status, turn)?;
                    return Ok(Err(Flow::Next));
                }
                Err(CoreError::CopyExpired { reason, server }) if reason == INSTANCE_CHANGED => {
                    return Err(left_for_another_instance(pass, row, server)?);
                }
                Err(error) => match failed(error) {
                    Failed::Fatal(error) => return Err(error),
                    Failed::Unanswered(CoreError::Unauthorized { server, .. }) => {
                        park_for_credential(pass.core, pass.report, server)?;
                        return Ok(Err(Flow::End));
                    }
                    Failed::Unanswered(error) => {
                        telemetry::degraded!(&error);
                        let mut why = Unreadable::by(&error);
                        why.reason = format!(
                            "the server could not say whether it holds the write {}, sent before under another credential, so it was not sent again: {}",
                            row.id, why.reason
                        );
                        pass.report.unavailable_for(why);
                        self.postpone(pass, &row.id);
                        return Ok(Err(Flow::Next));
                    }
                    Failed::Refused(_) => None,
                },
            }
        };
        let applied = found.and_then(|found| match sendable {
            Sendable::Json(_, shape) => Some(found_answer(row, *shape, found)),
            Sendable::Upload { .. } => None,
        });
        Ok(Ok(Judgment {
            applied,
            resent_at,
            credential,
        }))
    }

    fn undecided(
        &mut self,
        pass: &mut Pass<'_>,
        row: &QueuedWrite,
        reason: String,
        status: Option<u16>,
        turn: &Turn,
    ) -> Result<()> {
        let refusals = store::count_refusal(&*pass.core.conn()?, &row.id)?;
        let mut settled = finish_counted(pass.core, row, refusals, None)?;
        // After the count and the verdict, which each clear it.
        store::note_last_failure(
            &*pass.core.conn()?,
            &row.id,
            &LastFailure::of(status, reason.as_bytes()),
        )?;
        if settled.verdict.is_none() {
            settled.reason = Some(reason);
            self.waiting.insert(row.id.clone());
        }
        self.answers.insert(row.id.clone(), settled.verdict);
        pass.report.undelivered += 1;
        put_verdict(
            pass.report,
            turn.replacing(),
            verdict_of(row, &settled, None),
        );
        Ok(())
    }

    pub(super) fn dispatch(
        &mut self,
        pass: &mut Pass<'_>,
        going: &Going,
        sendable: Sendable<'_>,
        judgment: Judgment,
        turn: &Turn,
    ) -> Step<Sent> {
        let row = &going.row;
        if let Some((answer, shape)) = judgment.applied {
            if row.kind == WriteKind::CreateItem {
                self.lookups.forget(&row.body);
            }
            return Ok(Ok(Sent {
                answer: Ok(answer),
                shape,
                resent: true,
                applied: true,
            }));
        }
        // The connection is not held across the send, or `queue`, read while
        // a drain runs, would wait on the network.
        crate::catch_up::refuse_if_stopped(pass.stop)?;
        #[cfg(debug_assertions)]
        crate::fault::hold(|| format!("drain-sending:{}", row.id));
        let marked =
            step!(self.mark_sent(pass, going, &judgment.credential, judgment.resent_at, turn)?);
        let resent = marked.resent;
        let (answer, shape) = transmit(pass, row, sendable, marked)?;
        match row.kind {
            WriteKind::CreateItem => self.lookups.forget(&row.body),
            WriteKind::CreateEdge | WriteKind::UpdateEdge | WriteKind::DeleteEdge => {
                self.lookups.forget_edges_of(row);
            }
            _ => {}
        }
        let answer = unless_it_ends_the_pass(pass, row, resent, answer)?;
        Ok(Ok(Sent {
            answer,
            shape,
            resent,
            applied: false,
        }))
    }

    // Before the send: one whose answer never arrives has still reached the
    // server, and treating it as unsent would write twice.
    fn mark_sent(
        &mut self,
        pass: &mut Pass<'_>,
        going: &Going,
        credential: &str,
        resent_at: Option<i64>,
        turn: &Turn,
    ) -> Step<Marked> {
        let Going {
            row,
            batched,
            body,
            payload,
            ..
        } = going;
        let mut conn = pass.core.conn()?;
        let tx = conn.transaction()?;
        if rows::held_since(&tx, row, batched, pass.generation, |id| {
            self.rows.contains_key(id)
        })? {
            if let Turn::Resend(stuck) = turn {
                leave_waiting(stuck, pass.report);
                return Ok(Err(Flow::Next));
            }
            let held = rows::hold(&tx, row, batched)?;
            tx.commit()?;
            for (id, verdict, newly) in held {
                if verdict == Some(Verdict::Blocked) {
                    self.waiting.insert(id.clone());
                }
                self.answers.insert(id, verdict);
                pass.report.held += usize::from(newly);
            }
            return Ok(Err(Flow::Next));
        }
        let resent = !store::unsent(&tx, &row.id)?;
        // Clearing the item's time rewrites the body of a create still unsent.
        if !resent
            && row.kind == WriteKind::CreateItem
            && store::payload_of(&tx, &row.id)? != *payload
        {
            self.turn_again(row, turn);
            return Ok(Err(Flow::Next));
        }
        store::mark_sent(&tx, &row.id)?;
        rows::mark_joined(&tx, row, batched)?;
        store::record_sent_as(&tx, &row.id, credential)?;
        if row.kind == WriteKind::CreateItem
            && body.get("source").is_none()
            && body.get("source_id").is_some()
            && let Some(source) = &self.lookups.own
        {
            store::record_sent_source(&tx, &row.id, source.as_deref())?;
        }
        let own = self.lookups.own.clone().flatten();
        if !resent && let Some(version) = resend::version_at_send(&tx, row, body, own.as_deref())? {
            store::record_sent_at_version(&tx, &row.id, version)?;
        }
        if let Some(version) = resent_at {
            store::record_resent_at_version(&tx, &row.id, version)?;
        }
        let named_version = store::resent_at_version(&tx, &row.id)?;
        let read_revision = store::read_revision(&tx, &row.id)?;
        tx.commit()?;
        pass.core
            .flush_before_sending(&conn, batched.iter().chain([row]))?;
        Ok(Ok(Marked {
            resent,
            named_version,
            read_revision,
        }))
    }
}

fn transmit(
    pass: &Pass<'_>,
    row: &QueuedWrite,
    sendable: Sendable<'_>,
    marked: Marked,
) -> Result<(std::result::Result<Answer, CoreError>, Shape)> {
    let write = telemetry::operation!("write", kind, status);
    telemetry::record!(write, kind = row.kind.as_str());
    // Left behind at a stop where sending it again cannot write twice,
    // so a server that never answers, as one taking an upload can,
    // does not hold the drain: the row stays sent under its key, and
    // the next drain sends it again.
    let sent = match sendable {
        Sendable::Json(outgoing, shape) => {
            let owned = Owned::of(&outgoing)
                .at_version(row.kind, marked.named_version)?
                .reading(marked.read_revision);
            let answer = crate::catch_up::ask_unless_stopped(pass.stop, pass.http, move |http| {
                http.send(&owned.outgoing())
            });
            (answer, shape)
        }
        Sendable::Upload { bytes, mime_type } => {
            let answer = crate::catch_up::ask_unless_stopped(pass.stop, pass.http, move |http| {
                upload(http, bytes, &mime_type)
            });
            (answer, Shape::Blob)
        }
    };
    telemetry::ended!(
        write,
        sent.0.as_ref(),
        |answer| {
            outcome = if answer.is_environmental() {
                "unavailable"
            } else {
                "answered"
            },
            status = answer.status,
        },
        unanswered crate::drain::ends::ends_the_drain
    );
    Ok(sent)
}

fn unless_it_ends_the_pass(
    pass: &Pass<'_>,
    row: &QueuedWrite,
    resent: bool,
    answer: std::result::Result<Answer, CoreError>,
) -> Result<std::result::Result<Answer, CoreError>> {
    match answer {
        Err(CoreError::CopyExpired { reason, server }) if reason == INSTANCE_CHANGED => {
            Err(left_for_another_instance(pass, row, server)?)
        }
        // The server acted on nothing, so a first attempt leaves the write
        // unsent, and only one sent before keeps an outcome unknown.
        Err(CoreError::ContractMismatch {
            origin,
            served,
            expected,
            status,
            write_sent,
            refusal: ContractRefusal::Declined,
        }) => {
            let refusal = if resent {
                ContractRefusal::DeclinedAfterEarlierAttempt
            } else {
                let mut conn = pass.core.conn()?;
                let tx = conn.transaction()?;
                crate::row_writes::leave_unsent(&tx, &row.id)?;
                tx.commit()?;
                ContractRefusal::Declined
            };
            Err(CoreError::ContractMismatch {
                origin,
                served,
                expected,
                status,
                write_sent,
                refusal,
            })
        }
        Err(error) if ends_the_pass(&error) => Err(error),
        answer => Ok(answer),
    }
}

// Made from the row as it is sent, not as queued: the item can be renamed by
// the answer to its create, and the version moved by an answer ahead.
fn named_alone(conn: &rusqlite::Connection, row: &QueuedWrite) -> Result<String> {
    let (Some(id), Some(version)) = (&row.item_id, row.base_version) else {
        return Err(CoreError::Store(format!(
            "the queued {} {} names no item or no read version",
            row.kind, row.id
        )));
    };
    let mut entry = serde_json::json!({ "id": id, "version": version });
    if let Some(fingerprint) = store::base_fingerprint(conn, &row.id)? {
        entry["fingerprint"] = fingerprint.into();
    }
    if let Some(from) = row.body.get("from").filter(|from| from.is_string()) {
        entry["from"] = from.clone();
    }
    Ok(serde_json::json!({ "items": [entry] }).to_string())
}

// Ahead of the classification, which would refuse the write for good, the copy is expired and built again from that instance, so the write is judged there afresh.
fn left_for_another_instance(
    pass: &Pass<'_>,
    row: &QueuedWrite,
    server: Option<Box<crate::error::ServerAnswer>>,
) -> Result<CoreError> {
    let mut conn = pass.core.conn()?;
    let tx = conn.transaction()?;
    crate::row_writes::leave_unsent(&tx, &row.id)?;
    let error = crate::catch_up::expire_for_another_instance(&tx, pass.generation, server)?;
    tx.commit()?;
    Ok(error)
}
