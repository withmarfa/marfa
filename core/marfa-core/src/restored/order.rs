//! `device/restored-kept-order` and `device/restored-kept-waits`.

use std::collections::BTreeSet;

use marfa_rules::catalog::{EdgeType, End};
use marfa_rules::edges::OnDelete;

use super::*;
use crate::QueuedWrite;

pub(super) enum LostRow {
    Item(LostItem),
    Edge(LostEdge),
}

pub(super) struct Step {
    pub(super) row: LostRow,
    /// How a removal goes back, with the other items its trash names.
    pub(super) back: TrashBack,
    pub(super) named: Vec<Item>,
    at: i64,
    names: Vec<String>,
    /// The link as the server holds it, and as it goes back.
    left: Option<Edge>,
    joined: Option<Edge>,
}

impl Step {
    fn new(tx: &Connection, row: LostRow) -> Result<Self> {
        let (mut back, mut named) = (TrashBack::Nothing, Vec::new());
        let (mut left, mut joined) = (None, None);
        let (subject, id, removal, names) = match &row {
            LostRow::Item(LostItem::Create(held) | LostItem::Update { held, .. }) => {
                let id = held.id.clone();
                (Subject::Item, id.clone(), false, vec![id])
            }
            LostRow::Item(LostItem::Remove(server)) => {
                (back, named) = trash_of(tx, &server.id)?;
                let names = std::iter::once(server).chain(&named);
                let names = names.map(|item| item.id.clone()).collect();
                (Subject::Item, server.id.clone(), true, names)
            }
            LostRow::Edge(edge) => {
                (left, joined) = match edge {
                    LostEdge::Create(held) => (None, Some(held.clone())),
                    LostEdge::Update { held, server } => {
                        (Some((**server).clone()), Some(held.clone()))
                    }
                    LostEdge::Remove(server) => (Some(server.clone()), None),
                };
                let links: Vec<&Edge> = left.iter().chain(&joined).collect();
                let names = links
                    .iter()
                    .flat_map(|link| [link.from_id.clone(), link.to_id.clone()]);
                let id = links[0].id.clone();
                (Subject::Edge, id, joined.is_none(), names.collect())
            }
        };
        Ok(Self {
            at: store::restored::placed_at(tx, subject, &id, removal)?,
            row,
            back,
            named,
            names,
            left,
            joined,
        })
    }

    fn move_of(&self) -> Option<(&Edge, &Edge)> {
        self.left.as_ref().zip(self.joined.as_ref())
    }
}

fn trash_of(tx: &Connection, id: &str) -> Result<(TrashBack, Vec<Item>)> {
    let back = store::restored::trash_back(tx, id)?;
    let mut named = Vec::new();
    if let TrashBack::Named(ids) = &back {
        for held in store::items_by_ids(tx, ids)? {
            let held = store::beneath_item(tx, &held.id)?.unwrap_or(held);
            if held.state != ItemState::Trashed
                && !removal_waits(tx, &held.id, WriteKind::DeleteItem)?
            {
                named.push(held);
            }
        }
    }
    Ok((back, named))
}

/// The steps, their places in the order they are queued in, and the places of those each waits for.
type Order = (Vec<Step>, Vec<usize>, Vec<BTreeSet<usize>>);

pub(super) fn of(tx: &Connection, items: Vec<LostItem>, edges: Vec<LostEdge>) -> Result<Order> {
    let types = crate::edge_rules::held_edge_types(tx)?;
    let rows = items.into_iter().map(LostRow::Item);
    let mut steps = rows
        .chain(edges.into_iter().map(LostRow::Edge))
        .map(|row| Step::new(tx, row))
        .collect::<Result<Vec<_>>>()?;
    make_again(tx, &types, &mut steps)?;
    let made = |step: &Step| matches!(step.row, LostRow::Item(LostItem::Create(_)));
    steps.sort_by_key(|step| (!made(step), step.at));
    let both_ends = |step: &Step| {
        step.move_of()
            .is_some_and(|(left, to)| left.from_id != to.from_id && left.to_id != to.to_id)
    };
    let mut again: Vec<usize> = (0..steps.len())
        .filter(|at| both_ends(&steps[*at]))
        .collect();
    loop {
        // `device/restored-link-made-again`.
        for at in again {
            if let Some((server, mut held)) =
                steps[at].move_of().map(|(a, b)| (a.clone(), b.clone()))
            {
                held.id = uuid::Uuid::now_v7().to_string();
                steps[at] = Step::new(tx, LostRow::Edge(LostEdge::Remove(server)))?;
                steps.push(Step::new(tx, LostRow::Edge(LostEdge::Create(held)))?);
            }
        }
        let mut waits = waits(tx, &types, &steps)?;
        again = match placed(&steps, &mut waits) {
            Ok(order) => return Ok((steps, order, waits)),
            Err(stuck) => stuck,
        };
    }
}

