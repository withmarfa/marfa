use super::held_links_tests::{nothing_found, online_folder};
use super::test_support::{id_at, landed, queued_edge_writes, read};
use super::*;

/// folder-files/unproven-copy-edges: a file bound to a landed copy whose lines wait to be added.
fn copy_due(folder: &Folder, path: &str, text: &str) {
    std::fs::write(folder.root.join(path), text).unwrap();
    let conn = folder.core.conn().unwrap();
    let mut bound = state::bound_at(&conn, path).unwrap().unwrap();
    bound.content_hash = state::hash(text.as_bytes());
    bound.links = Vec::new();
    bound.lines = Vec::new();
    bound.bases.copy_of = Some("01a00000-0000-7000-8000-00000000c0f1".into());
    bound.bases.edges_due = true;
    state::bind(&conn, &bound).unwrap();
}

fn edges_due(folder: &Folder, path: &str) -> bool {
    state::bound_at(&folder.core.conn().unwrap(), path)
        .unwrap()
        .unwrap()
        .bases
        .edges_due
}

#[test]
fn a_copys_lines_stay_due_while_its_file_holds_bytes_the_binding_does_not_record() {
    // The server answers a title lookup, so the link resolves to the note here.
    let (dir, folder, _server) = online_folder(nothing_found());
    for title in ["Copy", "Shelf"] {
        std::fs::write(
            dir.path().join(format!("{title}.md")),
            format!("---\ntitle: {title}\n---\nbody\n"),
        )
        .unwrap();
    }
    assert_eq!(folder.scan().unwrap().created, 2);
    folder.scan().unwrap();
    let (copy, shelf) = (landed(&folder, "Copy.md"), landed(&folder, "Shelf.md"));
    folder
        .core
        .conn()
        .unwrap()
        .execute("DELETE FROM queue", [])
        .unwrap();
    let recorded = read(dir.path(), "Copy.md")
        .unwrap()
        .replace("body\n", "See [[Shelf]].\n");
    copy_due(&folder, "Copy.md", &recorded);
    assert_eq!(id_at(&folder, "Copy.md"), copy);

    // Different bytes at the check, which no scan has read.
    std::fs::write(dir.path().join("Copy.md"), format!("{recorded}more\n")).unwrap();
    assert!(!folder.add_copy_edges().unwrap());
    assert_eq!(queued_edge_writes(&folder), []);
    assert!(
        edges_due(&folder, "Copy.md"),
        "the lines were taken as queued while the file held bytes no scan read"
    );

    // The bytes are back before any scan, so only the flag can still add the line.
    std::fs::write(dir.path().join("Copy.md"), &recorded).unwrap();
    assert!(folder.add_copy_edges().unwrap());
    assert_eq!(
        queued_edge_writes(&folder),
        [("create", copy, LINK_EDGE.to_string(), shelf)]
    );
    assert!(!edges_due(&folder, "Copy.md"));
}

const ORIGINAL: &str = "01a00000-0000-7000-8000-00000000c0f2";
const LATER_SHELF: &str = "01a00000-0000-7000-8000-0000000000b3";

/// A buffer read before its file became a conflicted copy of ORIGINAL at version 2.
fn old_buffer(lines: &str, body: &str) -> String {
    format!("---\nmarfa_id: {ORIGINAL}\nmarfa_version: 2\ntitle: Note\n{lines}---\n{body}")
}

