use super::test_support::{
    bound_item, deletes_queued, folder_with, landed, limited, past_the_grace, watched_notes_in,
};
use super::*;
use crate::model::WriteKind;

fn notes_folder(id: &str) -> (tempfile::TempDir, Folder) {
    folder_with(
        id,
        serde_json::json!({ "query": { "types": ["core.note"] } }),
        None,
    )
}

fn note(dir: &Path, folder: &Folder, name: &str, words: &str) -> String {
    std::fs::write(dir.join(name), words).unwrap();
    assert_eq!(folder.scan().unwrap().created, 1);
    let item = landed(folder, name);
    folder.pull().unwrap();
    item
}

fn rename(dir: &Path, from: &str, to: &str) {
    std::fs::rename(dir.join(from), dir.join(to)).unwrap();
}

/// Each carried item: its id, the path it was bound at and the file that carries it.
fn records(folder: &Folder) -> Vec<(String, String, String)> {
    state::every_carried(&folder.core.conn().unwrap())
        .unwrap()
        .into_iter()
        .map(|record| {
            (
                record.item_id().to_string(),
                record.home.clone(),
                record.carrier().to_string(),
            )
        })
        .collect()
}

fn journaled(folder: &Folder) -> Vec<(String, String, Option<state::Kept>)> {
    state::journaled(&folder.core.conn().unwrap())
        .unwrap()
        .into_iter()
        .map(|row| (row.path, row.item_id, row.kept))
        .collect()
}

fn bindings(folder: &Folder) -> Vec<(String, String)> {
    state::bound_paths(&folder.core.conn().unwrap()).unwrap()
}

fn queued(folder: &Folder, kind: WriteKind, item: &str) -> usize {
    folder
        .core
        .queue()
        .unwrap()
        .iter()
        .filter(|write| write.kind == kind && write.item_id.as_deref() == Some(item))
        .count()
}

fn placements_moved(folder: &Folder) -> usize {
    folder
        .core
        .queue()
        .unwrap()
        .iter()
        .filter(|write| write.kind == WriteKind::UpdateEdge)
        .count()
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name != STATE_DIR)
        .collect();
    names.sort();
    names
}

fn pinned(folder: &Folder, item: &str) -> bool {
    crate::store::pinned(&folder.core.conn().unwrap(), item).unwrap()
}

fn read(dir: &Path, name: &str) -> String {
    std::fs::read_to_string(dir.join(name)).unwrap()
}

#[test]
fn another_note_moved_onto_a_carried_path_keeps_the_carried_item() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = notes_folder("01a00000-0000-7000-8000-00000000d001");
    let a = note(dir.path(), &folder, "note.md", "the first words\n");
    let b = note(dir.path(), &folder, "other.md", "other words\n");
    rename(dir.path(), "note.md", "note.bin");
    assert_eq!(folder.scan().unwrap().carried, 1);
    rename(dir.path(), "other.md", "note.md");
    for _ in 0..2 {
        let scanned = folder.scan().unwrap();
        let theirs = read(dir.path(), "note.md");
        assert_eq!((scanned.created, scanned.carried), (0, 1), "{scanned:?}");
        assert_eq!(bindings(&folder), [("note.md".into(), b.clone())]);
        assert_eq!(
            records(&folder),
            [(a.clone(), "note.md".into(), "note.bin".into())]
        );
        assert_eq!(journaled(&folder), []);
        let moved = placements_moved(&folder);
        let pulled = folder.pull().unwrap();
        assert!(
            pulled
                .flagged
                .iter()
                .any(|file| file.item.as_deref() == Some(a.as_str())
                    && file.flag == "carried"
                    && file.path == "note.md"
                    && file.reason.contains("note.bin")),
            "{pulled:?}"
        );
        assert_eq!((pulled.written, pulled.moved, pulled.beside), (0, 0, 0));
        assert_eq!(names(dir.path()), ["note.bin", "note.md"]);
        assert_eq!(read(dir.path(), "note.md"), theirs);
        assert_eq!(placements_moved(&folder), moved);
        assert!(deletes_queued(&folder).is_empty());
    }
    rename(dir.path(), "note.bin", "back.md");
    let back = folder.scan().unwrap();
    assert_eq!((back.renamed, back.created), (1, 0), "{back:?}");
    assert_eq!(
        bindings(&folder),
        [("back.md".into(), a), ("note.md".into(), b)]
    );
    assert_eq!(records(&folder), []);
}

#[test]
fn a_rename_and_a_move_onto_its_path_in_one_pass_carry_before_the_claim() {
    for carried in [true, false] {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = notes_folder("01a00000-0000-7000-8000-00000000d002");
        let a = note(dir.path(), &folder, "note.md", "the first words\n");
        let b = note(dir.path(), &folder, "other.md", "other words\n");
        if carried {
            rename(dir.path(), "note.md", "note.bin");
        }
        rename(dir.path(), "other.md", "note.md");
        let scanned = folder.scan().unwrap();
        let pulled = folder.pull().unwrap();
        if carried {
            assert_eq!(bindings(&folder), [("note.md".into(), b)]);
            assert_eq!(scanned.carried, 1, "{scanned:?}");
            assert_eq!(records(&folder), [(a, "note.md".into(), "note.bin".into())]);
            assert_eq!(names(dir.path()), ["note.bin", "note.md"]);
        } else {
            // The witness: with the first file's bytes gone, the pull writes its item a file again.
            assert_eq!(pulled.written, 1, "{pulled:?}");
            assert_eq!(names(dir.path()), ["note (2).md", "note.md"]);
        }
    }
}

fn heard(from: PathBuf, to: PathBuf) -> notify::Event {
    notify::Event::new(notify::EventKind::Modify(notify::event::ModifyKind::Name(
        notify::event::RenameMode::Both,
    )))
    .add_path(from)
    .add_path(to)
}

#[test]
fn a_quick_pass_that_would_set_a_bound_item_aside_walks_first() {
    for carried in [true, false] {
        let (dir, folder, server, mut passes) = watched_notes_in(
            serde_json::json!({ "query": { "types": ["core.note"] } }),
            &["note.md", "other.md", "third.md"],
        );
        let (a, b) = (
            bound_item(&folder, "note.md").unwrap(),
            bound_item(&folder, "other.md").unwrap(),
        );
        for id in [&a, &b] {
            limited(&server, &folder, id);
        }
        if carried {
            rename(dir.path(), "note.md", "note.bin");
        }
        rename(dir.path(), "other.md", "note.md");
        passes
            .hearing(
                &folder,
                &[heard(
                    dir.path().join("other.md"),
                    dir.path().join("note.md"),
                )],
            )
            .unwrap();
        if carried {
            assert_eq!(bound_item(&folder, "note.md"), Some(b));
            assert_eq!(records(&folder), [(a, "note.md".into(), "note.bin".into())]);
            assert_eq!(names(dir.path()), ["note.bin", "note.md", "third.md"]);
        } else {
            // The witness: with the first file's bytes gone, the pull writes its item a file again.
            assert_eq!(
                names(dir.path()),
                ["note (2).md", "note.md", "third.md"],
                "{a} {b}"
            );
        }
    }
}

#[test]
fn a_new_file_at_the_old_path_of_an_item_whose_carrier_is_gone_is_its_save() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = notes_folder("01a00000-0000-7000-8000-00000000d017");
    let a = note(dir.path(), &folder, "note.md", "the first words\n");
    rename(dir.path(), "note.md", "note.bin");
    folder.scan().unwrap();
    std::fs::remove_file(dir.path().join("note.bin")).unwrap();
    std::fs::write(dir.path().join("note.md"), "saved again\n").unwrap();
    let scanned = folder.scan().unwrap();
    assert_eq!((scanned.created, scanned.updated), (0, 1), "{scanned:?}");
    assert_eq!(bindings(&folder), [("note.md".into(), a.clone())]);
    assert_eq!(queued(&folder, WriteKind::UpdateItem, &a), 1);
    assert_eq!((records(&folder), journaled(&folder)), (vec![], vec![]));
}

