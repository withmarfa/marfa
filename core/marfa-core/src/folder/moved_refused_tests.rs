use super::test_support::{
    bound_item, deletes_queued, folder_with, kept, landed, past_the_grace, queued_kinds,
};
use super::*;

const IDS: [&str; 3] = [
    "01a00000-0000-7000-8000-0000000000e1",
    "01a00000-0000-7000-8000-0000000000e2",
    "01a00000-0000-7000-8000-0000000000e3",
];
const REFUSED: &str = "UPDATE queue SET verdict = 'refused', reason = 'validation_error'
                        WHERE kind = 'update_item'";

type Synced = (tempfile::TempDir, Folder);

fn path(folder: &Synced) -> PathBuf {
    folder.0.path().join("note.md")
}

fn on_store(folder: &Synced, sql: &str) -> usize {
    folder.1.core.conn().unwrap().execute(sql, []).unwrap()
}

fn save(folder: &Synced, words: &str) {
    let text = std::fs::read_to_string(path(folder)).unwrap();
    std::fs::write(path(folder), format!("{text}{words}\n")).unwrap();
    assert_eq!(folder.1.scan().unwrap().updated, 1);
}

fn edits(folder: &Synced) -> usize {
    queued_kinds(&folder.1, WriteKind::UpdateItem)
}

/// Folders that hold one note, and only the first a file of it, in step at version 1.
fn folders() -> [Synced; 3] {
    let made = IDS.map(|id| folder_with(id, serde_json::json!({ "query": {} }), None));
    std::fs::write(path(&made[0]), "words\n").unwrap();
    made[0].1.scan().unwrap();
    let item = landed(&made[0].1, "note.md");
    on_store(&made[0], "DELETE FROM queue");
    made[0].1.pull().unwrap();
    made[0].1.scan().unwrap();
    let item = made[0].1.core.get(&item).unwrap().unwrap().as_wire();
    for (_, folder) in &made[1..] {
        let conn = folder.core.conn().unwrap();
        crate::store::upsert_item(&conn, &item, None, &Default::default()).unwrap();
        drop(conn);
        folder.scan().unwrap();
    }
    made
}

fn looked_past_the_grace(folder: &Synced) -> ScanReport {
    folder.1.scan().unwrap();
    past_the_grace(&folder.1, "note.md");
    folder.1.scan().unwrap()
}

#[test]
fn a_refused_change_is_sent_from_the_folder_its_note_moved_to() {
    for (settled, renamed, left_first) in [
        (true, true, true),
        (true, false, true),
        (false, true, true),
        (true, true, false),
        (false, true, false),
    ] {
        let case = format!("settled {settled}, renamed {renamed}, left first {left_first}");
        let (_registry, _own) = registry::tests::own_registry();
        let [from, to, _third] = folders();
        let item = bound_item(&from.1, "note.md");
        save(&from, "mine");
        assert_eq!(on_store(&from, REFUSED), 1);
        if settled {
            from.1.settle_answers().unwrap();
        }
        if renamed {
            std::fs::rename(path(&from), path(&to)).unwrap();
        } else {
            std::fs::copy(path(&from), path(&to)).unwrap();
            std::fs::remove_file(path(&from)).unwrap();
        }
        if left_first {
            looked_past_the_grace(&from);
            let arriving = Some(state::Kept::Arriving);
            assert_eq!(kept(&from.1, "note.md"), arriving, "{case}");
        }

        to.1.scan().unwrap();
        assert_eq!(
            (bound_item(&to.1, "note.md"), edits(&to)),
            (item, 1),
            "{case}"
        );
        let sent = to.1.core.queue().unwrap().remove(0);
        assert_eq!(sent.base_version, Some(1), "{case}");
        if left_first {
            from.1.scan().unwrap();
        } else {
            looked_past_the_grace(&from);
        }
        assert_eq!(bound_item(&from.1, "note.md"), None, "{case}");
        assert_eq!(deletes_queued(&from.1), [], "{case}");
    }
}