/// `Note.md`, bound to a copy of ORIGINAL asked for from `buffer`, landed with the original's edges, judged, then pulled.
fn copy_of_buffer(buffer: &str) -> (super::test_support::ScannedDir, Folder, String) {
    use super::test_support::{SHELF, folder_beside_shelves};
    use crate::store;
    let (dir, folder) = folder_beside_shelves(serde_json::json!({ "query": {} }));
    {
        let conn = folder.core.conn().unwrap();
        store::upsert_item(
            &conn,
            &store::testing::note(ORIGINAL, "Original", "two\n", "2026-01-01T00:00:00Z"),
            None,
            &Default::default(),
        )
        .unwrap();
        conn.execute("UPDATE items SET version = 2 WHERE id = ?1", [ORIGINAL])
            .unwrap();
        store::upsert_edge(
            &conn,
            &store::testing::wire_edge("e-orig-shelf", ORIGINAL, SHELF, "in-collection"),
        )
        .unwrap();
    }
    std::fs::write(dir.path().join("Note.md"), "---\ntitle: Note\n---\nmine\n").unwrap();
    assert_eq!(folder.scan().unwrap().created, 1);
    // What make_copy binds.
    std::fs::write(dir.path().join("Note.md"), buffer).unwrap();
    {
        let conn = folder.core.conn().unwrap();
        let mut bound = state::bound_at(&conn, "Note.md").unwrap().unwrap();
        bound.content_hash = state::hash(buffer.as_bytes());
        bound.bases.copy_of = Some(ORIGINAL.into());
        bound.bases.edges_due = true;
        for generation in &mut bound.bases.held {
            generation.line = Some(2);
            generation.bytes = Some(bound.content_hash.clone());
        }
        bound.links = Vec::new();
        bound.lines = Vec::new();
        state::bind(&conn, &bound).unwrap();
    }
    let copy = landed(&folder, "Note.md");
    {
        // versions/copy-edges-stored and versions/copy-link
        let conn = folder.core.conn().unwrap();
        for (id, to, edge_type) in [
            ("e-copy-orig", ORIGINAL, crate::CONFLICTED_COPY_EDGE),
            ("e-copy-shelf", SHELF, "in-collection"),
        ] {
            store::upsert_edge(&conn, &store::testing::wire_edge(id, &copy, to, edge_type))
                .unwrap();
        }
        conn.execute("DELETE FROM queue", []).unwrap();
    }
    folder.add_copy_edges().unwrap();
    assert_eq!(queued_edge_writes(&folder), [], "the copy holds every line");
    folder.pull().unwrap();
    let written = read(dir.path(), "Note.md").unwrap();
    assert!(written.contains(&format!("marfa_id: {copy}")), "{written}");
    assert!(written.contains(&format!("[[{SHELF}]]")), "{written}");
    (dir, folder, copy)
}

fn sent_edit_of(folder: &Folder, item: &str) -> bool {
    folder
        .core
        .queue()
        .unwrap()
        .iter()
        .any(|write| write.kind == WriteKind::UpdateItem && write.item_id.as_deref() == Some(item))
}

/// The server takes the save sent from `Note.md` as the copy's `version`.
fn answer_save(folder: &Folder, copy: &str, version: i64, body: &str) {
    let conn = folder.core.conn().unwrap();
    conn.execute(
        "UPDATE items SET version = ?2, properties = json_set(properties, '$.body', ?3) WHERE id = ?1",
        rusqlite::params![copy, version, body],
    )
    .unwrap();
    let print = crate::store::item_by_id(&conn, copy)
        .unwrap()
        .and_then(|item| item.fingerprint());
    let mut bound = state::bound_at(&conn, "Note.md").unwrap().unwrap();
    for write in bound.bases.sent_writes() {
        bound.bases.answer(&write, version, print.clone(), None);
    }
    state::bind(&conn, &bound).unwrap();
    conn.execute("DELETE FROM queue", []).unwrap();
    conn.execute("DELETE FROM beneath", []).unwrap();
}

fn add_later_shelf(folder: &Folder, copy: &str) {
    use crate::store;
    let conn = folder.core.conn().unwrap();
    store::upsert_item(
        &conn,
        &store::testing::wire_item(
            LATER_SHELF,
            "core.collection",
            "active",
            "2026-01-01T00:00:00Z",
            serde_json::json!({ "title": LATER_SHELF }),
        ),
        None,
        &Default::default(),
    )
    .unwrap();
    store::upsert_edge(
        &conn,
        &store::testing::wire_edge("e-copy-later", copy, LATER_SHELF, "in-collection"),
    )
    .unwrap();
}

// folder-files/unproven-copy-lines-kept
#[test]
fn an_old_buffers_saves_remove_no_edge_its_copy_inherited_or_took_later() {
    let (dir, folder, copy) = copy_of_buffer(&old_buffer("", "mine\n"));
    add_later_shelf(&folder, &copy);
    folder.pull().unwrap();
    assert!(read(dir.path(), "Note.md").unwrap().contains(LATER_SHELF));
    std::fs::write(dir.path().join("Note.md"), old_buffer("", "mine, more\n")).unwrap();
    folder.scan().unwrap();
    assert!(
        sent_edit_of(&folder, &copy),
        "the save was not sent as an edit of the copy"
    );
    assert_eq!(
        queued_edge_writes(&folder),
        [],
        "an old buffer's save removed an edge the copy inherited from its original"
    );

    answer_save(&folder, &copy, 2, "mine, more\n");
    folder.pull().unwrap();
    std::fs::write(dir.path().join("Note.md"), old_buffer("", "mine, again\n")).unwrap();
    folder.scan().unwrap();
    assert!(sent_edit_of(&folder, &copy), "the second save was not sent");
    assert_eq!(
        queued_edge_writes(&folder),
        [],
        "a later save removed an edge"
    );
}

