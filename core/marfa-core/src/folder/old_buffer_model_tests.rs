//! Every short sequence of pulls, person's changes and editor saves over two or three notes: no note loses its text or its file to a buffer that names another note.

#![allow(
    clippy::needless_range_loop,
    reason = "the model keeps one list per note, all indexed by the note"
)]

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::old_buffer_tests::{World, X, Y, Z, copy_tree};
use super::registry::tests::{OwnRegistry, own_registry};
use super::test_support::{Unsynced, unsynced_fixtures};
use super::*;

type Check = std::result::Result<(), String>;

const TAGS: [&str; 3] = ["x", "y", "z"];
const WINDOW_KEPT: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Step {
    Move(usize),
    Reuse(usize),
    ReuseAt(usize, usize),
    Edit(usize),
    Leave(usize),
    Save {
        owner: usize,
        path: String,
        earlier: usize,
        atomic: bool,
        edited: bool,
    },
    Scan,
}

#[derive(Clone, Debug)]
struct Pending {
    owner: usize,
    text: String,
    body: String,
}

#[derive(Clone, Debug)]
struct Model {
    ids: Vec<&'static str>,
    at: Vec<Option<String>>,
    body: Vec<String>,
    edit: Vec<Option<String>>,
    snaps: Vec<Vec<(String, String)>>,
    held_by: Vec<Vec<String>>,
    ever: Vec<String>,
    window: Vec<Vec<String>>,
    pending: BTreeMap<String, Pending>,
    waiting: BTreeMap<String, String>,
    copies: Vec<String>,
    copy_at: Vec<(String, String)>,
    placed: Vec<Option<String>>,
    over_others: bool,
    may_leave: bool,
    left: Vec<bool>,
}

struct Run {
    world: World,
    model: Model,
}

fn ids(count: usize) -> Vec<&'static str> {
    [X, Y, Z][..count].to_vec()
}

impl Model {
    fn of(count: usize) -> Model {
        Model {
            ids: ids(count),
            at: vec![None; count],
            body: (0..count).map(|at| format!("{} 0", TAGS[at])).collect(),
            edit: vec![None; count],
            snaps: vec![Vec::new(); count],
            held_by: vec![Vec::new(); count],
            ever: Vec::new(),
            window: vec![Vec::new(); count],
            pending: BTreeMap::new(),
            waiting: BTreeMap::new(),
            copies: Vec::new(),
            copy_at: Vec::new(),
            placed: vec![None; count],
            over_others: false,
            may_leave: false,
            left: vec![false; count],
        }
    }
}

impl Run {
    fn bound(&self) -> BTreeMap<String, String> {
        state::every_bound(&self.world.folder.core.conn().unwrap())
            .unwrap()
            .into_iter()
            .map(|bound| (bound.item_id, bound.path))
            .collect()
    }

    fn refresh(&mut self) {
        let bound = self.bound();
        for at in 0..self.model.ids.len() {
            let path = bound.get(self.model.ids[at]).cloned();
            self.model.at[at] = path.clone();
            let Some(path) = path else { continue };
            if !self.model.held_by[at].contains(&path) {
                self.model.held_by[at].push(path.clone());
            }
            if !self.model.ever.contains(&path) {
                self.model.ever.push(path.clone());
            }
            if let Some(text) = self.world.read(&path)
                && text.contains(&format!("marfa_id: {}", self.model.ids[at]))
                && text.contains(&self.model.body[at])
                && self.model.snaps[at].last().map(|(last, _)| last) != Some(&text)
            {
                let body = self.model.body[at].clone();
                self.model.snaps[at].push((text, body));
            }
        }
        self.model.copy_at = bound
            .iter()
            .filter(|(id, _)| !self.model.ids.contains(&id.as_str()))
            .filter_map(|(id, path)| {
                let item = self.world.folder.core.get(id).ok()??;
                Some((
                    path.clone(),
                    item.properties.get("body")?.as_str()?.to_string(),
                ))
            })
            .collect();
        for (name, _) in self.world.files() {
            if !self.model.ever.contains(&name) {
                self.model.ever.push(name);
            }
        }
    }