/// Every step behind all it waits for, the earliest first, or one moved link of each ring of steps that wait for one another. A ring of trashes opens at the earliest.
fn placed(
    steps: &[Step],
    waits: &mut [BTreeSet<usize>],
) -> std::result::Result<Vec<usize>, Vec<usize>> {
    let mut order = Vec::with_capacity(steps.len());
    let mut left: BTreeSet<usize> = (0..steps.len()).collect();
    let mut stuck = Vec::new();
    while let Some(first) = left.first().copied() {
        let ahead = |at: usize, waits: &[BTreeSet<usize>]| {
            waits[at]
                .iter()
                .find(|ahead| left.contains(*ahead))
                .copied()
        };
        if let Some(at) = left.iter().copied().find(|at| ahead(*at, waits).is_none()) {
            left.remove(&at);
            order.push(at);
            continue;
        }
        let mut ring = vec![first];
        while let Some(next) = ahead(ring[ring.len() - 1], waits) {
            if let Some(from) = ring.iter().position(|at| *at == next) {
                ring.drain(..from);
                break;
            }
            ring.push(next);
        }
        if let Some(link) = ring.iter().find(|at| steps[**at].move_of().is_some()) {
            waits[*link].clear();
            stuck.push(*link);
            continue;
        }
        waits[ring.iter().copied().min().unwrap_or(first)].retain(|at| !ring.contains(at));
    }
    if stuck.is_empty() {
        Ok(order)
    } else {
        Err(stuck)
    }
}

/// An edge type with both ends of a link, or with one end and an empty other.
type Place<'a> = (&'a str, &'a str, &'a str);

fn places(edge: &Edge, alone: impl Fn(End) -> bool) -> Vec<Place<'_>> {
    let (along, from, to) = (&*edge.edge_type, &*edge.from_id, &*edge.to_id);
    let mut places = vec![(along, from, to)];
    places.extend(alone(End::From).then_some((along, from, "")));
    places.extend(alone(End::To).then_some((along, "", to)));
    places
}

/// The places the link takes, which no other link of its type can hold.
fn taken<'a>(types: &HashMap<String, EdgeType>, edge: &'a Edge) -> Vec<Place<'a>> {
    let edge_type = types.get(&edge.edge_type);
    places(edge, |end| {
        edge_type.is_some_and(|edge_type| edge_type.one_at(end))
    })
}

/// Takes up again each create the server refused because a link this device had taken from its place came back with the restore, with the edits made to it since.
fn make_again(
    tx: &Connection,
    types: &HashMap<String, EdgeType>,
    steps: &mut Vec<Step>,
) -> Result<()> {
    let queued = store::queued_writes(tx)?;
    // The person's last try at the place is the one to keep.
    for row in queued.iter().rev() {
        let refused = row.answered_at.as_deref().map(marfa_rules::time::read);
        let (WriteKind::CreateEdge, Some("edge_constraint_violation"), Some(id), Some(Ok(refused))) =
            (row.kind, row.reason.as_deref(), &row.edge_id, refused)
        else {
            continue;
        };
        let (_, draft) = EdgeDraft::from_payload(&row.body.to_string())?;
        let mut made = Edge::from(draft.wire(id));
        let at = |held: &Option<Edge>, made: &Edge| {
            let place = taken(types, made);
            let held = held.iter().flat_map(|edge| places(edge, |_| true));
            held.into_iter().any(|held| place.contains(&held))
        };
        let came_back = |step: &Step| at(&step.left, &made) && step.at <= refused;
        let later = |kind: WriteKind| {
            let of_it = move |write: &&QueuedWrite| {
                write.kind == kind
                    && write.edge_id == row.edge_id
                    && write.verdict == Some(Verdict::Refused)
            };
            queued.iter().filter(of_it)
        };
        if !steps.iter().any(came_back) || later(WriteKind::DeleteEdge).next().is_some() {
            continue;
        }
        let edits = later(WriteKind::UpdateEdge);
        for edit in edits.clone() {
            store::lay_edge_edit(&mut made, &edit.body);
        }
        if !steps.iter().any(|step| at(&step.joined, &made)) {
            for write in edits.chain([row]) {
                store::withdraw_landed(tx, write)?;
            }
            steps.push(Step::new(tx, LostRow::Edge(LostEdge::Create(made)))?);
        }
    }
    Ok(())
}

