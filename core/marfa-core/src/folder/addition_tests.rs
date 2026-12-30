use super::test_support::{
    SHELF, drop_notes, folder_beside_shelves, folder_with, landed, write_note,
};
use super::*;

fn creates_queued(folder: &Folder) -> usize {
    folder
        .core
        .queue()
        .unwrap()
        .into_iter()
        .filter(|write| write.kind == crate::model::WriteKind::CreateItem)
        .count()
}

fn folder_past_its_first_scan(id: &str, threshold: Value) -> (tempfile::TempDir, Folder) {
    let (dir, folder) = folder_with(
        id,
        serde_json::json!({ "query": {}, "addition_threshold": threshold }),
        None,
    );
    drop_notes(dir.path(), &["first.md"]);
    assert_eq!(folder.scan().unwrap().created, 1);
    (dir, folder)
}

#[test]
fn a_drop_of_new_files_past_the_threshold_is_held_and_confirm_sends_it() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = folder_past_its_first_scan(
        "01a00000-0000-7000-8000-00000000a001",
        serde_json::json!({ "files": 2, "fraction": 0.0 }),
    );
    let before = creates_queued(&folder);
    landed(&folder, "first.md");
    folder.pull().unwrap();
    drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
    let held = folder.scan().unwrap();
    assert_eq!((held.created, held.paused_additions), (0, 3), "{held:?}");
    assert_eq!(creates_queued(&folder), before, "a held file was sent");
    assert!(dir.path().join("a.md").is_file(), "a held file stays");
    let status = folder.status().unwrap();
    assert_eq!(status.paused.additions, 3);
    let flagged: Vec<_> = status
        .files
        .iter()
        .filter(|file| file.flag == Some("addition"))
        .map(|file| (file.path.as_str(), file.status))
        .collect();
    assert_eq!(
        flagged,
        [("a.md", "held"), ("b.md", "held"), ("c.md", "held")]
    );
    let again = folder.scan().unwrap();
    assert_eq!((again.created, again.paused_additions), (0, 3));

    let confirmed = folder.confirm(ConfirmKind::Every, None).unwrap();
    assert_eq!(confirmed.added, 3, "{confirmed:?}");
    assert_eq!(creates_queued(&folder), before + 3);
    assert_eq!(folder.status().unwrap().paused.additions, 0);
    assert!(
        state::paused_additions(&folder.core.conn().unwrap())
            .unwrap()
            .is_empty()
    );
    assert_eq!(folder.scan().unwrap().paused_additions, 0);
}

fn set_folder_setting(folder: &Folder, setting: &str, value: &str) {
    folder
        .core
        .conn()
        .unwrap()
        .execute(
            &format!(
                "UPDATE items SET properties = json_set(properties, '$.{setting}', ?1) WHERE id = ?2"
            ),
            [value, folder.folder.as_str()],
        )
        .unwrap();
}

#[test]
fn a_folder_that_holds_new_files_outside_its_query_keeps_them_unsent_and_unwritten() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = folder_with(
        "01a00000-0000-7000-8000-00000000b001",
        serde_json::json!({ "query": { "state": ["active"] }, "outside_query": "hold" }),
        None,
    );
    write_note(dir.path(), "in.md", "");
    write_note(dir.path(), "out.md", "state: archived\n");
    let before = std::fs::read(dir.path().join("out.md")).unwrap();
    let scanned = folder.scan().unwrap();
    assert_eq!(
        (scanned.created, scanned.held_outside),
        (1, 1),
        "{scanned:?}"
    );
    assert_eq!(creates_queued(&folder), 1, "the held file was sent");
    assert_eq!(std::fs::read(dir.path().join("out.md")).unwrap(), before);
    assert_eq!(folder.scan().unwrap().held_outside, 1);

    landed(&folder, "in.md");
    let status = folder.status().unwrap();
    assert_eq!(status.paused.outside_query, 1);
    assert_eq!(status.paused.additions, 0);
    let held: Vec<_> = status
        .files
        .iter()
        .filter(|file| file.flag == Some("outside_query"))
        .map(|file| (file.path.as_str(), file.status, file.item_id.clone()))
        .collect();
    assert_eq!(held, [("out.md", "held", None)]);
    let listed = folder.unmatched_files().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(
        (listed[0].path.as_str(), listed[0].item_id.is_none()),
        ("out.md", true)
    );
    assert!(listed[0].held.is_some() && listed[0].kept.is_none());
    let removed = folder.remove_unmatched(&["out.md".into()]).unwrap();
    assert!(removed.removed.is_empty(), "{removed:?}");
    assert!(dir.path().join("out.md").is_file());

    write_note(dir.path(), "out.md", "state: active\n");
    let edited = folder.scan().unwrap();
    assert_eq!((edited.created, edited.held_outside), (1, 0), "{edited:?}");
    assert!(folder.unmatched_files().unwrap().is_empty());
    assert_eq!(folder.status().unwrap().paused.outside_query, 0);
}

