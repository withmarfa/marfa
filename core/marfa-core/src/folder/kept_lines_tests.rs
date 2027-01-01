use super::held_links_tests::{nothing_found, online_folder};
use super::test_support::{ScannedDir, changed_elsewhere, id_at, landed};
use super::*;
use crate::filter::PARENT_OF;

fn joined(folder: &Folder, one: &str, other: &str) -> Vec<String> {
    let mut found: Vec<String> = folder
        .edges_at(one)
        .unwrap()
        .into_iter()
        .filter(|edge| edge.from_id == other || edge.to_id == other)
        .map(|edge| edge.edge_type)
        .collect();
    found.sort();
    found
}

fn taken_out_elsewhere(folder: &Folder, edge_type: &str) {
    let conn = folder.core.conn().unwrap();
    conn.execute("DELETE FROM queue", []).unwrap();
    let gone = conn
        .execute("DELETE FROM edges WHERE edge_type = ?1", [edge_type])
        .unwrap();
    assert!(gone > 0);
}

fn save(dir: &ScannedDir, title: &str, lines: &str, body: &str) {
    std::fs::write(
        dir.path().join(format!("{title}.md")),
        format!("---\ntitle: {title}\n{lines}---\n{body}\n"),
    )
    .unwrap();
}

fn text(dir: &ScannedDir, name: &str) -> String {
    std::fs::read_to_string(dir.path().join(name)).unwrap()
}

// The notes sent, answered and written by a pull, as a folder at rest has them.
fn at_rest(folder: &Folder, names: &[&str]) {
    folder.scan().unwrap();
    for name in names {
        landed(folder, name);
    }
    folder
        .core
        .conn()
        .unwrap()
        .execute("DELETE FROM queue", [])
        .unwrap();
    folder.pull().unwrap();
    folder.scan().unwrap();
}

#[test]
fn a_link_removed_elsewhere_stays_removed_while_another_names_no_note() {
    let (dir, folder, _server) = online_folder(nothing_found());
    save(&dir, "Real", "", "");
    save(
        &dir,
        "Note",
        "child-of: \"[[Real]]\"\n",
        "[[Real]] [[Nowhere]]",
    );
    at_rest(&folder, &["Real.md", "Note.md"]);
    let (note, real) = (id_at(&folder, "Note.md"), id_at(&folder, "Real.md"));
    assert_eq!(joined(&folder, &note, &real), [PARENT_OF, LINK_EDGE]);

    for (removed, left) in [(PARENT_OF, &[LINK_EDGE][..]), (LINK_EDGE, &[])] {
        taken_out_elsewhere(&folder, removed);
        if removed == LINK_EDGE {
            changed_elsewhere(&folder, &note, "[[Nowhere]]\n");
        }
        folder.scan().unwrap();
        assert_eq!(joined(&folder, &note, &real), left);
    }
    folder.pull().unwrap();
    assert!(!text(&dir, "Note.md").contains("Real"));

    // The witness: the same scan makes the edge of the link that the file never had one for.
    save(&dir, "Nowhere", "", "");
    folder.scan().unwrap();
    let nowhere = id_at(&folder, "Nowhere.md");
    assert_eq!(joined(&folder, &note, &nowhere), [LINK_EDGE]);
    assert!(joined(&folder, &note, &real).is_empty());
}

#[cfg(debug_assertions)]
#[test]
fn a_scan_stopped_before_it_makes_the_edges_of_a_note_leaves_them_to_the_next_one() {
    let stopped = |folder: &Folder| {
        let _stop = crate::fault::fail_on_this_thread("folder-scan-edges");
        folder.scan().unwrap_err();
    };
    let (dir, folder, _server) = online_folder(nothing_found());
    save(&dir, "First", "", "");
    folder.scan().unwrap();
    save(&dir, "Note", "child-of: \"[[First]]\"\n", "[[First]]");
    std::fs::write(dir.path().join("Plain.txt"), "[[First]]\n").unwrap();
    stopped(&folder);
    let note = id_at(&folder, "Note.md");
    let first = id_at(&folder, "First.md");
    assert!(joined(&folder, &note, &first).is_empty());
    folder.scan().unwrap();
    assert_eq!(joined(&folder, &note, &first), [PARENT_OF, LINK_EDGE]);
    let plain = id_at(&folder, "Plain.txt");
    assert_eq!(joined(&folder, &plain, &first), [LINK_EDGE]);
}