#[test]
fn two_items_carried_from_one_path_are_released_one_at_a_time() {
    for nameless in [false, true] {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = notes_folder("01a00000-0000-7000-8000-00000000d018");
        let a = note(dir.path(), &folder, "note.md", "the first words\n");
        let b = note(dir.path(), &folder, "other.md", "other words\n");
        rename(dir.path(), "note.md", "a.bin");
        folder.scan().unwrap();
        rename(dir.path(), "other.md", "note.md");
        folder.scan().unwrap();
        rename(dir.path(), "note.md", "b.bin");
        folder.scan().unwrap();
        assert_eq!(records(&folder).len(), 2);
        assert_eq!(bindings(&folder), []);
        std::fs::remove_file(dir.path().join("a.bin")).unwrap();
        std::fs::remove_file(dir.path().join("b.bin")).unwrap();
        if nameless {
            std::fs::write(dir.path().join("note.md"), "saved again\n").unwrap();
        }
        let scanned = folder.scan().unwrap();
        assert_eq!(scanned.created, 0, "{scanned:?}");
        assert_eq!(records(&folder), []);
        assert_eq!(bindings(&folder), [("note.md".into(), b.clone())]);
        let kept = journaled(&folder);
        assert!(
            kept.iter().any(|(path, item, kept)| path == "note.md"
                && *item == a
                && matches!(kept, Some(state::Kept::Unsure(_)))),
            "{kept:?}"
        );
        let bound = state::bound_at(&folder.core.conn().unwrap(), "note.md").unwrap();
        assert_eq!(
            bound.unwrap().content_hash == state::hash(b"saved again\n"),
            nameless,
            "the file at the path is the save of the item last bound there"
        );
        let missing = kept.iter().any(|(_, item, _)| *item == b);
        assert_eq!(missing, !nameless, "{kept:?}");
        assert!(folder.core.get(&a).unwrap().is_some());
        assert!(deletes_queued(&folder).is_empty());
        past_the_grace(&folder, "note.md");
        folder.scan().unwrap();
        assert_eq!(queued(&folder, WriteKind::DeleteItem, &a), 0);
        // The witness: the one missing at the path, gone under every name, goes as any file does.
        assert_eq!(
            queued(&folder, WriteKind::DeleteItem, &b),
            usize::from(!nameless)
        );
    }
}

#[cfg(unix)]
#[test]
fn a_missing_file_that_cannot_be_carried_yet_is_not_let_go_while_its_carrier_stands() {
    for carrier in [true, false] {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = notes_folder("01a00000-0000-7000-8000-00000000d021");
        let a = note(dir.path(), &folder, "note.md", "the first words\n");
        if carrier {
            rename(dir.path(), "note.md", "note.bin");
        } else {
            std::fs::remove_file(dir.path().join("note.md")).unwrap();
        }
        // A link at the path cannot be read, so the landing cannot settle.
        std::os::unix::fs::symlink("nowhere", dir.path().join("note.md")).unwrap();
        {
            let conn = folder.core.conn().unwrap();
            let mut bound = state::bound_at(&conn, "note.md").unwrap().unwrap();
            let before = bound.clone();
            bound.writes.landing = Some(state::Landing {
                before: Some(Box::new(before)),
            });
            state::bind(&conn, &bound).unwrap();
        }
        if !carrier {
            // The witness: with no carrier it is journaled and goes past the grace. The link would hold it.
            std::fs::remove_file(dir.path().join("note.md")).unwrap();
            assert_eq!(folder.scan().unwrap().missing, 1);
            past_the_grace(&folder, "note.md");
            folder.scan().unwrap();
            assert_eq!(queued(&folder, WriteKind::DeleteItem, &a), 1);
            continue;
        }
        let scanned = folder.scan().unwrap();
        assert_eq!((scanned.missing, scanned.carried), (0, 1), "{scanned:?}");
        assert_eq!(journaled(&folder), []);
        assert_eq!(bindings(&folder), [("note.md".into(), a.clone())]);
        std::fs::remove_file(dir.path().join("note.md")).unwrap();
        folder.scan().unwrap();
        assert_eq!(
            records(&folder),
            [(a.clone(), "note.md".into(), "note.bin".into())]
        );
        assert!(deletes_queued(&folder).is_empty());
    }
}

#[test]
fn a_new_file_at_a_carried_items_old_path_is_a_new_item() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = notes_folder("01a00000-0000-7000-8000-00000000d015");
    let a = note(dir.path(), &folder, "note.md", "the first words\n");
    rename(dir.path(), "note.md", "note.bin");
    folder.scan().unwrap();
    std::fs::write(dir.path().join("note.md"), "a different note altogether\n").unwrap();
    let scanned = folder.scan().unwrap();
    assert_eq!((scanned.created, scanned.updated), (1, 0), "{scanned:?}");
    assert!(
        !scanned.flagged.iter().any(|file| file.flag == "waiting"),
        "{scanned:?}"
    );
    let new = landed(&folder, "note.md");
    assert_ne!(new, a);
    let carried = [(a.clone(), "note.md".to_string(), "note.bin".to_string())];
    assert_eq!(records(&folder), carried);
    assert_eq!(queued(&folder, WriteKind::UpdateItem, &a), 0);
    assert!(pinned(&folder, &a));
    let pulled = folder.pull().unwrap();
    assert_eq!((pulled.written, pulled.unwritten), (0, 0), "{pulled:?}");
    rename(dir.path(), "note.bin", "moved.md");
    let back = folder.scan().unwrap();
    assert_eq!((back.renamed, back.created), (1, 0), "{back:?}");
    assert_eq!(
        bindings(&folder),
        [("moved.md".into(), a), ("note.md".into(), new)]
    );
}

#[test]
fn a_carried_item_follows_its_file_while_a_new_file_takes_its_path_in_the_same_scan() {
    for how in ["renamed", "saved over", "carried now"] {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = notes_folder("01a00000-0000-7000-8000-00000000d004");
        let a = note(dir.path(), &folder, "note.md", "the first words\n");
        let mut carrier = "note.bin";
        if how != "carried now" {
            rename(dir.path(), "note.md", "note.bin");
            folder.scan().unwrap();
        }
        let before = state::carried(&folder.core.conn().unwrap(), &a).unwrap();
        match how {
            "renamed" => {
                carrier = "note.dat";
                rename(dir.path(), "note.bin", carrier);
            }
            "saved over" => {
                std::fs::write(dir.path().join("save.tmp"), "saved again\n").unwrap();
                rename(dir.path(), "save.tmp", "note.bin");
            }
            _ => rename(dir.path(), "note.md", "note.bin"),
        }
        std::fs::write(dir.path().join("note.md"), "a different note altogether\n").unwrap();
        let scanned = folder.scan().unwrap();
        assert_eq!(
            (scanned.created, scanned.updated, scanned.missing),
            (1, 0, 0),
            "{how}: {scanned:?}"
        );
        assert_eq!(
            records(&folder),
            [(a.clone(), "note.md".into(), carrier.into())],
            "{how}"
        );
        if how == "saved over" {
            let after = state::carried(&folder.core.conn().unwrap(), &a).unwrap();
            assert_ne!(
                before.unwrap().identity(),
                after.unwrap().identity(),
                "the record kept the old file's identity"
            );
        }
        assert!(deletes_queued(&folder).is_empty());
        rename(dir.path(), carrier, "back.md");
        let back = folder.scan().unwrap();
        assert_eq!((back.renamed, back.created), (1, 0), "{how}: {back:?}");
        assert_eq!(bound_item(&folder, "back.md"), Some(a));
    }
}

/// One note carried by `note.bin`, and another bound at the path the first left.
fn carried_beneath_another(id: &str) -> (tempfile::TempDir, Folder, String, String) {
    let (dir, folder) = notes_folder(id);
    let a = note(dir.path(), &folder, "note.md", "the first words\n");
    let b = note(dir.path(), &folder, "other.md", "other words\n");
    rename(dir.path(), "note.md", "note.bin");
    folder.scan().unwrap();
    rename(dir.path(), "other.md", "note.md");
    folder.scan().unwrap();
    assert_eq!(
        records(&folder),
        [(a.clone(), "note.md".into(), "note.bin".into())]
    );
    assert_eq!(bindings(&folder), [("note.md".into(), b.clone())]);
    (dir, folder, a, b)
}

fn settled_queue(folder: &Folder) {
    folder
        .core
        .conn()
        .unwrap()
        .execute("DELETE FROM queue", [])
        .unwrap();
}

fn unsure(folder: &Folder, item: &str) -> Option<(String, String)> {
    journaled(folder)
        .into_iter()
        .find_map(|(path, id, kept)| match kept {
            Some(state::Kept::Unsure(unsure)) if id == item => Some((path, unsure.reason)),
            _ => None,
        })
}

#[test]
fn a_carrier_renamed_among_unsent_names_or_saved_over_is_followed() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder, a, b) = carried_beneath_another("01a00000-0000-7000-8000-00000000d104");
    let kept = read(dir.path(), "note.md");
    rename(dir.path(), "note.bin", "note.dat");
    folder.scan().unwrap();
    std::fs::write(dir.path().join("save.tmp"), "saved again\n").unwrap();
    rename(dir.path(), "save.tmp", "note.dat");
    folder.scan().unwrap();
    assert_eq!(
        records(&folder),
        [(a.clone(), "note.md".into(), "note.dat".into())]
    );
    assert_eq!(bindings(&folder), [("note.md".into(), b.clone())]);
    assert_eq!(read(dir.path(), "note.md"), kept);
    rename(dir.path(), "note.dat", "x.md");
    let back = folder.scan().unwrap();
    assert_eq!((back.renamed, back.created), (1, 0), "{back:?}");
    assert_eq!(
        bindings(&folder),
        [("note.md".into(), b), ("x.md".into(), a)]
    );
}