/// The types a trash follows from an item to its children, and those it follows to its parts.
fn trash_follows(types: &HashMap<String, EdgeType>) -> [Vec<&str>; 2] {
    [End::To, End::From].map(|end| {
        let takes = |held: &&EdgeType| OnDelete::of(Some(&held.cascade_on_delete)).takes();
        let types = types.values().filter(|held| takes(held) == Some(end));
        types.map(|held| held.id.as_str()).collect()
    })
}

type ByEnd<'a> = HashMap<&'a str, Vec<&'a Edge>>;

fn by_end<'a>(edges: impl Iterator<Item = &'a Edge>) -> ByEnd<'a> {
    let mut found = ByEnd::new();
    for edge in edges {
        found.entry(&edge.from_id).or_default().push(edge);
        found.entry(&edge.to_id).or_default().push(edge);
    }
    found
}

/// The item and all it leads to, `down` and `up` links of those types, by the links the copy holds other than `but` and by `more`.
fn reach(
    conn: &Connection,
    start: &str,
    [down, up]: [&[&str]; 2],
    more: &ByEnd<'_>,
    but: &[&str],
) -> Result<HashSet<String>> {
    let mut reached = HashSet::new();
    let mut next = vec![start.to_string()];
    while let Some(at) = next.pop() {
        if reached.contains(&at) {
            continue;
        }
        for id in store::restored::led_to(conn, &at, down, up, but)? {
            for edge in more.get(id.as_str()).into_iter().flatten() {
                let along = edge.edge_type.as_str();
                next.extend(down.contains(&along).then(|| edge.to_id.clone()));
                next.extend(up.contains(&along).then(|| edge.from_id.clone()));
            }
            reached.insert(id);
        }
    }
    Ok(reached)
}

/// `device/restored-kept-meets-later`: whether a write that is not kept names an item whose state a waiting kept write changes, puts a link where the server still has one that a waiting kept write moves or removes or where that one would close a cycle, or would take other items into the bin there than the copy shows.
pub(crate) fn holds_back(conn: &Connection, write: &QueuedWrite) -> Result<bool> {
    if store::restored::state_kept(conn, write)? {
        return Ok(true);
    }
    let links = matches!(write.kind, WriteKind::CreateEdge | WriteKind::UpdateEdge);
    let trashes = write.trashes() && write.kind != WriteKind::TrashNamedItem;
    if !(links || trashes) || store::restored::recovery(conn, &write.id)?.is_some() {
        return Ok(false);
    }
    let kept = store::restored::kept_links(conn, write.seq)?;
    if kept.is_empty() {
        return Ok(false);
    }
    let types = crate::edge_rules::held_edge_types(conn)?;
    let there = || kept.iter().filter_map(|(_, there)| there.as_ref());
    let mut but: Vec<&str> = kept.iter().map(|(id, _)| id.as_str()).collect();
    if let (true, Some(item)) = (trashes, &write.item_id) {
        let [children, parts] = trash_follows(&types);
        let along = [&*children, &*parts];
        let shown = reach(conn, item, along, &ByEnd::new(), &[])?;
        let takes = reach(conn, item, along, &by_end(there()), &but)?;
        for id in shown.symmetric_difference(&takes) {
            // Not as the copy shows it: a later trash of the person's can still wait.
            let binned = match store::beneath_item(conn, id)? {
                Some(there) => there.state == ItemState::Trashed,
                None => store::restored::binned_there(conn, id)?,
            };
            if shown.contains(id) || !binned {
                return Ok(true);
            }
        }
        return Ok(false);
    }
    let edge = match write.edge_id.as_deref() {
        Some(id) => store::edge_by_id(conn, id)?,
        None => None,
    };
    let Some(edge) = edge else {
        return Ok(false);
    };
    let place = taken(&types, &edge);
    let others = || there().filter(|held| held.id != edge.id);
    let along = edge.edge_type.as_str();
    if others()
        .flat_map(|held| places(held, |_| true))
        .any(|held| place.contains(&held))
    {
        return Ok(true);
    }
    if !types.get(along).is_some_and(|held| held.acyclic) {
        return Ok(false);
    }
    but.push(&edge.id);
    let below = reach(conn, &edge.to_id, [&[along], &[]], &by_end(others()), &but)?;
    Ok(below.contains(&edge.from_id))
}

