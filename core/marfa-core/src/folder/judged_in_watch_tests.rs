use super::test_support::watched_notes;
use super::*;
use crate::scripted::{Scripted, certified, json, refusal};

const TICKS: usize = 60;

fn bound(folder: &Folder, path: &str) -> state::Bound {
    state::bound_at(&folder.core.conn().unwrap(), path)
        .unwrap()
        .unwrap()
}

fn waiting_to_be_judged(folder: &Folder, path: &str) -> bool {
    bound(folder, path)
        .held
        .is_some_and(|held| held.starts_with(state::JUDGING) || held.starts_with(state::UNPROVEN))
}

fn history(server: &Scripted, id: &str, answer: crate::scripted::Answer) {
    server.on(&format!("/items/{id}/versions"), vec![answer]);
}

fn no_history() -> crate::scripted::Answer {
    certified(json(200, r#"{"data":[],"next_cursor":null}"#))
}

/// A file whose edit the server refused as `ancestor_unavailable`, held to be judged, while the server's history is out.
fn held_while_history_is_out() -> (
    super::test_support::ScannedDir,
    Folder,
    Scripted,
    watch::Passes,
    String,
) {
    let (dir, folder, server, mut passes) = watched_notes(&["A.md"]);
    let id = bound(&folder, "A.md").item_id;
    server.on(
        &format!("/items/{id}"),
        vec![certified(refusal(409, "ancestor_unavailable"))],
    );
    history(&server, &id, refusal(503, "unavailable"));
    let path = dir.path().join("A.md");
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, format!("{text}their own edit\n")).unwrap();
    passes.run(&folder, false).unwrap();
    assert!(
        server
            .paths()
            .iter()
            .any(|path| path.ends_with(&format!("/items/{id}/versions"))),
        "the witness: judging asked for the history",
    );
    assert!(
        waiting_to_be_judged(&folder, "A.md"),
        "the witness: the file is held to be judged, {:?}",
        bound(&folder, "A.md").held
    );
    (dir, folder, server, passes, id)
}

#[test]
fn a_watch_judges_a_held_file_once_the_history_it_could_not_read_comes_back() {
    let (_dir, folder, server, mut passes, id) = held_while_history_is_out();
    for _ in 0..3 {
        passes.tick(&folder).unwrap();
    }
    assert!(
        waiting_to_be_judged(&folder, "A.md"),
        "the witness: the file stays held while the history is out"
    );

    history(&server, &id, no_history());
    let judged = (0..TICKS).any(|_| {
        passes.tick(&folder).unwrap();
        !waiting_to_be_judged(&folder, "A.md")
    });
    assert!(
        judged,
        "the held file was not judged: {:?}",
        bound(&folder, "A.md").held
    );
}

#[test]
fn a_watch_with_nothing_held_to_judge_runs_no_pass() {
    let (_dir, folder, server, mut passes, id) = held_while_history_is_out();
    history(&server, &id, no_history());
    let judged = (0..TICKS).any(|_| {
        passes.tick(&folder).unwrap();
        !waiting_to_be_judged(&folder, "A.md")
    });
    assert!(judged, "the witness: the file was judged");
    let mut ran = 0;
    for _ in 0..TICKS {
        // A tick that settles what the judging sent may still pass; the rest must not.
        ran += usize::from(passes.tick(&folder).unwrap());
    }
    let late = (0..TICKS).filter(|_| passes.tick(&folder).unwrap()).count();
    assert_eq!(
        late, 0,
        "{late} passes ran with nothing held ({ran} before)"
    );
}

#[test]
fn a_file_held_after_judging_looked_is_one_a_pass_must_come_again_for() {
    let (_dir, folder, _server, _passes, _id) = held_while_history_is_out();
    let mut judging = judge::Judging::default();
    assert!(
        folder.held_after_judging(&judging).unwrap(),
        "the witness: judging looked at nothing, so the held file is new to it"
    );
    judging.looked_at.insert("A.md".into());
    assert!(
        !folder.held_after_judging(&judging).unwrap(),
        "a file judging looked at and left held asked for a pass again"
    );
}