#[test]
fn a_carrier_gone_with_its_old_path_taken_is_held_for_the_person() {
    use super::Settle;
    for settle in [Settle::Trash, Settle::Keep { write_back: false }] {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder, a, b) = carried_beneath_another("01a00000-0000-7000-8000-00000000d006");
        std::fs::remove_file(dir.path().join("note.bin")).unwrap();
        for _ in 0..2 {
            let scanned = folder.scan().unwrap();
            assert_eq!(scanned.carried, 0, "{scanned:?}");
            let (path, reason) = unsure(&folder, &a).expect("the item is held");
            assert_eq!(path, "note.md");
            assert!(reason.contains("note.bin"), "{reason}");
            let pulled = folder.pull().unwrap();
            assert_eq!((pulled.written, pulled.moved), (0, 0), "{pulled:?}");
            assert_eq!(names(dir.path()), ["note.md"]);
        }
        past_the_grace(&folder, "note.md");
        folder.scan().unwrap();
        assert!(deletes_queued(&folder).is_empty(), "trashed unasked");
        let refused = folder
            .settle_held(&["note.md".into()], Settle::Keep { write_back: true })
            .unwrap();
        assert_eq!(refused.not_settled.len(), 1, "{refused:?}");
        let settled = folder.settle_held(&["note.md".into()], settle).unwrap();
        assert_eq!(unsure(&folder, &a), None);
        assert_eq!(bindings(&folder), [("note.md".into(), b)]);
        if settle == Settle::Trash {
            assert_eq!(settled.trashed, ["note.md"], "{settled:?}");
            assert_eq!(queued(&folder, WriteKind::DeleteItem, &a), 1);
        } else {
            assert_eq!(settled.kept, ["note.md"], "{settled:?}");
            assert!(folder.placement(&a).unwrap().is_none());
            assert!(deletes_queued(&folder).is_empty());
            // The witness: an item with no row and no record is one the pull writes a file for.
            folder.pull().unwrap();
            assert_eq!(names(dir.path()).len(), 2);
        }
    }
}

#[test]
fn a_departed_carried_item_ends_its_record_and_keeps_the_carrier() {
    for (state, edited, sending) in [
        ("trashed", false, false),
        ("trashed", true, false),
        ("trashed", false, true),
        ("archived", false, false),
    ] {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder, a, b) = carried_beneath_another("01a00000-0000-7000-8000-00000000d007");
        let active =
            serde_json::json!({ "query": { "types": ["core.note"], "state": ["active"] } });
        super::test_support::settled_under(&folder, active);
        // The witness: an ordinary item that leaves the folder loses its file to the same pull.
        let c = note(dir.path(), &folder, "third.md", "third words\n");
        settled_queue(&folder);
        if edited {
            std::fs::write(dir.path().join("note.bin"), "edited while carried\n").unwrap();
        }
        if sending {
            folder.core.add_tag(&a, "later").unwrap();
        }
        let bytes = read(dir.path(), "note.bin");
        for id in [&a, &c] {
            super::test_support::set_item_state(&folder, id, state);
        }
        let pulled = folder.pull().unwrap();
        assert_eq!((pulled.removed, pulled.kept), (1, 1), "{pulled:?}");
        assert_eq!(names(dir.path()), ["note.bin", "note.md"]);
        assert_eq!(read(dir.path(), "note.bin"), bytes);
        assert_eq!(bindings(&folder), [("note.md".into(), b)]);
        let stays = edited || sending;
        assert_eq!(records(&folder).len(), usize::from(stays), "{pulled:?}");
        assert_eq!(pinned(&folder, &a), stays);
        assert_eq!(folder.placement(&a).unwrap().is_some(), state == "trashed");
    }
}

#[test]
fn unmatched_never_reaches_a_carried_item() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder, a, b) = carried_beneath_another("01a00000-0000-7000-8000-00000000d008");
    let c = note(dir.path(), &folder, "third.md", "third words\n");
    folder
        .core
        .conn()
        .unwrap()
        .execute(
            "UPDATE items SET type = 'core.task' WHERE id IN (?1, ?2)",
            [&a, &c],
        )
        .unwrap();
    let pulled = folder.pull().unwrap();
    let listed: Vec<String> = folder
        .unmatched_files()
        .unwrap()
        .into_iter()
        .map(|file| file.path)
        .collect();
    // The witness: an ordinary item outside the query is listed.
    assert_eq!(listed, ["third.md"]);
    assert_eq!(pulled.unmatched, 1, "{pulled:?}");
    let removed = folder.remove_unmatched(&["note.md".into()]).unwrap();
    assert!(removed.removed.is_empty(), "{removed:?}");
    assert_eq!(names(dir.path()), ["note.bin", "note.md", "third.md"]);
    assert!(bindings(&folder).contains(&("note.md".into(), b)));
    assert_eq!(records(&folder).len(), 1);
}

#[test]
fn a_third_items_placement_at_the_other_notes_old_path_leaves_both_alone() {
    let (_, _registry) = registry::tests::own_registry();
    let (_dir, folder, a, b) = carried_beneath_another("01a00000-0000-7000-8000-00000000d009");
    let c = "01a00000-0000-7000-8000-00000000c0c0";
    crate::store::upsert_item(
        &folder.core.conn().unwrap(),
        &crate::store::testing::note(c, "other", "from elsewhere", "2026-01-01T00:00:00Z"),
        None,
        &Default::default(),
    )
    .unwrap();
    folder
        .place(c, "other.md", &folder.withheld().unwrap())
        .unwrap();
    let pulled = folder.pull().unwrap();
    assert_eq!((pulled.written, pulled.beside), (1, 0), "{pulled:?}");
    assert_eq!(
        bindings(&folder),
        [("note.md".into(), b), ("other.md".into(), c.into())]
    );
    assert_eq!(records(&folder)[0].0, a);
}

#[test]
fn an_edit_of_the_other_note_after_its_move_goes_to_it() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = notes_folder("01a00000-0000-7000-8000-00000000d010");
    let a = note(dir.path(), &folder, "note.md", "the first words\n");
    let b = note(dir.path(), &folder, "other.md", "other words\n");
    rename(dir.path(), "note.md", "note.bin");
    folder.scan().unwrap();
    rename(dir.path(), "other.md", "note.md");
    let text = read(dir.path(), "note.md") + "one more line\n";
    std::fs::write(dir.path().join("note.md"), text).unwrap();
    folder.scan().unwrap();
    assert_eq!(queued(&folder, WriteKind::UpdateItem, &a), 0);
    assert!(super::test_support::body_of(&folder, "note.md").contains("one more line"));
    assert_eq!(bound_item(&folder, "note.md"), Some(b));
}

#[test]
fn a_carried_items_answers_land_on_its_record() {
    for answer in ["refused", "untaken", "unproven"] {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = notes_folder("01a00000-0000-7000-8000-00000000d011");
        let a = note(dir.path(), &folder, "note.md", "the first words\n");
        settled_queue(&folder);
        let text = read(dir.path(), "note.md") + "an edit made offline\n";
        std::fs::write(dir.path().join("note.md"), text).unwrap();
        assert_eq!(folder.scan().unwrap().updated, 1);
        let edit = crate::store::waiting_writes_for_item(&folder.core.conn().unwrap(), &a)
            .unwrap()
            .remove(0);
        rename(dir.path(), "note.md", "note.bin");
        folder.scan().unwrap();
        let record = || {
            state::carried(&folder.core.conn().unwrap(), &a)
                .unwrap()
                .unwrap()
        };
        assert_eq!(
            record().record().bases.sent_writes(),
            std::slice::from_ref(&edit.id)
        );
        match answer {
            "refused" => {
                let conn = folder.core.conn().unwrap();
                crate::store::mark_sent(&conn, &edit.id).unwrap();
                let said = r#"{"error":{"code":"item_locked","message":"no"}}"#;
                crate::store::record_refusal(&conn, &edit, "item_locked", Some(said), false)
                    .unwrap();
                drop(conn);
                folder.settle_answers().unwrap();
                folder.scan().unwrap();
                assert!(record().record().bases.sent_writes().is_empty());
                assert!(record().record().writes.queued.is_empty());
                assert_eq!(
                    record().record().writes.refused[0].change,
                    state::Change::Edit
                );
            }
            "untaken" => {
                untake_latest_save(&folder.core.conn().unwrap(), &edit, &a).unwrap();
                assert!(record().record().untaken());
                settled_queue(&folder);
                rename(dir.path(), "note.bin", "back.md");
                folder.scan().unwrap();
                assert_eq!(bound_item(&folder, "back.md"), Some(a.clone()));
                assert_eq!(
                    queued(&folder, WriteKind::UpdateItem, &a),
                    1,
                    "an edit the server did not take was not sent again"
                );
            }
            _ => {
                hold_unproven_edit(&folder.core.conn().unwrap(), &edit).unwrap();
                assert_eq!(record().record().held, Some(Hold::BaseGone));
                rename(dir.path(), "note.bin", "back.md");
                folder.scan().unwrap();
                let bound = state::bound_at(&folder.core.conn().unwrap(), "back.md").unwrap();
                assert!(bound.unwrap().held.is_some(), "the file was not judged");
            }
        }
    }
}

