//! `device/restored-answer-judged` and `device/restored-answer-laid`: each write of this device the server answered, judged by itself.

use super::*;
use crate::store::restored::{Answer, Base};

/// Adds to `lost` what the answered writes the server lost had changed: laid, in the order it answered them, over the row the comparison puts back, or over the server's own.
pub(super) fn judge(
    core: &Core,
    http: &Http,
    stop: &AtomicBool,
    lost: &mut Lost,
    restored: bool,
) -> Result<()> {
    let mut rows: BTreeMap<(bool, String), HashSet<String>> = BTreeMap::new();
    let absent = {
        let conn = core.conn()?;
        for (subject, id, write) in store::restored::answers_judged(&conn, restored)? {
            let row = (subject == Subject::Edge, id);
            rows.entry(row).or_default().insert(write);
        }
        store::restored::unshown_before(&conn)?
    };
    for edge in &lost.edges {
        if let LostEdge::Create(held) | LostEdge::Update { held, .. } = edge {
            rows.entry((true, held.id.clone())).or_default();
        }
    }
    for ((edge, id), judged) in rows {
        let subject = if edge { Subject::Edge } else { Subject::Item };
        let answers = store::restored::answers_to(&*core.conn()?, subject, &id)?;
        let judged = Judged {
            writes: judged,
            restored,
            absent,
        };
        match subject {
            Subject::Item => item(core, http, stop, lost, &id, &answers, &judged)?,
            Subject::Edge => link(core, http, stop, lost, &id, &answers, &judged)?,
        }
    }
    Ok(())
}

struct Judged {
    /// The writes to the row still to be judged.
    writes: HashSet<String>,
    restored: bool,
    absent: i64,
}

impl Judged {
    /// The server's log, read whole, holds no event of the write.
    fn absent(&self, receipt: &Receipt) -> bool {
        self.restored || !receipt.seen && receipt.answered_at < self.absent
    }
}

/// The writes the server lost, earliest first. One it holds shows each it was made from.
fn unheld(answers: &[Answer], holds: impl Fn(&Receipt, (i64, &str)) -> bool) -> Vec<&Answer> {
    let mut leads: HashSet<(i64, &str)> = HashSet::new();
    let mut gone = Vec::new();
    // An edit kept as a conflicted copy left the item as it was.
    let edits = answers.iter().filter(|answer| answer.copy_id.is_none());
    for answer in edits.rev() {
        let Some(at) = answer.receipt.content_answered() else {
            continue;
        };
        if !leads.contains(&at) && !holds(&answer.receipt, at) {
            gone.push(answer);
        } else if let Base::Proven {
            version,
            fingerprint,
        } = &answer.receipt.base
        {
            leads.insert((*version, fingerprint));
        }
    }
    gone.reverse();
    gone
}

/// Whether a row the copy held already had what this answer left.
fn taken(receipt: &Receipt, version: i64, print: Option<&str>, at: &str) -> bool {
    let Some((answered, own)) = receipt.content_answered() else {
        return true;
    };
    let before = receipt
        .updated_at
        .as_deref()
        .is_some_and(|own| !later(own, at));
    answered == version && print == Some(own) || answered < version && before
}

/// The conflicted copies the server made of this device's edits and now lacks, each the row it was made from with the edit laid on it. One set aside is compared as its own row.
fn copies(
    core: &Core,
    http: &Http,
    stop: &AtomicBool,
    of: &Item,
    answers: &[Answer],
    judged: &Judged,
) -> Result<Vec<LostItem>> {
    let mut lost = Vec::new();
    for answer in answers {
        let Some(id) = &answer.copy_id else {
            continue;
        };
        if judged.writes.contains(&answer.receipt.write_id)
            && judged.absent(&answer.receipt)
            && store::restored::held_item(&*core.conn()?, id)?.is_none()
            && let Some(None) = heard(read_server_item(http, stop, id))?
        {
            let mut copy = Item {
                id: id.clone(),
                source_id: None,
                state: ItemState::Active,
                ..of.clone()
            };
            copy.tags.push("conflicted-copy".into());
            store::lay_item_edit(&*core.conn()?, &mut copy, &answer.body, None, None)?;
            lost.push(LostItem::Create(copy));
        }
    }
    Ok(lost)
}

