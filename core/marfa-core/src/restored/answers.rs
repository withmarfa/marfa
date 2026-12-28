//! `device/restored-answer-judged` and `device/restored-answer-laid`: each write of this device the server answered, judged by itself.

use super::*;
use crate::model::UNGIVEN_SOURCE;
use crate::store::restored::Answer;

/// Adds to `lost` what the answered writes the server lost had changed: laid, in the order it answered them, over the row the comparison puts back, or over the server's own.
pub(super) fn judge(
    core: &Core,
    http: &Http,
    stop: &AtomicBool,
    lost: &mut Lost,
    restored: bool,
) -> Result<()> {
    let mut rows: BTreeMap<(bool, String), HashSet<String>> = BTreeMap::new();
    let (absent, held_at) = {
        let conn = core.conn()?;
        for (subject, id, write) in store::restored::answers_judged(&conn, restored)? {
            let row = (subject == Subject::Edge, id);
            rows.entry(row).or_default().insert(write);
        }
        (
            store::restored::unshown_before(&conn)?,
            store::restored::held_at(&conn)?,
        )
    };
    // Replaced in place: a restore can have lost every row the copy holds.
    let mut places: HashMap<(bool, String), usize> = HashMap::new();
    for (at, item) in lost.items.iter().enumerate() {
        if let LostItem::Create(held) | LostItem::Update { held, .. } = item {
            places.insert((false, held.id.clone()), at);
        }
    }
    for (at, edge) in lost.edges.iter().enumerate() {
        if let Some(held) = edge.content() {
            places.insert((true, held.id.clone()), at);
        }
    }
    // A create the copy still shows under its own ID goes back from there.
    let created: HashSet<(String, String)> = lost
        .items
        .iter()
        .filter_map(|item| match item {
            LostItem::Create(held) if held.version == 0 => {
                Some((held.source.clone(), held.source_id.clone()?))
            }
            _ => None,
        })
        .collect();
    for ((edge, id), judged) in rows {
        let kept = places.get(&(edge, id.clone())).copied();
        let subject = if edge { Subject::Edge } else { Subject::Item };
        let answers = store::restored::answers_to(&*core.conn()?, subject, &id)?;
        let judged = Judged {
            writes: judged,
            restored,
            absent,
            held_at,
            kept,
            created: &created,
        };
        match subject {
            Subject::Item => item(core, http, stop, lost, &id, &answers, &judged)?,
            Subject::Edge => link(core, http, stop, lost, &id, &answers, &judged)?,
        }
    }
    Ok(())
}

struct Judged<'a> {
    /// The writes to the row still to be judged.
    writes: HashSet<String>,
    restored: bool,
    absent: i64,
    /// When the fill began, or before.
    held_at: i64,
    /// The place of the row in what is put back, where the comparison found it lost.
    kept: Option<usize>,
    /// The source and the source ID of each create put back under its own ID.
    created: &'a HashSet<(String, String)>,
}

impl Judged<'_> {
    /// The server's log, read whole, holds no event of the write.
    fn absent(&self, receipt: &Receipt) -> bool {
        self.restored || !receipt.seen && receipt.answered_at < self.absent
    }

    /// Whether a create that landed on this item goes back under its own ID.
    fn put_back(&self, item: &Item) -> bool {
        item.source_id.as_ref().is_some_and(|key| {
            [&item.source, UNGIVEN_SOURCE]
                .iter()
                .any(|source| self.created.contains(&(source.to_string(), key.clone())))
        })
    }

    /// The latest version answered since the fill began, which can have read the row before it.
    fn newest(&self, answers: &[Answer]) -> Option<i64> {
        answers
            .iter()
            .filter(|answer| answer.receipt.answered_at >= self.held_at)
            .filter_map(|answer| answer.receipt.version)
            .max()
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
        } else {
            leads.extend(answer.receipt.base.proven());
        }
    }
    gone.reverse();
    gone
}