    fn fresh(&self, prefix: &str) -> String {
        (1..)
            .map(|n| format!("{prefix}{n}.md"))
            .find(|name| !self.model.ever.contains(name) && self.world.read(name).is_none())
            .unwrap()
    }

    fn steps(&self) -> Vec<Step> {
        let model = &self.model;
        let mut steps = vec![Step::Scan];
        for owner in 0..model.ids.len() {
            let Some(own) = &model.at[owner] else {
                continue;
            };
            let free = |path: &str| !model.pending.contains_key(path);
            steps.push(Step::Move(owner));
            if self.reuse_target(owner).is_some() {
                steps.push(Step::Reuse(owner));
            }
            if owner == 0 && free(own) {
                steps.push(Step::Edit(owner));
            }
            // A note with an unsent write stays where it is until the write is sent.
            if owner == 0
                && model.may_leave
                && model.edit[owner].is_none()
                && model.pending.is_empty()
                && self
                    .world
                    .folder
                    .core
                    .queue()
                    .unwrap()
                    .iter()
                    .all(|write| write.item_id.as_deref() != Some(model.ids[owner]))
            {
                steps.push(Step::Leave(owner));
            }
        }
        for owner in 0..model.ids.len() {
            if model.pending.values().any(|pending| pending.owner == owner) {
                continue;
            }
            let snaps = &model.snaps[owner];
            let earlier: Vec<usize> =
                if snaps.len() < 2 && !(model.left[owner] && !snaps.is_empty()) {
                    Vec::new()
                } else {
                    vec![0]
                };
            for path in &model.held_by[owner] {
                if model.at[owner].as_ref() == Some(path)
                    || model.pending.contains_key(path)
                    || model.copy_at.iter().any(|(held, _)| held == path)
                    || (model.over_others || model.left[owner])
                        && !(0..model.ids.len()).any(|other| {
                            other != owner
                                && (model.at[other].as_ref() == Some(path)
                                    || model.placed[other].as_ref() == Some(path))
                        })
                {
                    continue;
                }
                for &earlier in &earlier {
                    for atomic in [false, true] {
                        for edited in [false, true] {
                            if edited
                                && (owner != 0 || model.left[owner] || model.edit[owner].is_some())
                            {
                                continue;
                            }
                            steps.push(Step::Save {
                                owner,
                                path: path.clone(),
                                earlier,
                                atomic,
                                edited,
                            });
                        }
                    }
                }
            }
        }
        steps
    }

    fn reuse_target(&self, owner: usize) -> Option<String> {
        let model = &self.model;
        model
            .ever
            .iter()
            .find(|path| {
                model.at[owner].as_ref() != Some(*path)
                    && self.world.read(path).is_none()
                    && !model.pending.contains_key(*path)
            })
            .cloned()
    }

    /// The path the first note's file was moved from the `left`th time, which `owner` is free to take.
    fn left_by(&self, left: usize, owner: usize) -> String {
        let path = self.model.ever[left].clone();
        assert!(
            self.world.read(&path).is_none() && self.model.at[owner].as_ref() != Some(&path),
            "{path} is not free"
        );
        path
    }