#[test]
fn bind_ends_a_carried_record_in_one_step_and_nothing_else_binds_a_carried_item() {
    let (_, _registry) = registry::tests::own_registry();
    let (_dir, folder, a, b) = carried_beneath_another("01a00000-0000-7000-8000-00000000d012");
    let conn = folder.core.conn().unwrap();
    let insert = |path: &str, item: &str| {
        conn.execute(
            "INSERT INTO folder_files (path, item_id, content_hash, links, edge_lines, seen_at)
             VALUES (?1, ?2, '', '[]', '[]', '')
             ON CONFLICT (path) DO UPDATE SET item_id = excluded.item_id",
            [path, item],
        )
    };
    for path in ["free.md", "note.md"] {
        let refused = insert(path, &a).unwrap_err().to_string();
        assert!(
            refused.contains("a carried item is bound at a path"),
            "{refused}"
        );
    }
    let refused = conn
        .execute("UPDATE folder_files SET item_id = ?1", [&a])
        .unwrap_err()
        .to_string();
    assert!(
        refused.contains("a carried item is bound at a path"),
        "{refused}"
    );
    let refused = conn
        .execute(
            "INSERT INTO folder_carried (item_id, home, carrier, since, content_hash, links, edge_lines)
             VALUES (?1, 'x.md', 'x.bin', '', '', '[]', '[]')",
            [&b],
        )
        .unwrap_err()
        .to_string();
    assert!(refused.contains("a bound item is carried"), "{refused}");
    // The witness: an item with no record is bound by the same statement.
    insert("free.md", "another").unwrap();
    let record = state::carried(&conn, &a).unwrap().unwrap();
    state::bind(&conn, &record.at("back.md")).unwrap();
    assert_eq!(state::carried(&conn, &a).unwrap(), None);
    assert!(conn.is_autocommit(), "the bind left its step open");
    let bound = state::bound_at(&conn, "back.md").unwrap().unwrap();
    assert_eq!(bound, record.at("back.md"));
    assert!(crate::store::pinned(&conn, &a).unwrap());
}

#[test]
fn status_names_the_carried_item_on_its_carrier_and_the_other_on_its_own_file() {
    let (_, _registry) = registry::tests::own_registry();
    let (_dir, folder, a, b) = carried_beneath_another("01a00000-0000-7000-8000-00000000d014");
    let status = folder.status().unwrap();
    let named: Vec<(&str, Option<&str>, Option<&str>)> = status
        .files
        .iter()
        .filter(|file| file.flag != Some("kept"))
        .map(|file| (file.path.as_str(), file.item_id.as_deref(), file.flag))
        .collect();
    assert_eq!(
        named,
        [
            ("note.bin", Some(a.as_str()), Some("query")),
            ("note.md", Some(b.as_str()), None)
        ],
        "{status:?}"
    );
}

#[test]
fn a_carried_item_keeps_its_pin_and_its_record_through_a_re_key() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = notes_folder("01a00000-0000-7000-8000-00000000d016");
    // Not pulled, as a file whose create the server has not answered names no item.
    std::fs::write(dir.path().join("note.md"), "the first words\n").unwrap();
    folder.scan().unwrap();
    let a = bound_item(&folder, "note.md").unwrap();
    rename(dir.path(), "note.md", "note.bin");
    folder.scan().unwrap();
    let answered = "01a00000-0000-7000-8000-00000000a0a0";
    {
        let conn = folder.core.conn().unwrap();
        assert!(crate::store::pinned(&conn, &a).unwrap());
        crate::store::adopt_answered_id(&conn, &a, answered).unwrap();
        crate::store::upsert_item(
            &conn,
            &crate::store::testing::note(answered, "note", "", "2026-01-01T00:00:00Z"),
            None,
            &Default::default(),
        )
        .unwrap();
        assert!(crate::store::pinned(&conn, answered).unwrap());
    }
    assert_eq!(
        records(&folder),
        [(answered.into(), "note.md".into(), "note.bin".into())]
    );
    rename(dir.path(), "note.bin", "back.md");
    assert_eq!(folder.scan().unwrap().created, 0);
    assert_eq!(bound_item(&folder, "back.md").as_deref(), Some(answered));
}

#[test]
fn a_re_key_onto_an_item_the_folder_holds_keeps_one_of_the_two() {
    let held = |folder: &Folder, item: &str| {
        let conn = folder.core.conn().unwrap();
        (
            state::every_bound_to_item(&conn, item).unwrap().len(),
            usize::from(state::is_carried(&conn, item).unwrap()),
        )
    };
    let adopt = |folder: &Folder, local: &str, answered: &str| {
        let conn = folder.core.conn().unwrap();
        let tx = conn.unchecked_transaction().unwrap();
        crate::store::adopt_answered_id(&tx, local, answered).unwrap();
        tx.commit().unwrap();
    };
    let (_, _registry) = registry::tests::own_registry();
    // A carried item answered as one bound here.
    let (_dir, folder, a, b) = carried_beneath_another("01a00000-0000-7000-8000-00000000d221");
    let raw = folder
        .core
        .conn()
        .unwrap()
        .execute("UPDATE folder_carried SET item_id = ?1", [&b])
        .unwrap_err()
        .to_string();
    assert!(raw.contains("an item the folder holds is carried"), "{raw}");
    adopt(&folder, &a, &b);
    assert_eq!((held(&folder, &a), held(&folder, &b)), ((0, 0), (1, 0)));
    // A bound item answered as one carried here.
    let (_dir, folder, a, b) = carried_beneath_another("01a00000-0000-7000-8000-00000000d222");
    adopt(&folder, &b, &a);
    assert_eq!((held(&folder, &b), held(&folder, &a)), ((0, 0), (1, 0)));
    // A carried item answered as another carried one.
    let (dir, folder, a, b) = carried_beneath_another("01a00000-0000-7000-8000-00000000d223");
    rename(dir.path(), "note.md", "b.bin");
    folder.scan().unwrap();
    adopt(&folder, &a, &b);
    assert_eq!(
        records(&folder),
        [(b.clone(), "note.md".into(), "b.bin".into())]
    );
    folder.scan().unwrap();
    assert!(deletes_queued(&folder).is_empty());
}

#[test]
fn a_rename_a_hold_kept_back_before_a_carry_is_sent_from_the_path_the_server_knows() {
    for back in [true, false] {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = notes_folder("01a00000-0000-7000-8000-00000000d023");
        let a = note(dir.path(), &folder, "first.md", "the first words\n");
        settled_queue(&folder);
        rename(dir.path(), "first.md", "second.md");
        {
            let hold = folder
                .core
                .hold_removing(
                    &folder.core.conn().unwrap(),
                    vec![a.clone()],
                    crate::store::Removing::Trash,
                )
                .unwrap();
            folder.scan().unwrap();
            rename(dir.path(), "second.md", "second.bin");
            folder.scan().unwrap();
            drop(hold);
        }
        let record = state::carried(&folder.core.conn().unwrap(), &a)
            .unwrap()
            .unwrap();
        assert_eq!(
            (record.home.as_str(), record.left()),
            ("second.md", "first.md")
        );
        assert_eq!(record.at("second.bin").writes.renamed_from, None);
        let placed = || {
            let edge = folder.placement(&a).unwrap().unwrap();
            super::placement::path_of(&edge).unwrap().to_string()
        };
        assert_eq!(placed(), "first.md");
        if back {
            rename(dir.path(), "second.bin", "third.md");
            assert_eq!(folder.scan().unwrap().renamed, 1);
            assert_eq!(placed(), "third.md");
            let item = folder.core.get(&a).unwrap().unwrap();
            assert_eq!(item.properties["title"], "third");
        } else {
            std::fs::remove_file(dir.path().join("second.bin")).unwrap();
            folder.scan().unwrap();
            let bound = state::bound_at(&folder.core.conn().unwrap(), "second.md")
                .unwrap()
                .unwrap();
            assert_eq!(bound.writes.renamed_from.as_deref(), Some("first.md"));
        }
    }
}

/// Scans with the scan's writes to the store failing from the `at`th on. Answers whether it came that far.
fn stopped_at(folder: &Folder, at: usize) -> bool {
    let sql = |sql: &str| folder.core.conn().unwrap().execute_batch(sql).unwrap();
    let writes = [
        "INSERT ON folder_files",
        "DELETE ON folder_files",
        "INSERT ON queue",
    ];
    sql(&format!(
        "CREATE TABLE steps AS SELECT {at} AS remain, 0 AS stopped"
    ));
    for (n, write) in writes.iter().enumerate() {
        sql(&format!(
            "CREATE TRIGGER stop_{n} BEFORE {write}
             BEGIN
               UPDATE steps SET remain = remain - 1;
               SELECT RAISE(ABORT, 'stopped here') FROM steps WHERE remain <= 0;
             END"
        ));
    }
    let scanned = folder.scan();
    for n in 0..writes.len() {
        sql(&format!("DROP TRIGGER stop_{n}"));
    }
    sql("DROP TABLE steps");
    match scanned {
        Ok(_) => false,
        Err(error) => {
            assert!(error.to_string().contains("stopped here"), "{error}");
            true
        }
    }
}

