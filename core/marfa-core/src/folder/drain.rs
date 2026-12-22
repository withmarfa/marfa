use super::bases::{self, Bases, Generation};
use super::judge::Judging;
use super::{
    Folder, HashSet, Hold, Result, Serialize, Value, WriteKind, default_edges,
    local_admission_refusal, local_refusal_reason, over_limit_held, removal_holds, state,
    waited_on,
};
use crate::drain::Cut;

/// folder-documents/version-ancestor-unproven: in the transaction that blocks `row`, its file is held from the pull and the unsent writes of that save and later ones are withdrawn. Gives the withdrawn writes' ids.
pub(crate) fn hold_unproven_edit(
    conn: &rusqlite::Connection,
    row: &crate::model::QueuedWrite,
) -> Result<Vec<String>> {
    let Some(item) = row.item_id.as_deref() else {
        return Ok(Vec::new());
    };
    let Some(mut record) = state::records_of(conn, item)?.into_iter().find(|record| {
        record
            .bound
            .writes
            .queued
            .iter()
            .any(|queued| queued.id == row.id)
    }) else {
        return Ok(Vec::new());
    };
    let bound = &mut record.bound;
    let save = bound
        .writes
        .queued
        .iter()
        .find(|queued| queued.id == row.id)
        .map_or(0, |queued| queued.save);
    let later: Vec<String> = bound
        .writes
        .queued
        .iter()
        .filter(|queued| queued.save >= save && queued.id != row.id)
        .map(|queued| queued.id.clone())
        .collect();
    let mut withdrawn = Vec::new();
    for id in later.iter().rev() {
        let Some(write) = crate::store::queued_write(conn, id)? else {
            continue;
        };
        if !state::unsent(&write) || crate::store::last_sent_seq(conn, id)?.is_some() {
            continue;
        }
        let held = crate::store::held_for(conn, id)?;
        crate::store::withdraw(conn, &write, &held)?;
        withdrawn.push(id.clone());
    }
    crate::row_writes::flush(conn)?;
    bound
        .writes
        .queued
        .retain(|queued| !withdrawn.contains(&queued.id));
    for id in &withdrawn {
        bound.bases.remove_sent(id);
    }
    bound.held = Some(Hold::BaseGone);
    record.keep(conn)?;
    Ok(withdrawn)
}

/// Marks the files bound to `item_id` as holding bytes the server did not take, unless an update later than `edit` is queued: the file then holds that one's bytes and waits on its answer. The record holds the base they are sent again on.
pub(crate) fn untake_latest_save(
    conn: &rusqlite::Connection,
    edit: &crate::model::QueuedWrite,
    item_id: &str,
) -> Result<()> {
    let later: bool = conn.query_row(
        "SELECT EXISTS (
           SELECT 1 FROM queue
            WHERE kind = ?2 AND item_id = ?1
              AND seq > (SELECT seq FROM queue WHERE id = ?3))",
        rusqlite::params![item_id, WriteKind::UpdateItem.as_str(), edit.id],
        |row| row.get(0),
    )?;
    if !later {
        state::untake(conn, item_id)?;
    }
    Ok(())
}

/// The answer the server gave a send; a send with no answer and no row was withdrawn.
fn answer_sent(
    conn: &rusqlite::Connection,
    bases: &mut Bases,
    write: &str,
    taken: bool,
) -> Result<()> {
    let Some((receipt, body)) = crate::store::restored::answer_of(conn, write)? else {
        bases.remove_sent(write);
        return Ok(());
    };
    let Some(version) = receipt.version else {
        bases.remove_sent(write);
        return Ok(());
    };
    // A repeated create answers the item as it stands, which may have moved on elsewhere: the file holds version 1.
    let acknowledged = crate::store::queued_write(conn, write)?.is_some_and(|row| {
        row.kind == WriteKind::CreateItem
            && row
                .answer
                .as_deref()
                .and_then(|answer| serde_json::from_str::<Value>(answer).ok())
                .is_some_and(|answer| answer["acknowledged"] == Value::Bool(true))
    });
    if acknowledged {
        let print = match version {
            1 => receipt.fingerprint.clone(),
            _ => None,
        };
        bases.answer(write, 1, print, None);
        return Ok(());
    }
    let fingerprint = match receipt.fingerprint {
        Some(print) => Some(print),
        None => bases::print_at(conn, &receipt.id, version)?,
    };
    let merged = taken
        && match &receipt.base {
            crate::store::restored::Base::Proven { version: base, .. } => version > base + 1,
            crate::store::restored::Base::Unproven => crate::store::queued_write(conn, write)?
                .and_then(|row| row.base_version)
                .is_some_and(|base| version > base + 1),
            crate::store::restored::Base::Absent => false,
        };
    // folder-documents/version-merged-unproven: with no body to keep, the answer proves nothing.
    let (fingerprint, kept) = if merged {
        match body
            .as_deref()
            .and_then(|body| serde_json::from_str::<Value>(body).ok())
            .and_then(|body| body.get("properties").and_then(Value::as_object).cloned())
        {
            Some(kept) => (fingerprint, Some(kept)),
            None => (None, None),
        }
    } else {
        (fingerprint, None)
    };
    bases.answer(write, version, fingerprint, kept);
    Ok(())
}

