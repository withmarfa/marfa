use super::test_support::{
    QUICK, ScannedDir, body_of, bound_item, bound_paths, landed, read, settled_notes,
};
use super::*;

fn edit_unseen(path: &Path, edit: &str) {
    let before = std::fs::metadata(path).unwrap().modified().unwrap();
    let text = std::fs::read_to_string(path).unwrap();
    assert_eq!(edit.len(), "body".len());
    let text = text.replace("body", edit);
    let file = std::fs::File::options().write(true).open(path).unwrap();
    std::io::Write::write_all(&mut &file, text.as_bytes()).unwrap();
    file.set_modified(before).unwrap();
}

#[test]
fn a_quick_pass_does_not_reread_an_unchanged_bound_document() {
    let (dir, folder) = settled_notes(&["a.md", "b.md"]);
    edit_unseen(&dir.path().join("a.md"), "bad1");
    let report = folder.scan_watching(false, QUICK).unwrap();
    assert_eq!(report.waiting, 2, "{report:?}");
    assert_eq!(report.updated + report.created + report.renamed, 0);
    assert!(body_of(&folder, "a.md").starts_with("body"));

    // The witness: a full pass over the same state reads the file and takes the edit.
    let report = folder.scan_watching(true, QUICK).unwrap();
    assert_eq!(report.updated, 1, "{report:?}");
    assert!(body_of(&folder, "a.md").starts_with("bad1"));

    edit_unseen(&dir.path().join("b.md"), "bad2");
    let report = folder.scan().unwrap();
    assert_eq!(report.updated, 1, "{report:?}");
    assert!(body_of(&folder, "b.md").starts_with("bad2"));
}

#[test]
fn a_quick_pass_reads_a_file_whose_size_or_time_changed() {
    let (dir, folder) = settled_notes(&["a.md", "b.md", "c.md", "d.md"]);
    let path = |name: &str| dir.path().join(name);
    let mut text = std::fs::read_to_string(path("a.md")).unwrap();
    text.push_str("more\n");
    std::fs::write(path("a.md"), text).unwrap();
    edit_unseen(&path("b.md"), "bad1");
    let earlier =
        std::fs::metadata(path("b.md")).unwrap().modified().unwrap() - Duration::from_secs(5);
    std::fs::File::options()
        .write(true)
        .open(path("b.md"))
        .unwrap()
        .set_modified(earlier)
        .unwrap();
    edit_unseen(&path("c.md"), "bad2");
    let report = folder.scan_watching(false, QUICK).unwrap();
    assert_eq!(report.updated, 2, "{report:?}");
    assert_eq!(report.waiting, 2, "{report:?}");
    assert!(body_of(&folder, "a.md").contains("more"));
    assert!(body_of(&folder, "b.md").starts_with("bad1"));
    assert!(body_of(&folder, "c.md").starts_with("body"));
    assert!(body_of(&folder, "d.md").starts_with("body"));
}

#[test]
fn a_quick_pass_finds_a_copy_of_a_bound_file_and_rereads_the_original() {
    let (dir, folder) = settled_notes(&["a.md", "b.md"]);
    let path = |name: &str| dir.path().join(name);
    let item_id = state::bound_at(&folder.core.conn().unwrap(), "a.md")
        .unwrap()
        .unwrap()
        .item_id;
    std::fs::write(
        path("copy.md"),
        format!("---\nmarfa_id: {item_id}\ntitle: a.md\n---\nbody\n"),
    )
    .unwrap();
    edit_unseen(&path("a.md"), "bad1");
    edit_unseen(&path("b.md"), "bad2");
    let report = folder.scan_watching(false, QUICK).unwrap();
    assert!(body_of(&folder, "b.md").starts_with("body"), "{report:?}");
    assert!(body_of(&folder, "a.md").starts_with("bad1"), "{report:?}");
    assert!(
        state::bound_at(&folder.core.conn().unwrap(), "copy.md")
            .unwrap()
            .is_some()
    );
    assert_eq!(
        (
            report.created,
            report.updated,
            report.renamed,
            report.waiting
        ),
        (1, 1, 0, 1),
        "{report:?}"
    );
}

fn moved_note_with_a_stale_save() -> (ScannedDir, Folder, String) {
    moved_note_with_a_save("a.md", "a.md")
}