#[test]
fn a_folder_sends_a_new_file_outside_its_query_unless_it_holds_it() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = folder_with(
        "01a00000-0000-7000-8000-00000000b002",
        serde_json::json!({ "query": { "state": ["active"] } }),
        None,
    );
    write_note(dir.path(), "out.md", "state: archived\n");
    let sent = folder.scan().unwrap();
    assert_eq!((sent.created, sent.held_outside), (1, 0), "{sent:?}");

    let (dir, folder) = folder_with(
        "01a00000-0000-7000-8000-00000000b003",
        serde_json::json!({ "query": { "state": ["active"] }, "outside_query": "hold" }),
        None,
    );
    write_note(dir.path(), "out.md", "state: archived\n");
    assert_eq!(folder.scan().unwrap().held_outside, 1);
    set_folder_setting(&folder, "outside_query", "send");
    let released = folder.scan().unwrap();
    assert_eq!(
        (released.created, released.held_outside),
        (1, 0),
        "{released:?}"
    );
    assert!(
        state::held_outside(&folder.core.conn().unwrap())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_new_file_is_judged_by_type_tier_and_filter_as_well_as_state() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = folder_with(
        "01a00000-0000-7000-8000-00000000b004",
        serde_json::json!({
            "query": { "types": ["core.note"], "filter": "properties.title neq \"out.md\"" },
            "outside_query": "hold",
        }),
        None,
    );
    write_note(dir.path(), "in.md", "");
    write_note(dir.path(), "out.md", "");
    write_note(dir.path(), "feed.md", "tier: feed\n");
    write_note(dir.path(), "bookmark.md", "type: core.bookmark\n");
    let scanned = folder.scan().unwrap();
    assert_eq!(
        (scanned.created, scanned.held_outside),
        (1, 3),
        "{scanned:?}"
    );
    assert_eq!(
        state::held_outside(&folder.core.conn().unwrap()).unwrap(),
        ["bookmark.md", "feed.md", "out.md"]
    );
}

#[cfg(debug_assertions)]
#[test]
fn a_new_file_the_dry_run_cannot_judge_is_neither_sent_nor_reported_held() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = folder_with(
        "01a00000-0000-7000-8000-00000000b010",
        serde_json::json!({ "query": { "state": ["active"] }, "outside_query": "hold" }),
        None,
    );
    write_note(dir.path(), "in.md", "");
    write_note(dir.path(), "out.md", "state: archived\n");
    {
        let _failing = crate::fault::fail_on_this_thread("folder-outside-dry-run");
        let scanned = folder.scan().unwrap();
        assert_eq!(
            (scanned.created, scanned.held_outside),
            (0, 0),
            "{scanned:?}"
        );
        assert_eq!(creates_queued(&folder), 0, "a file was sent unjudged");
        assert!(
            state::held_outside(&folder.core.conn().unwrap())
                .unwrap()
                .is_empty()
        );
        assert!(
            state::bound_at(&folder.core.conn().unwrap(), "in.md")
                .unwrap()
                .is_none()
        );
    }
    let scanned = folder.scan().unwrap();
    assert_eq!(
        (scanned.created, scanned.held_outside),
        (1, 1),
        "{scanned:?}"
    );
}