#[test]
fn a_restore_leaves_a_note_with_a_refused_change_to_the_folder_it_moved_to() {
    let (_registry, _own) = registry::tests::own_registry();
    let [from, to, _third] = folders();
    let item = bound_item(&from.1, "note.md");
    save(&from, "mine");
    on_store(&from, REFUSED);
    from.1.settle_answers().unwrap();
    std::fs::rename(path(&from), path(&to)).unwrap();
    from.1.scan().unwrap();
    let paused = ["note.md".to_string()];
    state::set_paused(&from.1.core.conn().unwrap(), state::Removal::Disk, &paused).unwrap();
    let restored = from.1.restore().unwrap();
    assert_eq!((restored.put_back, restored.moved.len()), (0, 1));
    assert!(!path(&from).exists());
    to.1.scan().unwrap();
    assert_eq!((bound_item(&to.1, "note.md"), edits(&to)), (item, 1));
}

#[test]
fn a_moved_note_is_let_go_at_the_first_look_only_with_nothing_unsent() {
    type Before = fn(&Synced);
    let cases: [(&str, Before); 3] = [
        ("nothing unsent", |_| {}),
        ("an edit that waits", |from| save(from, "mine")),
        ("an edit that waits after a refused one", |from| {
            save(from, "mine");
            on_store(from, REFUSED);
            from.1.settle_answers().unwrap();
            save(from, "more");
        }),
    ];
    for (what, before) in cases {
        let (_registry, _own) = registry::tests::own_registry();
        let [from, to, _third] = folders();
        before(&from);
        std::fs::rename(path(&from), path(&to)).unwrap();
        let unsent = edits(&from) > 0;
        assert_eq!(
            looked_past_the_grace(&from).moved_away,
            usize::from(!unsent),
            "{what}"
        );
        let arriving = unsent.then_some(state::Kept::Arriving);
        assert_eq!(kept(&from.1, "note.md"), arriving, "{what}");
    }
}

#[test]
fn a_refused_line_is_known_and_sent_again_where_its_note_moved_to() {
    let tier = state::Field::Tier;
    for changed_elsewhere in [false, true] {
        let (_registry, _own) = registry::tests::own_registry();
        let [from, to, _third] = folders();
        let text = std::fs::read_to_string(path(&from)).unwrap();
        std::fs::write(path(&from), text.replace("tier: library", "tier: feed")).unwrap();
        assert_eq!(from.1.scan().unwrap().updated, 1);
        assert_eq!(on_store(&from, REFUSED), 1);
        from.1.settle_answers().unwrap();
        if changed_elsewhere {
            let item = bound_item(&from.1, "note.md").unwrap();
            let mut theirs = to.1.core.get(&item).unwrap().unwrap().as_wire();
            theirs.version += 1;
            theirs.properties.insert("body".into(), "theirs\n".into());
            let conn = to.1.core.conn().unwrap();
            crate::store::upsert_item(&conn, &theirs, None, &Default::default()).unwrap();
        }

        std::fs::rename(path(&from), path(&to)).unwrap();
        to.1.scan().unwrap();
        let bound = state::bound_at(&to.1.core.conn().unwrap(), "note.md").unwrap();
        assert!(bound.unwrap().writes.refuses(&tier), "{changed_elsewhere}");
        let sent = to.1.core.queue().unwrap();
        assert!(
            sent.iter().any(|write| write.body["tier"] == "feed"),
            "{changed_elsewhere}: {sent:?}"
        );
    }
}

#[test]
fn a_large_move_is_asked_about_once_and_again_only_where_the_files_went() {
    let (_registry, _own) = registry::tests::own_registry();
    let [from, to, _third] = folders();
    let names: Vec<String> = (0..12).map(|n| format!("move {n}.txt")).collect();
    for name in &names {
        std::fs::write(from.0.path().join(name), name).unwrap();
    }
    from.1.scan().unwrap();
    for name in &names {
        let item = landed(&from.1, name);
        let item = from.1.core.get(&item).unwrap().unwrap().as_wire();
        let conn = to.1.core.conn().unwrap();
        crate::store::upsert_item(&conn, &item, None, &Default::default()).unwrap();
    }
    on_store(&from, "DELETE FROM queue");
    for name in &names {
        std::fs::rename(from.0.path().join(name), to.0.path().join(name)).unwrap();
    }
    let past = || {
        for name in &names {
            past_the_grace(&from.1, name);
        }
    };
    assert_eq!(from.1.scan().unwrap().paused, 12);
    past();
    from.1.confirm(ConfirmKind::Removals, None).unwrap();
    assert_eq!(kept(&from.1, &names[0]), Some(state::Kept::Arriving));
    assert_eq!(from.1.scan().unwrap().paused, 0);

    for name in &names {
        std::fs::remove_file(to.0.path().join(name)).unwrap();
    }
    assert_eq!(from.1.scan().unwrap().deleted, 0);
    past();
    assert_eq!(from.1.scan().unwrap().paused, 12);
}

