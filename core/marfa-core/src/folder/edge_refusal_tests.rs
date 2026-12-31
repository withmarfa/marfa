use super::drain::moved_line;
use super::test_support::{
    BINNED_SHELF, SHELF, ScannedDir, as_pulled, folder_beside_shelves, queued_kinds,
};
use super::*;

#[test]
fn a_move_of_an_edge_whose_stored_properties_cannot_be_read_still_names_its_type() {
    use crate::model::{Draft, EdgeDraft, EdgeEdit};
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(dir.path().join("copy.db"), None).unwrap();
    let note = |title: &str| {
        core.create_item(&Draft {
            r#type: "core.note".into(),
            properties: serde_json::json!({ "title": title, "body": "" })
                .as_object()
                .unwrap()
                .clone(),
            ..Default::default()
        })
        .unwrap()
        .item_id
        .unwrap()
    };
    let (from, to, other) = (note("from"), note("to"), note("other"));
    let edge = core
        .create_edge(&EdgeDraft {
            from_id: from,
            to_id: to.clone(),
            edge_type: "parent-of".into(),
            ..Default::default()
        })
        .unwrap()
        .edge_id
        .unwrap();
    let moved = core
        .update_edge(
            &edge,
            &EdgeEdit {
                from_id: Some(other),
                base_version: Some(0),
                ..EdgeEdit::default()
            },
        )
        .unwrap()
        .unwrap();
    let bound = state::Bound {
        path: "to.md".into(),
        item_id: to,
        identity: None,
        volume: state::Volume::Own,
        content_hash: "hash".into(),
        presentation: None,
        blob: None,
        written_hash: None,
        links: Vec::new(),
        embeds: Vec::new(),
        lines: Vec::new(),
        edit_line: None,
        held: None,
        writes: Default::default(),
        bases: Default::default(),
    };
    let conn = core.conn().unwrap();
    // The witness: the readable edge names its type.
    let line = moved_line(&conn, &moved, &bound).unwrap().unwrap();
    assert_eq!(line.to.edge_type, "parent-of");

    conn.execute(
        "UPDATE edges SET properties = '{\"a\":' WHERE id = ?1",
        [&edge],
    )
    .unwrap();
    let line = moved_line(&conn, &moved, &bound).unwrap().unwrap();
    assert_eq!(line.to.edge_type, "parent-of");
}

pub(super) fn flagged_at<'a>(report: &'a ScanReport, path: &str, flag: &str) -> Vec<&'a str> {
    report
        .flagged
        .iter()
        .filter(|flagged| flagged.path == path && flagged.flag == flag)
        .map(|flagged| flagged.reason.as_str())
        .collect()
}

fn refused_at<'a>(report: &'a ScanReport, path: &str) -> Vec<&'a str> {
    report
        .flagged
        .iter()
        .filter(|flagged| flagged.path == path && flagged.flag == "refused")
        .map(|flagged| flagged.reason.as_str())
        .collect()
}

#[test]
fn a_default_edge_the_copy_refuses_flags_the_file_and_its_item_is_made_once() {
    let (dir, folder) = folder_beside_shelves(serde_json::json!({
        "query": {},
        "defaults": { "edges": { "in-collection": [SHELF, BINNED_SHELF] } }
    }));
    std::fs::write(dir.path().join("a.md"), "a note\n").unwrap();
    std::fs::write(dir.path().join("archive.bin"), [0x80_u8, 0x81, 0x82]).unwrap();

    let report = folder.scan().unwrap();
    assert_eq!(report.created, 2, "{report:?}");
    for path in ["a.md", "archive.bin"] {
        let refused = flagged_at(&report, path, "default_edge_refused");
        assert_eq!(refused.len(), 1, "{path}: {report:?}");
        assert!(refused[0].contains("item_not_found"), "{refused:?}");
        assert!(refused_at(&report, path).is_empty(), "{report:?}");
        let bound = state::bound_at(&folder.core.conn().unwrap(), path)
            .unwrap()
            .unwrap_or_else(|| panic!("{path} is not bound"));
        assert!(folder.core.get(&bound.item_id).unwrap().is_some());
    }
    // The witness: the default the copy takes is queued for each file.
    assert_eq!(queued_kinds(&folder, WriteKind::CreateItem), 2);
    let shelved = folder
        .core
        .queue()
        .unwrap()
        .into_iter()
        .filter(|row| row.kind == WriteKind::CreateEdge && row.to_id.as_deref() == Some(SHELF))
        .count();
    assert_eq!(shelved, 2);

    std::fs::write(dir.path().join("b.md"), "another note\n").unwrap();
    let again = folder.scan().unwrap();
    assert_eq!(again.created, 1, "{again:?}");
    assert_eq!(queued_kinds(&folder, WriteKind::CreateItem), 3);
    assert_eq!(
        flagged_at(&again, "b.md", "default_edge_refused").len(),
        1,
        "{again:?}"
    );
    assert!(
        flagged_at(&again, "a.md", "default_edge_refused").is_empty(),
        "{again:?}"
    );
}