    fn scan(&mut self) -> Check {
        let report = self
            .world
            .folder
            .scan()
            .map_err(|error| error.to_string())?;
        let model = &mut self.model;
        let mut created = 0;
        for (path, pending) in std::mem::take(&mut model.pending) {
            let owner = pending.owner;
            let inside = model.window[owner].contains(&path);
            let held = model.waiting.get(&path) == Some(&pending.text);
            if !held {
                model.waiting.remove(&path);
            }
            if held {
            } else if model.left[owner] {
                created += 1;
                model.copies.push(pending.body);
            } else if inside && model.edit[owner].is_none() {
                model.body[owner] = pending.body;
            } else if inside {
                model.waiting.insert(path, pending.text);
            } else {
                created += 1;
                model.copies.push(pending.body);
            }
        }
        for owner in 0..model.ids.len() {
            if let Some(edit) = model.edit[owner].take() {
                model.body[owner] = edit;
                model.window[owner].clear();
            }
        }
        self.refresh();
        if report.created != created {
            return Err(format!(
                "created {} where {created} were due: {report:?}\n{:?}",
                report.created, self.model
            ));
        }
        if report.missing != 0 || report.deleted != 0 || !report.trashed.is_empty() {
            return Err(format!("something counted missing or deleted: {report:?}"));
        }
        self.check_kept()
    }

    fn check_kept(&self) -> Check {
        let model = &self.model;
        for at in 0..model.ids.len() {
            let held = self.world.folder.core.get(model.ids[at]).unwrap().unwrap();
            let body = held.properties.get("body").and_then(Value::as_str).unwrap();
            if body != model.body[at] {
                return Err(format!(
                    "{} holds {body:?} where {:?} is due",
                    TAGS[at], model.body[at]
                ));
            }
            let due = if model.left[at] {
                ItemState::Archived
            } else {
                ItemState::Active
            };
            if held.state != due {
                return Err(format!("{} is {:?}", TAGS[at], held.state));
            }
        }
        if self.world.deletes() != 0 {
            return Err("a delete is queued".into());
        }
        let journal = state::journaled(&self.world.folder.core.conn().unwrap()).unwrap();
        if !journal.is_empty() {
            return Err(format!("something is journaled missing: {journal:?}"));
        }
        let mut made: Vec<String> = model.copy_at.iter().map(|(_, body)| body.clone()).collect();
        let mut due = model.copies.clone();
        made.sort();
        due.sort();
        if made != due {
            return Err(format!("copies hold {made:?} where {due:?} are due"));
        }
        Ok(())
    }

    fn pull(&mut self) -> Check {
        let before = self.model.at.clone();
        self.world
            .folder
            .pull()
            .map_err(|error| error.to_string())?;
        self.refresh();
        for at in 0..self.model.ids.len() {
            if let (Some(old), Some(new)) = (&before[at], &self.model.at[at])
                && old != new
            {
                let window = &mut self.model.window[at];
                window.retain(|path| path != old);
                window.push(old.clone());
                window.drain(..window.len().saturating_sub(WINDOW_KEPT));
            }
        }
        self.check_kept()
    }

    fn settled(&mut self) -> Check {
        self.scan()?;
        self.pull()?;
        self.scan()?;
        for at in 0..self.model.ids.len() {
            if self.model.left[at] {
                if let Some(path) = &self.model.at[at] {
                    return Err(format!("{} left and holds {path}", TAGS[at]));
                }
                continue;
            }
            let path = self.model.at[at]
                .clone()
                .ok_or_else(|| format!("{} has no file after a settle", TAGS[at]))?;
            let text = self.world.read(&path).unwrap_or_default();
            if !text.contains(&format!("marfa_id: {}", self.model.ids[at]))
                || !text.contains(&self.model.body[at])
            {
                return Err(format!(
                    "{}'s file {path} reads {text:?} where {:?} is due",
                    TAGS[at], self.model.body[at]
                ));
            }
        }
        Ok(())
    }

    fn edit(&mut self, owner: usize) {
        let path = self.model.at[owner].clone().unwrap();
        let mark = if self.model.body[owner].ends_with("edit a") {
            "b"
        } else {
            "a"
        };
        let edited = format!("{} edit {mark}", TAGS[owner]);
        let text = self
            .world
            .read(&path)
            .unwrap()
            .replace(&self.model.body[owner], &edited);
        std::fs::write(self.world.path(&path), text).unwrap();
        self.model.edit[owner] = Some(edited);
    }

