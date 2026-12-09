//! Every short sequence of steps over two lines, judged against every file content written under each version line.

use std::collections::{BTreeMap, BTreeSet};

use super::{
    EdgeRecord, Moved, Schema21, Schema21Moved, Shown, TagRecord, folded, makeable, removable,
};
use crate::folder::fields::Own;
use crate::folder::state::Line;
use crate::model::ItemState;

trait Record: Clone + std::fmt::Debug {
    type Shown: Ord + Clone + std::fmt::Debug;
    fn first(floor: Option<i64>, line: i64, after: &[Self::Shown]) -> Self;
    fn written(&self, line: i64, after: &[Self::Shown]) -> Self;
    fn saved(&self, after: &[Self::Shown]) -> Self;
    fn snapshot(&self, line: Option<i64>) -> Self;
    fn unproven(&self) -> Self;
    fn joined(&self, other: &Self) -> Self;
    // The record kept in the item's own field (0) or a copy's snapshot of its original (1), joined with a record that has none there.
    fn joined_one_sided(&self, field: usize) -> Self;
    // The upgrade from schema 21 of an item with `bindings` files, the newest at `line` showing `after`.
    fn upgraded(&self, bindings: usize, line: i64, after: &[Self::Shown]) -> Self;
    fn removes(&self, line: Option<i64>, shown: &Self::Shown) -> bool;
    fn makes(&self, line: Option<i64>, shown: &Self::Shown) -> bool;
}

fn shown_in(field: usize, edges: Option<EdgeRecord>, tags: Option<TagRecord>) -> Shown {
    match field {
        0 => Shown {
            edges,
            tags,
            ..Shown::default()
        },
        _ => Shown {
            original: edges,
            original_tags: tags,
            ..Shown::default()
        },
    }
}

impl Record for EdgeRecord {
    type Shown = Line;
    fn first(floor: Option<i64>, line: i64, after: &[Line]) -> Self {
        let before = if floor.is_some() { after } else { &[] };
        EdgeRecord::first(floor, before, line, after)
    }
    fn written(&self, line: i64, after: &[Line]) -> Self {
        EdgeRecord::written(self, line, after)
    }
    fn saved(&self, after: &[Line]) -> Self {
        EdgeRecord::saved(self, after)
    }
    fn snapshot(&self, line: Option<i64>) -> Self {
        EdgeRecord::snapshot(self, line)
    }
    fn unproven(&self) -> Self {
        EdgeRecord::unproven(self)
    }
    fn joined(&self, other: &Self) -> Self {
        let shown = |edges: &EdgeRecord| Shown {
            edges: Some(edges.clone()),
            ..Shown::default()
        };
        shown(self).joined(&shown(other)).edges.unwrap()
    }
    fn joined_one_sided(&self, field: usize) -> Self {
        let held = shown_in(field, Some(self.clone()), None);
        let other = Shown {
            tags: Some(TagRecord::first(None, 1, own(&[]))),
            ..Shown::default()
        };
        let joined = if field == 0 {
            held.joined(&other)
        } else {
            other.joined(&held)
        };
        match field {
            0 => joined.edges.unwrap(),
            _ => joined.original.unwrap(),
        }
    }
    fn upgraded(&self, bindings: usize, line: i64, after: &[Line]) -> Self {
        if bindings == 1 {
            EdgeRecord::upgraded(line, after)
        } else {
            EdgeRecord::first(Some(line), after, line, after)
        }
    }
    fn removes(&self, line: Option<i64>, shown: &Line) -> bool {
        removable(self.at(line), shown)
    }
    fn makes(&self, line: Option<i64>, shown: &Line) -> bool {
        makeable(self.at(line), self.dropped(), shown)
    }
}

fn own(tags: &[String]) -> Own {
    owned(tags, ItemState::Active)
}

fn owned(tags: &[String], state: ItemState) -> Own {
    let mut tags = tags.to_vec();
    tags.sort();
    Own {
        r#type: "core.note".into(),
        tier: None,
        tags,
        state,
        occurred_at: String::new(),
    }
}