fn moved_note_with_a_save(from: &str, save: &str) -> (ScannedDir, Folder, String) {
    let (dir, folder) = settled_notes(&[from]);
    let item_id = bound_item(&folder, from).unwrap();
    moved_by_a_pull(&dir, &folder, &item_id, from, "moved.md");
    std::fs::write(dir.path().join(save), old_buffer(&item_id, from, "stal")).unwrap();
    (dir, folder, item_id)
}

fn old_buffer(item_id: &str, title: &str, body: &str) -> String {
    format!("---\nmarfa_id: {item_id}\nmarfa_version: 3\ntitle: {title}\n---\n{body}\n")
}

fn moved_by_a_pull(dir: &ScannedDir, folder: &Folder, item_id: &str, from: &str, to: &str) {
    std::fs::rename(dir.path().join(from), dir.path().join(to)).unwrap();
    let conn = folder.core.conn().unwrap();
    let mut bound = state::bound_at(&conn, from).unwrap().unwrap();
    conn.execute("UPDATE items SET version = 5 WHERE id = ?1", [item_id])
        .unwrap();
    let print = crate::store::item_by_id(&conn, item_id)
        .unwrap()
        .and_then(|item| item.fingerprint());
    for (version, print) in [(3, Some("an earlier version".to_string())), (5, print)] {
        bound.bases.add_written(
            bases::Generation {
                read_back: true,
                ..bases::Generation::written(version, print, Some(version))
            },
            bases::Since::Content,
        );
    }
    state::unbind(&conn, from).unwrap();
    state::bind(
        &conn,
        &state::Bound {
            path: to.into(),
            ..bound
        },
    )
    .unwrap();
    state::set_moved_from(
        &conn,
        item_id,
        &state::MovedFrom {
            path: from.into(),
            version: 5,
        },
    )
    .unwrap();
}

fn keeps_apart(dir: &Path, one: &str, other: &str) -> bool {
    let probe = dir.join(one);
    std::fs::write(&probe, b"").unwrap();
    let apart = !dir.join(other).exists();
    std::fs::remove_file(probe).unwrap();
    apart
}

fn cut_off_move(landing: bool) -> (ScannedDir, Folder, String) {
    let (dir, folder) = settled_notes(&["a.md"]);
    let item_id = landed(&folder, "a.md");
    std::fs::create_dir(dir.path().join("z")).unwrap();
    std::fs::rename(dir.path().join("a.md"), dir.path().join("z/a.md")).unwrap();
    let conn = folder.core.conn().unwrap();
    let mut moved = state::bound_at(&conn, "a.md").unwrap().unwrap();
    moved.path = "z/a.md".into();
    if landing {
        moved.writes.landing = Some(state::Landing { before: None });
    }
    state::bind(&conn, &moved).unwrap();
    drop(conn);
    (dir, folder, item_id)
}

#[test]
fn a_missing_path_whose_item_has_its_file_here_is_let_go_without_a_delete() {
    for landing in [false, true] {
        let (_dir, folder, item_id) = cut_off_move(landing);
        let report = folder.scan().unwrap();
        assert_eq!((report.missing, report.deleted), (0, 0), "{report:?}");
        let conn = folder.core.conn().unwrap();
        assert!(state::journaled(&conn).unwrap().is_empty(), "{landing}");
        let bound: Vec<_> = state::every_bound(&conn)
            .unwrap()
            .into_iter()
            .map(|bound| (bound.path, bound.item_id, bound.writes.landing))
            .collect();
        assert_eq!(bound, [("z/a.md".to_string(), item_id, None)], "{landing}");
    }
}

fn flagged_waiting(report: &ScanReport) -> Vec<(&str, &str)> {
    report
        .flagged
        .iter()
        .map(|flagged| (flagged.path.as_str(), flagged.flag))
        .collect()
}

#[test]
fn a_scan_that_writes_files_takes_a_save_at_the_path_a_file_was_moved_from() {
    let (dir, folder, item_id) = moved_note_with_a_stale_save();
    let save = read(dir.path(), "a.md").unwrap();
    let report = folder.scan().unwrap();
    assert_eq!((report.created, report.updated), (0, 1), "{report:?}");
    assert!(report.flagged.is_empty(), "{report:?}");
    assert_eq!(read(dir.path(), "a.md"), None);
    assert_eq!(read(dir.path(), "moved.md"), Some(save));
    let conn = folder.core.conn().unwrap();
    let bound: Vec<_> = state::every_bound(&conn)
        .unwrap()
        .into_iter()
        .map(|bound| (bound.path, bound.item_id))
        .collect();
    assert_eq!(bound, [("moved.md".to_string(), item_id.clone())]);
    assert!(state::moved_from(&conn).unwrap().contains_key(&item_id));
    assert!(state::stale_waits(&conn).unwrap().is_empty());
    drop(conn);
    assert!(body_of(&folder, "moved.md").starts_with("stal"));
    assert_eq!(folder.scan().unwrap().missing, 0);
}

