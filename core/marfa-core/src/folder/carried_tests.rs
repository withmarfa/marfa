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
