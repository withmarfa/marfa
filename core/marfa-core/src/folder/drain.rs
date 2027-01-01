use std::collections::BTreeSet;

use super::bases::{self, InCopy};
use super::basing;
use super::edge_types::EdgeTypes;
use super::judge::Judging;
use super::{
    Catalog, Folder, HashSet, Hold, Result, Serialize, Value, WriteKind, default_edges,
    local_admission_refusal, over_limit_held, removal_holds, shown, state, waited_on,
};
use crate::drain::Cut;
use crate::wire::WireWriteAnswer;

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
    let withdrawn = withdraw_unsent(conn, bound, &later)?;
    for id in &withdrawn {
        bound.bases.remove_sent(id);
    }
    bound.held = Some(Hold::BaseGone);
    record.keep(conn)?;
    Ok(withdrawn)
}

fn withdraw_unsent(
    conn: &rusqlite::Connection,
    bound: &mut state::Bound,
    ids: &[String],
) -> Result<Vec<String>> {
    let mut withdrawn = Vec::new();
    for id in ids.iter().rev() {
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
    let writes = &mut bound.writes;
    writes
        .queued
        .retain(|queued| !withdrawn.contains(&queued.id));
    writes.linked.retain(|id| !withdrawn.contains(id));
    Ok(withdrawn)
}

// A text with the links and embeds of `body` and nothing else.
fn links_alone(body: &str) -> String {
    let links = marfa_rules::body::links(body)
        .into_iter()
        .map(|link| format!("[[{link}]]"));
    let embeds = marfa_rules::body::embeds(body);
    links
        .chain(embeds.iter().map(|embed| embed.raw().to_string()))
        .collect::<Vec<_>>()
        .join("\n")
}

/// folder-documents/version-copy-links: in the transaction that takes `answer`, which sent the text of `row`'s file to a conflicted copy of the item it was for, the edge writes that text asked of that item leave the queue unsent. The server gave the copy the links of the text it holds, and those of the file's text now are due once the copy is read. Gives the withdrawn writes' ids.
pub(crate) fn send_links_to_copy(
    conn: &rusqlite::Connection,
    row: &crate::model::QueuedWrite,
    answer: &WireWriteAnswer,
) -> Result<Vec<String>> {
    let (Some(item), Some((_, holds))) = (row.item_id.as_deref(), copy_of(conn, answer)?) else {
        return Ok(Vec::new());
    };
    let catalog = crate::catalog::load(conn)?;
    let r#type = crate::store::read_type(conn, &row.id)?;
    let r#type = r#type.as_deref().unwrap_or(&answer.item.r#type);
    let body = super::fields::body_field(&catalog, r#type);
    if !holds.contains(body) {
        return Ok(Vec::new());
    }
    let payload: Value = serde_json::from_str(&crate::store::payload_of(conn, &row.id)?)?;
    let text = payload["properties"][body].as_str().unwrap_or_default();
    let mut records = state::records_of(conn, item)?;
    // The item can itself be the conflicted copy a file's text goes to.
    records.extend(
        state::records_in_copies(conn)?
            .into_iter()
            .filter(|record| record.bound.bases.copies().any(|held| held.item == item)),
    );
    let mut withdrawn = Vec::new();
    for mut record in records {
        // The saves whose text still goes to the item.
        let mut stays = BTreeSet::new();
        for queued in &record.bound.writes.queued {
            if let Some(write) = crate::store::queued_write(conn, &queued.id)?
                && write.id != row.id
                && write.kind == WriteKind::UpdateItem
                && write.item_id.as_deref() == Some(item)
                && basing::named_by(&write.body).contains(body)
            {
                stays.insert(queued.save);
            }
        }
        let bound = &mut record.bound;
        let mut asked = bound.writes.linked.clone();
        for queued in &bound.writes.queued {
            if stays.contains(&queued.save) {
                asked.retain(|id| *id != queued.id);
            }
        }
        withdrawn.extend(withdraw_unsent(conn, bound, &asked)?);
        bound.links.clear();
        bound.embeds.clear();
        bound.writes.unattached.clear();
        bound.writes.links_due = Some(links_alone(text));
        record.keep(conn)?;
    }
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

// The conflicted copy an answer made, and the fields it holds as the edit sent them.
fn copy_of(
    conn: &rusqlite::Connection,
    answer: &WireWriteAnswer,
) -> Result<Option<(String, BTreeSet<String>)>> {
    let Some(resolution) = &answer.conflict_resolution else {
        return Ok(None);
    };
    let Some(copy) = &resolution.conflicted_copy_id else {
        return Ok(None);
    };
    // The server gives the copy no link (`items/link-keep-both`).
    let link = crate::store::link_field(conn, &answer.item.r#type)?;
    let both = marfa_rules::conflict::Strategy::KeepBothCopies.word();
    let holds = resolution
        .strategy
        .iter()
        .filter(|(field, strategy)| strategy.as_str() == Some(both) && link.as_ref() != Some(field))
        .map(|(field, _)| field.clone())
        .collect();
    Ok(Some((copy.clone(), holds)))
}

fn went_to_a_copy(row: &crate::model::QueuedWrite, item: &str) -> bool {
    row.kind == WriteKind::UpdateItem && row.item_id.as_deref() != Some(item)
}

// Records an edit of the file's item that the drain sent to a conflicted copy (`queue-and-verdicts/edit-follows-copy`).
fn follow_to_copy(bound: &mut state::Bound, row: &crate::model::QueuedWrite) {
    let hash = Some(bound.content_hash.as_str());
    let as_sent = bound.bases.held.iter().any(|generation| {
        generation.write() == Some(&row.id) && generation.bytes.as_deref() == hash
    });
    bound.bases.remove_sent(&row.id);
    let fields = basing::named_by(&row.body);
    let (Some(copy), Some(latest)) = (&row.item_id, bound.bases.latest()) else {
        return;
    };
    let mut sent = latest.apart.clone();
    sent.retain(|field, _| fields.contains(field));
    for apart in sent.values_mut() {
        apart.owed &= !as_sent;
        let held = apart.copy.take().filter(|held| held.item == *copy);
        apart.copy = Some(InCopy {
            sent: Some(row.id.clone()),
            ..held.unwrap_or_else(|| InCopy::at(copy.clone(), 1, None))
        });
    }
    bound.bases.owe(sent);
}

fn settle_copies(conn: &rusqlite::Connection, bound: &mut state::Bound) -> Result<()> {
    use crate::model::Verdict;
    for write in bound.bases.sent_to_copies() {
        let row = crate::store::queued_write(conn, &write)?;
        let verdict = match &row {
            Some(row) if matches!(row.verdict, None | Some(Verdict::Blocked)) => continue,
            Some(row) => row.verdict,
            None => None,
        };
        if matches!(verdict, Some(Verdict::Refused | Verdict::Dead)) {
            // The copy didn't take it, so the next scan reads the file again and sends its text as an edit of the item.
            bound.content_hash = state::UNTAKEN.into();
            bound.bases.settle_in_copy(&write, |_| None);
            continue;
        }
        let landed = match row.and_then(|row| row.conflicted_copy_id) {
            Some(again) => Some(InCopy::at(again, 1, None)),
            None => crate::store::restored::answer_of(conn, &write)?.and_then(|(receipt, _)| {
                Some(InCopy::at(
                    receipt.id,
                    receipt.version?,
                    receipt.fingerprint,
                ))
            }),
        };
        bound.bases.settle_in_copy(&write, |held| {
            // Withdrawn, the edit leaves the copy as it was.
            Some(landed.clone().unwrap_or_else(|| {
                InCopy::at(held.item.clone(), held.version, held.fingerprint.clone())
            }))
        });
    }
    Ok(())
}

/// The answer the server gave a send; a send with no answer and no row was withdrawn.
fn answer_sent(
    conn: &rusqlite::Connection,
    bound: &mut state::Bound,
    (write, row): (&str, Option<&crate::model::QueuedWrite>),
    types: (&Catalog, &EdgeTypes),
) -> Result<()> {
    // The answer to a write of an edge gives the edge's version, never one of the note the file shows.
    let answered = match crate::store::restored::answer_of(conn, write)? {
        Some((receipt, body)) if receipt.subject == crate::model::Subject::Item => {
            receipt.version.map(|version| (receipt, body, version))
        }
        _ => None,
    };
    let Some((receipt, body, version)) = answered else {
        bound.bases.remove_sent(write);
        return Ok(());
    };
    let answer: Option<WireWriteAnswer> =
        row.and_then(|row| serde_json::from_str(row.answer.as_deref()?).ok());
    // A repeated create answers the item as it stands, which may have moved on elsewhere: the file holds version 1.
    if row.is_some_and(|row| row.kind == WriteKind::CreateItem)
        && answer.as_ref().is_some_and(|answer| answer.acknowledged)
    {
        let print = match version {
            1 => receipt.fingerprint.clone(),
            _ => None,
        };
        bound.bases.answer(write, 1, print, Default::default());
        return Ok(());
    }
    let print = match receipt.fingerprint {
        Some(print) => Some(print),
        None => bases::print_at(conn, &receipt.id, version)?,
    };
    let base = match &receipt.base {
        crate::store::restored::Base::Proven {
            version,
            fingerprint,
        } => Some((*version, Some(fingerprint.clone()))),
        crate::store::restored::Base::Unproven => {
            row.and_then(|row| Some((row.base_version?, None)))
        }
        crate::store::restored::Base::Absent => None,
    };
    let merged = base.as_ref().is_some_and(|(base, _)| version > base + 1);
    let copy = match &answer {
        Some(answer) => copy_of(conn, answer)?,
        None => None,
    };
    let conflicts_with_own = bound.content_hash == state::UNTAKEN
        && match (row, &answer) {
            (Some(row), Some(answer)) => crate::drain::against_its_own(conn, row, answer)?,
            _ => false,
        };
    let item = match answer {
        Some(answer) => Some(crate::model::Item::from_wire(answer.item, Vec::new())?),
        None => basing::server_item(conn, &receipt.id)?.filter(|item| item.version == version),
    };
    // folder-documents/version-merged-unproven: with no body to keep, the answer proves nothing.
    if merged && body.is_none() {
        bound.bases.answer(write, version, None, Default::default());
        return Ok(());
    }
    let sent = body
        .as_deref()
        .and_then(|body| serde_json::from_str::<Value>(body).ok())
        .unwrap_or_default();
    let apart = basing::answered(
        conn,
        bound,
        &basing::Answer {
            write,
            sent: &sent,
            base,
            at: (version, print.clone()),
            item: item.as_ref(),
            conflicts_with_own,
            copy,
        },
        types,
    )?;
    bound.bases.answer(write, version, print, apart);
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

/// folder-documents/version-record-base: an answered send becomes the file's base, and a refused, dead or withdrawn one leaves the record.
fn settle_generations(
    conn: &rusqlite::Connection,
    bound: &mut state::Bound,
    rows: &[crate::model::QueuedWrite],
    types: (&Catalog, &EdgeTypes),
) -> Result<()> {
    use crate::model::Verdict;
    for write in bound.bases.sent_writes() {
        match rows.iter().find(|row| row.id == write) {
            Some(row) if went_to_a_copy(row, &bound.item_id) => follow_to_copy(bound, row),
            Some(row) => match row.verdict {
                None | Some(Verdict::Blocked) => {}
                Some(Verdict::Refused) => {
                    let changed = basing::refused(conn, bound, row, types)?;
                    bound.bases.remove_sent(&write);
                    // Where a whole save is still sent, it carries what the refused one changed.
                    if bound
                        .bases
                        .latest()
                        .is_some_and(|left| left.is_sent() || !left.apart.is_empty())
                    {
                        bound.bases.owe(changed);
                    }
                }
                Some(Verdict::Dead) => {
                    bound.bases.mark_dead(&write);
                }
                Some(Verdict::Accepted | Verdict::Merged | Verdict::Conflicted) => {
                    answer_sent(conn, bound, (&write, Some(row)), types)?;
                }
            },
            None => answer_sent(conn, bound, (&write, None), types)?,
        }
    }
    settle_copies(conn, bound)?;
    Ok(())
}

fn writes_of(
    conn: &rusqlite::Connection,
    bound: &state::Bound,
) -> Result<Vec<crate::model::QueuedWrite>> {
    let mut named = waited_on(bound);
    named.extend(bound.bases.sent_writes());
    named.extend(bound.writes.linked.iter().cloned());
    crate::store::queued_writes_named(conn, &named)
}

fn settle(
    conn: &rusqlite::Connection,
    bound: &mut state::Bound,
    rows: &[crate::model::QueuedWrite],
    types: (&Catalog, &EdgeTypes),
) -> Result<()> {
    settle_generations(conn, bound, rows, types)?;
    take_off_answered(conn, bound, rows)
}

// folder-files/moved-unsent-change, folder-files/moved-refused-change: the record the file's next folder takes over, where the item may lack a change of the file. A push cut off after the answer can leave the record unsettled.
pub(super) fn left_unsent(
    conn: &rusqlite::Connection,
    bound: &state::Bound,
) -> Result<Option<state::Bound>> {
    use crate::model::Verdict;
    let mut rows = writes_of(conn, bound)?;
    for row in rows.iter_mut().filter(|row| state::unsent(row)) {
        // The next drain refuses it unsent.
        if refused_upload(conn, row)?.is_some() {
            row.verdict = Some(Verdict::Refused);
        }
    }
    let shows = |bound: &state::Bound| bound.writes.refused.iter().any(|it| it.change.shown());
    let refused = shows(bound) || rows.iter().any(|row| row.verdict == Some(Verdict::Refused));
    if bound.unproven() || !refused && !rows.iter().any(state::unsent) {
        return Ok(None);
    }
    let Some(repeats) = crate::store::repeats_of(conn, &rows)? else {
        return Ok(None);
    };
    let mut settled = bound.clone();
    let types = (&crate::catalog::load(conn)?, &EdgeTypes::load(conn)?);
    settle(conn, &mut settled, &rows, types)?;
    settled.writes.repeats = repeats;
    use state::Change::{AddTag, RemoveTag, State};
    let mut refused = settled.writes.refused.iter().map(|it| &it.change);
    let edit_waits = rows.iter().any(|row| {
        row.kind == WriteKind::UpdateItem
            && row.item_id.as_ref() == Some(&bound.item_id)
            && state::unsent(row)
    });
    // The record counts a refused tag or state as sent, so with it the next folder would drop that line unsaid. Without an edit the file may not be written again, and the record would keep it when its item leaves.
    if edit_waits && !refused.any(|change| matches!(change, AddTag(_) | RemoveTag(_) | State(_))) {
        settled.writes.tags = shown::shown(conn, &bound.item_id)?.and_then(|shown| shown.tags);
    }
    // An edit that waits sends again what it carries of a refused one.
    for queued in settled.writes.queued.clone() {
        if let Some(row) = rows.iter().find(|row| row.id == queued.id)
            && row.kind == WriteKind::UpdateItem
            && row.item_id.as_ref() == Some(&bound.item_id)
        {
            let writes = &mut settled.writes;
            writes.replace_refused(&state::Change::Edit, queued.save - 1, |field| {
                basing::carries(&row.body, field)
            });
        }
    }
    if shows(&settled) {
        settled.content_hash = state::UNTAKEN.into();
    }
    Ok(settled.carries_unsent().then_some(settled))
}

// The upload whose refusal refused `row` unsent: the server's reason is its answer.
fn refused_upload(
    conn: &rusqlite::Connection,
    row: &crate::model::QueuedWrite,
) -> Result<Option<crate::model::QueuedWrite>> {
    let uploads = crate::store::queued_writes_named(conn, &row.depends_on)?;
    Ok(uploads.into_iter().find(|upload| {
        upload.kind == WriteKind::UploadBlob
            && upload.verdict == Some(crate::model::Verdict::Refused)
    }))
}

fn take_off_answered(
    conn: &rusqlite::Connection,
    bound: &mut state::Bound,
    rows: &[crate::model::QueuedWrite],
) -> Result<()> {
    for verdict in rows {
        let Some(at) = bound.writes.queued.iter().position(|q| q.id == verdict.id) else {
            continue;
        };
        let save = bound.writes.queued[at].save;
        let row = verdict;
        // `settle_copies` keeps what became of it.
        if went_to_a_copy(row, &bound.item_id) {
            if !matches!(row.verdict, None | Some(crate::model::Verdict::Blocked)) {
                bound.writes.queued.remove(at);
            }
            continue;
        }
        let mut moved: Option<MovedLine> = None;
        let change = match row.kind {
            WriteKind::UpdateItem => state::Change::Edit,
            WriteKind::AddTag => state::Change::AddTag(row.tag.clone().unwrap_or_default()),
            WriteKind::RemoveTag => state::Change::RemoveTag(row.tag.clone().unwrap_or_default()),
            WriteKind::TransitionItem => {
                let body: Value = serde_json::from_str(&crate::store::payload_of(conn, &row.id)?)?;
                match body["state"].as_str().and_then(|state| state.parse().ok()) {
                    Some(state) => state::Change::State(state),
                    None => continue,
                }
            }
            WriteKind::CreateEdge | WriteKind::DeleteEdge => {
                match edge_change(conn, row, &bound.item_id)? {
                    Some(change) => change,
                    None => continue,
                }
            }
            WriteKind::UpdateEdge => match moved_line(conn, row, bound)? {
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
                let upload = refused_upload(conn, row)?;
                let said = upload.as_ref().unwrap_or(row);
                let code = said.reason.clone().unwrap_or_default();
                let message = said
                    .answer
                    .as_deref()
                    .and_then(|answer| serde_json::from_str::<Value>(answer).ok())
                    .and_then(|answer| answer["error"]["message"].as_str().map(str::to_string));
                let after = match &change {
                    state::Change::Edge { shown: true, .. }
                        if row.kind == WriteKind::CreateEdge =>
                    {
                        crate::met::refused_at(conn, &row.id, row.answer.as_deref())?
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
                let fields = match change {
                    state::Change::Edit => basing::changed_by(conn, row)?,
                    _ => BTreeSet::new(),
                };
                let refused = default_edges::explained(state::Refused {
                    reason: match message {
                        Some(message) => format!("{code}: {message}"),
                        None => code,
                    },
                    code: said.reason.clone(),
                    fields,
                    write: Some(row.id.clone()),
                    change,
                    save,
                    after,
                });
                bound.writes.keep_refused(refused);
            }
            Some(
                crate::model::Verdict::Accepted
                | crate::model::Verdict::Merged
                | crate::model::Verdict::Conflicted
                | crate::model::Verdict::Refused,
            ) => {
                bound
                    .writes
                    .replace_refused(&change, save - 1, |field| basing::carries(&row.body, field));
            }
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
    // A withdrawn write is never answered. One with a line stays, to say the file spent it.
    bound
        .writes
        .queued
        .retain(|queued| queued.line.is_some() || rows.iter().any(|row| row.id == queued.id));
    bound
        .writes
        .linked
        .retain(|id| rows.iter().any(|row| row.id == *id && state::unsent(row)));
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Drained {
    #[serde(flatten)]
    pub report: crate::DrainReport,
    pub gave_way: usize,
    #[serde(skip)]
    pub(crate) withdrawn: HashSet<String>,
    /// Files judging bound that keep a line their item's record shows a pull took out, and deleted files whose item the server kept.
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
        for kept in later.flagged {
            match self
                .flagged
                .iter_mut()
                .find(|told| told.same_deletion(&kept))
            {
                Some(told) => told.reason = kept.reason,
                None => self.flagged.push(kept),
            }
        }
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
        let _log = self.core.long_log()?;
        self.drain_keeping(watched).map_err(|cut| cut.error)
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
        if !watched {
            judging = judging.limit_alone();
        }
        if let Some(drain_error) = ended {
            let error = self
                .remember_refusals(&report)
                .and_then(|()| self.settle_answers())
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
            let (mut gave_way, mut withdrawn, moved) =
                self.settle_placements(&mut report, watched)?;
            if moved {
                self.drain_remaking(&one, &mut report)?;
                let (later, left, _) = self.settle_placements(&mut report, watched)?;
                gave_way += later;
                withdrawn.extend(left);
            }
            // After the refusals and give-ways that settle a copy's placement, before the pull.
            self.place_landed_copies()?;
            self.keep_wait(&report)?;
            self.settle_answers()?;
            flagged.extend(self.conflict_flags()?);
            flagged.extend(self.let_refused_deletes_go(&mut report, &mut withdrawn, watched)?);
            Ok((gave_way, withdrawn))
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
            match self.hearing_drain(|| self.core.drain_held(one)) {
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

    // One step for each file: an answer the record took stands in the list of its writes no longer, or a later pass would take it again, as the newest.
    pub(super) fn settle_answers(&self) -> Result<()> {
        let conn = self.core.conn()?;
        let records = state::records_sending(&conn)?;
        if records.is_empty() {
            return Ok(());
        }
        let (catalog, edge_types) = (crate::catalog::load(&conn)?, EdgeTypes::load(&conn)?);
        for mut record in records {
            let was = record.bound.clone();
            let rows = writes_of(&conn, &was)?;
            settle(&conn, &mut record.bound, &rows, (&catalog, &edge_types))?;
            if record.bound != was {
                let tx = conn.unchecked_transaction()?;
                record.keep(&tx)?;
                let now = &record.bound.writes.refused;
                let stands =
                    |one: &state::Refused| now.iter().any(|still| still.write == one.write);
                for gone in was.writes.refused.iter().filter(|one| !stands(one)) {
                    // Only here while the item lacks it: no history has a refused save.
                    if let Some(write) = &gone.write
                        && let Some(row) = crate::store::queued_write(&tx, write)?
                        && row.kind == WriteKind::UpdateItem
                        && basing::item_has(&tx, &row, &was.item_id)?
                    {
                        crate::store::discard(&tx, write)?;
                    }
                }
                tx.commit()?;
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
                if crate::fault::named("gone-edge-remake-fails").is_some() {
                    return Err(crate::error::CoreError::Store(
                        "injected failure to remake a link whose edge was gone".into(),
                    ));
                }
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
                        let change = state::Change::Edge {
                            line: moved.to,
                            shown: true,
                        };
                        let refused = state::Refused::by_copy(change, save, &error);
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