/// The version the server made this one from, where this device knows its content.
fn made_over(
    conn: &Connection,
    receipt: &Receipt,
    set_aside: Option<&Item>,
) -> Result<Option<(i64, Option<String>)>> {
    let Some(version) = receipt.version.map(|version| version - 1) else {
        return Ok(None);
    };
    let print = match set_aside.filter(|held| held.version == version) {
        Some(held) => held.fingerprint(),
        None => store::restored::receipt_fingerprint(conn, Subject::Item, &receipt.id, version)?,
    };
    Ok(print.map(|print| (version, Some(print))))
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
    judged: &Judged<'_>,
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
    judged: &Judged<'_>,
) -> Result<()> {
    let newest = judged.newest(answers);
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
    let mut apart: HashSet<&str> = HashSet::new();
    if let Some(of) = server.as_ref().or(set_aside.as_ref()) {
        lost.items
            .extend(copies(core, http, stop, of, answers, judged)?);
        if judged.put_back(of) {
            let creates = answers.iter().map(|answer| &answer.receipt);
            let creates = creates.filter(|made| made.kind == Some(WriteKind::CreateItem));
            apart.extend(creates.map(|made| made.write_id.as_str()));
        }
    }
    lost.apart.extend(apart.iter().map(ToString::to_string));
    let gone = unheld(answers, |receipt, at| {
        if !judged.writes.contains(&receipt.write_id) || apart.contains(&*receipt.write_id) {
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
    // An item that was in the bin when the server lost it, say, is not made again (`device/restored-kept`).
    let binned = answers.last().is_some_and(|answer| answer.receipt.removal);
    if server.is_none() && judged.kept.is_none() && (set_aside.is_some() || binned) {
        return Ok(());
    }
    // What the row set aside holds is the start only where it holds content the server lost.
    let (mut held, all) = match (judged.kept.map(|at| &lost.items[at]), &server) {
        (Some(kept), _) if let Some(held) = kept.content() => (held.clone(), false),
        (Some(LostItem::Update { held, .. }), Some(server)) => (
            Item {
                tags: held.tags.clone(),
                state: held.state,
                ..server.clone()
            },
            true,
        ),
        (_, Some(server)) => (server.clone(), true),
        (_, None) if first.receipt.kind == Some(WriteKind::CreateItem) => {
            // Its type, say, is cut from the answer where a later edit names one.
            let answer = store::restored::answer_of(&*core.conn()?, &first.receipt.write_id)?;
            let Some((_, Some(sent))) = answer else {
                return Ok(());
            };
            let draft = Draft::from_payload(&sent)?;
            (Item::from_wire(draft.wire(id), Vec::new())?, true)
        }
        _ => return Ok(()),
    };
    let (version, print, at) = (held.version, held.fingerprint(), held.updated_at.clone());
    let mut reached = print.as_deref().map(|print| (version, print));
    let conn = core.conn()?;
    for Answer { receipt, body, .. } in &gone {
        if all || !taken(receipt, version, print.as_deref(), &at) {
            // Laid on the row it was made from, a whole edit also takes away what it left out.
            let made_here = reached.is_some() && reached == receipt.base.proven();
            let read = made_here.then(|| serde_json::json!({ "properties": held.properties }));
            store::lay_item_edit(&conn, &mut held, body, None, read.as_ref())?;
            reached = receipt.content_answered().filter(|_| made_here);
        }
    }
    let back = match server {
        Some(server) => {
            if all {
                let base = match first.receipt.base.proven() {
                    Some((version, print)) => (version, Some(print.to_string())),
                    None => made_over(&conn, &first.receipt, set_aside.as_ref())?
                        .unwrap_or((server.version, server.fingerprint())),
                };
                lost.laid.insert(id.to_string(), base);
            }
            LostItem::Update {
                held,
                server: Box::new(server),
                content: true,
            }
        }
        None => LostItem::Create(held),
    };
    match judged.kept {
        Some(at) => lost.items[at] = back,
        None => lost.items.push(back),
    }
    Ok(())
}

fn link(
    core: &Core,
    http: &Http,
    stop: &AtomicBool,
    lost: &mut Lost,
    id: &str,
    answers: &[Answer],
    judged: &Judged<'_>,
) -> Result<()> {
    let removed = answers.iter().rposition(|answer| answer.receipt.removal);
    let answers = &answers[removed.map_or(0, |at| at + 1)..];
    if answers.is_empty() {
        return Ok(());
    }
    let newest = judged.newest(answers);
    let filled = filled_edge(&*core.conn()?, id)?.filter(|edge| Some(edge.version) >= newest);
    let server = match filled {
        Some(edge) => Some(edge),
        None => match heard(read_server_edge(http, stop, id))? {
            Some(server) => server,
            None => return Ok(()),
        },
    };
    let set_aside = store::restored::held_edge(&*core.conn()?, id)?.map(|edge| edge.version);
    let gone = unheld(answers, |receipt, (version, print)| {
        if !judged.writes.contains(&receipt.write_id) {
            return true;
        }
        match &server {
            Some(server) if server.fingerprint() == print => true,
            Some(server) if server.version <= version => false,
            // The copy took a later change over it, and nothing shows the server went back to before it.
            Some(_) if receipt.seen && set_aside > Some(version) => true,
            _ => !judged.absent(receipt),
        }
    });
    let Some(first) = gone.first() else {
        return Ok(());
    };
    let kept = judged.kept.and_then(|at| lost.edges[at].content().cloned());
    let made_there = |server: &Edge| {
        first.receipt.base.proven() == Some((server.version, server.fingerprint().as_str()))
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
    let back = match server {
        Some(server) => LostEdge::Update {
            held,
            server: Box::new(server),
        },
        None => LostEdge::Create(held),
    };
    match judged.kept {
        Some(at) => lost.edges[at] = back,
        None => lost.edges.push(back),
    }
    Ok(())
}