fn placed_at(folder: &Folder, item: &str) -> String {
    let edge = folder.placement(item).unwrap().unwrap();
    super::placement::path_of(&edge).unwrap().to_string()
}

#[test]
fn renames_that_a_scan_stopped_in_are_ended_by_the_next() {
    let _unsynced = super::test_support::unsynced_fixtures();
    let pairs = [("one.md", "two.md"), ("three.txt", "four.txt")];
    let other = |path: &str| {
        let (one, two) = pairs
            .iter()
            .find(|(a, b)| [*a, *b].contains(&path))
            .unwrap();
        if path == *one { *two } else { *one }
    };
    // Each file alone takes a free name, and with all four, two and two exchange theirs.
    for files in [
        &["one.md", "three.txt"][..],
        &["one.md", "two.md", "three.txt", "four.txt"],
    ] {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = notes_folder("01a00000-0000-7000-8000-00000000d031");
        let mut at: Vec<(String, &str)> = files
            .iter()
            .map(|path| {
                (
                    note(dir.path(), &folder, path, &format!("in {path}\n")),
                    *path,
                )
            })
            .collect();
        let mut stops = 0;
        loop {
            settled_queue(&folder);
            for (item, path) in &at {
                rename(dir.path(), path, item);
            }
            for (item, path) in &mut at {
                *path = other(path);
                rename(dir.path(), item, path);
            }
            let stopped = stopped_at(&folder, stops + 1);
            folder.pull().unwrap();
            folder.scan().unwrap();
            let case = format!("{files:?}, stopped at write {}", stops + 1);
            assert_eq!(bindings(&folder).len(), files.len(), "{case}");
            for (item, path) in &at {
                assert_eq!(bound_item(&folder, path).as_ref(), Some(item), "{case}");
                assert_eq!(placed_at(&folder, item), *path, "{case}");
                if let Some(title) = path.strip_suffix(".md") {
                    let held = folder.core.get(item).unwrap().unwrap();
                    assert_eq!(held.properties["title"], title, "{case}");
                }
            }
            if !stopped {
                break;
            }
            stops += 1;
        }
        assert!(stops > 5 * files.len(), "{files:?}: {stops}");
    }
}

#[test]
fn a_file_renamed_back_after_a_stopped_scan_keeps_its_old_name() {
    for name in ["one.md", "one.txt"] {
        for at in 1.. {
            let (_, _registry) = registry::tests::own_registry();
            let (dir, folder) = notes_folder("01a00000-0000-7000-8000-00000000d032");
            let item = note(dir.path(), &folder, name, "in one\n");
            let title = || folder.core.get(&item).unwrap().unwrap().properties["title"].clone();
            let before = title();
            rename(dir.path(), name, &name.replace("one", "two"));
            let stopped = stopped_at(&folder, at);
            rename(dir.path(), &name.replace("one", "two"), name);
            folder.scan().unwrap();
            folder.pull().unwrap();
            let case = format!("{name}, stopped at write {at}");
            assert_eq!(names(dir.path()), [name], "{case}");
            assert_eq!(bindings(&folder), [(name.into(), item.clone())], "{case}");
            assert_eq!(
                (placed_at(&folder, &item).as_str(), title()),
                (name, before),
                "{case}"
            );
            if !stopped {
                assert!(at > 4, "{case}");
                break;
            }
        }
    }
}

#[test]
fn files_that_get_their_names_back_after_a_stopped_exchange_hear_pulls_again() {
    let (_, _registry) = registry::tests::own_registry();
    for at in 1.. {
        let (dir, folder) = notes_folder("01a00000-0000-7000-8000-00000000d033");
        for name in ["one.md", "two.md"] {
            note(dir.path(), &folder, name, &format!("in {name}\n"));
        }
        settled_queue(&folder);
        let exchange = || {
            rename(dir.path(), "one.md", "aside");
            rename(dir.path(), "two.md", "one.md");
            rename(dir.path(), "aside", "two.md");
        };
        exchange();
        let stopped = stopped_at(&folder, at);
        exchange();
        folder.scan().unwrap();
        for path in ["one.md", "two.md"] {
            let bound = state::bound_at(&folder.core.conn().unwrap(), path).unwrap();
            assert_eq!(
                bound.unwrap().writes.renamed_from,
                None,
                "{path}, stopped at write {at}"
            );
        }
        if !stopped {
            break;
        }
    }
}

#[test]
fn a_restore_writes_back_a_file_whose_rename_was_stopped() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = notes_folder("01a00000-0000-7000-8000-00000000d034");
    let mut names: Vec<String> = (0..12).map(|at| format!("note {at}.md")).collect();
    for name in &names {
        note(dir.path(), &folder, name, &format!("in {name}\n"));
    }
    settled_queue(&folder);
    names[0] = "renamed.md".into();
    rename(dir.path(), "note 0.md", &names[0]);
    let begun = || {
        let bound = state::bound_at(&folder.core.conn().unwrap(), &names[0]).unwrap();
        bound.is_some_and(|bound| bound.writes.renamed_from.is_some())
    };
    for at in 1.. {
        assert!(stopped_at(&folder, at), "the rename ended");
        if begun() {
            break;
        }
    }

    for name in &names {
        std::fs::remove_file(dir.path().join(name)).unwrap();
    }
    folder.scan().unwrap();
    folder.restore().unwrap();
    for name in &names {
        assert!(dir.path().join(name).exists(), "{name}");
    }
}

#[test]
fn an_item_is_never_bound_twice_at_one_name_in_two_cases() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = notes_folder("01a00000-0000-7000-8000-00000000d025");
    let a = note(dir.path(), &folder, "note.md", "the first words\n");
    let b = note(dir.path(), &folder, "other.md", "other words\n");
    rename(dir.path(), "note.md", "note.bin");
    folder.scan().unwrap();
    rename(dir.path(), "other.md", "Note.md");
    folder.scan().unwrap();
    assert_eq!(bindings(&folder), [("Note.md".into(), b.clone())]);
    std::fs::remove_file(dir.path().join("note.bin")).unwrap();
    folder.scan().unwrap();
    assert_eq!(bindings(&folder), [("Note.md".into(), b)]);
    assert_eq!(unsure(&folder, &a).unwrap().0, "note.md");
}

#[test]
fn a_new_file_in_another_case_of_the_old_path_is_the_items_save_once_its_carrier_is_gone() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = notes_folder("01a00000-0000-7000-8000-00000000d125");
    let a = note(dir.path(), &folder, "note.md", "the first words\n");
    rename(dir.path(), "note.md", "note.bin");
    folder.scan().unwrap();
    std::fs::remove_file(dir.path().join("note.bin")).unwrap();
    std::fs::write(dir.path().join("Note.md"), "saved again\n").unwrap();
    let scanned = folder.scan().unwrap();
    assert_eq!((scanned.created, scanned.updated), (0, 1), "{scanned:?}");
    assert_eq!(bindings(&folder), [("Note.md".into(), a)]);
}

#[test]
fn a_question_held_for_an_item_ends_when_its_file_comes_back() {
    for leaves in [false, true] {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder, a, _) = carried_beneath_another("01a00000-0000-7000-8000-00000000d026");
        rename(dir.path(), "note.bin", "../kept-outside.bin");
        let outside = dir.path().join("../kept-outside.bin");
        folder.scan().unwrap();
        assert!(unsure(&folder, &a).is_some());
        std::fs::rename(&outside, dir.path().join("back.md")).unwrap();
        folder.scan().unwrap();
        assert_eq!(bound_item(&folder, "back.md"), Some(a.clone()));
        assert_eq!(unsure(&folder, &a), None);
        if leaves {
            rename(dir.path(), "note.md", "away.md");
            folder.scan().unwrap();
        }
        // A question asked before this build ended it with the bind.
        {
            let conn = folder.core.conn().unwrap();
            state::journal_missing(&conn, "note.md", &a).unwrap();
            let kept = state::Kept::Unsure(state::Unsure::why("asked before"));
            state::journal_keep(&conn, "note.md", &a, Some(&kept)).unwrap();
        }
        let settled = folder
            .settle_held(&["note.md".into()], super::Settle::Trash)
            .unwrap();
        assert!(settled.trashed.is_empty(), "{settled:?}");
        assert!(
            settled.not_settled[0].reason.contains("back.md"),
            "{settled:?}"
        );
        assert!(deletes_queued(&folder).is_empty());
        assert_eq!(unsure(&folder, &a), None);
        assert_eq!(bound_item(&folder, "back.md"), Some(a));
    }
}

