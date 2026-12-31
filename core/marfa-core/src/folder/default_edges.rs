use super::{
    Flagged, Folder, Map, Result, Settings, Value, local_admission_refusal, local_refusal_reason,
    removal_holds, state,
};
use marfa_rules::catalog::End;
use rusqlite::Connection;

#[derive(Default)]
pub(super) struct Defaulted {
    queued: Vec<String>,
    refused: Vec<(state::Line, String)>,
    file: bool,
}

impl Defaulted {
    pub(super) fn add_to(self, writes: &mut state::Writes) {
        let save = writes.save;
        writes
            .queued
            .extend(self.queued.into_iter().map(|id| state::Queued {
                id,
                save,
                line: None,
                default: true,
            }));
        for (line, reason) in self.refused {
            refuse(writes, &line, self.file, reason);
        }
    }
}

pub(super) fn default_reason(line: &state::Line, file: bool, reason: &str) -> String {
    let how = if reason.contains(crate::store::ITEM_BEING_REMOVED) {
        "it is sent once the removal ends"
    } else if file {
        "make that edge in an app, or take it out of the folder's defaults"
    } else {
        "write that line in the file to apply it"
    };
    format!(
        "{reason} (the folder's default {} edge to {} was not applied; {how})",
        line.edge_type, line.other
    )
}

fn refuse(writes: &mut state::Writes, line: &state::Line, file: bool, reason: String) {
    let change = state::Change::DefaultEdge {
        line: line.clone(),
        file,
    };
    writes
        .refused
        .retain(|refused| !change.supersedes(&refused.change));
    writes.refused.push(state::Refused {
        write: None,
        change,
        save: writes.save,
        reason: default_reason(line, file, &reason),
        after: None,
    });
}

fn end_of(edge_type: &str) -> End {
    if edge_type == crate::filter::PARENT_OF {
        End::To
    } else {
        End::From
    }
}

pub(super) fn default_lines(
    settings: &Settings,
    front: Option<(&Map<String, Value>, &super::EdgeTypes)>,
) -> Vec<state::Line> {
    let mut lines = Vec::new();
    for (edge_type, targets) in &settings.defaults.edges {
        let end = end_of(edge_type);
        if let Some((front, types)) = front
            && let Some(name) = types.get(edge_type).and_then(|def| def.name_at(end))
            && front.contains_key(name)
        {
            continue;
        }
        for target in targets {
            lines.push(state::Line {
                edge_type: edge_type.clone(),
                end,
                other: target.clone(),
            });
        }
    }
    lines
}

pub(super) fn default_edges_of(
    settings: &Settings,
    front: Option<(&Map<String, Value>, &super::EdgeTypes)>,
) -> Vec<(End, String, String)> {
    default_lines(settings, front)
        .into_iter()
        .map(|line| (line.end, line.edge_type, line.other))
        .collect()
}

impl Folder {
    pub(super) fn queue_default_edges(
        conn: &Connection,
        path: &str,
        item_id: &str,
        settings: &Settings,
        front: Option<(&Map<String, Value>, &super::EdgeTypes)>,
        flagged: &mut Vec<Flagged>,
    ) -> Result<Defaulted> {
        let mut defaulted = Defaulted {
            file: front.is_none(),
            ..Defaulted::default()
        };
        for line in default_lines(settings, front) {
            match Self::make_default_edge(conn, item_id, &line)? {
                Ok(id) => defaulted.queued.push(id),
                Err(reason) => {
                    flagged.push(Flagged::default_edge_refused(
                        path,
                        default_reason(&line, defaulted.file, &reason),
                    ));
                    defaulted.refused.push((line, reason));
                }
            }
        }
        Ok(defaulted)
    }