#[test]
fn a_new_file_is_judged_beneath_with_the_folders_default_edges() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = folder_beside_shelves(serde_json::json!({
        "query": { "beneath": SHELF },
        "outside_query": "hold",
        "defaults": { "edges": { "parent-of": [SHELF] } },
    }));
    write_note(dir.path(), "in.md", "");
    let sent = folder.scan().unwrap();
    assert_eq!((sent.created, sent.held_outside), (1, 0), "{sent:?}");

    let (dir, folder) = folder_beside_shelves(serde_json::json!({
        "query": { "beneath": SHELF },
        "outside_query": "hold",
    }));
    write_note(dir.path(), "out.md", "");
    let held = folder.scan().unwrap();
    assert_eq!((held.created, held.held_outside), (0, 1), "{held:?}");
}

#[test]
fn a_new_document_is_judged_beneath_with_the_edge_lines_it_writes() {
    let (_, _registry) = registry::tests::own_registry();
    let settings = || {
        serde_json::json!({
            "query": { "beneath": SHELF },
            "outside_query": "hold",
        })
    };
    let other = "01a00000-0000-7000-8000-0000000000b3";
    for (mode, line, created, held) in [
        ("send", format!("child-of: \"[[{SHELF}]]\"\n"), 1, 0),
        ("hold", format!("child-of: \"[[{SHELF}]]\"\n"), 1, 0),
        ("hold", format!("child-of: \"[[{other}]]\"\n"), 0, 1),
        (
            "hold",
            "child-of: \"[[nothing here by this name]]\"\n".into(),
            0,
            1,
        ),
        ("hold", String::new(), 0, 1),
    ] {
        let mut settings = settings();
        settings["outside_query"] = mode.into();
        let (dir, folder) = folder_beside_shelves(settings);
        crate::store::upsert_item(
            &folder.core.conn().unwrap(),
            &crate::store::testing::wire_item(
                other,
                "core.collection",
                "active",
                "2026-01-01T00:00:00Z",
                serde_json::json!({ "title": other }),
            ),
            None,
            &Default::default(),
        )
        .unwrap();
        write_note(dir.path(), "own.md", &line);
        let scanned = folder.scan().unwrap();
        assert_eq!(
            (scanned.created, scanned.held_outside),
            (created, held),
            "{mode} {line:?}: {scanned:?}"
        );
    }
}

#[test]
fn a_new_file_is_judged_by_the_properties_its_bytes_give_it() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = folder_with(
        "01a00000-0000-7000-8000-00000000b011",
        serde_json::json!({
            "query": { "filter": "properties.mime_type eq \"image/png\"" },
            "outside_query": "hold",
        }),
        None,
    );
    std::fs::write(dir.path().join("a.png"), [0x89_u8, 0x50, 0x4e, 0x47]).unwrap();
    std::fs::write(dir.path().join("b.jpg"), [0xff_u8, 0xd8, 0xff]).unwrap();
    let scanned = folder.scan().unwrap();
    assert_eq!(
        (scanned.created, scanned.held_outside),
        (1, 1),
        "{scanned:?}"
    );
    assert_eq!(
        state::held_outside(&folder.core.conn().unwrap()).unwrap(),
        ["b.jpg"]
    );
}

#[test]
fn files_held_outside_the_query_do_not_count_toward_the_addition_threshold() {
    let (_, _registry) = registry::tests::own_registry();
    for (id, mode, held, paused) in [
        ("01a00000-0000-7000-8000-00000000b005", "hold", 3, 0),
        ("01a00000-0000-7000-8000-00000000b006", "send", 0, 4),
    ] {
        let (dir, folder) = folder_with(
            id,
            serde_json::json!({
                "query": { "state": ["active"] },
                "outside_query": mode,
                "addition_threshold": { "files": 1, "fraction": 0.0 },
            }),
            None,
        );
        write_note(dir.path(), "first.md", "");
        assert_eq!(folder.scan().unwrap().created, 1);
        for name in ["a.md", "b.md", "c.md"] {
            write_note(dir.path(), name, "state: archived\n");
        }
        write_note(dir.path(), "d.md", "");
        let scanned = folder.scan().unwrap();
        assert_eq!(
            (scanned.held_outside, scanned.paused_additions),
            (held, paused),
            "{mode}: {scanned:?}"
        );
        assert_eq!(scanned.created, usize::from(mode == "hold"), "{mode}");
    }
}

