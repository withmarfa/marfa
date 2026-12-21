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
    std::thread::spawn(move || {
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
    let reason = held_reason(&scanned, "held.txt").expect("the delete is held");
    assert!(
        reason.contains(&other.path().display().to_string()),
        "the hold does not name the other folder: {reason}"
    );
    drop(held);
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

    let point = format!("folder-look:{}", other.path().display());
    crate::fault::arm(&point);
    let hung = a.scan().unwrap();
    assert_eq!(crate::fault::waiting(&point), 1, "the open was not held");
    assert_eq!(hung.deleted, 0, "{hung:?}");
    assert_eq!(hung.moved_away, 0, "{hung:?}");
    assert_eq!(
        test_support::kept(&a, "held.txt"),
        None,
        "a hold for a folder that did not answer was stored"
    );
    let reason = held_reason(&hung, "held.txt").expect("the decision is held");
    assert!(
        reason.contains(&format!(
            "the folder {} did not answer in time",
            other.path().display()
        )),
        "the hold does not name the folder that did not answer: {reason}"
    );
    assert_eq!(
        listed(&registry),
        [from.path(), other.path()],
        "a folder that did not answer was taken off the list"
    );

    crate::fault::release(&point);
    let released = std::time::Instant::now();
    while bounded::out(other.path()) {
        assert!(
            released.elapsed() < Duration::from_secs(60),
            "the held open never ended"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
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
