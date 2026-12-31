use super::Cached;
use super::attachments::forget_bytes_sent_again;
use super::catalog::catalog_scope;
use super::covered::{
    CoveredEffect, cover_undone_bins, edit_fields, effect_key, learn_covered_effects,
    same_tag_subject, supersedes, tag_targets,
};
use super::laying::{put_back, record_refusal, replaces_properties};
use super::marks::removal_accepted;
use super::meta::{meta_delete, meta_get, meta_keys, meta_set, meta_under, prefix_end};
use super::queue::{QUEUE_SEQ_GIVEN, queued_write, queued_writes, read_writes, rows_reached_by};
use super::reach::{kept_by_write, let_go_of_kept};
use super::removing::refuse_removing;
use super::rows::WAITING;
use super::time::{now_iso, now_millis};
use super::write_state::{
    cleared_time_key, forget_read_revision, forget_read_tags, forget_versions_named,
    forget_write_state, unsent,
};
use crate::error::CoreError;
use crate::model::{BlockedReason, QueuedWrite, Subject, Verdict, WriteKind};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

/// Also fixed by the `refusals` `CHECK` in `schema.sql`. Raised above it,
/// SQLite refuses the write; lowered below it, nothing complains.
pub const CEILING: i64 = 5;

pub fn payload_of(conn: &Connection, id: &str) -> Result<String, CoreError> {
    conn.query_row_cached("SELECT payload FROM queue WHERE id = ?1", [id], |row| {
        row.get(0)
    })
    .optional()?
    .ok_or_else(|| CoreError::Store(format!("queued write {id} has no payload")))
}

pub struct Answered<'a> {
    pub verdict: Verdict,
    pub reason: Option<&'a str>,
    pub answer: Option<&'a str>,
    pub conflicted_copy_id: Option<&'a str>,
}

/// The order of sends is a number rather than a time, so a clock set back cannot reorder it.
pub fn mark_sent(conn: &Connection, id: &str) -> Result<(), CoreError> {
    // Only a first send notes the time: an earlier one can have binned the item, and another client taken it out since.
    // A row at version 0 carries this device's clock.
    conn.execute_cached(
        "UPDATE queue
            SET sent = 1,
                known_at_send = CASE
                  WHEN sent = 0 AND kind IN ('delete_item', 'trash_named_item') THEN (
                    SELECT max(updated_at) FROM (
                      SELECT updated_at FROM items WHERE id = queue.item_id AND version > 0
                      UNION ALL
                      SELECT updated_at FROM answer_receipts
                       WHERE subject = 'item' AND id = queue.item_id))
                  ELSE known_at_send END,
                last_sent_seq = (SELECT COALESCE(MAX(last_sent_seq), 0) + 1 FROM queue),
                claim_anchor = COALESCE(unanswered_sent_at, claim_anchor),
                unanswered_sent_at = ?2
          WHERE id = ?1",
        params![id, now_millis()],
    )?;
    Ok(())
}

/// Marks a member of a batch sent under the key of its `lead`, which was just marked sent: the member takes the lead's sends, not those it made under a
/// key of its own.
pub fn mark_sent_under(conn: &Connection, id: &str, lead: &str) -> Result<(), CoreError> {
    conn.execute_cached(
        "UPDATE queue
            SET sent = 1,
                last_sent_seq = (SELECT COALESCE(MAX(last_sent_seq), 0) + 1 FROM queue),
                claim_anchor = (SELECT claim_anchor FROM queue WHERE id = ?2),
                unanswered_sent_at = (SELECT unanswered_sent_at FROM queue WHERE id = ?2)
          WHERE id = ?1",
        params![id, lead],
    )?;
    Ok(())
}