// The schema 21 record each binding of the item carried: the newest file's tags and what was moved under its line.
fn schema_21(record: &TagRecord, bindings: usize, line: i64) -> Vec<Schema21> {
    let moved = record.at(Some(line)).cloned().unwrap_or_default();
    (0..bindings)
        .map(|_| Schema21 {
            line,
            agreed: record.agreed().clone(),
            moved: Schema21Moved {
                tags_added: moved.added.clone(),
                tags_removed: moved.removed.clone(),
                states: record.states_at(Some(line)).unwrap_or_default().to_vec(),
            },
        })
        .collect()
}

impl Record for TagRecord {
    type Shown = String;
    fn first(floor: Option<i64>, line: i64, after: &[String]) -> Self {
        TagRecord::first(floor, line, own(after))
    }
    fn written(&self, line: i64, after: &[String]) -> Self {
        TagRecord::written(self, line, own(after))
    }
    fn saved(&self, after: &[String]) -> Self {
        TagRecord::saved(self, own(after))
    }
    fn snapshot(&self, line: Option<i64>) -> Self {
        TagRecord::snapshot(self, line)
    }
    fn unproven(&self) -> Self {
        TagRecord::unproven(self)
    }
    fn joined(&self, other: &Self) -> Self {
        let shown = |tags: &TagRecord| Shown {
            tags: Some(tags.clone()),
            ..Shown::default()
        };
        shown(self).joined(&shown(other)).tags.unwrap()
    }
    fn joined_one_sided(&self, field: usize) -> Self {
        let held = shown_in(field, None, Some(self.clone()));
        let other = Shown {
            edges: Some(EdgeRecord::first(None, &[], 1, &[])),
            ..Shown::default()
        };
        let joined = if field == 0 {
            held.joined(&other)
        } else {
            other.joined(&held)
        };
        match field {
            0 => joined.tags.unwrap(),
            _ => joined.original_tags.unwrap(),
        }
    }
    fn upgraded(&self, bindings: usize, line: i64, _after: &[String]) -> Self {
        folded(schema_21(self, bindings, line), bindings == 1).unwrap()
    }
    fn removes(&self, line: Option<i64>, shown: &String) -> bool {
        removable(self.at(line), shown)
    }
    fn makes(&self, line: Option<i64>, shown: &String) -> bool {
        TagRecord::makes(self, line, shown)
    }
}

#[derive(Debug, Clone, Copy)]
enum Step {
    // A pull writes the file as the server holds the item.
    Pull,
    // Another client adds or removes a line, which leaves the version as it is.
    Elsewhere(usize),
    // Another client changes the text, which moves the version.
    Text,
    // The server is restored to an earlier version line.
    Restore,
    // The person adds or takes out a line in the newest file and saves it.
    Save(usize),
    // A create is answered with an item whose record proves line 1 with the first line.
    Join,
    // The record is joined with one of an item that keeps none in its field (0) or in a copy's snapshot (1).
    JoinOneSided(usize),
    // A conflicted copy keeps the record at the file's line.
    Snapshot,
    // The record is replaced by the floor a binding with no record gives.
    Floor,
    // A rebind of a found file, or another path through `unproven`.
    Unprove,
    // The upgrade from schema 21 of an item with this many files.
    Upgrade(usize),
}

const STEPS: [Step; 15] = [
    Step::Pull,
    Step::Elsewhere(0),
    Step::Elsewhere(1),
    Step::Text,
    Step::Restore,
    Step::Save(0),
    Step::Save(1),
    Step::Join,
    Step::JoinOneSided(0),
    Step::JoinOneSided(1),
    Step::Snapshot,
    Step::Floor,
    Step::Unprove,
    Step::Upgrade(1),
    Step::Upgrade(2),
];

// The steps of restores, at a greater depth.
const RESTORES: [Step; 7] = [
    Step::Pull,
    Step::Elsewhere(0),
    Step::Elsewhere(1),
    Step::Text,
    Step::Restore,
    Step::Save(0),
    Step::Save(1),
];