fn item(
    core: &Core,
    http: &Http,
    stop: &AtomicBool,
    lost: &mut Lost,
    id: &str,
    answers: &[Answer],
    judged: &Judged,
) -> Result<()> {
    // A write answered since the fill read its row can have left an earlier one.
    let newest = answers
        .iter()
        .filter_map(|answer| answer.receipt.version)
        .max();
    let filled = filled_item(&*core.conn()?, id)?.filter(|item| Some(item.version) >= newest);
    let server = match filled {
        Some(item) => Some(item),
        None => match heard(read_server_item(http, stop, id))? {
            Some(server) => server,
            None => return Ok(()),
        },
    };
    let asked: Vec<(i64, &str)> = match &server {
        Some(server) => answers
            .iter()
            .filter(|answer| answer.copy_id.is_none())
            .filter(|answer| judged.writes.contains(&answer.receipt.write_id))
            .filter_map(|answer| answer.receipt.content_answered())
            .filter(|(version, _)| *version < server.version)
            .collect(),
        None => Vec::new(),
    };
    let history = match asked.is_empty() {
        true => Vec::new(),
        false => match heard(history_holds(http, stop, id, &asked))? {
            Some(history) => history,
            None => return Ok(()),
        },
    };
    let set_aside = store::restored::held_item(&*core.conn()?, id)?;
    if let Some(of) = server.as_ref().or(set_aside.as_ref()) {
        lost.items
            .extend(copies(core, http, stop, of, answers, judged)?);
    }
    let gone = unheld(answers, |receipt, at| {
        if !judged.writes.contains(&receipt.write_id) {
            return true;
        }
        let Some(server) = &server else {
            return !judged.absent(receipt);
        };
        match asked.iter().position(|asked| *asked == at) {
            Some(n) => history[n].unwrap_or(!judged.absent(receipt)),
            None => (server.version, server.fingerprint().as_deref()) == (at.0, Some(at.1)),
        }
    });
    let Some(first) = gone.first() else {
        return Ok(());
    };
    let kept = lost.items.iter().position(|item| match item {
        LostItem::Create(held) | LostItem::Update { held, .. } => held.id == id,
        LostItem::Remove(_) => false,
    });
    // An item that was in the bin when the server lost it, say, is not made again (`device/restored-kept`).
    let binned = answers.last().is_some_and(|answer| answer.receipt.removal);
    if server.is_none() && kept.is_none() && (set_aside.is_some() || binned) {
        return Ok(());
    }
    // What the row set aside holds is the start only where it holds content the server lost.
    let (mut held, all) = match (kept.map(|at| lost.items.remove(at)), &server) {
        (
            Some(
                LostItem::Create(held)
                | LostItem::Update {
                    held,
                    content: true,
                    ..
                },
            ),
            _,
        ) => (held, false),
        (Some(LostItem::Update { held, .. }), Some(server)) => {
            let Item { tags, state, .. } = held;
            let content = server.clone();
            (
                Item {
                    tags,
                    state,
                    ..content
                },
                true,
            )
        }
        (_, Some(server)) => (server.clone(), true),
        (_, None) if first.receipt.kind == Some(WriteKind::CreateItem) => {
            let draft = Draft::from_payload(&first.body.to_string())?;
            (Item::from_wire(draft.wire(id), Vec::new())?, true)
        }
        _ => return Ok(()),
    };
    let (version, print, at) = (held.version, held.fingerprint(), held.updated_at.clone());
    let conn = core.conn()?;
    for Answer { receipt, body, .. } in &gone {
        if receipt.kind == Some(WriteKind::UpdateItem)
            && (all || !taken(receipt, version, print.as_deref(), &at))
        {
            store::lay_item_edit(&conn, &mut held, body, None, None)?;
        }
    }
    lost.items.push(match server {
        Some(server) => {
            if all {
                lost.laid.insert(id.to_string());
            }
            LostItem::Update {
                held,
                server: Box::new(server),
                content: true,
            }
        }
        None => LostItem::Create(held),
    });
    Ok(())
}

fn link(
    core: &Core,
    http: &Http,
    stop: &AtomicBool,
    lost: &mut Lost,
    id: &str,
    answers: &[Answer],
    judged: &Judged,
) -> Result<()> {
    let removed = answers.iter().rposition(|answer| answer.receipt.removal);
    let answers = &answers[removed.map_or(0, |at| at + 1)..];
    let newest = answers
        .iter()
        .filter_map(|answer| answer.receipt.version)
        .max();
    if newest.is_none() {
        return Ok(());
    }
    let filled = filled_edge(&*core.conn()?, id)?.filter(|edge| Some(edge.version) >= newest);
    let server = match filled {
        Some(edge) => Some(edge),
        None => match heard(read_server_edge(http, stop, id))? {
            Some(server) => server,
            None => return Ok(()),
        },
    };
    let gone = unheld(answers, |receipt, (version, print)| {
        if !judged.restored && receipt.seen {
            return true;
        }
        match &server {
            Some(server) if server.fingerprint() == print => true,
            Some(server) if server.version <= version => false,
            _ => !judged.absent(receipt),
        }
    });
    let Some(first) = gone.first() else {
        return Ok(());
    };
    let kept = lost.edges.iter().position(|edge| match edge {
        LostEdge::Create(held) | LostEdge::Update { held, .. } => held.id == id,
        LostEdge::Remove(_) => false,
    });
    let kept = match kept.map(|at| lost.edges.remove(at)) {
        Some(LostEdge::Create(held) | LostEdge::Update { held, .. }) => Some(held),
        _ => None,
    };
    let made_there = |server: &Edge| {
        first.receipt.base
            == Base::Proven {
                version: server.version,
                fingerprint: server.fingerprint(),
            }
    };
    // Another client's change since is newer than what the row set aside holds of others.
    let (mut held, all) = match (kept, &server) {
        (Some(held), None) => (held, false),
        (Some(held), Some(server)) if made_there(server) => (held, false),
        (_, Some(server)) => (server.clone(), true),
        (None, None) if first.receipt.kind == Some(WriteKind::CreateEdge) => {
            let (_, draft) = EdgeDraft::from_payload(&first.body.to_string())?;
            (Edge::from(draft.wire(id)), true)
        }
        (None, None) => return Ok(()),
    };
    let (version, print, at) = (held.version, held.fingerprint(), held.updated_at.clone());
    for Answer { receipt, body, .. } in &gone {
        if all || !taken(receipt, version, Some(&print), &at) {
            store::lay_edge_edit(&mut held, body);
        }
    }
    lost.edges.push(match server {
        Some(server) => LostEdge::Update {
            held,
            server: Box::new(server),
        },
        None => LostEdge::Create(held),
    });
    Ok(())
}