#[test]
fn a_carrier_read_only_for_an_embed_no_document_shows_carries_before_anything_is_placed() {
    for carried in [true, false] {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = notes_folder("01a00000-0000-7000-8000-00000000d027");
        let a = note(dir.path(), &folder, "note.md", "the first words\n");
        let b = note(dir.path(), &folder, "other.md", "other words\n");
        std::fs::write(dir.path().join("asset.bin"), "![[pic.png]]\n").unwrap();
        std::fs::write(dir.path().join("doc.md"), "![[asset.bin]]\n").unwrap();
        assert_eq!(folder.scan().unwrap().created, 2);
        landed(&folder, "asset.bin");
        landed(&folder, "doc.md");
        folder.pull().unwrap();
        // A file item at a document's name: its bytes name an embed, and it is no document.
        rename(dir.path(), "asset.bin", "asset.md");
        if carried {
            rename(dir.path(), "note.md", "pic.png");
        } else {
            std::fs::remove_file(dir.path().join("note.md")).unwrap();
        }
        rename(dir.path(), "other.md", "note.md");
        let placed_before = folder.placement(&a).unwrap().unwrap();
        folder.scan().unwrap();
        assert_eq!(bound_item(&folder, "note.md"), Some(b));
        let placed = folder.placement(&a).unwrap().unwrap();
        assert_eq!(
            super::placement::path_of(&placed),
            super::placement::path_of(&placed_before)
        );
        folder.pull().unwrap();
        let copies = names(dir.path())
            .iter()
            .filter(|name| name.contains("(2)"))
            .count();
        assert_eq!(copies, usize::from(!carried), "{:?}", names(dir.path()));
        if carried {
            assert_eq!(records(&folder), [(a, "note.md".into(), "pic.png".into())]);
        }
    }
}

#[test]
fn an_item_missing_at_two_paths_is_trashed_once() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = notes_folder("01a00000-0000-7000-8000-00000000d029");
    let a = note(dir.path(), &folder, "note.md", "the first words\n");
    {
        let conn = folder.core.conn().unwrap();
        let mut half = state::bound_at(&conn, "note.md").unwrap().unwrap();
        half.path = "half.md".into();
        half.identity = None;
        state::bind(&conn, &half).unwrap();
    }
    std::fs::remove_file(dir.path().join("note.md")).unwrap();
    folder.scan().unwrap();
    assert_eq!(journaled(&folder).len(), 2);
    assert!(deletes_queued(&folder).is_empty(), "inside the grace");
    past_the_grace(&folder, "note.md");
    past_the_grace(&folder, "half.md");
    folder.scan().unwrap();
    assert_eq!(queued(&folder, WriteKind::DeleteItem, &a), 1);
    assert_eq!((bindings(&folder), journaled(&folder)), (vec![], vec![]));
}

#[test]
fn an_item_missing_at_two_paths_with_a_carrier_is_carried_from_the_one_its_file_left() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = notes_folder("01a00000-0000-7000-8000-00000000d129");
    let a = note(dir.path(), &folder, "note.md", "the first words\n");
    {
        let conn = folder.core.conn().unwrap();
        let mut half = state::bound_at(&conn, "note.md").unwrap().unwrap();
        half.path = "half.md".into();
        half.identity = None;
        state::bind(&conn, &half).unwrap();
    }
    rename(dir.path(), "note.md", "note.bin");
    let scanned = folder.scan().unwrap();
    assert_eq!((scanned.carried, scanned.missing), (1, 0), "{scanned:?}");
    assert_eq!(records(&folder), [(a, "note.md".into(), "note.bin".into())]);
    assert_eq!((bindings(&folder), journaled(&folder)), (vec![], vec![]));
}

fn store_of(dir: &Path) -> PathBuf {
    dir.join(STATE_DIR).join(crate::store::FOLDER_STORE)
}

#[test]
fn the_store_upgrade_moves_every_carried_row_it_can_and_leaves_none_missing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    drop(crate::store::open(&path).unwrap());
    crate::store::testing::as_schema_26(&path);
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        let landing = r#"{"save":0,"queued":[],"refused":[],"landing":{"before":null}}"#;
        for (name, writes, links, kept, reason) in [
            ("plain", "{}", "[]", Some("carried"), Some("plain.bin")),
            (
                "links",
                "{}",
                "not json",
                Some("carried"),
                Some("links.bin"),
            ),
            (
                "writes",
                "not json",
                "[]",
                Some("carried"),
                Some("writes.bin"),
            ),
            ("outside", "{}", "[]", Some("carried"), Some("/elsewhere/x")),
            (
                "landing",
                landing,
                "[]",
                Some("carried"),
                Some("landing.bin"),
            ),
            ("taken", "{}", "[]", Some("carried"), Some("taken.bin")),
            ("twice", "{}", "[]", Some("carried"), Some("twice.bin")),
            ("unnamed", "{}", "[]", Some("carried"), None),
            ("empty", "{}", "[]", Some("carried"), Some("")),
            // The witness: a row that names no carrying file stays as it is.
            ("missing", "{}", "[]", None, None),
            ("held", "{}", "[]", Some("unsure"), Some("held.bin")),
        ] {
            conn.execute(
                "INSERT INTO folder_files (path, item_id, identity, content_hash, links, edge_lines, writes, seen_at)
                 VALUES (?1 || '.md', ?1, ?1 || '-mark', ?1 || '-hash', ?2, '[]', ?3, '')",
                [name, links, writes],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO folder_journal (path, item_id, missing_since, kept, reason)
                 VALUES (?1 || '.md', ?1, '2026-01-01T00:00:00Z', ?2, ?3)",
                rusqlite::params![name, kept, reason],
            )
            .unwrap();
        }
        conn.execute_batch(
            "INSERT INTO folder_files (path, item_id, content_hash, links, edge_lines, seen_at)
               VALUES ('half.md', 'twice', '', '[]', '[]', '');
             INSERT INTO folder_journal (path, item_id, missing_since, kept, reason)
               VALUES ('nobody.md', 'nobody', '2026-01-01T00:00:00Z', 'carried', 'nobody.bin');
             INSERT INTO meta (key, value) VALUES ('folder_taken:taken.md', '{}');",
        )
        .unwrap();
    }
    let conn = crate::store::open(&path).unwrap();
    let listed = |sql: &str| -> Vec<String> {
        conn.prepare(sql)
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    };
    assert_eq!(
        listed(
            "SELECT item_id || ' ' || home || ' ' || carrier || ' ' || identity || ' ' || content_hash
                    || ' ' || links || ' ' || writes || ' ' || since
               FROM folder_carried ORDER BY item_id"
        ),
        [
            "links links.md links.bin links-mark links-hash not json {} 2026-01-01T00:00:00Z",
            "outside outside.md /elsewhere/x outside-mark outside-hash [] {} 2026-01-01T00:00:00Z",
            "plain plain.md plain.bin plain-mark plain-hash [] {} 2026-01-01T00:00:00Z",
            "writes writes.md writes.bin writes-mark writes-hash [] not json 2026-01-01T00:00:00Z",
        ]
    );
    assert_eq!(
        listed("SELECT path || ' ' || item_id FROM folder_files ORDER BY path"),
        [
            "empty.md empty",
            "half.md twice",
            "held.md held",
            "landing.md landing",
            "missing.md missing",
            "taken.md taken",
            "twice.md twice",
            "unnamed.md unnamed",
        ]
    );
    assert_eq!(
        listed("SELECT path || ' ' || ifnull(kept, '-') FROM folder_journal ORDER BY path"),
        ["held.md unsure", "missing.md -"],
        "a row with no carrying file would start a grace no walk gave it"
    );
    assert_eq!(
        state::unreadable_record(&conn).unwrap().as_deref(),
        Some("writes.bin")
    );
    let refused = conn.execute(
        "INSERT INTO folder_journal (path, item_id, missing_since, kept) VALUES ('x', 'x', '', 'carried')",
        [],
    );
    assert!(refused.is_err(), "the journal took a carried row");
}