#[derive(Clone, Debug)]
struct World<R: Record> {
    record: R,
    server: BTreeSet<R::Shown>,
    version: i64,
    file_line: i64,
    file: BTreeSet<R::Shown>,
    // Every content a file of the item held under each version line, any of which a buffer may still show.
    written: BTreeMap<i64, Vec<BTreeSet<R::Shown>>>,
    // What was written since the record last started with no history, which alone it can know was taken out
    // (folder-documents/upgraded-lines-proven); a removal is held to all of `written`.
    recorded: BTreeMap<i64, Vec<BTreeSet<R::Shown>>>,
    highest: i64,
    // Lines at or below this one the record may have stopped knowing every file of.
    forgotten: i64,
}

impl<R: Record> World<R> {
    fn new(shown: &[R::Shown; 2]) -> Self {
        let server = BTreeSet::from([shown[0].clone()]);
        World {
            record: R::first(None, 1, &[shown[0].clone()]),
            file: server.clone(),
            written: BTreeMap::from([(1, vec![server.clone()])]),
            recorded: BTreeMap::from([(1, vec![server.clone()])]),
            server,
            version: 1,
            file_line: 1,
            highest: 1,
            forgotten: 0,
        }
    }

    fn write(&mut self, line: i64, content: BTreeSet<R::Shown>) {
        self.written.entry(line).or_default().push(content.clone());
        self.recorded.entry(line).or_default().push(content);
    }

    fn step(&mut self, step: Step, shown: &[R::Shown; 2]) -> Result<(), String> {
        let listed = |set: &BTreeSet<R::Shown>| set.iter().cloned().collect::<Vec<_>>();
        match step {
            Step::Pull => {
                let fresh = self.version > self.highest;
                self.file_line = self.version;
                self.file = self.server.clone();
                self.record = self.record.written(self.version, &listed(&self.file));
                self.write(self.version, self.file.clone());
                self.highest = self.highest.max(self.version);
                if fresh {
                    return self.goes_through();
                }
                if self.file_line > self.forgotten {
                    return self.goes_through_where_every_file_agrees();
                }
            }
            Step::Elsewhere(at) => {
                if !self.server.remove(&shown[at]) {
                    self.server.insert(shown[at].clone());
                }
            }
            Step::Text => self.version += 1,
            Step::Restore => self.version = (self.version - 1).max(1),
            Step::Save(at) => {
                let line = Some(self.file_line);
                let mut buffer = self.file.clone();
                let one = &shown[at];
                let went = if buffer.remove(one) {
                    let goes = self.record.removes(line, one);
                    if goes {
                        self.server.remove(one);
                    }
                    goes
                } else {
                    buffer.insert(one.clone());
                    let goes = self.record.makes(line, one);
                    if goes {
                        self.server.insert(one.clone());
                    }
                    goes
                };
                self.write(self.file_line, buffer.clone());
                if went {
                    self.file = buffer;
                }
                self.record = self.record.saved(&listed(&self.file));
            }
            Step::Join => {
                let other = R::first(None, 1, &[shown[0].clone()]);
                self.record = self.record.joined(&other);
                // folder-documents/answered-record-joined: the other item's file is held to removals only.
                self.written
                    .entry(1)
                    .or_default()
                    .push(BTreeSet::from([shown[0].clone()]));
                self.forgotten = self.highest;
            }
            Step::JoinOneSided(field) => {
                self.record = self.record.joined_one_sided(field);
                // A file of the other item, which this record never saw, under its line.
                self.written
                    .entry(self.file_line)
                    .or_default()
                    .push(BTreeSet::new());
                self.forgotten = self.highest;
            }
            Step::Snapshot => {
                self.record = self.record.snapshot(Some(self.file_line));
                self.forgotten = self.highest;
            }
            Step::Floor => {
                self.record = R::first(Some(self.highest), self.highest, &listed(&self.file));
                self.recorded.clear();
                self.forgotten = self.highest;
            }
            Step::Unprove => {
                self.record = self.record.unproven();
                self.forgotten = self.highest;
            }
            Step::Upgrade(bindings) => {
                let line = self.file_line;
                self.record = self.record.upgraded(bindings, line, &listed(&self.file));
                // folder-documents/upgraded-lines-proven: a buffer read before the upgrade at or above the line it proves
                // does as it did under the release before; below it, removals are held to every file.
                self.written.retain(|written, _| *written < line);
                self.written.insert(line, vec![self.file.clone()]);
                self.recorded = BTreeMap::from([(line, vec![self.file.clone()])]);
                if bindings > 1 {
                    // The other file, which no record holds.
                    self.written.entry(line).or_default().push(BTreeSet::new());
                }
                self.highest = line;
                self.forgotten = line;
            }
        }
        Ok(())
    }

