use super::BYTES;
use super::ENTRIES;
use super::FLOOR;
use super::Lane;
use super::Standing;
use crate::Core;
use crate::Result;
use crate::drain::address::Readiness;
use crate::drain::address::held_back;
use crate::drain::address::readiness;
use crate::drain::send::answer_fault;
use crate::http::REQUEST_LIMIT;
use crate::model::ItemState;
use crate::model::QueuedWrite;
use crate::model::Verdict;
use crate::model::WriteKind;
use crate::store;
use std::collections::HashMap;
use std::collections::HashSet;
use std::collections::hash_map::Entry;

/// The creates the walk would send unchanged, in queue order, each with the
/// bytes it sends. Each is:
/// - never sent, so a page is the first attempt and every later one goes on
///   its own door under its key (`queue-and-verdicts/page-never-sent`);
/// - naming the id it minted, the only thing a page settles by;
/// - ready now;
/// - no larger than a request on its own door may carry, so whether the
///   server takes it does not depend on what else waits;
/// - with nothing about it the walk decides on a write's own answer.
///
/// A page goes before the writes queued ahead of its creates: an entry one of
/// them would have changed is refused and goes on its own door after it. An
/// edge an earlier create under a source key could replace is the exception.
pub(super) fn candidates<'a>(
    core: &Core,
    lane: Lane,
    standing: &Standing<'a, '_>,
    in_order: Option<&HashSet<&str>>,
) -> Result<Found<'a>> {
    let conn = core.conn()?;
    let none = HashSet::new();
    let mut found = Vec::new();
    let mut deferrable = Vec::new();
    let mut by_item: HashMap<&str, Vec<&'a QueuedWrite>> = HashMap::new();
    if lane == Lane::Items {
        for row in standing.all {
            if let Some(item) = row.item_id.as_deref() {
                by_item.entry(item).or_default().push(row);
            }
        }
    }
    let credential = core.credential();
    let mut replaced = Replaced::default();
    // Reading what the copy holds under a key costs a scan, for nothing where no page can form.
    let edges_page = lane == Lane::Edges
        && standing
            .all
            .iter()
            .filter(|row| row.kind == WriteKind::CreateEdge && standing.unanswered(row))
            .count()
            >= FLOOR;
    for row in standing.all {
        if edges_page && standing.unanswered(row) {
            replaced.by(&conn, row, credential.as_deref())?;
        }
        if row.kind != lane.kind()
            || !standing.unanswered(row)
            || row.follows.is_some()
            || row.environmental_streak != 0
            || answer_fault(row).is_some()
            || !store::unsent(&conn, &row.id)?
        {
            continue;
        }
        let size = store::payload_of(&conn, &row.id)?.len();
        if !fits(lane, row, &row.body, size) {
            continue;
        }
        let ready = readiness(
            row,
            standing.rows,
            &*standing.answers,
            &none,
            standing.landing,
            held_back(&conn, row)?,
        );
        let held = match ready {
            Readiness::Ready if lane == Lane::Items || !replaced.takes(row) => false,
            Readiness::Ready
                if in_order.is_some_and(|in_order| !in_order.contains(row.id.as_str())) =>
            {
                true
            }
            Readiness::Held
                if in_order
                    .is_some_and(|in_order| waits_for_answers(lane, row, standing, in_order)) =>
            {
                true
            }
            _ => continue,
        };
        if crate::body::rule::lost_body(&conn, row)?.is_some() {
            continue;
        }
        if held {
            deferrable.push(row);
            continue;
        }
        let tags = match row.item_id.as_deref().and_then(|item| by_item.get(item)) {
            Some(writes) => carried(&conn, standing, row, writes)?,
            None => Vec::new(),
        };
        let mut candidate = Candidate {
            row,
            size,
            entry_size: size,
            tags,
        };
        candidate.entry_size = entry_size(row, size, &candidate.tags);
        if candidate.entry_size > REQUEST_LIMIT {
            candidate.drop_tags();
        }
        found.push(candidate);
    }
    Ok(Found {
        ready: found,
        deferrable,
    })
}

/// The edges that the creates under a source key met so far could replace.
#[derive(Default)]
struct Replaced<'a> {
    of_any_item: HashSet<&'a str>,
    of_item: HashMap<&'a str, HashSet<String>>,
    held: HashMap<(String, &'a str), HashMap<String, String>>,
}

