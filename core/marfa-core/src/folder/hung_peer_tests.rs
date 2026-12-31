use std::sync::mpsc;
use std::time::Duration;

use serde_json::json;

use super::registry::Registry;
use super::test_support::{folder_with, landed, past_the_grace};
use super::*;

fn held_reason(report: &ScanReport, path: &str) -> Option<String> {
    report
        .unsure
        .iter()
        .find(|file| file.path == path)
        .map(|file| file.reason.clone())
}

// `a` holds `held.txt` past its grace, missing, beside the listed folder `b`.
fn missing_beside_a_listed_folder(
    ids: [&str; 2],
) -> (tempfile::TempDir, Folder, tempfile::TempDir, Folder) {
    let query = json!({ "query": {} });
    let (from, a) = folder_with(ids[0], query.clone(), None);
    let (other, b) = folder_with(ids[1], query, None);
    b.scan().unwrap();
    std::fs::write(from.path().join("held.txt"), "held words\n").unwrap();
    assert_eq!(a.scan().unwrap().created, 1);
    landed(&a, "held.txt");
    (from, a, other, b)
}

fn unanswered(dir: &Path) -> String {
    format!("the folder {} did not answer in time", dir.display())
}

fn hang(dir: &Path) -> String {
    let point = format!("folder-look:{}", dir.display());
    crate::fault::arm(&point);
    point
}

