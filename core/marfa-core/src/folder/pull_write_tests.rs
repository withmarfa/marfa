use super::test_support::{
    body_of, bound_paths, changed_elsewhere, landed, past_the_grace, read, set_item_state,
    settled_notes,
};
use super::*;

fn files_in(dir: &Path) -> Vec<(String, String)> {
    let mut files: Vec<_> = walkdir(dir)
        .into_iter()
        .map(|path| {
            let text = std::fs::read_to_string(&path).unwrap();
            let name = path
                .strip_prefix(dir)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            (name, text)
        })
        .collect();
    files.sort();
    files
}

fn walkdir(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.file_name().is_some_and(|name| name == STATE_DIR) {
            continue;
        }
        if path.is_dir() {
            found.extend(walkdir(&path));
        } else {
            found.push(path);
        }
    }
    found
}

#[test]
fn a_pull_writes_back_no_file_moved_since_the_scan() {
    for (to, edit) in [
        ("moved.md", None),
        ("sub/moved.md", None),
        ("moved.md", Some("mine")),
    ] {
        let (dir, folder) = settled_notes(&["a.md"]);
        let item_id = landed(&folder, "a.md");
        if let Some(parent) = Path::new(to).parent() {
            std::fs::create_dir_all(dir.path().join(parent)).unwrap();
        }
        std::fs::rename(dir.path().join("a.md"), dir.path().join(to)).unwrap();
        if let Some(edit) = edit {
            let text = read(dir.path(), to).unwrap().replace("body", edit);
            std::fs::write(dir.path().join(to), text).unwrap();
        }

        let pulled = folder.pull().unwrap();
        assert!(
            !dir.path().join("a.md").exists(),
            "{to} {edit:?}: the pull wrote back a file moved since the scan: {pulled:?}"
        );
        assert_eq!(pulled.written + pulled.rewritten, 0, "{to}: {pulled:?}");
        assert_eq!(pulled.unwritten, 1, "{to}: {pulled:?}");

        let scanned = folder.scan().unwrap();
        assert_eq!(
            (scanned.created, scanned.renamed, scanned.missing),
            (0, 1, 0),
            "{to}: {scanned:?}"
        );
        folder.pull().unwrap();
        folder.scan().unwrap();
        let files = files_in(dir.path());
        assert_eq!(files.len(), 1, "{to}: {files:?}");
        assert_eq!(files[0].0, to);
        assert!(files[0].1.contains(&format!("marfa_id: {item_id}")));
        assert_eq!(bound_paths(&folder), [(to.to_string(), item_id.clone())]);
        let item = folder.core.get(&item_id).unwrap().unwrap();
        assert_eq!(item.properties["title"], "moved", "{to}");
        if let Some(edit) = edit {
            assert!(files[0].1.contains(edit), "{to}: {files:?}");
            assert!(body_of(&folder, to).starts_with(edit));
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
#[test]
fn a_pull_ends_with_one_full_flush_however_many_files_it_lands() {
    let (dir, folder) = settled_notes(&["a.md", "b.md", "c.md"]);
    let mut counted = Vec::new();
    for (round, names) in [&["a.md"][..], &["a.md", "b.md", "c.md"]]
        .into_iter()
        .enumerate()
    {
        let body = format!("from elsewhere {round}");
        for name in names {
            changed_elsewhere(&folder, &landed(&folder, name), &body);
        }
        landing::COUNTS.with(|counts| counts.set((0, 0)));
        let pulled = folder.pull().unwrap();
        assert_eq!(pulled.rewritten, names.len(), "{pulled:?}");
        for name in names {
            assert!(read(dir.path(), name).unwrap().contains(&body));
        }
        counted.push(landing::COUNTS.with(std::cell::Cell::get));
    }
    assert_eq!(counted[1].1, 1, "{counted:?}: a full flush a file");
    if cfg!(any(target_os = "macos", target_os = "ios")) {
        assert_eq!(
            counted[1].0,
            counted[0].0 + 4,
            "{counted:?}: two ordering flushes a file"
        );
    }
    // The witness: a pull that lands nothing flushes nothing.
    landing::COUNTS.with(|counts| counts.set((0, 0)));
    folder.pull().unwrap();
    assert_eq!(landing::COUNTS.with(std::cell::Cell::get), (0, 0));
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
#[test]
fn a_pull_that_errors_part_way_still_flushes_the_files_it_ordered() {
    let (_dir, folder) = settled_notes(&["a.md"]);
    folder
        .core
        .conn()
        .map(|conn| crate::store::meta_set(&conn, crate::store::META_REFILL, "{}"))
        .unwrap()
        .unwrap();
    let fails = |folder: &Folder| {
        landing::COUNTS.with(|counts| counts.set((0, 0)));
        let failed = folder.pull_into(None, &mut PullReport::default(), None);
        assert!(
            matches!(failed, Err(CoreError::HydrationIncomplete)),
            "{failed:?}"
        );
        landing::COUNTS.with(std::cell::Cell::get)
    };
    // The witness: with nothing ordered, the failed pull flushes nothing.
    assert_eq!(fails(&folder), (0, 0));
    folder
        .land_ordered(
            &folder.core.conn().unwrap(),
            &folder.root.join("b.md"),
            |file, _| std::io::Write::write_all(file, b"text"),
            |_| true,
        )
        .unwrap();
    assert_eq!(fails(&folder).1, 1, "the ordered file was left unflushed");
    assert_eq!(fails(&folder), (0, 0), "and it is flushed only once");
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
#[test]
fn a_file_on_another_volume_than_the_store_lands_in_full() {
    use std::os::unix::fs::MetadataExt;
    let (dir, folder) = settled_notes(&["a.md"]);
    for name in ["same", "other"] {
        std::fs::create_dir(dir.path().join(name)).unwrap();
    }
    let other = std::fs::metadata(dir.path().join("other")).unwrap().ino();
    FOREIGN_VOLUME.with(|foreign| foreign.borrow_mut().push(other));
    let land = |path: &str| {
        landing::COUNTS.with(|counts| counts.set((0, 0)));
        folder
            .land_ordered(
                &folder.core.conn().unwrap(),
                &folder.root.join(path),
                |file, _| std::io::Write::write_all(file, b"text"),
                |_| true,
            )
            .unwrap();
        landing::COUNTS.with(std::cell::Cell::get)
    };
    let (same, elsewhere) = (land("same/a.md"), land("other/a.md"));
    FOREIGN_VOLUME.with(|foreign| foreign.borrow_mut().clear());
    assert_eq!(same, (2, 0), "the witness: one volume is ordered only");
    assert_eq!(elsewhere, (0, 2), "another volume is made durable in full");
    landing::COUNTS.with(|counts| counts.set((0, 0)));
    folder.flush_landed().unwrap();
    assert_eq!(landing::COUNTS.with(std::cell::Cell::get), (0, 1));
}

#[test]
fn a_pull_writes_back_no_file_deleted_since_the_scan_and_the_delete_stands() {
    for written in [true, false] {
        let (dir, folder) = settled_notes(&["a.md"]);
        let item_id = landed(&folder, "a.md");
        if written {
            changed_elsewhere(&folder, &item_id, "from b");
            folder.pull().unwrap();
            folder.scan().unwrap();
            assert!(read(dir.path(), "a.md").unwrap().contains("from b"));
        }
        std::fs::remove_file(dir.path().join("a.md")).unwrap();

        let pulled = folder.pull().unwrap();
        assert!(!dir.path().join("a.md").exists(), "{written}: {pulled:?}");
        assert_eq!(pulled.unwritten, 1, "{written}: {pulled:?}");

        assert_eq!(folder.scan().unwrap().missing, 1);
        let pulled = folder.pull().unwrap();
        assert_eq!(pulled.revived, 0, "{written}: {pulled:?}");
        assert!(!dir.path().join("a.md").exists(), "{written}");
        past_the_grace(&folder, "a.md");
        let swept = folder.scan().unwrap();
        assert_eq!(swept.deleted, 1, "{written}: {swept:?}");
        assert_eq!(swept.trashed, ["a.md"], "{written}");
        assert!(files_in(dir.path()).is_empty());
        folder.pull().unwrap();
        assert!(files_in(dir.path()).is_empty());
        assert!(bound_paths(&folder).is_empty(), "{written}");
    }
}

#[test]
fn a_file_deleted_since_the_scan_comes_back_once_journaled_for_a_change_it_shows() {
    let (dir, folder) = settled_notes(&["a.md"]);
    let item_id = landed(&folder, "a.md");
    std::fs::remove_file(dir.path().join("a.md")).unwrap();
    changed_elsewhere(&folder, &item_id, "from b");

    let pulled = folder.pull().unwrap();
    assert!(!dir.path().join("a.md").exists(), "{pulled:?}");
    assert_eq!(pulled.unwritten, 1, "{pulled:?}");

    assert_eq!(folder.scan().unwrap().missing, 1);
    let revived = folder.pull().unwrap();
    assert_eq!(revived.revived, 1, "{revived:?}");
    let files = files_in(dir.path());
    assert_eq!(files.len(), 1, "{files:?}");
    assert!(files[0].1.contains("from b"));
    assert!(files[0].1.contains(&format!("marfa_id: {item_id}")));
    let scanned = folder.scan().unwrap();
    assert_eq!((scanned.created, scanned.missing), (0, 0), "{scanned:?}");
    assert!(
        state::journaled(&folder.core.conn().unwrap())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_file_the_pull_wrote_and_then_gone_since_the_scan_is_unwritten_not_unchanged() {
    for gone in [None, Some(None), Some(Some("moved.md"))] {
        let (dir, folder) = settled_notes(&["a.md"]);
        let item_id = landed(&folder, "a.md");
        std::fs::remove_file(dir.path().join("a.md")).unwrap();
        changed_elsewhere(&folder, &item_id, "from b");
        folder.pull().unwrap();
        assert_eq!(folder.scan().unwrap().missing, 1);
        assert_eq!(folder.pull().unwrap().revived, 1, "{gone:?}");
        folder.scan().unwrap();
        let revived = read(dir.path(), "a.md").unwrap();
        match gone {
            None => {}
            Some(None) => std::fs::remove_file(dir.path().join("a.md")).unwrap(),
            Some(Some(to)) => {
                std::fs::rename(dir.path().join("a.md"), dir.path().join(to)).unwrap();
            }
        }

        let pulled = folder.pull().unwrap();
        assert_eq!(pulled.written + pulled.rewritten, 0, "{gone:?}: {pulled:?}");
        if gone.is_none() {
            assert_eq!((pulled.unchanged, pulled.unwritten), (1, 0), "{pulled:?}");
            assert!(pulled.flagged.is_empty(), "{pulled:?}");
            assert_eq!(read(dir.path(), "a.md"), Some(revived));
            continue;
        }
        assert_eq!(
            (pulled.unchanged, pulled.unwritten),
            (0, 1),
            "{gone:?}: {pulled:?}"
        );
        assert_eq!(pulled.flagged.len(), 1, "{pulled:?}");
        assert_eq!(
            (pulled.flagged[0].path.as_str(), pulled.flagged[0].flag),
            ("a.md", "unwritten")
        );
        assert!(!dir.path().join("a.md").exists(), "{gone:?}");
    }
}

#[cfg(unix)]
#[test]
fn a_pull_writes_nothing_over_a_file_it_cannot_read() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, folder) = settled_notes(&["a.md"]);
    let item_id = landed(&folder, "a.md");
    changed_elsewhere(&folder, &item_id, "from b");
    let path = dir.path().join("a.md");
    let before = std::fs::read(&path).unwrap();
    let _sealed = crate::test_folders::locked(&path, 0o000);
    if std::fs::read(&path).is_ok() {
        return;
    }

    let pulled = folder.pull().unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(pulled.unwritten, 1, "{pulled:?}");
    assert_eq!(pulled.written + pulled.rewritten, 0, "{pulled:?}");
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_eq!(bound_paths(&folder), [("a.md".to_string(), item_id)]);
    assert!(
        state::journaled(&folder.core.conn().unwrap())
            .unwrap()
            .is_empty()
    );
    // The witness: readable again, the same pull writes the change.
    folder.pull().unwrap();
    assert!(read(dir.path(), "a.md").unwrap().contains("from b"));
}

#[test]
fn a_pull_writes_into_a_present_file_changed_elsewhere() {
    // The witness for the tests above: the same pull with the file in place writes the change.
    let (dir, folder) = settled_notes(&["a.md"]);
    let item_id = landed(&folder, "a.md");
    changed_elsewhere(&folder, &item_id, "from b");
    let pulled = folder.pull().unwrap();
    assert_eq!(pulled.unwritten, 0, "{pulled:?}");
    assert!(read(dir.path(), "a.md").unwrap().contains("from b"));
}

/// A settled note whose file is saved with `closing` for its closing fence, above a body that holds a rule.
fn saved_closing(closing: &str) -> (super::test_support::ScannedDir, Folder, String) {
    let (dir, folder) = settled_notes(&["a.md"]);
    let item_id = landed(&folder, "a.md");
    folder
        .core
        .conn()
        .unwrap()
        .execute("DELETE FROM queue", [])
        .unwrap();
    folder.pull().unwrap();
    folder.scan().unwrap();
    let shown = read(dir.path(), "a.md").unwrap();
    let (front, _) = shown.rsplit_once("---\n").unwrap();
    std::fs::write(
        dir.path().join("a.md"),
        format!("{front}{closing}\n{RULED}"),
    )
    .unwrap();
    (dir, folder, item_id)
}

const RULED: &str = "First.\n\n---\n\nSecond.\n";

#[test]
fn a_file_an_earlier_build_read_short_sends_its_whole_body_and_is_not_written_over_first() {
    for (closing, readable) in [("--- ", true), ("...", false)] {
        for pulled_first in [false, true] {
            let (dir, folder, item_id) = saved_closing("---");
            folder.scan().unwrap();
            // As the earlier build left it: the item and the binding hold the text below the rule alone.
            let slipped =
                read(dir.path(), "a.md")
                    .unwrap()
                    .replacen("\n---\n", &format!("\n{closing}\n"), 1);
            std::fs::write(dir.path().join("a.md"), &slipped).unwrap();
            {
                let conn = folder.core.conn().unwrap();
                conn.execute("DELETE FROM queue", []).unwrap();
                conn.execute(
                    "UPDATE items SET properties = json_set(properties, '$.body', '\nSecond.\n') WHERE id = ?1",
                    [&item_id],
                )
                .unwrap();
                let bound = state::bound_at(&conn, "a.md").unwrap().unwrap();
                let hash = state::hash(slipped.as_bytes());
                state::bind(
                    &conn,
                    &state::Bound {
                        content_hash: hash.clone(),
                        written_hash: Some(hash),
                        presentation: bound
                            .presentation
                            .clone()
                            .map(|shown| shown.with_body("\nSecond.\n")),
                        writes: state::Writes::default(),
                        ..bound
                    },
                )
                .unwrap();
                crate::store::meta_delete(&conn, "folder_files_read_again").unwrap();
                conn.execute(
                    "INSERT INTO tags (item_id, tag, position) VALUES (?1, 'phone', 0)",
                    [&item_id],
                )
                .unwrap();
            }
            let case = format!("{closing:?}, pulled first: {pulled_first}");
            if pulled_first {
                folder.pull().unwrap();
                assert_eq!(
                    read(dir.path(), "a.md").as_deref(),
                    Some(slipped.as_str()),
                    "{case}"
                );
            }
            let scanned = folder.scan().unwrap();
            assert_eq!(
                scanned.updated,
                usize::from(readable),
                "{case}: {scanned:?}"
            );
            if readable {
                assert_eq!(body_of(&folder, "a.md"), RULED, "{case}");
            } else {
                assert_eq!(scanned.flagged[0].flag, "unreadable", "{case}");
            }
            let pulled = folder.pull().unwrap();
            assert!(
                read(dir.path(), "a.md")
                    .unwrap()
                    .ends_with(&format!("\n{closing}\n{RULED}")),
                "{case}: {pulled:?}"
            );
            super::test_support::trashed_elsewhere(&folder, &item_id);
            folder
                .core
                .conn()
                .unwrap()
                .execute("DELETE FROM queue", [])
                .unwrap();
            let pulled = folder.pull().unwrap();
            assert_eq!(pulled.kept, usize::from(!readable), "{case}: {pulled:?}");
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Left {
    Waiting,
    SetAside,
    Refused,
    RefusedAndSettled,
}

/// A note edited here and tagged elsewhere before the edit was sent, so its file holds both and is the folder's own bytes. Gives the edit's queued write.
fn rewritten_over_an_edit(
    settings: Value,
    edited: bool,
) -> (super::test_support::ScannedDir, Folder, String, String) {
    let (dir, folder) = super::test_support::answered_notes_in(settings, &["a.md"]);
    let item_id = landed(&folder, "a.md");
    folder.pull().unwrap();
    folder.scan().unwrap();
    let mut write = String::new();
    if edited {
        let text = read(dir.path(), "a.md").unwrap() + "only here\n";
        std::fs::write(dir.path().join("a.md"), text).unwrap();
        assert_eq!(folder.scan().unwrap().updated, 1);
        write = folder
            .core
            .conn()
            .unwrap()
            .query_row(
                "SELECT id FROM queue WHERE kind = 'update_item'",
                [],
                |row| row.get(0),
            )
            .unwrap();
    }
    folder
        .core
        .conn()
        .unwrap()
        .execute_batch(&format!(
            "INSERT INTO tags (item_id, tag, position) VALUES ('{item_id}', 'phone', 0);
             UPDATE items SET version = version + 1 WHERE id = '{item_id}';"
        ))
        .unwrap();
    assert_eq!(folder.pull().unwrap().rewritten, 1);
    let bound = state::bound_at(&folder.core.conn().unwrap(), "a.md")
        .unwrap()
        .unwrap();
    let bytes = std::fs::read(dir.path().join("a.md")).unwrap();
    assert_eq!(bound.written_hash, Some(state::hash(&bytes)));
    (dir, folder, item_id, write)
}

fn left_as(folder: &Folder, write: &str, left: Left) {
    let answer = match left {
        Left::Waiting => return,
        Left::SetAside => "verdict = 'blocked', reason = 'failing_alone'",
        Left::Refused | Left::RefusedAndSettled => "verdict = 'refused', reason = 'item_not_found'",
    };
    folder
        .core
        .conn()
        .unwrap()
        .execute(&format!("UPDATE queue SET {answer} WHERE id = ?1"), [write])
        .unwrap();
    if left == Left::RefusedAndSettled {
        folder.hold_refused().unwrap();
    }
}

#[test]
fn a_departed_file_that_holds_an_edit_the_server_never_took_stays_until_it_is_discarded() {
    let any = serde_json::json!({ "query": {} });
    let active = serde_json::json!({ "query": { "state": ["active"] } });
    for (settings, away) in [(any, "trashed"), (active, "archived")] {
        // The witness: with no edit, the file goes.
        let (dir, folder, item_id, _) = rewritten_over_an_edit(settings.clone(), false);
        set_item_state(&folder, &item_id, away);
        let pulled = folder.pull().unwrap();
        assert_eq!((pulled.removed, pulled.kept), (1, 0), "{pulled:?}");
        assert!(read(dir.path(), "a.md").is_none());

        for left in [
            Left::Waiting,
            Left::SetAside,
            Left::Refused,
            Left::RefusedAndSettled,
        ] {
            let case = format!("{away}, {left:?}");
            let (dir, folder, item_id, write) = rewritten_over_an_edit(settings.clone(), true);
            left_as(&folder, &write, left);
            // Away, back and away again.
            for state in [away, "active", away] {
                set_item_state(&folder, &item_id, state);
                let pulled = folder.pull().unwrap();
                let kept = usize::from(state == away);
                assert_eq!(
                    (pulled.removed, pulled.kept),
                    (0, kept),
                    "{case}: {pulled:?}"
                );
                assert!(
                    read(dir.path(), "a.md").unwrap().contains("only here"),
                    "{case}, {state}"
                );
            }
            match left {
                Left::Waiting => continue,
                // A withdrawn write leaves the queue; withdrawing it through the core reads the server.
                Left::SetAside => {
                    let conn = folder.core.conn().unwrap();
                    conn.execute("DELETE FROM queue WHERE id = ?1", [&write])
                        .unwrap();
                }
                Left::Refused | Left::RefusedAndSettled => {
                    assert!(folder.core.discard(&write).unwrap());
                }
            }
            let pulled = folder.pull().unwrap();
            assert_eq!((pulled.removed, pulled.kept), (1, 0), "{case}: {pulled:?}");
        }
    }
}