impl<'a> Replaced<'a> {
    fn by(
        &mut self,
        conn: &rusqlite::Connection,
        row: &'a QueuedWrite,
        credential: Option<&str>,
    ) -> Result<()> {
        let text = |key: &str| row.body.get(key).and_then(serde_json::Value::as_str);
        let mut edge_types = edge_types_replaced(row).peekable();
        if edge_types.peek().is_none() {
            return Ok(());
        }
        let source = store::source_of(conn, text("source"), credential)?;
        let held = match (source, text("type"), text("source_id")) {
            (Some(source), Some(r#type), Some(source_id)) => {
                let under = match self.held.entry((source, r#type)) {
                    Entry::Occupied(read) => read.into_mut(),
                    Entry::Vacant(unread) => {
                        let read = store::served_items_by_key(conn, &unread.key().0, r#type)?;
                        unread.insert(read)
                    }
                };
                under.get(source_id)
            }
            _ => None,
        };
        for edge_type in edge_types {
            match held {
                Some(held) => {
                    self.of_item
                        .entry(edge_type)
                        .or_default()
                        .insert(held.clone());
                }
                None => {
                    self.of_any_item.insert(edge_type);
                }
            }
        }
        Ok(())
    }

    fn takes(&self, edge: &QueuedWrite) -> bool {
        let text = |key: &str| edge.body.get(key).and_then(serde_json::Value::as_str);
        text("edge_type").is_some_and(|edge_type| {
            self.of_any_item.contains(edge_type)
                || self
                    .of_item
                    .get(edge_type)
                    .zip(text("from_id"))
                    .is_some_and(|(items, from)| items.contains(from))
        })
    }
}

/// The types of the edges the write replaces on the item that holds its source key.
fn edge_types_replaced(row: &QueuedWrite) -> impl Iterator<Item = &str> {
    row.body
        .get("source_id")
        .and_then(|_| row.body.get("edges")?.as_object())
        .into_iter()
        .flat_map(|edges| edges.keys().map(String::as_str))
}

/// The creates ready for a page, and those that wait only on writes not yet
/// answered: for an item, only on uploads.
pub(super) struct Found<'a> {
    pub(super) ready: Vec<Candidate<'a>>,
    pub(super) deferrable: Vec<&'a QueuedWrite>,
}

/// The writes an unanswered write behind them acts on, so that none of them
/// goes later than that write: those it follows or depends on, and a create
/// of an edge that a later write names (the edge, or either end), other
/// than another edge's create between other ends.
///
/// A later delete, or move into the bin, of any item leads every create of
/// an edge queued before it: the server takes into the bin each item a
/// cascading edge reaches from that item, and refuses an edge to one there.
///
/// A later create under a source key replaces the edges of each type it names
/// on the row that holds the key, which it does not name.
pub(super) fn led<'a>(standing: &Standing<'a, '_>) -> HashSet<&'a str> {
    let mut led = HashSet::new();
    let mut items: HashSet<&str> = HashSet::new();
    let mut edges: HashSet<&str> = HashSet::new();
    let mut links: HashSet<(&str, &str, &str)> = HashSet::new();
    let mut replaced: HashSet<&str> = HashSet::new();
    let mut bins = false;
    for row in standing
        .all
        .iter()
        .rev()
        .filter(|row| standing.unanswered(row))
    {
        led.extend(
            row.follows
                .as_deref()
                .into_iter()
                .chain(row.depends_on.iter().map(String::as_str)),
        );
        let (from, to) = (row.item_id.as_deref(), row.to_id.as_deref());
        let edge_type = row
            .body
            .get("edge_type")
            .and_then(serde_json::Value::as_str);
        if row.kind == WriteKind::CreateEdge {
            let named = bins
                || edge_type.is_some_and(|kind| replaced.contains(kind))
                || [from, to]
                    .into_iter()
                    .flatten()
                    .any(|id| items.contains(id))
                || row.edge_id.as_deref().is_some_and(|id| edges.contains(id))
                || matches!((from, to, edge_type), (Some(from), Some(to), Some(kind))
                    if links.contains(&(from, to, kind)));
            if named {
                led.insert(row.id.as_str());
            }
            if let (Some(from), Some(to), Some(kind)) = (from, to, edge_type) {
                links.insert((from, to, kind));
            }
        } else {
            bins |= bins_an_item(row);
            items.extend(items_named(row));
            replaced.extend(edge_types_replaced(row));
        }
        edges.extend(row.edge_id.as_deref());
    }
    led
}

fn bins_an_item(row: &QueuedWrite) -> bool {
    row.kind.deletes_item()
        || (row.kind == WriteKind::TransitionItem
            && row.body.get("state").and_then(serde_json::Value::as_str)
                == Some(ItemState::Trashed.as_str()))
}

fn items_named(row: &QueuedWrite) -> impl Iterator<Item = &str> {
    let body_end = |key: &str| row.body.get(key).and_then(serde_json::Value::as_str);
    // An edge write holds its edge's ends, which every sibling link
    // shares: it names them only where it moves one.
    let held = (!matches!(row.kind, WriteKind::UpdateEdge | WriteKind::DeleteEdge))
        .then_some([row.item_id.as_deref(), row.to_id.as_deref()])
        .into_iter()
        .flatten();
    held.chain([body_end("from_id"), body_end("to_id")])
        .flatten()
}

/// The item creates that go on the walk in queue order: each that a later
/// write names without waiting for it, and each that a write waits on, however
/// far down, other than an added tag or a create of an edge outside `led`.
///
/// Held with its create, any other write could reach the server after one
/// queued behind it that needs it done first.
pub(super) fn sent_in_order<'a>(standing: &Standing<'a, '_>) -> HashSet<&'a str> {
    let led = led(standing);
    let mut in_order: HashSet<&str> = HashSet::new();
    let mut naming: HashMap<&str, Vec<&QueuedWrite>> = HashMap::new();
    for row in standing
        .all
        .iter()
        .rev()
        .filter(|row| standing.unanswered(row))
    {
        let id = row.id.as_str();
        let named = row.kind == WriteKind::CreateItem
            && row
                .item_id
                .as_deref()
                .and_then(|item| naming.get(item))
                .is_some_and(|later| {
                    later
                        .iter()
                        .any(|write| !write.depends_on.contains(&row.id))
                });
        if named {
            in_order.insert(id);
        }
        let may_be_held = match row.kind {
            WriteKind::AddTag => !in_order.contains(id),
            WriteKind::CreateEdge => !led.contains(id),
            _ => false,
        };
        if !may_be_held {
            in_order.extend(row.depends_on.iter().map(String::as_str));
        }
        for item in items_named(row) {
            naming.entry(item).or_default().push(row);
        }
    }
    in_order
}

/// The creates to hold for the pass after this one, and the ready edge
/// creates among `waiting` that go with them, removed from it. A ready item
/// create is not held: the uploads the others wait on can take long.
///
/// A held create waits on answers this drain has yet to make, so it is held
/// only where the creates held make a page of their own then, and none of
/// them has a write behind it.
///
/// A create with one stays where it is, on the walk in queue order, so the
/// write behind it never reaches the server first.
pub(super) fn hold_back(
    lane: Lane,
    waiting: &mut Vec<Candidate<'_>>,
    deferrable: &[&QueuedWrite],
    led: &HashSet<&str>,
) -> HashSet<String> {
    let mut held: HashSet<String> = deferrable.iter().map(|row| row.id.clone()).collect();
    if lane == Lane::Edges && waiting.len() < FLOOR {
        let free = waiting
            .iter()
            .filter(|candidate| !led.contains(candidate.row.id.as_str()))
            .count();
        if free + held.len() < FLOOR {
            return HashSet::new();
        }
        waiting.retain(|candidate| {
            let stays = led.contains(candidate.row.id.as_str());
            if !stays {
                held.insert(candidate.row.id.clone());
            }
            stays
        });
    } else if held.len() < FLOOR {
        return HashSet::new();
    }
    held
}

/// Whether the write waits only on unanswered writes, uploads alone for an
/// item, and need not go in queue order.
fn waits_for_answers(
    lane: Lane,
    row: &QueuedWrite,
    standing: &Standing<'_, '_>,
    in_order: &HashSet<&str>,
) -> bool {
    if in_order.contains(row.id.as_str()) {
        return false;
    }
    let mut pending = false;
    for dependency in &row.depends_on {
        if standing.landing.contains_key(dependency) {
            return false;
        }
        match standing.answers.get(dependency) {
            Some(None)
                if lane == Lane::Edges
                    || standing
                        .rows
                        .get(dependency.as_str())
                        .is_some_and(|write| write.kind == WriteKind::UploadBlob) =>
            {
                pending = true;
            }
            Some(Some(Verdict::Accepted | Verdict::Merged | Verdict::Conflicted)) => {}
            _ => return false,
        }
    }
    pending
}

/// A create a page may carry, and the tag writes its entry carries with it.
pub(super) struct Candidate<'a> {
    pub(super) row: &'a QueuedWrite,
    /// The bytes the create sends on its own door.
    pub(super) size: usize,
    /// The bytes its entry sends, with its tags.
    pub(super) entry_size: usize,
    pub(super) tags: Vec<&'a QueuedWrite>,
}

impl Candidate<'_> {
    pub(super) fn drop_tags(&mut self) {
        self.tags.clear();
        self.entry_size = self.size;
    }
}