#[test]
fn a_drop_at_the_threshold_is_sent_and_one_past_it_is_held() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = folder_past_its_first_scan(
        "01a00000-0000-7000-8000-00000000a002",
        serde_json::json!({ "files": 3, "fraction": 0.0 }),
    );
    drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
    let sent = folder.scan().unwrap();
    assert_eq!((sent.created, sent.paused_additions), (3, 0), "{sent:?}");
    let (dir, folder) = folder_past_its_first_scan(
        "01a00000-0000-7000-8000-00000000a003",
        serde_json::json!({ "files": 3, "fraction": 0.0 }),
    );
    drop_notes(dir.path(), &["a.md", "b.md", "c.md", "d.md"]);
    let held = folder.scan().unwrap();
    assert_eq!((held.created, held.paused_additions), (0, 4), "{held:?}");
}

#[test]
fn a_hold_clears_by_itself_when_the_files_are_deleted_or_the_threshold_is_met() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = folder_past_its_first_scan(
        "01a00000-0000-7000-8000-00000000a004",
        serde_json::json!({ "files": 2, "fraction": 0.0 }),
    );
    drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
    assert_eq!(folder.scan().unwrap().paused_additions, 3);
    std::fs::remove_file(dir.path().join("c.md")).unwrap();
    let cleared = folder.scan().unwrap();
    assert_eq!(
        (cleared.created, cleared.paused_additions),
        (2, 0),
        "{cleared:?}"
    );
    assert!(
        state::paused_additions(&folder.core.conn().unwrap())
            .unwrap()
            .is_empty()
    );
}

fn minutes_pass(folder: &Folder, minutes: i64) {
    let conn = folder.core.conn().unwrap();
    let aged: Vec<(i64, usize)> = state::additions_sent(&conn)
        .unwrap()
        .into_iter()
        .map(|(minute, count)| (minute - minutes, count))
        .collect();
    state::set_additions_sent(&conn, &aged).unwrap();
}

#[test]
fn a_drop_that_arrives_across_scans_is_held_once_the_window_passes_the_threshold() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = folder_past_its_first_scan(
        "01a00000-0000-7000-8000-00000000a005",
        serde_json::json!({ "files": 4, "fraction": 0.0 }),
    );
    drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
    assert_eq!(folder.scan().unwrap().created, 3);
    minutes_pass(&folder, 2);
    drop_notes(dir.path(), &["d.md", "e.md"]);
    let held = folder.scan().unwrap();
    assert_eq!((held.created, held.paused_additions), (0, 2), "{held:?}");
    let digest = state::record_digest(&folder.core.conn().unwrap()).unwrap();
    folder.scan().unwrap();
    assert_eq!(
        state::record_digest(&folder.core.conn().unwrap()).unwrap(),
        digest
    );
}

#[test]
fn a_pause_outlasts_the_window_and_waits_for_the_person() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = folder_past_its_first_scan(
        "01a00000-0000-7000-8000-00000000a010",
        serde_json::json!({ "files": 4, "fraction": 0.0 }),
    );
    landed(&folder, "first.md");
    folder.pull().unwrap();
    drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
    assert_eq!(folder.scan().unwrap().created, 3);
    minutes_pass(&folder, 2);
    drop_notes(dir.path(), &["d.md", "e.md"]);
    assert_eq!(folder.scan().unwrap().paused_additions, 2);
    minutes_pass(&folder, 20);
    let later = folder.scan().unwrap();
    assert_eq!((later.created, later.paused_additions), (0, 2), "{later:?}");
    let confirmed = folder.confirm(ConfirmKind::Every, None).unwrap();
    assert_eq!(confirmed.added, 2, "{confirmed:?}");
    assert_eq!(folder.scan().unwrap().paused_additions, 0);
}

#[test]
fn a_file_that_arrives_during_a_pause_is_held_with_it() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = folder_past_its_first_scan(
        "01a00000-0000-7000-8000-00000000a011",
        serde_json::json!({ "files": 4, "fraction": 0.0 }),
    );
    drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
    assert_eq!(folder.scan().unwrap().created, 3);
    minutes_pass(&folder, 2);
    drop_notes(dir.path(), &["d.md", "e.md"]);
    assert_eq!(folder.scan().unwrap().paused_additions, 2);
    minutes_pass(&folder, 20);
    drop_notes(dir.path(), &["f.md"]);
    let joined = folder.scan().unwrap();
    assert_eq!(
        (joined.created, joined.paused_additions),
        (0, 3),
        "{joined:?}"
    );
}

