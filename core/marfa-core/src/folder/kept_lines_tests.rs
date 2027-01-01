use super::held_links_tests::{nothing_found, online_folder};
use super::test_support::{ScannedDir, body_of, changed_elsewhere, id_at, landed, rendered};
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

fn retitled_elsewhere(folder: &Folder, id: &str, title: &str) {
    let conn = folder.core.conn().unwrap();
    conn.execute(
        "UPDATE items SET version = version + 1, properties = json_set(properties, '$.title', ?2) WHERE id = ?1",
        [id, title],
    )
    .unwrap();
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

#[test]
fn a_line_left_as_it_was_means_the_item_it_was_written_for() {
    let (dir, folder, _server) = online_folder(nothing_found());
    save(&dir, "Plan", "", "");
    save(&dir, "One", "child-of: \"[[Plan]]\"\n", "");
    at_rest(&folder, &["Plan.md", "One.md"]);
    let (one, plan) = (id_at(&folder, "One.md"), id_at(&folder, "Plan.md"));
    let old = text(&dir, "One.md");
    retitled_elsewhere(&folder, &plan, "Roadmap");
    folder.pull().unwrap();

    // The file as it was before the pull wrote the new name, and a stranger that has the old one.
    let as_before = |body: &str| {
        let conn = folder.core.conn().unwrap();
        let mut bound = state::bound_at(&conn, "One.md").unwrap().unwrap();
        bound.presentation = Some(document::read(&old).presentation());
        state::bind(&conn, &bound).unwrap();
        std::fs::write(dir.path().join("One.md"), format!("{old}{body}\n")).unwrap();
    };
    save(&dir, "Plan", "", "");
    as_before("more");
    let report = folder.scan().unwrap();
    assert!(report.flagged.is_empty(), "{report:?}");
    let stranger = id_at(&folder, "Plan.md");
    assert_eq!(joined(&folder, &one, &plan), [PARENT_OF]);
    assert!(joined(&folder, &one, &stranger).is_empty());
    assert!(body_of(&folder, "One.md").contains("more"));

    taken_out_elsewhere(&folder, PARENT_OF);
    as_before("more still");
    folder.scan().unwrap();
    assert!(joined(&folder, &one, &plan).is_empty());
    assert!(joined(&folder, &one, &stranger).is_empty());

    // A line that no edge was made for is none that the record settles, in any later edit.
    std::fs::write(
        dir.path().join("One.md"),
        old.replace("[[Plan]]", "[[Nowhere]]"),
    )
    .unwrap();
    folder.scan().unwrap();
    std::fs::write(
        dir.path().join("One.md"),
        format!("{}again\n", old.replace("[[Plan]]", "[[Nowhere]]")),
    )
    .unwrap();
    let report = folder.scan().unwrap();
    assert!(
        report.flagged[0]
            .reason
            .contains("[[Nowhere]] in its child-of line")
    );

    // The witness: a line that was changed is read by the names it has now.
    std::fs::write(
        dir.path().join("One.md"),
        old.replace("[[Plan]]", "[[plan]]"),
    )
    .unwrap();
    folder.scan().unwrap();
    assert_eq!(joined(&folder, &one, &stranger), [PARENT_OF]);
}

#[test]
fn a_pull_that_renames_notes_writes_the_lines_that_name_them() {
    let (dir, folder, _server) = online_folder(nothing_found());
    save(&dir, "A", "about: \"[[B]]\"\n", "");
    save(&dir, "B", "about: \"[[A]]\"\n", "");
    save(&dir, "C", "about: [\"[[A]]\", \"[[B]]\"]\n", "");
    folder.scan().unwrap();
    at_rest(&folder, &["A.md", "B.md", "C.md"]);
    let (a, b) = (id_at(&folder, "A.md"), id_at(&folder, "B.md"));

    rendered();
    folder.pull().unwrap();
    assert_eq!(rendered(), 3, "a pull that renames nothing");

    retitled_elsewhere(&folder, &a, "B");
    retitled_elsewhere(&folder, &b, "New");
    folder.pull().unwrap();
    let of = |id: &str| {
        let bound = state::bound_to_item(&folder.core.conn().unwrap(), id).unwrap();
        text(&dir, &bound.unwrap().path)
    };
    assert!(of(&a).contains("about: [\"[[New]]\"]"), "{}", of(&a));
    assert!(of(&b).contains("about: [\"[[B]]\"]"), "{}", of(&b));
    let both = text(&dir, "C.md");
    assert!(both.contains("[[B]]") && both.contains("[[New]]"), "{both}");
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
    save(&dir, "Second", "", "");
    folder.scan().unwrap();
    save(&dir, "Note", "child-of: \"[[First]]\"\n", "[[First]]");
    std::fs::write(dir.path().join("Plain.txt"), "[[First]]\n").unwrap();
    stopped(&folder);
    let note = id_at(&folder, "Note.md");
    let (first, second) = (id_at(&folder, "First.md"), id_at(&folder, "Second.md"));
    assert!(joined(&folder, &note, &first).is_empty());
    folder.scan().unwrap();
    assert_eq!(joined(&folder, &note, &first), [PARENT_OF, LINK_EDGE]);
    let plain = id_at(&folder, "Plain.txt");
    assert_eq!(joined(&folder, &plain, &first), [LINK_EDGE]);

    // A line that the stopped scan read is still a change after another edit of the note.
    at_rest(&folder, &["First.md", "Second.md", "Note.md"]);
    let at = dir.path().join("Note.md");
    let moved = text(&dir, "Note.md").replace("[[First]]", "[[Second]]");
    std::fs::write(&at, &moved).unwrap();
    stopped(&folder);
    std::fs::write(&at, format!("{moved}more\n")).unwrap();
    folder.scan().unwrap();
    assert_eq!(joined(&folder, &note, &second), [PARENT_OF, LINK_EDGE]);
    assert!(joined(&folder, &note, &first).is_empty());
}

#[test]
fn a_line_whose_new_item_was_refused_stays_flagged_and_is_asked_for_again() {
    let (dir, folder, _server) = online_folder(nothing_found());
    save(&dir, "Top", "", "");
    save(&dir, "Note", "child-of: \"[[Top]]\"\n", "");
    save(&dir, "Kid", "child-of: \"[[Note]]\"\n", "");
    at_rest(&folder, &["Top.md", "Note.md", "Kid.md"]);
    let at = dir.path().join("Note.md");
    std::fs::write(&at, text(&dir, "Note.md").replace("[[Top]]", "[[Kid]]")).unwrap();
    for more in ["", "", "more\n"] {
        std::fs::write(&at, text(&dir, "Note.md") + more).unwrap();
        let report = folder.scan().unwrap();
        let cycle = |flag: &Flagged| flag.reason.contains("edge_cycle");
        assert!(report.flagged.iter().any(cycle), "{report:?}");
        folder.pull().unwrap();
        assert!(text(&dir, "Note.md").contains("[[Kid]]"));
    }

    let kid = text(&dir, "Kid.md").replace("[[Note]]", "[[Top]]");
    std::fs::write(dir.path().join("Kid.md"), kid).unwrap();
    folder.scan().unwrap();
    let report = folder.scan().unwrap();
    assert!(report.flagged.is_empty(), "{report:?}");
    let [note, kid, top] = ["Note.md", "Kid.md", "Top.md"].map(|name| id_at(&folder, name));
    assert_eq!(joined(&folder, &note, &kid), [PARENT_OF]);
    assert!(joined(&folder, &note, &top).is_empty());
}

#[test]
fn a_line_with_a_refused_item_keeps_its_other_item_once_that_has_a_new_title() {
    const SHELVED: &str = "in-collection";
    let (dir, folder, _server) = online_folder(nothing_found());
    let held_as = |title: &str, r#type: &str, version: i64| {
        let id = format!("01a00000-0000-7000-8000-0000000000{title}");
        let fields = serde_json::json!({ "title": title });
        let at = "2026-01-01T00:00:00Z";
        let mut item = crate::store::testing::wire_item(&id, r#type, "active", at, fields);
        item.version = version;
        let conn = folder.core.conn().unwrap();
        crate::store::upsert_item(&conn, &item, None, &Default::default()).unwrap();
        id
    };
    let (shelf, refused) = (
        held_as("c1", "core.collection", 1),
        held_as("c2", "core.note", 1),
    );
    save(
        &dir,
        "Note",
        "in-collection: [\"[[c1]]\", \"[[c2]]\"]\n",
        "",
    );
    let report = folder.scan().unwrap();
    assert!(
        report.flagged[0]
            .reason
            .contains("edge_constraint_violation")
    );
    let note = id_at(&folder, "Note.md");
    assert_eq!(joined(&folder, &note, &shelf), [SHELVED]);

    retitled_elsewhere(&folder, &shelf, "Rack");
    std::fs::write(dir.path().join("Note.md"), text(&dir, "Note.md") + "more\n").unwrap();
    let report = folder.scan().unwrap();
    assert_eq!(report.flagged.len(), 1, "{report:?}");
    assert!(
        report.flagged[0]
            .reason
            .contains("edge_constraint_violation")
    );
    assert_eq!(joined(&folder, &note, &shelf), [SHELVED]);

    held_as("c2", "core.collection", 2);
    let report = folder.scan().unwrap();
    assert!(report.flagged.is_empty(), "{report:?}");
    assert_eq!(joined(&folder, &note, &shelf), [SHELVED]);
    assert_eq!(joined(&folder, &note, &refused), [SHELVED]);
}

// folder-documents/embed-rederived asks for the embeds of the note as `references` edges, as its line has.
#[test]
fn a_line_keeps_its_item_while_a_note_is_read_again_for_its_embeds() {
    let (dir, folder, _server) = online_folder(nothing_found());
    std::fs::write(dir.path().join("photo.png"), b"\x89PNG\r\n\x1a\nphoto").unwrap();
    save(&dir, "Plan", "", "");
    save(&dir, "Note", "references: \"[[Plan]]\"\n", "![](photo.png)");
    at_rest(&folder, &["Plan.md", "Note.md"]);
    let conn = folder.core.conn().unwrap();
    let unread = conn
        .execute("DELETE FROM meta WHERE key = ?1", [scan::EMBEDS_REREAD])
        .unwrap();
    assert_eq!(unread, 1);
    drop(conn);
    std::fs::rename(dir.path().join("Plan.md"), dir.path().join("Road.md")).unwrap();
    let report = folder.scan().unwrap();
    assert!(
        report.renamed == 1 && report.flagged.is_empty(),
        "{report:?}"
    );
    let (note, plan) = (id_at(&folder, "Note.md"), id_at(&folder, "Road.md"));
    assert_eq!(joined(&folder, &note, &plan), [LINK_EDGE]);
}