pub(super) const FOLDER_ID: &str = "01a00000-0000-7000-8000-000000000001";

pub(super) fn default_refusals(folder: &Folder, path: &str) -> Vec<state::Refused> {
    state::bound_at(&folder.core.conn().unwrap(), path)
        .unwrap()
        .unwrap_or_else(|| panic!("{path} is not bound"))
        .writes
        .refused
        .into_iter()
        .filter(|refused| matches!(refused.change, state::Change::DefaultEdge { .. }))
        .collect()
}

pub(super) fn status_of_file(folder: &Folder, path: &str) -> status::FileStatus {
    folder
        .status()
        .unwrap()
        .files
        .into_iter()
        .find(|file| file.path == path)
        .unwrap_or_else(|| panic!("no status for {path}"))
}

pub(super) fn put_shelf(folder: &Folder, state: &str) {
    crate::store::upsert_item(
        &folder.core.conn().unwrap(),
        &crate::store::testing::wire_item(
            BINNED_SHELF,
            "core.collection",
            state,
            "2026-01-01T00:00:00Z",
            serde_json::json!({ "title": BINNED_SHELF }),
        ),
        None,
        &Default::default(),
    )
    .unwrap();
}

fn edges_to(folder: &Folder, target: &str) -> usize {
    folder
        .core
        .queue()
        .unwrap()
        .iter()
        .filter(|row| row.kind == WriteKind::CreateEdge && row.to_id.as_deref() == Some(target))
        .count()
}

#[test]
fn a_default_edge_the_copy_refuses_stays_in_status_and_is_made_once_it_can_be() {
    let (dir, folder) = folder_beside_shelves(serde_json::json!({
        "query": {},
        "defaults": { "edges": { "in-collection": [BINNED_SHELF] } }
    }));
    std::fs::write(dir.path().join("a.md"), "a note\n").unwrap();
    std::fs::write(dir.path().join("archive.bin"), [0x80_u8, 0x81, 0x82]).unwrap();
    std::fs::write(
        dir.path().join("own.md"),
        format!("---\nin-collection: \"[[{SHELF}]]\"\n---\nown\n"),
    )
    .unwrap();
    assert_eq!(folder.scan().unwrap().created, 3);

    let before: Vec<Vec<u8>> = ["a.md", "archive.bin"]
        .map(|path| std::fs::read(dir.path().join(path)).unwrap())
        .into();
    for _ in 0..2 {
        for path in ["a.md", "archive.bin"] {
            let refused = default_refusals(&folder, path);
            assert_eq!(refused.len(), 1, "{path}: {refused:?}");
            assert!(
                refused[0].reason.contains("item_not_found")
                    && refused[0].reason.contains("in-collection")
                    && refused[0].reason.contains(BINNED_SHELF)
                    && refused[0].reason.contains(if path == "a.md" {
                        "write that line in the file"
                    } else {
                        "make that edge in an app"
                    }),
                "{refused:?}"
            );
            assert!(
                path == "a.md" || !refused[0].reason.contains("in the file"),
                "a file item has no line to write: {refused:?}"
            );
            let status = status_of_file(&folder, path);
            assert_eq!(
                status.flag,
                Some("default_edge_refused"),
                "{path}: {status:?}"
            );
            assert_eq!(status.reason.as_deref(), Some(refused[0].reason.as_str()));
        }
        // The witness: the file that wrote its own line holds nothing.
        assert!(default_refusals(&folder, "own.md").is_empty());
        assert_eq!(status_of_file(&folder, "own.md").flag, None);
        folder.scan().unwrap();
    }
    assert_eq!(edges_to(&folder, BINNED_SHELF), 0);

    put_shelf(&folder, "active");
    folder.scan().unwrap();
    assert_eq!(edges_to(&folder, BINNED_SHELF), 2);
    for path in ["a.md", "archive.bin"] {
        assert!(default_refusals(&folder, path).is_empty(), "{path}");
        assert_eq!(status_of_file(&folder, path).flag, None, "{path}");
    }
    let after: Vec<Vec<u8>> = ["a.md", "archive.bin"]
        .map(|path| std::fs::read(dir.path().join(path)).unwrap())
        .into();
    assert_eq!(before, after);
    folder.scan().unwrap();
    assert_eq!(edges_to(&folder, BINNED_SHELF), 2);
}