fn answer(point: &str, dir: &Path) {
    crate::fault::release(point);
    let released = std::time::Instant::now();
    while bounded::out(dir) {
        assert!(
            released.elapsed() < Duration::from_secs(60),
            "the held open never ended"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn listed(registry: &Registry) -> Vec<PathBuf> {
    registry
        .read()
        .unwrap()
        .unwrap_or_default()
        .into_iter()
        .map(|entry| entry.dir)
        .collect()
}

#[test]
fn a_folder_opens_shows_and_scans_while_another_process_holds_the_registry_lock() {
    let (registry, _own) = registry::tests::own_registry();
    let (from, a, other, _b) = missing_beside_a_listed_folder([
        "01a00000-0000-7000-8000-000000421601",
        "01a00000-0000-7000-8000-000000421602",
    ]);
    assert_eq!(
        listed(&registry),
        [from.path(), other.path()],
        "both folders are listed"
    );
    std::fs::remove_file(from.path().join("held.txt")).unwrap();
    assert_eq!(a.scan().unwrap().missing, 1);
    past_the_grace(&a, "held.txt");
    drop(a);

    let held = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(registry.path().with_extension("lock"))
        .unwrap();
    held.lock().unwrap();
    // On a thread of its own, so a pass that waits for the lock fails the test rather than hanging it.
    let (answer, answered) = mpsc::channel();
    let (dir, shared) = (from.path().to_path_buf(), registry.clone());
    let passed = std::thread::spawn(move || {
        registry::tests::own_on_this_thread(&shared);
        let a = Folder::open(&dir, None).unwrap();
        let shown = a.status().unwrap();
        let scanned = a.scan().unwrap();
        answer.send((shown, scanned)).unwrap();
    });
    let (shown, scanned) = answered
        .recv_timeout(Duration::from_secs(60))
        .expect("a pass waited on the lock another process holds");
    assert!(
        shown.files.iter().any(|file| file.path == "held.txt"),
        "{shown:?}"
    );
    assert_eq!(scanned.deleted, 0, "{scanned:?}");
    held_reason(&scanned, "held.txt").expect("the delete is held");
    drop(held);
    passed.join().unwrap();
    // The witness: the next look decides it once the lock is let go.
    let a = Folder::open(from.path(), None).unwrap();
    assert_eq!(a.scan().unwrap().trashed, ["held.txt"]);
}

// A pass of `a` stopped once it found `held.txt` nowhere, with `meanwhile` run before it goes on to queue the delete.
fn decided_while(
    a: &Folder,
    from: &tempfile::TempDir,
    meanwhile: impl FnOnce() + Send,
) -> (ScanReport, Duration) {
    let item = test_support::bound_item(a, "held.txt").unwrap();
    std::fs::remove_file(from.path().join("held.txt")).unwrap();
    assert_eq!(a.scan().unwrap().missing, 1);
    past_the_grace(a, "held.txt");
    let decided = format!("folder-sweep-decided:{item}");
    crate::fault::arm(&decided);
    std::thread::scope(|scope| {
        let going_on = scope.spawn(|| {
            let started = std::time::Instant::now();
            while crate::fault::waiting(&decided) == 0 {
                assert!(started.elapsed() < Duration::from_secs(60), "never decided");
                std::thread::sleep(Duration::from_millis(2));
            }
            meanwhile();
            crate::fault::release(&decided);
            std::time::Instant::now()
        });
        let swept = a.scan().unwrap();
        (swept, going_on.join().unwrap().elapsed())
    })
}

#[test]
fn a_folder_that_stops_answering_as_a_delete_is_queued_holds_the_registry_lock_for_a_moment() {
    let (_registry, _own) = registry::tests::own_registry();
    let (from, a, other, b) = missing_beside_a_listed_folder([
        "01a00000-0000-7000-8000-000000421631",
        "01a00000-0000-7000-8000-000000421632",
    ]);
    drop(b);
    let mut point = String::new();
    let (swept, took) = decided_while(&a, &from, || point = hang(other.path()));
    assert_eq!(swept.deleted, 0, "{swept:?}");
    let reason = held_reason(&swept, "held.txt").expect("the delete is held");
    assert!(
        reason.contains(&other.path().display().to_string()),
        "{reason}"
    );
    assert!(took < bounded::WAIT, "the pass waited {took:?}");
    answer(&point, other.path());
    assert_eq!(a.scan().unwrap().trashed, ["held.txt"]);
}

#[test]
fn a_folder_in_the_middle_of_a_write_holds_up_no_delete() {
    let (_registry, _own) = registry::tests::own_registry();
    let (from, a, _other, b) = missing_beside_a_listed_folder([
        "01a00000-0000-7000-8000-000000421633",
        "01a00000-0000-7000-8000-000000421634",
    ]);
    let writing = b.core.conn().unwrap();
    let write = writing.unchecked_transaction().unwrap();
    crate::store::meta_set(&write, "a_long_pass", "writing").unwrap();
    let (swept, took) = decided_while(&a, &from, || ());
    assert_eq!(swept.trashed, ["held.txt"], "{swept:?}");
    assert!(took < bounded::WAIT, "the pass waited {took:?}");
}

#[test]
fn a_pass_holds_a_decision_that_needs_a_folder_whose_directory_does_not_answer_and_decides_it_once_it_does()
 {
    let (registry, _own) = registry::tests::own_registry();
    let (from, a, other, b) = missing_beside_a_listed_folder([
        "01a00000-0000-7000-8000-000000421603",
        "01a00000-0000-7000-8000-000000421604",
    ]);
    drop(b);
    std::fs::rename(from.path().join("held.txt"), other.path().join("held.txt")).unwrap();
    assert_eq!(a.scan().unwrap().missing, 1);
    past_the_grace(&a, "held.txt");

    let point = hang(other.path());
    let hung = a.scan().unwrap();
    assert_eq!(crate::fault::waiting(&point), 1, "the open was not held");
    assert_eq!(hung.deleted, 0, "{hung:?}");
    assert_eq!(hung.moved_away, 0, "{hung:?}");
    let unanswered = unanswered(other.path());
    let reason = held_reason(&hung, "held.txt").expect("the decision is held");
    assert!(
        reason.contains(&unanswered),
        "the hold does not name the folder that did not answer: {reason}"
    );
    match test_support::kept(&a, "held.txt") {
        Some(state::Kept::Unsure(held)) => assert!(held.reason.contains(&unanswered), "{held:?}"),
        other => panic!("the hold was not stored: {other:?}"),
    }
    let shown = a.status().unwrap();
    let file = shown
        .files
        .iter()
        .find(|file| file.path == "held.txt")
        .expect("status shows the file");
    assert_eq!(
        (file.status, file.flag),
        ("held", Some("unsure")),
        "{file:?}"
    );
    assert!(
        file.reason
            .as_deref()
            .is_some_and(|reason| reason.contains(&unanswered)),
        "{file:?}"
    );
    let held: Vec<String> = a
        .held_files()
        .unwrap()
        .into_iter()
        .map(|file| file.path)
        .collect();
    assert_eq!(held, ["held.txt"], "the held files leave out the hold");
    assert_eq!(
        listed(&registry),
        [from.path(), other.path()],
        "a folder that did not answer was taken off the list"
    );

    answer(&point, other.path());
    let answered = a.scan().unwrap();
    assert_eq!(answered.deleted, 0, "{answered:?}");
    assert_eq!(
        held_reason(&answered, "held.txt"),
        None,
        "the decision stayed held once the folder answered: {answered:?}"
    );
    assert_eq!(
        test_support::kept(&a, "held.txt"),
        Some(state::Kept::Arriving),
        "the move into the other folder was not decided: {answered:?}"
    );
}

#[test]
fn a_folder_listed_while_a_delete_waits_for_the_registry_holds_the_delete() {
    let (registry, _own) = registry::tests::own_registry();
    let query = json!({ "query": {} });
    let (from, a) = folder_with("01a00000-0000-7000-8000-000000421605", query.clone(), None);
    for name in ["first.txt", "held.txt"] {
        std::fs::write(from.path().join(name), format!("{name} words\n")).unwrap();
    }
    assert_eq!(a.scan().unwrap().created, 2);
    for name in ["first.txt", "held.txt"] {
        landed(&a, name);
    }
    // The witness: alone, a delete goes.
    std::fs::remove_file(from.path().join("first.txt")).unwrap();
    assert_eq!(a.scan().unwrap().missing, 1);
    past_the_grace(&a, "first.txt");
    assert_eq!(a.scan().unwrap().deleted, 1);

    let (other, b) = folder_with("01a00000-0000-7000-8000-000000421606", query, None);
    b.scan().unwrap();
    drop(b);
    let written = std::fs::read(registry.path()).unwrap();
    assert!(Folder::forget(other.path()).unwrap());
    std::fs::remove_file(from.path().join("held.txt")).unwrap();
    assert_eq!(a.scan().unwrap().missing, 1);
    past_the_grace(&a, "held.txt");

    let at_the_lock = format!("folder-registry-lock:{}", registry.path().display());
    crate::fault::arm(&at_the_lock);
    let path = registry.path().to_path_buf();
    let lister = std::thread::spawn({
        let at_the_lock = at_the_lock.clone();
        move || {
            let hung = std::time::Instant::now() + Duration::from_secs(60);
            while crate::fault::waiting(&at_the_lock) == 0 {
                assert!(std::time::Instant::now() < hung, "the delete never waited");
                std::thread::sleep(Duration::from_millis(2));
            }
            std::fs::write(&path, &written).unwrap();
            crate::fault::release(&at_the_lock);
        }
    });
    let swept = a.scan().unwrap();
    lister.join().unwrap();
    assert_eq!(
        swept.deleted, 0,
        "a delete went while another folder was listed: {swept:?}"
    );
    let reason = held_reason(&swept, "held.txt").expect("the delete is held");
    assert!(
        reason.contains(&other.path().display().to_string()),
        "the hold does not name the folder listed meanwhile: {reason}"
    );
}

#[test]
fn a_confirmed_removal_that_waits_on_a_folder_that_does_not_answer_does_not_pause_again() {
    let (_registry, _own) = registry::tests::own_registry();
    let settings = json!({
        "query": {},
        "removal_threshold": { "files": 0, "fraction": 0.0, "ceiling": 0 }
    });
    let (from, a) = folder_with("01a00000-0000-7000-8000-000000421607", settings, None);
    let (other, b) = folder_with(
        "01a00000-0000-7000-8000-000000421608",
        json!({ "query": {} }),
        None,
    );
    b.scan().unwrap();
    drop(b);
    std::fs::write(from.path().join("held.txt"), "held words\n").unwrap();
    assert_eq!(a.scan().unwrap().created, 1);
    landed(&a, "held.txt");
    std::fs::remove_file(from.path().join("held.txt")).unwrap();
    assert_eq!(a.scan().unwrap().missing, 1);
    past_the_grace(&a, "held.txt");
    // The witness: the removal is over the threshold, so it pauses.
    assert_eq!(a.scan().unwrap().paused, 1);

    let point = hang(other.path());
    let confirmed = a.confirm(ConfirmKind::Every, None).unwrap();
    assert_eq!(
        (confirmed.deleted, confirmed.moved),
        (0, 0),
        "{confirmed:?}"
    );
    assert!(
        confirmed
            .unsure
            .iter()
            .any(|file| file.path == "held.txt" && file.reason.contains(&unanswered(other.path()))),
        "{confirmed:?}"
    );
    let again = a.scan().unwrap();
    assert_eq!(
        again.paused, 0,
        "the confirmed removal paused again: {again:?}"
    );
    assert_eq!(again.deleted, 0, "{again:?}");
    assert!(
        held_reason(&again, "held.txt")
            .is_some_and(|reason| reason.contains(&unanswered(other.path()))),
        "{again:?}"
    );
    answer(&point, other.path());
}

#[test]
fn a_file_copied_from_a_folder_that_does_not_answer_waits_rather_than_taking_its_item() {
    let (_registry, _own) = registry::tests::own_registry();
    let theirs = old_buffer_tests::World::in_folder(
        "01a00000-0000-7000-8000-000000421609",
        json!({ "query": {} }),
        &[(old_buffer_tests::X, "Other.md", "x one")],
    );
    let (here, a) = folder_with(
        "01a00000-0000-7000-8000-000000421610",
        json!({ "query": { "state": ["active"] } }),
        None,
    );
    {
        // This copy's store holds the item, archived, so only the other folder's file tells a copy from a move.
        let conn = a.core.conn().unwrap();
        let catalog = crate::catalog::load(&conn).unwrap();
        let mut item = crate::store::testing::wire_item(
            old_buffer_tests::X,
            "core.note",
            "archived",
            "2026-01-01T00:00:00Z",
            json!({ "title": "Other", "body": "x one" }),
        );
        item.version = 1;
        crate::store::put_server_item(&conn, &item, None, &catalog).unwrap();
    }
    a.scan().unwrap();
    std::fs::write(
        here.path().join("Copied.md"),
        theirs.read("Other.md").unwrap(),
    )
    .unwrap();

    let point = hang(theirs.dir.path());
    let hung = a.scan().unwrap();
    assert_eq!(crate::fault::waiting(&point), 1, "the open was not held");
    assert_ne!(
        test_support::bound_item(&a, "Copied.md").as_deref(),
        Some(old_buffer_tests::X),
        "a copy was taken as a move: {hung:?}"
    );
    let waits = hung
        .flagged
        .iter()
        .find(|file| file.path == "Copied.md")
        .unwrap_or_else(|| panic!("the copy does not wait: {hung:?}"));
    assert_eq!(waits.flag, "waiting", "{waits:?}");
    assert!(
        waits.reason.contains(&unanswered(theirs.dir.path())),
        "{waits:?}"
    );

    answer(&point, theirs.dir.path());
    let answered = a.scan().unwrap();
    assert_eq!(answered.created, 1, "{answered:?}");
    let copy = test_support::bound_item(&a, "Copied.md").expect("the copy is bound");
    assert_ne!(copy, old_buffer_tests::X);
}

#[test]
fn a_copy_request_stays_while_the_directory_its_file_moved_to_does_not_answer() {
    let (_registry, _own) = registry::tests::own_registry();
    let id = "01a00000-0000-7000-8000-000000421611";
    let (from, a) = folder_with(id, json!({ "query": {} }), None);
    let (other, b) = folder_with(id, json!({ "query": {} }), None);
    b.scan().unwrap();
    drop(b);
    std::fs::write(from.path().join("copy.md"), "copied words\n").unwrap();
    assert_eq!(a.scan().unwrap().created, 1);
    let bound = {
        let conn = a.core.conn().unwrap();
        let mut bound = state::bound_at(&conn, "copy.md").unwrap().unwrap();
        bound.bases.copy_of = Some(old_buffer_tests::X.into());
        state::bind(&conn, &bound).unwrap();
        bound
    };
    let asked = || state::copy_asked(&a.core.conn().unwrap(), &bound).unwrap();
    assert!(asked().is_some(), "the copy is not asked for");

    std::fs::rename(from.path().join("copy.md"), other.path().join("copy.md")).unwrap();
    let point = hang(other.path());
    let hung = a.scan().unwrap();
    assert_eq!(crate::fault::waiting(&point), 1, "the open was not held");
    assert!(
        asked().is_some(),
        "the copy request was withdrawn: {hung:?}"
    );
    match test_support::kept(&a, "copy.md") {
        Some(state::Kept::Unsure(held)) => {
            assert!(held.reason.contains(&unanswered(other.path())), "{held:?}");
        }
        other => panic!("the file is not held for the folder: {other:?}"),
    }
    answer(&point, other.path());
}

#[test]
fn a_new_item_waits_while_another_folder_does_not_answer_and_is_written_once_it_does() {
    let (registry, _own) = registry::tests::own_registry();
    let (other, b) = folder_with(
        "01a00000-0000-7000-8000-000000421612",
        json!({ "query": {} }),
        None,
    );
    b.scan().unwrap();
    drop(b);
    let here = old_buffer_tests::World::in_folder(
        "01a00000-0000-7000-8000-000000421613",
        json!({ "query": {} }),
        &[],
    );
    here.arrive(0, (old_buffer_tests::X, "New.md", "new words"));

    let point = hang(other.path());
    let (answer_to, answered_with) = mpsc::channel();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            registry::tests::own_on_this_thread(&registry);
            answer_to.send(here.folder.pull().unwrap()).unwrap();
        });
        let hung = answered_with
            .recv_timeout(Duration::from_secs(60))
            .expect("the pull waited on the folder that does not answer");
        assert_eq!(here.read("New.md"), None, "{hung:?}");
        let waits = hung
            .flagged
            .iter()
            .find(|file| file.path == "New.md")
            .unwrap_or_else(|| panic!("the new item does not wait: {hung:?}"));
        assert_eq!(waits.flag, "unwritten", "{waits:?}");
        assert!(
            waits.reason.contains(&unanswered(other.path())),
            "{waits:?}"
        );
    });
    assert!(
        here.folder.kept_look_at().unwrap().is_some(),
        "the watch would not look again"
    );

    answer(&point, other.path());
    let written = here.folder.pull().unwrap();
    assert!(
        here.read("New.md")
            .is_some_and(|text| text.contains("new words")),
        "{written:?}"
    );
}

