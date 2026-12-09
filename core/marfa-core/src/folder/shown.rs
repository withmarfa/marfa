use std::collections::BTreeSet;
use std::path::Path;

use marfa_rules::resolve::carries_frontmatter;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::fields::Own;
use super::state::{Bound, Line};
use crate::error::CoreError;
use crate::model::ItemState;
use crate::store::Cached;

// folder-documents/old-buffer-edges: what a buffer of an item read from this folder could show.
// Kept by item, apart from any binding, until the item is purged.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Shown {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edges: Option<EdgeRecord>,
    // folder-documents/old-buffer-tags
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<TagRecord>,
    // folder-files/unproven-copy-lines-kept: for a conflicted copy, its original's record as it stood when the copy was asked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original: Option<EdgeRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_tags: Option<TagRecord>,
}

// What a record proves of the lines written under one version line. Only a pull's `next` proves a line;
// every join, move or copy of a record keeps a proof for the same item exactly or goes through `unproven`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(bound(serialize = "T: Serialize", deserialize = "T: Deserialize<'de> + Ord"))]
struct Proof<T> {
    line: i64,
    // None where lines may have been written under `line` that this record never saw.
    moved: Option<Moved<T>>,
    passed: i64,
    #[serde(default = "BTreeSet::new", skip_serializing_if = "BTreeSet::is_empty")]
    dropped: BTreeSet<T>,
    seen: Seen<T>,
}

// folder-documents/restored-line-proven: what every file written under each version line above `since` showed,
// so a line a restore brings back is judged against the files written under it before.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(bound(serialize = "T: Serialize", deserialize = "T: Deserialize<'de> + Ord"))]
struct Seen<T> {
    since: i64,
    #[serde(default, skip_serializing_if = "Spans::is_empty")]
    written: Spans,
    // Only values some file showed; a value not listed was lacked at every written line.
    #[serde(default = "Vec::new", skip_serializing_if = "Vec::is_empty")]
    values: Vec<SeenValue<T>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct SeenValue<T> {
    value: T,
    shown: Spans,
    #[serde(default, skip_serializing_if = "Spans::is_empty")]
    lacked: Spans,
}

// Runs of version lines, each `[low, high]`, sorted and apart.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
struct Spans(Vec<[i64; 2]>);

// The runs a record keeps, beyond one for each value and one for the lines written, before it forgets its lowest lines.
const SEEN_KEPT: usize = 48;

impl Spans {
    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn contains(&self, line: i64) -> bool {
        self.0
            .iter()
            .any(|[low, high]| (*low..=*high).contains(&line))
    }

    fn add(&mut self, line: i64) {
        if self.contains(line) {
            return;
        }
        self.0.push([line, line]);
        self.0.sort_unstable();
        let mut runs: Vec<[i64; 2]> = Vec::with_capacity(self.0.len());
        for [low, high] in self.0.drain(..) {
            match runs.last_mut() {
                Some(last) if low <= last[1] + 1 => last[1] = last[1].max(high),
                _ => runs.push([low, high]),
            }
        }
        self.0 = runs;
    }

    fn above(&mut self, since: i64) {
        self.0.retain(|[_, high]| *high > since);
        for run in &mut self.0 {
            run[0] = run[0].max(since + 1);
        }
    }

    fn lowest_end(&self) -> Option<i64> {
        self.0.first().map(|[_, high]| *high)
    }
}

impl<T: Ord + Clone> Seen<T> {
    fn unknown_through(since: i64) -> Seen<T> {
        Seen {
            since,
            written: Spans::default(),
            values: Vec::new(),
        }
    }

    // None where files may have been written under `line` that this record never saw.
    fn moved_at(&self, line: i64, after: &[T]) -> Option<Moved<T>> {
        if line <= self.since {
            return None;
        }
        if !self.written.contains(line) {
            return Some(Moved::default());
        }
        let entry = |value: &T| self.values.iter().find(|seen| seen.value == *value);
        Some(Moved {
            added: after
                .iter()
                .filter(|value| entry(value).is_none_or(|seen| seen.lacked.contains(line)))
                .cloned()
                .collect(),
            removed: self
                .values
                .iter()
                .filter(|seen| seen.shown.contains(line) && !after.contains(&seen.value))
                .map(|seen| seen.value.clone())
                .collect(),
        })
    }

    fn record(&mut self, line: i64, after: &[T]) {
        if line <= self.since {
            return;
        }
        for seen in &mut self.values {
            if after.contains(&seen.value) {
                seen.shown.add(line);
            } else {
                seen.lacked.add(line);
            }
        }
        for value in after {
            if !self.values.iter().any(|seen| seen.value == *value) {
                let mut shown = Spans::default();
                shown.add(line);
                self.values.push(SeenValue {
                    value: value.clone(),
                    shown,
                    lacked: self.written.clone(),
                });
            }
        }
        self.written.add(line);
        self.bound(SEEN_KEPT);
    }

    // Forgets the lowest lines until the record keeps at most `kept` runs beyond one for each value and one for
    // the lines written; a line forgotten proves nothing again.
    fn bound(&mut self, kept: usize) {
        loop {
            self.values.retain(|seen| !seen.shown.is_empty());
            let runs = self.written.0.len()
                + self
                    .values
                    .iter()
                    .map(|seen| seen.shown.0.len() + seen.lacked.0.len())
                    .sum::<usize>();
            if runs <= kept + self.values.len() + 1 {
                return;
            }
            let Some(since) = std::iter::once(&self.written)
                .chain(
                    self.values
                        .iter()
                        .flat_map(|seen| [&seen.shown, &seen.lacked]),
                )
                .filter_map(Spans::lowest_end)
                .min()
            else {
                return;
            };
            self.raise(since);
        }
    }