#[test]
fn a_default_edge_refused_by_the_server_is_sent_again_only_after_the_file_changes() {
    let (dir, folder) = folder_beside_shelves(serde_json::json!({
        "query": {},
        "defaults": { "edges": { "in-collection": [SHELF] } }
    }));
    std::fs::write(dir.path().join("a.md"), "a note\n").unwrap();
    folder.scan().unwrap();
    assert_eq!(edges_to(&folder, SHELF), 1);
    let refuse = |folder: &Folder| {
        let rows: Vec<_> = folder
            .core
            .queue()
            .unwrap()
            .into_iter()
            .filter(|row| row.kind == WriteKind::CreateEdge && row.verdict.is_none())
            .collect();
        for row in rows {
            crate::store::record_refusal(
                &folder.core.conn().unwrap(),
                &row,
                "validation_error",
                None,
                false,
            )
            .unwrap();
        }
        folder.settle_answers().unwrap();
    };
    refuse(&folder);
    let held = default_refusals(&folder, "a.md");
    assert_eq!(held.len(), 1, "{held:?}");
    assert!(held[0].reason.contains("validation_error"), "{held:?}");
    assert_eq!(
        status_of_file(&folder, "a.md").flag,
        Some("default_edge_refused")
    );
    let bound = state::bound_at(&folder.core.conn().unwrap(), "a.md")
        .unwrap()
        .unwrap();
    assert!(!bound.holds_refusal());

    for _ in 0..3 {
        folder.scan().unwrap();
    }
    assert_eq!(edges_to(&folder, SHELF), 1);
    assert_eq!(default_refusals(&folder, "a.md").len(), 1);

    std::fs::write(dir.path().join("a.md"), "a note, edited\n").unwrap();
    folder.scan().unwrap();
    assert_eq!(edges_to(&folder, SHELF), 2);
    assert!(default_refusals(&folder, "a.md").is_empty());
    refuse(&folder);
    assert_eq!(default_refusals(&folder, "a.md").len(), 1);
    folder.scan().unwrap();
    folder.scan().unwrap();
    assert_eq!(edges_to(&folder, SHELF), 2);
}

#[test]
fn a_refused_default_edge_is_cleared_by_a_line_in_the_file_or_by_defaults_that_stop_naming_it() {
    let (dir, folder) = folder_beside_shelves(serde_json::json!({
        "query": {},
        "defaults": { "edges": { "in-collection": [BINNED_SHELF] } }
    }));
    for name in ["line.md", "settings.md"] {
        std::fs::write(dir.path().join(name), "a note\n").unwrap();
    }
    folder.scan().unwrap();
    for name in ["line.md", "settings.md"] {
        assert_eq!(default_refusals(&folder, name).len(), 1, "{name}");
    }

    std::fs::write(
        dir.path().join("line.md"),
        format!("---\nin-collection: \"[[{SHELF}]]\"\n---\na note\n"),
    )
    .unwrap();
    folder.scan().unwrap();
    assert!(default_refusals(&folder, "line.md").is_empty());
    assert_eq!(default_refusals(&folder, "settings.md").len(), 1);

    crate::store::upsert_item(
        &folder.core.conn().unwrap(),
        &crate::store::testing::wire_item(
            FOLDER_ID,
            "system.folder",
            "active",
            "2026-01-01T00:00:00Z",
            serde_json::json!({ "query": {}, "defaults": { "edges": { "in-collection": [SHELF] } } }),
        ),
        None,
        &Default::default(),
    )
    .unwrap();
    folder.scan().unwrap();
    assert!(default_refusals(&folder, "settings.md").is_empty());
    assert_eq!(status_of_file(&folder, "settings.md").flag, None);
    // The witness for both: nothing was made for the binned shelf.
    assert_eq!(edges_to(&folder, BINNED_SHELF), 0);
}

pub(super) fn item_of(folder: &Folder, path: &str) -> String {
    state::bound_at(&folder.core.conn().unwrap(), path)
        .unwrap()
        .unwrap_or_else(|| panic!("{path} is not bound"))
        .item_id
}

#[test]
fn a_default_edge_the_copy_already_holds_is_accepted_not_asked_for_twice() {
    let (dir, folder) = folder_beside_shelves(serde_json::json!({
        "query": {},
        "defaults": { "edges": { "in-collection": [BINNED_SHELF] } }
    }));
    std::fs::write(dir.path().join("a.md"), "a note\n").unwrap();
    std::fs::write(dir.path().join("archive.bin"), [0x80_u8, 0x81, 0x82]).unwrap();
    folder.scan().unwrap();
    for path in ["a.md", "archive.bin"] {
        assert_eq!(default_refusals(&folder, path).len(), 1, "{path}");
        let item = item_of(&folder, path);
        // The witness: an edge of that type to another item is not the edge the default asks for.
        crate::store::put_server_edge(
            &folder.core.conn().unwrap(),
            &crate::store::testing::wire_edge(
                &format!("other-{path}"),
                &item,
                SHELF,
                "in-collection",
            ),
        )
        .unwrap();
        folder
            .settle_default_edges(&folder.settings().unwrap())
            .unwrap();
        assert_eq!(default_refusals(&folder, path).len(), 1, "{path}");
        crate::store::put_server_edge(
            &folder.core.conn().unwrap(),
            &crate::store::testing::wire_edge(
                &format!("made-{path}"),
                &item,
                BINNED_SHELF,
                "in-collection",
            ),
        )
        .unwrap();
    }
    // The witness is the restore test above: without the edge, this restore queues one edge for each file.
    put_shelf(&folder, "active");
    folder.scan().unwrap();
    assert_eq!(edges_to(&folder, BINNED_SHELF), 0);
    for path in ["a.md", "archive.bin"] {
        assert!(default_refusals(&folder, path).is_empty(), "{path}");
        assert_eq!(status_of_file(&folder, path).flag, None, "{path}");
    }
}