#[test]
fn a_carried_row_whose_writes_cannot_be_read_stays_carried_through_the_upgrade() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder, a, b) = carried_beneath_another("01a00000-0000-7000-8000-00000000d020");
    rename(dir.path(), "note.md", "other.md");
    folder.scan().unwrap();
    drop(folder);
    let store = store_of(dir.path());
    crate::store::testing::as_schema_26(&store);
    let write = |text: &str| {
        let conn = rusqlite::Connection::open(&store).unwrap();
        let table = match conn.prepare("SELECT 1 FROM folder_carried") {
            Ok(_) => "folder_carried",
            Err(_) => "folder_files",
        };
        let sql = format!("UPDATE {table} SET writes = ?2 WHERE item_id = ?1");
        assert_eq!(conn.execute(&sql, [a.as_str(), text]).unwrap(), 1);
    };
    write("not json");
    let folder = Folder::open(dir.path(), None).unwrap();
    let refused = folder.scan().unwrap_err().to_string();
    assert!(
        refused.contains("note.bin") && refused.contains("cannot be read"),
        "{refused}"
    );
    drop(folder);
    write("{}");
    let folder = Folder::open(dir.path(), None).unwrap();
    let scanned = folder.scan().unwrap();
    assert_eq!((scanned.carried, scanned.missing), (1, 0), "{scanned:?}");
    assert_eq!(records(&folder), [(a, "note.md".into(), "note.bin".into())]);
    assert_eq!(bindings(&folder), [("other.md".into(), b)]);
    assert!(deletes_queued(&folder).is_empty());
}

#[test]
fn a_row_the_upgrade_could_not_move_is_not_let_go_while_its_carrier_stands() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = notes_folder("01a00000-0000-7000-8000-00000000d028");
    let a = note(dir.path(), &folder, "note.md", "the first words\n");
    rename(dir.path(), "note.md", "note.bin");
    folder.scan().unwrap();
    drop(folder);
    crate::store::testing::as_schema_26(&store_of(dir.path()));
    rusqlite::Connection::open(store_of(dir.path()))
        .unwrap()
        .execute_batch(
            "INSERT INTO folder_files (path, item_id, content_hash, links, edge_lines, seen_at)
               SELECT 'half.md', item_id, content_hash, '[]', '[]', '' FROM folder_files;
             UPDATE folder_journal SET missing_since = '2026-01-01T00:00:00.000Z';",
        )
        .unwrap();
    let folder = Folder::open(dir.path(), None).unwrap();
    assert_eq!((records(&folder), journaled(&folder)), (vec![], vec![]));
    assert_eq!(bindings(&folder).len(), 2);
    // Before any scan: the pull writes no second file for it.
    let pulled = folder.pull().unwrap();
    assert_eq!((pulled.written, pulled.revived), (0, 0), "{pulled:?}");
    assert_eq!(names(dir.path()), ["note.bin"]);
    state::set_paused(
        &folder.core.conn().unwrap(),
        state::Removal::Disk,
        &["note.md".into(), "half.md".into()],
    )
    .unwrap();
    let confirmed = folder.confirm(ConfirmKind::Every, None).unwrap();
    assert_eq!(confirmed.deleted, 0, "{confirmed:?}");
    assert!(deletes_queued(&folder).is_empty());
    assert_eq!(records(&folder), [(a, "note.md".into(), "note.bin".into())]);
    assert_eq!(bindings(&folder), []);
}

#[test]
fn a_refused_line_of_a_carried_item_clears_when_its_edge_is_made_later() {
    let (_, _registry) = registry::tests::own_registry();
    let (_dir, folder, a, b) = carried_beneath_another("01a00000-0000-7000-8000-00000000d024");
    let conn = folder.core.conn().unwrap();
    let line = state::Line {
        edge_type: "supersedes".into(),
        end: marfa_rules::catalog::End::From,
        other: b.clone(),
    };
    let mut record = state::records_of(&conn, &a).unwrap().remove(0);
    record.bound.writes.refused.push(state::Refused {
        write: None,
        code: None,
        fields: Default::default(),
        change: state::Change::Edge { line, shown: true },
        save: 1,
        reason: "refused".into(),
        after: Some(state::After {
            instance: "instance".into(),
            head: 10,
        }),
    });
    record.keep(&conn).unwrap();
    let catalog = crate::catalog::load(&conn).unwrap();
    let edge = crate::store::testing::wire_edge("edge", &a, &b, "supersedes");
    let refused = || {
        let record = state::carried(&conn, &a).unwrap().unwrap();
        record.record().writes.refused.len()
    };
    // The witness: an edge made before the refusal leaves the mark.
    refusals_met(&conn, &catalog, &edge, "instance", 9).unwrap();
    assert_eq!(refused(), 1);
    refusals_met(&conn, &catalog, &edge, "instance", 11).unwrap();
    assert_eq!(refused(), 0);
}

#[test]
fn an_item_whose_carrier_was_renamed_takes_the_name_its_file_comes_back_with() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = notes_folder("01a00000-0000-7000-8000-00000000d130");
    let a = note(dir.path(), &folder, "note.md", "the first words\n");
    for carrier in ["archive.bin", "archive.dat"] {
        let from = names(dir.path()).remove(0);
        rename(dir.path(), &from, carrier);
        folder.scan().unwrap();
    }
    rename(dir.path(), "archive.dat", "back.md");
    folder.scan().unwrap();
    let title = || {
        let item = folder.core.get(&a).unwrap().unwrap();
        item.properties["title"].as_str().unwrap().to_string()
    };
    assert_eq!(title(), "back");
    let edge = folder.placement(&a).unwrap().unwrap();
    assert_eq!(super::placement::path_of(&edge), Some("back.md"));
    // Back at the name it left, nothing is renamed.
    rename(dir.path(), "back.md", "archive.bin");
    folder.scan().unwrap();
    rename(dir.path(), "archive.bin", "back.md");
    folder.scan().unwrap();
    assert_eq!(title(), "back");
    assert_eq!(bindings(&folder), [("back.md".into(), a)]);
}

#[test]
fn a_carried_file_moved_to_another_directory_takes_its_item_there() {
    let (_, _registry) = registry::tests::own_registry();
    let query = serde_json::json!({ "query": { "types": ["core.note"] } });
    let (from, left) = folder_with("01a00000-0000-7000-8000-00000000d140", query.clone(), None);
    let (to, joined) = folder_with("01a00000-0000-7000-8000-00000000d141", query, None);
    joined.scan().unwrap();
    let a = note(from.path(), &left, "note.md", "the first words\n");
    rename(from.path(), "note.md", "note.bin");
    left.scan().unwrap();
    std::fs::rename(from.path().join("note.bin"), to.path().join("moved.md")).unwrap();
    let scanned = left.scan().unwrap();
    assert_eq!(scanned.missing, 1, "{scanned:?}");
    past_the_grace(&left, "note.md");
    let swept = left.scan().unwrap();
    assert!(deletes_queued(&left).is_empty(), "{swept:?}");
    assert!(left.core.get(&a).unwrap().is_some());
}

#[test]
fn a_quick_pass_that_finds_a_new_file_at_a_carried_items_old_path_walks_first() {
    for gone in [true, false] {
        let (dir, folder, server, mut passes) = watched_notes_in(
            serde_json::json!({ "query": { "types": ["core.note"] } }),
            &["note.md", "other.md"],
        );
        let a = bound_item(&folder, "note.md").unwrap();
        for path in [format!("/items/{a}"), "/items".into()] {
            server.on(
                &path,
                (0..8)
                    .map(|_| crate::scripted::refusal(429, "rate_limited"))
                    .collect(),
            );
        }
        rename(dir.path(), "note.md", "note.bin");
        passes
            .hearing(
                &folder,
                &[heard(
                    dir.path().join("note.md"),
                    dir.path().join("note.bin"),
                )],
            )
            .unwrap();
        assert_eq!(records(&folder).len(), 1);
        passes.run(&folder, false).unwrap();
        if gone {
            std::fs::remove_file(dir.path().join("note.bin")).unwrap();
        }
        std::fs::write(dir.path().join("note.md"), "saved again\n").unwrap();
        passes
            .touching(&folder, &[&dir.path().join("note.md")])
            .unwrap();
        // The witness: with its carrier still there, the new file is another note.
        assert_eq!(bound_item(&folder, "note.md") == Some(a.clone()), gone);
        assert_eq!(records(&folder).len(), usize::from(!gone));
        assert!(deletes_queued(&folder).is_empty());
    }
}

#[test]
fn a_watch_that_hears_the_two_renames_apart_keeps_both_notes() {
    for (first, second) in [
        (("note.md", "note.bin"), ("other.md", "note.md")),
        (("other.md", "note.md"), ("note.md", "note.bin")),
    ] {
        let (dir, folder, server, mut passes) = watched_notes_in(
            serde_json::json!({ "query": { "types": ["core.note"] } }),
            &["note.md", "other.md"],
        );
        let (a, b) = (
            bound_item(&folder, "note.md").unwrap(),
            bound_item(&folder, "other.md").unwrap(),
        );
        for id in [&a, &b] {
            limited(&server, &folder, id);
        }
        rename(dir.path(), "note.md", "note.bin");
        rename(dir.path(), "other.md", "note.md");
        for (from, to) in [first, second] {
            passes
                .hearing(
                    &folder,
                    &[heard(dir.path().join(from), dir.path().join(to))],
                )
                .unwrap();
            assert_eq!(
                records(&folder),
                [(a.clone(), "note.md".into(), "note.bin".into())]
            );
            assert_eq!(bindings(&folder), [("note.md".into(), b.clone())]);
            assert_eq!(names(dir.path()), ["note.bin", "note.md"]);
        }
    }
}

