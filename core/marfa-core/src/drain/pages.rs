//! Creates sent in pages, through `POST /items/bulk` and `POST /edges/bulk`,
//! and read back through `POST /items/bulk-get`
//! (`queue-and-verdicts/create-pages`).
//!
//! This is a second way to send a write beside the walk, kept because a write
//! on its own door costs a request and its read-back another. The server
//! limits requests, so a first sync of a folder of thousands of notes sent one
//! at a time meets the limit long before it ends.
//!
//! A page takes only what the walk would have sent unchanged on its own
//! door, settles only what the server created under the id the device
//! minted, and leaves everything else to the walk, which sends it on its
//! own door under its own key.
//!
//! An item's create carries in its entry the tags queued with it, whose own
//! writes the page then answers (`queue-and-verdicts/page-carries-tags`).

mod choosing;
mod reading;
mod sending;
#[cfg(test)]
mod tests;

use choosing::{Candidate, Found, candidates, hold_back, led, pages, runs, sent_in_order};
pub(super) use reading::{owed_by_a_page, settle_owed};
use sending::{Sent, send_page};

use std::collections::{HashMap, HashSet, VecDeque};

use super::address::Shape;
use super::send::Pass;
use crate::model::{QueuedWrite, Subject, Verdict, WriteKind};
use crate::{Result, store};

/// Below this many creates of one kind, a pass sends them on their own doors:
/// a handful costs no more than a page, and the walk's answers are the ones
/// every other rule of the queue is written against.
const FLOOR: usize = 50;

/// Well inside the server's 5,000 entries and 16 MiB to a page
/// (`items/bulk-entry-cap`, `items/bulk-body-cap`).
const ENTRIES: usize = 1000;
const BYTES: usize = 4 * 1024 * 1024;

/// The refusals of one page a pass meets, beyond one for each part of it the
/// server takes. A part costs no more, with its read and one refusal, than its
/// creates alone, so dividing a page costs at most this many requests over
/// sending it all alone. Three bad entries anywhere in it are found within it.
const REFUSALS: usize = 10;

/// The keys a create takes on its own door that a bulk entry takes the same
/// way. A create carrying any other is sent on its own door.
const ITEM_KEYS: &[&str] = &["id", "type", "properties", "tier", "occurred_at", "source"];
const EDGE_KEYS: &[&str] = &["id", "from_id", "to_id", "edge_type", "properties"];

#[derive(Clone, Copy, PartialEq)]
enum Lane {
    Items,
    Edges,
}

impl Lane {
    fn kind(self) -> WriteKind {
        match self {
            Lane::Items => WriteKind::CreateItem,
            Lane::Edges => WriteKind::CreateEdge,
        }
    }

    fn door(self) -> &'static [&'static str] {
        match self {
            Lane::Items => &["items", "bulk"],
            Lane::Edges => &["edges", "bulk"],
        }
    }

    fn entries(self) -> &'static str {
        match self {
            Lane::Items => "items",
            Lane::Edges => "edges",
        }
    }

    fn keys(self) -> &'static [&'static str] {
        match self {
            Lane::Items => ITEM_KEYS,
            Lane::Edges => EDGE_KEYS,
        }
    }

    /// What a created write waits under, its verdict kept, while the read
    /// that settles it is owed.
    fn receipt(self) -> &'static str {
        match self {
            Lane::Items => "page:item",
            Lane::Edges => "page:edge",
        }
    }

    fn of_receipt(receipt: &str) -> Option<Lane> {
        [Lane::Items, Lane::Edges]
            .into_iter()
            .find(|lane| lane.receipt() == receipt)
    }

    fn subject(self) -> Subject {
        match self {
            Lane::Items => Subject::Item,
            Lane::Edges => Subject::Edge,
        }
    }

    fn shape(self) -> Shape {
        match self {
            Lane::Items => Shape::Item,
            Lane::Edges => Shape::Edge,
        }
    }

    /// The item a read by id finds the row in: the item itself, or the
    /// edge's source, which holds it among its edges.
    fn source(self, row: &QueuedWrite) -> Option<String> {
        match self {
            Lane::Items => row.item_id.clone(),
            Lane::Edges => row
                .body
                .get("from_id")
                .and_then(serde_json::Value::as_str)
                .map(str::to_string),
        }
    }

    /// The id the create minted, which a created entry must answer with.
    fn minted(self, row: &QueuedWrite) -> Option<&str> {
        match self {
            Lane::Items => row.item_id.as_deref(),
            Lane::Edges => row.edge_id.as_deref(),
        }
    }
}

/// What the pass has decided so far, which the pages add to.
pub(super) struct Standing<'a, 'b> {
    pub all: &'a [QueuedWrite],
    pub rows: &'a HashMap<&'a str, &'a QueuedWrite>,
    pub answers: &'b mut HashMap<String, Option<Verdict>>,
    pub landing: &'b HashMap<String, String>,
}

impl Standing<'_, '_> {
    fn unanswered(&self, row: &QueuedWrite) -> bool {
        self.answers
            .get(&row.id)
            .is_some_and(|verdict| verdict.is_none())
    }
}

