use super::edge_refusal_tests::{
    FOLDER_ID, NOTE, SECOND, default_refusals, flagged_at, item_of, move_that_found_its_edge_gone,
    put_shelf, status_of_file,
};
#[cfg(debug_assertions)]
use super::sweep_tests::scan_while_held;
use super::test_support::{
    BINNED_SHELF, SHELF, ScannedDir, bound_paths, deletes_queued, drop_notes,
    folder_beside_shelves, folder_with, landed, past_the_grace, queued_kinds, scanned_folder,
    set_item_state,
};
#[cfg(debug_assertions)]
use super::test_support::{scanned_folder_with, trashed_elsewhere};
use super::*;
use crate::store::{EVERY_ITEM, HeldRemoving, Removing};

fn hold_for(folder: &Folder, id: &str, by: Removing) -> HeldRemoving {
    let conn = folder.core.conn().unwrap();
    folder
        .core
        .hold_removing(&conn, vec![id.to_string()], by)
        .unwrap()
}

fn queued_between(folder: &Folder, from: &str, to: &str) -> usize {
    folder
        .core
        .queue()
        .unwrap()
        .iter()
        .filter(|row| {
            row.kind == WriteKind::CreateEdge
                && row.item_id.as_deref() == Some(from)
                && row.to_id.as_deref() == Some(to)
        })
        .count()
}

/// Each queued write's kind and item, sorted.
fn queued(folder: &Folder) -> Vec<String> {
    let mut queued: Vec<String> = folder
        .core
        .queue()
        .unwrap()
        .iter()
        .map(|row| format!("{:?} {:?}", row.kind, row.item_id))
        .collect();
    queued.sort();
    queued
}

/// A folder whose files the server has answered, with nothing queued.
fn answered(files: &[(&str, &[u8])]) -> (ScannedDir, Folder) {
    let (dir, folder) = scanned_folder();
    for (name, bytes) in files {
        std::fs::write(dir.path().join(name), bytes).unwrap();
    }
    assert_eq!(folder.scan().unwrap().created, files.len());
    for (name, _) in files {
        landed(&folder, name);
    }
    folder
        .core
        .conn()
        .unwrap()
        .execute("DELETE FROM queue", [])
        .unwrap();
    (dir, folder)
}

fn journaled_paths(folder: &Folder) -> Vec<String> {
    state::journaled(&folder.core.conn().unwrap())
        .unwrap()
        .into_iter()
        .map(|row| row.path)
        .collect()
}

/// A document and a file of other bytes, each with its new name.
const RENAMED: [(&str, &str, &[u8]); 2] = [
    ("note.md", "moved.md", b"note words\n"),
    ("archive.bin", "moved.bin", &[0x80, 0x81, 0x82]),
];

#[test]
fn a_new_file_whose_default_parent_a_removal_holds_is_one_item_and_gets_its_edge_after() {
    for (parent, by) in [
        (BINNED_SHELF, Removing::Purge),
        (SHELF, Removing::Trash),
        (SHELF, Removing::Purge),
    ] {
        let (dir, folder) = folder_beside_shelves(serde_json::json!({
            "query": {},
            "defaults": { "edges": { "parent-of": [parent] } }
        }));
        let paths = ["a.md", "archive.bin"];
        std::fs::write(dir.path().join("a.md"), "a note\n").unwrap();
        std::fs::write(dir.path().join("archive.bin"), [0x80_u8, 0x81, 0x82]).unwrap();

        let held = hold_for(&folder, parent, by);
        for pass in 0..3 {
            let report = folder
                .scan()
                .unwrap_or_else(|error| panic!("{parent} {by:?} {pass}: {error}"));
            assert_eq!(report.created, if pass == 0 { 2 } else { 0 }, "{report:?}");
            assert_eq!(queued_kinds(&folder, WriteKind::CreateItem), 2, "{pass}");
            for path in paths {
                // A pull reports the stored refusal's reason as it is.
                let told: Vec<String> = report
                    .flagged
                    .iter()
                    .filter(|flagged| flagged.path == path && flagged.flag == DEFAULT_EDGE_REFUSED)
                    .map(|flagged| flagged.reason.clone())
                    .chain(
                        default_refusals(&folder, path)
                            .into_iter()
                            .map(|refused| refused.reason),
                    )
                    .collect();
                assert_eq!(
                    told.len(),
                    if pass == 0 { 2 } else { 1 },
                    "{path}: {told:?}"
                );
                assert!(
                    told.iter()
                        .all(|reason| reason.contains("sent once the removal ends")),
                    "{told:?}"
                );
                let refused = default_refusals(&folder, path);
                assert_eq!(refused.len(), 1, "{path}");
                assert!(
                    refused[0].reason.contains("item_being_removed"),
                    "{refused:?}"
                );
                assert_eq!(status_of_file(&folder, path).flag, Some("waiting"));
                assert_eq!(
                    queued_between(&folder, parent, &item_of(&folder, path)),
                    0,
                    "{path}"
                );
            }
        }

        drop(held);
        if parent == BINNED_SHELF {
            // The purge was refused and the shelf restored.
            put_shelf(&folder, "active");
        }
        for _ in 0..2 {
            assert_eq!(folder.scan().unwrap().created, 0);
            assert_eq!(queued_kinds(&folder, WriteKind::CreateItem), 2);
            for path in paths {
                assert!(default_refusals(&folder, path).is_empty(), "{path}");
                assert_eq!(status_of_file(&folder, path).flag, None, "{path}");
                assert_eq!(
                    queued_between(&folder, parent, &item_of(&folder, path)),
                    1,
                    "{path}"
                );
            }
        }
    }
}

