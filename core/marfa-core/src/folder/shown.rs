use std::collections::BTreeSet;
use std::path::Path;

use marfa_rules::resolve::carries_frontmatter;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::fields::{Own, OwnBase};
use super::state::{Bound, Line};
use crate::error::CoreError;
use crate::store::Cached;

// folder-documents/old-buffer-edges: what a buffer of an item read from this folder could show.
// Kept by item, apart from any binding, until the item is purged.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Shown {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edges: Option<EdgeRecord>,
    // folder-documents/old-buffer-tags
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<OwnBase>,
    // folder-files/unproven-copy-lines-kept: for a conflicted copy, its original's record as it stood when the copy was asked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original: Option<EdgeRecord>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EdgeRecord {
    pub line: i64,
    // None where lines may have been written under `line` that this record never saw.
    pub moved: Option<MovedLines>,
    pub passed: i64,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub dropped: BTreeSet<Line>,
    #[serde(default)]
    pub lines: Vec<Line>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MovedLines {
    #[serde(default)]
    pub added: BTreeSet<Line>,
    #[serde(default)]
    pub removed: BTreeSet<Line>,
}

impl EdgeRecord {
    // folder-documents/behind-edges: `floor` is the highest line a binding with no record carried, `None` where no buffer can have been read from the file.
    pub fn first(floor: Option<i64>, before: &[Line], line: i64, after: &[Line]) -> EdgeRecord {
        EdgeRecord::next(None, floor, line, before, after)
    }

    pub fn written(&self, line: i64, after: &[Line]) -> EdgeRecord {
        EdgeRecord::next(Some(self), None, line, &self.lines, after)
    }

    // folder-documents/behind-edges-dropped: only a pull that writes a line again takes it out of `dropped`.
    pub fn saved(&self, after: &[Line]) -> EdgeRecord {
        let mut next = self.written(self.line, after);
        next.dropped.extend(self.dropped.iter().cloned());
        next
    }

    pub fn at(&self, line: Option<i64>) -> Option<&MovedLines> {
        self.moved.as_ref().filter(|_| line == Some(self.line))
    }

    // folder-files/unproven-copy-lines-kept: what a conflicted copy keeps of its original's record when it is asked for, proving only the buffer's line.
    pub fn snapshot(&self, line: Option<i64>) -> EdgeRecord {
        EdgeRecord {
            moved: self.at(line).cloned(),
            ..self.clone()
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
            line: self.line.max(other.line),
            moved: None,
            passed: self.passed.max(other.passed),
            dropped: self.dropped.union(&other.dropped).cloned().collect(),
            lines,
        }
    }

    fn next(
        was: Option<&EdgeRecord>,
        floor: Option<i64>,
        line: i64,
        before: &[Line],
        after: &[Line],
    ) -> EdgeRecord {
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
            None => passed
                .is_none_or(|passed| line > passed)
                .then(MovedLines::default),
        };
        EdgeRecord {
            line,
            moved,
            passed: passed.map_or(line, |passed| passed.max(line)),
            dropped,
            lines: after.to_vec(),
        }
    }
}

impl OwnBase {
    // folder-documents/old-buffer-tags: at or below `floor`, a buffer may show fewer tags than this record, so none is taken out.
    pub fn first(floor: Option<i64>, line: i64, own: Own) -> OwnBase {
        let mut first = OwnBase::written(None, line, own);
        if floor.is_some_and(|floor| line <= floor) {
            first.moved.tags_added = first.agreed.tags.iter().cloned().collect();
        }
        first
    }
}