    fn raise(&mut self, since: i64) {
        if since <= self.since {
            return;
        }
        self.since = since;
        self.written.above(since);
        for seen in &mut self.values {
            seen.shown.above(since);
            seen.lacked.above(since);
        }
        self.values.retain(|seen| !seen.shown.is_empty());
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(bound(serialize = "T: Serialize", deserialize = "T: Deserialize<'de> + Ord"))]
pub struct Moved<T> {
    #[serde(default = "BTreeSet::new")]
    pub added: BTreeSet<T>,
    #[serde(default = "BTreeSet::new")]
    pub removed: BTreeSet<T>,
}

impl<T> Default for Moved<T> {
    fn default() -> Self {
        Moved {
            added: BTreeSet::new(),
            removed: BTreeSet::new(),
        }
    }
}

pub type MovedLines = Moved<Line>;

// folder-documents/old-buffer-edges: a buffer whose version line `moved` stands for lacks `shown` by the person's choice.
pub fn removable<T: Ord>(moved: Option<&Moved<T>>, shown: &T) -> bool {
    moved.is_some_and(|moved| !moved.added.contains(shown))
}

// folder-documents/old-buffer-edges-removed, folder-documents/behind-edges-dropped: no pull took `shown` out of a file such a buffer was read from.
pub fn makeable<T: Ord>(moved: Option<&Moved<T>>, dropped: &BTreeSet<T>, shown: &T) -> bool {
    match moved {
        Some(moved) => !moved.removed.contains(shown),
        None => !dropped.contains(shown),
    }
}

impl<T: Ord + Clone> Proof<T> {
    // folder-documents/behind-edges: `floor` is the highest line a binding with no record carried, `None` where no buffer can have been read from the file.
    fn next(
        was: Option<&Proof<T>>,
        floor: Option<i64>,
        line: i64,
        before: &[T],
        after: &[T],
    ) -> Proof<T> {
        let passed = was.map_or(floor, |was| Some(was.passed));
        let taken_out = || {
            before
                .iter()
                .filter(|shown| !after.contains(shown))
                .cloned()
        };
        let mut dropped = was.map(|was| was.dropped.clone()).unwrap_or_default();
        dropped.extend(taken_out());
        dropped.retain(|shown| !after.contains(shown));
        let mut seen = was.map_or_else(
            || Seen::unknown_through(floor.unwrap_or(0)),
            |was| was.seen.clone(),
        );
        let moved = match was.filter(|was| was.line == line) {
            Some(was) => was.moved.clone().map(|mut moved| {
                moved.added.extend(
                    after
                        .iter()
                        .filter(|shown| !before.contains(shown))
                        .cloned(),
                );
                moved.removed.extend(taken_out());
                moved
            }),
            // folder-documents/restored-line-proven: a line written before is judged against every file written under it.
            None => match passed {
                Some(passed) if line <= passed => seen.moved_at(line, after),
                _ => Some(Moved::default()),
            },
        };
        seen.record(line, after);
        Proof {
            line,
            moved,
            passed: passed.map_or(line, |passed| passed.max(line)),
            dropped,
            seen,
        }
    }

    // folder-documents/behind-edges-dropped: only a pull that writes a line again takes it out of `dropped`.
    fn saved(&self, before: &[T], after: &[T]) -> Proof<T> {
        let mut next = Proof::next(Some(self), None, self.line, before, after);
        next.dropped.extend(self.dropped.iter().cloned());
        next
    }

    fn at(&self, line: Option<i64>) -> Option<&Moved<T>> {
        self.moved.as_ref().filter(|_| line == Some(self.line))
    }

    fn narrowed(&self, line: Option<i64>) -> Proof<T> {
        Proof {
            moved: self.at(line).cloned(),
            seen: Seen::unknown_through(self.passed),
            ..self.clone()
        }
    }

    fn unproven(&self) -> Proof<T> {
        Proof {
            moved: None,
            seen: Seen::unknown_through(self.passed),
            ..self.clone()
        }
    }