pub fn last_sent_seq(conn: &Connection, id: &str) -> Result<Option<i64>, CoreError> {
    Ok(conn
        .query_row_cached(
            "SELECT last_sent_seq FROM queue WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .optional()?
        .flatten())
}

// What a write keeps of an answer, cleared with the verdict the answer gave (`queue-and-verdicts/refusal-parked`).
const ANSWER_GONE: &str = "answer = NULL, conflicted_copy_id = NULL";

/// Only on an answer that proves the attempt was not applied anywhere.
pub fn mark_unsent(conn: &Connection, id: &str) -> Result<(), CoreError> {
    conn.execute_cached(
        "UPDATE queue
            SET sent = 0, unanswered_sent_at = NULL, claim_anchor = NULL, known_at_send = NULL
          WHERE id = ?1",
        [id],
    )?;
    Ok(())
}

pub fn record_verdict(
    conn: &Connection,
    id: &str,
    answered: &Answered<'_>,
) -> Result<(), CoreError> {
    catalog_scope(conn, |conn| record_verdict_inner(conn, id, answered))
}

fn record_verdict_inner(
    conn: &Connection,
    id: &str,
    answered: &Answered<'_>,
) -> Result<(), CoreError> {
    let row = queued_write(conn, id)?;
    let already_accepted = (row.as_ref()).is_some_and(|row| row.verdict == Some(Verdict::Accepted));
    if !matches!(answered.verdict, Verdict::Blocked | Verdict::Dead)
        && let Some(row) = &row
    {
        let apart = super::KeptApart::by(conn, answered)?;
        super::own_text::note_own_text(conn, row, apart.as_ref())?;
    }
    let kept = kept_by_write(conn, id)?;
    let changed = conn.execute_cached(
        &format!(
            "UPDATE queue
                SET verdict = ?2, reason = ?3, answer = ?4,
                    conflicted_copy_id = ?5, answered_at = ?6,
                    answered_after_seq = {QUEUE_SEQ_GIVEN},
                    environmental_streak = CASE WHEN ?7 THEN environmental_streak ELSE 0 END,
                    environmental_since = CASE WHEN ?7 THEN environmental_since ELSE NULL END,
                    environmental_last = CASE WHEN ?7 THEN environmental_last ELSE NULL END,
                    last_failure = CASE WHEN ?7 THEN last_failure ELSE NULL END,
                    unanswered_sent_at = NULL,
                    claim_anchor = NULL
              WHERE id = ?1"
        ),
        params![
            id,
            answered.verdict.as_str(),
            answered.reason,
            answered.answer,
            answered.conflicted_copy_id,
            now_iso(),
            answered.verdict == Verdict::Blocked
                && answered.reason == Some(BlockedReason::FailingAlone.as_str()),
        ],
    )?;
    if changed == 0 {
        return Err(CoreError::Store(format!(
            "no queued write {id} to answer; the row went while the drain was sending it"
        )));
    }
    if answered.verdict == Verdict::Accepted {
        meta_delete(conn, &effect_key(id))?;
    }
    // A write refused once sent is never sent again, so no answer is left to
    // carry out a clear of its item's time. One refused unsent can still be
    // released and sent.
    if answered.verdict == Verdict::Refused && !unsent(conn, id)? {
        meta_delete(conn, &cleared_time_key(id))?;
    }
    // A delete refused as already gone did what it asked, and the event of
    // the removal is still ahead wherever its mark is still there.
    if (answered.verdict == Verdict::Accepted
        || answered.verdict == Verdict::Refused && answered.reason == Some("edge_not_found"))
        && let Some(edge) = conn
            .query_row_cached(
                "SELECT edge_id FROM queue WHERE id = ?1 AND kind = ?2",
                params![id, WriteKind::DeleteEdge.as_str()],
                |row| row.get::<_, Option<String>>(0),
            )
            .optional()?
            .flatten()
    {
        removal_accepted(conn, Subject::Edge, &edge)?;
    }
    if answered.verdict == Verdict::Accepted && !already_accepted {
        learn_covered_effects(conn, &queued_write(conn, id)?.expect("answered row exists"))?;
    }
    if matches!(
        answered.verdict,
        Verdict::Accepted | Verdict::Merged | Verdict::Conflicted
    ) && let Some(row) = queued_write(conn, id)?
    {
        super::restored::keep_receipt(conn, &row, answered.answer)?;
        super::restored::state_taken(conn, &row)?;
    }
    if answered.verdict == Verdict::Refused
        && let Some(row) = queued_write(conn, id)?
    {
        cover_undone_bins(conn, &row)?;
        super::restored::forget_undone(conn, &row)?;
    }
    if !matches!(answered.verdict, Verdict::Blocked | Verdict::Dead) {
        let_go_of_kept(conn, &kept)?;
    }
    Ok(())
}

pub(super) const RECEIPT_PENDING: &str = "receipt_pending/";

pub fn pending_landing(conn: &Connection, id: &str) -> Result<Option<String>, CoreError> {
    Ok(meta_get(conn, &format!("{RECEIPT_PENDING}{id}"))?
        .and_then(|shape| shape.strip_prefix("land:").map(str::to_owned)))
}

pub fn pending_landings(conn: &Connection) -> Result<HashMap<String, String>, CoreError> {
    Ok(meta_under(conn, RECEIPT_PENDING)?
        .into_iter()
        .filter_map(|(id, shape)| Some((id, shape.strip_prefix("land:")?.to_string())))
        .collect())
}

/// Whether an answer taken still waits to be applied to the copy.
pub fn any_receipt_pending(conn: &Connection) -> Result<bool, CoreError> {
    Ok(conn.query_row_cached(
        "SELECT EXISTS (SELECT 1 FROM meta WHERE key >= ?1 AND key < ?2
            AND substr(key, length(?1) + 1) IN (SELECT id FROM queue))",
        params![RECEIPT_PENDING, prefix_end(RECEIPT_PENDING)],
        |row| row.get(0),
    )?)
}

