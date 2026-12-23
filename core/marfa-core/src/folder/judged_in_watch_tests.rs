use std::os::unix::fs::PermissionsExt;

use super::test_support::watched_notes;
use super::*;
use crate::scripted::{Answer, Scripted, certified, json, refusal};

const TICKS: usize = 60;

pub(super) struct Held {
    _dir: super::test_support::ScannedDir,
    pub(super) folder: Folder,
    server: Scripted,
    pub(super) passes: watch::Passes,
    ids: Vec<String>,
}

impl Held {
    fn path(&self, name: &str) -> std::path::PathBuf {
        self.folder.root().join(name)
    }

    fn history(&self, at: usize, answer: Answer) {
        let id = &self.ids[at];
        self.server
            .on(&format!("/items/{id}/versions"), vec![answer]);
    }

    pub(super) fn waiting(&self, name: &str) -> bool {
        waiting_to_be_judged(&self.folder, name)
    }

    pub(super) fn ticks(&mut self) -> usize {
        (0..TICKS)
            .filter(|_| self.passes.tick(&self.folder).unwrap())
            .count()
    }

    fn unreadable(&self, name: &str) {
        std::fs::set_permissions(self.path(name), std::fs::Permissions::from_mode(0o000)).unwrap();
    }
}

fn bound(folder: &Folder, path: &str) -> state::Bound {
    state::bound_at(&folder.core.conn().unwrap(), path)
        .unwrap()
        .unwrap()
}

fn waiting_to_be_judged(folder: &Folder, path: &str) -> bool {
    bound(folder, path).unproven()
}

