use super::test_support::{
    QUICK, changed_elsewhere, deletes_queued, folder_with, kept, landed, past_the_grace,
    peers_walked, read,
};
#[cfg(debug_assertions)]
use super::test_support::{
    SHELF, ScannedDir, bound_paths, folder_beside_shelves, queued_edge_writes, queued_kinds,
    set_item_state, state_held, transitions_queued, trashed_elsewhere,
};
use super::*;

#[test]
fn a_file_kept_for_the_folder_it_moved_to_is_looked_for_there_by_a_quick_pass_only_each_minute() {
    let (_, _registry) = registry::tests::own_registry();
    let query = serde_json::json!({ "query": {} });
    let (from, a) = folder_with("01a00000-0000-7000-8000-0000000000b1", query.clone(), None);
    let (to, b) = folder_with("01a00000-0000-7000-8000-0000000000b2", query, None);
    b.scan().unwrap();
    std::fs::write(from.path().join("photo.bin"), [7, 7, 7]).unwrap();
    assert_eq!(a.scan().unwrap().created, 1);
    landed(&a, "photo.bin");
    std::fs::rename(from.path().join("photo.bin"), to.path().join("photo.bin")).unwrap();
    assert_eq!(a.scan().unwrap().missing, 1);
    past_the_grace(&a, "photo.bin");
    peers_walked();

    // The witness: deciding walks the other folder, even in a quick pass.
    let decided = a.scan_watching(false, QUICK).unwrap();
    assert_eq!(peers_walked(), 1);
    assert_eq!(decided.moved_away, 0, "{decided:?}");
    assert_eq!(kept(&a, "photo.bin"), Some(state::Kept::Arriving));

    let quick = a.scan_watching(false, QUICK).unwrap();
    assert_eq!(
        peers_walked(),
        0,
        "a quick pass walked the other folder for a file the last sweep kept"
    );
    assert!(quick.unsure.is_empty(), "{quick:?}");
    let pulled = a.pull().unwrap();
    assert_eq!(
        peers_walked(),
        0,
        "a pull walked the other folder for a missing file"
    );
    assert_eq!(pulled.elsewhere, 1, "{pulled:?}");
    assert!(!from.path().join("photo.bin").exists());

    a.age_kept_look(KEPT_LOOK);
    a.scan_watching(false, QUICK).unwrap();
    assert_eq!(
        peers_walked(),
        1,
        "a quick pass a minute after the last look did not look again"
    );
    assert_eq!(kept(&a, "photo.bin"), Some(state::Kept::Arriving));

    a.scan().unwrap();
    assert_eq!(peers_walked(), 1, "a full pass did not look again");
    assert_eq!(kept(&a, "photo.bin"), Some(state::Kept::Arriving));
}

#[test]
fn a_pull_writes_a_file_for_a_pinned_item_the_server_did_not_list() {
    use crate::store::{self, meta_set};
    let (dir, folder) = folder_with(
        "01a00000-0000-7000-8000-0000000000c2",
        serde_json::json!({ "query": {} }),
        None,
    );
    {
        let conn = folder.core.conn().unwrap();
        meta_set(&conn, store::META_EVENT_CURSOR, "10").unwrap();
        meta_set(&conn, crate::reach::FENCE, crate::scripted::FENCE).unwrap();
        meta_set(&conn, store::META_INSTANCE_ID, crate::scripted::INSTANCE).unwrap();
        meta_set(&conn, store::META_SLICE_TYPES, "[\"core.note\"]").unwrap();
        meta_set(&conn, store::META_SLICE_TIER, "library").unwrap();
        let catalog = crate::catalog::load(&conn).unwrap();
        for (id, title, listed) in [
            ("01a00000-0000-7000-8000-0000000027b1", "Shown", true),
            ("01a00000-0000-7000-8000-0000000027b2", "Hidden", false),
        ] {
            let row = store::testing::note(id, title, "words", "2026-01-01T00:00:00Z");
            if !listed {
                store::pin(&conn, id).unwrap();
            }
            crate::reach::set_listed(&conn, id, listed).unwrap();
            store::put_server_item(&conn, &row, None, &catalog).unwrap();
        }
    }
    let pulled = folder.pull().unwrap();
    assert!(
        dir.path().join("Shown.md").is_file() && dir.path().join("Hidden.md").is_file(),
        "{pulled:?}"
    );
}