#[test]
fn a_new_file_saved_as_the_paused_files_are_deleted_is_not_held() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = folder_past_its_first_scan(
        "01a00000-0000-7000-8000-00000000a021",
        serde_json::json!({ "files": 4, "fraction": 0.0 }),
    );
    drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
    assert_eq!(folder.scan().unwrap().created, 3);
    minutes_pass(&folder, 2);
    drop_notes(dir.path(), &["d.md", "e.md"]);
    assert_eq!(folder.scan().unwrap().paused_additions, 2);
    minutes_pass(&folder, 20);
    for name in ["d.md", "e.md"] {
        std::fs::remove_file(dir.path().join(name)).unwrap();
    }
    drop_notes(dir.path(), &["f.md"]);
    let sent = folder.scan().unwrap();
    assert_eq!((sent.created, sent.paused_additions), (1, 0), "{sent:?}");
    let conn = folder.core.conn().unwrap();
    assert!(state::paused_additions(&conn).unwrap().is_empty());
    assert_eq!(state::paused_base(&conn).unwrap(), 0);
}

#[test]
fn a_window_ignores_minutes_after_the_clock_went_back() {
    let mut sent = vec![(105, 7), (1_105, 4)];
    assert_eq!(state::within_window(&mut sent, 110 * 60_000), 7);
    assert_eq!(sent, [(105, 7)]);
}

#[test]
fn deleting_every_paused_file_clears_the_pause() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = folder_past_its_first_scan(
        "01a00000-0000-7000-8000-00000000a012",
        serde_json::json!({ "files": 4, "fraction": 0.0 }),
    );
    drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
    assert_eq!(folder.scan().unwrap().created, 3);
    minutes_pass(&folder, 2);
    drop_notes(dir.path(), &["d.md", "e.md"]);
    assert_eq!(folder.scan().unwrap().paused_additions, 2);
    minutes_pass(&folder, 20);
    for name in ["d.md", "e.md"] {
        std::fs::remove_file(dir.path().join(name)).unwrap();
    }
    let cleared = folder.scan().unwrap();
    assert_eq!((cleared.created, cleared.paused_additions), (0, 0));
    assert!(
        state::paused_additions(&folder.core.conn().unwrap())
            .unwrap()
            .is_empty()
    );
    // The witness: a file now is judged on its own and sent.
    drop_notes(dir.path(), &["g.md"]);
    assert_eq!(folder.scan().unwrap().created, 1);
}

#[test]
fn a_scan_with_no_new_file_between_two_bursts_does_not_end_the_drop() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = folder_past_its_first_scan(
        "01a00000-0000-7000-8000-00000000a00d",
        serde_json::json!({ "files": 4, "fraction": 0.0 }),
    );
    drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
    assert_eq!(folder.scan().unwrap().created, 3);
    std::fs::write(dir.path().join("first.md"), "first, edited\n").unwrap();
    folder.scan().unwrap();
    minutes_pass(&folder, 3);
    folder.scan().unwrap();
    drop_notes(dir.path(), &["d.md", "e.md", "f.md"]);
    let held = folder.scan().unwrap();
    assert_eq!((held.created, held.paused_additions), (0, 3), "{held:?}");
}

#[test]
fn two_small_drops_more_than_ten_minutes_apart_are_not_one() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = folder_past_its_first_scan(
        "01a00000-0000-7000-8000-00000000a006",
        serde_json::json!({ "files": 4, "fraction": 0.0 }),
    );
    drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
    assert_eq!(folder.scan().unwrap().created, 3);
    minutes_pass(&folder, 11);
    drop_notes(dir.path(), &["d.md", "e.md", "f.md"]);
    let sent = folder.scan().unwrap();
    assert_eq!((sent.created, sent.paused_additions), (3, 0), "{sent:?}");
}

#[test]
fn a_note_saved_every_few_minutes_is_never_held() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = folder_past_its_first_scan(
        "01a00000-0000-7000-8000-00000000a00e",
        serde_json::json!({ "files": 3, "fraction": 0.0 }),
    );
    for n in 0..70 {
        drop_notes(dir.path(), &[&format!("note-{n}.md")]);
        let scanned = folder.scan().unwrap();
        assert_eq!(
            (scanned.created, scanned.paused_additions),
            (1, 0),
            "note {n}: {scanned:?}"
        );
        minutes_pass(&folder, 4);
    }
}