#[test]
fn forgetting_names_a_folder_that_does_not_answer_rather_than_waiting_on_it() {
    let (registry, _own) = registry::tests::own_registry();
    let query = json!({ "query": {} });
    let (from, a) = folder_with("01a00000-0000-7000-8000-000000421614", query.clone(), None);
    let (other, b) = folder_with("01a00000-0000-7000-8000-000000421615", query, None);
    drop((a, b));
    let gone = tempfile::tempdir().unwrap();
    let target = gone.path().join("gone");

    let point = hang(other.path());
    let (answer_to, answered_with) = mpsc::channel();
    let shared = registry.clone();
    std::thread::spawn(move || {
        registry::tests::own_on_this_thread(&shared);
        answer_to
            .send(Folder::remembering(target).unwrap())
            .unwrap();
    });
    let shown = answered_with
        .recv_timeout(Duration::from_secs(60))
        .expect("the forget waited on the folder that does not answer");
    let not_read: Vec<&Path> = shown
        .not_read
        .iter()
        .map(|folder| folder.dir.as_path())
        .collect();
    assert_eq!(not_read, [other.path()], "{shown:?}");
    assert!(
        shown.not_read[0].reason.contains("did not answer"),
        "{shown:?}"
    );
    // The witness: the folder that answers is read.
    assert!(!not_read.contains(&from.path()), "{shown:?}");
    answer(&point, other.path());
}