pub struct Streak {
    pub count: i64,
    pub began_ms: i64,
}

const RUN_GAP_MILLIS: i64 = 15 * 60 * 1000;

pub fn count_environmental(
    conn: &Connection,
    id: &str,
    failure: &crate::model::LastFailure,
) -> Result<Streak, CoreError> {
    conn.execute_cached(
        "UPDATE queue
            SET environmental_since = CASE WHEN environmental_streak = 0
                                                OR environmental_since IS NULL
                                                OR environmental_last IS NULL
                                                OR environmental_last > ?3
                                                OR ?3 - environmental_last > ?4
                                           THEN ?3
                                           ELSE environmental_since END,
                environmental_streak = CASE WHEN environmental_streak = 0
                                                 OR environmental_since IS NULL
                                                 OR environmental_last IS NULL
                                                 OR environmental_last > ?3
                                                 OR ?3 - environmental_last > ?4
                                            THEN 1
                                            ELSE environmental_streak + 1 END,
                environmental_last = ?3,
                last_failure = ?2,
                unanswered_sent_at = NULL, claim_anchor = NULL
          WHERE id = ?1",
        params![
            id,
            serde_json::to_string(failure)?,
            now_millis(),
            RUN_GAP_MILLIS
        ],
    )?;
    conn.query_row_cached(
        "SELECT environmental_streak, environmental_since FROM queue WHERE id = ?1",
        [id],
        |row| {
            Ok(Streak {
                count: row.get(0)?,
                began_ms: row.get(1)?,
            })
        },
    )
    .optional()?
    .ok_or_else(|| CoreError::Store(format!("no queued write {id} to count a failure against")))
}

pub fn note_last_failure(
    conn: &Connection,
    id: &str,
    failure: &crate::model::LastFailure,
) -> Result<(), CoreError> {
    conn.execute_cached(
        "UPDATE queue SET last_failure = ?2, unanswered_sent_at = NULL, claim_anchor = NULL
          WHERE id = ?1",
        params![id, serde_json::to_string(failure)?],
    )?;
    Ok(())
}

pub fn clear_environmental(conn: &Connection, id: &str) -> Result<(), CoreError> {
    conn.execute_cached(
        "UPDATE queue
            SET environmental_streak = 0, environmental_since = NULL,
                environmental_last = NULL, last_failure = NULL
          WHERE id = ?1
            AND (environmental_streak <> 0 OR environmental_since IS NOT NULL
                 OR environmental_last IS NOT NULL OR last_failure IS NOT NULL)",
        [id],
    )?;
    Ok(())
}

