use super::held_links_tests::{nothing_found, online_folder};
use super::test_support::{changed_elsewhere, id_at, landed, queued_edge_writes, read};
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
    assert!(!folder.add_copy_edges(&mut Vec::new()).unwrap());
    assert_eq!(queued_edge_writes(&folder), []);
    assert!(
        edges_due(&folder, "Copy.md"),
        "the lines were taken as queued while the file held bytes no scan read"
    );

    // The bytes are back before any scan, so only the flag can still add the line.
    std::fs::write(dir.path().join("Copy.md"), &recorded).unwrap();
    assert!(folder.add_copy_edges(&mut Vec::new()).unwrap());
    assert_eq!(
        queued_edge_writes(&folder),
        [("create", copy, LINK_EDGE.to_string(), shelf)]
    );
    assert!(!edges_due(&folder, "Copy.md"));
}

#[test]
fn a_link_to_no_item_alone_keeps_a_copy_from_neither_its_lines_nor_its_path() {
    for (front, goes_on) in [("", true), ("child-of: \"[[Nobody]]\"\n", false)] {
        let (dir, folder, _server) = online_folder(nothing_found());
        let text = format!("---\ntitle: Copy\n{front}---\nSee [[Shelf]] and [[Nobody]].\n");
        std::fs::write(dir.path().join("Shelf.md"), "shelf\n").unwrap();
        std::fs::write(dir.path().join("Copy.md"), &text).unwrap();
        folder.scan().unwrap();
        landed(&folder, "Shelf.md");
        let copy = landed(&folder, "Copy.md");
        copy_due(&folder, "Copy.md", &text);
        {
            let conn = folder.core.conn().unwrap();
            let mut bound = state::bound_at(&conn, "Copy.md").unwrap().unwrap();
            assert!(bound.held.is_some(), "the witness: its link is flagged");
            bound.bases.placement_due = true;
            state::bind(&conn, &bound).unwrap();
        }
        let kept = folder.withheld().unwrap().contains_key(&copy);
        assert_eq!(kept, goes_on, "{front}");
        folder.add_copy_edges(&mut Vec::new()).unwrap();
        assert_eq!(edges_due(&folder, "Copy.md"), !goes_on, "{front}");
    }
}

#[test]
fn a_pull_leaves_a_file_whose_edge_lines_wait_for_its_copy() {
    let (dir, folder) =
        super::test_support::answered_notes_in(serde_json::json!({ "query": {} }), &["Copy.md"]);
    let item = id_at(&folder, "Copy.md");
    let held =
        read(dir.path(), "Copy.md")
            .unwrap()
            .replacen("---\n", "---\nabout: [\"[[Shelf]]\"]\n", 1);
    copy_due(&folder, "Copy.md", &held);
    changed_elsewhere(&folder, &item, "theirs\n");

    let pulled = folder.pull().unwrap();

    assert_eq!(read(dir.path(), "Copy.md").unwrap(), held, "{pulled:?}");
    assert!(edges_due(&folder, "Copy.md"));
}