#[test]
fn a_pull_writes_back_no_missing_file_the_sweep_holds_as_unsure() {
    let (registry, _registry) = registry::tests::own_registry();
    let (dir, folder) = folder_with(
        "01a00000-0000-7000-8000-0000000000c1",
        serde_json::json!({ "query": {} }),
        None,
    );
    let names = ["restored.txt", "held.txt", "graced.txt"];
    for name in names {
        std::fs::write(dir.path().join(name), format!("{name} words\n")).unwrap();
    }
    assert_eq!(folder.scan().unwrap().created, 3);
    let [restored, held_id, graced] = names.map(|name| landed(&folder, name));

    // The witness: a missing file no other folder holds is written back with its item's change.
    std::fs::remove_file(dir.path().join("restored.txt")).unwrap();
    assert_eq!(folder.scan().unwrap().missing, 1);
    changed_elsewhere(&folder, &restored, "changed elsewhere");
    let pulled = folder.pull().unwrap();
    assert!(dir.path().join("restored.txt").exists(), "{pulled:?}");
    assert_eq!(pulled.revived, 1, "{pulled:?}");

    for name in ["held.txt", "graced.txt"] {
        std::fs::remove_file(dir.path().join(name)).unwrap();
    }
    assert_eq!(folder.scan().unwrap().missing, 2);
    past_the_grace(&folder, "held.txt");
    std::fs::write(registry.path(), "not a registry").unwrap();
    let held = folder.scan().unwrap();
    assert_eq!(
        held.unsure
            .iter()
            .map(|file| file.path.as_str())
            .collect::<Vec<_>>(),
        ["held.txt"],
        "{held:?}"
    );
    assert!(matches!(
        kept(&folder, "held.txt"),
        Some(state::Kept::Unsure(_))
    ));
    let quick = folder.scan_watching(false, QUICK).unwrap();
    assert_eq!(
        quick.unsure, held.unsure,
        "a quick pass forgot why it holds"
    );
    for id in [&held_id, &graced] {
        changed_elsewhere(&folder, id, "changed elsewhere");
    }

    let pulled = folder.pull().unwrap();
    for name in ["held.txt", "graced.txt"] {
        assert!(
            !dir.path().join(name).exists(),
            "{name}, whose move cannot be told, was written back: {pulled:?}"
        );
    }
    assert_eq!(pulled.revived, 0, "{pulled:?}");
    assert_eq!(pulled.elsewhere, 0, "{pulled:?}");
}

#[cfg(debug_assertions)]
fn sweep_while_changed(
    folder_id: &str,
    change: impl Fn(&Folder, &str) + Sync,
) -> (tempfile::TempDir, Folder, String, ScanReport) {
    let (dir, folder) = folder_with(folder_id, serde_json::json!({ "query": {} }), None);
    std::fs::write(dir.path().join("note.md"), "the person's words\n").unwrap();
    assert_eq!(folder.scan().unwrap().created, 1);
    let id = landed(&folder, "note.md");
    folder.pull().unwrap();
    std::fs::remove_file(dir.path().join("note.md")).unwrap();
    assert_eq!(folder.scan().unwrap().missing, 1);
    past_the_grace(&folder, "note.md");

    let point = &format!("folder-sweep-decided:{id}");
    crate::fault::arm(point);
    let swept = std::thread::scope(|scope| {
        let following = scope.spawn(|| {
            let waited = std::time::Instant::now();
            while crate::fault::waiting(point) == 0 {
                if waited.elapsed() > Duration::from_secs(10) {
                    crate::fault::release(point);
                    panic!("the sweep never decided");
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            change(&folder, &id);
            crate::fault::release(point);
        });
        let swept = folder.scan();
        following.join().unwrap();
        swept
    })
    .unwrap();
    (dir, folder, id, swept)
}

#[cfg(debug_assertions)]
#[test]
fn a_sweep_queues_no_delete_of_an_item_changed_elsewhere_while_it_decides() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder, _, swept) =
        sweep_while_changed("01a00000-0000-7000-8000-0000000000c2", |folder, id| {
            changed_elsewhere(folder, id, "changed elsewhere")
        });
    assert_eq!(
        deletes_queued(&folder),
        Vec::<Option<i64>>::new(),
        "a delete was queued over a change the sweep never saw: {swept:?}"
    );
    assert!(swept.trashed.is_empty(), "{swept:?}");
    let pulled = folder.pull().unwrap();
    assert_eq!(pulled.revived, 1, "{pulled:?}");
    assert!(
        std::fs::read_to_string(dir.path().join("note.md"))
            .unwrap()
            .contains("changed elsewhere")
    );
}

