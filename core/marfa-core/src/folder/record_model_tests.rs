//! Every sequence of up to six steps over two lines, judged against every file content written under each version line.

use std::collections::{BTreeMap, BTreeSet};

use super::{EdgeRecord, Shown, TagRecord, makeable, removable};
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
    fn removes(&self, line: Option<i64>, shown: &Self::Shown) -> bool;
    fn makes(&self, line: Option<i64>, shown: &Self::Shown) -> bool;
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
    fn removes(&self, line: Option<i64>, shown: &Line) -> bool {
        removable(self.at(line), shown)
    }
    fn makes(&self, line: Option<i64>, shown: &Line) -> bool {
        makeable(self.at(line), self.dropped(), shown)
    }
}

fn own(tags: &[String]) -> Own {
    let mut tags = tags.to_vec();
    tags.sort();
    Own {
        r#type: "core.note".into(),
        tier: None,
        tags,
        state: ItemState::Active,
        occurred_at: String::new(),
    }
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
        self.agreeing(own(after))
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
    // A conflicted copy keeps the record at the file's line.
    Snapshot,
    // The record is replaced by the floor a binding with no record gives.
    Floor,
    // Two bindings at an upgrade.
    Unprove,
}

const STEPS: [Step; 11] = [
    Step::Pull,
    Step::Elsewhere(0),
    Step::Elsewhere(1),
    Step::Text,
    Step::Restore,
    Step::Save(0),
    Step::Save(1),
    Step::Join,
    Step::Snapshot,
    Step::Floor,
    Step::Unprove,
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
            }
            Step::Snapshot => self.record = self.record.snapshot(Some(self.file_line)),
            Step::Floor => {
                self.record = R::first(Some(self.highest), self.highest, &listed(&self.file));
                self.recorded.clear();
            }
            Step::Unprove => self.record = self.record.unproven(),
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

fn every_sequence<R: Record>(shown: [R::Shown; 2], steps: &[Step]) -> usize {
    let mut count = 0;
    explore(
        &World::<R>::new(&shown),
        &shown,
        steps,
        &mut Vec::new(),
        6,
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

#[test]
fn no_sequence_of_six_steps_lets_an_edge_buffer_undo_what_it_never_showed() {
    let count = every_sequence::<EdgeRecord>([about("x"), about("y")], &STEPS);
    assert_eq!(
        count,
        (1..=6).map(|depth| STEPS.len().pow(depth)).sum::<usize>()
    );
}

#[test]
fn no_sequence_of_six_steps_lets_a_tag_buffer_undo_what_it_never_showed() {
    let steps: Vec<Step> = STEPS
        .into_iter()
        .filter(|step| !matches!(step, Step::Save(_)))
        .collect();
    every_sequence::<TagRecord>(["x".to_string(), "y".to_string()], &steps);
}