/// An in-flight answer never moves the anchor, so once it counts every later one does. An anchor ahead of the clock (a clock set back) is left where it is: the write is not counted early.
pub fn note_in_flight(conn: &Connection, id: &str) -> Result<bool, CoreError> {
    let now = now_millis();
    conn.execute_cached(
        "UPDATE queue
            SET claim_anchor = COALESCE(claim_anchor, unanswered_sent_at, ?2),
                unanswered_sent_at = NULL
          WHERE id = ?1",
        params![id, now],
    )?;
    let anchor: i64 = conn
        .query_row_cached(
            "SELECT claim_anchor FROM queue WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .optional()?
        .ok_or_else(|| {
            CoreError::Store(format!(
                "no queued write {id} to note an in-flight answer on"
            ))
        })?;
    Ok(now.saturating_sub(anchor) >= claim_lapse_millis())
}

pub fn claim_lapse_millis() -> i64 {
    marfa_rules::idempotency::CLAIM_MILLIS
        + i64::try_from(crate::http::KEYED_WRITE_DEADLINE.as_millis()).unwrap_or(i64::MAX)
}

pub fn count_refusal(conn: &Connection, id: &str) -> Result<i64, CoreError> {
    conn.execute_cached(
        "UPDATE queue SET unanswered_sent_at = NULL, claim_anchor = NULL WHERE id = ?1",
        [id],
    )?;
    count_lapsed_in_flight(conn, id)
}

/// The anchor stands, so the next answer counts at once while the key stays held.
pub fn count_lapsed_in_flight(conn: &Connection, id: &str) -> Result<i64, CoreError> {
    clear_environmental(conn, id)?;
    conn.execute_cached(
        "UPDATE queue SET refusals = MIN(refusals + 1, ?2) WHERE id = ?1",
        params![id, CEILING],
    )?;
    conn.query_row_cached("SELECT refusals FROM queue WHERE id = ?1", [id], |row| {
        row.get(0)
    })
    .optional()?
    .ok_or_else(|| CoreError::Store(format!("no queued write {id} to count a refusal against")))
}

pub fn block_unanswered(conn: &Connection, reason: BlockedReason) -> Result<usize, CoreError> {
    Ok(conn.execute_cached(
        &format!(
            "UPDATE queue SET verdict = ?1, reason = ?2, {ANSWER_GONE}, answered_at = ?3,
                    answered_after_seq = {QUEUE_SEQ_GIVEN}
              WHERE verdict IS NULL"
        ),
        params![Verdict::Blocked.as_str(), reason.as_str(), now_iso()],
    )?)
}

const NAMED_INSTANCE: &str = "(SELECT value FROM meta WHERE key = 'instance_id' AND value <> '')";

pub fn block_for_another_instance(
    conn: &Connection,
    instance: &str,
    origin: &str,
) -> Result<usize, CoreError> {
    conn.execute(
        &format!(
            "UPDATE queue SET made_for = {NAMED_INSTANCE}
              WHERE made_for IS NULL AND {NAMED_INSTANCE} IS NOT NULL"
        ),
        [],
    )?;
    conn.execute(
        "UPDATE queue SET made_for = ''
          WHERE made_for IS NULL AND made_for_origin IS NOT NULL AND made_for_origin IS NOT ?1",
        [origin],
    )?;
    let held = conn.execute(
        &format!(
            "UPDATE queue SET verdict = ?1, reason = ?2, {ANSWER_GONE}, answered_at = ?3,
                    answered_after_seq = {QUEUE_SEQ_GIVEN}
              WHERE {WAITING} AND made_for IS NOT NULL AND made_for IS NOT ?5
                AND (verdict IS NOT ?1 OR reason IS NOT ?4)"
        ),
        params![
            Verdict::Blocked.as_str(),
            BlockedReason::InstanceChanged.as_str(),
            now_iso(),
            BlockedReason::RecordUnread.as_str(),
            instance
        ],
    )?;
    conn.execute(
        "UPDATE queue SET made_for = ?1 WHERE made_for IS NULL",
        [instance],
    )?;
    Ok(held)
}

fn hold_for_instance(
    conn: &Connection,
    batch: &[String],
    held: &mut HashSet<String>,
) -> Result<bool, CoreError> {
    let mut update = conn.prepare_cached(&format!(
        "UPDATE queue SET reason = ?2, {ANSWER_GONE}, answered_at = ?3,
                    answered_after_seq = {QUEUE_SEQ_GIVEN}
              WHERE id IN (SELECT value FROM json_each(?1)) AND verdict = ?4 AND reason = ?5
                AND EXISTS (
                  SELECT 1 FROM queue mine
                   WHERE mine.id IN (SELECT value FROM json_each(?1))
                     AND mine.made_for IS NOT NULL
                     AND mine.made_for IS NOT ifnull({NAMED_INSTANCE}, mine.made_for))
              RETURNING id"
    ))?;
    let mut rows = update.query(params![
        serde_json::to_string(batch)?,
        BlockedReason::InstanceChanged.as_str(),
        now_iso(),
        Verdict::Blocked.as_str(),
        BlockedReason::RecordUnread.as_str()
    ])?;
    let mut changed = false;
    while let Some(row) = rows.next()? {
        held.insert(row.get(0)?);
        changed = true;
    }
    Ok(changed)
}

/// A release keeps its key, so a drain judges the write again. One refused unsent is held too: releasing what it waits for would send it.
pub(crate) fn hold_record_unread(conn: &Connection, ids: &[String]) -> Result<usize, CoreError> {
    Ok(conn.execute(
        &format!(
            "UPDATE queue SET verdict = ?1, reason = ?2, {ANSWER_GONE}, answered_at = ?3,
                    answered_after_seq = {QUEUE_SEQ_GIVEN}
              WHERE id IN (SELECT value FROM json_each(?4))
                AND ({WAITING} OR (verdict = ?5 AND sent = 0))"
        ),
        params![
            Verdict::Blocked.as_str(),
            BlockedReason::RecordUnread.as_str(),
            now_iso(),
            serde_json::to_string(ids)?,
            Verdict::Refused.as_str()
        ],
    )?)
}

pub fn unblock_self_clearing(conn: &Connection) -> Result<usize, CoreError> {
    let [credential_refused, awaiting] = SELF_CLEARING;
    Ok(unblock(conn, credential_refused)? + unblock(conn, awaiting)?)
}

pub fn unblock_awaiting(conn: &Connection) -> Result<usize, CoreError> {
    unblock(conn, crate::model::AWAITING_DEPENDENCY)
}

fn unblock(conn: &Connection, reason: &str) -> Result<usize, CoreError> {
    Ok(conn.execute_cached(
        &format!(
            "UPDATE queue SET verdict = NULL, reason = NULL, {ANSWER_GONE}, answered_at = NULL,
                    answered_after_seq = NULL
              WHERE verdict = ?1 AND reason = ?2"
        ),
        params![Verdict::Blocked.as_str(), reason],
    )?)
}

pub fn any_self_clearing(conn: &Connection) -> Result<bool, CoreError> {
    let [credential_refused, awaiting] = SELF_CLEARING;
    Ok(conn.query_row_cached(
        "SELECT EXISTS (SELECT 1 FROM queue WHERE verdict = ?1 AND reason IN (?2, ?3))",
        params![Verdict::Blocked.as_str(), credential_refused, awaiting],
        |row| row.get(0),
    )?)
}

pub(super) const SELF_CLEARING: [&str; 2] = [
    BlockedReason::CredentialRefused.as_str(),
    crate::model::AWAITING_DEPENDENCY,
];

/// A released write goes to the server, so it is refused as a new one is.
fn refuse_released_while_removing(conn: &Connection, id: &str) -> Result<(), CoreError> {
    let Some(write) = queued_write(conn, id)? else {
        return Ok(());
    };
    if let Some(item) = &write.item_id {
        refuse_removing(conn, item)?;
    }
    for row in rows_reached_by(conn, &write)? {
        refuse_removing(conn, &row)?;
    }
    Ok(())
}

pub fn blocked_for(conn: &Connection, id: &str, reason: BlockedReason) -> Result<bool, CoreError> {
    Ok(conn.query_row_cached(
        "SELECT EXISTS (SELECT 1 FROM queue WHERE id = ?1 AND verdict = ?2 AND reason = ?3)",
        params![id, Verdict::Blocked.as_str(), reason.as_str()],
        |row| row.get(0),
    )?)
}

/// A spent key is retained so a late answer cannot settle a new attempt.
#[cfg(test)]
pub fn release(conn: &Connection, id: &str) -> Result<bool, CoreError> {
    release_by_id(conn, id, &mut HashSet::new())
}

/// `release_tracking_instance_changes` for one write the caller named, which also moves a delete, or an edit of an edge, blocked `conflict_unresolved` onto the item or edge its refusal showed (`queue-and-verdicts/delete-released-current`).
pub fn release_by_id(
    conn: &Connection,
    id: &str,
    instance_changed: &mut HashSet<String>,
) -> Result<bool, CoreError> {
    let current = match queued_write(conn, id)? {
        Some(write)
            if (write.kind.deletes_item()
                || matches!(write.kind, WriteKind::DeleteEdge | WriteKind::UpdateEdge))
                && write.blocked_reason() == Some(BlockedReason::ConflictUnresolved) =>
        {
            conflict_current(write.answer.as_deref(), write.subject_id())
        }
        _ => None,
    };
    let released = release_tracking_instance_changes(conn, id, instance_changed)?;
    if released && let Some((version, fingerprint)) = current {
        super::laying::rebase_onto(conn, id, version, fingerprint)?;
    }
    Ok(released)
}

/// The version and fingerprint of `subject` that a `409 version_conflict` answer carried as `current`.
fn conflict_current(answer: Option<&str>, subject: Option<&str>) -> Option<(i64, Option<String>)> {
    let body: serde_json::Value = serde_json::from_str(answer?).ok()?;
    let current = body.get("current")?;
    if current.get("id")?.as_str()? != subject? {
        return None;
    }
    let version = current
        .get("version")?
        .as_i64()
        .filter(|version| *version > 0)?;
    let fingerprint = match current.get("fingerprint")? {
        serde_json::Value::Null => None,
        serde_json::Value::String(print) => Some(print.clone()),
        _ => return None,
    };
    Some((version, fingerprint))
}

pub fn release_tracking_instance_changes(
    conn: &Connection,
    id: &str,
    instance_changed: &mut HashSet<String>,
) -> Result<bool, CoreError> {
    let Some((verdict, reason, kind, sent)) = conn
        .query_row_cached(
            "SELECT verdict, reason, kind, sent FROM queue WHERE id = ?1",
            [id],
            |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, i64>(3)? != 0,
                ))
            },
        )
        .optional()?
    else {
        return Err(CoreError::NotFound {
            server: None,
            code: "queued_write_not_found".into(),
            message: format!("{id} is not a write this queue holds"),
        });
    };
    // A refused row is releasable only if it was never sent. `sent` is the
    // test, not `depends_on`: a row the server refused can carry a dependency
    // too, and releasing it would send it a second time.
    let verdict = verdict.as_deref().map(str::parse::<Verdict>).transpose()?;
    let refused_by_dependency = verdict == Some(Verdict::Refused) && !sent;
    if !matches!(verdict, Some(Verdict::Blocked | Verdict::Dead)) && !refused_by_dependency {
        return Ok(false);
    }
    // Only the answer to the write it waits for releases a held write; a
    // fresh key would let one already sent go out a second time.
    if verdict == Some(Verdict::Blocked)
        && reason.as_deref() == Some(crate::model::AWAITING_DEPENDENCY)
    {
        return Ok(false);
    }
    // Released, a row whose dependency was withdrawn would wait for a write
    // the queue no longer holds, which a drain holds forever.
    if refused_by_dependency && waits_for_withdrawn(conn, id)? {
        return Ok(false);
    }
    // Released, it waits to become a conflicted copy.
    if verdict == Some(Verdict::Blocked)
        && reason.as_deref() == Some(BlockedReason::AncestorUnavailable.as_str())
        && let Some(write) = queued_write(conn, id)?
    {
        super::own_text::note_own_text(conn, &write, None)?;
    }
    let batch = crate::row_writes::batch_of(conn, id)?;
    for write in &batch {
        refuse_released_while_removing(conn, write)?;
    }
    if hold_for_instance(conn, &batch, instance_changed)? {
        return Ok(false);
    }
    for write in &batch {
        instance_changed.remove(write);
        forget_bytes_sent_again(conn, write)?;
        conn.execute_cached(
            &format!(
                "UPDATE queue
                    SET verdict = NULL, reason = NULL, {ANSWER_GONE},
                        answered_at = NULL, answered_after_seq = NULL,
                        refusals = 0, environmental_streak = 0, environmental_since = NULL,
                        environmental_last = NULL, last_failure = NULL,
                        unanswered_sent_at = NULL, claim_anchor = NULL,
                        made_for = CASE WHEN verdict = ?2 AND reason = ?3
                          THEN {NAMED_INSTANCE} ELSE made_for END
                  WHERE id = ?1"
            ),
            params![
                write,
                Verdict::Blocked.as_str(),
                BlockedReason::InstanceChanged.as_str()
            ],
        )?;
    }
    if refused_by_dependency {
        // `queue-and-verdicts/release-keeps-server-row`: the refusal let that row go.
        let write = queued_write(conn, id)?.expect("released row exists");
        match (write.kind.subject(), write.subject_id()) {
            (Some(Subject::Item), Some(item)) => super::stamps::hold_beneath_item(conn, item)?,
            (Some(Subject::Edge), Some(edge)) => super::stamps::hold_beneath_edge(conn, edge)?,
            _ => {}
        }
        crate::folder::state::wait_on_released(conn, id)?;
    }
    let rows = kind.parse::<WriteKind>()?.rows();
    // `device/restored-release-fresh-key`: the server keeps the refusal under the key.
    if verdict == Some(Verdict::Blocked)
        && reason.as_deref() == Some(BlockedReason::ServerRestored.as_str())
        && sent
    {
        for write in &batch {
            crate::row_writes::spend_key(conn, write)?;
            mark_unsent(conn, write)?;
        }
    }
    // `device/unproven-edit-released`.
    if verdict == Some(Verdict::Blocked)
        && reason.as_deref() == Some(BlockedReason::AncestorUnavailable.as_str())
        && kind.parse::<WriteKind>()? == WriteKind::UpdateItem
    {
        super::restored::copy_unproven_edit(conn, id)?;
    }
    // Judged again by the edges the copy shows the person now.
    if verdict == Some(Verdict::Blocked)
        && reason.as_deref() == Some(BlockedReason::ConflictUnresolved.as_str())
        && kind.parse::<WriteKind>()? == WriteKind::CreateItem
        && let Some(write) = queued_write(conn, id)?
        && write.body.get("read_edges").is_some()
    {
        super::under_key::record_shown_now(conn, &write)?;
        mark_unsent(conn, id)?;
    }
    if fresh_key_on_release(verdict, reason.as_deref()) {
        crate::row_writes::spend_key(conn, &batch[0])?;
        forget_versions_named(conn, &batch[0])?;
        if kind.parse::<WriteKind>()? == WriteKind::ReplaceTags {
            forget_read_tags(conn, &batch[0])?;
        }
        forget_read_revision(conn, &batch[0])?;
    }
    if rows {
        for write in &batch {
            for dependant in dependants_refused_with(conn, write)? {
                release_tracking_instance_changes(conn, &dependant, instance_changed)?;
            }
        }
        return Ok(true);
    }
    let released = queued_write(conn, id)?.expect("released row exists");
    let original_fields = edit_fields(conn, &released)?;
    let mut excluded_attempts = HashSet::new();
    for witness in queued_writes(conn)?
        .into_iter()
        .filter(|witness| witness.id != released.id && witness.verdict != Some(Verdict::Accepted))
    {
        let same_edit = witness.kind == released.kind
            && matches!(released.kind, WriteKind::UpdateItem | WriteKind::UpdateEdge)
            && witness.subject_id().is_some()
            && witness.subject_id() == released.subject_id();
        let covered = if same_edit {
            edit_fields(conn, &witness)?
        } else {
            HashSet::new()
        };
        let same_tags = same_tag_subject(&released, &witness)
            && (released.kind == WriteKind::ReplaceTags
                || witness.kind == WriteKind::ReplaceTags
                || tag_targets(&released)
                    .iter()
                    .any(|tag| tag_targets(&witness).contains(tag)));
        if supersedes(&witness, &released)
            || same_tags
            || same_edit
                && (covered.iter().any(|field| original_fields.contains(field))
                    || replaces_properties(&witness.body)
                        && original_fields.iter().any(|field| field.0))
        {
            excluded_attempts.insert(witness.idempotency_key);
        }
    }
    meta_set(
        conn,
        &effect_key(id),
        &serde_json::to_string(&CoveredEffect {
            attempt: released.idempotency_key,
            excluded_attempts,
            ..CoveredEffect::default()
        })?,
    )?;
    for dependant in dependants_refused_with(conn, id)? {
        release_tracking_instance_changes(conn, &dependant, instance_changed)?;
    }
    Ok(true)
}