fn no_history() -> Answer {
    certified(json(200, r#"{"data":[],"next_cursor":null}"#))
}

pub(super) fn server_fault() -> Answer {
    refusal(500, "internal")
}

pub(super) fn server_unavailable() -> Answer {
    refusal(503, "unavailable")
}

/// Files whose edit the server refused as `ancestor_unavailable`, held to be judged, while the server's history answers `history`.
pub(super) fn held_while(names: &[&str], history: fn() -> Answer) -> Held {
    let (dir, folder, server, mut passes) = watched_notes(names);
    let ids: Vec<String> = names
        .iter()
        .map(|name| bound(&folder, name).item_id)
        .collect();
    for (name, id) in names.iter().zip(&ids) {
        server.on(
            &format!("/items/{id}"),
            vec![certified(refusal(409, "ancestor_unavailable"))],
        );
        server.on(&format!("/items/{id}/versions"), vec![history()]);
        let path = folder.root().join(name);
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, format!("{text}their own edit\n")).unwrap();
    }
    passes.run(&folder, false).unwrap();
    assert!(
        server
            .paths()
            .iter()
            .any(|path| path.ends_with("/versions")),
        "the witness: judging asked for a history",
    );
    for name in names {
        assert!(
            waiting_to_be_judged(&folder, name),
            "the witness: {name} is held to be judged, {:?}",
            bound(&folder, name).held
        );
    }
    Held {
        _dir: dir,
        folder,
        server,
        passes,
        ids,
    }
}

fn history_dropped() -> Answer {
    Answer::Dropped
}

#[test]
fn a_watch_judges_a_held_file_once_the_history_it_could_not_read_comes_back() {
    let mut held = held_while(&["A.md"], history_dropped);
    assert!(
        held.passes.failing(),
        "the witness: judging cut by an unreachable server is a failing pass"
    );
    for _ in 0..3 {
        held.passes.tick(&held.folder).unwrap();
    }
    assert!(
        held.waiting("A.md"),
        "the witness: the file stays held while the history is out"
    );

    held.history(0, no_history());
    let judged = (0..TICKS).any(|_| {
        held.passes.tick(&held.folder).unwrap();
        !held.waiting("A.md")
    });
    assert!(
        judged,
        "the held file was not judged: {:?}",
        bound(&held.folder, "A.md").held
    );
}

#[test]
fn a_server_briefly_unavailable_while_judging_cuts_judging_and_is_retried() {
    let mut held = held_while(&["A.md", "B.md"], server_unavailable);
    assert!(
        held.passes.failing(),
        "a 503 beyond one file is a failing pass"
    );
    held.history(0, no_history());
    held.history(1, no_history());
    let judged = (0..TICKS).any(|_| {
        held.passes.tick(&held.folder).unwrap();
        !held.waiting("A.md") && !held.waiting("B.md")
    });
    assert!(
        judged,
        "the files were not judged once the server answered: {:?}",
        bound(&held.folder, "A.md").held
    );
}

#[test]
fn a_watch_with_nothing_held_to_judge_runs_no_pass() {
    let mut held = held_while(&["A.md"], history_dropped);
    held.history(0, no_history());
    let judged = (0..TICKS).any(|_| {
        held.passes.tick(&held.folder).unwrap();
        !held.waiting("A.md")
    });
    assert!(judged, "the witness: the file was judged");
    // A tick that settles what the judging sent may still pass; the rest must not.
    held.ticks();
    assert_eq!(held.ticks(), 0, "passes ran with nothing held");
}

#[test]
fn a_file_judging_cannot_read_is_looked_at_and_left_held_without_a_pass_of_its_own() {
    let mut held = held_while(&["A.md"], server_fault);
    held.history(0, no_history());
    held.unreadable("A.md");
    held.passes.run(&held.folder, false).unwrap();
    assert!(held.waiting("A.md"), "the witness: the file stays held");
    assert!(
        !held.passes.failing(),
        "a file judging could not read is not a failing pass"
    );
    assert_eq!(held.ticks(), 0, "passes ran for a file already looked at");
}

#[test]
fn a_file_the_server_failed_to_give_the_history_of_is_looked_at_and_left_held() {
    let mut held = held_while(&["A.md"], server_fault);
    held.passes.run(&held.folder, false).unwrap();
    assert!(held.waiting("A.md"), "the witness: the file stays held");
    assert!(
        !held.passes.failing(),
        "a server fault on one item is not a failing pass"
    );
    assert_eq!(held.ticks(), 0, "passes ran for a file already looked at");
}

#[test]
fn a_file_judging_cannot_read_does_not_hold_back_the_files_after_it() {
    for (bad, good) in [("A.md", "B.md"), ("B.md", "A.md")] {
        let mut held = held_while(&["A.md", "B.md"], server_fault);
        let at = usize::from(good == "B.md");
        held.history(at, no_history());
        held.unreadable(bad);
        held.passes.run(&held.folder, false).unwrap();
        assert!(held.waiting(bad), "the witness: {bad} stays held");
        assert!(
            !held.waiting(good),
            "{good} was not judged after {bad}: {:?}",
            bound(&held.folder, good).held
        );
    }
}

#[test]
fn a_file_the_server_gives_no_history_of_does_not_hold_back_the_files_after_it() {
    for (bad, good) in [("A.md", "B.md"), ("B.md", "A.md")] {
        let mut held = held_while(&["A.md", "B.md"], server_fault);
        let at = usize::from(good == "B.md");
        held.history(at, no_history());
        held.passes.run(&held.folder, false).unwrap();
        assert!(held.waiting(bad), "the witness: {bad} stays held");
        assert!(
            !held.waiting(good),
            "{good} was not judged after {bad}: {:?}",
            bound(&held.folder, good).held
        );
    }
}

#[test]
fn a_file_is_held_again_when_its_hold_changes_after_judging_looked_at_it() {
    let held = held_while(&["A.md", "B.md"], server_fault);
    let mut judging = judge::Judging::default();
    held.folder
        .judge_held(true, &mut Vec::new(), &mut judging)
        .unwrap();
    assert!(
        held.folder.held_again(&judging).unwrap().is_empty(),
        "files judging looked at and left as they were are not held again"
    );

    // What a second refusal of an edit leaves: the hold with another write beneath it.
    let mut refused = bound(&held.folder, "A.md");
    refused.writes.queued.push(state::Queued {
        id: "another".into(),
        save: refused.writes.save,
        line: None,
        default: false,
    });
    state::bind(&held.folder.core.conn().unwrap(), &refused).unwrap();
    let again = held.folder.held_again(&judging).unwrap();
    assert_eq!(again.into_iter().collect::<Vec<_>>(), ["A.md"]);
}

#[test]
fn a_watch_reads_and_writes_no_file_until_it_has_read_its_own_write_back() {
    use super::test_support::{changed_elsewhere, queued_kinds, read};
    use crate::hydrate_refill_tests::receipt;
    let (dir, folder, server, mut passes) = watched_notes(&["A.md", "B.md"]);
    let id = bound(&folder, "A.md").item_id;
    changed_elsewhere(&folder, &id, "from elsewhere");
    let version = folder.core.get(&id).unwrap().unwrap().version;
    receipt(&folder.core, &id, version + 1, false, false);
    folder
        .core
        .conn()
        .unwrap()
        .execute(
            "INSERT INTO read_backs (subject, id) VALUES ('item', ?1)",
            [&id],
        )
        .unwrap();
    let edited = read(dir.path(), "B.md").unwrap() + "an edit\n";
    std::fs::write(folder.root().join("B.md"), &edited).unwrap();
    let before = read(dir.path(), "A.md");

    server.on(&format!("/items/{id}"), vec![server_unavailable()]);
    passes.run(&folder, false).unwrap();
    assert!(passes.failing(), "the witness: the read is still owed");
    assert_eq!(read(dir.path(), "A.md"), before);
    assert_eq!(queued_kinds(&folder, WriteKind::UpdateItem), 0);

    // As the stream brings its event.
    changed_elsewhere(&folder, &id, "from elsewhere, and read back");
    passes.run(&folder, false).unwrap();
    assert_ne!(read(dir.path(), "A.md"), before);
    assert_eq!(queued_kinds(&folder, WriteKind::UpdateItem), 1);
}