#[test]
fn a_refused_default_edge_is_cleared_when_its_item_is_in_the_bin_or_gone() {
    let (dir, folder) = folder_beside_shelves(serde_json::json!({
        "query": {},
        "defaults": { "edges": { "in-collection": [BINNED_SHELF] } }
    }));
    for name in ["kept.md", "binned.md", "gone.md"] {
        std::fs::write(dir.path().join(name), "a note\n").unwrap();
    }
    folder.scan().unwrap();
    for name in ["kept.md", "binned.md", "gone.md"] {
        assert_eq!(default_refusals(&folder, name).len(), 1, "{name}");
    }
    let binned = item_of(&folder, "binned.md");
    let gone = item_of(&folder, "gone.md");
    crate::store::upsert_item(
        &folder.core.conn().unwrap(),
        &crate::store::testing::wire_item(
            &binned,
            "core.note",
            "trashed",
            "2026-01-01T00:00:00Z",
            serde_json::json!({}),
        ),
        None,
        &Default::default(),
    )
    .unwrap();
    crate::store::purge_item(&folder.core.conn().unwrap(), &gone).unwrap();
    folder
        .settle_default_edges(&folder.settings().unwrap())
        .unwrap();
    assert!(default_refusals(&folder, "binned.md").is_empty());
    assert!(default_refusals(&folder, "gone.md").is_empty());
    // The witness: the item that is still there keeps its refusal.
    assert_eq!(default_refusals(&folder, "kept.md").len(), 1);
}

#[test]
fn a_dead_edit_shows_as_dead_over_a_standing_default_refusal() {
    let (dir, folder) = folder_beside_shelves(serde_json::json!({
        "query": {},
        "defaults": { "edges": { "in-collection": [BINNED_SHELF] } }
    }));
    std::fs::write(dir.path().join("a.md"), "a note\n").unwrap();
    folder.scan().unwrap();
    let item = item_of(&folder, "a.md");
    assert_eq!(
        status_of_file(&folder, "a.md").flag,
        Some("default_edge_refused")
    );
    folder
        .core
        .conn()
        .unwrap()
        .execute(
            "UPDATE queue SET verdict = 'accepted' WHERE kind = 'create_item'",
            [],
        )
        .unwrap();
    folder
        .core
        .conn()
        .unwrap()
        .execute(
            "INSERT INTO queue (id,kind,item_id,idempotency_key,payload,sent,verdict,queued_at) VALUES ('edit','update_item',?1,'edit','{}',1,'dead','2026-01-01T00:00:00Z')",
            [&item],
        )
        .unwrap();
    let status = status_of_file(&folder, "a.md");
    assert_eq!(status.flag, Some("dead"), "{status:?}");
    assert!(default_refusals(&folder, "a.md").len() == 1);
}

#[test]
fn a_refused_default_edge_does_not_keep_an_unmatched_file_from_removal() {
    let (dir, folder) = folder_beside_shelves(serde_json::json!({
        "query": { "types": ["core.note"] },
        "defaults": { "edges": { "in-collection": [BINNED_SHELF] } }
    }));
    std::fs::write(dir.path().join("a.md"), "a note\n").unwrap();
    folder.scan().unwrap();
    let mut bound = state::bound_at(&folder.core.conn().unwrap(), "a.md")
        .unwrap()
        .unwrap();
    assert_eq!(default_refusals(&folder, "a.md").len(), 1);
    crate::store::upsert_item(
        &folder.core.conn().unwrap(),
        &crate::store::testing::wire_item(
            FOLDER_ID,
            "system.folder",
            "active",
            "2026-01-01T00:00:00Z",
            serde_json::json!({
                "query": { "types": ["core.file.audio"] },
                "defaults": { "edges": { "in-collection": [BINNED_SHELF] } }
            }),
        ),
        None,
        &Default::default(),
    )
    .unwrap();
    folder
        .core
        .conn()
        .unwrap()
        .execute("DELETE FROM queue", [])
        .unwrap();
    bound.writes.queued.clear();
    bound.written_hash = Some(state::hash(
        &std::fs::read(dir.path().join("a.md")).unwrap(),
    ));
    state::bind(&folder.core.conn().unwrap(), &bound).unwrap();
    state::set_unmatched(&folder.core.conn().unwrap(), &[bound.item_id.clone()]).unwrap();

    // The witness: a refused edit of the person's own keeps it.
    let mut own = bound.clone();
    own.writes.refused.push(state::Refused {
        write: None,
        code: None,
        fields: Default::default(),
        change: state::Change::Edit,
        save: 1,
        reason: "validation_error".into(),
        after: None,
    });
    state::bind(&folder.core.conn().unwrap(), &own).unwrap();
    let kept = folder.unmatched_files().unwrap();
    assert!(
        kept[0]
            .kept
            .as_deref()
            .is_some_and(|why| why.contains("held or refused")),
        "{kept:?}"
    );

    state::bind(&folder.core.conn().unwrap(), &bound).unwrap();
    let free = folder.unmatched_files().unwrap();
    assert_eq!(free.len(), 1, "{free:?}");
    assert_eq!(free[0].kept, None, "{free:?}");
}