    // After a pull at a line above every line written before, the newest file's change goes through.
    fn goes_through(&self) -> Result<(), String> {
        let line = Some(self.file_line);
        for shown in self.file.iter() {
            if !self.record.removes(line, shown) {
                return Err(format!("a fresh editor cannot take out {shown:?}"));
            }
        }
        for shown in self
            .server
            .iter()
            .chain(self.written.values().flatten().flatten())
        {
            if !self.file.contains(shown) && !self.record.makes(line, shown) {
                return Err(format!("a fresh editor cannot add {shown:?}"));
            }
        }
        Ok(())
    }

    // folder-documents/restored-line-proven: after a pull at a line written before, a change goes through where every
    // file written under that line agrees with the newest.
    fn goes_through_where_every_file_agrees(&self) -> Result<(), String> {
        let line = self.file_line;
        let contents = self.written.get(&line).map_or(&[][..], Vec::as_slice);
        for shown in self.file.iter() {
            if contents.iter().all(|content| content.contains(shown))
                && !self.record.removes(Some(line), shown)
            {
                return Err(format!(
                    "a fresh editor at the restored line {line} cannot take out {shown:?}, which every file there showed"
                ));
            }
        }
        for shown in self.written.values().flatten().flatten() {
            if !self.file.contains(shown)
                && contents.iter().all(|content| !content.contains(shown))
                && !self.record.makes(Some(line), shown)
            {
                return Err(format!(
                    "a fresh editor at the restored line {line} cannot add {shown:?}, which no file there showed"
                ));
            }
        }
        Ok(())
    }

    // No buffer deletes or makes again a line some buffer at its version line lacked or showed.
    fn safe(&self, shown: &[R::Shown; 2]) -> Result<(), String> {
        for (line, contents) in &self.written {
            for one in shown {
                if self.server.contains(one)
                    && self.file.contains(one)
                    && self.record.removes(Some(*line), one)
                    && contents.iter().any(|content| !content.contains(one))
                {
                    return Err(format!(
                        "a buffer at {line} that never showed {one:?} deletes it"
                    ));
                }
                if !self.server.contains(one)
                    && !self.file.contains(one)
                    && self.record.makes(Some(*line), one)
                    && self.recorded.get(line).is_some_and(|contents| {
                        contents.iter().any(|content| content.contains(one))
                    })
                {
                    return Err(format!(
                        "a buffer at {line} that showed {one:?} before it was taken out makes it again"
                    ));
                }
            }
        }
        Ok(())
    }
}

fn explore<R: Record>(
    world: &World<R>,
    shown: &[R::Shown; 2],
    steps: &[Step],
    path: &mut Vec<Step>,
    depth: usize,
    count: &mut usize,
) {
    if depth == 0 {
        return;
    }
    for step in steps {
        let mut next = world.clone();
        path.push(*step);
        *count += 1;
        if let Err(fault) = next.step(*step, shown).and_then(|()| next.safe(shown)) {
            panic!("{fault} after {path:?}: {next:#?}");
        }
        explore(&next, shown, steps, path, depth - 1, count);
        path.pop();
    }
}

fn every_sequence<R: Record>(shown: [R::Shown; 2], steps: &[Step], depth: usize) -> usize {
    let mut count = 0;
    explore(
        &World::<R>::new(&shown),
        &shown,
        steps,
        &mut Vec::new(),
        depth,
        &mut count,
    );
    count
}

fn about(other: &str) -> Line {
    Line {
        edge_type: "about".into(),
        end: marfa_rules::catalog::End::From,
        other: other.into(),
    }
}

fn every_count(steps: usize, depth: u32) -> usize {
    (1..=depth).map(|depth| steps.pow(depth)).sum()
}