#[cfg(debug_assertions)]
fn unarchive_while_changed(
    folder_id: &str,
    change: impl Fn(&Folder, &str) + Sync,
) -> (tempfile::TempDir, Folder, String, ScanReport) {
    let (dir, folder) = folder_with(folder_id, serde_json::json!({ "query": {} }), None);
    let path = dir.path().join("note.md");
    std::fs::write(&path, "---\nstate: archived\n---\nthe person's words\n").unwrap();
    assert_eq!(folder.scan().unwrap().created, 1);
    let id = landed(&folder, "note.md");
    folder
        .core
        .conn()
        .unwrap()
        .execute("DELETE FROM queue", [])
        .unwrap();
    folder.pull().unwrap();
    assert_eq!(state_held(&folder, &id), ItemState::Archived);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("state: archived\n"), "{text}");
    std::fs::write(&path, text.replace("state: archived\n", "state: active\n")).unwrap();

    let point = &format!("folder-state-decided:{id}");
    let scanned = scan_while_held(&folder, point, || change(&folder, &id)).unwrap();
    (dir, folder, id, scanned)
}

#[cfg(debug_assertions)]
pub(super) fn scan_while_held(
    folder: &Folder,
    point: &str,
    change: impl Fn() + Sync,
) -> Result<ScanReport> {
    crate::fault::arm(point);
    std::thread::scope(|scope| {
        let following = scope.spawn(|| {
            let waited = std::time::Instant::now();
            while crate::fault::waiting(point) == 0 {
                if waited.elapsed() > Duration::from_secs(10) {
                    crate::fault::release(point);
                    panic!("the scan never decided the state");
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            change();
            crate::fault::release(point);
        });
        let scanned = folder.scan();
        following.join().unwrap();
        scanned
    })
}

#[cfg(debug_assertions)]
#[test]
fn a_scan_queues_no_unarchive_of_an_item_trashed_elsewhere_while_it_decides() {
    let (_, _registry) = registry::tests::own_registry();
    let (_dir, folder, id, _) =
        unarchive_while_changed("01a00000-0000-7000-8000-00000000e7a1", |_, _| {});
    assert_eq!(
        transitions_queued(&folder, &id),
        [serde_json::json!({ "state": "active", "from": "archived" })]
    );

    let (_dir, folder, id, scanned) =
        unarchive_while_changed("01a00000-0000-7000-8000-00000000e7a2", trashed_elsewhere);
    assert_eq!(
        transitions_queued(&folder, &id),
        Vec::<Value>::new(),
        "an unarchive was queued over a trash the scan never saw: {scanned:?}"
    );
    assert_eq!(state_held(&folder, &id), ItemState::Trashed);
    assert!(
        scanned.flagged.iter().any(|file| file.path == "note.md"
            && file.flag == "refused"
            && file.reason.contains("state_conflict")),
        "{scanned:?}"
    );
    folder.scan().unwrap();
    assert_eq!(transitions_queued(&folder, &id), Vec::<Value>::new());
    assert_eq!(state_held(&folder, &id), ItemState::Trashed);
}

#[cfg(debug_assertions)]
fn assert_refused_state(folder: &Folder, path: &str, id: &str) {
    assert_eq!(bound_paths(folder), [(path.into(), id.into())]);
    let status = folder.status().unwrap();
    assert!(
        status.files.iter().any(|file| file.path == path
            && file.flag == Some("refused")
            && file
                .reason
                .as_deref()
                .is_some_and(|reason| reason.contains("state_conflict"))),
        "{status:?}"
    );
}

#[cfg(debug_assertions)]
#[test]
fn a_refused_state_change_follows_a_rename_and_edit_until_the_file_is_removed() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder, id, _) =
        unarchive_while_changed("01a00000-0000-7000-8000-00000000e7c3", trashed_elsewhere);
    assert_refused_state(&folder, "note.md", &id);
    let path = dir.path().join("renamed.md");
    std::fs::rename(dir.path().join("note.md"), &path).unwrap();
    let original = std::fs::read_to_string(&path).unwrap();
    for text in [
        original.clone(),
        original.replace("state: active", "state: archived"),
    ] {
        if std::fs::read_to_string(&path).unwrap() != text {
            std::fs::write(&path, &text).unwrap();
        }
        assert_eq!(folder.scan().unwrap().created, 0);
        folder.pull().unwrap();
        assert_refused_state(&folder, "renamed.md", &id);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        assert!(folder.core.queue().unwrap().is_empty());
    }
    std::fs::remove_file(path).unwrap();
    folder.scan().unwrap();
    folder.pull().unwrap();
    assert!(
        folder
            .status()
            .unwrap()
            .files
            .iter()
            .all(|f| f.flag != Some("refused"))
    );
    assert_eq!(state_held(&folder, &id), ItemState::Trashed);
}