fn gone_before_its_move(row: &crate::model::QueuedWrite) -> bool {
    row.kind == WriteKind::UpdateEdge
        && row.verdict == Some(crate::model::Verdict::Refused)
        && row.reason.as_deref() == Some("edge_not_found")
}

pub(super) struct MovedLine {
    from: String,
    pub(super) to: state::Line,
}

pub(super) fn moved_line(
    conn: &rusqlite::Connection,
    row: &crate::model::QueuedWrite,
    bound: &state::Bound,
) -> Result<Option<MovedLine>> {
    let (Some(source), Some(target), Some(edge_id)) = (&row.item_id, &row.to_id, &row.edge_id)
    else {
        return Ok(None);
    };
    let body: Value = serde_json::from_str(&crate::store::payload_of(conn, &row.id)?)?;
    let (end, from, to) = match (body["from_id"].as_str(), body["to_id"].as_str()) {
        (None, Some(to)) if source == &bound.item_id => {
            (marfa_rules::catalog::End::From, target, to)
        }
        (Some(to), None) if target == &bound.item_id => (marfa_rules::catalog::End::To, source, to),
        _ => return Ok(None),
    };
    let edge_type = match crate::store::edge_ends(conn, edge_id)? {
        Some(edge) => edge.edge_type,
        None => match bound
            .lines
            .iter()
            .find(|line| line.end == end && line.other == to)
        {
            Some(line) => line.edge_type.clone(),
            None => return Ok(None),
        },
    };
    Ok(Some(MovedLine {
        from: from.clone(),
        to: state::Line {
            edge_type,
            end,
            other: to.to_string(),
        },
    }))
}