/// An answer to `attempt` the server did not replay was given after every covered write's release.
pub(crate) fn readmit_attempt(conn: &Connection, attempt: &str) -> Result<(), CoreError> {
    for key in meta_keys(conn, "dead_effect/")? {
        let Some(json) = meta_get(conn, &key)? else {
            continue;
        };
        let Ok(mut effect) = serde_json::from_str::<CoveredEffect>(&json) else {
            continue;
        };
        if effect.excluded_attempts.remove(attempt) {
            meta_set(conn, &key, &serde_json::to_string(&effect)?)?;
        }
    }
    Ok(())
}

/// Only where the server holds an answer under the key that applied none of the write.
fn fresh_key_on_release(verdict: Option<Verdict>, reason: Option<&str>) -> bool {
    verdict == Some(Verdict::Blocked)
        && matches!(
            reason.and_then(|reason| reason.parse::<BlockedReason>().ok()),
            Some(
                BlockedReason::KeySpent
                    | BlockedReason::ConflictUnresolved
                    | BlockedReason::AncestorUnavailable
            )
        )
}

/// Read from `depends_on`, never the reason, which is prose.
fn dependants_refused_with(conn: &Connection, id: &str) -> Result<Vec<String>, CoreError> {
    Ok(queued_writes(conn)?
        .into_iter()
        .filter(|row| {
            row.verdict == Some(Verdict::Refused) && row.depends_on.iter().any(|held| held == id)
        })
        .map(|row| row.id)
        .collect())
}