impl Shown {
    // The highest line a buffer of the item may carry with edge lines this record never saw.
    pub fn floor(&self) -> Option<i64> {
        self.edges.as_ref().map(|edges| edges.passed)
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
        return keep(conn, &bound.item_id, &record);
    }
    if record.as_ref().is_some_and(|record| record.edges.is_some()) {
        return Ok(());
    }
    let tags_line = record
        .as_ref()
        .and_then(|record| record.tags.as_ref())
        .map(|tags| tags.line);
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
    record_every_binding(conn)?;
    floor_every_unbound_item(conn)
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
                    .or_else(|| Some(OwnBase::first(floor, item.version, Own::of(&item)))),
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
            .map(|tags| tags.line);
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
                    .map(|tags| tags.line),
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
        .map(|tags| tags.line);
    let Some(line) = carried(bound, tags_line) else {
        return Ok(());
    };
    keep(
        conn,
        &bound.item_id,
        &Shown {
            edges: Some(EdgeRecord::first(None, &bound.lines, line, &bound.lines)),
            ..record.unwrap_or_default()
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
        let edges = match (&self.edges, &other.edges) {
            (Some(one), Some(two)) => Some(one.joined(two)),
            (one, two) => one.as_ref().or(two.as_ref()).map(|edges| EdgeRecord {
                moved: None,
                ..edges.clone()
            }),
        };
        let tags = match (&self.tags, &other.tags) {
            (Some(one), Some(two)) => Some(one.joined(two)),
            (one, two) => one.as_ref().or(two.as_ref()).map(OwnBase::proving_nothing),
        };
        Shown {
            edges,
            tags,
            original: match (&self.original, &other.original) {
                (Some(one), Some(two)) => Some(one.joined(two)),
                (one, two) => one.clone().or_else(|| two.clone()),
            },
        }
    }
}

impl OwnBase {
    // At its line, no tag it or its moves name is taken out or added again.
    fn proving_nothing(&self) -> OwnBase {
        let mut moved = self.moved.clone();
        moved.tags_added.extend(self.agreed.tags.iter().cloned());
        moved.tags_removed.extend(self.dropped.iter().cloned());
        OwnBase {
            moved,
            ..self.clone()
        }
    }

    fn joined(&self, other: &OwnBase) -> OwnBase {
        let (high, low) = if self.line >= other.line {
            (self, other)
        } else {
            (other, self)
        };
        let mut joined = high.proving_nothing();
        let low = low.proving_nothing();
        joined.moved.tags_added.extend(low.moved.tags_added);
        joined.moved.tags_removed.extend(low.moved.tags_removed);
        for state in low.moved.states {
            if !joined.moved.states.contains(&state) {
                joined.moved.states.push(state);
            }
        }
        if low.agreed.state != joined.agreed.state
            && !joined.moved.states.contains(&low.agreed.state)
        {
            joined.moved.states.push(low.agreed.state);
        }
        joined.dropped.extend(low.dropped);
        joined
    }
}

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
        assert_eq!(next.dropped, BTreeSet::from([about("a")]));
        let back = next.written(3, &[about("a")]);
        assert_eq!(
            back.dropped,
            BTreeSet::from([about("b")]),
            "a line written again is no longer dropped"
        );
        assert_eq!(back.lines, vec![about("a")]);
    }

    #[test]
    fn a_save_takes_no_line_out_of_what_a_pull_dropped() {
        let first = EdgeRecord::first(None, &[], 1, &[about("a")]);
        let pulled = first.written(2, &[]);
        assert_eq!(pulled.dropped, BTreeSet::from([about("a")]));
        // The witness: a pull that writes the line again takes it out.
        assert!(pulled.written(3, &[about("a")]).dropped.is_empty());
        let saved = pulled.saved(&[about("a")]);
        assert_eq!(saved.dropped, BTreeSet::from([about("a")]));
        assert_eq!(saved.lines, vec![about("a")]);
        assert_eq!(saved.line, 2, "a save writes no version line");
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
    fn a_line_a_restore_brings_back_proves_no_edge_line() {
        let mut edges = EdgeRecord::first(None, &[], 3, &[about("a")]);
        for line in 4..=5 {
            edges = edges.written(line, &[about("a")]);
            assert!(edges.at(Some(line)).is_some());
        }
        for line in [3, 4, 5] {
            edges = edges.written(line, &[]);
            assert_eq!(
                edges.at(Some(line)),
                None,
                "line {line} was passed before the restore"
            );
        }
        edges = edges.written(6, &[]);
        assert!(
            edges.at(Some(6)).is_some(),
            "a line past every earlier one proves again"
        );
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
            edges: Some(edges.clone()),
            original: Some(edges),
            ..Shown::default()
        };
        let size = serde_json::to_string(&record).unwrap().len();
        assert!(size < 4096, "{size} bytes");
    }
}