#[cfg(debug_assertions)]
fn initial_archive_race(change: impl Fn(&Folder, &str) + Sync) -> (ScannedDir, Folder, String) {
    let (dir, folder) = folder_beside_shelves(serde_json::json!({
        "query": { "types": ["core.note"] },
        "defaults": { "edges": { "in-collection": [SHELF] } }
    }));
    let path = dir.path().join("new.md");
    let text = format!("---\nstate: archived\nchild-of: \"[[{SHELF}]]\"\n---\nmy words\n");
    std::fs::write(&path, &text).unwrap();
    let created_id = || {
        folder
            .core
            .conn()
            .unwrap()
            .query_row(
                "SELECT item_id FROM queue WHERE kind = 'create_item'",
                [],
                |row| row.get::<_, String>(0),
            )
            .unwrap()
    };
    let first = scan_while_held(&folder, "folder-initial-archive:new.md", || {
        change(&folder, &created_id());
    })
    .unwrap();
    let id = created_id();
    assert_eq!(first.created, 1);
    assert_refused_state(&folder, "new.md", &id);
    assert!(transitions_queued(&folder, &id).is_empty());
    assert_eq!(std::fs::read_to_string(path).unwrap(), text);
    (dir, folder, id)
}

#[cfg(debug_assertions)]
fn assert_initial_edges(folder: &Folder, id: &str) {
    let mut expected = [
        ("create", SHELF.into(), "parent-of".into(), id.into()),
        ("create", id.into(), "in-collection".into(), SHELF.into()),
    ];
    expected.sort();
    assert_eq!(queued_edge_writes(folder), expected);
    let placed = folder.placement(id).unwrap().unwrap();
    assert_eq!(placed.properties["path"], "new.md");
    assert!(
        placed.properties["form"]["keys"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["key"] == "child-of")
    );
    assert_eq!(queued_kinds(folder, WriteKind::CreateEdge), 3);
    assert_eq!(queued_kinds(folder, WriteKind::CreateItem), 1);
}

#[cfg(debug_assertions)]
#[test]
fn a_concurrent_archive_preserves_the_edges_of_a_new_file() {
    let (_dir, folder, id) = initial_archive_race(|folder, id| {
        set_item_state(folder, id, "archived");
    });
    assert_initial_edges(&folder, &id);
    assert_eq!(folder.scan().unwrap().created, 0);
    assert_initial_edges(&folder, &id);
}

#[cfg(debug_assertions)]
#[test]
fn a_refused_initial_archive_binds_the_new_file_on_its_first_scan() {
    let (dir, folder, id) = initial_archive_race(trashed_elsewhere);
    let path = dir.path().join("new.md");
    let text = std::fs::read_to_string(&path).unwrap();
    let refused = state::bound_at(&folder.core.conn().unwrap(), "new.md")
        .unwrap()
        .unwrap()
        .writes;
    assert!(refused.placement_refused());
    assert_eq!(
        refused
            .refused
            .iter()
            .filter(|entry| entry.reason.contains("item_not_found"))
            .count(),
        3
    );
    assert_eq!(queued_kinds(&folder, WriteKind::CreateEdge), 0);
    assert_eq!(folder.scan().unwrap().created, 0);
    assert_eq!(landed(&folder, "new.md"), id);
    folder.pull().unwrap();
    assert_refused_state(&folder, "new.md", &id);
    assert_eq!(std::fs::read_to_string(path).unwrap(), text);
    assert!(transitions_queued(&folder, &id).is_empty());
    assert_eq!(queued_kinds(&folder, WriteKind::CreateEdge), 0);
    assert_eq!(queued_kinds(&folder, WriteKind::CreateItem), 1);
    folder.core.restore_item(&id).unwrap();
    assert_eq!(folder.scan().unwrap().created, 0);
    assert_initial_edges(&folder, &id);
    assert_eq!(folder.scan().unwrap().created, 0);
    assert_initial_edges(&folder, &id);
}

