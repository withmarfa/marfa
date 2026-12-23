use super::Lane;
use super::Standing;
use super::choosing::{Candidate, fits, tags_of};
use super::reading::settle;
use crate::Core;
use crate::Result;
use crate::drain::classify::Classified;
use crate::drain::classify::classify;
use crate::drain::classify::failure_of;
use crate::drain::classify::limited_by_server;
use crate::drain::classify::not_the_writes;
use crate::drain::classify::put_verdict;
use crate::drain::classify::rate_limited;
use crate::drain::ends::ends_the_pass;
use crate::drain::report::DrainReport;
use crate::drain::send::Pass;
use crate::drain::send::park_for_credential;
use crate::drain::send::unavailable;
use crate::drain::settle::Settled;
use crate::drain::settle::same_attempt;
use crate::drain::settle::verdict_of;
use crate::error::CoreError;
use crate::http::Answer;
use crate::http::INSTANCE_CHANGED;
use crate::model::QueuedWrite;
use crate::model::Refusal;
use crate::model::Verdict;
use crate::store;
use crate::telemetry;
use serde::Deserialize;
use std::collections::HashMap;
use std::collections::HashSet;

#[derive(Deserialize)]
struct PageAnswer {
    results: Vec<PageResult>,
}

#[derive(Deserialize)]
struct PageResult {
    index: usize,
    outcome: String,
    #[serde(default)]
    id: Option<String>,
}

pub(super) enum Sent {
    /// Answered entry by entry, with what it created settled.
    Taken,
    /// Refused whole with nothing written, and each of its writes unsent
    /// again. `named` holds the writes of the entries the refusal names.
    Refused { named: HashSet<String> },
    /// The server cannot take writes, refused the credential, or gave no
    /// answer for the entries, so what is left goes on the walk.
    Ended,
}

