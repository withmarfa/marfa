use super::{
    Folder, HashSet, Result, Serialize, Value, WriteKind, default_edges, local_admission_refusal,
    local_refusal_reason, over_limit_held, over_limit_words, removal_holds, state, waited_on,
};
use crate::drain::Cut;
use crate::model::BlockedReason;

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
    pub rebased: usize,
    pub gave_way: usize,
    #[serde(skip)]
    pub(crate) withdrawn: HashSet<String>,
}

impl Drained {
    pub(crate) fn absorb(&mut self, later: Drained) {
        self.report.absorb(later.report);
        self.rebased += later.rebased;
        self.gave_way += later.gave_way;
        self.withdrawn.extend(later.withdrawn);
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
        self.drain_keeping(watched).map_err(|cut| cut.error)
    }

    pub(super) fn drain_keeping(
        &self,
        watched: bool,
    ) -> std::result::Result<Drained, Cut<Drained>> {
        let one = self.core.one_drain();
        let mut report = crate::DrainReport::empty();
        let mut rebased = 0;
        let ended = self
            .clear_answered_if_due()
            .and_then(|_| self.drain_rebasing(&one, &mut report, &mut rebased))
            .err();
        if let Some(drain_error) = ended {
            let error = self
                .remember_refusals(&report)
                .and_then(|()| self.hold_refused())
                .err()
                .unwrap_or(drain_error);
            return Err(Cut {
                error,
                settled: Box::new(Drained {
                    report,
                    rebased,
                    gave_way: 0,
                    withdrawn: HashSet::new(),
                }),
            });
        }
        let settled = (|| {
            self.make_edges_gone_before_their_move()?;
            let gave_way = self.settle_placements(&mut report, watched)?;
            self.keep_wait(&report)?;
            self.hold_refused()?;
            Ok(gave_way)
        })();
        let drained = |report, (gave_way, withdrawn)| Drained {
            report,
            rebased,
            gave_way,
            withdrawn,
        };
        match settled {
            Ok(gave_way) => Ok(drained(report, gave_way)),
            Err(error) => Err(Cut {
                error,
                settled: Box::new(drained(report, (0, HashSet::new()))),
            }),
        }
    }

    fn drain_rebasing(
        &self,
        one: &std::sync::MutexGuard<'_, ()>,
        report: &mut crate::DrainReport,
        rebased: &mut usize,
    ) -> Result<()> {
        loop {
            match self.core.drain_held(one) {
                Ok(later) => report.absorb(later),
                Err(cut) => {
                    report.absorb(*cut.settled);
                    return Err(cut.error);
                }
            }
            if report.stopped.is_some() || report.unavailable.is_some() {
                return Ok(());
            }
            let now = self.rebase_thinned()? + self.make_edges_gone_before_their_move()?;
            if now == 0 {
                return Ok(());
            }
            *rebased += now;
        }
    }

    pub(super) fn hold_refused(&self) -> Result<()> {
        let conn = self.core.conn()?;
        for mut bound in state::bound_awaiting(&conn)? {
            let was = (
                bound.writes.clone(),
                bound.lines.clone(),
                bound.edit_line,
                bound.held.clone(),
            );
            let queue = crate::store::queued_writes_named(&conn, &waited_on(&bound))?;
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
                    WriteKind::UpdateEdge => match moved_line(&conn, row, &bound)? {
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
                let change = default_edges::as_default(change, &bound, at);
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
                if ends_size_hold
                    && bound
                        .held
                        .as_deref()
                        .is_some_and(|held| over_limit_words(held).is_some())
                {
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
                state::bind(&conn, &bound)?;
            }
        }
        Ok(())
    }

    pub(super) fn make_edges_gone_before_their_move(&self) -> Result<usize> {
        let mut made = 0;
        let bounds = state::bound_awaiting(&*self.core.conn()?)?;
        for mut bound in bounds {
            let queue = crate::store::queued_writes_named(&*self.core.conn()?, &waited_on(&bound))?;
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
                let Some(moved) = moved_line(&*self.core.conn()?, row, &bound)? else {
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
                state::bind(&*self.core.conn()?, &bound)?;
            }
        }
        Ok(made)
    }

    pub(super) fn rebase_thinned(&self) -> Result<usize> {
        let queue = crate::store::read_writes(
            &*self.core.conn()?,
            "WHERE kind = ?1 AND verdict = ?2 AND reason = ?3",
            [
                WriteKind::UpdateItem.as_str(),
                crate::model::Verdict::Blocked.as_str(),
                BlockedReason::AncestorUnavailable.as_str(),
            ],
        )?;
        let mut first: HashSet<&str> = HashSet::new();
        let mut rebased = 0;
        for row in &queue {
            let Some(item_id) = row.item_id.as_deref() else {
                continue;
            };
            if row.kind != WriteKind::UpdateItem
                || row.blocked_reason() != Some(BlockedReason::AncestorUnavailable)
                || !first.insert(item_id)
            {
                continue;
            }
            if self.core.rebase_on_held(&row.id)? {
                rebased += 1;
            }
        }
        Ok(rebased)
    }
}