#[test]
fn a_create_with_no_answer_stays_with_the_folder_its_file_left() {
    let (_registry, _own) = registry::tests::own_registry();
    let [from, to, _third] = folders();
    let [there, here] = [&from, &to].map(|folder| folder.0.path().join("new.txt"));
    std::fs::write(&there, "words\n").unwrap();
    from.1.scan().unwrap();
    let item = bound_item(&from.1, "new.txt").unwrap();
    let mut taken = from.1.core.get(&item).unwrap().unwrap().as_wire();
    taken.version = 1;
    let conn = to.1.core.conn().unwrap();
    crate::store::upsert_item(&conn, &taken, None, &Default::default()).unwrap();
    drop(conn);

    std::fs::rename(there, here).unwrap();
    to.1.scan().unwrap();
    assert_eq!(bound_item(&to.1, "new.txt"), Some(item.clone()));
    assert_eq!(queued_kinds(&to.1, WriteKind::CreateItem), 0);
    assert!(to.1.core.get(&item).unwrap().is_some());
    assert_eq!(queued_kinds(&from.1, WriteKind::CreateItem), 1);
}

#[test]
fn a_note_moved_on_is_taken_as_the_last_folder_knew_it() {
    for (between, renamed) in [(false, true), (true, true), (false, false), (true, false)] {
        let on = |from: &Synced, to: &Synced| {
            if renamed {
                std::fs::rename(path(from), path(to)).unwrap();
            } else {
                std::fs::copy(path(from), path(to)).unwrap();
                std::fs::remove_file(path(from)).unwrap();
            }
        };
        let (_registry, _own) = registry::tests::own_registry();
        let [first, second, third] = folders();
        save(&first, "mine");
        on_store(&first, REFUSED);
        first.1.settle_answers().unwrap();
        on(&first, &second);
        if between {
            second.1.scan().unwrap();
            assert_eq!(edits(&second), 1, "the witness");
        }
        on(&second, &third);
        third.1.scan().unwrap();
        assert_eq!(edits(&third), 1, "between {between}, renamed {renamed}");
    }
}

#[test]
fn a_picture_whose_upload_was_refused_and_its_edit_not_yet_is_sent_from_the_folder_it_moved_to() {
    let (_registry, _own) = registry::tests::own_registry();
    let [from, to, _third] = folders();
    let [there, here] = [&from, &to].map(|folder| folder.0.path().join("photo.bin"));
    std::fs::write(&there, [7, 7, 7]).unwrap();
    from.1.scan().unwrap();
    let item = landed(&from.1, "photo.bin");
    on_store(&from, "DELETE FROM queue");
    let held = from.1.core.get(&item).unwrap().unwrap().as_wire();
    let conn = to.1.core.conn().unwrap();
    crate::store::upsert_item(&conn, &held, None, &Default::default()).unwrap();
    drop(conn);
    std::fs::write(&there, [8, 8, 8]).unwrap();
    assert_eq!(from.1.scan().unwrap().updated, 1);
    let refused = "UPDATE queue SET verdict = 'refused' WHERE kind = 'upload_blob'";
    assert_eq!(on_store(&from, refused), 1);

    std::fs::rename(there, here).unwrap();
    to.1.scan().unwrap();
    assert_eq!(bound_item(&to.1, "photo.bin"), Some(item));
    assert_eq!(edits(&to), 1);
}