#[test]
fn a_retype_the_copy_refuses_for_a_standing_edge_holds_the_file_and_the_scan_goes_on() {
    const NOTE: &str = "01a00000-0000-7000-8000-0000000000c1";
    let (dir, folder) = folder_beside_shelves(serde_json::json!({ "query": {} }));
    {
        let conn = folder.core.conn().unwrap();
        crate::store::put_server_item(
            &conn,
            &crate::store::testing::note(NOTE, "n", "", "2026-01-01T00:00:00Z"),
            None,
            &marfa_rules::catalog::Catalog::empty(),
        )
        .unwrap();
        crate::store::put_server_edge(
            &conn,
            &crate::store::testing::wire_edge("shelved", NOTE, SHELF, "in-collection"),
        )
        .unwrap();
    }
    let file = |r#type: &str| {
        format!("---\nmarfa_id: {NOTE}\nmarfa_version: 1\ntype: {type}\ntitle: n\n---\n")
    };
    std::fs::write(dir.path().join("n.md"), file("core.note")).unwrap();
    let first = folder.scan().unwrap();
    assert!(refused_at(&first, "n.md").is_empty(), "{first:?}");
    let updates = queued_kinds(&folder, WriteKind::UpdateItem);

    std::fs::write(dir.path().join("n.md"), file("core.collection")).unwrap();
    std::fs::write(dir.path().join("late.md"), "a later note\n").unwrap();
    let report = folder.scan().unwrap();
    let refused = refused_at(&report, "n.md");
    assert_eq!(refused.len(), 1, "{report:?}");
    assert!(
        refused[0].contains("edge_constraint_violation"),
        "{refused:?}"
    );
    assert_eq!(report.created, 1, "{report:?}");
    assert_eq!(queued_kinds(&folder, WriteKind::UpdateItem), updates);
    assert_eq!(folder.core.get(NOTE).unwrap().unwrap().r#type, "core.note");
    let again = folder.scan().unwrap();
    assert_eq!(refused_at(&again, "n.md").len(), 1, "{again:?}");

    // The witness: a retype no standing edge refuses is queued.
    std::fs::write(dir.path().join("n.md"), file("core.task")).unwrap();
    let taken = folder.scan().unwrap();
    assert!(refused_at(&taken, "n.md").is_empty(), "{taken:?}");
    assert_eq!(queued_kinds(&folder, WriteKind::UpdateItem), updates + 1);
}