/// Clearing keeps every row such a row waits for, so a missing one was withdrawn.
fn waits_for_withdrawn(conn: &Connection, id: &str) -> Result<bool, CoreError> {
    Ok(conn.query_row_cached(
        "WITH RECURSIVE chain(id) AS (
           SELECT ?1
           UNION
           SELECT named.value FROM queue, chain, json_each(queue.depends_on) AS named
            WHERE queue.id = chain.id AND queue.verdict = ?2 AND queue.sent = 0
         )
         SELECT EXISTS (SELECT 1 FROM chain WHERE id NOT IN (SELECT id FROM queue))",
        [id, Verdict::Refused.as_str()],
        |row| row.get(0),
    )?)
}

/// Sent dependents qualify only through an upload; unsent dependents are transitive.
pub fn held_for(conn: &Connection, id: &str) -> Result<Vec<QueuedWrite>, CoreError> {
    read_writes(
        conn,
        "WHERE id IN (
           WITH RECURSIVE held(id) AS (
             SELECT ?1
             UNION
             SELECT waiting.id FROM queue AS waiting, held, json_each(waiting.depends_on) AS named
              WHERE named.value = held.id
                AND (waiting.verdict IS NULL OR waiting.verdict = ?2)
                AND (waiting.sent = 0
                     OR EXISTS (SELECT 1 FROM queue AS upload
                                 WHERE upload.id = held.id AND upload.kind = ?3))
           )
           SELECT id FROM held WHERE id <> ?1
         )",
        [
            id,
            Verdict::Blocked.as_str(),
            WriteKind::UploadBlob.as_str(),
        ],
    )
}