// folder-files/unproven-copy-lines-kept: the same, saved as an editor does, beside the file and renamed over it.
#[test]
fn an_old_buffer_saved_over_its_file_removes_no_edge_its_copy_inherited() {
    let (dir, folder, copy) = copy_of_buffer(&old_buffer("", "mine\n"));
    let beside = dir.path().join("Note.md.saving");
    std::fs::write(&beside, old_buffer("", "mine, more\n")).unwrap();
    std::fs::rename(&beside, dir.path().join("Note.md")).unwrap();
    folder.scan().unwrap();
    assert!(
        sent_edit_of(&folder, &copy),
        "the save was not sent as an edit of the copy"
    );
    assert_eq!(queued_edge_writes(&folder), []);
}

// The witness: a save of the file the pull wrote, which shows the line, removes the edge when the line is taken out.
#[test]
fn a_save_of_the_pulled_file_without_an_inherited_line_removes_its_edge() {
    use super::test_support::SHELF;
    let (dir, folder, _copy) = copy_of_buffer(&old_buffer("", "mine\n"));
    let written = read(dir.path(), "Note.md").unwrap();
    let dropped: String = written
        .lines()
        .filter(|line| !line.contains(SHELF))
        .map(|line| format!("{line}\n"))
        .collect::<String>()
        .replace("mine\n", "mine, more\n");
    assert_ne!(dropped, written);
    std::fs::write(dir.path().join("Note.md"), &dropped).unwrap();
    folder.scan().unwrap();
    assert_eq!(
        queued_edge_writes(&folder),
        [(
            "delete",
            "e-copy-shelf".to_string(),
            String::new(),
            String::new()
        )]
    );
}

// folder-files/unproven-copy-lines-kept: a line the buffer showed is the person's to take out.
#[test]
fn an_old_buffer_that_showed_a_line_removes_its_edge_when_the_line_is_taken_out() {
    use super::test_support::SHELF;
    let shown = format!("in-collection: \"[[{SHELF}]]\"\n");
    let (dir, folder, copy) = copy_of_buffer(&old_buffer(&shown, "mine\n"));
    std::fs::write(dir.path().join("Note.md"), old_buffer("", "mine, more\n")).unwrap();
    folder.scan().unwrap();
    assert!(sent_edit_of(&folder, &copy));
    assert_eq!(
        queued_edge_writes(&folder),
        [(
            "delete",
            "e-copy-shelf".to_string(),
            String::new(),
            String::new()
        )]
    );
}

// folder-files/unproven-copy-lines-kept: edges move neither version nor fingerprint, so a buffer of the copy's line read before an edge pull never showed it.
#[test]
fn an_edge_line_pulled_into_a_copys_file_under_its_answered_line_disproves_that_line() {
    let run = |later_edge: bool| {
        let (dir, folder, copy) = copy_of_buffer(&old_buffer("", "mine\n"));
        let before = read(dir.path(), "Note.md").unwrap();
        assert!(before.contains("marfa_version: 1\n"), "{before}");
        if later_edge {
            add_later_shelf(&folder, &copy);
        }
        folder.pull().unwrap();
        let after = read(dir.path(), "Note.md").unwrap();
        assert_eq!(after.contains(LATER_SHELF), later_edge, "{after}");
        assert!(after.contains("marfa_version: 1\n"), "{after}");
        let bound = state::bound_at(&folder.core.conn().unwrap(), "Note.md")
            .unwrap()
            .unwrap();
        assert!(
            bound
                .bases
                .held
                .iter()
                .all(|generation| generation.since != bases::Since::Content),
            "the pull wrote the copy's file as new content: {:?}",
            bound.bases
        );
        bound.bases.line_shows_last(1)
    };
    assert!(
        !run(true),
        "a buffer of line 1 read before the edge pull counts as showing its line"
    );
    // The witness: the same pull with no new edge line leaves line 1 proved.
    assert!(run(false));
}