#[test]
fn no_sequence_of_five_steps_lets_an_edge_buffer_undo_what_it_never_showed() {
    let count = every_sequence::<EdgeRecord>([about("x"), about("y")], &STEPS, 5);
    assert_eq!(count, every_count(STEPS.len(), 5));
}

#[test]
fn no_sequence_of_five_steps_lets_a_tag_buffer_undo_what_it_never_showed() {
    every_sequence::<TagRecord>(["x".to_string(), "y".to_string()], &STEPS, 5);
}

#[test]
fn no_sequence_of_seven_restores_and_saves_locks_an_edge_out_or_lets_an_old_buffer_undo_one() {
    let count = every_sequence::<EdgeRecord>([about("x"), about("y")], &RESTORES, 7);
    assert_eq!(count, every_count(RESTORES.len(), 7));
}

#[test]
fn no_sequence_of_seven_restores_and_saves_locks_a_tag_out_or_lets_an_old_buffer_undo_one() {
    every_sequence::<TagRecord>(["x".to_string(), "y".to_string()], &RESTORES, 7);
}

// folder-documents/old-buffer-state: the state lines, judged as `push::own_changes` judges a save's state line.
#[derive(Clone, Debug)]
struct States {
    record: TagRecord,
    server: ItemState,
    version: i64,
    file_line: i64,
    file: ItemState,
    written: BTreeMap<i64, Vec<ItemState>>,
    recorded: BTreeMap<i64, Vec<ItemState>>,
    highest: i64,
    forgotten: i64,
}

fn other(state: ItemState) -> ItemState {
    match state {
        ItemState::Active => ItemState::Archived,
        _ => ItemState::Active,
    }
}

impl States {
    fn new() -> Self {
        States {
            record: TagRecord::first(None, 1, owned(&[], ItemState::Active)),
            server: ItemState::Active,
            version: 1,
            file_line: 1,
            file: ItemState::Active,
            written: BTreeMap::from([(1, vec![ItemState::Active])]),
            recorded: BTreeMap::from([(1, vec![ItemState::Active])]),
            highest: 1,
            forgotten: 0,
        }
    }

    fn sends(&self, line: i64, state: ItemState) -> bool {
        self.record
            .states_at(Some(line))
            .is_some_and(|states| !states.contains(&state))
    }

    fn write(&mut self, line: i64, state: ItemState) {
        self.written.entry(line).or_default().push(state);
        self.recorded.entry(line).or_default().push(state);
    }

    fn step(&mut self, step: Step) -> Result<(), String> {
        match step {
            Step::Pull => {
                let fresh = self.version > self.highest;
                self.file_line = self.version;
                self.file = self.server;
                self.record = self.record.written(self.version, owned(&[], self.server));
                self.write(self.version, self.server);
                self.highest = self.highest.max(self.version);
                let line = self.file_line;
                let unshown = self
                    .written
                    .get(&line)
                    .is_none_or(|states| !states.contains(&other(self.file)));
                if (fresh || (line > self.forgotten && unshown))
                    && !self.sends(line, other(self.file))
                {
                    return Err(format!(
                        "a fresh editor at {line} cannot move the item to {:?}",
                        other(self.file)
                    ));
                }
            }
            Step::Elsewhere(_) => self.server = other(self.server),
            Step::Text => self.version += 1,
            Step::Restore => self.version = (self.version - 1).max(1),
            Step::Save(_) => {
                let state = other(self.file);
                let went = state == self.server || self.sends(self.file_line, state);
                self.written.entry(self.file_line).or_default().push(state);
                if went {
                    self.server = state;
                    self.file = state;
                    self.recorded.entry(self.file_line).or_default().push(state);
                    self.record = self.record.saved(owned(&[], state));
                }
            }
            Step::Join => {
                let joined = Shown {
                    tags: Some(self.record.clone()),
                    ..Shown::default()
                }
                .joined(&Shown {
                    tags: Some(TagRecord::first(None, 1, owned(&[], ItemState::Archived))),
                    ..Shown::default()
                });
                self.record = joined.tags.unwrap();
                self.written.entry(1).or_default().push(ItemState::Archived);
                self.recorded
                    .entry(1)
                    .or_default()
                    .push(ItemState::Archived);
                self.forgotten = self.highest;
            }
            Step::JoinOneSided(field) => {
                self.record = Record::joined_one_sided(&self.record, field);
                self.written
                    .entry(self.file_line)
                    .or_default()
                    .push(other(self.file));
                self.recorded
                    .entry(self.file_line)
                    .or_default()
                    .push(other(self.file));
                self.forgotten = self.highest;
            }
            Step::Snapshot => {
                self.record = self.record.snapshot(Some(self.file_line));
                self.forgotten = self.highest;
            }
            Step::Floor => {
                self.record =
                    TagRecord::first(Some(self.highest), self.highest, owned(&[], self.file));
                self.forgotten = self.highest;
            }
            Step::Unprove => {
                self.record = self.record.unproven();
                self.forgotten = self.highest;
            }
            Step::Upgrade(bindings) => {
                let line = self.file_line;
                self.record = Record::upgraded(&self.record, bindings, line, &[]);
                self.written.retain(|written, _| *written < line);
                self.written.insert(line, vec![self.file]);
                self.recorded = BTreeMap::from([(line, vec![self.file])]);
                if bindings > 1 {
                    for states in [&mut self.written, &mut self.recorded] {
                        states.entry(line).or_default().push(other(self.file));
                    }
                }
                self.highest = line;
                self.forgotten = line;
            }
        }
        Ok(())
    }

