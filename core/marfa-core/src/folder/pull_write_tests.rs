use super::bases::{self, Bases, Generation, Since};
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
    let (dir, folder) = settled_notes(&["a.md"]);
    for name in ["same", "other"] {
        std::fs::create_dir(dir.path().join(name)).unwrap();
    }
    let other = super::test_support::OnAnotherVolume::at(&dir.path().join("other"), "other");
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
    drop(other);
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

const RULED: &str = "First.\n\n---\n\nSecond.\n";
const SHORT: &str = "\nSecond.\n";

/// A note as a build that read past `closing` left it: the file holds the whole text, and the item and the binding only what is below the rule.
fn read_short(closing: &str) -> (super::test_support::ScannedDir, Folder, String) {
    let (dir, folder) =
        super::test_support::answered_notes_in(serde_json::json!({ "query": {} }), &["a.md"]);
    folder.pull().unwrap();
    folder.scan().unwrap();
    let item_id = shortened(dir.path(), &folder, closing);
    (dir, folder, item_id)
}

fn shortened(dir: &Path, folder: &Folder, closing: &str) -> String {
    let item_id = landed(folder, "a.md");
    let shown = read(dir, "a.md").unwrap();
    let (front, _) = shown.rsplit_once("---\n").unwrap();
    let text = format!("{front}{closing}\n{RULED}");
    std::fs::write(dir.join("a.md"), &text).unwrap();
    {
        let conn = folder.core.conn().unwrap();
        conn.execute(
            "UPDATE items SET properties = json_set(properties, '$.body', ?2) WHERE id = ?1",
            [&item_id, SHORT],
        )
        .unwrap();
        let bound = state::bound_at(&conn, "a.md").unwrap().unwrap();
        let hash = state::hash(text.as_bytes());
        let mut bases = Bases::fresh();
        bases.add_written(
            Generation {
                bytes: Some(hash.clone()),
                read_back: true,
                ..Generation::written(1, bases::print_at(&conn, &item_id, 1).unwrap(), Some(1))
            },
            Since::Nothing,
        );
        state::bind(
            &conn,
            &state::Bound {
                content_hash: hash.clone(),
                written_hash: Some(hash),
                presentation: bound
                    .presentation
                    .clone()
                    .map(|shown| shown.with_body(SHORT)),
                bases,
                ..bound
            },
        )
        .unwrap();
        // Only a file a quick scan passes over is met first by the pull.
        let metadata = std::fs::metadata(dir.join("a.md")).unwrap();
        state::set_stats(
            &conn,
            &[("a.md".into(), stat_metadata(&metadata).unwrap())],
            false,
        )
        .unwrap();
    }
    item_id
}