#[test]
fn a_new_file_waits_while_a_trash_holds_every_item_and_is_then_one_item() {
    let (dir, folder) = folder_beside_shelves(serde_json::json!({
        "query": { "types": ["core.note", "core.file"], "state": ["active", "archived"] },
        "defaults": { "edges": { "parent-of": [SHELF] } }
    }));
    let paths = ["a.md", "archive.bin"];
    std::fs::write(
        dir.path().join("a.md"),
        "---\nstate: archived\n---\na note\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("archive.bin"), [0x80_u8, 0x81, 0x82]).unwrap();

    let held = hold_for(&folder, EVERY_ITEM, Removing::Trash);
    for _ in 0..3 {
        let report = folder.scan().unwrap();
        assert_eq!(report.created, 0, "{report:?}");
        for path in paths {
            let waiting = flagged_at(&report, path, "waiting");
            assert_eq!(waiting.len(), 1, "{path}: {report:?}");
            assert!(waiting[0].contains("item_being_removed"), "{waiting:?}");
        }
        assert!(folder.core.queue().unwrap().is_empty());
        let mut waits = state::removal_waits(&folder.core.conn().unwrap()).unwrap();
        waits.sort();
        assert_eq!(waits, ["a.md", "archive.bin"]);
    }

    drop(held);
    let report = folder.scan_watching(false, Duration::ZERO).unwrap();
    assert_eq!(report.created, 2, "{report:?}");
    assert_eq!(folder.scan().unwrap().created, 0);
    assert_eq!(queued_kinds(&folder, WriteKind::CreateItem), 2);
    assert_eq!(queued_kinds(&folder, WriteKind::TransitionItem), 1);
    assert!(
        state::removal_waits(&folder.core.conn().unwrap())
            .unwrap()
            .is_empty()
    );
    for path in paths {
        let item = item_of(&folder, path);
        assert!(default_refusals(&folder, path).is_empty(), "{path}");
        assert_eq!(queued_between(&folder, SHELF, &item), 1, "{path}");
        assert_eq!(queued_between(&folder, &item, FOLDER_ID), 1, "{path}");
    }
}

#[cfg(debug_assertions)]
#[test]
fn a_new_file_is_told_only_to_wait_where_a_hold_on_every_item_starts_during_the_scan() {
    let (dir, folder) = folder_beside_shelves(serde_json::json!({
        "query": { "types": ["core.note", "core.file"], "state": ["active", "archived"] },
        "defaults": { "edges": { "in-collection": [SHELF] } }
    }));
    // Read first, and stops the scan once it has looked for a hold on every item.
    let first = dir.path().join("0.md");
    std::fs::write(&first, "---\nstate: archived\n---\nfirst words\n").unwrap();
    assert_eq!(folder.scan().unwrap().created, 1);
    let id = landed(&folder, "0.md");
    folder
        .core
        .conn()
        .unwrap()
        .execute("DELETE FROM queue", [])
        .unwrap();
    folder.pull().unwrap();
    let text = std::fs::read_to_string(&first).unwrap();
    std::fs::write(&first, text.replace("state: archived", "state: active")).unwrap();
    let new = ["a.md", "b.md", "c.bin"];
    std::fs::write(dir.path().join("a.md"), "a note\n").unwrap();
    std::fs::write(
        dir.path().join("b.md"),
        "---\nstate: archived\n---\na note\n",
    )
    .unwrap();
    std::fs::write(dir.path().join("c.bin"), [0x80_u8, 0x81, 0x82]).unwrap();

    let held = std::sync::Mutex::new(None);
    let report = scan_while_held(&folder, &format!("folder-state-decided:{id}"), || {
        *held.lock().unwrap() = Some(hold_for(&folder, EVERY_ITEM, Removing::Trash));
    })
    .unwrap();
    assert_eq!(report.created, 0, "{report:?}");
    assert_eq!(queued_kinds(&folder, WriteKind::CreateItem), 0);
    for path in new {
        let flags: Vec<&str> = report
            .flagged
            .iter()
            .filter(|flagged| flagged.path == path)
            .map(|flagged| flagged.flag)
            .collect();
        assert_eq!(flags, ["waiting"], "{path}: {report:?}");
    }

    drop(held);
    assert_eq!(folder.scan().unwrap().created, new.len());
    assert_eq!(folder.scan().unwrap().created, 0);
    assert_eq!(queued_kinds(&folder, WriteKind::CreateItem), new.len());
    for path in new {
        assert_eq!(queued_between(&folder, &item_of(&folder, path), SHELF), 1);
    }
}

#[cfg(debug_assertions)]
#[test]
fn a_save_a_hold_stops_before_its_last_write_leaves_no_edit_the_record_of_its_file_does_not_name() {
    let settings = serde_json::json!({
        "query": { "types": ["core.note"], "state": ["active", "archived"] },
        "defaults": { "type": "core.note" }
    });
    let (dir, folder) = scanned_folder_with(settings, None);
    let path = dir.path().join("a.md");
    std::fs::write(&path, "---\nstate: archived\n---\nfirst words\n").unwrap();
    assert_eq!(folder.scan().unwrap().created, 1);
    let id = landed(&folder, "a.md");
    let clear = "DELETE FROM queue";
    folder.core.conn().unwrap().execute(clear, []).unwrap();
    folder.pull().unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(
        &path,
        text.replace("state: archived", "state: active")
            .replace("first words", "second words"),
    )
    .unwrap();
    let edits = || {
        let queue = folder.core.queue().unwrap();
        let edits = queue
            .iter()
            .filter(|row| matches!(row.kind, WriteKind::UpdateItem | WriteKind::TransitionItem));
        edits.map(|row| row.id.clone()).collect::<Vec<_>>()
    };
    let unnamed = || {
        let bound = state::bound_at(&folder.core.conn().unwrap(), "a.md");
        let named = bound.unwrap().unwrap().writes.queued;
        let mut edits = edits();
        edits.retain(|id| !named.iter().any(|queued| queued.id == *id));
        edits
    };

    let held = std::sync::Mutex::new(None);
    scan_while_held(&folder, &format!("folder-state-decided:{id}"), || {
        *held.lock().unwrap() = Some(hold_for(&folder, &id, Removing::Trash));
    })
    .unwrap();
    assert_eq!(unnamed(), Vec::<String>::new());
    drop(held);
    folder.scan().unwrap();
    assert_eq!(edits().len(), 2);
    assert_eq!(unnamed(), Vec::<String>::new());
}

/// The record of a file whose first writes a hold refused after its item was made, of which only the item's create is queued.
fn first_writes_refused(folder: &Folder, path: &str, changes: Vec<state::Change>) -> String {
    let id = item_of(folder, path);
    let held = hold_for(folder, &id, Removing::Trash);
    let reason = local_refusal_reason(&folder.core.refuse_removing(&id).unwrap_err());
    drop(held);
    let conn = folder.core.conn().unwrap();
    conn.execute_batch(
        "DELETE FROM queue WHERE kind != 'create_item';
         DELETE FROM edges;
         UPDATE items SET state = 'active' WHERE type = 'core.note';",
    )
    .unwrap();
    let mut bound = state::bound_at(&conn, path).unwrap().unwrap();
    bound.writes.queued.clear();
    bound.writes.refused = changes
        .into_iter()
        .map(|change| state::Refused {
            write: None,
            change,
            save: bound.writes.save,
            reason: reason.clone(),
            after: None,
        })
        .collect();
    state::bind(&conn, &bound).unwrap();
    id
}

fn refused_at(folder: &Folder, path: &str) -> usize {
    let bound = state::bound_at(&folder.core.conn().unwrap(), path).unwrap();
    bound.unwrap().writes.refused.len()
}

#[test]
fn a_placement_and_an_archive_recorded_as_refused_by_a_hold_are_sent_once_it_ends() {
    let (dir, folder) = folder_beside_shelves(serde_json::json!({ "query": {} }));
    std::fs::write(
        dir.path().join("new.md"),
        "---\nstate: archived\n---\nmy words\n",
    )
    .unwrap();
    assert_eq!(folder.scan().unwrap().created, 1);
    let id = first_writes_refused(
        &folder,
        "new.md",
        vec![
            state::Change::State(ItemState::Archived),
            state::Change::InitialPlacement,
        ],
    );
    let held = hold_for(&folder, &id, Removing::Trash);

    assert_eq!(folder.scan().unwrap().created, 0);
    assert_eq!(status_of_file(&folder, "new.md").flag, Some("waiting"));
    assert_eq!(folder.waiting_on_removals().unwrap(), ["new.md"]);
    assert_eq!(refused_at(&folder, "new.md"), 2);
    assert_eq!(folder.core.queue().unwrap().len(), 1);

    drop(held);
    for _ in 0..2 {
        assert_eq!(folder.scan().unwrap().created, 0);
        assert_eq!(refused_at(&folder, "new.md"), 0);
        assert_eq!(queued_between(&folder, &id, FOLDER_ID), 1);
        assert_eq!(queued_kinds(&folder, WriteKind::TransitionItem), 1);
        assert_eq!(folder.core.queue().unwrap().len(), 3);
    }
}

#[test]
fn a_default_edge_recorded_as_refused_beside_the_placement_is_kept_in_the_bin_and_sent_after() {
    let (dir, folder) = folder_beside_shelves(serde_json::json!({
        "query": {},
        "defaults": { "edges": { "in-collection": [SHELF] } }
    }));
    std::fs::write(dir.path().join("new.md"), "my words\n").unwrap();
    assert_eq!(folder.scan().unwrap().created, 1);
    let id = first_writes_refused(
        &folder,
        "new.md",
        vec![
            state::Change::DefaultEdge {
                line: state::Line {
                    edge_type: "in-collection".into(),
                    end: marfa_rules::catalog::End::From,
                    other: SHELF.into(),
                },
                file: false,
            },
            state::Change::InitialPlacement,
        ],
    );
    set_item_state(&folder, &id, "trashed");
    for _ in 0..2 {
        assert_eq!(folder.scan().unwrap().created, 0);
        assert_eq!(refused_at(&folder, "new.md"), 2);
        assert_eq!(queued_kinds(&folder, WriteKind::CreateEdge), 0);
    }

    folder.core.restore_item(&id).unwrap();
    for _ in 0..2 {
        assert_eq!(folder.scan().unwrap().created, 0);
        assert_eq!(refused_at(&folder, "new.md"), 0);
        assert_eq!(queued_between(&folder, &id, FOLDER_ID), 1);
        assert_eq!(queued_between(&folder, &id, SHELF), 1);
        assert_eq!(queued_kinds(&folder, WriteKind::CreateEdge), 2);
    }
}

#[test]
fn a_file_that_waits_out_a_hold_on_every_item_keeps_what_let_it_in() {
    let threshold =
        serde_json::json!({ "query": {}, "addition_threshold": { "files": 2, "fraction": 0.0 } });
    let names = ["a.md", "b.md", "c.md"];

    // The first scan lets every file in.
    let (dir, folder) = folder_with(FOLDER_ID, threshold.clone(), None);
    drop_notes(dir.path(), &names);
    let held = hold_for(&folder, EVERY_ITEM, Removing::Trash);
    for _ in 0..2 {
        let report = folder.scan().unwrap();
        assert_eq!(
            (report.created, report.paused_additions),
            (0, 0),
            "{report:?}"
        );
    }
    drop(held);
    let report = folder.scan().unwrap();
    assert_eq!(
        (report.created, report.paused_additions),
        (3, 0),
        "{report:?}"
    );

    // A confirmation lets the files it names in.
    let (dir, folder) = folder_with(FOLDER_ID, threshold.clone(), None);
    drop_notes(dir.path(), &["first.md"]);
    assert_eq!(folder.scan().unwrap().created, 1);
    landed(&folder, "first.md");
    folder.pull().unwrap();
    drop_notes(dir.path(), &names);
    assert_eq!(folder.scan().unwrap().paused_additions, 3);
    let held = hold_for(&folder, EVERY_ITEM, Removing::Trash);
    folder.confirm(ConfirmKind::Every, None).unwrap();
    let report = folder.scan().unwrap();
    assert_eq!(
        (report.created, report.paused_additions),
        (0, 0),
        "{report:?}"
    );
    drop(held);
    let report = folder.scan().unwrap();
    assert_eq!(
        (report.created, report.paused_additions),
        (3, 0),
        "{report:?}"
    );

    // The witness: without a confirmation the same files are paused.
    let (dir, folder) = folder_with(FOLDER_ID, threshold, None);
    drop_notes(dir.path(), &["first.md"]);
    assert_eq!(folder.scan().unwrap().created, 1);
    drop_notes(dir.path(), &names);
    let held = hold_for(&folder, EVERY_ITEM, Removing::Trash);
    assert_eq!(folder.scan().unwrap().paused_additions, 0);
    drop(held);
    let report = folder.scan().unwrap();
    assert_eq!(
        (report.created, report.paused_additions),
        (0, 3),
        "{report:?}"
    );
}

#[test]
fn a_file_whose_binned_item_a_removal_holds_waits_bound_and_is_a_new_item_after() {
    let (dir, folder) = answered(&[("note.md", b"note words\n")]);
    let id = item_of(&folder, "note.md");
    set_item_state(&folder, &id, "trashed");
    std::fs::write(dir.path().join("note.md"), "note words, edited\n").unwrap();
    let held = hold_for(&folder, &id, Removing::Purge);
    for _ in 0..2 {
        let report = folder.scan().unwrap();
        assert_eq!(
            flagged_at(&report, "note.md", "waiting").len(),
            1,
            "{report:?}"
        );
        assert_eq!(report.requeued, 0, "{report:?}");
        assert_eq!(bound_paths(&folder), [("note.md".into(), id.clone())]);
        assert!(folder.core.queue().unwrap().is_empty());
    }

    drop(held);
    let report = folder.scan().unwrap();
    assert_eq!(report.requeued, 1, "{report:?}");
    assert_eq!(queued_kinds(&folder, WriteKind::CreateItem), 1);
    assert_ne!(item_of(&folder, "note.md"), id);
}

#[test]
fn an_edit_to_a_file_whose_item_a_removal_holds_waits_and_is_sent_after() {
    for (name, _, bytes) in RENAMED {
        let (dir, folder) = answered(&[(name, bytes)]);
        let id = item_of(&folder, name);
        let held = hold_for(&folder, &id, Removing::Trash);
        let mut edited = bytes.to_vec();
        edited.extend_from_slice(b"more\n");
        std::fs::write(dir.path().join(name), &edited).unwrap();
        for _ in 0..2 {
            let report = folder.scan().unwrap();
            assert_eq!(flagged_at(&report, name, "waiting").len(), 1, "{report:?}");
            assert_eq!(report.updated, 0, "{report:?}");
            assert!(folder.core.queue().unwrap().is_empty(), "{name}");
        }

        drop(held);
        let report = folder.scan().unwrap();
        assert_eq!(report.updated, 1, "{name}: {report:?}");
        assert_eq!(queued_kinds(&folder, WriteKind::UpdateItem), 1, "{name}");
        assert_eq!(folder.scan().unwrap().updated, 0, "{name}");
    }
}

#[test]
fn a_missing_file_whose_item_a_removal_holds_is_not_deleted_until_the_hold_ends() {
    let (dir, folder) = answered(&[("note.md", b"note words\n")]);
    let id = item_of(&folder, "note.md");
    folder.pull().unwrap();
    std::fs::remove_file(dir.path().join("note.md")).unwrap();
    assert_eq!(folder.scan().unwrap().missing, 1);
    past_the_grace(&folder, "note.md");
    let held = hold_for(&folder, &id, Removing::Trash);
    for _ in 0..2 {
        folder.scan().unwrap();
        assert!(deletes_queued(&folder).is_empty());
        assert_eq!(journaled_paths(&folder), ["note.md"]);
        assert_eq!(folder.waiting_on_removals().unwrap(), ["note.md"]);
    }

    drop(held);
    folder.scan().unwrap();
    assert_eq!(deletes_queued(&folder).len(), 1);
    folder.scan().unwrap();
    assert!(folder.waiting_on_removals().unwrap().is_empty());
}

#[test]
fn a_missing_files_delete_a_hold_put_off_is_waited_on_through_a_pass_that_sweeps_nothing() {
    let (dir, folder) = answered(&[("note.md", b"note words\n")]);
    let id = item_of(&folder, "note.md");
    folder.pull().unwrap();
    std::fs::remove_file(dir.path().join("note.md")).unwrap();
    assert_eq!(folder.scan().unwrap().missing, 1);
    past_the_grace(&folder, "note.md");
    let held = hold_for(&folder, &id, Removing::Trash);
    folder.scan().unwrap();
    assert_eq!(folder.waiting_on_removals().unwrap(), ["note.md"]);

    folder.scan_holding_missing().unwrap();
    assert!(deletes_queued(&folder).is_empty());
    assert_eq!(folder.waiting_on_removals().unwrap(), ["note.md"]);

    drop(held);
    folder.scan().unwrap();
    assert_eq!(deletes_queued(&folder).len(), 1);
}

#[test]
fn a_file_deleted_while_it_waited_on_a_hold_is_no_longer_waited_on() {
    let (dir, folder) = scanned_folder();
    std::fs::write(dir.path().join("a.md"), "a note\n").unwrap();
    let _held = hold_for(&folder, EVERY_ITEM, Removing::Trash);
    folder.scan().unwrap();
    // The witness: the file waits while it is there.
    assert_eq!(folder.waiting_on_removals().unwrap(), ["a.md"]);

    std::fs::remove_file(dir.path().join("a.md")).unwrap();
    let report = folder.scan().unwrap();
    assert!(report.flagged.is_empty(), "{report:?}");
    assert!(folder.waiting_on_removals().unwrap().is_empty());
}

#[test]
fn an_edge_line_added_to_a_file_whose_item_a_removal_holds_waits_and_is_sent_after() {
    let (dir, folder) = folder_beside_shelves(serde_json::json!({ "query": {} }));
    std::fs::write(dir.path().join("note.md"), "note words\n").unwrap();
    assert_eq!(folder.scan().unwrap().created, 1);
    landed(&folder, "note.md");
    folder
        .core
        .conn()
        .unwrap()
        .execute("DELETE FROM queue", [])
        .unwrap();
    let id = item_of(&folder, "note.md");

    let held = hold_for(&folder, &id, Removing::Trash);
    std::fs::write(
        dir.path().join("note.md"),
        format!("---\nin-collection: \"[[{SHELF}]]\"\n---\nnote words\n"),
    )
    .unwrap();
    for pass in 0..2 {
        let report = folder.scan().unwrap();
        if pass == 0 {
            assert_eq!(
                flagged_at(&report, "note.md", "waiting").len(),
                1,
                "{report:?}"
            );
        }
        assert!(
            flagged_at(&report, "note.md", "edges").is_empty(),
            "{report:?}"
        );
        assert_eq!(status_of_file(&folder, "note.md").flag, Some("waiting"));
        assert_eq!(folder.waiting_on_removals().unwrap(), ["note.md"]);
        assert_eq!(queued_between(&folder, &id, SHELF), 0);
    }

    drop(held);
    folder.scan().unwrap();
    assert_eq!(queued_between(&folder, &id, SHELF), 1);
    assert_eq!(status_of_file(&folder, "note.md").flag, None);
    folder.scan().unwrap();
    assert!(folder.waiting_on_removals().unwrap().is_empty());
}

#[cfg(debug_assertions)]
#[test]
fn a_paused_addition_that_waits_out_a_hold_on_every_item_stays_paused() {
    let _clock = crate::clock::ManualClock::set(crate::clock::alone());
    let (dir, folder) = folder_with(
        FOLDER_ID,
        serde_json::json!({ "query": {}, "addition_threshold": { "files": 2, "fraction": 0.0 } }),
        None,
    );
    drop_notes(dir.path(), &["first.md"]);
    assert_eq!(folder.scan().unwrap().created, 1);
    drop_notes(dir.path(), &["a.md", "b.md"]);
    assert_eq!(folder.scan().unwrap().created, 2);
    drop_notes(dir.path(), &["c.md"]);
    let report = folder.scan().unwrap();
    assert_eq!(
        (report.created, report.paused_additions),
        (0, 1),
        "{report:?}"
    );

    let held = hold_for(&folder, EVERY_ITEM, Removing::Trash);
    let report = folder.scan().unwrap();
    assert_eq!(
        flagged_at(&report, "c.md", "waiting").len(),
        1,
        "{report:?}"
    );
    assert_eq!(
        state::paused_additions(&folder.core.conn().unwrap()).unwrap(),
        ["c.md"]
    );
    drop(held);
    // Past the window, so only the standing pause keeps the file back.
    crate::clock::advance(Duration::from_secs(20 * 60));
    let report = folder.scan().unwrap();
    assert_eq!(
        (report.created, report.paused_additions),
        (0, 1),
        "{report:?}"
    );
}

#[test]
fn removal_ends_are_heard_until_the_listener_is_dropped() {
    let (_dir, folder) = scanned_folder();
    let heard = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let listening = folder.core.on_removal_ended({
        let heard = heard.clone();
        move || {
            heard.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    });
    drop(hold_for(&folder, EVERY_ITEM, Removing::Trash));
    assert_eq!(heard.load(std::sync::atomic::Ordering::SeqCst), 1);
    drop(listening);
    drop(hold_for(&folder, EVERY_ITEM, Removing::Trash));
    assert_eq!(heard.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[test]
fn an_edge_remade_after_its_move_found_it_gone_waits_while_a_removal_holds_its_source() {
    for (state, by) in [("active", Removing::Trash), ("trashed", Removing::Purge)] {
        let (dir, folder, moved) = move_that_found_its_edge_gone();
        let text = std::fs::read_to_string(dir.path().join("a.md")).unwrap();
        set_item_state(&folder, NOTE, state);
        let held = hold_for(&folder, NOTE, by);
        let remade = |folder: &Folder| queued_between(folder, NOTE, SECOND);
        for _ in 0..2 {
            assert_eq!(folder.make_edges_gone_before_their_move().unwrap(), 0);
            folder.settle_answers().unwrap();
            let writes = state::bound_at(&folder.core.conn().unwrap(), "a.md")
                .unwrap()
                .unwrap()
                .writes;
            assert!(
                writes.queued.iter().any(|queued| queued.id == moved.id),
                "{state}: {writes:?}"
            );
            assert!(writes.refused.is_empty(), "{state}: {writes:?}");
            assert_eq!(remade(&folder), 0);
        }
        assert_eq!(
            std::fs::read_to_string(dir.path().join("a.md")).unwrap(),
            text
        );

        drop(held);
        set_item_state(&folder, NOTE, "active");
        assert_eq!(folder.make_edges_gone_before_their_move().unwrap(), 1);
        assert_eq!(remade(&folder), 1, "{state}");
        assert_eq!(folder.make_edges_gone_before_their_move().unwrap(), 0);
    }
}

#[test]
fn a_file_renamed_while_a_removal_holds_its_item_keeps_it_and_is_renamed_once_the_hold_ends() {
    for (from, to, bytes) in RENAMED {
        // The witness: the writes the same rename queues with no hold.
        let control = {
            let (dir, folder) = answered(&[(from, bytes)]);
            std::fs::rename(dir.path().join(from), dir.path().join(to)).unwrap();
            assert_eq!(folder.scan().unwrap().renamed, 1, "{from}");
            queued(&folder)
        };
        assert!(!control.is_empty(), "{from}: a rename queued nothing");
        for (every, by) in [
            (false, Removing::Trash),
            (false, Removing::Purge),
            (true, Removing::Trash),
        ] {
            let (dir, folder) = answered(&[(from, bytes)]);
            let id = item_of(&folder, from);
            let held = hold_for(&folder, if every { EVERY_ITEM } else { &id }, by);
            std::fs::rename(dir.path().join(from), dir.path().join(to)).unwrap();
            for _ in 0..2 {
                let report = folder.scan().unwrap();
                assert_eq!(report.renamed, 0, "{to} {by:?}: {report:?}");
                assert_eq!(report.missing, 0, "{to} {by:?}: {report:?}");
                assert_eq!(flagged_at(&report, to, "waiting").len(), 1, "{report:?}");
                assert_eq!(bound_paths(&folder), [(to.into(), id.clone())]);
                assert!(journaled_paths(&folder).is_empty(), "{to} {by:?}");
                assert!(folder.core.queue().unwrap().is_empty(), "{to} {by:?}");
            }

            drop(held);
            let report = folder.scan().unwrap();
            assert_eq!(report.renamed, 1, "{to} {by:?}: {report:?}");
            assert!(report.flagged.is_empty(), "{report:?}");
            assert_eq!(queued(&folder).len(), control.len(), "{to} {by:?}");
            assert_eq!(bound_paths(&folder), [(to.into(), id.clone())]);
            let again = folder.scan().unwrap();
            assert_eq!((again.renamed, again.updated), (0, 0), "{again:?}");
            assert_eq!(queued(&folder).len(), control.len(), "{to} {by:?}");
        }
    }
}

#[cfg(debug_assertions)]
#[test]
fn a_hold_that_outlasts_the_rename_grace_lets_no_sweep_delete_the_renamed_files_item() {
    let _clock = crate::clock::alone();
    crate::clock::set_manual(true);
    for (from, to, bytes) in RENAMED {
        let (dir, folder) = answered(&[(from, bytes)]);
        let id = item_of(&folder, from);
        let held = hold_for(&folder, &id, Removing::Trash);
        std::fs::rename(dir.path().join(from), dir.path().join(to)).unwrap();
        folder.scan().unwrap();
        crate::clock::advance(RENAME_GRACE * 2);
        for _ in 0..2 {
            folder.scan().unwrap();
            assert!(deletes_queued(&folder).is_empty(), "{to}");
            assert!(folder.core.get(&id).unwrap().is_some(), "{to}");
            assert_eq!(bound_paths(&folder), [(to.into(), id.clone())]);
        }

        drop(held);
        assert_eq!(folder.scan().unwrap().renamed, 1, "{to}");
        crate::clock::advance(RENAME_GRACE * 2);
        folder.scan().unwrap();
        assert!(deletes_queued(&folder).is_empty(), "{to}");
    }
    crate::clock::set_manual(false);
}

#[cfg(debug_assertions)]
#[test]
fn a_rename_whose_trash_ends_with_its_item_in_the_bin_is_dropped_and_the_file_reads_as_unmoved() {
    for (from, to, bytes) in RENAMED {
        // The witness: a file that never moved, whose item went to the bin.
        let control = {
            let (dir, folder) = answered(&[(from, bytes)]);
            trashed_elsewhere(&folder, &item_of(&folder, from));
            let report = folder.scan().unwrap();
            folder.pull().unwrap();
            (
                report.lost,
                report.requeued,
                dir.path().join(from).exists(),
                queued(&folder).len(),
            )
        };

        let (dir, folder) = answered(&[(from, bytes)]);
        let id = item_of(&folder, from);
        let held = hold_for(&folder, &id, Removing::Trash);
        std::fs::rename(dir.path().join(from), dir.path().join(to)).unwrap();
        folder.scan().unwrap();
        trashed_elsewhere(&folder, &id);
        drop(held);
        let report = folder.scan().unwrap();
        folder.pull().unwrap();
        assert_eq!(report.renamed, 0, "{to}: {report:?}");
        assert_eq!(
            (
                report.lost,
                report.requeued,
                dir.path().join(to).exists(),
                queued(&folder).len(),
            ),
            control,
            "{to}: {report:?}"
        );
        assert!(!dir.path().join(from).exists(), "{from}");
    }
}

#[test]
fn a_settling_file_renamed_while_a_removal_holds_its_item_keeps_it() {
    let (dir, folder) = answered(&[("archive.bin", &[0x80, 0x81, 0x82])]);
    let id = item_of(&folder, "archive.bin");
    let held = hold_for(&folder, &id, Removing::Trash);
    std::fs::rename(dir.path().join("archive.bin"), dir.path().join("moved.bin")).unwrap();
    std::fs::write(dir.path().join("moved.bin"), [0x80_u8, 0x81, 0x82, 0x83]).unwrap();
    let report = folder
        .scan_watching(true, Duration::from_secs(3600))
        .unwrap();
    assert_eq!(report.renamed, 0, "{report:?}");
    assert_eq!(
        flagged_at(&report, "moved.bin", "waiting").len(),
        1,
        "{report:?}"
    );
    assert_eq!(bound_paths(&folder), [("moved.bin".into(), id.clone())]);
    assert!(journaled_paths(&folder).is_empty());
    assert!(folder.core.queue().unwrap().is_empty());

    drop(held);
    let report = folder.scan().unwrap();
    assert_eq!(report.renamed, 1, "{report:?}");
    assert_eq!(bound_paths(&folder), [("moved.bin".into(), id)]);
    assert!(!folder.core.queue().unwrap().is_empty());
}

#[cfg(debug_assertions)]
#[test]
fn a_watch_at_rest_reads_a_file_that_waited_on_a_hold_once_the_hold_ends() {
    use super::held_links_tests::{nothing_found, online_folder};
    use super::probe::Probe;
    use super::test_support::bound_item;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Instant;
    let alone = crate::clock::alone();
    let (dir, folder, server) = online_folder(nothing_found());
    // No server, so no change from it wakes the watch.
    drop(server);
    std::fs::write(dir.path().join("a.md"), "a note\n").unwrap();
    let held = hold_for(&folder, EVERY_ITEM, Removing::Trash);
    let _clock = crate::clock::ManualClock::set(alone);
    let probe = std::sync::Arc::new(Probe::default());
    let stop = AtomicBool::new(false);
    // Moves the manual clock a second at a time, each once the watch waits on it.
    let seconds = |count: usize, done: &dyn Fn() -> bool| {
        for _ in 0..count {
            let by = Instant::now() + Duration::from_secs(20);
            while !probe.waits_on_the_clock() {
                assert!(Instant::now() < by, "the watch never waited on the clock");
                std::thread::sleep(Duration::from_millis(1));
            }
            if done() {
                return true;
            }
            crate::clock::advance(Duration::from_secs(1));
        }
        false
    };
    std::thread::scope(|scope| {
        let watching = scope.spawn(|| {
            let _heard = probe.install();
            folder.watch(&stop, |_| Ok::<(), ()>(()))
        });
        assert!(seconds(30, &|| folder.waiting_on_removals().unwrap() == ["a.md"]));
        // Long enough for the watch to come to rest.
        seconds(30, &|| false);
        let resting = probe.passes();
        seconds(30, &|| false);
        assert_eq!(probe.passes(), resting, "the watch is not at rest");
        assert!(bound_item(&folder, "a.md").is_none());

        drop(held);
        let read = seconds(5, &|| bound_item(&folder, "a.md").is_some());
        stop.store(true, Ordering::SeqCst);
        let _ = watching.join().unwrap();
        assert!(read, "the watch never read the file");
    });
}