#[test]
fn a_window_keeps_only_the_last_ten_minutes_and_a_record_that_is_small() {
    let mut sent = vec![(100, 5), (105, 7), (109, 1)];
    assert_eq!(state::within_window(&mut sent, 111 * 60_000 - 1), 13);
    assert_eq!(state::within_window(&mut sent, 111 * 60_000), 8);
    assert_eq!(sent, [(105, 7), (109, 1)]);
    state::record_sent(&mut sent, 109 * 60_000 + 59_000, 2);
    assert_eq!(sent, [(105, 7), (109, 3)]);
    assert_eq!(state::within_window(&mut sent, 120 * 60_000), 0);
    assert!(sent.is_empty());
}

#[test]
fn a_folder_with_no_bound_files_is_judged_by_the_count_alone() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = folder_with(
        "01a00000-0000-7000-8000-00000000a007",
        serde_json::json!({ "query": {}, "addition_threshold": { "files": 2 } }),
        None,
    );
    state::gate_additions(&folder.core.conn().unwrap()).unwrap();
    drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
    let held = folder.scan().unwrap();
    assert_eq!((held.created, held.paused_additions), (0, 3), "{held:?}");
}

#[test]
fn the_first_scan_takes_what_the_directory_holds_whatever_its_size() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = folder_with(
        "01a00000-0000-7000-8000-00000000a008",
        serde_json::json!({ "query": {}, "addition_threshold": { "files": 1, "fraction": 0.0 } }),
        None,
    );
    drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
    let first = folder.scan().unwrap();
    assert_eq!((first.created, first.paused_additions), (3, 0), "{first:?}");
    // The witness: the next drop of the same size is held.
    drop_notes(dir.path(), &["d.md", "e.md", "f.md"]);
    assert_eq!(folder.scan().unwrap().paused_additions, 3);
}

#[test]
fn a_waiting_first_sync_is_not_counted_by_the_addition_threshold() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = folder_with(
        "01a00000-0000-7000-8000-00000000a009",
        serde_json::json!({ "query": {}, "addition_threshold": { "files": 1, "fraction": 0.0 } }),
        None,
    );
    folder.wait_for_confirmation().unwrap();
    drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
    let planned = folder.scan().unwrap();
    assert_eq!(
        (planned.created, planned.paused_additions),
        (3, 0),
        "{planned:?}"
    );
    assert!(
        !state::additions_gated(&folder.core.conn().unwrap()).unwrap()
            || state::bound_count(&folder.core.conn().unwrap()).unwrap() > 0
    );
}

#[test]
fn edits_and_renames_of_bound_files_still_go_while_new_files_are_held() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = folder_past_its_first_scan(
        "01a00000-0000-7000-8000-00000000a00a",
        serde_json::json!({ "files": 2, "fraction": 0.0 }),
    );
    landed(&folder, "first.md");
    drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
    std::fs::write(dir.path().join("first.md"), "first, edited\n").unwrap();
    let held = folder.scan().unwrap();
    assert_eq!(held.paused_additions, 3);
    assert_eq!(held.updated, 1, "{held:?}");
}

#[test]
fn a_push_told_to_pass_additions_sends_a_large_drop() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = folder_past_its_first_scan(
        "01a00000-0000-7000-8000-00000000a00b",
        serde_json::json!({ "files": 2, "fraction": 0.0 }),
    );
    drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
    let digest = state::record_digest(&folder.core.conn().unwrap()).unwrap();
    folder.allow_additions().unwrap();
    assert_eq!(
        state::record_digest(&folder.core.conn().unwrap()).unwrap(),
        digest,
        "the permission was stored, where a scan that never ran would leave it for a later one"
    );
    let sent = folder.scan().unwrap();
    assert_eq!((sent.created, sent.paused_additions), (3, 0), "{sent:?}");
    drop_notes(dir.path(), &["d.md", "e.md", "f.md"]);
    assert_eq!(folder.scan().unwrap().paused_additions, 3);
}

