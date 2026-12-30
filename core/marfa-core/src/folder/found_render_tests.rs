use super::test_support::{
    ScannedDir, answered_notes_in, deletes_queued, folder_over, id_at, landed, past_the_grace,
};
#[cfg(debug_assertions)]
use super::test_support::{drop_notes, folder_with};
use super::*;

fn answered_notes(names: &[&str]) -> (ScannedDir, Folder) {
    answered_notes_in(serde_json::json!({ "query": {} }), names)
}

fn added_over_its_render() -> (ScannedDir, Folder, String) {
    added_over_its_render_behind(0)
}

fn added_over_its_render_behind(behind: i64) -> (ScannedDir, Folder, String) {
    added_over_its_render_as(Over {
        behind,
        ..Over::default()
    })
}

struct Over {
    settings: Value,
    behind: i64,
    archived: bool,
    edit: Edit,
}

type Edit = fn(String) -> String;

impl Default for Over {
    fn default() -> Self {
        Over {
            settings: serde_json::json!({ "query": {} }),
            behind: 0,
            archived: false,
            edit: |text| text,
        }
    }
}

fn added_over_its_render_as(over: Over) -> (ScannedDir, Folder, String) {
    const FOLDER: &str = "01a00000-0000-7000-8000-000000000001";
    let behind = over.behind;
    let (dir, folder) = answered_notes(&["a.md"]);
    let id = id_at(&folder, "a.md");
    if over.archived {
        folder
            .core
            .conn()
            .unwrap()
            .execute("UPDATE items SET state = 'archived' WHERE id = ?1", [&id])
            .unwrap();
    }
    folder.pull().unwrap();
    let rendered = std::fs::read(dir.path().join("a.md")).unwrap();
    assert!(
        String::from_utf8_lossy(&rendered).contains(&id),
        "the pull wrote no id line"
    );
    assert_eq!(
        String::from_utf8_lossy(&rendered).contains("state: archived\n"),
        over.archived,
        "{}",
        String::from_utf8_lossy(&rendered)
    );
    let (columns, row) = {
        let conn = folder.core.conn().unwrap();
        let mut read = conn.prepare("SELECT * FROM items WHERE id = ?1").unwrap();
        let columns: Vec<String> = read.column_names().map(|c| c.to_string()).collect();
        let row = read
            .query_row([&id], |row| {
                (0..columns.len())
                    .map(|at| row.get::<_, rusqlite::types::Value>(at))
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .unwrap();
        (columns, row)
    };
    drop(folder);
    std::fs::remove_dir_all(dir.path().join(STATE_DIR)).unwrap();
    let rendered = (over.edit)(String::from_utf8(rendered).unwrap()).into_bytes();
    std::fs::write(dir.path().join("a.md"), &rendered).unwrap();

    let folder = folder_over(dir.path(), FOLDER, over.settings, None);
    folder
        .core
        .conn()
        .unwrap()
        .execute(
            &format!(
                "INSERT INTO items ({}) VALUES ({})",
                columns.join(", "),
                vec!["?"; columns.len()].join(", ")
            ),
            rusqlite::params_from_iter(row),
        )
        .unwrap();
    let ahead = |folder: &Folder| {
        folder
            .core
            .conn()
            .unwrap()
            .execute(
                "UPDATE items SET version = 1 + ?1 WHERE id = ?2",
                rusqlite::params![behind, id],
            )
            .unwrap();
    };
    ahead(&folder);
    let scanned = folder.scan().unwrap();
    assert_eq!((scanned.created, scanned.unchanged), (0, 1), "{scanned:?}");
    landed(&folder, "a.md");
    ahead(&folder);
    let pulled = folder.pull().unwrap();
    // The witness that the file is the render: the pull leaves it as it is.
    assert_eq!(pulled.written + pulled.rewritten, 0, "{pulled:?}");
    assert_eq!(std::fs::read(dir.path().join("a.md")).unwrap(), rendered);
    (dir, folder, id)
}

#[test]
fn a_sweep_trashes_the_item_of_a_file_it_found_as_its_render() {
    let (dir, folder, id) = added_over_its_render();
    std::fs::remove_file(dir.path().join("a.md")).unwrap();
    assert_eq!(folder.scan().unwrap().missing, 1);
    past_the_grace(&folder, "a.md");
    let swept = folder.scan().unwrap();
    assert_eq!(
        swept.trashed,
        ["a.md"],
        "the person's delete was held as a change made elsewhere: {swept:?}"
    );
    assert_eq!(deletes_queued(&folder).len(), 1);
    let conn = folder.core.conn().unwrap();
    assert!(state::bound_at(&conn, "a.md").unwrap().is_none());
    assert!(state::journaled(&conn).unwrap().is_empty());
    drop(conn);
    assert_eq!(folder.pull().unwrap().written, 0);
    assert!(!dir.path().join("a.md").exists(), "{id} was written back");
}

#[test]
fn a_sweep_trashes_the_item_of_a_found_file_the_person_commented_once_they_delete_it() {
    let (dir, folder, _) = added_over_its_render_as(Over {
        edit: |text| text.replacen("---\n", "---\n# remember to ring Sam\n", 1),
        ..Over::default()
    });
    std::fs::remove_file(dir.path().join("a.md")).unwrap();
    assert_eq!(folder.scan().unwrap().missing, 1);
    let pulled = folder.pull().unwrap();
    assert_eq!(
        pulled.revived + pulled.written + pulled.rewritten,
        0,
        "{pulled:?}"
    );
    past_the_grace(&folder, "a.md");
    let swept = folder.scan().unwrap();
    assert_eq!(swept.trashed, ["a.md"], "{swept:?}");
    assert_eq!(deletes_queued(&folder).len(), 1);
}

#[test]
fn a_sweep_trashes_the_item_of_a_file_found_as_its_render_with_no_line_of_its_own() {
    let (dir, folder, _) = added_over_its_render();
    folder
        .core
        .conn()
        .unwrap()
        .execute_batch(
            "UPDATE folder_files SET written_hash = NULL WHERE path = 'a.md'; DELETE FROM folder_shown;",
        )
        .unwrap();
    std::fs::remove_file(dir.path().join("a.md")).unwrap();
    assert_eq!(folder.scan().unwrap().missing, 1);
    let pulled = folder.pull().unwrap();
    assert_eq!(
        (pulled.revived, pulled.written + pulled.rewritten),
        (0, 0),
        "the person's delete was written back as a change made elsewhere: {pulled:?}"
    );
    assert!(!dir.path().join("a.md").exists());
    past_the_grace(&folder, "a.md");
    let swept = folder.scan().unwrap();
    assert_eq!(swept.trashed, ["a.md"], "{swept:?}");
    assert_eq!(deletes_queued(&folder).len(), 1);
}

fn binned_elsewhere(folder: &Folder, id: &str) {
    folder
        .core
        .conn()
        .unwrap()
        .execute(
            "UPDATE items SET state = 'trashed', version = version + 1 WHERE id = ?1",
            [id],
        )
        .unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn a_confirm_reports_a_paused_removal_the_volume_refused_and_keeps_it_paused() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = folder_with(
        "01a00000-0000-7000-8000-00000000c6a1",
        serde_json::json!({
            "query": {},
            "removal_threshold": { "files": 0, "fraction": 0.0, "ceiling": 0 }
        }),
        None,
    );
    drop_notes(dir.path(), &["a.md", "b.md"]);
    assert_eq!(folder.scan().unwrap().created, 2);
    let items = [landed(&folder, "a.md"), landed(&folder, "b.md")];
    folder.pull().unwrap();
    for id in &items {
        binned_elsewhere(&folder, id);
    }
    assert_eq!(folder.pull().unwrap().paused, 2);
    let paused = || state::paused(&folder.core.conn().unwrap(), state::Removal::Pull).unwrap();

    let refused = {
        let _unsupported = crate::fault::fail_on_this_thread("rename-new-unsupported");
        folder.confirm(ConfirmKind::Every, None).unwrap()
    };
    assert_eq!(refused.removed, 0, "{refused:?}");
    let mut paths: Vec<&str> = refused
        .refused
        .iter()
        .map(|file| file.path.as_str())
        .collect();
    paths.sort_unstable();
    assert_eq!(paths, ["a.md", "b.md"], "{refused:?}");
    assert!(
        refused.refused.iter().all(|file| file
            .reason
            .contains("rename a file without replacing another")),
        "{refused:?}"
    );
    assert_eq!(paused().len(), 2);
    assert!(dir.path().join("a.md").exists() && dir.path().join("b.md").exists());

    // The witness: where the volume takes them, the same confirm does.
    let confirmed = folder.confirm(ConfirmKind::Every, None).unwrap();
    assert_eq!(confirmed.removed, 2, "{confirmed:?}");
    assert!(confirmed.refused.is_empty(), "{confirmed:?}");
    assert!(paused().is_empty());
    assert!(!dir.path().join("a.md").exists());
    assert!(
        std::fs::read_dir(dir.path())
            .unwrap()
            .all(|entry| !super::landing::is_reserved(std::path::Path::new(
                &entry.unwrap().file_name()
            ))),
        "a confirmed removal left what it removed under a reserved name"
    );
}

#[test]
fn a_pull_removes_a_file_it_found_as_its_render_at_an_older_line_once_the_item_is_binned() {
    let (dir, folder, id) = added_over_its_render_behind(1);
    let file = std::fs::read_to_string(dir.path().join("a.md")).unwrap();
    assert!(
        file.contains("marfa_version: 1\n"),
        "the file does not show an older line, so nothing below is about one: {file}"
    );
    binned_elsewhere(&folder, &id);
    let pulled = folder.pull().unwrap();
    assert_eq!(
        (pulled.removed, pulled.kept),
        (1, 0),
        "the file of an item in the bin stayed: {pulled:?}"
    );
    assert!(!dir.path().join("a.md").exists());
    let scanned = folder.scan().unwrap();
    assert_eq!((scanned.lost, scanned.missing), (0, 0), "{scanned:?}");
}

#[test]
fn a_pull_removes_a_file_found_as_its_render_before_its_item_moved_on_once_the_item_is_binned() {
    let (dir, folder, id) = added_over_its_render();
    folder
        .core
        .conn()
        .unwrap()
        .execute_batch(
            "UPDATE folder_files SET written_hash = NULL WHERE path = 'a.md'; DELETE FROM folder_shown;",
        )
        .unwrap();
    let before = std::fs::read(dir.path().join("a.md")).unwrap();
    folder
        .core
        .conn()
        .unwrap()
        .execute(
            "UPDATE items SET version = version + 1 WHERE id = ?1",
            [&id],
        )
        .unwrap();
    let pulled = folder.pull().unwrap();
    assert_eq!(pulled.written + pulled.rewritten, 0, "{pulled:?}");
    assert_eq!(std::fs::read(dir.path().join("a.md")).unwrap(), before);
    binned_elsewhere(&folder, &id);
    let pulled = folder.pull().unwrap();
    assert_eq!(
        (pulled.removed, pulled.kept),
        (1, 0),
        "the file of an item in the bin stayed: {pulled:?}"
    );
    assert!(!dir.path().join("a.md").exists());
    let scanned = folder.scan().unwrap();
    assert_eq!((scanned.lost, scanned.missing), (0, 0), "{scanned:?}");
}

#[test]
fn a_pull_removes_a_file_found_as_its_render_whose_item_was_binned_before_it_recorded_it() {
    for behind in [0, 1] {
        let (dir, folder, id) = added_over_its_render_behind(behind);
        folder
            .core
            .conn()
            .unwrap()
            .execute_batch(
                "UPDATE folder_files SET written_hash = NULL WHERE path = 'a.md'; DELETE FROM folder_shown;",
            )
            .unwrap();
        binned_elsewhere(&folder, &id);
        let pulled = folder.pull().unwrap();
        assert_eq!(
            (pulled.removed, pulled.kept),
            (1, 0),
            "the file of an item in the bin stayed {behind} behind: {pulled:?}"
        );
        assert!(!dir.path().join("a.md").exists());
        let scanned = folder.scan().unwrap();
        assert_eq!((scanned.lost, scanned.missing), (0, 0), "{scanned:?}");
    }
}

#[test]
fn a_pull_keeps_a_file_found_as_its_render_and_then_changed_once_the_item_is_binned() {
    let (dir, folder, id) = added_over_its_render();
    folder
        .core
        .conn()
        .unwrap()
        .execute_batch(
            "UPDATE folder_files SET written_hash = NULL WHERE path = 'a.md'; DELETE FROM folder_shown;",
        )
        .unwrap();
    binned_elsewhere(&folder, &id);
    let path = dir.path().join("a.md");
    let edited = format!("{}\nMore.\n", std::fs::read_to_string(&path).unwrap());
    std::fs::write(&path, &edited).unwrap();
    let pulled = folder.pull().unwrap();
    assert_eq!(
        (pulled.removed, pulled.kept),
        (0, 1),
        "the person's edit was taken away: {pulled:?}"
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), edited);
}

#[test]
fn a_pull_keeps_a_file_the_person_reformatted_once_the_item_is_binned() {
    for behind in [0, 1] {
        let (dir, folder) = answered_notes(&["a.md"]);
        let id = id_at(&folder, "a.md");
        assert_eq!(folder.pull().unwrap().rewritten, 1);
        let path = dir.path().join("a.md");
        let reformatted = std::fs::read_to_string(&path)
            .unwrap()
            .replace("title: a.md\n", "title: \"a.md\"\n");
        assert!(reformatted.contains("\"a.md\""), "{reformatted}");
        std::fs::write(&path, &reformatted).unwrap();
        let scanned = folder.scan().unwrap();
        assert_eq!((scanned.updated, scanned.unchanged), (0, 1), "{scanned:?}");
        landed(&folder, "a.md");
        folder
            .core
            .conn()
            .unwrap()
            .execute(
                "UPDATE items SET version = 1 + ?1 WHERE id = ?2",
                rusqlite::params![behind, id],
            )
            .unwrap();
        let pulled = folder.pull().unwrap();
        assert_eq!(
            pulled.written + pulled.rewritten,
            0,
            "the pull wrote over the reformatting, so nothing below is about it: {pulled:?}"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), reformatted);
        binned_elsewhere(&folder, &id);
        let pulled = folder.pull().unwrap();
        assert_eq!(
            (pulled.removed, pulled.kept),
            (0, 1),
            "a file the person changed was taken away {behind} behind: {pulled:?}"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), reformatted);
    }
}