#[cfg(debug_assertions)]
#[test]
fn a_sweep_queues_no_delete_of_an_item_whose_tag_changes_while_it_decides() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder, id, swept) =
        sweep_while_changed("01a00000-0000-7000-8000-0000000000c4", |folder, id| {
            folder
                .core
                .conn()
                .unwrap()
                .execute(
                    "INSERT INTO tags (item_id, tag, position) VALUES (?1, 'added-elsewhere', 0)",
                    [id],
                )
                .unwrap();
        });
    assert_eq!(
        deletes_queued(&folder),
        Vec::<Option<i64>>::new(),
        "a delete was queued over a tag the sweep never saw: {swept:?}"
    );
    assert!(swept.trashed.is_empty(), "{swept:?}");
    assert_eq!(folder.core.get(&id).unwrap().unwrap().version, 1);
    let pulled = folder.pull().unwrap();
    assert_eq!(pulled.revived, 1, "{pulled:?}");
    assert!(
        std::fs::read_to_string(dir.path().join("note.md"))
            .unwrap()
            .contains("added-elsewhere")
    );
}

#[cfg(debug_assertions)]
#[test]
fn a_sweep_queues_no_delete_of_an_item_whose_edge_changes_while_it_decides() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder, _, swept) =
        sweep_while_changed("01a00000-0000-7000-8000-0000000000c6", |folder, id| {
            let other = folder
                .core
                .create_item(&crate::model::Draft {
                    r#type: "core.note".into(),
                    properties: serde_json::json!({ "title": "Elsewhere" })
                        .as_object()
                        .unwrap()
                        .clone(),
                    ..Default::default()
                })
                .unwrap()
                .item_id
                .unwrap();
            folder
                .core
                .create_edge(&crate::model::EdgeDraft {
                    from_id: id.to_string(),
                    to_id: other,
                    edge_type: "about".into(),
                    properties: Default::default(),
                    id: None,
                })
                .unwrap();
        });
    assert_eq!(
        deletes_queued(&folder),
        Vec::<Option<i64>>::new(),
        "a delete was queued over an edge the sweep never saw: {swept:?}"
    );
    assert!(swept.trashed.is_empty(), "{swept:?}");
    let pulled = folder.pull().unwrap();
    assert_eq!(pulled.revived, 1, "{pulled:?}");
    assert!(
        std::fs::read_to_string(dir.path().join("note.md"))
            .unwrap()
            .contains("Elsewhere")
    );
}