/// Sends one page and settles what it created.
pub(super) fn send_page(
    pass: &mut Pass<'_>,
    standing: &mut Standing<'_, '_>,
    lane: Lane,
    page: &[&Candidate<'_>],
) -> Result<Sent> {
    // Checked and marked sent in one transaction: a write changed since the
    // pass read the queue is left to the walk, which reads it again.
    let (core, http, generation, stop) = (pass.core, pass.http, pass.generation, pass.stop);
    let credential = store::credential_digest(&http.authorization());
    let (sent, payloads, tagged) = {
        let mut conn = core.conn()?;
        let tx = conn.transaction()?;
        let mut sent = Vec::with_capacity(page.len());
        let mut payloads = Vec::with_capacity(page.len());
        let mut tagged: HashMap<String, Vec<QueuedWrite>> = HashMap::new();
        for candidate in page {
            let row = candidate.row;
            let Some(now) = store::queued_write(&tx, &row.id)? else {
                continue;
            };
            if now.verdict.is_some()
                || now.idempotency_key != row.idempotency_key
                || now.follows.is_some()
                || !store::unsent(&tx, &now.id)?
            {
                continue;
            }
            let sent_as = store::payload_of(&tx, &now.id)?;
            let mut payload: serde_json::Value = serde_json::from_str(&sent_as)?;
            if !fits(lane, &now, &payload, sent_as.len()) {
                continue;
            }
            store::mark_sent(&tx, &now.id)?;
            store::record_sent_as(&tx, &now.id, &credential)?;
            let tags = still_carried(&tx, &now.id, &candidate.tags)?;
            for tag in &tags {
                store::mark_sent(&tx, &tag.id)?;
                store::record_sent_as(&tx, &tag.id, &credential)?;
            }
            let names = tags_of(&tags);
            if let (false, Some(object)) = (names.is_empty(), payload.as_object_mut()) {
                object.insert("tags".into(), serde_json::json!(names));
            }
            if !tags.is_empty() {
                tagged.insert(now.id.clone(), tags);
            }
            payloads.push(payload);
            sent.push(now);
        }
        tx.commit()?;
        core.flush_before_sending(&conn, sent.iter().chain(tagged.values().flatten()))?;
        (sent, payloads, tagged)
    };
    let carrying = || tagged.values().flatten();
    if sent.is_empty() {
        return Ok(Sent::Taken);
    }
    let body = serde_json::json!({
        lane.entries(): payloads,
        "mode": "create_only",
        "atomic": false,
        // A write on its own door reaches outbound webhooks
        // (`items/single-write-fanout`), and a page's would not without it.
        "enable_fanout": true,
    })
    .to_string();
    let answer = {
        let span = telemetry::operation!("write_page", kind, entries, status);
        telemetry::record!(span, kind = lane.kind().as_str(), entries = sent.len());
        let door = lane.door();
        let answer = crate::catch_up::ask_unless_stopped(stop, http, move |http| {
            http.send_page(door, &body)
        });
        telemetry::ended!(
            span,
            answer.as_ref(),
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
        answer
    };
    if not_taken(&answer) {
        let mut conn = core.conn()?;
        let tx = conn.transaction()?;
        for row in sent.iter().chain(carrying()) {
            store::mark_unsent(&tx, &row.id)?;
        }
        tx.commit()?;
    }
    let answer = match answer {
        // Another instance took none of the page, so each write is judged
        // there afresh, as one on its own door is.
        Err(CoreError::CopyExpired { reason, server }) if reason == INSTANCE_CHANGED => {
            let mut conn = core.conn()?;
            let tx = conn.transaction()?;
            for row in sent.iter().chain(carrying()) {
                store::mark_unsent(&tx, &row.id)?;
            }
            let error = crate::catch_up::expire_for_another_instance(&tx, generation, server)?;
            tx.commit()?;
            return Err(error);
        }
        Err(error) if ends_the_pass(&error) => {
            return Err(error);
        }
        answer => answer,
    };
    pass.report.waited(match &answer {
        Ok(answer) => answer.retry_after_seconds,
        Err(error) => error.retry_after().map(|wait| wait.as_secs()),
    });
    match classify(&answer) {
        Classified::Success => {}
        Classified::Environmental => {
            let conn = core.conn()?;
            if !not_the_writes(&answer) {
                let failure = failure_of(&answer);
                for row in sent.iter().chain(carrying()) {
                    store::note_last_failure(&conn, &row.id, &failure)?;
                }
            }
            if let Err(error) = &answer {
                telemetry::degraded!(error);
            }
            // The walk counts each write undelivered, as it counts every
            // write it reaches once the server cannot take writes.
            pass.report.unavailable =
                unavailable(&answer).or_else(|| answer.as_ref().err().map(CoreError::to_string));
            pass.report.limited = limited_by_server(&answer);
            return Ok(Sent::Ended);
        }
        // A write sent on its own door would meet the same refusal, under a
        // key that then keeps it out of every later page.
        Classified::BlockQueue(_) => {
            let refusal = answer.as_ref().ok().map(crate::http::Answer::server_answer);
            park_for_credential(core, pass.report, refusal)?;
            return Ok(Sent::Ended);
        }
        _ => {
            return Ok(match answer {
                Ok(answer) if refused_whole(&answer) => Sent::Refused {
                    named: named(lane, &sent, &answer),
                },
                _ => Sent::Ended,
            });
        }
    }
    let Some(created) = created(lane, &sent, answer.as_ref().ok()) else {
        return Ok(Sent::Ended);
    };
    // A stop ends the drain after the creates it left owed have their tags
    // settled, so the next drain sends neither on its own door.
    let settled = settle(pass, standing, lane, &created);
    if matches!(settled, Ok(()) | Err(CoreError::Canceled)) {
        for (row, entry) in &created {
            // A create the page settles goes before its tags, as on the walk;
            // one it leaves to the walk leaves its tags to it too.
            let accepted = standing.answers.get(&row.id) == Some(&Some(Verdict::Accepted));
            if let (true, Some(tags)) = (accepted, tagged.get(&row.id)) {
                settle_carried(core, pass.report, standing, tags, entry)?;
            }
        }
    }
    settled?;
    Ok(if pass.report.unavailable.is_some() {
        Sent::Ended
    } else {
        Sent::Taken
    })
}

/// The tag writes of a create as they stand now, up to the first that has
/// changed since the pass read the queue: those go on their own doors, after
/// the create, as queued.
fn still_carried(
    tx: &rusqlite::Transaction<'_>,
    create: &str,
    tags: &[&QueuedWrite],
) -> Result<Vec<QueuedWrite>> {
    let mut kept: Vec<QueuedWrite> = Vec::with_capacity(tags.len());
    for tag in tags {
        let ahead = kept.last().map_or(create, |last| last.id.as_str());
        let Some(now) = store::queued_write(tx, &tag.id)? else {
            break;
        };
        let payload: serde_json::Value = serde_json::from_str(&store::payload_of(tx, &now.id)?)?;
        if now.verdict.is_some()
            || now.idempotency_key != tag.idempotency_key
            || now.body != tag.body
            || payload != now.body
            || now.follows.as_deref() != Some(ahead)
            || !store::unsent(tx, &now.id)?
        {
            break;
        }
        kept.push(now);
    }
    Ok(kept)
}

/// Answers the tag writes an entry the page created carried: the server
/// wrote the entry's item and tags in one step
/// (`items/bulk-errored-wrote-nothing`), so each tag landed with it.
fn settle_carried(
    core: &Core,
    report: &mut DrainReport,
    standing: &mut Standing<'_, '_>,
    tags: &[QueuedWrite],
    entry: &str,
) -> Result<()> {
    let mut answered = Vec::with_capacity(tags.len());
    {
        let mut conn = core.conn()?;
        let tx = conn.transaction()?;
        for tag in tags {
            let gone = store::queued_write(&tx, &tag.id)?.is_none_or(|now| now.verdict.is_some());
            if gone || same_attempt(&tx, tag).is_err() {
                break;
            }
            store::record_verdict(
                &tx,
                &tag.id,
                &store::Answered {
                    verdict: Verdict::Accepted,
                    reason: None,
                    answer: Some(entry),
                    conflicted_copy_id: None,
                },
            )?;
            answered.push(tag);
        }
        tx.commit()?;
    }
    for tag in answered {
        report.answered += 1;
        standing
            .answers
            .insert(tag.id.clone(), Some(Verdict::Accepted));
        put_verdict(
            report,
            None,
            verdict_of(
                tag,
                &Settled::plain(Some(Verdict::Accepted), None, tag.refusals),
                Some(entry),
            ),
        );
    }
    Ok(())
}

/// Whether the server wrote nothing of the page, so its writes go out again
/// as a first attempt: it limited the request, refused the page whole, or
/// refused its credential (`items/write-race-key-revoked`) and the device
/// kept that refusal or could not renew the credential, a sign-out included.
fn not_taken(answer: &std::result::Result<Answer, CoreError>) -> bool {
    rate_limited(answer)
        || match answer {
            Ok(answer) => answer.status == 401 || refused_whole(answer),
            Err(error) => matches!(
                error,
                CoreError::RenewalFailed(_) | CoreError::SignedOut { .. }
            ),
        }
}

/// Any other refusal, or one naming no contract, does not prove that the
/// server wrote nothing of the page.
fn refused_whole(answer: &Answer) -> bool {
    answer.contract_named && matches!(answer.status, 400 | 413)
}

/// The writes whose entries the refusal of a page names, by a pointer such as `/items/1/tags/0`.
fn named(lane: Lane, sent: &[QueuedWrite], answer: &Answer) -> HashSet<String> {
    Refusal::read(&answer.code, Some(&answer.body))
        .fields
        .iter()
        .filter_map(|refused| {
            let mut pointer = refused.field.split('/').skip(1);
            let lists = pointer.next()? == lane.entries();
            let at: usize = pointer.next()?.parse().ok()?;
            sent.get(at).filter(|_| lists).map(|row| row.id.clone())
        })
        .collect()
}

/// The writes the page created under the ids they minted, each with the
/// page's answer for it. `None` where the answer does not say, entry by
/// entry, what the page did.
fn created<'a>(
    lane: Lane,
    sent: &'a [QueuedWrite],
    answer: Option<&Answer>,
) -> Option<Vec<(&'a QueuedWrite, String)>> {
    let body = &answer?.body;
    let parsed = serde_json::from_str::<PageAnswer>(body).ok()?;
    let entries = serde_json::from_str::<serde_json::Value>(body).ok()?;
    let entries = entries.get("results")?.as_array()?;
    if parsed.results.len() != sent.len() {
        return None;
    }
    let mut created = Vec::new();
    for (at, result) in parsed.results.iter().enumerate() {
        if result.index != at {
            return None;
        }
        let row = &sent[at];
        if result.outcome == "created" && result.id.as_deref() == lane.minted(row) {
            created.push((row, entries.get(at)?.to_string()));
        }
    }
    Some(created)
}