#[test]
fn a_scan_that_keeps_files_leaves_a_save_at_the_old_path_for_the_scan_that_writes() {
    let (dir, folder, item_id) = moved_note_with_a_stale_save();
    let save = read(dir.path(), "a.md").unwrap();
    let moved = read(dir.path(), "moved.md").unwrap();
    let report = folder.scan_keeping_files().unwrap();
    assert_eq!(
        flagged_waiting(&report),
        [("a.md", "waiting")],
        "{report:?}"
    );
    assert_eq!(
        report.flagged[0].reason,
        "it is an old copy of moved.md, which a push that writes files takes"
    );
    assert_eq!((report.created, report.updated), (0, 0), "{report:?}");
    assert_eq!(read(dir.path(), "a.md"), Some(save.clone()));
    assert_eq!(read(dir.path(), "moved.md"), Some(moved));
    let conn = folder.core.conn().unwrap();
    assert!(state::stale_waits(&conn).unwrap().is_empty());
    assert!(state::bound_at(&conn, "a.md").unwrap().is_none());
    assert!(state::moved_from(&conn).unwrap().contains_key(&item_id));
    drop(conn);
    assert!(body_of(&folder, "moved.md").starts_with("body"));

    // The witness: the scan that writes files takes the same save.
    let report = folder.scan().unwrap();
    assert!(report.flagged.is_empty(), "{report:?}");
    assert_eq!(read(dir.path(), "a.md"), None);
    assert_eq!(read(dir.path(), "moved.md"), Some(save));
}

#[test]
fn a_save_is_held_while_the_moved_file_holds_an_edit_of_its_own() {
    for keeping in [false, true] {
        let (dir, folder, item_id) = moved_note_with_a_stale_save();
        let save = read(dir.path(), "a.md").unwrap();
        edit_unseen(&dir.path().join("moved.md"), "edit");
        let report = if keeping {
            folder.scan_keeping_files()
        } else {
            folder.scan()
        }
        .unwrap();
        let reason =
            "it is an old copy of moved.md, which holds an edit of its own; keep one of the two";
        assert_eq!(
            flagged_waiting(&report),
            [("a.md", "waiting")],
            "{keeping}: {report:?}"
        );
        assert_eq!(report.flagged[0].reason, reason, "{keeping}");
        assert_eq!(read(dir.path(), "a.md"), Some(save.clone()), "{keeping}");
        let conn = folder.core.conn().unwrap();
        let waits = state::stale_waits(&conn).unwrap();
        assert_eq!(waits.len(), 1, "{keeping}");
        assert_eq!(waits["a.md"].reason, reason);
        assert_eq!(waits["a.md"].hash, state::hash(save.as_bytes()));
        assert!(state::bound_at(&conn, "a.md").unwrap().is_none());
        drop(conn);
        assert!(
            read(dir.path(), "moved.md").unwrap().contains("edit"),
            "{keeping}"
        );
        let kept = body_of(&folder, "moved.md");
        assert!(kept.starts_with("edit"), "{keeping}: {kept}");
        assert!(
            !state::moved_from(&folder.core.conn().unwrap())
                .unwrap()
                .contains_key(&item_id),
            "{keeping}"
        );
        let again = folder.scan().unwrap();
        assert_eq!(flagged_waiting(&again), [("a.md", "waiting")], "{keeping}");
    }
}

fn body_on_disk(dir: &Path, name: &str) -> Option<String> {
    read(dir, name).map(|text| text.rsplit("---\n").next().unwrap_or_default().to_string())
}

