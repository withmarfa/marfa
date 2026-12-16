use std::collections::HashSet;

use rusqlite::Connection;

use super::{Folder, PLACEMENT_EDGE, relink, state};
use crate::model::EdgeDraft;
use crate::{Result, store};
use marfa_rules::catalog::End;

impl Folder {
    pub(super) fn clear_answered_if_due(&self) -> Result<usize> {
        let due = {
            let conn = self.core.conn()?;
            store::holds_clearable_answers(&conn)?
                || (store::holds_refused_edge_create(&conn)?
                    && match self.unrecorded(&conn)? {
                        Some(kept) => !settled_edge_refusals(&conn, &kept)?.is_empty(),
                        None => false,
                    })
        };
        if due { self.clear_answered() } else { Ok(0) }
    }

    pub(super) fn clear_answered(&self) -> Result<usize> {
        self.core.lock.refuse_unless_writer()?;
        if !self
            .core
            .http()
            .is_ok_and(crate::http::Http::origin_admitted)
        {
            return Ok(0);
        }
        let mut conn = self.core.conn()?;
        let tx = conn.transaction()?;
        crate::body::rule::after_answers_in(&tx, None)?;
        let Some(kept) = self.unrecorded(&tx)? else {
            return Ok(0);
        };
        let mut cleared = store::forget_answered_except(&tx, &kept)?;
        for id in settled_edge_refusals(&tx, &kept)? {
            if store::discard(&tx, &id)? {
                cleared += 1;
            }
        }
        tx.commit()?;
        Ok(cleared)
    }

    fn unrecorded(&self, conn: &Connection) -> Result<Option<HashSet<String>>> {
        let Ok(mut kept) = store::awaited_by_files(conn) else {
            return Ok(None);
        };
        kept.extend(relink::unsettled(conn)?);
        Ok(Some(kept))
    }
}

fn settled_edge_refusals(conn: &Connection, kept: &HashSet<String>) -> Result<Vec<String>> {
    let mut settled = Vec::new();
    for refused in store::refused_edge_creates(conn)? {
        if refused.asked.edge_type != PLACEMENT_EDGE
            && !kept.contains(&refused.id)
            && (refused.carried_by_later_create(conn)?
                || (refused.satisfied_by_server(conn)? && !shown_by_a_file(conn, &refused.asked)?))
            && refused.nothing_rests_on_it(conn)?
        {
            settled.push(refused.id);
        }
    }
    Ok(settled)
}

fn shown_by_a_file(conn: &Connection, edge: &EdgeDraft) -> Result<bool> {
    let ends = [
        (&edge.from_id, End::From, &edge.to_id),
        (&edge.to_id, End::To, &edge.from_id),
    ];
    for (item, end, other) in ends {
        let line = state::Line {
            edge_type: edge.edge_type.clone(),
            end,
            other: other.clone(),
        };
        let records = state::records_of(conn, item)?;
        if records.iter().any(|record| shows(&record.bound, &line)) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn shows(bound: &state::Bound, line: &state::Line) -> bool {
    bound.writes.refused.iter().any(|refused| {
        matches!(
            &refused.change,
            state::Change::Edge { line: shown, .. } | state::Change::DefaultEdge { line: shown, .. }
                if shown == line
        )
    }) || bound
        .writes
        .landing
        .as_ref()
        .and_then(|landing| landing.before.as_deref())
        .is_some_and(|before| shows(before, line))
}