#[test]
fn a_line_the_copy_refuses_keeps_the_edges_queued_before_it_and_is_held_by_its_line() {
    const OTHER: &str = "01a00000-0000-7000-8000-0000000000d1";
    let (dir, folder) = folder_beside_shelves(serde_json::json!({ "query": {} }));
    crate::store::put_server_item(
        &folder.core.conn().unwrap(),
        &crate::store::testing::note(OTHER, "other", "", "2026-01-01T00:00:00Z"),
        None,
        &marfa_rules::catalog::Catalog::empty(),
    )
    .unwrap();
    std::fs::write(
        dir.path().join("a.md"),
        format!("---\nabout: \"[[{OTHER}]]\"\nin-collection: \"[[{OTHER}]]\"\n---\nbody\n"),
    )
    .unwrap();
    let report = folder.scan().unwrap();
    assert_eq!(report.created, 1, "{report:?}");
    let refused = refused_at(&report, "a.md");
    assert_eq!(refused.len(), 1, "{report:?}");
    assert!(
        refused[0].contains("edge_constraint_violation"),
        "{refused:?}"
    );

    let bound = state::bound_at(&folder.core.conn().unwrap(), "a.md")
        .unwrap()
        .unwrap();
    let about = folder
        .core
        .edges_from(&bound.item_id)
        .unwrap()
        .into_iter()
        .find(|edge| edge.edge_type == "about")
        .expect("the about edge is queued");
    let queue = folder.core.queue().unwrap();
    let about_write = queue
        .iter()
        .find(|row| row.kind == WriteKind::CreateEdge && row.edge_id.as_deref() == Some(&about.id))
        .expect("the about edge's write");
    assert!(
        bound
            .writes
            .queued
            .iter()
            .any(|queued| queued.id == about_write.id),
        "{bound:?}"
    );
    let shelved = state::Line {
        edge_type: "in-collection".into(),
        end: marfa_rules::catalog::End::From,
        other: OTHER.into(),
    };
    assert!(bound.lines.contains(&shelved), "{bound:?}");
    assert!(
        bound.writes.refused.iter().any(|refused| refused.change
            == state::Change::Edge {
                line: shelved.clone(),
                shown: true
            }),
        "{bound:?}"
    );

    let edges = queued_kinds(&folder, WriteKind::CreateEdge);
    let again = folder.scan().unwrap();
    assert_eq!(refused_at(&again, "a.md").len(), 1, "{again:?}");
    assert_eq!(queued_kinds(&folder, WriteKind::CreateEdge), edges);
    let bound = state::bound_at(&folder.core.conn().unwrap(), "a.md")
        .unwrap()
        .unwrap();
    assert_eq!(bound.writes.refused.len(), 1, "{bound:?}");

    std::fs::write(
        dir.path().join("a.md"),
        format!("---\nabout: \"[[{OTHER}]]\"\n---\nbody\n"),
    )
    .unwrap();
    let cleared = folder.scan().unwrap();
    assert!(refused_at(&cleared, "a.md").is_empty(), "{cleared:?}");
    let bound = state::bound_at(&folder.core.conn().unwrap(), "a.md")
        .unwrap()
        .unwrap();
    assert!(bound.writes.refused.is_empty(), "{bound:?}");
}

#[test]
fn a_line_the_copy_refused_is_queued_once_its_target_takes_it() {
    const OTHER: &str = "01a00000-0000-7000-8000-0000000000d2";
    let (dir, folder) = folder_beside_shelves(serde_json::json!({ "query": {} }));
    let held_as = |r#type: &str, version: i64| {
        let mut item = crate::store::testing::wire_item(
            OTHER,
            r#type,
            "active",
            "2026-01-01T00:00:00Z",
            serde_json::json!({ "title": "other" }),
        );
        item.version = version;
        crate::store::upsert_item(
            &folder.core.conn().unwrap(),
            &item,
            None,
            &Default::default(),
        )
        .unwrap();
    };
    held_as("core.note", 1);
    std::fs::write(
        dir.path().join("a.md"),
        format!("---\nin-collection: \"[[{OTHER}]]\"\n---\nbody\n"),
    )
    .unwrap();
    let report = folder.scan().unwrap();
    assert_eq!(refused_at(&report, "a.md").len(), 1, "{report:?}");
    let edges = queued_kinds(&folder, WriteKind::CreateEdge);

    held_as("core.collection", 2);
    let again = folder.scan().unwrap();
    assert!(refused_at(&again, "a.md").is_empty(), "{again:?}");
    assert_eq!(queued_kinds(&folder, WriteKind::CreateEdge), edges + 1);
    let bound = state::bound_at(&folder.core.conn().unwrap(), "a.md")
        .unwrap()
        .unwrap();
    assert!(bound.writes.refused.is_empty(), "{bound:?}");
    assert!(bound.held.is_none(), "{bound:?}");
    let shelved = folder
        .core
        .edges_from(&bound.item_id)
        .unwrap()
        .into_iter()
        .find(|edge| edge.edge_type == "in-collection")
        .expect("the line's edge is queued");
    assert_eq!(shelved.to_id, OTHER);
    assert!(
        bound.writes.queued.iter().any(|queued| folder
            .core
            .queue()
            .unwrap()
            .iter()
            .any(|row| row.id == queued.id && row.edge_id.as_deref() == Some(&shelved.id))),
        "{bound:?}"
    );
}

