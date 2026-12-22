use super::test_support::{deletes_queued, folder_with, landed, past_the_grace, peers_walked};
use super::*;

const A: &str = "01a00000-0000-7000-8000-0000000000e1";
const B: &str = "01a00000-0000-7000-8000-0000000000e2";

fn folder(id: &str) -> (tempfile::TempDir, Folder) {
    let (dir, folder) = folder_with(id, serde_json::json!({ "query": {} }), None);
    folder.scan().unwrap();
    (dir, folder)
}

fn note(dir: &tempfile::TempDir, folder: &Folder) -> String {
    std::fs::write(dir.path().join("note.md"), "note words\n").unwrap();
    assert_eq!(folder.scan().unwrap().created, 1);
    let item = landed(folder, "note.md");
    folder.pull().unwrap();
    item
}

// A removal the threshold paused, as `folders restore` finds it.
fn paused(dir: &tempfile::TempDir, folder: &Folder) {
    std::fs::remove_file(dir.path().join("note.md")).unwrap();
    assert_eq!(folder.scan().unwrap().missing, 1);
    state::set_paused(
        &folder.core.conn().unwrap(),
        state::Removal::Disk,
        &["note.md".into()],
    )
    .unwrap();
}

// Two scans past the rename grace: the first journals the missing file, the second decides it.
fn swept(folder: &Folder) {
    folder.scan().unwrap();
    if state::journaled(&folder.core.conn().unwrap())
        .unwrap()
        .iter()
        .any(|row| row.path == "note.md")
    {
        past_the_grace(folder, "note.md");
    }
    folder.scan().unwrap();
}

fn written_back(dir: &tempfile::TempDir, item: &str) -> bool {
    std::fs::read_to_string(dir.path().join("note.md")).is_ok_and(|text| text.contains(item))
}

#[test]
fn a_restore_whose_pull_fails_sends_no_delete_and_runs_again() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, a) = folder(A);
    let item = note(&dir, &a);
    paused(&dir, &a);
    {
        let _fails = crate::fault::fail_on_this_thread("put-back-pull");
        assert!(a.restore().is_err());
    }
    assert!(!dir.path().join("note.md").exists());

    swept(&a);
    assert!(
        deletes_queued(&a).is_empty(),
        "a file the restore meant to put back was sent to the bin"
    );
    a.restore().unwrap();
    assert!(written_back(&dir, &item));
}

#[test]
fn a_restore_stopped_before_its_pull_sends_no_delete_and_the_next_pull_writes_the_file() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, a) = folder(A);
    let item = note(&dir, &a);
    std::fs::remove_file(dir.path().join("note.md")).unwrap();
    // As a restore leaves its rows when the process stops before its pull.
    {
        let conn = a.core.conn().unwrap();
        let bound = state::bound_at(&conn, "note.md").unwrap().unwrap();
        state::journal_clear(&conn, "note.md", &item).unwrap();
        state::bind(
            &conn,
            &state::Bound {
                content_hash: removal::PUT_BACK.into(),
                ..bound
            },
        )
        .unwrap();
    }

    swept(&a);
    assert!(
        deletes_queued(&a).is_empty(),
        "a file the restore meant to put back was read as deleted"
    );
    a.pull().unwrap();
    assert!(written_back(&dir, &item));
}

#[test]
fn a_file_deleted_after_a_put_back_goes_to_the_bin() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, a) = folder(A);
    let item = note(&dir, &a);
    paused(&dir, &a);
    assert_eq!(a.restore().unwrap().put_back, 1);
    assert!(written_back(&dir, &item));

    std::fs::remove_file(dir.path().join("note.md")).unwrap();
    swept(&a);
    assert_eq!(deletes_queued(&a).len(), 1);
}

#[test]
fn a_held_keep_whose_write_back_pull_fails_sends_no_delete_and_the_next_pull_writes_the_file() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, a) = folder(A);
    let (b_dir, b) = folder(B);
    let item = note(&dir, &a);
    std::fs::remove_file(dir.path().join("note.md")).unwrap();
    assert_eq!(a.scan().unwrap().missing, 1);
    past_the_grace(&a, "note.md");
    peers_walked();
    a.scan().unwrap();
    assert_eq!(a.held_files().unwrap().len(), 1, "the note is not held");
    {
        let _fails = crate::fault::fail_on_this_thread("put-back-pull");
        assert!(
            a.settle_held(&["note.md".into()], Settle::Keep { write_back: true })
                .is_err()
        );
    }
    // With no other folder, a missing note is sent to the bin.
    drop(b);
    std::fs::remove_dir_all(b_dir.path().join(STATE_DIR)).unwrap();

    swept(&a);
    assert!(
        deletes_queued(&a).is_empty(),
        "a file kept to be written back was sent to the bin"
    );
    a.pull().unwrap();
    assert!(written_back(&dir, &item));
}