    fn apply(&mut self, step: &Step) -> Check {
        match step {
            Step::Move(owner) | Step::Reuse(owner) | Step::ReuseAt(owner, _) => {
                let target = match step {
                    Step::Move(_) => self.fresh("m"),
                    Step::ReuseAt(_, left) => self.left_by(*left, *owner),
                    _ => self.reuse_target(*owner).unwrap(),
                };
                self.world.serve(self.model.ids[*owner], &target);
                self.model.placed[*owner] = Some(target);
                self.scan()?;
                self.pull()
            }
            Step::Edit(owner) => {
                self.edit(*owner);
                self.scan()
            }
            Step::Leave(owner) => {
                self.world.serve_state(self.model.ids[*owner], "archived");
                self.model.left[*owner] = true;
                self.scan()?;
                self.pull()
            }
            Step::Save {
                owner,
                path,
                earlier,
                atomic,
                edited,
            } => {
                if *edited {
                    self.edit(*owner);
                }
                let (text, body) = self.model.snaps[*owner][*earlier].clone();
                self.world.save(path, &text, *atomic);
                for other in 0..self.model.ids.len() {
                    if self.model.at[other].as_ref() == Some(path) {
                        self.model.edit[other] = None;
                    }
                }
                self.model.pending.insert(
                    path.clone(),
                    Pending {
                        owner: *owner,
                        text,
                        body,
                    },
                );
                self.scan()
            }
            Step::Scan => self.scan(),
        }
    }

    fn fingerprint(&self) -> String {
        let model = &self.model;
        let files: Vec<(String, String)> = self
            .world
            .files()
            .into_iter()
            .map(|(name, _)| {
                let text = self.world.read(&name).unwrap_or_default();
                (name, text)
            })
            .collect();
        format!(
            "{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{:?}|{files:?}",
            model.left,
            model.at,
            model.placed,
            model.body,
            model.edit,
            model.window,
            model
                .pending
                .iter()
                .map(|(path, pending)| (path, pending.owner, &pending.text))
                .collect::<Vec<_>>(),
            model.waiting,
            model.copies,
            model.held_by,
        )
    }
}

struct Node {
    dir: tempfile::TempDir,
    edge_version: i64,
    model: Model,
    steps: Vec<Step>,
}

impl Node {
    fn after(&self, step: &Step) -> std::result::Result<(Run, String), String> {
        let mut run = Run {
            world: World::copied(self.dir.path(), self.edge_version),
            model: self.model.clone(),
        };
        run.apply(step)?;
        let fingerprint = run.fingerprint();
        Ok((run, fingerprint))
    }
}

impl Run {
    /// A node of the state, copied before the notes are settled to check that they all have their files.
    fn into_node(mut self) -> std::result::Result<Node, String> {
        let steps = self.steps();
        let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        copy_tree(self.world.dir.path(), dir.path());
        let (model, edge_version) = (self.model.clone(), self.world.edge_version);
        self.settled()?;
        Ok(Node {
            dir,
            edge_version,
            model,
            steps,
        })
    }
}

struct Explored {
    visited: Mutex<HashMap<String, usize>>,
    sequences: AtomicUsize,
    states: AtomicUsize,
}