#[test]
fn a_confirm_reports_the_held_files_it_let_go_of_and_not_those_deleted_since() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = folder_past_its_first_scan(
        "01a00000-0000-7000-8000-00000000a00f",
        serde_json::json!({ "files": 2, "fraction": 0.0 }),
    );
    landed(&folder, "first.md");
    folder.pull().unwrap();
    drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
    assert_eq!(folder.scan().unwrap().paused_additions, 3);
    std::fs::remove_file(dir.path().join("c.md")).unwrap();
    let confirmed = folder.confirm(ConfirmKind::Every, None).unwrap();
    assert_eq!(confirmed.added, 2, "{confirmed:?}");
}

#[test]
fn a_confirmed_drop_does_not_let_through_files_that_arrived_after_the_pause() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = folder_past_its_first_scan(
        "01a00000-0000-7000-8000-00000000a00c",
        serde_json::json!({ "files": 2, "fraction": 0.0 }),
    );
    landed(&folder, "first.md");
    folder.pull().unwrap();
    drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
    assert_eq!(folder.scan().unwrap().paused_additions, 3);
    drop_notes(dir.path(), &["d.md", "e.md", "f.md"]);
    let confirmed = folder.confirm(ConfirmKind::Every, None).unwrap();
    assert_eq!(confirmed.added, 3, "{confirmed:?}");
    assert_eq!(
        state::paused_additions(&folder.core.conn().unwrap()).unwrap(),
        ["d.md", "e.md", "f.md"]
    );
}

#[test]
fn a_new_file_is_paused_while_paused_files_wait_on_their_own() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = folder_past_its_first_scan(
        "01a00000-0000-7000-8000-00000000a031",
        serde_json::json!({ "files": 2, "fraction": 0.0 }),
    );
    drop_notes(dir.path(), &["a.md", "b.md", "c.md"]);
    assert_eq!(folder.scan().unwrap().paused_additions, 3);
    {
        // A narrowed copy with no server cannot read the item a file's id names, so the file waits.
        let conn = folder.core.conn().unwrap();
        crate::store::meta_set(&conn, crate::store::META_SLICE_QUERY, "{}").unwrap();
    }
    for name in ["a.md", "b.md"] {
        std::fs::write(
            dir.path().join(name),
            "---\nmarfa_id: 01a00000-0000-7000-8000-0000000031e1\n---\nwords\n",
        )
        .unwrap();
    }
    drop_notes(dir.path(), &["d.md"]);
    let report = folder.scan().unwrap();
    for name in ["a.md", "b.md"] {
        assert_eq!(
            report
                .flagged
                .iter()
                .filter(|flagged| flagged.path == name && flagged.flag == "waiting")
                .count(),
            1,
            "{name}: {report:?}"
        );
    }
    assert_eq!(
        (report.created, report.paused_additions),
        (0, 2),
        "{report:?}"
    );
    assert_eq!(creates_queued(&folder), 1);
    assert_eq!(
        state::paused_additions(&folder.core.conn().unwrap()).unwrap(),
        ["a.md", "b.md", "c.md", "d.md"]
    );
}

#[test]
fn a_paused_file_that_settles_at_a_watch_pass_stays_paused() {
    let (_, _registry) = registry::tests::own_registry();
    let (dir, folder) = folder_past_its_first_scan(
        "01a00000-0000-7000-8000-00000000a032",
        serde_json::json!({ "files": 2, "fraction": 0.0 }),
    );
    drop_notes(dir.path(), &["a.md", "b.md"]);
    assert_eq!(folder.scan().unwrap().created, 2);
    std::fs::write(dir.path().join("c.bin"), [0x80_u8, 0x81]).unwrap();
    assert_eq!(folder.scan().unwrap().paused_additions, 1);

    std::fs::write(dir.path().join("c.bin"), [0x80_u8, 0x81, 0x83]).unwrap();
    let report = folder
        .scan_watching(true, Duration::from_secs(3600))
        .unwrap();
    assert_eq!(report.settling, ["c.bin"], "{report:?}");
    assert_eq!(
        state::paused_additions(&folder.core.conn().unwrap()).unwrap(),
        ["c.bin"]
    );
    // Past the window, so only the standing pause keeps the file back.
    minutes_pass(&folder, 20);
    let report = folder.scan().unwrap();
    assert_eq!(
        (report.created, report.paused_additions),
        (0, 1),
        "{report:?}"
    );
    assert_eq!(creates_queued(&folder), 3);
}