fn tagged_elsewhere(folder: &Folder, item_id: &str) {
    folder
        .core
        .conn()
        .unwrap()
        .execute_batch(&format!(
            "INSERT INTO tags (item_id, tag, position) VALUES ('{item_id}', 'phone', 0);
             UPDATE items SET version = version + 1 WHERE id = '{item_id}';"
        ))
        .unwrap();
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum First {
    Stayed,
    Moved,
    Absent,
    Locked,
}

fn run_first(dir: &Path, folder: &Folder, first: First, pushed: bool) -> &'static str {
    use std::os::unix::fs::PermissionsExt;
    let file = dir.join("a.md");
    let aside = dir.join(STATE_DIR).join("a.md");
    let mode = |mode| {
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    match first {
        First::Stayed => {}
        First::Moved => {
            std::fs::create_dir(dir.join("sub")).unwrap();
            std::fs::rename(&file, dir.join("sub/a.md")).unwrap();
        }
        First::Absent => std::fs::rename(&file, &aside).unwrap(),
        First::Locked => mode(0o000),
    }
    if pushed {
        folder.scan().unwrap();
    }
    folder.pull().unwrap();
    match first {
        First::Absent => std::fs::rename(&aside, &file).unwrap(),
        First::Locked => mode(0o644),
        First::Stayed | First::Moved => {}
    }
    match first {
        First::Moved => "sub/a.md",
        _ => "a.md",
    }
}

const EVERY_FIRST: [First; 4] = [First::Stayed, First::Moved, First::Absent, First::Locked];

#[test]
fn a_pull_sends_the_text_of_a_note_an_earlier_build_read_short_before_it_writes_over_it() {
    for (closing, readable) in [("--- ", true), ("...", false)] {
        for (first, pushed) in EVERY_FIRST
            .map(|first| [(first, false), (first, true)])
            .concat()
        {
            let case = format!("{closing:?}, {first:?}, pushed first: {pushed}");
            let (dir, folder, item_id) = read_short(closing);
            let path = run_first(dir.path(), &folder, first, pushed);
            folder.scan().unwrap();
            tagged_elsewhere(&folder, &item_id);
            for _ in 0..2 {
                folder.pull().unwrap();
                folder.scan().unwrap();
            }
            let text = read(dir.path(), path).unwrap();
            assert!(
                text.ends_with(&format!("\n{closing}\n{RULED}")),
                "{case}: {text}"
            );
            assert_eq!(text.contains("phone"), readable, "{case}: {text}");
            let body = if readable { RULED } else { SHORT };
            assert_eq!(body_of(&folder, path), body, "{case}");
            let held = state::bound_at(&folder.core.conn().unwrap(), path)
                .unwrap()
                .unwrap()
                .held;
            assert_eq!(held.is_none(), readable, "{case}: {held:?}");
        }
    }
}

#[test]
fn a_pull_keeps_a_departed_note_an_earlier_build_read_short_and_makes_nothing_of_it() {
    for purged in [false, true] {
        for (first, pushed) in EVERY_FIRST
            .map(|first| [(first, false), (first, true)])
            .concat()
        {
            let case = format!("purged: {purged}, {first:?}, pushed first: {pushed}");
            let (dir, folder, item_id) = read_short("--- ");
            let whole = read(dir.path(), "a.md").unwrap();
            let leave = || match purged {
                true => {
                    crate::store::purge_item(&folder.core.conn().unwrap(), &item_id).unwrap();
                }
                false => set_item_state(&folder, &item_id, "trashed"),
            };
            // A file moved once its item left goes as a new item, whatever it holds.
            if first != First::Moved {
                leave();
            }
            let path = run_first(dir.path(), &folder, first, pushed);
            if first == First::Moved {
                folder.scan().unwrap();
                leave();
            }
            for _ in 0..2 {
                folder.scan().unwrap();
                let pulled = folder.pull().unwrap();
                assert_eq!((pulled.removed, pulled.kept), (0, 1), "{case}: {pulled:?}");
            }
            assert_eq!(read(dir.path(), path).as_ref(), Some(&whole), "{case}");
            assert_eq!(
                super::test_support::queued_kinds(&folder, WriteKind::UpdateItem),
                0,
                "{case}"
            );
            assert_eq!(
                super::test_support::queued_kinds(&folder, WriteKind::CreateItem),
                0,
                "{case}"
            );
        }
    }
}

/// So a sent edit stays in the queue, where a test counts it.
fn takes_no_edit(server: &crate::scripted::Scripted, item_id: &str) {
    server.on(
        &format!("/items/{item_id}"),
        vec![crate::scripted::json(503, "{}")],
    );
}

#[test]
fn a_note_a_pull_marked_makes_no_new_item_once_its_item_leaves() {
    let any = serde_json::json!({ "query": {} });
    let active = serde_json::json!({ "query": { "state": ["active"] } });
    // An archived item is still there to take the text; one binned or purged is not.
    for (settings, away, sent) in [
        (&any, "trashed", 0),
        (&any, "purged", 0),
        (&active, "archived", 1),
    ] {
        for by in ["push", "pull and push", "watch"] {
            let case = format!("{away}, then a {by}");
            let (dir, folder, server, mut passes) =
                super::test_support::watched_notes_in(settings.clone(), &["a.md"]);
            let item_id = shortened(dir.path(), &folder, "--- ");
            takes_no_edit(&server, &item_id);
            let whole = read(dir.path(), "a.md").unwrap();
            tagged_elsewhere(&folder, &item_id);
            assert_eq!(folder.pull().unwrap().unwritten, 1, "{case}");
            let marked = state::bound_at(&folder.core.conn().unwrap(), "a.md")
                .unwrap()
                .unwrap();
            assert!(marked.untaken(), "{case}: the witness, {marked:?}");

            match away {
                "purged" => {
                    crate::store::purge_item(&folder.core.conn().unwrap(), &item_id).unwrap();
                }
                state => set_item_state(&folder, &item_id, state),
            }
            if by == "pull and push" {
                assert_eq!(folder.pull().unwrap().kept, 1, "{case}");
            }
            for _ in 0..2 {
                if by == "watch" {
                    passes.run(&folder, false).unwrap();
                } else {
                    folder.scan().unwrap();
                    let pulled = folder.pull().unwrap();
                    assert_eq!((pulled.removed, pulled.kept), (0, 1), "{case}: {pulled:?}");
                }
            }
            assert_eq!(read(dir.path(), "a.md").as_ref(), Some(&whole), "{case}");
            for (kind, expected) in [(WriteKind::CreateItem, 0), (WriteKind::UpdateItem, sent)] {
                let queued = super::test_support::queued_kinds(&folder, kind);
                assert_eq!(queued, expected, "{case}: {kind:?}");
            }
            if by == "watch" && sent == 0 {
                let ran = (0..30).filter(|_| passes.tick(&folder).unwrap()).count();
                assert_eq!(ran, 0, "{case}: a watch with nothing to send ran passes");
            }
        }
    }
}

#[test]
fn a_watch_sends_a_note_its_pull_marked_at_the_next_tick() {
    let (dir, folder, server, mut passes) = super::test_support::watched_notes(&["a.md"]);
    let item_id = shortened(dir.path(), &folder, "--- ");
    takes_no_edit(&server, &item_id);
    tagged_elsewhere(&folder, &item_id);
    let sent = || super::test_support::queued_kinds(&folder, WriteKind::UpdateItem);
    passes.run(&folder, false).unwrap();
    assert_eq!(sent(), 0, "the witness: the pass only marked the file");
    assert!(passes.tick(&folder).unwrap(), "the watch rested");
    assert_eq!(sent(), 1);
    assert_eq!(body_of(&folder, "a.md"), RULED);
}

#[test]
fn a_note_an_earlier_build_could_not_read_is_sent_once_this_one_reads_it() {
    let (_dir, folder, _) = read_short("--- ");
    {
        let conn = folder.core.conn().unwrap();
        let bound = state::bound_at(&conn, "a.md").unwrap().unwrap();
        let held = Some(Hold::Unreadable("a line is no property".into()));
        state::bind(&conn, &state::Bound { held, ..bound }).unwrap();
    }
    assert_eq!(folder.scan().unwrap().updated, 1);
    assert_eq!(body_of(&folder, "a.md"), RULED);
    let bound = state::bound_at(&folder.core.conn().unwrap(), "a.md").unwrap();
    assert_eq!(bound.unwrap().held, None);
}

#[test]
fn a_departed_file_marked_as_holding_a_save_the_server_did_not_take_is_kept() {
    for (untaken, expected) in [(false, (1, 0)), (true, (0, 1))] {
        let (_dir, folder, item_id, _) = rewritten_over(serde_json::json!({ "query": {} }), None);
        if untaken {
            state::untake(&folder.core.conn().unwrap(), &item_id).unwrap();
        }
        set_item_state(&folder, &item_id, "trashed");
        let pulled = folder.pull().unwrap();
        assert_eq!((pulled.removed, pulled.kept), expected, "{pulled:?}");
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Left {
    Waiting,
    SetAside,
    Refused,
    RefusedAndSettled,
}

/// The kind of write a change queues, the line typed for it, where `B` is the other note's ID, and what the file shows of it.
type Typed = (WriteKind, &'static str, &'static str);

const TYPED: [Typed; 4] = [
    (WriteKind::UpdateItem, "place: only here\n", "only here"),
    (WriteKind::AddTag, "tags:\n  - mine\n", "mine"),
    (WriteKind::TransitionItem, "state: archived\n", "archived"),
    (WriteKind::CreateEdge, "about: \"[[B]]\"\n", "about:"),
];

/// A note changed here and tagged elsewhere before the change was sent, so its file holds both and is the folder's own bytes. Gives the change's queued write.
fn rewritten_over(
    settings: Value,
    typed: Option<Typed>,
) -> (super::test_support::ScannedDir, Folder, String, String) {
    let (dir, folder) = super::test_support::answered_notes_in(settings, &["a.md", "b.md"]);
    crate::store::replace_catalog(
        &folder.core.conn().unwrap(),
        &marfa_rules::builtin::catalog().unwrap(),
    )
    .unwrap();
    let item_id = landed(&folder, "a.md");
    folder.pull().unwrap();
    folder.scan().unwrap();
    let mut write = String::new();
    if let Some((kind, line, _)) = typed {
        let line = line.replace('B', &landed(&folder, "b.md"));
        let text = read(dir.path(), "a.md")
            .unwrap()
            .replacen("---\n", &format!("---\n{line}"), 1);
        std::fs::write(dir.path().join("a.md"), text).unwrap();
        folder.scan().unwrap();
        write = folder
            .core
            .conn()
            .unwrap()
            .query_row(
                "SELECT id FROM queue WHERE kind = ?1",
                [kind.as_str()],
                |row| row.get(0),
            )
            .unwrap();
    }
    changed_elsewhere(&folder, &item_id, "from the phone\n");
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
        folder.settle_answers().unwrap();
    }
}

#[test]
fn a_departed_file_that_holds_a_change_the_server_never_took_stays_until_it_is_discarded() {
    let any = serde_json::json!({ "query": {} });
    let active = serde_json::json!({ "query": { "state": ["active"] } });
    let lefts = [
        Left::Waiting,
        Left::SetAside,
        Left::Refused,
        Left::RefusedAndSettled,
    ];
    for (settings, away) in [(any, "trashed"), (active, "archived")] {
        // The witness: with no change, the file goes.
        let (dir, folder, item_id, _) = rewritten_over(settings.clone(), None);
        set_item_state(&folder, &item_id, away);
        let pulled = folder.pull().unwrap();
        assert_eq!((pulled.removed, pulled.kept), (1, 0), "{pulled:?}");
        assert!(read(dir.path(), "a.md").is_none());

        for (typed, left) in TYPED
            .iter()
            .flat_map(|typed| lefts.map(|left| (*typed, left)))
        {
            if typed.0 == WriteKind::TransitionItem && away == "archived" {
                continue;
            }
            let case = format!("{away}, {typed:?}, {left:?}");
            let (dir, folder, item_id, write) = rewritten_over(settings.clone(), Some(typed));
            left_as(&folder, &write, left);
            // Away, back and away again.
            let states = match typed.0 {
                // A state set elsewhere takes the place of the one typed here.
                WriteKind::TransitionItem => vec![away],
                _ => vec![away, "active", away],
            };
            for state in states {
                set_item_state(&folder, &item_id, state);
                let pulled = folder.pull().unwrap();
                let kept = usize::from(state == away);
                assert_eq!(
                    (pulled.removed, pulled.kept),
                    (0, kept),
                    "{case}: {pulled:?}"
                );
                assert!(
                    read(dir.path(), "a.md").unwrap().contains(typed.2),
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
                    assert!(folder.core.discard(&write).unwrap(), "{case}");
                }
            }
            let pulled = folder.pull().unwrap();
            assert_eq!((pulled.removed, pulled.kept), (1, 0), "{case}: {pulled:?}");
        }
    }
}

#[test]
fn a_pull_over_waiting_writes_takes_only_an_edit_of_the_note_as_its_files_base() {
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Queue {
        Move,
        Edit,
    }
    for order in [
        &[Queue::Move][..],
        &[Queue::Move, Queue::Edit],
        &[Queue::Edit, Queue::Move],
    ] {
        let (dir, folder) =
            super::test_support::answered_notes_in(serde_json::json!({ "query": {} }), &["a.md"]);
        let item_id = super::test_support::id_at(&folder, "a.md");
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        let mut edit = None;
        for write in order {
            match write {
                Queue::Move => {
                    std::fs::rename(dir.path().join("a.md"), dir.path().join("sub/a.md")).unwrap();
                    assert_eq!(folder.scan().unwrap().renamed, 1);
                }
                Queue::Edit => {
                    let properties = serde_json::from_str(r#"{"place":"here"}"#).unwrap();
                    let asked = crate::model::Edit {
                        properties,
                        base_version: Some(1),
                        ..Default::default()
                    };
                    edit = Some(folder.core.update_item(&item_id, &asked).unwrap().id);
                }
            }
        }
        changed_elsewhere(&folder, &item_id, "theirs\n");

        let pulled = folder.pull().unwrap();
        assert!(
            read(dir.path(), "sub/a.md").unwrap().contains("theirs"),
            "{order:?}: {pulled:?}"
        );
        let bound = state::bound_at(&folder.core.conn().unwrap(), "sub/a.md")
            .unwrap()
            .unwrap();
        assert_eq!(
            bound.bases.sent_writes(),
            Vec::from_iter(edit),
            "{order:?}: {:?}",
            bound.bases
        );
    }
}

// The server took the create of `a.md`, its answer was lost, and another client changed the note.
fn created_and_changed_elsewhere() -> (super::test_support::ScannedDir, Folder, String) {
    let (dir, folder) = settled_notes(&["a.md"]);
    let item_id = super::test_support::id_at(&folder, "a.md");
    {
        let conn = folder.core.conn().unwrap();
        for (key, value) in [
            (crate::store::META_EVENT_CURSOR, "10"),
            (crate::reach::FENCE, crate::scripted::FENCE),
            (crate::store::META_INSTANCE_ID, crate::scripted::INSTANCE),
            (
                crate::store::META_SLICE_TYPES,
                r#"["core.note","core.file"]"#,
            ),
            (crate::store::META_SLICE_TIER, "library"),
        ] {
            crate::store::meta_set(&conn, key, value).unwrap();
        }
        let mut item = crate::store::item_by_id(&conn, &item_id).unwrap().unwrap();
        item.version = 2;
        item.properties.insert("body".into(), "theirs\n".into());
        let catalog = crate::catalog::load(&conn).unwrap();
        assert!(crate::store::take_server_item(&conn, &item.as_wire(), None, &catalog).unwrap());
    }
    (dir, folder, item_id)
}

// Saves `a.md` with `from` changed to `to`. Gives the base and the properties of each edit queued.
fn saved(dir: &Path, folder: &Folder, (from, to): (&str, &str)) -> Vec<(i64, Value)> {
    let shown = read(dir, "a.md").unwrap();
    assert!(!shown.contains("theirs"), "{shown}");
    std::fs::write(dir.join("a.md"), shown.replacen(from, to, 1)).unwrap();
    assert_eq!(folder.scan().unwrap().updated, 1);
    let queue = folder.core.queue().unwrap().into_iter();
    queue
        .filter(|write| write.kind == WriteKind::UpdateItem)
        .map(|write| {
            (
                write.base_version.unwrap(),
                write.body["properties"].clone(),
            )
        })
        .collect()
}

#[test]
fn a_save_over_a_create_with_no_answer_goes_on_a_version_the_file_showed() {
    for pulled in [true, false] {
        for (change, sent) in [
            (
                ("\nbody\n", "\nmine\n"),
                (0, serde_json::json!({ "body": "mine\n" })),
            ),
            (
                ("title: a.md", "title: Mine"),
                (2, serde_json::json!({ "title": "Mine" })),
            ),
        ] {
            let (dir, folder, _) = created_and_changed_elsewhere();
            if pulled {
                folder.pull().unwrap();
            }
            let edits = saved(dir.path(), &folder, change);
            assert_eq!(edits, [sent], "{change:?}, pulled: {pulled}");
        }
    }
}

#[test]
fn a_save_after_the_server_refused_a_create_it_had_taken_goes_on_the_version_it_made() {
    let (dir, folder, item_id) = created_and_changed_elsewhere();
    folder.pull().unwrap();
    let refused = "UPDATE queue SET verdict = 'refused', reason = 'validation_error'
                    WHERE item_id = ?1 AND kind = 'create_item'";
    let conn = folder.core.conn().unwrap();
    assert_eq!(conn.execute(refused, [&item_id]).unwrap(), 1);
    drop(conn);
    folder.settle_answers().unwrap();
    let edits = saved(dir.path(), &folder, ("\nbody\n", "\nmine\n"));
    assert_eq!(edits, [(1, serde_json::json!({ "body": "mine\n" }))]);
}