impl Explored {
    fn below(&self, node: &Node, trail: &[Step], remaining: usize) {
        if remaining == 0 {
            return;
        }
        for step in &node.steps {
            let mut trail = trail.to_vec();
            trail.push(step.clone());
            self.sequences.fetch_add(1, Ordering::Relaxed);
            let (run, fingerprint) = match node.after(step) {
                Ok(found) => found,
                Err(why) => panic!("{why}\nafter {trail:?}"),
            };
            {
                let mut visited = self.visited.lock().unwrap();
                match visited.get(&fingerprint) {
                    Some(&seen) if seen >= remaining - 1 => continue,
                    _ => {
                        if visited.insert(fingerprint, remaining - 1).is_none() {
                            self.states.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
            }
            let child = match run.into_node() {
                Ok(child) => child,
                Err(why) => panic!("{why}\nafter {trail:?} and a settle"),
            };
            self.below(&child, &trail, remaining - 1);
        }
    }
}

/// A registry of the thread's own, so a world on another thread is no folder on this computer that a pull leaves a note to.
fn alone() -> (Unsynced, OwnRegistry) {
    (unsynced_fixtures(), own_registry().1)
}

fn first_node(count: usize, prefix: &[Step], may_leave: bool) -> std::result::Result<Node, String> {
    let notes = [
        (X, "Other.md", "x 0"),
        (Y, "Y.md", "y 0"),
        (Z, "Z.md", "z 0"),
    ];
    let World {
        dir,
        folder,
        edge_version,
    } = World::under(
        serde_json::json!({ "query": { "state": ["active"] } }),
        &notes[..count],
    );
    drop(folder);
    let mut run = Run {
        world: World::copied(dir.path(), edge_version),
        model: Model::of(count),
    };
    run.model.over_others = !prefix.is_empty();
    run.model.may_leave = may_leave;
    run.refresh();
    for step in prefix {
        run.apply(step)
            .map_err(|why| format!("{why}\nafter {step:?} of {prefix:?}"))?;
    }
    run.into_node()
        .map_err(|why| format!("{why}\nafter {prefix:?} and a settle"))
}

fn explore(count: usize, depth: usize, prefix: &[Step], may_leave: bool) -> (usize, usize) {
    let first = {
        let _alone = alone();
        first_node(count, prefix, may_leave).unwrap_or_else(|why| panic!("{why}"))
    };
    let explored = Explored {
        visited: Mutex::new(HashMap::new()),
        sequences: AtomicUsize::new(0),
        states: AtomicUsize::new(0),
    };
    let next = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism()
        .map_or(1, std::num::NonZero::get)
        .min(6);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                let _alone = alone();
                loop {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    let Some(step) = first.steps.get(at) else {
                        break;
                    };
                    let from = [prefix, std::slice::from_ref(step)].concat();
                    explored.sequences.fetch_add(1, Ordering::Relaxed);
                    let (run, fingerprint) = match first.after(step) {
                        Ok(found) => found,
                        Err(why) => panic!("{why}\nafter {from:?}"),
                    };
                    explored
                        .visited
                        .lock()
                        .unwrap()
                        .insert(fingerprint, depth - 1);
                    explored.states.fetch_add(1, Ordering::Relaxed);
                    let child = match run.into_node() {
                        Ok(child) => child,
                        Err(why) => panic!("{why}\nafter {from:?} and a settle"),
                    };
                    explored.below(&child, &from, depth - 1);
                }
            });
        }
    });
    (
        explored.sequences.load(Ordering::Relaxed),
        explored.states.load(Ordering::Relaxed),
    )
}

fn explore_and_report(count: usize, depth: usize, prefix: &[Step], what: &str) -> (usize, usize) {
    explore_and_report_leaving(count, depth, prefix, false, what)
}

fn explore_and_report_leaving(
    count: usize,
    depth: usize,
    prefix: &[Step],
    may_leave: bool,
    what: &str,
) -> (usize, usize) {
    let started = std::time::Instant::now();
    let (sequences, states) = explore(count, depth, prefix, may_leave);
    eprintln!(
        "{what}: {count} notes, {prefix:?} then up to {depth} steps: {sequences} sequences, {states} distinct states, {:?}",
        started.elapsed()
    );
    (sequences, states)
}

#[test]
fn every_short_sequence_over_two_notes_keeps_each_notes_text_and_file() {
    explore_and_report(2, 4, &[], "from the start");
}

#[test]
fn every_short_sequence_over_three_notes_keeps_each_notes_text_and_file() {
    explore_and_report(3, 3, &[], "from the start");
}