#[test]
fn a_retype_that_takes_out_the_line_refusing_it_is_queued_in_one_save() {
    const NOTE: &str = "01a00000-0000-7000-8000-0000000000c2";
    let (dir, folder) = folder_beside_shelves(serde_json::json!({ "query": {} }));
    {
        let conn = folder.core.conn().unwrap();
        crate::store::put_server_item(
            &conn,
            &crate::store::testing::note(NOTE, "n", "", "2026-01-01T00:00:00Z"),
            None,
            &marfa_rules::catalog::Catalog::empty(),
        )
        .unwrap();
        crate::store::put_server_edge(
            &conn,
            &crate::store::testing::wire_edge("shelved", NOTE, SHELF, "in-collection"),
        )
        .unwrap();
    }
    let file = |r#type: &str, shelved: bool| {
        let line = if shelved {
            format!("in-collection: \"[[{SHELF}]]\"\n")
        } else {
            String::new()
        };
        format!("---\nmarfa_id: {NOTE}\nmarfa_version: 1\ntype: {type}\ntitle: n\n{line}---\n")
    };
    std::fs::write(dir.path().join("n.md"), file("core.note", true)).unwrap();
    let first = folder.scan().unwrap();
    as_pulled(&folder, "n.md");
    assert!(refused_at(&first, "n.md").is_empty(), "{first:?}");
    let updates = queued_kinds(&folder, WriteKind::UpdateItem);
    let deletes = queued_kinds(&folder, WriteKind::DeleteEdge);

    std::fs::write(dir.path().join("n.md"), file("core.collection", true)).unwrap();
    let kept = folder.scan().unwrap();
    let refused = refused_at(&kept, "n.md");
    assert_eq!(refused.len(), 1, "{kept:?}");
    assert!(
        refused[0].contains("edge_constraint_violation"),
        "{refused:?}"
    );
    assert_eq!(queued_kinds(&folder, WriteKind::UpdateItem), updates);
    assert_eq!(queued_kinds(&folder, WriteKind::DeleteEdge), deletes);
    assert_eq!(folder.core.get(NOTE).unwrap().unwrap().r#type, "core.note");

    std::fs::write(dir.path().join("n.md"), file("core.collection", false)).unwrap();
    let taken = folder.scan().unwrap();
    assert!(refused_at(&taken, "n.md").is_empty(), "{taken:?}");
    assert!(taken.flagged.iter().all(|f| f.path != "n.md"), "{taken:?}");
    assert_eq!(
        folder.core.get(NOTE).unwrap().unwrap().r#type,
        "core.collection"
    );
    let queue = folder.core.queue().unwrap();
    let at = |kind: WriteKind| {
        queue
            .iter()
            .rposition(|row| row.kind == kind)
            .unwrap_or_else(|| panic!("no {kind:?} queued"))
    };
    assert_eq!(queued_kinds(&folder, WriteKind::DeleteEdge), deletes + 1);
    assert_eq!(queued_kinds(&folder, WriteKind::UpdateItem), updates + 1);
    assert!(
        at(WriteKind::DeleteEdge) < at(WriteKind::UpdateItem),
        "{queue:?}"
    );
    let bound = state::bound_at(&folder.core.conn().unwrap(), "n.md")
        .unwrap()
        .unwrap();
    assert!(bound.held.is_none(), "{bound:?}");
    assert!(bound.lines.is_empty(), "{bound:?}");
    for row in [
        &queue[at(WriteKind::DeleteEdge)],
        &queue[at(WriteKind::UpdateItem)],
    ] {
        assert!(
            bound.writes.queued.iter().any(|queued| queued.id == row.id),
            "{row:?} is not the file's: {bound:?}"
        );
    }
    let settled = folder.scan().unwrap();
    assert!(
        settled.flagged.iter().all(|f| f.path != "n.md"),
        "{settled:?}"
    );
    assert_eq!(queued_kinds(&folder, WriteKind::DeleteEdge), deletes + 1);
}

#[test]
fn a_line_taken_out_with_a_retype_another_edge_refuses_stays_taken_out() {
    const NOTE: &str = "01a00000-0000-7000-8000-0000000000c3";
    const ELSEWHERE: &str = "01a00000-0000-7000-8000-0000000000b3";
    let (dir, folder) = folder_beside_shelves(serde_json::json!({ "query": {} }));
    {
        let conn = folder.core.conn().unwrap();
        crate::store::upsert_item(
            &conn,
            &crate::store::testing::wire_item(
                ELSEWHERE,
                "core.collection",
                "active",
                "2026-01-01T00:00:00Z",
                serde_json::json!({ "title": ELSEWHERE }),
            ),
            None,
            &Default::default(),
        )
        .unwrap();
        crate::store::put_server_item(
            &conn,
            &crate::store::testing::note(NOTE, "n", "", "2026-01-01T00:00:00Z"),
            None,
            &marfa_rules::catalog::Catalog::empty(),
        )
        .unwrap();
        for (id, shelf) in [("shelved", SHELF), ("elsewhere", ELSEWHERE)] {
            crate::store::put_server_edge(
                &conn,
                &crate::store::testing::wire_edge(id, NOTE, shelf, "in-collection"),
            )
            .unwrap();
        }
    }
    let file = |r#type: &str, line: &str| {
        format!("---\nmarfa_id: {NOTE}\nmarfa_version: 1\ntype: {type}\ntitle: n\n{line}---\n")
    };
    std::fs::write(
        dir.path().join("n.md"),
        file("core.note", &format!("in-collection: \"[[{SHELF}]]\"\n")),
    )
    .unwrap();
    let first = folder.scan().unwrap();
    as_pulled(&folder, "n.md");
    assert!(refused_at(&first, "n.md").is_empty(), "{first:?}");
    let updates = queued_kinds(&folder, WriteKind::UpdateItem);

    std::fs::write(dir.path().join("n.md"), file("core.collection", "")).unwrap();
    let report = folder.scan().unwrap();
    assert_eq!(refused_at(&report, "n.md").len(), 1, "{report:?}");
    assert_eq!(queued_kinds(&folder, WriteKind::UpdateItem), updates);
    assert_eq!(queued_kinds(&folder, WriteKind::DeleteEdge), 1);
    let targets: Vec<String> = folder
        .core
        .edges_from(NOTE)
        .unwrap()
        .into_iter()
        .filter(|edge| edge.edge_type == "in-collection")
        .map(|edge| edge.to_id)
        .collect();
    assert_eq!(targets, [ELSEWHERE.to_string()]);
    let bound = state::bound_at(&folder.core.conn().unwrap(), "n.md")
        .unwrap()
        .unwrap();
    assert!(bound.lines.is_empty(), "{bound:?}");
    let delete = folder
        .core
        .queue()
        .unwrap()
        .into_iter()
        .find(|row| row.kind == WriteKind::DeleteEdge)
        .unwrap();
    assert!(
        bound
            .writes
            .queued
            .iter()
            .any(|queued| queued.id == delete.id),
        "{bound:?}"
    );

    let again = folder.scan().unwrap();
    assert_eq!(refused_at(&again, "n.md").len(), 1, "{again:?}");
    assert_eq!(queued_kinds(&folder, WriteKind::DeleteEdge), 1);
}