#[test]
fn a_picture_copied_on_through_two_folders_keeps_its_item() {
    let (_registry, _own) = registry::tests::own_registry();
    let [first, second, third] = folders();
    let [a, b, c] = [&first, &second, &third].map(|folder| folder.0.path().join("photo.bin"));
    std::fs::write(&a, [7, 7, 7]).unwrap();
    first.1.scan().unwrap();
    let item = landed(&first.1, "photo.bin");
    on_store(&first, "DELETE FROM queue");
    let held = first.1.core.get(&item).unwrap().unwrap().as_wire();
    for other in [&second, &third] {
        let conn = other.1.core.conn().unwrap();
        crate::store::upsert_item(&conn, &held, None, &Default::default()).unwrap();
    }
    std::fs::write(&a, [8, 8, 8]).unwrap();
    assert_eq!(first.1.scan().unwrap().updated, 1);
    on_store(&first, REFUSED);
    first.1.settle_answers().unwrap();
    std::fs::copy(&a, &b).unwrap();
    std::fs::remove_file(&a).unwrap();
    second.1.scan().unwrap();
    assert_eq!(
        bound_item(&second.1, "photo.bin"),
        Some(item.clone()),
        "the witness"
    );
    std::fs::copy(&b, &c).unwrap();
    std::fs::remove_file(&b).unwrap();
    third.1.scan().unwrap();
    assert_eq!(bound_item(&third.1, "photo.bin"), Some(item));
    assert_eq!(edits(&third), 1);
    assert_eq!(queued_kinds(&third.1, WriteKind::UploadBlob), 1);
}

#[test]
fn a_line_typed_where_a_note_moved_with_an_unsent_save_is_sent_once_and_nothing_else_is() {
    let named = |names: &[&str]| -> Vec<String> { names.iter().map(|it| it.to_string()).collect() };
    let edited = |folder: &Synced, was: &str, now: &str| {
        let text = std::fs::read_to_string(path(folder)).unwrap();
        assert!(text.contains(was), "{text}");
        std::fs::write(path(folder), text.replace(was, now)).unwrap();
    };
    // Where a tag was refused, or the folder has a record of the note, the line is flagged and not sent.
    for (refused, known) in [(false, false), (true, false), (false, true)] {
        let case = format!("refused {refused}, known {known}");
        let (_registry, _own) = registry::tests::own_registry();
        let [from, to, _third] = folders();
        let item = bound_item(&from.1, "note.md").unwrap();
        let holds = |folder: &Synced, version: i64, words: &str, tags: &[&str]| {
            let mut wire = folder.1.core.get(&item).unwrap().unwrap().as_wire();
            wire.version = version;
            wire.properties.insert("body".into(), words.into());
            let conn = folder.1.core.conn().unwrap();
            crate::store::upsert_item(&conn, &wire, Some(&named(tags)), &Default::default())
                .unwrap();
        };
        holds(&from, 2, "words\n", &["kept", "out"]);
        from.1.pull().unwrap();
        edited(&from, "\"kept\"", "\"kept\",\"queued\"");
        save(&from, "mine");
        if refused {
            on_store(
                &from,
                "UPDATE queue SET verdict = 'refused' WHERE kind = 'add_tag'",
            );
        }
        holds(&to, 3, "theirs\n", &["kept"]);
        if known {
            let own = fields::Own::of(&to.1.core.get(&item).unwrap().unwrap());
            let tags = Some(shown::TagRecord::first(None, 1, own));
            let record = shown::Shown {
                tags,
                ..shown::Shown::default()
            };
            shown::keep(&to.1.core.conn().unwrap(), &item, &record).unwrap();
        }

        std::fs::rename(path(&from), path(&to)).unwrap();
        edited(&to, "\"kept\"", "\"kept\",\"added\"");
        edited(&to, "tier: library", "tier: feed");
        let report = to.1.scan().unwrap();
        let queue = to.1.core.queue().unwrap();
        let mut tags: Vec<_> = queue
            .iter()
            .filter(|write| write.kind == WriteKind::AddTag)
            .filter_map(|write| write.tag.as_deref())
            .collect();
        tags.sort_unstable();
        let tier = queue.iter().any(|write| write.body["tier"] == "feed");
        assert_eq!(queued_kinds(&to.1, WriteKind::RemoveTag), 0, "{case}");
        let flagged = report.flagged.iter().any(|it| it.reason.contains("added"));
        match (refused, known) {
            (false, false) => assert_eq!(
                (tags, tier, flagged),
                (vec!["added", "queued"], true, false)
            ),
            (true, _) => assert_eq!((tags, tier, flagged), (vec![], false, true), "{case}"),
            (_, true) => assert_eq!(
                (tags, tier, flagged),
                (vec!["queued"], false, true),
                "{case}"
            ),
        }
    }
}