#[test]
fn forgetting_one_folder_a_hold_waits_on_keeps_it_waiting_for_the_folder_that_did_not_answer() {
    let (_registry, _own) = registry::tests::own_registry();
    let (from, a, other, b) = missing_beside_a_listed_folder([
        "01a00000-0000-7000-8000-000000421617",
        "01a00000-0000-7000-8000-000000421618",
    ]);
    drop(b);
    std::fs::rename(from.path().join("held.txt"), other.path().join("held.txt")).unwrap();
    assert_eq!(a.scan().unwrap().missing, 1);
    past_the_grace(&a, "held.txt");
    let point = hang(other.path());
    a.scan().unwrap();
    let gone = other.path().with_file_name("never-answers-gone");
    let waits = serde_json::to_string(&[other.path(), gone.as_path()]).unwrap();
    let remembered: Vec<Registered> = [other.path(), gone.as_path()]
        .iter()
        .map(|dir| Registered {
            dir: dir.to_path_buf(),
            folder: "01a00000-0000-7000-8000-000000421619".into(),
            store: None,
            root: None,
        })
        .collect();
    {
        let conn = a.core.conn().unwrap();
        conn.execute(
            "UPDATE folder_journal SET waits_on = ?1 WHERE path = 'held.txt'",
            [&waits],
        )
        .unwrap();
        crate::store::meta_set(
            &conn,
            elsewhere::META_OTHERS,
            &serde_json::to_string(&remembered).unwrap(),
        )
        .unwrap();
    }
    assert!(
        matches!(test_support::kept(&a, "held.txt"), Some(state::Kept::Unsure(ref held)) if held.unanswered),
        "the hold does not wait on a folder that did not answer"
    );
    let shown = Folder::remembering(&gone).unwrap();
    drop(a);
    let forgotten = Folder::forget_remembered(&shown).unwrap();
    assert_eq!(
        forgotten.forgotten[0].still_held,
        [forget::StillHeld {
            path: "held.txt".into(),
            still_waits_on: vec![other.path().to_path_buf()],
        }],
    );

    let a = Folder::open(from.path(), None).unwrap();
    match test_support::kept(&a, "held.txt") {
        Some(state::Kept::Unsure(held)) => {
            assert!(
                held.unanswered,
                "the hold no longer waits on the folder: {held:?}"
            );
            assert!(
                held.reason.contains("did not answer") && !held.reason.contains("remove"),
                "{held:?}"
            );
        }
        other => panic!("the hold was lost: {other:?}"),
    }
    answer(&point, other.path());
    let answered = a.scan().unwrap();
    assert_eq!(answered.deleted, 0, "{answered:?}");
    assert_eq!(
        test_support::kept(&a, "held.txt"),
        Some(state::Kept::Arriving),
        "{answered:?}"
    );
}