pub(super) const NOTE: &str = "01a00000-0000-7000-8000-0000000000e1";
const FIRST: &str = "01a00000-0000-7000-8000-0000000000e2";
pub(super) const SECOND: &str = "01a00000-0000-7000-8000-0000000000e3";

/// A note whose edge move found the edge deleted elsewhere, and the move's write.
pub(super) fn move_that_found_its_edge_gone() -> (ScannedDir, Folder, crate::model::QueuedWrite) {
    let (dir, folder) = folder_beside_shelves(serde_json::json!({ "query": {} }));
    let held = |id: &str, title: &str, state: &str| {
        let mut item = crate::store::testing::note(id, title, "", "2026-01-01T00:00:00Z");
        item.state = state.into();
        crate::store::put_server_item(
            &folder.core.conn().unwrap(),
            &item,
            None,
            &marfa_rules::catalog::Catalog::empty(),
        )
        .unwrap();
    };
    held(NOTE, "a", "active");
    held(FIRST, "first", "active");
    held(SECOND, "second", "active");
    crate::store::put_server_edge(
        &folder.core.conn().unwrap(),
        &crate::store::testing::wire_edge("threaded", NOTE, FIRST, "in-thread"),
    )
    .unwrap();
    let file = |thread: &str| {
        format!(
            "---\nmarfa_id: {NOTE}\nmarfa_version: 1\ntitle: a\nin-thread: \"[[{thread}]]\"\n---\n"
        )
    };
    std::fs::write(dir.path().join("a.md"), file(FIRST)).unwrap();
    folder.scan().unwrap();
    as_pulled(&folder, "a.md");
    std::fs::write(dir.path().join("a.md"), file(SECOND)).unwrap();
    folder.scan().unwrap();
    let moved = folder
        .core
        .queue()
        .unwrap()
        .into_iter()
        .find(|row| row.kind == WriteKind::UpdateEdge && row.edge_id.as_deref() == Some("threaded"))
        .expect("the move is queued");
    folder
        .core
        .conn()
        .unwrap()
        .execute(
            "UPDATE queue SET verdict = 'refused', reason = 'edge_not_found' WHERE id = ?1",
            [&moved.id],
        )
        .unwrap();
    (dir, folder, moved)
}

#[test]
fn an_edge_remade_after_its_move_found_it_gone_is_held_where_the_copy_refuses_it() {
    let (_dir, folder, moved) = move_that_found_its_edge_gone();
    let mut second = crate::store::testing::note(SECOND, "second", "", "2026-01-01T00:00:00Z");
    second.state = "trashed".into();
    crate::store::put_server_item(
        &folder.core.conn().unwrap(),
        &second,
        None,
        &marfa_rules::catalog::Catalog::empty(),
    )
    .unwrap();

    assert_eq!(folder.make_edges_gone_before_their_move().unwrap(), 0);
    let bound = state::bound_at(&folder.core.conn().unwrap(), "a.md")
        .unwrap()
        .unwrap();
    assert!(
        !bound
            .writes
            .queued
            .iter()
            .any(|queued| queued.id == moved.id),
        "{bound:?}"
    );
    let refused = bound
        .writes
        .refused
        .iter()
        .find(|refused| {
            refused.change
                == state::Change::Edge {
                    line: state::Line {
                        edge_type: "in-thread".into(),
                        end: marfa_rules::catalog::End::From,
                        other: SECOND.into(),
                    },
                    shown: true,
                }
        })
        .unwrap_or_else(|| panic!("{bound:?}"));
    assert!(refused.reason.contains("item_not_found"), "{refused:?}");
}