fn edge_change(
    conn: &rusqlite::Connection,
    row: &crate::model::QueuedWrite,
    item_id: &str,
) -> Result<Option<state::Change>> {
    let (Some(source), Some(target)) = (&row.item_id, &row.to_id) else {
        return Ok(None);
    };
    let body: Value = serde_json::from_str(&crate::store::payload_of(conn, &row.id)?)?;
    let Some(edge_type) = body["edge_type"].as_str() else {
        return Ok(None);
    };
    let (end, other) = if source == item_id {
        (marfa_rules::catalog::End::From, target)
    } else {
        (marfa_rules::catalog::End::To, source)
    };
    Ok(Some(state::Change::Edge {
        line: state::Line {
            edge_type: edge_type.to_string(),
            end,
            other: other.clone(),
        },
        shown: row.kind == WriteKind::CreateEdge,
    }))
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Drained {
    #[serde(flatten)]
    pub report: crate::DrainReport,
    pub gave_way: usize,
    #[serde(skip)]
    pub(crate) withdrawn: HashSet<String>,
    /// Files judging bound that keep a line their item's record shows a pull took out.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub flagged: Vec<super::Flagged>,
    #[serde(skip)]
    pub(super) judging: Judging,
}

impl Drained {
    pub(crate) fn absorb(&mut self, later: Drained) {
        self.report.absorb(later.report);
        self.gave_way += later.gave_way;
        self.withdrawn.extend(later.withdrawn);
        self.flagged.extend(later.flagged);
        let withdrawn = &self.withdrawn;
        self.report
            .verdicts
            .retain(|verdict| !withdrawn.contains(&verdict.id));
    }
}

impl Folder {
    /// Its passes are one drain: another on the store waits for all of them.
    pub fn drain(&self) -> Result<Drained> {
        self.drain_in(false)
    }

    pub(super) fn has_unanswered_writes(&self) -> bool {
        self.core
            .conn()
            .and_then(|conn| crate::store::has_unanswered_writes(&conn))
            .unwrap_or(true)
    }

    pub(super) fn drain_in(&self, watched: bool) -> Result<Drained> {
        self.refuse_if_restored()?;
        self.drain_keeping(watched).map_err(|cut| cut.error)
    }

    // Each step of `drain_keeping` that queues a write of its own and sends it before any catch-up: a new one belongs here too.
    pub(super) fn may_queue(&self) -> Result<bool> {
        let copies = {
            let conn = self.core.conn()?;
            if !state::bound_judging(&conn)?.is_empty()
                || !state::bound_giving_beside(&conn)?.is_empty()
                || !state::bound_placement_due(&conn)?.is_empty()
            {
                return Ok(true);
            }
            state::bound_to_copies(&conn)?
        };
        for copy in copies {
            if copy.held.is_none()
                && (copy.bases.edges_due || self.placement(&copy.item_id)?.is_none())
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn drain_keeping(
        &self,
        watched: bool,
    ) -> std::result::Result<Drained, Cut<Drained>> {
        let one = self.core.one_drain();
        let mut report = crate::DrainReport::empty();
        let mut flagged = Vec::new();
        let mut judging = Judging::default();
        let ended = self
            .clear_answered_if_due()
            .and_then(|_| self.drain_remaking(&one, &mut report))
            // After the drain, so writes the judging waits on have their answers.
            .and_then(
                |()| match self.judge_held(watched, &mut flagged, &mut judging)? {
                    true => self.drain_remaking(&one, &mut report),
                    false => Ok(()),
                },
            )
            // Before the pull writes a copy that just landed over its file.
            .and_then(|()| {
                match self.add_copy_edges(&mut flagged)? | self.place_landed_copies()? {
                    true => self.drain_remaking(&one, &mut report),
                    false => Ok(()),
                }
            })
            .err();
        // Only a watch reads what judging left.
        let judging = if watched { judging } else { Judging::default() };
        if let Some(drain_error) = ended {
            let error = self
                .remember_refusals(&report)
                .and_then(|()| self.settle_generations())
                .and_then(|()| self.hold_refused())
                .err()
                .unwrap_or(drain_error);
            return Err(Cut {
                error,
                settled: Box::new(Drained {
                    report,
                    gave_way: 0,
                    withdrawn: HashSet::new(),
                    flagged,
                    judging,
                }),
            });
        }
        let settled = (|| {
            self.make_edges_gone_before_their_move()?;
            let gave_way = self.settle_placements(&mut report, watched)?;
            // After the refusals and give-ways that settle a copy's placement, before the pull.
            self.place_landed_copies()?;
            self.keep_wait(&report)?;
            self.settle_generations()?;
            self.hold_refused()?;
            Ok(gave_way)
        })();
        let drained = |report, (gave_way, withdrawn), flagged| Drained {
            report,
            gave_way,
            withdrawn,
            flagged,
            judging,
        };
        match settled {
            Ok(gave_way) => Ok(drained(report, gave_way, flagged)),
            Err(error) => Err(Cut {
                error,
                settled: Box::new(drained(report, (0, HashSet::new()), flagged)),
            }),
        }
    }

    fn drain_remaking(
        &self,
        one: &std::sync::MutexGuard<'_, ()>,
        report: &mut crate::DrainReport,
    ) -> Result<()> {
        loop {
            match self.core.drain_held(one) {
                Ok(later) => report.absorb(later),
                Err(cut) => {
                    report.absorb(*cut.settled);
                    return Err(cut.error);
                }
            }
            if report.stopped.is_some()
                || report.unavailable.is_some()
                || self.make_edges_gone_before_their_move()? == 0
            {
                return Ok(());
            }
        }
    }

    /// folder-documents/version-record-base: an answered send becomes the file's base, and a refused, dead or withdrawn one leaves the record.
    pub(super) fn settle_generations(&self) -> Result<()> {
        use crate::model::Verdict;
        let conn = self.core.conn()?;
        for mut record in state::records_sending(&conn)? {
            let bound = &mut record.bound;
            let before = bound.bases.clone();
            let settled = bound.bases.sent_writes();
            for write in settled.clone() {
                match crate::store::queued_write(&conn, &write)? {
                    Some(row) => match row.verdict {
                        None | Some(Verdict::Blocked) => {}
                        Some(Verdict::Refused) => {
                            bound.bases.remove_sent(&write);
                        }
                        Some(Verdict::Dead) => {
                            bound.bases.mark_dead(&write);
                        }
                        Some(Verdict::Accepted | Verdict::Merged) => {
                            answer_sent(&conn, &mut bound.bases, &write, true)?;
                        }
                        // The server kept its own: the answer is a base, and the save kept nothing.
                        Some(Verdict::Conflicted) => {
                            answer_sent(&conn, &mut bound.bases, &write, false)?;
                        }
                    },
                    None => answer_sent(&conn, &mut bound.bases, &write, true)?,
                }
            }
            for queued in &bound.writes.queued {
                let Some(line) = queued.line else {
                    continue;
                };
                // The bound may have let an answered send go; it is not taken again.
                if settled.contains(&queued.id)
                    || bound
                        .bases
                        .held
                        .iter()
                        .any(|generation| generation.write() == Some(&queued.id))
                {
                    continue;
                }
                let answered = crate::store::queued_write(&conn, &queued.id)?.is_some_and(|row| {
                    matches!(row.verdict, Some(Verdict::Accepted | Verdict::Merged))
                });
                if answered {
                    let mut generation = Generation::sent(&queued.id, 0, Some(line), false);
                    generation.read_back = true;
                    bound.bases.add_sent(generation, None);
                    answer_sent(&conn, &mut bound.bases, &queued.id, true)?;
                }
            }
            if bound.bases != before {
                record.keep(&conn)?;
            }
        }
        Ok(())
    }

    pub(super) fn hold_refused(&self) -> Result<()> {
        let conn = self.core.conn()?;
        for mut record in state::records_awaiting(&conn)? {
            let bound = &mut record.bound;
            let was = (
                bound.writes.clone(),
                bound.lines.clone(),
                bound.edit_line,
                bound.held.clone(),
            );
            let queue = crate::store::queued_writes_named(&conn, &waited_on(bound))?;
            for verdict in &queue {
                let Some(at) = bound.writes.queued.iter().position(|q| q.id == verdict.id) else {
                    continue;
                };
                let save = bound.writes.queued[at].save;
                let row = verdict;
                let mut moved: Option<MovedLine> = None;
                let change = match row.kind {
                    WriteKind::UpdateItem => state::Change::Edit,
                    WriteKind::AddTag => state::Change::AddTag(row.tag.clone().unwrap_or_default()),
                    WriteKind::RemoveTag => {
                        state::Change::RemoveTag(row.tag.clone().unwrap_or_default())
                    }
                    WriteKind::TransitionItem => {
                        let body: Value =
                            serde_json::from_str(&crate::store::payload_of(&conn, &row.id)?)?;
                        match body["state"].as_str().and_then(|state| state.parse().ok()) {
                            Some(state) => state::Change::State(state),
                            None => continue,
                        }
                    }
                    WriteKind::CreateEdge | WriteKind::DeleteEdge => {
                        match edge_change(&conn, row, &bound.item_id)? {
                            Some(change) => change,
                            None => continue,
                        }
                    }
                    WriteKind::UpdateEdge => match moved_line(&conn, row, bound)? {
                        Some(line) => {
                            let change = state::Change::Edge {
                                line: line.to.clone(),
                                shown: true,
                            };
                            moved = Some(line);
                            change
                        }
                        None => continue,
                    },
                    _ => continue,
                };
                let change = default_edges::as_default(change, bound, at);
                if moved.is_some() && gone_before_its_move(row) {
                    continue;
                }
                let gone = row.kind == WriteKind::DeleteEdge
                    && verdict.reason.as_deref() == Some("edge_not_found");
                let over_limit = verdict
                    .reason
                    .as_deref()
                    .and_then(|reason| over_limit_held(reason, verdict.refusal.as_ref()));
                let ends_size_hold = over_limit.is_none()
                    && verdict.verdict != Some(crate::model::Verdict::Conflicted)
                    && matches!(change, state::Change::Edit)
                    && save == bound.writes.save
                    && bound.writes.queued[at].line.is_some();
                match verdict.verdict {
                    Some(crate::model::Verdict::Refused) if over_limit.is_some() => {
                        bound.held = over_limit;
                    }
                    Some(crate::model::Verdict::Refused) if !gone => {
                        let code = verdict.reason.clone().unwrap_or_default();
                        let message = row
                            .answer
                            .as_deref()
                            .and_then(|answer| serde_json::from_str::<Value>(answer).ok())
                            .and_then(|answer| {
                                answer["error"]["message"].as_str().map(str::to_string)
                            });
                        let after = match &change {
                            state::Change::Edge { shown: true, .. }
                                if row.kind == WriteKind::CreateEdge =>
                            {
                                crate::met::refused_at(&conn, &row.id, row.answer.as_deref())?
                            }
                            _ => None,
                        };
                        if let Some(moved) = &moved {
                            for line in &mut bound.lines {
                                if *line == moved.to {
                                    line.other = moved.from.clone();
                                }
                            }
                        }
                        let refused = state::Refused {
                            reason: default_edges::reason_of(
                                &change,
                                match message {
                                    Some(message) => format!("{code}: {message}"),
                                    None => code,
                                },
                            ),
                            change,
                            save,
                            after,
                        };
                        bound.writes.keep_refused(refused);
                    }
                    Some(
                        crate::model::Verdict::Accepted
                        | crate::model::Verdict::Merged
                        | crate::model::Verdict::Refused,
                    ) => {
                        bound.writes.refused.retain(|refused| {
                            refused.save >= save || !change.supersedes(&refused.change)
                        });
                    }
                    Some(crate::model::Verdict::Conflicted) => {}
                    Some(crate::model::Verdict::Dead) => continue,
                    _ => continue,
                }
                if ends_size_hold && matches!(bound.held, Some(Hold::OverLimit(_))) {
                    bound.held = None;
                }
                let spent = bound.writes.queued.remove(at).line;
                if verdict.verdict != Some(crate::model::Verdict::Refused)
                    && let Some(line) = spent
                {
                    bound.edit_line = Some(bound.edit_line.unwrap_or(0).max(line));
                }
            }
            if (&bound.writes, &bound.lines, bound.edit_line, &bound.held)
                != (&was.0, &was.1, was.2, &was.3)
            {
                record.keep(&conn)?;
            }
        }
        Ok(())
    }

    pub(super) fn make_edges_gone_before_their_move(&self) -> Result<usize> {
        let mut made = 0;
        let records = state::records_awaiting(&*self.core.conn()?)?;
        for mut record in records {
            let bound = &mut record.bound;
            let queue = crate::store::queued_writes_named(&*self.core.conn()?, &waited_on(bound))?;
            let mut changed = false;
            let mut at = 0;
            while at < bound.writes.queued.len() {
                let Some(row) = queue
                    .iter()
                    .find(|row| row.id == bound.writes.queued[at].id)
                else {
                    at += 1;
                    continue;
                };
                if !gone_before_its_move(row) {
                    at += 1;
                    continue;
                }
                let Some(moved) = moved_line(&*self.core.conn()?, row, bound)? else {
                    at += 1;
                    continue;
                };
                let body: Value =
                    serde_json::from_str(&crate::store::payload_of(&*self.core.conn()?, &row.id)?)?;
                let (from_id, to_id) = match moved.to.end {
                    marfa_rules::catalog::End::From => {
                        (bound.item_id.clone(), moved.to.other.clone())
                    }
                    marfa_rules::catalog::End::To => {
                        (moved.to.other.clone(), bound.item_id.clone())
                    }
                };
                if let Some(edge_id) = row.edge_id.as_deref() {
                    let mut conn = self.core.conn()?;
                    let tx = conn.transaction()?;
                    crate::store::restored::let_go_of_replaced_edge(&tx, edge_id)?;
                    tx.commit()?;
                }
                let made_again = self.core.create_edge(&crate::model::EdgeDraft {
                    from_id,
                    to_id,
                    edge_type: moved.to.edge_type.clone(),
                    properties: body["properties"].as_object().cloned().unwrap_or_default(),
                    id: None,
                });
                // Left for a later drain, as the move still asks for it.
                if made_again.as_ref().is_err_and(removal_holds) {
                    at += 1;
                    continue;
                }
                changed = true;
                match made_again {
                    Err(error) if local_admission_refusal(&error) => {
                        let save = bound.writes.queued.remove(at).save;
                        let refused = state::Refused {
                            change: state::Change::Edge {
                                line: moved.to,
                                shown: true,
                            },
                            save,
                            reason: local_refusal_reason(&error),
                            after: None,
                        };
                        bound.writes.keep_refused(refused);
                    }
                    other => {
                        bound.writes.queued[at].id = other?.id;
                        made += 1;
                        at += 1;
                    }
                }
            }
            if changed {
                record.keep(&*self.core.conn()?)?;
            }
        }
        Ok(made)
    }
}