#[test]
fn a_quick_pass_that_meets_a_folder_not_answering_still_looks_again_at_the_holds_waiting_on_it() {
    let (_registry, _own) = registry::tests::own_registry();
    let (from, a, other, b) = missing_beside_a_listed_folder([
        "01a00000-0000-7000-8000-000000421621",
        "01a00000-0000-7000-8000-000000421622",
    ]);
    drop(b);
    std::fs::rename(from.path().join("held.txt"), other.path().join("held.txt")).unwrap();
    assert_eq!(a.scan().unwrap().missing, 1);
    past_the_grace(&a, "held.txt");
    let point = hang(other.path());
    a.scan().unwrap();
    assert!(
        matches!(test_support::kept(&a, "held.txt"), Some(state::Kept::Unsure(ref held)) if held.unanswered),
        "the move into the folder that did not answer was not held"
    );
    // A copy of a file the folder holds meets the folder while the pass reads arrivals.
    std::fs::write(
        from.path().join("Copied.md"),
        "---\nid: 01a00000-0000-7000-8000-000000421699\n---\ncopy\n",
    )
    .unwrap();
    a.core
        .conn()
        .unwrap()
        .execute(
            "UPDATE folder_journal SET reason = 'stale' WHERE path = 'held.txt'",
            [],
        )
        .unwrap();
    a.age_kept_look(KEPT_LOOK);
    let quick = a.scan_watching(false, test_support::QUICK).unwrap();
    let reason = held_reason(&quick, "held.txt").expect("the hold is reported");
    assert_ne!(
        reason, "stale",
        "the pass did not look again at the hold: {quick:?}"
    );
    answer(&point, other.path());
}
