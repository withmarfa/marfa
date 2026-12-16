use super::test_support::{
    bound_item, deletes_queued, folder_with, landed, past_the_grace, watched_notes_in,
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
            server.on(
                &format!("/items/{id}"),
                (0..8)
                    .map(|_| crate::scripted::refusal(429, "rate_limited"))
                    .collect(),
            );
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
        let scanned = folder.scan().unwrap();
        if !carrier {
            // The witness: with no carrier it is journaled and goes past the grace.
            assert_eq!(scanned.missing, 1, "{scanned:?}");
            std::fs::remove_file(dir.path().join("note.md")).unwrap();
            past_the_grace(&folder, "note.md");
            folder.scan().unwrap();
            assert_eq!(queued(&folder, WriteKind::DeleteItem, &a), 1);
            continue;
        }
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
    for (edited, sending) in [(false, false), (true, false), (false, true)] {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder, a, b) = carried_beneath_another("01a00000-0000-7000-8000-00000000d007");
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
            super::test_support::set_item_state(&folder, id, "trashed");
        }
        let pulled = folder.pull().unwrap();
        assert_eq!((pulled.removed, pulled.kept), (1, 1), "{pulled:?}");
        assert_eq!(names(dir.path()), ["note.bin", "note.md"]);
        assert_eq!(read(dir.path(), "note.bin"), bytes);
        assert_eq!(bindings(&folder), [("note.md".into(), b)]);
        let stays = edited || sending;
        assert_eq!(records(&folder).len(), usize::from(stays), "{pulled:?}");
        assert_eq!(pinned(&folder, &a), stays);
        assert_eq!(folder.placement(&a).unwrap().is_some(), stays);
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
    let (dir, folder, a, b) = carried_beneath_another("01a00000-0000-7000-8000-00000000d009");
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
        assert_eq!(record().record().bases.sent_writes(), [edit.id.clone()]);
        match answer {
            "refused" => {
                let conn = folder.core.conn().unwrap();
                crate::store::mark_sent(&conn, &edit.id).unwrap();
                let said = r#"{"error":{"code":"item_locked","message":"no"}}"#;
                crate::store::record_refusal(&conn, &edit, "item_locked", Some(said), false)
                    .unwrap();
                drop(conn);
                folder.hold_refused().unwrap();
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
                assert!(state::untaken(&record().record().content_hash));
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