    // No buffer moves the item back to a state some buffer at its version line showed, once the item left it there.
    fn safe(&self) -> Result<(), String> {
        if self.file != self.server {
            return Ok(());
        }
        let state = other(self.server);
        for (line, states) in &self.recorded {
            if states.contains(&state) && self.sends(*line, state) {
                return Err(format!(
                    "a buffer at {line} showing {state:?} moves the item back to it"
                ));
            }
        }
        Ok(())
    }
}

fn every_state_sequence(
    world: &States,
    steps: &[Step],
    path: &mut Vec<Step>,
    depth: usize,
    count: &mut usize,
) {
    if depth == 0 {
        return;
    }
    for step in steps {
        let mut next = world.clone();
        path.push(*step);
        *count += 1;
        if let Err(fault) = next.step(*step).and_then(|()| next.safe()) {
            panic!("{fault} after {path:?}: {next:#?}");
        }
        every_state_sequence(&next, steps, path, depth - 1, count);
        path.pop();
    }
}

#[test]
fn no_sequence_of_six_steps_lets_a_state_line_undo_a_state_change_at_its_version() {
    let mut count = 0;
    every_state_sequence(&States::new(), &STEPS, &mut Vec::new(), 6, &mut count);
    assert_eq!(count, every_count(STEPS.len(), 6));
}

#[test]
fn a_record_forgets_its_lowest_lines_past_its_bound_and_proves_none_of_them_again() {
    let x = about("x");
    let mut edges = EdgeRecord::first(None, &[], 1, std::slice::from_ref(&x));
    for line in 2..=200 {
        let after = if line % 2 == 0 {
            vec![]
        } else {
            vec![x.clone()]
        };
        edges = edges.written(line, &after);
    }
    let size = serde_json::to_string(&edges).unwrap().len();
    assert!(size < 4096, "{size} bytes");
    let restored = edges.written(198, std::slice::from_ref(&x));
    assert_eq!(
        restored.at(Some(198)).map(|moved| moved.added.clone()),
        Some(BTreeSet::from([x.clone()])),
        "a line the record still holds is judged against the files written under it"
    );
    let restored = edges.written(3, std::slice::from_ref(&x));
    assert_eq!(
        restored.at(Some(3)),
        None,
        "a line the record forgot proves nothing"
    );
    let untouched: Moved<Line> = Moved::default();
    assert_eq!(
        EdgeRecord::first(None, &[], 5, std::slice::from_ref(&x))
            .written(6, std::slice::from_ref(&x))
            .written(2, std::slice::from_ref(&x))
            .at(Some(2)),
        Some(&untouched),
        "a line no file was written under before proves itself"
    );
}