/// The edge creates that go behind an unanswered create under a source key
/// (`queue-and-verdicts/page-edge-after-keyed`), for the walk to send in pages
/// when it comes to the first of each run.
#[derive(Default)]
pub(super) struct Runs<'a> {
    by_first: HashMap<&'a str, Vec<&'a QueuedWrite>>,
    /// What `led` gives, where the pass may leave creates for a later one.
    led: Option<HashSet<&'a str>>,
}

impl<'a> Runs<'a> {
    /// The ids of the creates left for a later pass, or `None` where no run
    /// starts at `first`.
    pub(super) fn send_from(
        &mut self,
        first: &str,
        pass: &mut Pass<'_>,
        standing: &mut Standing<'a, '_>,
    ) -> Result<Option<HashSet<String>>> {
        let Some(run) = self.by_first.remove(first) else {
            return Ok(None);
        };
        let mut deferred = HashSet::new();
        if !send_lane(
            pass,
            standing,
            Lane::Edges,
            run,
            self.led.as_ref(),
            &mut deferred,
        )? {
            self.by_first.clear();
        }
        Ok(Some(deferred))
    }
}

/// Sends the creates of items, then of edges, that wait in pages, where at
/// least `FLOOR` of a kind do. Edges go after every item page is settled, so
/// an edge goes in a page only once both its ends are answered.
///
/// With `defer`, the ids of the creates left for a later pass are returned:
/// items that wait on their uploads, and edges (see `hold_back`). The runs are
/// for the walk to send.
pub(super) fn send<'a>(
    pass: &mut Pass<'_>,
    standing: &mut Standing<'a, '_>,
    defer: bool,
) -> Result<(HashSet<String>, Runs<'a>)> {
    let mut deferred = HashSet::new();
    let in_order = defer.then(|| sent_in_order(standing));
    if !send_lane(
        pass,
        standing,
        Lane::Items,
        standing.all,
        in_order.as_ref(),
        &mut deferred,
    )? {
        return Ok((deferred, Runs::default()));
    }
    let led = defer.then(|| led(standing));
    let (behind_none, by_first) = runs(standing);
    let goes_on = send_lane(
        pass,
        standing,
        Lane::Edges,
        behind_none,
        led.as_ref(),
        &mut deferred,
    )?;
    let runs = if goes_on {
        Runs { by_first, led }
    } else {
        Runs::default()
    };
    Ok((deferred, runs))
}

/// `false` where no page goes after these in the pass.
fn send_lane<'a>(
    pass: &mut Pass<'_>,
    standing: &mut Standing<'a, '_>,
    lane: Lane,
    among: impl IntoIterator<Item = &'a QueuedWrite>,
    in_order: Option<&HashSet<&str>>,
    deferred: &mut HashSet<String>,
) -> Result<bool> {
    if pass.report.unavailable.is_some() || pass.reach.changed() {
        return Ok(false);
    }
    let Found {
        ready: mut waiting,
        deferrable,
    } = candidates(pass.core, lane, among, standing, in_order)?;
    if waiting.len() + deferrable.len() < FLOOR || !pass.confirm()? {
        return Ok(true);
    }
    // The root was read just now. A create over its limit meets the walk,
    // so whether it goes does not depend on what else waits.
    if let Some(limit) = store::request_limit(&*pass.core.conn()?)? {
        waiting.retain(|candidate| candidate.size <= limit);
        if waiting.len() + deferrable.len() < FLOOR {
            return Ok(true);
        }
        for candidate in &mut waiting {
            if candidate.entry_size > limit {
                candidate.drop_tags();
            }
        }
    }
    if let Some(in_order) = in_order {
        deferred.extend(hold_back(lane, &mut waiting, &deferrable, in_order));
    }
    if waiting.len() >= FLOOR {
        for page in pages(&waiting) {
            if !send_divided(pass, standing, lane, page)? {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

/// Sends a page, and where the server refuses it whole, the parts of it
/// without the entry it is refused for. What is not sent in a part is left
/// to the walk. `false` where no page goes after this one.
fn send_divided<'a>(
    pass: &mut Pass<'_>,
    standing: &mut Standing<'a, '_>,
    lane: Lane,
    page: Vec<&Candidate<'a>>,
) -> Result<bool> {
    let mut refusals = REFUSALS;
    let mut parts = VecDeque::from([page]);
    while let Some(part) = parts.pop_front() {
        crate::catch_up::refuse_if_stopped(pass.stop)?;
        match send_page(pass, standing, lane, &part)? {
            Sent::Taken => refusals += 1,
            Sent::Refused { named } => {
                refusals -= 1;
                if refusals == 0 {
                    break;
                }
                parts.extend(divided(part, &named));
            }
            Sent::Ended => return Ok(false),
        }
    }
    Ok(true)
}

/// A refused page without the entries the refusal names, or its halves where
/// it names none. A create left alone goes on its own door.
fn divided<'a, 'b>(
    mut page: Vec<&'b Candidate<'a>>,
    named: &HashSet<String>,
) -> impl Iterator<Item = Vec<&'b Candidate<'a>>> {
    let half = if named.is_empty() {
        page.split_off(page.len() / 2)
    } else {
        page.retain(|candidate| !named.contains(&candidate.row.id));
        Vec::new()
    };
    [page, half].into_iter().filter(|part| part.len() > 1)
}