pub fn stop_waiting_on(conn: &Connection, id: &str) -> Result<(), CoreError> {
    for row in read_writes(
        conn,
        "WHERE EXISTS (SELECT 1 FROM json_each(queue.depends_on) AS named WHERE named.value = ?1)",
        [id],
    )? {
        let still: Vec<&String> = row.depends_on.iter().filter(|held| *held != id).collect();
        conn.execute_cached(
            "UPDATE queue SET depends_on = ?2 WHERE id = ?1",
            params![
                row.id,
                if still.is_empty() {
                    None
                } else {
                    Some(serde_json::to_string(&still)?)
                }
            ],
        )?;
    }
    Ok(())
}

/// The caller must read back every affected row before withdrawing it.
pub fn withdraw(
    conn: &Connection,
    row: &QueuedWrite,
    held: &[QueuedWrite],
) -> Result<(), CoreError> {
    take_out(conn, row, held, "withdrawn")
}

pub(super) fn take_out(
    conn: &Connection,
    row: &QueuedWrite,
    held: &[QueuedWrite],
    taken: &str,
) -> Result<(), CoreError> {
    let reason = format!("the {} it waits for was {taken}", row.kind);
    for dependant in held {
        record_refusal(conn, dependant, &reason, None, false)?;
    }
    remove(conn, row, true)
}