#[test]
fn a_pull_removes_a_file_it_found_as_its_render_once_the_item_is_binned() {
    let (dir, folder, id) = added_over_its_render();
    folder
        .core
        .conn()
        .unwrap()
        .execute(
            "UPDATE items SET state = 'trashed', version = version + 1 WHERE id = ?1",
            [&id],
        )
        .unwrap();
    let pulled = folder.pull().unwrap();
    assert_eq!(
        (pulled.removed, pulled.kept),
        (1, 0),
        "the file of an item in the bin stayed: {pulled:?}"
    );
    assert!(!dir.path().join("a.md").exists());
    let scanned = folder.scan().unwrap();
    assert_eq!((scanned.lost, scanned.missing), (0, 0), "{scanned:?}");
}

fn unrecorded(folder: &Folder) {
    folder
        .core
        .conn()
        .unwrap()
        .execute_batch(
            "UPDATE folder_files SET written_hash = NULL WHERE path = 'a.md'; DELETE FROM folder_shown;",
        )
        .unwrap();
}

#[test]
fn a_pull_keeps_a_found_file_the_person_commented_or_left_an_empty_property_in_once_binned() {
    let edits: [(&str, Edit, (usize, usize)); 3] = [
        // The witness: the same file unchanged is removed.
        ("unchanged", |text| text, (1, 0)),
        (
            "a comment",
            |text| text.replacen("---\n", "---\n# remember to ring Sam\n", 1),
            (0, 1),
        ),
        (
            "an empty property",
            |text| text.replacen("---\n", "---\ndue:\n", 1),
            (0, 1),
        ),
    ];
    let mut wrong = Vec::new();
    for (named, edit, expected) in edits {
        for before_the_fix in [false, true] {
            let (dir, folder, id) = added_over_its_render_as(Over {
                edit,
                ..Over::default()
            });
            let path = dir.path().join("a.md");
            let found = std::fs::read_to_string(&path).unwrap();
            if before_the_fix {
                unrecorded(&folder);
            }
            binned_elsewhere(&folder, &id);
            let pulled = folder.pull().unwrap();
            let left = std::fs::read_to_string(&path).ok();
            if (pulled.removed, pulled.kept) != expected
                || left != (expected.1 == 1).then(|| found.clone())
            {
                wrong.push(format!(
                    "a found file with {named}, recorded before the fix: {before_the_fix}: \
                     removed {}, kept {}\n{found}",
                    pulled.removed, pulled.kept
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_found_file_given_a_second_yaml_document_is_flagged_and_kept_once_binned() {
    let (dir, folder, id) = added_over_its_render();
    let path = dir.path().join("a.md");
    let text = std::fs::read_to_string(&path).unwrap();
    let end = text[4..].find("---\n").unwrap() + 4;
    let edited = format!("{}...\nnote: ring Sam\n{}", &text[..end], &text[end..]);
    std::fs::write(&path, &edited).unwrap();
    let scanned = folder.scan().unwrap();
    assert_eq!(scanned.updated, 0, "{scanned:?}");
    assert_eq!(scanned.flagged[0].flag, "unreadable", "{scanned:?}");

    binned_elsewhere(&folder, &id);
    let pulled = folder.pull().unwrap();
    assert_eq!((pulled.removed, pulled.kept), (0, 1), "{pulled:?}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), edited);
}

#[test]
fn a_pull_removes_a_found_file_whose_item_leaves_by_its_state() {
    let cases: [(&str, Value, bool, &str); 2] = [
        (
            "archived",
            serde_json::json!({ "query": { "state": ["active"] } }),
            false,
            "archived",
        ),
        (
            "binned",
            serde_json::json!({ "query": {} }),
            true,
            "trashed",
        ),
    ];
    let mut wrong = Vec::new();
    for (named, settings, archived, state) in cases {
        let (dir, folder, id) = added_over_its_render_as(Over {
            settings,
            archived,
            ..Over::default()
        });
        unrecorded(&folder);
        folder
            .core
            .conn()
            .unwrap()
            .execute(
                "UPDATE items SET state = ?1, version = version + 1 WHERE id = ?2",
                [state, &id],
            )
            .unwrap();
        let pulled = folder.pull().unwrap();
        if (pulled.removed, pulled.kept) != (1, 0) || dir.path().join("a.md").exists() {
            wrong.push(format!(
                "the file of an item {named} elsewhere stayed: removed {}, kept {}",
                pulled.removed, pulled.kept
            ));
            continue;
        }
        let scanned = folder.scan().unwrap();
        assert_eq!((scanned.lost, scanned.missing), (0, 0), "{scanned:?}");
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