/// The tag writes queued with the create `row` that its entry carries: each
/// adds one tag, waits on the create alone, has never been sent and met no
/// failure, and has no other write to the item queued between it and the
/// create. `writes` are the item's writes in queue order.
fn carried<'a>(
    conn: &rusqlite::Connection,
    standing: &Standing<'a, '_>,
    row: &QueuedWrite,
    writes: &[&'a QueuedWrite],
) -> Result<Vec<&'a QueuedWrite>> {
    let mut tags = Vec::new();
    let mut ahead = row.id.as_str();
    for write in writes.iter().skip_while(|write| write.id != row.id).skip(1) {
        if write.kind != WriteKind::AddTag
            || !standing.unanswered(write)
            || write.depends_on != [row.id.clone()]
            || write.follows.as_deref() != Some(ahead)
            || write.environmental_streak != 0
            || answer_fault(write).is_some()
            || tag_of(write).is_none()
            || !store::unsent(conn, &write.id)?
        {
            break;
        }
        ahead = write.id.as_str();
        tags.push(*write);
    }
    Ok(tags)
}

/// The one tag an add-tag write adds, where its body is that and no more.
pub(super) fn tag_of(write: &QueuedWrite) -> Option<&str> {
    let object = write.body.as_object()?;
    match object.get("tags")?.as_array()?.as_slice() {
        [tag] if object.len() == 1 => tag.as_str(),
        _ => None,
    }
}