/// Withdraws a create the server made, leaving its item in the copy. The caller must first settle the create as landed.
pub fn withdraw_landed(conn: &Connection, row: &QueuedWrite) -> Result<(), CoreError> {
    remove(conn, row, false)
}

fn remove(conn: &Connection, row: &QueuedWrite, put: bool) -> Result<(), CoreError> {
    let kept = kept_by_write(conn, &row.id)?;
    super::own_text::note_own_text(conn, row, None)?;
    conn.execute_cached("DELETE FROM queue WHERE id = ?1", [&row.id])?;
    meta_delete(conn, &effect_key(&row.id))?;
    forget_write_state(conn, &row.id)?;
    if put {
        put_back(conn, row)?;
    }
    let_go_of_kept(conn, &kept)
}

/// Values recorded again without a type stay with the type recorded before.
pub fn record_read(conn: &Connection, id: &str, read: &Value) -> Result<(), CoreError> {
    let read = match read_type(conn, id)? {
        Some(r#type) if read.get("type").is_none() => {
            let mut read = read.clone();
            read["type"] = r#type.into();
            read.to_string()
        }
        _ => read.to_string(),
    };
    conn.execute_cached(
        "UPDATE queue SET read = ?2 WHERE id = ?1",
        params![id, read],
    )?;
    Ok(())
}

/// The type the copy showed the item with. `None` where an earlier release queued the write.
pub fn read_type(conn: &Connection, id: &str) -> Result<Option<String>, CoreError> {
    let read: Option<Value> = read_of(conn, id)?
        .map(|read| serde_json::from_str(&read))
        .transpose()?;
    Ok(read.and_then(|read| Some(read["type"].as_str()?.to_string())))
}

pub fn read_of(conn: &Connection, id: &str) -> Result<Option<String>, CoreError> {
    Ok(conn
        .query_row_cached("SELECT read FROM queue WHERE id = ?1", [id], |row| {
            row.get::<_, Option<String>>(0)
        })
        .optional()?
        .flatten())
}