    // folder-documents/answered-record-joined: what either shows taken out counts, and neither proves the other's file.
    fn joined(&self, other: &Proof<T>) -> Proof<T> {
        let passed = self.passed.max(other.passed);
        Proof {
            line: self.line.max(other.line),
            moved: None,
            passed,
            dropped: self.dropped.union(&other.dropped).cloned().collect(),
            seen: Seen::unknown_through(passed),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EdgeRecord {
    #[serde(flatten)]
    proof: Proof<Line>,
    #[serde(default)]
    lines: Vec<Line>,
}

impl EdgeRecord {
    pub fn first(floor: Option<i64>, before: &[Line], line: i64, after: &[Line]) -> EdgeRecord {
        EdgeRecord {
            proof: Proof::next(None, floor, line, before, after),
            lines: after.to_vec(),
        }
    }

    // folder-documents/upgraded-lines-proven: proves `line` with `lines`, and no line at or below it a restore brings back.
    fn upgraded(line: i64, lines: &[Line]) -> EdgeRecord {
        let mut record = EdgeRecord::first(None, lines, line, lines);
        record.proof.seen = Seen::unknown_through(line);
        record
    }

    pub fn written(&self, line: i64, after: &[Line]) -> EdgeRecord {
        EdgeRecord {
            proof: Proof::next(Some(&self.proof), None, line, &self.lines, after),
            lines: after.to_vec(),
        }
    }

    pub fn saved(&self, after: &[Line]) -> EdgeRecord {
        EdgeRecord {
            proof: self.proof.saved(&self.lines, after),
            lines: after.to_vec(),
        }
    }

    pub fn at(&self, line: Option<i64>) -> Option<&MovedLines> {
        self.proof.at(line)
    }

    // folder-files/unproven-copy-lines-kept: what a conflicted copy keeps of its original's record when it is asked for, proving only the buffer's line.
    pub fn snapshot(&self, line: Option<i64>) -> EdgeRecord {
        EdgeRecord {
            proof: self.proof.narrowed(line),
            lines: self.lines.clone(),
        }
    }

    pub fn unproven(&self) -> EdgeRecord {
        EdgeRecord {
            proof: self.proof.unproven(),
            lines: self.lines.clone(),
        }
    }

    // folder-documents/answered-record-joined: what either record showed counts, and neither proves the other's file.
    fn joined(&self, other: &EdgeRecord) -> EdgeRecord {
        let mut lines = self.lines.clone();
        lines.extend(
            other
                .lines
                .iter()
                .filter(|line| !self.lines.contains(line))
                .cloned(),
        );
        EdgeRecord {
            proof: self.proof.joined(&other.proof),
            lines,
        }
    }

    pub fn line(&self) -> i64 {
        self.proof.line
    }

    pub fn passed(&self) -> i64 {
        self.proof.passed
    }

    pub fn dropped(&self) -> &BTreeSet<Line> {
        &self.proof.dropped
    }

    pub fn lines(&self) -> &[Line] {
        &self.lines
    }
}

// folder-documents/old-buffer-tags: the item's own-field lines as written, with the tag lines' proof.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TagRecord {
    #[serde(flatten)]
    proof: Proof<String>,
    agreed: Own,
    // folder-documents/old-buffer-state: the states a pull or a save moved the item away from under the proven line.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    states: Vec<ItemState>,
    // folder-documents/restored-line-proven: the state lines, kept to the tag lines' `since`.
    state_seen: Seen<ItemState>,
}

impl TagRecord {
    // folder-documents/old-buffer-tags: at or below `floor`, a buffer may show tags this record never saw.
    pub fn first(floor: Option<i64>, line: i64, own: Own) -> TagRecord {
        let mut state_seen = Seen::unknown_through(floor.unwrap_or(0));
        state_seen.record(line, &[own.state]);
        TagRecord {
            proof: Proof::next(None, floor, line, &[], &own.tags),
            agreed: own,
            states: Vec::new(),
            state_seen,
        }
        .aligned()
    }

    pub fn written(&self, line: i64, own: Own) -> TagRecord {
        let mut proof = Proof::next(Some(&self.proof), None, line, &self.agreed.tags, &own.tags);
        let reused = self.proof.line != line && line <= self.proof.passed;
        let states = if reused {
            match self.state_seen.moved_at(line, &[own.state]) {
                Some(moved) => moved.removed.into_iter().collect(),
                None => {
                    proof.moved = None;
                    Vec::new()
                }
            }
        } else {
            self.states_after(&proof, &own)
        };
        let mut state_seen = self.state_seen.clone();
        state_seen.record(line, &[own.state]);
        TagRecord {
            states: if proof.moved.is_some() {
                states
            } else {
                Vec::new()
            },
            proof,
            agreed: own,
            state_seen,
        }
        .aligned()
    }

    fn states_after(&self, proof: &Proof<String>, own: &Own) -> Vec<ItemState> {
        if proof.moved.is_none() || self.proof.at(Some(proof.line)).is_none() {
            return Vec::new();
        }
        let mut states = self.states.clone();
        if self.agreed.state != own.state && !states.contains(&self.agreed.state) {
            states.push(self.agreed.state);
        }
        states
    }

    // folder-documents/old-buffer-tags, folder-documents/old-buffer-state: a save's own tag and state changes, which a buffer read before it never showed.
    pub fn saved(&self, own: Own) -> TagRecord {
        let proof = self.proof.saved(&self.agreed.tags, &own.tags);
        let states = self.states_after(&proof, &own);
        let mut state_seen = self.state_seen.clone();
        state_seen.record(proof.line, &[own.state]);
        TagRecord {
            proof,
            agreed: own,
            states,
            state_seen,
        }
        .aligned()
    }

    // The tag and state lines forget the same lines, so a line either proves the other proves too.
    fn aligned(mut self) -> TagRecord {
        let since = self.proof.seen.since.max(self.state_seen.since);
        self.proof.seen.raise(since);
        self.state_seen.raise(since);
        self
    }

    pub fn at(&self, line: Option<i64>) -> Option<&Moved<String>> {
        self.proof.at(line)
    }

    pub fn states_at(&self, line: Option<i64>) -> Option<&[ItemState]> {
        self.proof.at(line).map(|_| self.states.as_slice())
    }

    // folder-files/unproven-copy-tags-kept: the tag lines a conflicted copy keeps of its original's record when it is asked for.
    pub fn snapshot(&self, line: Option<i64>) -> TagRecord {
        let proof = self.proof.narrowed(line);
        TagRecord {
            states: if proof.moved.is_some() {
                self.states.clone()
            } else {
                Vec::new()
            },
            state_seen: Seen::unknown_through(proof.seen.since),
            proof,
            agreed: self.agreed.clone(),
        }
    }

    pub fn unproven(&self) -> TagRecord {
        let proof = self.proof.unproven();
        TagRecord {
            state_seen: Seen::unknown_through(proof.seen.since),
            proof,
            agreed: self.agreed.clone(),
            states: Vec::new(),
        }
    }

    fn joined(&self, other: &TagRecord) -> TagRecord {
        let high = if self.proof.line >= other.proof.line {
            self
        } else {
            other
        };
        let proof = self.proof.joined(&other.proof);
        TagRecord {
            state_seen: Seen::unknown_through(proof.seen.since),
            proof,
            agreed: high.agreed.clone(),
            states: Vec::new(),
        }
    }

    pub fn makes(&self, line: Option<i64>, tag: &String) -> bool {
        makeable(self.at(line), self.dropped(), tag)
    }

    pub fn line(&self) -> i64 {
        self.proof.line
    }

    pub fn passed(&self) -> i64 {
        self.proof.passed
    }

    pub fn agreed(&self) -> &Own {
        &self.agreed
    }

    pub fn dropped(&self) -> &BTreeSet<String> {
        &self.proof.dropped
    }
}

impl Shown {
    // A record taken over with a file found as written keeps only the proof `was` already held of `line`.
    pub fn proving_only(self, was: Option<&Shown>, line: i64) -> Shown {
        let edges_held = was
            .and_then(|was| was.edges.as_ref())
            .is_some_and(|edges| edges.at(Some(line)).is_some());
        let tags_held = was
            .and_then(|was| was.tags.as_ref())
            .is_some_and(|tags| tags.at(Some(line)).is_some());
        Shown {
            edges: self
                .edges
                .map(|edges| if edges_held { edges } else { edges.unproven() }),
            tags: self
                .tags
                .map(|tags| if tags_held { tags } else { tags.unproven() }),
            ..self
        }
    }
}

impl Shown {
    // The highest line a buffer of the item may carry with edge lines this record never saw.
    pub fn floor(&self) -> Option<i64> {
        self.edges.as_ref().map(EdgeRecord::passed)
    }
}

// folder-documents/behind-edges: once a binding ends, a buffer read from its file proves no line the binding carried.
pub(super) fn floor(conn: &Connection, bound: &Bound) -> Result<(), CoreError> {
    if !carries_frontmatter(Path::new(&bound.path)) {
        return Ok(());
    }
    let record = shown(conn, &bound.item_id)?;
    // folder-files/unproven-adds-taken-out: a copy bound with no snapshot proves nothing of its original's lines.
    if let Some(original) = &bound.bases.copy_of {
        let mut record = record.unwrap_or_default();
        if record.original.is_some() {
            return Ok(());
        }
        record.original = Some(snapshot_of(conn, original, None)?);
        record.original_tags = tags_snapshot_of(conn, original, None)?;
        return keep(conn, &bound.item_id, &record);
    }
    if record.as_ref().is_some_and(|record| record.edges.is_some()) {
        return Ok(());
    }
    let tags_line = record
        .as_ref()
        .and_then(|record| record.tags.as_ref())
        .map(TagRecord::line);
    let Some(line) = carried(bound, tags_line) else {
        return Ok(());
    };
    keep(
        conn,
        &bound.item_id,
        &Shown {
            edges: Some(EdgeRecord::first(
                Some(line),
                &bound.lines,
                line,
                &bound.lines,
            )),
            ..record.unwrap_or_default()
        },
    )
}

// The upgrade from schema 21, whose bindings recorded no edge lines.
pub(crate) fn upgrade(conn: &Connection) -> Result<(), CoreError> {
    fold_schema_21_tags(conn)?;
    record_every_binding(conn)?;
    floor_every_unbound_item(conn)
}

#[derive(Debug, Clone, Deserialize)]
struct Schema21 {
    line: i64,
    agreed: Own,
    #[serde(default)]
    moved: Schema21Moved,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct Schema21Moved {
    #[serde(default)]
    tags_added: BTreeSet<String>,
    #[serde(default)]
    tags_removed: BTreeSet<String>,
    #[serde(default)]
    states: Vec<ItemState>,
}

// folder-documents/upgraded-tags-proven: an item's one binding proves the line its tag record carried, as its edge lines do.
// Two bindings, or a conflicted copy's, may show different tags, so they prove none.
fn fold_schema_21_tags(conn: &Connection) -> Result<(), CoreError> {
    let stashed: Vec<(String, String)> = conn
        .prepare(
            "SELECT item_id, json_extract(record, '$.schema_21_tags') FROM folder_shown
              WHERE json_type(record, '$.schema_21_tags') = 'array'",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let mut bindings = conn.prepare(
        "SELECT COUNT(*), COALESCE(SUM(json_valid(bases) AND json_type(bases, '$.copy_of') = 'text'), 0)
           FROM folder_files WHERE item_id = ?1",
    )?;
    for (item_id, owns) in stashed {
        let owns: Vec<Schema21> = serde_json::from_str::<Vec<serde_json::Value>>(&owns)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|own| serde_json::from_value(own).ok())
            .collect();
        let (held, copies): (i64, i64) =
            bindings.query_row([&item_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
        match folded(owns, held == 1 && copies == 0) {
            Some(record) => keep(
                conn,
                &item_id,
                &Shown {
                    tags: Some(record),
                    ..Shown::default()
                },
            )?,
            None => forget(conn, &item_id)?,
        }
    }
    Ok(())
}

// `alone` where the item has one binding and it is no conflicted copy's.
fn folded(owns: Vec<Schema21>, alone: bool) -> Option<TagRecord> {
    let proven = owns.len() == 1 && alone;
    // folder-documents/behind-tags-dropped: what any binding saw taken out stays taken out once no line is proven.
    let dropped = owns
        .iter()
        .flat_map(|own| own.moved.tags_removed.iter().cloned())
        .collect();
    let highest = owns.into_iter().max_by_key(|own| own.line)?;
    Some(TagRecord {
        proof: Proof {
            line: highest.line,
            moved: proven.then_some(Moved {
                added: highest.moved.tags_added,
                removed: highest.moved.tags_removed,
            }),
            passed: highest.line,
            dropped,
            seen: Seen::unknown_through(highest.line),
        },
        agreed: highest.agreed,
        states: if proven {
            highest.moved.states
        } else {
            Vec::new()
        },
        state_seen: Seen::unknown_through(highest.line),
    })
}

// folder-documents/upgraded-unbound-floor: each item the store holds with no binding, the bin included, may have had a file here,
// so its edges and tags as held stand for what a buffer of that file showed, and it proves no line it is held at.
fn floor_every_unbound_item(conn: &Connection) -> Result<(), CoreError> {
    let types = super::edge_types::EdgeTypes::load(conn).ok();
    let unbound: Vec<String> = conn
        .prepare(
            "SELECT id FROM items
              WHERE id NOT IN (SELECT item_id FROM folder_files)
                AND id NOT IN (SELECT item_id FROM folder_shown
                                WHERE json_type(record, '$.edges') IS NOT NULL)",
        )?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    let mut edges = conn.prepare(
        "SELECT edge_type, from_id, to_id FROM edges WHERE from_id = ?1
         UNION ALL
         SELECT edge_type, from_id, to_id FROM edges WHERE to_id = ?1 AND from_id <> ?1",
    )?;
    let mut unreadable = crate::store::Unreadable::Keep(Default::default());
    for item in crate::store::items_by_ids_with(conn, &unbound, &mut unreadable)? {
        let held: Vec<(String, String, String)> = edges
            .query_map([&item.id], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?
            .collect::<Result<_, _>>()?;
        let mut lines: Vec<Line> = Vec::new();
        for (edge_type, from, to) in held {
            let ends = [
                (from == item.id).then_some((marfa_rules::catalog::End::From, to.clone())),
                (to == item.id).then_some((marfa_rules::catalog::End::To, from)),
            ];
            for (end, other) in ends.into_iter().flatten() {
                let named = types.as_ref().is_none_or(|types| {
                    types
                        .get(&edge_type)
                        .is_some_and(|def| def.name_at(end).is_some())
                });
                let line = Line {
                    edge_type: edge_type.clone(),
                    end,
                    other,
                };
                if named && !lines.contains(&line) {
                    lines.push(line);
                }
            }
        }
        let record = shown(conn, &item.id)?.unwrap_or_default();
        let floor = Some(item.version);
        keep(
            conn,
            &item.id,
            &Shown {
                edges: Some(EdgeRecord::first(floor, &lines, item.version, &lines)),
                tags: record
                    .tags
                    .clone()
                    .or_else(|| Some(TagRecord::first(floor, item.version, Own::of(&item)))),
                ..record
            },
        )?;
    }
    Ok(())
}

// folder-documents/upgraded-lines-proven: an item's one binding proves the line it carried, with the lines it recorded.
// Two bindings, or one that cannot be read, may show different lines, so they prove nothing.
fn record_every_binding(conn: &Connection) -> Result<(), CoreError> {
    let (mut bindings, unreadable) = super::state::every_bound_readable(conn)?;
    let mut held: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for item_id in bindings
        .iter()
        .map(|bound| &bound.item_id)
        .chain(unreadable.iter())
    {
        *held.entry(item_id.clone()).or_default() += 1;
    }
    // Two bindings of one item: the higher line is the floor.
    bindings.sort_by_cached_key(|bound| {
        let tags_line = shown(conn, &bound.item_id)
            .ok()
            .flatten()
            .and_then(|record| record.tags)
            .map(|tags| tags.line());
        std::cmp::Reverse(carried(bound, tags_line))
    });
    for bound in &bindings {
        if held.get(&bound.item_id) == Some(&1) && bound.bases.copy_of.is_none() {
            prove(conn, bound)?;
        } else {
            floor(conn, bound)?;
        }
    }
    // A binding that cannot be read carried at most the version its item is held at.
    for item_id in unreadable {
        let record = shown(conn, &item_id)?;
        if record.as_ref().is_some_and(|record| record.edges.is_some()) {
            continue;
        }
        let held: Option<i64> = conn
            .query_row(
                "SELECT version FROM items WHERE id = ?1",
                [&item_id],
                |row| row.get(0),
            )
            .optional()?;
        let line = held
            .into_iter()
            .chain(
                record
                    .as_ref()
                    .and_then(|record| record.tags.as_ref())
                    .map(TagRecord::line),
            )
            .max()
            .unwrap_or(0);
        keep(
            conn,
            &item_id,
            &Shown {
                edges: Some(EdgeRecord::first(Some(line), &[], line, &[])),
                ..record.unwrap_or_default()
            },
        )?;
    }
    Ok(())
}

fn prove(conn: &Connection, bound: &Bound) -> Result<(), CoreError> {
    if !carries_frontmatter(Path::new(&bound.path)) {
        return Ok(());
    }
    let record = shown(conn, &bound.item_id)?;
    let tags_line = record
        .as_ref()
        .and_then(|record| record.tags.as_ref())
        .map(TagRecord::line);
    let Some(line) = carried(bound, tags_line) else {
        return Ok(());
    };
    let record = record.unwrap_or_default();
    // A binding with no tag record never said which tags its file showed: the item's as held, proving no line.
    let tags = match record.tags {
        Some(tags) => Some(tags),
        None => crate::store::item_by_id(conn, &bound.item_id)?
            .map(|item| TagRecord::first(Some(line), line, Own::of(&item))),
    };
    keep(
        conn,
        &bound.item_id,
        &Shown {
            edges: Some(EdgeRecord::upgraded(line, &bound.lines)),
            tags,
            ..record
        },
    )
}

// folder-documents/behind-edges: None where no buffer can name the item the binding holds yet.
pub(super) fn carried(bound: &Bound, tags_line: Option<i64>) -> Option<i64> {
    if bound.bases.copy_of.is_some() {
        return None;
    }
    let lines = bound
        .bases
        .held
        .iter()
        .chain(bound.bases.identified.as_deref())
        .filter_map(|generation| generation.line)
        .chain(tags_line)
        .chain(bound.edit_line)
        .chain(bound.writes.queued.iter().filter_map(|queued| queued.line))
        .chain(
            bound
                .presentation
                .as_ref()
                .and_then(|shown| super::line_of(shown.front())),
        );
    Some(lines.max().unwrap_or(0))
}

// folder-files/unproven-copy-lines-kept: what a copy keeps of its original's record when it is asked for, set once.
pub(super) fn snapshot_of(
    conn: &Connection,
    original: &str,
    line: Option<i64>,
) -> Result<EdgeRecord, CoreError> {
    let floor = line.unwrap_or(0);
    Ok(shown(conn, original)?
        .and_then(|shown| shown.edges)
        .map_or_else(
            || EdgeRecord::first(Some(floor), &[], floor, &[]),
            |edges| edges.snapshot(line),
        ))
}

// folder-files/unproven-copy-tags-kept: what a copy keeps of its original's tag record when it is asked for, set once.
pub(super) fn tags_snapshot_of(
    conn: &Connection,
    original: &str,
    line: Option<i64>,
) -> Result<Option<TagRecord>, CoreError> {
    Ok(shown(conn, original)?
        .and_then(|shown| shown.tags)
        .map(|tags| tags.snapshot(line)))
}

/// An unreadable record proves nothing, as no record does.
pub fn shown(conn: &Connection, item_id: &str) -> Result<Option<Shown>, CoreError> {
    let record: Option<String> = conn
        .prepare_cached("SELECT record FROM folder_shown WHERE item_id = ?1")?
        .query_row([item_id], |row| row.get(0))
        .optional()?;
    Ok(record.and_then(|record| serde_json::from_str(&record).ok()))
}

// The one writer of a record; only `forget`, `put_back` and `adopt` delete one.
pub fn keep(conn: &Connection, item_id: &str, shown: &Shown) -> Result<(), CoreError> {
    let record =
        serde_json::to_string(shown).map_err(|error| CoreError::Store(error.to_string()))?;
    conn.execute_cached(
        "INSERT INTO folder_shown (item_id, record) VALUES (?1, ?2)
           ON CONFLICT (item_id) DO UPDATE SET record = excluded.record",
        rusqlite::params![item_id, record],
    )?;
    Ok(())
}

/// Puts back the record a write that did not land replaced.
pub fn put_back(conn: &Connection, item_id: &str, was: Option<&Shown>) -> Result<(), CoreError> {
    match was {
        Some(was) => keep(conn, item_id, was),
        None => forget(conn, item_id),
    }
}

/// Drops the record of an item the store no longer holds.
pub(crate) fn forget(conn: &Connection, item_id: &str) -> Result<(), CoreError> {
    conn.execute_cached("DELETE FROM folder_shown WHERE item_id = ?1", [item_id])?;
    Ok(())
}

// folder-documents/answered-record-joined: a local item answered under another ID takes its record there as it is,
// or joined with the one the folder keeps for that ID.
pub(crate) fn adopt(conn: &Connection, local: &str, answered: &str) -> Result<(), CoreError> {
    let Some(moved) = shown(conn, local)? else {
        return Ok(());
    };
    forget(conn, local)?;
    let record = match shown(conn, answered)? {
        None => moved,
        Some(held) => held.joined(&moved),
    };
    keep(conn, answered, &record)
}

impl Shown {
    fn joined(&self, other: &Shown) -> Shown {
        fn either<R: Clone>(
            one: Option<&R>,
            two: Option<&R>,
            joined: impl Fn(&R, &R) -> R,
            unproven: impl Fn(&R) -> R,
        ) -> Option<R> {
            match (one, two) {
                (Some(one), Some(two)) => Some(joined(one, two)),
                (one, two) => one.or(two).map(unproven),
            }
        }
        Shown {
            edges: either(
                self.edges.as_ref(),
                other.edges.as_ref(),
                EdgeRecord::joined,
                EdgeRecord::unproven,
            ),
            tags: either(
                self.tags.as_ref(),
                other.tags.as_ref(),
                TagRecord::joined,
                TagRecord::unproven,
            ),
            original: either(
                self.original.as_ref(),
                other.original.as_ref(),
                EdgeRecord::joined,
                EdgeRecord::unproven,
            ),
            original_tags: either(
                self.original_tags.as_ref(),
                other.original_tags.as_ref(),
                TagRecord::joined,
                TagRecord::unproven,
            ),
        }
    }
}

#[cfg(test)]
#[path = "record_model_tests.rs"]
mod model_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn about(other: &str) -> Line {
        Line {
            edge_type: "about".into(),
            end: marfa_rules::catalog::End::From,
            other: other.into(),
        }
    }

    #[test]
    fn a_pull_under_the_same_line_records_the_edge_lines_it_added_and_removed() {
        let first = EdgeRecord::first(None, &[], 1, &[about("a")]);
        assert_eq!(first.at(Some(1)), Some(&MovedLines::default()));
        let second = first.written(1, &[about("b")]);
        let moved = second.at(Some(1)).expect("the line is proven");
        assert_eq!(moved.added, BTreeSet::from([about("b")]));
        assert_eq!(moved.removed, BTreeSet::from([about("a")]));
        assert_eq!(second.at(Some(2)), None, "another line proves nothing");
        assert_eq!(second.at(None), None, "no line proves nothing");
        let next = second.written(2, &[about("b")]);
        assert_eq!(
            next.at(Some(2)),
            Some(&MovedLines::default()),
            "a new line starts afresh"
        );
        assert_eq!(next.dropped(), &BTreeSet::from([about("a")]));
        let back = next.written(3, &[about("a")]);
        assert_eq!(
            back.dropped(),
            &BTreeSet::from([about("b")]),
            "a line written again is no longer dropped"
        );
        assert_eq!(back.lines(), vec![about("a")]);
    }

    #[test]
    fn a_save_takes_no_line_out_of_what_a_pull_dropped() {
        let first = EdgeRecord::first(None, &[], 1, &[about("a")]);
        let pulled = first.written(2, &[]);
        assert_eq!(pulled.dropped(), &BTreeSet::from([about("a")]));
        // The witness: a pull that writes the line again takes it out.
        assert!(pulled.written(3, &[about("a")]).dropped().is_empty());
        let saved = pulled.saved(&[about("a")]);
        assert_eq!(saved.dropped(), &BTreeSet::from([about("a")]));
        assert_eq!(saved.lines(), vec![about("a")]);
        assert_eq!(saved.line(), 2, "a save writes no version line");
    }

    #[test]
    fn a_record_with_no_record_before_proves_no_line_at_or_below_the_floor() {
        let same = EdgeRecord::first(Some(3), &[about("a")], 3, &[about("a")]);
        assert_eq!(
            same.at(Some(3)),
            None,
            "an earlier build may have written lines under 3"
        );
        assert!(same.written(4, &[about("a")]).at(Some(4)).is_some());
        assert!(
            EdgeRecord::first(None, &[], 3, &[about("a")])
                .at(Some(3))
                .is_some(),
            "a file no buffer can have been read from proves its line"
        );
    }

    #[test]
    fn a_line_restores_bring_back_is_judged_against_every_file_written_under_it() {
        let mut edges = EdgeRecord::first(None, &[], 3, &[about("a")]);
        edges = edges.written(4, &[about("a")]);
        edges = edges.written(4, &[about("a"), about("b")]);
        edges = edges.written(5, &[about("a"), about("b")]);
        let restored = edges.written(4, &[about("a")]);
        let moved = restored.at(Some(4)).expect("every file under 4 is known");
        assert!(
            removable(Some(moved), &about("a")),
            "every file under 4 showed a, so a buffer lacking it takes it out"
        );
        assert!(
            !makeable(Some(moved), restored.dropped(), &about("b")),
            "a file under 4 showed b before the restore took it out"
        );
        let again = restored
            .written(5, &[about("a")])
            .written(4, &[about("a"), about("c")]);
        let moved = again.at(Some(4)).expect("restored twice, still known");
        assert!(
            !removable(Some(moved), &about("c")),
            "no file under 4 showed c"
        );
        assert!(removable(Some(moved), &about("a")));
        assert!(!makeable(Some(moved), again.dropped(), &about("b")));
        assert_eq!(
            again.written(6, &[]).at(Some(6)),
            Some(&MovedLines::default()),
            "a line past every earlier one starts afresh"
        );
    }

    fn own(tags: &[&str]) -> Own {
        Own {
            r#type: "core.note".into(),
            tier: None,
            tags: tags.iter().map(|tag| tag.to_string()).collect(),
            state: ItemState::Active,
            occurred_at: String::new(),
        }
    }

    #[test]
    fn a_tag_or_state_line_restores_bring_back_is_judged_against_every_file_written_under_it() {
        let archived = |tags: &[&str]| Own {
            state: ItemState::Archived,
            ..own(tags)
        };
        let mut tags = TagRecord::first(None, 3, own(&["a"]));
        tags = tags.written(4, own(&["a"]));
        tags = tags.written(4, archived(&["a", "b"]));
        tags = tags.written(5, archived(&["a", "b"]));
        let restored = tags.written(4, own(&["a"]));
        let moved = restored.at(Some(4)).expect("every file under 4 is known");
        assert!(removable(Some(moved), &"a".to_string()));
        assert!(!restored.makes(Some(4), &"b".to_string()));
        assert_eq!(
            restored.states_at(Some(4)),
            Some(&[ItemState::Archived][..]),
            "a file under 4 showed the item archived"
        );
        let fresh = restored.written(3, own(&["a"]));
        assert_eq!(fresh.states_at(Some(3)), Some(&[][..]));
        assert_eq!(fresh.at(Some(3)), Some(&Moved::default()));
    }

    #[test]
    fn a_pull_under_the_same_line_records_the_tags_and_states_it_moved() {
        let first = TagRecord::first(None, 1, own(&["a"]));
        let archived = Own {
            state: ItemState::Archived,
            ..own(&["b"])
        };
        let second = first.written(1, archived.clone());
        let moved = second.at(Some(1)).expect("the line is proven");
        assert_eq!(moved.added, BTreeSet::from(["b".to_string()]));
        assert_eq!(moved.removed, BTreeSet::from(["a".to_string()]));
        assert_eq!(second.states_at(Some(1)), Some(&[ItemState::Active][..]));
        let next = second.written(2, archived);
        assert_eq!(next.at(Some(2)), Some(&Moved::default()));
        assert_eq!(next.states_at(Some(2)), Some(&[][..]));
        assert_eq!(next.dropped(), &BTreeSet::from(["a".to_string()]));
    }

    #[test]
    fn every_way_a_record_is_moved_or_joined_proves_no_line_it_did_not_prove_for_the_same_item() {
        let edges = EdgeRecord::first(None, &[], 1, &[about("a")]);
        let tags = TagRecord::first(None, 1, own(&["a"]));
        assert!(edges.at(Some(1)).is_some() && tags.at(Some(1)).is_some());
        let one = Shown {
            edges: Some(edges.clone()),
            tags: Some(tags.clone()),
            original: Some(edges.clone()),
            original_tags: Some(tags.clone()),
        };
        for joined in [
            one.joined(&Shown::default()),
            Shown::default().joined(&one),
            one.joined(&one),
        ] {
            assert_eq!(joined.edges.unwrap().at(Some(1)), None);
            assert_eq!(joined.tags.unwrap().at(Some(1)), None);
            assert_eq!(joined.original.unwrap().at(Some(1)), None);
            assert_eq!(joined.original_tags.unwrap().at(Some(1)), None);
        }
        assert_eq!(edges.snapshot(Some(2)).at(Some(1)), None);
        assert_eq!(tags.snapshot(Some(2)).at(Some(1)), None);
        // The witness: a snapshot at the line it proves keeps the proof.
        assert!(edges.snapshot(Some(1)).at(Some(1)).is_some());
        assert!(tags.snapshot(Some(1)).at(Some(1)).is_some());
        let taken = Shown {
            edges: Some(edges.written(1, &[])),
            tags: Some(tags.written(1, own(&[]))),
            ..Shown::default()
        };
        let over = taken.clone().proving_only(None, 1);
        assert_eq!(over.edges.unwrap().at(Some(1)), None);
        assert_eq!(over.tags.unwrap().at(Some(1)), None);
        let kept = taken.proving_only(Some(&one), 1);
        assert!(kept.edges.unwrap().at(Some(1)).is_some());
        assert!(kept.tags.unwrap().at(Some(1)).is_some());
    }

    #[test]
    fn a_record_is_kept_and_put_back_by_item() {
        let conn = crate::store::open_in_memory().unwrap();
        assert_eq!(shown(&conn, "item").unwrap(), None);
        let record = Shown {
            edges: Some(EdgeRecord::first(None, &[], 1, &[about("a")])),
            ..Shown::default()
        };
        keep(&conn, "item", &record).unwrap();
        assert_eq!(shown(&conn, "item").unwrap(), Some(record.clone()));
        let later = Shown {
            edges: record.edges.as_ref().map(|edges| edges.written(2, &[])),
            ..Shown::default()
        };
        keep(&conn, "item", &later).unwrap();
        put_back(&conn, "item", Some(&record)).unwrap();
        assert_eq!(shown(&conn, "item").unwrap(), Some(record));
        put_back(&conn, "item", None).unwrap();
        assert_eq!(shown(&conn, "item").unwrap(), None);
        conn.execute(
            "INSERT INTO folder_shown (item_id, record) VALUES ('item', 'x')",
            [],
        )
        .unwrap();
        assert_eq!(
            shown(&conn, "item").unwrap(),
            None,
            "unreadable proves nothing"
        );
    }

    #[test]
    fn a_record_is_small_enough_to_keep_one_for_every_item() {
        let lines: Vec<Line> = (0..10)
            .map(|n| about(&format!("01a00000-0000-7000-8000-0000000000{n:02}")))
            .collect();
        let mut edges = EdgeRecord::first(None, &[], 1, &lines);
        edges = edges.written(1, &lines[..5]);
        edges = edges.written(2, &lines[5..]);
        let record = Shown {
            original: Some(edges.snapshot(Some(2))),
            edges: Some(edges),
            ..Shown::default()
        };
        let size = serde_json::to_string(&record).unwrap().len();
        assert!(size < 4096, "{size} bytes");
    }
}