#[cfg(unix)]
#[test]
fn a_walk_that_cannot_read_a_directory_lets_go_of_no_carried_item() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder, a, _) = carried_beneath_another("01a00000-0000-7000-8000-00000000d150");
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    std::fs::write(dir.path().join("sub/x.bin"), "x").unwrap();
    rename(dir.path(), "note.bin", "sub/note.bin");
    {
        let _locked = crate::test_folders::locked(dir.path().join("sub"), 0o000);
        folder.scan().unwrap();
        assert_eq!(records(&folder)[0].2, "note.bin");
        assert_eq!(unsure(&folder, &a), None);
    }
    // The witness: read again, the carrier is found where it went; gone, the item is let go.
    folder.scan().unwrap();
    assert_eq!(records(&folder)[0].2, "sub/note.bin");
    std::fs::remove_file(dir.path().join("sub/note.bin")).unwrap();
    folder.scan().unwrap();
    assert!(unsure(&folder, &a).is_some());
}

#[cfg(unix)]
#[test]
fn a_carrier_the_folder_holds_for_its_name_is_followed_once_the_name_is_free() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = notes_folder("01a00000-0000-7000-8000-00000000d151");
    if !super::test_support::keeps_case_apart(dir.path()) {
        eprintln!("skipped: the temporary folder reads names in either case as one");
        return;
    }
    let a = note(dir.path(), &folder, "a.md", "the first words\n");
    let b = note(dir.path(), &folder, "B.md", "other words\n");
    let c = note(dir.path(), &folder, "c.md", "third words\n");
    rename(dir.path(), "a.md", "b.md");
    rename(dir.path(), "c.md", "a.md");
    {
        // Unread, the file held for its name may be the first note's, so the one at its path waits.
        let _locked = crate::test_folders::locked(dir.path().join("b.md"), 0o000);
        let scanned = folder.scan().unwrap();
        assert!(
            scanned
                .flagged
                .iter()
                .any(|file| file.path == "a.md" && file.flag == "waiting"),
            "{scanned:?}"
        );
        assert_eq!(bound_item(&folder, "a.md"), Some(a.clone()));
        assert_eq!(bound_item(&folder, "c.md"), Some(c.clone()));
        assert_eq!(journaled(&folder), []);
    }
    folder.scan().unwrap();
    assert_eq!(
        records(&folder),
        [(a.clone(), "a.md".into(), "b.md".into())]
    );
    assert_eq!(bound_item(&folder, "a.md"), Some(c.clone()));
    folder.pull().unwrap();
    assert_eq!(names(dir.path()), ["B.md", "a.md", "b.md"]);
    rename(dir.path(), "B.md", "free.md");
    let back = folder.scan().unwrap();
    assert_eq!(back.created, 0, "{back:?}");
    assert_eq!(
        bindings(&folder),
        [
            ("a.md".into(), c),
            ("b.md".into(), a.clone()),
            ("free.md".into(), b)
        ]
    );
    let edge = folder.placement(&a).unwrap().unwrap();
    assert_eq!(super::placement::path_of(&edge), Some("b.md"));
    folder.pull().unwrap();
    assert_eq!(names(dir.path()), ["a.md", "b.md", "free.md"]);
}

#[test]
fn another_items_file_moved_over_a_carrier_takes_no_words_to_the_carried_item() {
    for older_is_carried in [true, false] {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = notes_folder("01a00000-0000-7000-8000-00000000d153");
        // Plain text has no ID line, so only its identity says whose file it is.
        let first = note(dir.path(), &folder, "first.txt", "the first words\n");
        let second = note(dir.path(), &folder, "second.txt", "other words\n");
        let ((a, at), (b, moved)) = if older_is_carried {
            ((first, "first.txt"), (second, "second.txt"))
        } else {
            ((second, "second.txt"), (first, "first.txt"))
        };
        rename(dir.path(), at, "note.bin");
        assert_eq!(folder.scan().unwrap().carried, 1);
        rename(dir.path(), moved, "note.bin");
        folder.scan().unwrap();
        assert_eq!(
            records(&folder),
            [(b.clone(), moved.into(), "note.bin".into())]
        );
        assert_eq!(unsure(&folder, &a).expect("the item is held").0, at);
        rename(dir.path(), "note.bin", "back.txt");
        assert_eq!(folder.scan().unwrap().created, 0);
        assert_eq!(bindings(&folder), [("back.txt".into(), b)]);
        assert_eq!(queued(&folder, WriteKind::UpdateItem, &a), 0);
        assert!(deletes_queued(&folder).is_empty());
    }
}

#[cfg(unix)]
#[test]
fn an_item_whose_held_carrier_is_replaced_by_another_file_is_held_for_the_person() {
    for read_now in [false, true] {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = notes_folder("01a00000-0000-7000-8000-00000000d152");
        if !super::test_support::keeps_case_apart(dir.path()) {
            eprintln!("skipped: the temporary folder reads names in either case as one");
            return;
        }
        let a = note(dir.path(), &folder, "a.md", "the first words\n");
        note(dir.path(), &folder, "B.md", "other words\n");
        let gone = note(dir.path(), &folder, "gone.md", "third words\n");
        rename(dir.path(), "a.md", "b.md");
        assert_eq!(folder.scan().unwrap().carried, 1);
        if read_now {
            std::fs::write(dir.path().join("new.tmp"), "new words\n").unwrap();
            rename(dir.path(), "B.md", "c.md");
        } else {
            std::fs::copy(dir.path().join("B.md"), dir.path().join("new.tmp")).unwrap();
        }
        rename(dir.path(), "new.tmp", "b.md");
        // The witness: an item whose file is gone from a path with no carrier is trashed past the grace.
        std::fs::remove_file(dir.path().join("gone.md")).unwrap();
        folder.scan().unwrap();
        let (path, reason) = unsure(&folder, &a).expect("the item is held");
        assert_eq!(path, "a.md");
        assert!(
            reason.contains("b.md, where another file is now"),
            "{reason}"
        );
        past_the_grace(&folder, "a.md");
        past_the_grace(&folder, "gone.md");
        folder.scan().unwrap();
        assert_eq!(queued(&folder, WriteKind::DeleteItem, &gone), 1);
        assert_eq!(queued(&folder, WriteKind::DeleteItem, &a), 0);
    }
}

#[test]
fn a_carried_copy_going_back_to_its_original_ends_its_record_in_the_same_step() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = notes_folder("01a00000-0000-7000-8000-00000000d032");
    let original = note(dir.path(), &folder, "original.md", "the first words\n");
    let copy = note(dir.path(), &folder, "note.md", "a copy's words\n");
    {
        let conn = folder.core.conn().unwrap();
        let mut bound = state::bound_at(&conn, "note.md").unwrap().unwrap();
        bound.bases.copy_of = Some(original.clone());
        state::bind(&conn, &bound).unwrap();
    }
    rename(dir.path(), "note.md", "note.bin");
    folder.scan().unwrap();
    let record = state::carried(&folder.core.conn().unwrap(), &copy)
        .unwrap()
        .unwrap();
    rename(dir.path(), "note.bin", "back.md");
    let claimed = record.at("note.bin");
    folder
        .hold_withdrawn_copy(
            &claimed,
            ("back.md", claimed.identity.clone(), &claimed.content_hash),
        )
        .unwrap();
    let bound = state::bound_at(&folder.core.conn().unwrap(), "back.md")
        .unwrap()
        .unwrap();
    assert_eq!(
        (bound.item_id, bound.held),
        (original, Some(Hold::CopyWithdrawn))
    );
    assert_eq!((records(&folder), journaled(&folder)), (vec![], vec![]));
}

#[test]
fn an_upgraded_note_another_file_carries_is_seeded_as_one_with_its_own_file_is() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = notes_folder("01a00000-0000-7000-8000-00000000d033");
    let a = note(dir.path(), &folder, "note.md", "the first words\n");
    let of = |sql: &str| {
        folder
            .core
            .conn()
            .unwrap()
            .query_row(sql, [], |row| row.get::<_, Option<String>>(0))
            .unwrap()
    };
    let unseeded = |table: &str| {
        folder
            .core
            .conn()
            .unwrap()
            .execute(&format!("UPDATE {table} SET bases = NULL"), [])
            .unwrap();
    };
    unseeded("folder_files");
    folder.seed_unseeded().unwrap();
    let in_place = of("SELECT bases FROM folder_files");
    rename(dir.path(), "note.md", "note.bin");
    folder.scan().unwrap();
    assert_eq!(records(&folder)[0].0, a);
    unseeded("folder_carried");
    folder.seed_unseeded().unwrap();
    let carried = of("SELECT bases FROM folder_carried");
    assert!(
        carried
            .as_ref()
            .is_some_and(|bases| bases.contains("version")),
        "{carried:?}"
    );
    assert_eq!(carried, in_place);
}