#[test]
fn a_file_held_beside_a_moved_file_in_another_case_stays_where_the_volume_keeps_case() {
    let (dir, folder) = settled_notes(&["q.md"]);
    if !keeps_apart(dir.path(), "q.probe", "Q.probe") {
        eprintln!("skipped: the temporary folder reads names in either case as one");
        return;
    }
    let item_id = bound_item(&folder, "q.md").unwrap();
    std::fs::write(dir.path().join("Q.md"), old_buffer(&item_id, "q", "copy")).unwrap();
    let report = folder.scan().unwrap();
    assert_eq!(flagged_waiting(&report), [("Q.md", "name")], "{report:?}");
    moved_by_a_pull(&dir, &folder, &item_id, "q.md", "q renamed.md");

    for _ in 0..2 {
        let report = folder.scan().unwrap();
        assert_eq!(report.deleted, 0, "{report:?}");
        assert_eq!(body_on_disk(dir.path(), "Q.md").as_deref(), Some("copy\n"));
        assert_eq!(
            body_on_disk(dir.path(), "q renamed.md").as_deref(),
            Some("body\n")
        );
        assert!(bound_paths(&folder).contains(&("q renamed.md".into(), item_id.clone())));
        assert!(body_of(&folder, "q renamed.md").starts_with("body"));
    }
}

#[test]
fn a_new_file_at_the_old_case_of_a_renamed_file_leaves_both_where_the_volume_keeps_case() {
    let (dir, folder) = settled_notes(&["w.md"]);
    if !keeps_apart(dir.path(), "w.probe", "W.probe") {
        eprintln!("skipped: the temporary folder reads names in either case as one");
        return;
    }
    let item_id = bound_item(&folder, "w.md").unwrap();
    std::fs::rename(dir.path().join("w.md"), dir.path().join("W.md")).unwrap();
    folder.scan().unwrap();
    assert_eq!(bound_paths(&folder), [("W.md".into(), item_id.clone())]);
    state::set_moved_from(
        &folder.core.conn().unwrap(),
        &item_id,
        &state::MovedFrom {
            path: "w.md".into(),
            version: 5,
        },
    )
    .unwrap();
    std::fs::write(dir.path().join("w.md"), old_buffer(&item_id, "w", "neww")).unwrap();

    for _ in 0..2 {
        let report = folder.scan().unwrap();
        assert_eq!(flagged_waiting(&report), [("w.md", "name")], "{report:?}");
        assert_eq!(report.deleted, 0, "{report:?}");
        assert_eq!(body_on_disk(dir.path(), "w.md").as_deref(), Some("neww\n"));
        assert_eq!(body_on_disk(dir.path(), "W.md").as_deref(), Some("body\n"));
        assert_eq!(bound_paths(&folder), [("W.md".into(), item_id.clone())]);
    }
}

#[test]
fn a_save_at_another_unicode_form_of_a_moved_name_stays_where_the_volume_keeps_forms_apart() {
    let (composed, decomposed) = ("caf\u{e9}.md", "cafe\u{301}.md");
    let (dir, folder, item_id) = moved_note_with_a_save(composed, decomposed);
    if !keeps_apart(dir.path(), "caf\u{e9}.probe", "cafe\u{301}.probe") {
        eprintln!("skipped: the temporary folder reads both Unicode forms as one name");
        return;
    }
    let report = folder.scan().unwrap();
    assert_eq!(report.deleted, 0, "{report:?}");
    assert_eq!(
        body_on_disk(dir.path(), decomposed).as_deref(),
        Some("stal\n")
    );
    assert_eq!(
        body_on_disk(dir.path(), "moved.md").as_deref(),
        Some("body\n")
    );
    assert!(bound_paths(&folder).contains(&("moved.md".into(), item_id)));
    assert!(body_of(&folder, "moved.md").starts_with("body"));
}

#[test]
fn a_save_at_another_case_of_a_moved_name_is_taken_where_the_volume_folds_case() {
    let (dir, folder, item_id) = moved_note_with_a_save("a.md", "A.md");
    if keeps_apart(dir.path(), "a.probe", "A.probe") {
        eprintln!("skipped: the temporary folder keeps names in either case apart");
        return;
    }
    let report = folder.scan().unwrap();
    assert!(report.flagged.is_empty(), "{report:?}");
    assert_eq!(read(dir.path(), "a.md"), None);
    assert_eq!(
        body_on_disk(dir.path(), "moved.md").as_deref(),
        Some("stal\n")
    );
    assert_eq!(bound_paths(&folder), [("moved.md".into(), item_id)]);
    assert!(body_of(&folder, "moved.md").starts_with("stal"));
}