/// The steps that must go before each, whatever the times the server gave.
fn waits(
    tx: &Connection,
    types: &HashMap<String, EdgeType>,
    steps: &[Step],
) -> Result<Vec<BTreeSet<usize>>> {
    let mut named: HashMap<&str, Vec<usize>> = HashMap::new();
    let mut left: HashMap<Place<'_>, Vec<usize>> = HashMap::new();
    for (at, step) in steps.iter().enumerate() {
        for name in &step.names {
            named.entry(name).or_default().push(at);
        }
        for place in step.left.iter().flat_map(|edge| places(edge, |_| true)) {
            left.entry(place).or_default().push(at);
        }
    }
    let joined = by_end(steps.iter().filter_map(|step| step.joined.as_ref()));
    let naming = |id: &str| named.get(id).into_iter().flatten().copied();
    let [children, parts] = trash_follows(types);
    let bin = [&*children, &*parts];
    let mut waits = vec![BTreeSet::new(); steps.len()];
    for (at, step) in steps.iter().enumerate() {
        if let LostRow::Item(LostItem::Update {
            held,
            server,
            content,
        }) = &step.row
        {
            if server.state == ItemState::Trashed && own_state_lost(tx, held, server)?.is_some() {
                for behind in reach(tx, &held.id, bin, &joined, &[])?
                    .iter()
                    .flat_map(|id| naming(id))
                {
                    waits[behind].insert(at);
                }
            }
            if *content && held.r#type != server.r#type {
                for behind in naming(&held.id).filter(|at| steps[*at].joined.is_some()) {
                    waits[behind].insert(at);
                }
            }
        }
        if let Some(edge) = &step.joined {
            for place in taken(types, edge) {
                waits[at].extend(left.get(&place).into_iter().flatten());
            }
            let along = edge.edge_type.as_str();
            if types.get(along).is_some_and(|held| held.acyclic) {
                // Put back too soon, it would close a ring through a link still to leave.
                let below = reach(tx, &edge.to_id, [&[along], &[]], &joined, &[])?;
                for id in below.iter().filter(|_| below.contains(&edge.from_id)) {
                    let leaving = left.get(&(along, id.as_str(), "")).into_iter().flatten();
                    waits[at].extend(leaving.filter(|at| {
                        let before = steps[**at].left.as_ref();
                        before.is_some_and(|before| below.contains(&before.to_id))
                    }));
                }
            }
        }
        let goes = match step.back {
            TrashBack::Whole => reach(tx, &step.names[0], bin, &joined, &[])?,
            TrashBack::Nothing => HashSet::new(),
            _ => step.names.iter().cloned().collect(),
        };
        for ahead in goes.iter().flat_map(|id| naming(id)) {
            let link = &steps[ahead];
            // A link taken away once both were in the bin was still there for the trash to follow.
            if let (Some(left), None) = (&link.left, &link.joined)
                && store::restored::first_left(tx, left)? > step.at
            {
                waits[ahead].insert(at);
            } else {
                waits[at].insert(ahead);
            }
        }
    }
    for (at, ahead) in waits.iter_mut().enumerate() {
        ahead.remove(&at);
    }
    Ok(waits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testing;

    #[test]
    fn every_ring_gives_up_a_link_in_one_pass() {
        let conn = testing::conn();
        let moved = |id: &str| {
            let held = |to: &str| Edge::from(testing::wire_edge(id, "P", to, "parent-of"));
            let (held, server) = (held("Q"), Box::new(held("R")));
            Step::new(&conn, LostRow::Edge(LostEdge::Update { held, server })).unwrap()
        };
        let steps = ["a", "b", "c", "d"].map(moved);
        let mut waits = [1, 0, 3, 2].map(|ahead| BTreeSet::from([ahead]));
        assert_eq!(placed(&steps, &mut waits), Err(vec![0, 2]));
    }
}