#[cfg(debug_assertions)]
#[test]
fn a_sweep_keeps_the_item_of_a_file_put_back_before_its_turn() {
    for (n, (held, restored)) in [("a.md", "b.md"), ("a.md", "a.md")].into_iter().enumerate() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_with(
            &format!("01a00000-0000-7000-8000-0000000000e{n}"),
            serde_json::json!({ "query": {} }),
            None,
        );
        for name in ["a.md", "b.md"] {
            std::fs::write(dir.path().join(name), format!("{name} words\n")).unwrap();
        }
        assert_eq!(folder.scan().unwrap().created, 2);
        let [a, b] = ["a.md", "b.md"].map(|name| landed(&folder, name));
        folder.pull().unwrap();
        for name in ["a.md", "b.md"] {
            std::fs::remove_file(dir.path().join(name)).unwrap();
        }
        assert_eq!(folder.scan().unwrap().missing, 2);
        for name in ["a.md", "b.md"] {
            past_the_grace(&folder, name);
        }
        let point = &format!(
            "folder-sweep-decided:{}",
            if held == "a.md" { &a } else { &b }
        );
        crate::fault::arm(point);
        let swept = std::thread::scope(|scope| {
            let putting_back = scope.spawn(|| {
                let waited = std::time::Instant::now();
                while crate::fault::waiting(point) == 0 {
                    if waited.elapsed() > Duration::from_secs(10) {
                        crate::fault::release(point);
                        panic!("the sweep never decided");
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                std::fs::write(dir.path().join(restored), "put back\n").unwrap();
                crate::fault::release(point);
            });
            let swept = folder.scan();
            putting_back.join().unwrap();
            swept
        })
        .unwrap();
        let [kept_id, gone_id] = if restored == "a.md" {
            [&a, &b]
        } else {
            [&b, &a]
        };
        let deleted: Vec<_> = folder
            .core
            .queue()
            .unwrap()
            .into_iter()
            .filter(|write| write.kind == crate::model::WriteKind::DeleteItem)
            .filter_map(|write| write.item_id)
            .collect();
        // The witness is the file still missing, whose item goes.
        assert_eq!(
            &deleted,
            std::slice::from_ref(gone_id),
            "{restored}: {swept:?}"
        );
        assert_eq!(swept.trashed.len(), 1, "{restored}: {swept:?}");
        assert_ne!(
            folder.core.get(kept_id).unwrap().unwrap().state,
            ItemState::Trashed,
            "{restored}: the item of a file put back was trashed"
        );
        let conn = folder.core.conn().unwrap();
        let bound = |path: &str| state::bound_at(&conn, path).unwrap().is_some();
        assert!(bound(restored), "{restored}: its binding was dropped");
        assert!(!bound(if restored == "a.md" { "b.md" } else { "a.md" }));
        drop(conn);
        let again = folder.scan().unwrap();
        assert!(again.trashed.is_empty(), "{restored}: {again:?}");
        assert_eq!(
            std::fs::read_to_string(dir.path().join(restored)).unwrap(),
            "put back\n"
        );
        assert!(
            !state::journaled(&folder.core.conn().unwrap())
                .unwrap()
                .iter()
                .any(|row| row.path == restored),
            "{restored}: still journaled after a scan saw the file"
        );
    }
}

#[cfg(debug_assertions)]
#[test]
fn a_file_put_back_and_then_moved_over_by_another_leaves_no_delete_of_its_item() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = folder_with(
        "01a00000-0000-7000-8000-0000000000e8",
        serde_json::json!({ "query": {} }),
        None,
    );
    for name in ["a.md", "b.md"] {
        std::fs::write(dir.path().join(name), format!("{name} words\n")).unwrap();
    }
    assert_eq!(folder.scan().unwrap().created, 2);
    let [a, b] = ["a.md", "b.md"].map(|name| landed(&folder, name));
    folder.pull().unwrap();
    let written = ["a.md", "b.md"].map(|name| std::fs::read(dir.path().join(name)).unwrap());
    for name in ["a.md", "b.md"] {
        std::fs::remove_file(dir.path().join(name)).unwrap();
    }
    assert_eq!(folder.scan().unwrap().missing, 2);
    for name in ["a.md", "b.md"] {
        past_the_grace(&folder, name);
    }
    let point = &format!("folder-sweep-decided:{a}");
    crate::fault::arm(point);
    let swept = std::thread::scope(|scope| {
        let putting_back = scope.spawn(|| {
            let waited = std::time::Instant::now();
            while crate::fault::waiting(point) == 0 {
                if waited.elapsed() > Duration::from_secs(10) {
                    crate::fault::release(point);
                    panic!("the sweep never decided");
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            for (name, bytes) in ["a.md", "b.md"].into_iter().zip(&written) {
                std::fs::write(dir.path().join(name), bytes).unwrap();
            }
            crate::fault::release(point);
        });
        let swept = folder.scan();
        putting_back.join().unwrap();
        swept
    })
    .unwrap();
    assert!(swept.trashed.is_empty(), "{swept:?}");
    std::fs::rename(dir.path().join("a.md"), dir.path().join("c.md")).unwrap();
    std::fs::rename(dir.path().join("b.md"), dir.path().join("a.md")).unwrap();
    let again = folder.scan().unwrap();
    assert!(again.trashed.is_empty(), "{again:?}");
    folder.scan().unwrap();
    for id in [&a, &b] {
        assert_ne!(
            folder.core.get(id).unwrap().unwrap().state,
            ItemState::Trashed,
            "the item of a file in place was trashed"
        );
    }
    assert_eq!(
        deletes_queued(&folder),
        Vec::<Option<i64>>::new(),
        "a delete was queued for a file in place: {again:?}"
    );
    assert!(
        state::journaled(&folder.core.conn().unwrap())
            .unwrap()
            .is_empty()
    );
}

fn not_a_file_at(dir: &Path, name: &str, kind: usize) {
    let at = dir.join(name);
    let outside = dir.join(STATE_DIR).join("elsewhere");
    match kind {
        0 => std::fs::create_dir(&at).unwrap(),
        1 => {
            std::fs::create_dir(&outside).unwrap();
            std::os::unix::fs::symlink(&outside, &at).unwrap();
        }
        _ => {
            std::fs::write(&outside, "elsewhere\n").unwrap();
            std::os::unix::fs::symlink(&outside, &at).unwrap();
        }
    }
}

#[test]
fn a_sweep_trashes_the_item_of_a_file_replaced_by_what_is_no_file() {
    for kind in 0..3 {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_with(
            &format!("01a00000-0000-7000-8000-0000000000f{kind}"),
            serde_json::json!({ "query": {} }),
            None,
        );
        std::fs::write(dir.path().join("a.md"), "a words\n").unwrap();
        assert_eq!(folder.scan().unwrap().created, 1);
        let a = landed(&folder, "a.md");
        folder.pull().unwrap();
        std::fs::remove_file(dir.path().join("a.md")).unwrap();
        assert_eq!(folder.scan().unwrap().missing, 1);
        past_the_grace(&folder, "a.md");
        not_a_file_at(dir.path(), "a.md", kind);
        let swept = folder.scan().unwrap();
        assert_eq!(swept.trashed, ["a.md"], "{kind}: {swept:?}");
        assert_eq!(
            deletes_queued(&folder).len(),
            1,
            "{kind}: no delete was queued: {swept:?}"
        );
        let conn = folder.core.conn().unwrap();
        assert!(
            state::bound_at(&conn, "a.md").unwrap().is_none(),
            "{kind}: {a} is still bound"
        );
        assert!(state::journaled(&conn).unwrap().is_empty());
    }
}

#[test]
fn a_confirmed_removal_trashes_the_item_of_a_file_replaced_by_what_is_no_file() {
    for kind in 0..3 {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_with(
            &format!("01a00000-0000-7000-8000-0000000000f{}", kind + 4),
            serde_json::json!({
                "query": {},
                "removal_threshold": { "files": 0, "fraction": 0.0 }
            }),
            None,
        );
        std::fs::write(dir.path().join("a.md"), "a words\n").unwrap();
        assert_eq!(folder.scan().unwrap().created, 1);
        landed(&folder, "a.md");
        folder.pull().unwrap();
        std::fs::remove_file(dir.path().join("a.md")).unwrap();
        assert_eq!(folder.scan().unwrap().missing, 1);
        past_the_grace(&folder, "a.md");
        let held = folder.scan().unwrap();
        assert_eq!(held.paused, 1, "{kind}: {held:?}");
        not_a_file_at(dir.path(), "a.md", kind);
        let confirmed = folder.confirm().unwrap();
        assert_eq!(confirmed.deleted, 1, "{kind}: {confirmed:?}");
        assert_eq!(deletes_queued(&folder).len(), 1, "{kind}");
        assert!(
            state::bound_at(&folder.core.conn().unwrap(), "a.md")
                .unwrap()
                .is_none()
        );
    }
}

#[cfg(debug_assertions)]
#[test]
fn a_sweep_queues_the_delete_of_an_item_nothing_changed_while_it_decides() {
    let (_, _registry) = registry::tests::own_registry();
    // The witness: the same hold with nothing changed in it sends the delete.
    let (_, folder, id, swept) =
        sweep_while_changed("01a00000-0000-7000-8000-0000000000c5", |_, _| {});
    assert_eq!(deletes_queued(&folder), [Some(1)], "{swept:?}");
    assert_eq!(swept.trashed, ["note.md"], "{swept:?} {id}");
}

#[test]
fn a_sweep_with_no_server_trashes_a_file_item_whose_bytes_it_no_longer_holds() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = folder_with(
        "01a00000-0000-7000-8000-0000000000c3",
        serde_json::json!({ "query": {} }),
        None,
    );
    for name in ["kept.bin", "changed.bin"] {
        std::fs::write(dir.path().join(name), name.as_bytes()).unwrap();
    }
    assert_eq!(folder.scan().unwrap().created, 2);
    let [unchanged, changed] = ["kept.bin", "changed.bin"].map(|name| landed(&folder, name));
    folder
        .core
        .conn()
        .unwrap()
        .execute(
            "DELETE FROM queue WHERE kind = ?1",
            [crate::model::WriteKind::UploadBlob.as_str()],
        )
        .unwrap();
    let catalog = crate::catalog::load(&folder.core.conn().unwrap()).unwrap();
    for id in [&unchanged, &changed] {
        let item = folder.core.get(id).unwrap().unwrap();
        let blob = bytes_of(&item, &catalog).unwrap();
        folder.core.let_go_blob(blob);
        assert!(folder.core.blob_file(blob).is_err(), "{blob} is still held");
    }
    for name in ["kept.bin", "changed.bin"] {
        std::fs::remove_file(dir.path().join(name)).unwrap();
    }
    assert_eq!(folder.scan().unwrap().missing, 2);
    // The witness: bytes changed elsewhere bring the file back.
    folder
        .core
        .conn()
        .unwrap()
        .execute(
            "UPDATE items SET version = version + 1,
                   properties = json_set(properties, '$.blob_ref', ?2)
                 WHERE id = ?1",
            [&changed, &crate::blob::name_of(b"theirs")],
        )
        .unwrap();
    for name in ["kept.bin", "changed.bin"] {
        past_the_grace(&folder, name);
    }
    let swept = folder.scan().unwrap();
    assert_eq!(swept.trashed, ["kept.bin"], "{swept:?}");
    let deleted: Vec<_> = folder
        .core
        .queue()
        .unwrap()
        .into_iter()
        .filter(|write| write.kind == crate::model::WriteKind::DeleteItem)
        .filter_map(|write| write.item_id)
        .collect();
    assert_eq!(deleted, [unchanged]);
    assert_eq!(kept(&folder, "changed.bin"), None);
    assert!(
        state::bound_at(&folder.core.conn().unwrap(), "changed.bin")
            .unwrap()
            .is_some()
    );
}

#[test]
fn a_sweep_trashes_every_linked_file_deleted_together_in_either_order() {
    for (n, (target, host)) in [("a.md", "b.md"), ("b.md", "a.md")].into_iter().enumerate() {
        let (_, _registry) = registry::tests::own_registry();
        let (dir, folder) = folder_with(
            &format!("01a00000-0000-7000-8000-0000000000d{n}"),
            serde_json::json!({ "query": {} }),
            None,
        );
        for name in [target, host] {
            std::fs::write(dir.path().join(name), format!("{name} words\n")).unwrap();
        }
        assert_eq!(folder.scan().unwrap().created, 2);
        let [to_id, host_id] = [target, host].map(|name| landed(&folder, name));
        folder
            .core
            .create_edge(&crate::model::EdgeDraft {
                from_id: host_id.clone(),
                to_id: to_id.clone(),
                edge_type: "about".into(),
                properties: Default::default(),
                id: None,
            })
            .unwrap();
        folder
            .core
            .conn()
            .unwrap()
            .execute(
                "DELETE FROM queue WHERE kind = ?1",
                [crate::model::WriteKind::CreateEdge.as_str()],
            )
            .unwrap();
        folder.pull().unwrap();
        assert!(
            read(dir.path(), host).unwrap().contains("about:"),
            "{target}: the host's file does not show the link"
        );

        for name in [target, host] {
            std::fs::remove_file(dir.path().join(name)).unwrap();
        }
        assert_eq!(folder.scan().unwrap().missing, 2);
        for name in [target, host] {
            past_the_grace(&folder, name);
        }
        let swept = folder.scan().unwrap();
        let mut deleted: Vec<_> = folder
            .core
            .queue()
            .unwrap()
            .into_iter()
            .filter(|write| write.kind == crate::model::WriteKind::DeleteItem)
            .filter_map(|write| write.item_id)
            .collect();
        deleted.sort();
        let mut both = vec![to_id.clone(), host_id.clone()];
        both.sort();
        assert_eq!(deleted, both, "{target}: {swept:?}");
        assert_eq!(swept.deleted, 2, "{target}: {swept:?}");
        let pulled = folder.pull().unwrap();
        assert_eq!(pulled.revived, 0, "{target}: {pulled:?}");
        for name in [target, host] {
            assert!(
                !dir.path().join(name).exists(),
                "{target}: {name}, which the person deleted, came back"
            );
        }
    }
}