/// The first note was edited, then moved `moved` times by pulls, and the second note took one of the paths it left: the oldest or the latest, then one step more (two where it was moved twice or nine times), with an old buffer saved only where another note's file is.
#[test]
fn every_short_sequence_after_a_note_moved_up_to_nine_times_keeps_each_notes_text_and_file() {
    let (mut sequences, mut states) = (0, 0);
    for moved in 0..=WINDOW_KEPT + 1 {
        for latest in [false, true] {
            if moved <= 1 && latest {
                continue;
            }
            let mut prefix = vec![Step::Edit(0)];
            prefix.extend((0..moved).map(|_| Step::Move(0)));
            if moved > 0 {
                let left = if latest && moved > 1 { moved } else { 0 };
                prefix.push(Step::ReuseAt(1, left));
            }
            let (more, distinct) = explore_and_report(
                2,
                if latest || ![2, WINDOW_KEPT + 1].contains(&moved) {
                    1
                } else {
                    2
                },
                &prefix,
                &format!(
                    "moved {moved} times, taken at the {}",
                    if latest { "latest" } else { "oldest" }
                ),
            );
            sequences += more;
            states += distinct;
        }
    }
    eprintln!("moved up to nine times: {sequences} sequences, {states} distinct states");
}

/// Reaches a save, an edit and a second save after a move and a reuse, which is where a second held save meets a note that waits for its file.
#[test]
fn every_sequence_of_three_steps_after_a_move_and_a_reuse_keeps_each_notes_text_and_file() {
    let prefix = [Step::Edit(0), Step::Move(0), Step::ReuseAt(1, 0)];
    explore_and_report(2, 3, &prefix, "moved once, taken at the oldest");
}

/// The first note may also leave the folder, as another client changes it; an old buffer of it saved over another note's file is then a copy.
#[test]
fn every_sequence_of_three_steps_where_a_note_may_leave_keeps_each_notes_text_and_file() {
    let prefix = [Step::Move(0), Step::ReuseAt(1, 0)];
    explore_and_report_leaving(
        2,
        3,
        &prefix,
        true,
        "moved once, taken at the oldest, may leave",
    );
}

/// The sequence that once failed, replayed while another thread's world holds a file of the second note bound to nothing: that world is not a folder on this one's computer.
#[test]
fn the_sequence_after_a_move_and_a_reuse_keeps_each_notes_file_beside_another_threads_world() {
    let trail = [
        Step::Edit(0),
        Step::Move(0),
        Step::ReuseAt(1, 0),
        Step::Move(0),
        Step::Move(0),
        Step::Save {
            owner: 0,
            path: "Other.md".into(),
            earlier: 0,
            atomic: false,
            edited: true,
        },
    ];
    let (prefix, steps) = trail.split_at(3);
    let replay = || -> Check {
        let mut node = first_node(2, prefix, false)?;
        for step in steps {
            assert!(node.steps.contains(step), "{step:?} is not offered");
            node = node.after(step)?.0.into_node()?;
        }
        Ok(())
    };
    let (made, other_made) = std::sync::mpsc::channel::<()>();
    let (done, replay_done) = std::sync::mpsc::channel::<()>();
    std::thread::scope(|scope| {
        scope.spawn(move || {
            let _alone = alone();
            let other = World::of(&[(Y, "Y.md", "y 0")]);
            std::fs::write(other.path("Stray.md"), other.read("Y.md").unwrap()).unwrap();
            // Witness: a world on this thread leaves the second note's file to the other.
            let shared = replay().unwrap_err();
            assert!(shared.contains("y has no file"), "{shared}");
            made.send(()).unwrap();
            let _ = replay_done.recv();
        });
        let replayed = scope
            .spawn(move || {
                other_made.recv().unwrap();
                let _alone = alone();
                let replayed = replay();
                drop(done);
                replayed
            })
            .join()
            .unwrap();
        replayed.unwrap();
    });
}