/// The tags an entry carries, each once, in the order they were queued.
pub(super) fn tags_of<'a>(writes: impl IntoIterator<Item = &'a QueuedWrite>) -> Vec<&'a str> {
    let mut tags: Vec<&str> = Vec::new();
    for tag in writes.into_iter().filter_map(tag_of) {
        if !tags.contains(&tag) {
            tags.push(tag);
        }
    }
    tags
}

fn entry_size(row: &QueuedWrite, size: usize, tags: &[&QueuedWrite]) -> usize {
    let tags = tags_of(tags.iter().copied());
    if tags.is_empty() {
        return size;
    }
    let mut body = row.body.clone();
    if let Some(object) = body.as_object_mut() {
        object.insert("tags".into(), serde_json::json!(tags));
    }
    body.to_string().len()
}

/// `size` is the bytes the write sends as its own request's body.
pub(super) fn fits(lane: Lane, row: &QueuedWrite, body: &serde_json::Value, size: usize) -> bool {
    let Some(object) = body.as_object() else {
        return false;
    };
    size <= REQUEST_LIMIT
        && object.keys().all(|key| lane.keys().contains(&key.as_str()))
        && object.get("id").and_then(serde_json::Value::as_str) == lane.minted(row)
        && lane.minted(row).is_some()
}

/// The creates split into pages by count and by the bytes they send.
pub(super) fn pages<'a, 'b>(waiting: &'b [Candidate<'a>]) -> Vec<Vec<&'b Candidate<'a>>> {
    let mut pages = Vec::new();
    let mut page = Vec::new();
    let mut bytes = 0;
    for candidate in waiting {
        let size = candidate.entry_size + 1;
        if !page.is_empty() && (page.len() == ENTRIES || bytes + size > BYTES) {
            pages.push(std::mem::take(&mut page));
            bytes = 0;
        }
        bytes += size;
        page.push(candidate);
    }
    if !page.is_empty() {
        pages.push(page);
    }
    pages
}