    fn make_default_edge(
        conn: &Connection,
        item_id: &str,
        line: &state::Line,
    ) -> Result<std::result::Result<String, String>> {
        let (from_id, to_id) = match line.end {
            End::To => (line.other.clone(), item_id.to_string()),
            End::From => (item_id.to_string(), line.other.clone()),
        };
        crate::store::refuse_unless_whole(conn)?;
        let draft = crate::model::EdgeDraft {
            from_id,
            to_id,
            edge_type: line.edge_type.clone(),
            ..Default::default()
        };
        let made = crate::store::catalog_scope(conn, |conn| {
            crate::edge_writes::queue_edge(conn, &draft, &[])
        });
        match made {
            // A removal's hold is kept as the copy's refusal, which a later scan sends again.
            Err(error) if local_admission_refusal(&error) || removal_holds(&error) => {
                Ok(Err(local_refusal_reason(&error)))
            }
            Err(error) => Err(error),
            Ok(queued) => Ok(Ok(queued.id)),
        }
    }

    pub(super) fn holds_edge(&self, item_id: &str, line: &state::Line) -> Result<bool> {
        let (source, target) = match line.end {
            End::To => (line.other.as_str(), item_id),
            End::From => (item_id, line.other.as_str()),
        };
        let edges = match line.end {
            End::To => self.core.edges_to(item_id)?,
            End::From => self.core.edges_from(item_id)?,
        };
        let waiting = |edge: &crate::model::Edge| -> Result<bool> {
            Ok(!crate::store::read_writes(
                &*self.core.conn()?,
                "WHERE edge_id = ?1 AND kind = ?2 AND verdict IS NULL",
                [
                    edge.id.as_str(),
                    crate::model::WriteKind::CreateEdge.as_str(),
                ],
            )?
            .is_empty())
        };
        for edge in edges {
            if edge.edge_type == line.edge_type
                && edge.from_id == source
                && edge.to_id == target
                && (edge.version > 0 || waiting(&edge)?)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn settle_default_edges(&self, settings: &Settings) -> Result<()> {
        let records = state::records_refused(&*self.core.conn()?)?;
        for mut record in records {
            let bound = &mut record.bound;
            if !bound.writes.refused.iter().any(is_default) {
                continue;
            }
            let was = bound.writes.clone();
            let live = self.core.get(&bound.item_id)?.is_some();
            let awaits_restore = !live
                && bound.writes.placement_refused()
                && crate::store::item_held(&*self.core.conn()?, &bound.item_id)?;
            let owed: Vec<state::Refused> = std::mem::take(&mut bound.writes.refused);
            for refused in owed {
                let state::Change::DefaultEdge { line, file } = &refused.change else {
                    bound.writes.refused.push(refused);
                    continue;
                };
                let wanted = (live || awaits_restore)
                    && settings
                        .defaults
                        .edges
                        .get(&line.edge_type)
                        .is_some_and(|targets| targets.contains(&line.other))
                    && !bound
                        .lines
                        .iter()
                        .any(|held| held.edge_type == line.edge_type && held.end == line.end);
                if !wanted || self.holds_edge(&bound.item_id, line)? {
                    continue;
                }
                if awaits_restore
                    || (!super::copy_refused(&refused) && refused.save >= bound.writes.save)
                {
                    bound.writes.refused.push(refused);
                    continue;
                }
                match self
                    .core
                    .queueing(|tx| Self::make_default_edge(tx, &bound.item_id, line))?
                {
                    Ok(id) => {
                        let save = bound.writes.save;
                        bound.writes.queued.push(state::Queued {
                            id,
                            save,
                            line: None,
                            default: true,
                        });
                    }
                    Err(reason) => {
                        refuse(&mut bound.writes, line, *file, reason);
                    }
                }
            }
            if bound.writes != was {
                record.keep(&*self.core.conn()?)?;
            }
        }
        Ok(())
    }
}

fn is_default(refused: &state::Refused) -> bool {
    matches!(refused.change, state::Change::DefaultEdge { .. })
}

pub(super) fn as_default(
    change: state::Change,
    bound: &state::Bound,
    queued: usize,
) -> state::Change {
    match change {
        state::Change::Edge { line, .. } if bound.writes.queued[queued].default => {
            state::Change::DefaultEdge {
                line,
                file: bound.blob.is_some(),
            }
        }
        other => other,
    }
}

pub(super) fn reason_of(change: &state::Change, reason: String) -> String {
    match change {
        state::Change::DefaultEdge { line, file } => default_reason(line, *file, &reason),
        _ => reason,
    }
}
