use super::judge::Judging;
use super::test_support::{SHELF, changed_elsewhere, folder_beside_shelves, read};
use super::*;
use crate::model::WriteKind;

const NOTE: &str = "01a00000-0000-7000-8000-0000000000d1";
const SHELF2: &str = "01a00000-0000-7000-8000-0000000000b3";
const EDGE: &str = "01a00000-0000-7000-8000-0000000000e1";
const EDGE2: &str = "01a00000-0000-7000-8000-0000000000e2";

fn creates_to(folder: &Folder, to: &str) -> usize {
    folder
        .core
        .queue()
        .unwrap()
        .iter()
        .filter(|row| row.kind == WriteKind::CreateEdge && row.to_id.as_deref() == Some(to))
        .count()
}

fn deletes_of(folder: &Folder, edge: &str) -> usize {
    folder
        .core
        .queue()
        .unwrap()
        .iter()
        .filter(|row| row.kind == WriteKind::DeleteEdge && row.edge_id.as_deref() == Some(edge))
        .count()
}

fn tag_adds(folder: &Folder, tag: &str) -> usize {
    folder
        .core
        .queue()
        .unwrap()
        .iter()
        .filter(|row| row.kind == WriteKind::AddTag && row.tag.as_deref() == Some(tag))
        .count()
}

fn forget_queue(folder: &Folder) {
    folder
        .core
        .conn()
        .unwrap()
        .execute("DELETE FROM queue", [])
        .unwrap();
}

fn hold_for_judging(folder: &Folder, path: &str) {
    let conn = folder.core.conn().unwrap();
    let mut bound = state::bound_at(&conn, path).unwrap().unwrap();
    bound.held = Some(super::judge::unproven_hold());
    state::bind(&conn, &bound).unwrap();
}

fn tagged_elsewhere(folder: &Folder, item_id: &str, tags: &[&str]) {
    let conn = folder.core.conn().unwrap();
    conn.execute("DELETE FROM tags WHERE item_id = ?1", [item_id])
        .unwrap();
    for (position, tag) in tags.iter().enumerate() {
        conn.execute(
            "INSERT INTO tags (item_id, tag, position) VALUES (?1, ?2, ?3)",
            rusqlite::params![item_id, tag, position as i64],
        )
        .unwrap();
    }
}

fn add_edge(folder: &Folder, id: &str, to: &str) {
    crate::store::upsert_edge(
        &folder.core.conn().unwrap(),
        &crate::store::testing::wire_edge(id, NOTE, to, "in-collection"),
    )
    .unwrap();
}

fn setup() -> (super::test_support::ScannedDir, Folder) {
    let (dir, folder) = folder_beside_shelves(serde_json::json!({ "query": {} }));
    {
        let conn = folder.core.conn().unwrap();
        use crate::store::{self, meta_set};
        meta_set(&conn, store::META_EVENT_CURSOR, "10").unwrap();
        meta_set(&conn, crate::reach::FENCE, crate::scripted::FENCE).unwrap();
        meta_set(&conn, store::META_INSTANCE_ID, crate::scripted::INSTANCE).unwrap();
        meta_set(
            &conn,
            store::META_SLICE_TYPES,
            "[\"core.note\",\"core.collection\"]",
        )
        .unwrap();
        meta_set(&conn, store::META_SLICE_TIER, "library").unwrap();
        crate::store::upsert_item(
            &conn,
            &crate::store::testing::wire_item(
                SHELF2,
                "core.collection",
                "active",
                "2026-01-01T00:00:00Z",
                serde_json::json!({ "title": SHELF2 }),
            ),
            None,
            &Default::default(),
        )
        .unwrap();
        crate::store::put_server_item(
            &conn,
            &crate::store::testing::note(NOTE, "n", "first\n", "2026-01-01T00:00:00Z"),
            None,
            &marfa_rules::catalog::Catalog::empty(),
        )
        .unwrap();
    }
    add_edge(&folder, EDGE, SHELF);
    folder.pull().unwrap();
    (dir, folder)
}

// A pull drops an edge and writes version 2; another client adds an edge under version 2; a buffer from
// version 1 is saved, then saved again with the item's text, which is held and judged.
fn judged_second_save(dir: &std::path::Path, folder: &Folder) -> (String, usize, Vec<Flagged>) {
    let stale = read(dir, "n.md").expect("the pull wrote the file");
    assert!(stale.contains(SHELF), "{stale}");
    crate::store::delete_edge(&folder.core.conn().unwrap(), EDGE).unwrap();
    changed_elsewhere(folder, NOTE, "second\n");
    folder.pull().unwrap();
    let before_added = read(dir, "n.md").unwrap();
    assert!(!before_added.contains(SHELF), "{before_added}");
    add_edge(folder, EDGE2, SHELF2);
    folder.pull().unwrap();
    let with_added = read(dir, "n.md").unwrap();
    assert!(
        with_added.contains(SHELF2) && with_added.contains("marfa_version: 2"),
        "{with_added}"
    );

    std::fs::write(dir.join("n.md"), &stale).unwrap();
    folder.scan().unwrap();
    assert_eq!(
        creates_to(folder, SHELF),
        0,
        "the first save made the dropped edge again"
    );

    std::fs::write(dir.join("n.md"), stale.replace("first\n", "second\n")).unwrap();
    forget_queue(folder);
    hold_for_judging(folder, "n.md");
    let mut flagged = Vec::new();
    folder
        .judge_held(true, &mut flagged, &mut Judging::default())
        .unwrap();
    (before_added, creates_to(folder, SHELF), flagged)
}

#[test]
fn judging_a_stale_save_makes_no_edge_a_pull_dropped() {
    let (dir, folder) = setup();
    let (_, remade, flagged) = judged_second_save(dir.path(), &folder);
    assert_eq!(remade, 0, "judging made again the edge a pull dropped");
    assert!(
        flagged
            .iter()
            .any(|file| file.flag == "behind" && file.reason.contains("” link to “")),
        "{flagged:?}"
    );
}

#[test]
fn after_judging_a_buffer_read_before_an_edge_was_added_deletes_no_edge() {
    let (dir, folder) = setup();
    let (before_added, _, _) = judged_second_save(dir.path(), &folder);
    {
        let conn = folder.core.conn().unwrap();
        conn.execute("DELETE FROM queue", []).unwrap();
        let _ = crate::store::delete_edge(&conn, EDGE);
    }
    folder.scan().unwrap();
    folder.pull().unwrap();
    forget_queue(&folder);
    // The witness: the edge is on the item, so the buffer's lack of its line could delete it.
    assert!(read(dir.path(), "n.md").unwrap().contains(SHELF2));
    std::fs::write(dir.path().join("n.md"), &before_added).unwrap();
    let report = folder.scan().unwrap();
    assert_eq!(
        deletes_of(&folder, EDGE2),
        0,
        "a buffer that never showed the edge deleted it: {:?}",
        report.flagged
    );
    assert!(
        report
            .flagged
            .iter()
            .any(|flagged| flagged.flag == "behind"),
        "{:?}",
        report.flagged
    );
}

#[test]
fn an_item_that_leaves_and_returns_keeps_what_a_buffer_read_before_could_show() {
    let (dir, folder) = setup();
    let stale = read(dir.path(), "n.md").unwrap();
    state::unbind(&folder.core.conn().unwrap(), "n.md").unwrap();
    std::fs::remove_file(dir.path().join("n.md")).unwrap();
    add_edge(&folder, EDGE2, SHELF2);
    folder.pull().unwrap();
    forget_queue(&folder);
    std::fs::write(dir.path().join("n.md"), &stale).unwrap();
    folder.scan().unwrap();
    assert_eq!(deletes_of(&folder, EDGE2), 0);
}

#[test]
fn a_binding_with_no_record_in_between_loses_nothing() {
    let (dir, folder) = setup();
    let stale = read(dir.path(), "n.md").unwrap();
    {
        let conn = folder.core.conn().unwrap();
        let mut bound = state::bound_at(&conn, "n.md").unwrap().unwrap();
        state::unbind(&conn, "n.md").unwrap();
        bound.path = "other.md".into();
        bound.bases = super::bases::Bases::fresh();
        bound.lines = Vec::new();
        state::bind(&conn, &bound).unwrap();
        state::unbind(&conn, "other.md").unwrap();
    }
    std::fs::remove_file(dir.path().join("n.md")).unwrap();
    add_edge(&folder, EDGE2, SHELF2);
    folder.pull().unwrap();
    forget_queue(&folder);
    std::fs::write(dir.path().join("n.md"), &stale).unwrap();
    folder.scan().unwrap();
    assert_eq!(deletes_of(&folder, EDGE2), 0);
}

// The binding ends after a pull dropped a line, and the file comes back showing it with the item's text.
#[test]
fn a_readopted_file_makes_no_edge_a_pull_dropped() {
    let (dir, folder) = setup();
    let stale = read(dir.path(), "n.md").unwrap();
    crate::store::delete_edge(&folder.core.conn().unwrap(), EDGE).unwrap();
    changed_elsewhere(&folder, NOTE, "second\n");
    folder.pull().unwrap();
    {
        let conn = folder.core.conn().unwrap();
        state::unbind(&conn, "n.md").unwrap();
        conn.execute("DELETE FROM queue", []).unwrap();
    }
    std::fs::remove_file(dir.path().join("n.md")).unwrap();
    let back = stale.replace("first\n", "second\n");
    assert!(
        back.contains(SHELF) && back.contains("marfa_version: 1"),
        "{back}"
    );
    std::fs::write(dir.path().join("n.md"), &back).unwrap();
    folder.scan().unwrap();
    folder
        .judge_held(true, &mut Vec::new(), &mut Judging::default())
        .unwrap();
    assert_eq!(
        state::bound_at(&folder.core.conn().unwrap(), "n.md")
            .unwrap()
            .map(|bound| bound.item_id),
        Some(NOTE.to_string()),
        "the file was judged as its item"
    );
    assert_eq!(
        creates_to(&folder, SHELF),
        0,
        "re-adopting the file made the dropped edge again"
    );
}

// Another client removes a tag and the pull writes the file without it; a buffer read before then is judged.
#[test]
fn judging_a_stale_save_adds_no_tag_a_pull_dropped() {
    let (dir, folder) = setup();
    tagged_elsewhere(&folder, NOTE, &["kept", "gone"]);
    changed_elsewhere(&folder, NOTE, "second\n");
    folder.pull().unwrap();
    let stale = read(dir.path(), "n.md").unwrap();
    assert!(stale.contains("gone"), "{stale}");
    tagged_elsewhere(&folder, NOTE, &["kept"]);
    changed_elsewhere(&folder, NOTE, "third\n");
    folder.pull().unwrap();
    assert!(!read(dir.path(), "n.md").unwrap().contains("gone"));

    std::fs::write(
        dir.path().join("n.md"),
        stale.replace("second\n", "third\n"),
    )
    .unwrap();
    forget_queue(&folder);
    hold_for_judging(&folder, "n.md");
    let mut flagged = Vec::new();
    folder
        .judge_held(true, &mut flagged, &mut Judging::default())
        .unwrap();
    assert_eq!(
        state::bound_at(&folder.core.conn().unwrap(), "n.md")
            .unwrap()
            .and_then(|bound| bound.held),
        None,
        "the file was judged as its item"
    );
    assert_eq!(
        tag_adds(&folder, "gone"),
        0,
        "judging added again a tag a pull dropped"
    );
    assert!(
        flagged
            .iter()
            .any(|file| file.flag == "behind" && file.reason.contains("the tag “gone”")),
        "{flagged:?}"
    );
}

// The witness for the test above: a tag no pull dropped is added by judging.
#[test]
fn judging_a_save_adds_a_tag_the_file_shows_that_no_pull_dropped() {
    let (dir, folder) = setup();
    tagged_elsewhere(&folder, NOTE, &["kept"]);
    changed_elsewhere(&folder, NOTE, "second\n");
    folder.pull().unwrap();
    let file = read(dir.path(), "n.md").unwrap();
    let typed = file.replace("tags: [\"kept\"]", "tags: [\"kept\", \"typed\"]");
    assert_ne!(file, typed);
    std::fs::write(dir.path().join("n.md"), typed).unwrap();
    forget_queue(&folder);
    hold_for_judging(&folder, "n.md");
    folder
        .judge_held(true, &mut Vec::new(), &mut Judging::default())
        .unwrap();
    assert_eq!(tag_adds(&folder, "typed"), 1);
}

// A file still naming the original, kept as a conflicted copy, shows a line a pull took out of the original's file.
#[test]
fn a_copy_takes_no_line_its_originals_record_shows_a_pull_took_out() {
    const COPY: &str = "01a00000-0000-7000-8000-0000000000c1";
    let (dir, folder) = setup();
    let stale = read(dir.path(), "n.md").unwrap();
    assert!(stale.contains(SHELF), "{stale}");
    crate::store::delete_edge(&folder.core.conn().unwrap(), EDGE).unwrap();
    changed_elsewhere(&folder, NOTE, "second\n");
    folder.pull().unwrap();
    assert!(!read(dir.path(), "n.md").unwrap().contains(SHELF));
    {
        let conn = folder.core.conn().unwrap();
        crate::store::put_server_item(
            &conn,
            &crate::store::testing::note(COPY, "c", "first, mine\n", "2026-01-01T00:00:00Z"),
            None,
            &marfa_rules::catalog::Catalog::empty(),
        )
        .unwrap();
    }
    let kept = stale.replace("first\n", "first, mine\n");
    std::fs::write(dir.path().join("c.md"), &kept).unwrap();
    {
        let conn = folder.core.conn().unwrap();
        let mut bound = state::bound_at(&conn, "n.md").unwrap().unwrap();
        bound.path = "c.md".into();
        bound.item_id = COPY.into();
        bound.content_hash = state::hash(kept.as_bytes());
        bound.links = Vec::new();
        bound.lines = Vec::new();
        bound.bases = super::bases::Bases::fresh();
        bound.bases.copy_of = Some(NOTE.into());
        bound.bases.edges_due = true;
        state::bind(&conn, &bound).unwrap();
        conn.execute("DELETE FROM queue", []).unwrap();
    }
    let mut flagged = Vec::new();
    folder.add_copy_edges(&mut flagged).unwrap();
    assert_eq!(
        creates_to(&folder, SHELF),
        0,
        "the copy took a line a pull took out of its original's file"
    );
    assert!(
        flagged
            .iter()
            .any(|file| file.path == "c.md" && file.reason.contains("” link to “")),
        "{flagged:?}"
    );
}

// The witness for the test above: a line the original's file never lost is the copy's.
#[test]
fn a_copy_takes_a_line_its_file_shows_that_no_pull_took_out() {
    const COPY: &str = "01a00000-0000-7000-8000-0000000000c1";
    let (dir, folder) = setup();
    let stale = read(dir.path(), "n.md").unwrap();
    {
        let conn = folder.core.conn().unwrap();
        crate::store::put_server_item(
            &conn,
            &crate::store::testing::note(COPY, "c", "first, mine\n", "2026-01-01T00:00:00Z"),
            None,
            &marfa_rules::catalog::Catalog::empty(),
        )
        .unwrap();
    }
    let kept = stale.replace("first\n", "first, mine\n");
    std::fs::write(dir.path().join("c.md"), &kept).unwrap();
    {
        let conn = folder.core.conn().unwrap();
        let mut bound = state::bound_at(&conn, "n.md").unwrap().unwrap();
        bound.path = "c.md".into();
        bound.item_id = COPY.into();
        bound.content_hash = state::hash(kept.as_bytes());
        bound.links = Vec::new();
        bound.lines = Vec::new();
        bound.bases = super::bases::Bases::fresh();
        bound.bases.copy_of = Some(NOTE.into());
        bound.bases.edges_due = true;
        state::bind(&conn, &bound).unwrap();
        conn.execute("DELETE FROM queue", []).unwrap();
    }
    folder.add_copy_edges(&mut Vec::new()).unwrap();
    assert_eq!(creates_to(&folder, SHELF), 1);
}

fn tag_removals(folder: &Folder, tag: &str) -> usize {
    folder
        .core
        .queue()
        .unwrap()
        .iter()
        .filter(|row| row.kind == WriteKind::RemoveTag && row.tag.as_deref() == Some(tag))
        .count()
}

// The item leaves the folder, another client changes it at the same version, and it comes back; then `stale` is saved.
fn leave_and_return(
    dir: &std::path::Path,
    folder: &Folder,
    stale: &str,
    meanwhile: impl FnOnce(&Folder),
) -> Vec<Flagged> {
    away_and_back(dir, folder, meanwhile);
    let back = read(dir, "n.md").unwrap();
    assert_eq!(
        back.lines().find(|line| line.starts_with("marfa_version")),
        stale.lines().find(|line| line.starts_with("marfa_version")),
        "{back}"
    );
    std::fs::write(dir.join("n.md"), stale).unwrap();
    folder.scan().unwrap().flagged
}

fn away_and_back(dir: &std::path::Path, folder: &Folder, meanwhile: impl FnOnce(&Folder)) {
    state::unbind(&folder.core.conn().unwrap(), "n.md").unwrap();
    std::fs::remove_file(dir.join("n.md")).unwrap();
    meanwhile(folder);
    folder.pull().unwrap();
    forget_queue(folder);
}

// A file from elsewhere names an item this folder never wrote, and judging binds it.
fn judged_from_elsewhere(dir: &std::path::Path, folder: &Folder) {
    {
        let conn = folder.core.conn().unwrap();
        state::unbind(&conn, "n.md").unwrap();
        conn.execute("DELETE FROM folder_shown", []).unwrap();
        conn.execute("DELETE FROM queue", []).unwrap();
    }
    let file = read(dir, "n.md").unwrap();
    std::fs::remove_file(dir.join("n.md")).unwrap();
    std::fs::write(dir.join("n.md"), file).unwrap();
    folder.scan().unwrap();
    folder
        .judge_held(true, &mut Vec::new(), &mut Judging::default())
        .unwrap();
    assert_eq!(
        state::bound_at(&folder.core.conn().unwrap(), "n.md")
            .unwrap()
            .map(|bound| bound.item_id),
        Some(NOTE.to_string()),
        "the file was judged as its item"
    );
}

#[test]
fn an_upgraded_item_that_leaves_and_returns_deletes_no_edge_its_old_buffer_never_showed() {
    let (dir, folder) = setup();
    upgraded(&folder);
    let stale = read(dir.path(), "n.md").unwrap();
    let flagged = leave_and_return(dir.path(), &folder, &stale, |folder| {
        add_edge(folder, EDGE2, SHELF2)
    });
    assert_eq!(
        deletes_of(&folder, EDGE2),
        0,
        "the old buffer deleted an edge it never showed"
    );
    assert!(
        flagged
            .iter()
            .any(|file| file.flag == "behind" && file.reason.contains("” link to “")),
        "{flagged:?}"
    );
}

#[test]
fn an_item_judging_bound_that_leaves_and_returns_deletes_no_edge_its_old_buffer_never_showed() {
    let (dir, folder) = setup();
    judged_from_elsewhere(dir.path(), &folder);
    let stale = read(dir.path(), "n.md").unwrap();
    let flagged = leave_and_return(dir.path(), &folder, &stale, |folder| {
        add_edge(folder, EDGE2, SHELF2)
    });
    assert_eq!(
        deletes_of(&folder, EDGE2),
        0,
        "the old buffer deleted an edge it never showed"
    );
    assert!(
        flagged
            .iter()
            .any(|file| file.flag == "behind" && file.reason.contains("” link to “")),
        "{flagged:?}"
    );
}

#[test]
fn an_item_judging_bound_that_leaves_and_returns_removes_no_tag_its_old_buffer_never_showed() {
    let (dir, folder) = setup();
    tagged_elsewhere(&folder, NOTE, &["a"]);
    changed_elsewhere(&folder, NOTE, "second\n");
    folder.pull().unwrap();
    judged_from_elsewhere(dir.path(), &folder);
    let stale = read(dir.path(), "n.md").unwrap();
    assert!(!stale.contains("\"b\""), "{stale}");
    let flagged = leave_and_return(dir.path(), &folder, &stale, |folder| {
        tagged_elsewhere(folder, NOTE, &["a", "b"])
    });
    assert_eq!(
        tag_removals(&folder, "b"),
        0,
        "the old buffer removed a tag it never showed"
    );
    assert!(
        flagged
            .iter()
            .any(|file| file.flag == "behind" && file.reason.contains("the tag “b”")),
        "{flagged:?}"
    );
}

// The witness for the three above: a buffer read after the item came back removes what it takes out.
#[test]
fn a_buffer_read_after_its_item_came_back_removes_the_edge_and_tag_it_takes_out() {
    let (dir, folder) = setup();
    tagged_elsewhere(&folder, NOTE, &["a"]);
    changed_elsewhere(&folder, NOTE, "second\n");
    folder.pull().unwrap();
    judged_from_elsewhere(dir.path(), &folder);
    away_and_back(dir.path(), &folder, |folder| {
        add_edge(folder, EDGE2, SHELF2);
        tagged_elsewhere(folder, NOTE, &["a", "b"]);
    });
    changed_elsewhere(&folder, NOTE, "third\n");
    folder.pull().unwrap();
    forget_queue(&folder);
    let back = read(dir.path(), "n.md").unwrap();
    assert!(back.contains(SHELF2) && back.contains("\"b\""), "{back}");
    let taken = back
        .lines()
        .filter(|line| !line.contains(SHELF2))
        .map(|line| line.replace(", \"b\"", ""))
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    assert!(
        !taken.contains("\"b\"") && !taken.contains(SHELF2),
        "{taken}"
    );
    std::fs::write(dir.path().join("n.md"), taken).unwrap();
    folder.scan().unwrap();
    assert_eq!(deletes_of(&folder, EDGE2), 1);
    assert_eq!(tag_removals(&folder, "b"), 1);
}

const COPY: &str = "01a00000-0000-7000-8000-0000000000c1";

// `snapshot` is what the copy keeps of the note's record when it is asked for.
fn ask_copy(folder: &Folder, snapshot: Option<shown::EdgeRecord>) {
    shown::keep(
        &folder.core.conn().unwrap(),
        COPY,
        &shown::Shown {
            original: snapshot,
            ..shown::Shown::default()
        },
    )
    .unwrap();
}

// `stale`, kept as a conflicted copy of the note asked for with `ask_copy`, which has landed.
fn bound_as_copy(folder: &Folder, dir: &std::path::Path, stale: &str) {
    let conn = folder.core.conn().unwrap();
    crate::store::put_server_item(
        &conn,
        &crate::store::testing::note(COPY, "c", "first, mine\n", "2026-01-01T00:00:00Z"),
        None,
        &marfa_rules::catalog::Catalog::empty(),
    )
    .unwrap();
    let kept = stale.replace("first\n", "first, mine\n");
    std::fs::write(dir.join("c.md"), &kept).unwrap();
    let mut bound = state::bound_to_item(&conn, NOTE).unwrap().unwrap();
    bound.path = "c.md".into();
    bound.item_id = COPY.into();
    bound.content_hash = state::hash(kept.as_bytes());
    bound.links = Vec::new();
    bound.lines = Vec::new();
    bound.bases = super::bases::Bases::fresh();
    bound.bases.copy_of = Some(NOTE.into());
    bound.bases.edges_due = true;
    state::bind(&conn, &bound).unwrap();
    conn.execute("DELETE FROM queue", []).unwrap();
}

fn original_snapshot(folder: &Folder, line: i64) -> shown::EdgeRecord {
    shown::shown(&folder.core.conn().unwrap(), NOTE)
        .unwrap()
        .and_then(|shown| shown.edges)
        .unwrap()
        .snapshot(Some(line))
}

// A pull writes version 2, taking the note's `SHELF` line out where `taken_out`; a buffer at version 1 showing it becomes a copy, and the note is purged before the copy lands.
fn copied_then_purged(taken_out: bool) -> (Folder, Vec<Flagged>) {
    let (dir, folder) = setup();
    let stale = read(dir.path(), "n.md").unwrap();
    if taken_out {
        crate::store::delete_edge(&folder.core.conn().unwrap(), EDGE).unwrap();
    }
    changed_elsewhere(&folder, NOTE, "second\n");
    folder.pull().unwrap();
    let snapshot = original_snapshot(&folder, 1);
    assert_eq!(
        snapshot.at(Some(1)),
        None,
        "the note's record proves no line 1"
    );
    ask_copy(&folder, Some(snapshot));
    bound_as_copy(&folder, dir.path(), &stale);
    crate::store::purge_item(&folder.core.conn().unwrap(), NOTE).unwrap();
    assert_eq!(
        shown::shown(&folder.core.conn().unwrap(), NOTE).unwrap(),
        None
    );
    let mut flagged = Vec::new();
    folder.add_copy_edges(&mut flagged).unwrap();
    (folder, flagged)
}

#[test]
fn a_copy_takes_no_line_a_pull_took_out_of_its_originals_file_after_the_original_is_purged() {
    let (folder, flagged) = copied_then_purged(true);
    assert_eq!(
        creates_to(&folder, SHELF),
        0,
        "the copy took a line a pull took out of its purged original's file"
    );
    assert!(
        flagged
            .iter()
            .any(|file| file.path == "c.md" && file.reason.contains("” link to “")),
        "{flagged:?}"
    );
}

// The witness for the test above: a line no pull took out of the original's file is the copy's after the purge.
#[test]
fn a_copy_takes_a_line_no_pull_took_out_of_its_purged_originals_file() {
    let (folder, _) = copied_then_purged(false);
    assert_eq!(creates_to(&folder, SHELF), 1);
}

// The copy kept the note's record proving the buffer's line; a pull then takes the line out under that line, and the copy lands.
fn copied_then_taken_out(taken_out: bool) -> (Folder, Vec<Flagged>) {
    copied_then_taken_out_and(taken_out, false)
}

fn copied_then_taken_out_and(taken_out: bool, purged: bool) -> (Folder, Vec<Flagged>) {
    let (dir, folder) = setup();
    let stale = read(dir.path(), "n.md").unwrap();
    let snapshot = original_snapshot(&folder, 1);
    assert!(snapshot.at(Some(1)).is_some(), "the snapshot proves line 1");
    ask_copy(&folder, Some(snapshot));
    if taken_out {
        crate::store::delete_edge(&folder.core.conn().unwrap(), EDGE).unwrap();
        folder.pull().unwrap();
        let back = read(dir.path(), "n.md").unwrap();
        assert!(
            !back.contains(SHELF) && back.contains("marfa_version: 1"),
            "{back}"
        );
    }
    bound_as_copy(&folder, dir.path(), &stale);
    if purged {
        crate::store::purge_item(&folder.core.conn().unwrap(), NOTE).unwrap();
    }
    let mut flagged = Vec::new();
    folder.add_copy_edges(&mut flagged).unwrap();
    (folder, flagged)
}

// folder-files/unproven-adds-taken-out: a copy keeps its original's record as it stood at the ask, so neither a later removal from the original nor a purge changes what it takes.
#[test]
fn a_copy_takes_the_lines_its_originals_record_showed_at_the_ask_whatever_happens_to_the_original_after()
 {
    let (untouched, _) = copied_then_taken_out(false);
    assert_eq!(creates_to(&untouched, SHELF), 1);
    let (taken_out, _) = copied_then_taken_out(true);
    assert_eq!(
        creates_to(&taken_out, SHELF),
        1,
        "a removal from the original after the ask reached the copy"
    );
    let (purged, _) = copied_then_taken_out_and(true, true);
    assert_eq!(
        creates_to(&purged, SHELF),
        1,
        "the original's purge changed what the copy takes"
    );
}

// A pull takes the note's `SHELF` line out as it writes version 2; a buffer at version 2, which never showed the line, adds it and becomes a copy.
fn added_at_the_proven_line(purged: bool) -> Folder {
    let (dir, folder) = setup();
    let first = read(dir.path(), "n.md").unwrap();
    crate::store::delete_edge(&folder.core.conn().unwrap(), EDGE).unwrap();
    changed_elsewhere(&folder, NOTE, "second\n");
    folder.pull().unwrap();
    let snapshot = original_snapshot(&folder, 2);
    assert!(snapshot.at(Some(2)).is_some(), "the snapshot proves line 2");
    assert!(snapshot.dropped().iter().any(|line| line.other == SHELF));
    let added = first.replace("marfa_version: 1", "marfa_version: 2");
    assert!(
        added.contains("marfa_version: 2") && added.contains(SHELF),
        "{added}"
    );
    ask_copy(&folder, Some(snapshot));
    bound_as_copy(&folder, dir.path(), &added);
    if purged {
        crate::store::purge_item(&folder.core.conn().unwrap(), NOTE).unwrap();
    }
    folder.add_copy_edges(&mut Vec::new()).unwrap();
    folder
}

// folder-files/unproven-adds-taken-out: at the line its snapshot proves, a copy counts only a line taken out under that line, whether or not its original is purged.
#[test]
fn a_copy_takes_a_line_its_buffer_added_at_the_proven_line_while_its_original_lives() {
    assert_eq!(creates_to(&added_at_the_proven_line(false), SHELF), 1);
}

#[test]
fn a_copy_takes_a_line_its_buffer_added_at_the_proven_line_once_its_original_is_purged() {
    assert_eq!(creates_to(&added_at_the_proven_line(true), SHELF), 1);
}

// What the store's upgrade from schema 21 finds and does: tag records only, then the upgrade step.
fn upgraded(folder: &Folder) {
    let conn = folder.core.conn().unwrap();
    conn.execute(
        "UPDATE folder_shown SET record = json_remove(record, '$.edges', '$.original')",
        [],
    )
    .unwrap();
    shown::upgrade(&conn).unwrap();
}

fn without_line(text: &str, other: &str) -> String {
    let taken = text
        .lines()
        .filter(|line| !line.contains(other))
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    assert!(!taken.contains(other), "{taken}");
    taken
}

// folder-documents/upgraded-lines-proven
#[test]
fn a_buffer_read_after_the_upgrade_removes_the_link_it_takes_out_at_once() {
    let (dir, folder) = setup();
    upgraded(&folder);
    let fresh = read(dir.path(), "n.md").unwrap();
    std::fs::write(dir.path().join("n.md"), without_line(&fresh, SHELF)).unwrap();
    let flagged = folder.scan().unwrap().flagged;
    assert_eq!(deletes_of(&folder, EDGE), 1, "{flagged:?}");
    assert!(
        !flagged.iter().any(|file| file.flag == "behind"),
        "{flagged:?}"
    );
}

// folder-documents/upgraded-unbound-floor: the item left the folder before the upgrade, so no binding gave it a record.
#[test]
fn an_item_away_at_the_upgrade_that_comes_back_loses_no_link_or_tag_its_old_buffer_never_showed() {
    let (dir, folder) = setup();
    let stale = read(dir.path(), "n.md").unwrap();
    {
        let conn = folder.core.conn().unwrap();
        state::unbind(&conn, "n.md").unwrap();
        conn.execute("DELETE FROM folder_shown", []).unwrap();
    }
    std::fs::remove_file(dir.path().join("n.md")).unwrap();
    upgraded(&folder);
    add_edge(&folder, EDGE2, SHELF2);
    tagged_elsewhere(&folder, NOTE, &["k9"]);
    folder.pull().unwrap();
    forget_queue(&folder);
    let back = read(dir.path(), "n.md").unwrap();
    assert!(
        back.contains(SHELF2) && back.contains("k9") && back.contains("marfa_version: 1"),
        "{back}"
    );
    std::fs::write(dir.path().join("n.md"), &stale).unwrap();
    let flagged = folder.scan().unwrap().flagged;
    assert_eq!(
        deletes_of(&folder, EDGE2),
        0,
        "the old buffer deleted a link it never showed"
    );
    assert_eq!(
        tag_removals(&folder, "k9"),
        0,
        "the old buffer removed a tag it never showed"
    );
    for named in ["” link to “", "the tag “k9”"] {
        assert!(
            flagged
                .iter()
                .any(|file| file.flag == "behind" && file.reason.contains(named)),
            "{named}: {flagged:?}"
        );
    }
}

// The witness for the test above: an item made after the upgrade proves the line its first pull writes.
#[test]
fn an_item_made_after_the_upgrade_proves_the_line_its_first_pull_writes() {
    const LATER: &str = "01a00000-0000-7000-8000-0000000000d2";
    let (dir, folder) = setup();
    upgraded(&folder);
    {
        let conn = folder.core.conn().unwrap();
        crate::store::put_server_item(
            &conn,
            &crate::store::testing::note(LATER, "m", "later\n", &crate::store::now_iso()),
            None,
            &marfa_rules::catalog::Catalog::empty(),
        )
        .unwrap();
        crate::store::upsert_edge(
            &conn,
            &crate::store::testing::wire_edge(EDGE2, LATER, SHELF2, "in-collection"),
        )
        .unwrap();
    }
    folder.pull().unwrap();
    forget_queue(&folder);
    let first = read(dir.path(), "m.md").expect("the pull wrote the file");
    std::fs::write(dir.path().join("m.md"), without_line(&first, SHELF2)).unwrap();
    let flagged = folder.scan().unwrap().flagged;
    assert_eq!(deletes_of(&folder, EDGE2), 1, "{flagged:?}");
}

// Under version line 2 a pull takes SHELF out of the note's file and, when `again`, writes it back and takes it
// out once more. A buffer at line 1 showing SHELF becomes a copy between the write-back and the last removal.
fn copied_between_removals(again: bool) -> usize {
    let (dir, folder) = setup();
    let stale = read(dir.path(), "n.md").unwrap();
    changed_elsewhere(&folder, NOTE, "second\n");
    folder.pull().unwrap();
    if again {
        crate::store::delete_edge(&folder.core.conn().unwrap(), EDGE).unwrap();
        folder.pull().unwrap();
        add_edge(&folder, EDGE, SHELF);
        folder.pull().unwrap();
        assert!(read(dir.path(), "n.md").unwrap().contains(SHELF));
    }
    ask_copy(&folder, Some(original_snapshot(&folder, 1)));
    crate::store::delete_edge(&folder.core.conn().unwrap(), EDGE).unwrap();
    folder.pull().unwrap();
    assert!(!read(dir.path(), "n.md").unwrap().contains(SHELF));
    bound_as_copy(&folder, dir.path(), &stale);
    folder.add_copy_edges(&mut Vec::new()).unwrap();
    creates_to(&folder, SHELF)
}

// folder-files/unproven-adds-taken-out
#[test]
fn a_copy_answers_the_same_whether_its_originals_line_left_once_or_twice_under_one_version() {
    assert_eq!(
        copied_between_removals(false),
        copied_between_removals(true),
        "the copy's answer depends on how often the line left the original's file before"
    );
}

// folder-files/unproven-adds-taken-out
#[test]
fn a_copy_takes_a_line_its_originals_file_lost_and_got_back_after_the_ask() {
    let (dir, folder) = setup();
    let stale = read(dir.path(), "n.md").unwrap();
    ask_copy(&folder, Some(original_snapshot(&folder, 1)));
    crate::store::delete_edge(&folder.core.conn().unwrap(), EDGE).unwrap();
    folder.pull().unwrap();
    add_edge(&folder, EDGE, SHELF);
    folder.pull().unwrap();
    assert!(read(dir.path(), "n.md").unwrap().contains(SHELF));
    bound_as_copy(&folder, dir.path(), &stale);
    folder.add_copy_edges(&mut Vec::new()).unwrap();
    assert_eq!(
        creates_to(&folder, SHELF),
        1,
        "the copy refused a line its original holds again"
    );
}

// The item is in the bin at the upgrade from schema 21: no binding, so no record. Afterwards another
// client changes it at the same version and it comes back; then a buffer read before it left is saved.
fn away_at_upgrade(
    created_at: Option<&str>,
    meanwhile: impl FnOnce(&Folder),
) -> (Folder, Vec<Flagged>) {
    let (dir, folder) = setup();
    tagged_elsewhere(&folder, NOTE, &["k1"]);
    folder.pull().unwrap();
    let stale = read(dir.path(), "n.md").unwrap();
    assert!(stale.contains(SHELF) && stale.contains("k1"), "{stale}");
    {
        let conn = folder.core.conn().unwrap();
        state::unbind(&conn, "n.md").unwrap();
        conn.execute("DELETE FROM folder_shown", []).unwrap();
        conn.execute("UPDATE items SET state = 'trashed' WHERE id = ?1", [NOTE])
            .unwrap();
        if let Some(created_at) = created_at {
            conn.execute(
                "UPDATE items SET created_at = ?2 WHERE id = ?1",
                [NOTE, created_at],
            )
            .unwrap();
        }
    }
    std::fs::remove_file(dir.path().join("n.md")).unwrap();
    upgraded(&folder);
    folder
        .core
        .conn()
        .unwrap()
        .execute("UPDATE items SET state = 'active' WHERE id = ?1", [NOTE])
        .unwrap();
    meanwhile(&folder);
    folder.pull().unwrap();
    forget_queue(&folder);
    let back = read(dir.path(), "n.md").unwrap();
    assert!(back.contains("marfa_version: 1"), "{back}");
    std::fs::write(dir.path().join("n.md"), &stale).unwrap();
    let flagged = folder.scan().unwrap().flagged;
    (folder, flagged)
}

// folder-documents/upgraded-unbound-floor
#[test]
fn an_item_in_the_bin_at_the_upgrade_gets_back_no_link_or_tag_another_client_removed_after() {
    let (folder, flagged) = away_at_upgrade(None, |folder| {
        crate::store::delete_edge(&folder.core.conn().unwrap(), EDGE).unwrap();
        tagged_elsewhere(folder, NOTE, &[]);
    });
    assert_eq!(
        creates_to(&folder, SHELF),
        0,
        "the old buffer made again a link removed after the upgrade: {flagged:?}"
    );
    assert_eq!(
        tag_adds(&folder, "k1"),
        0,
        "the old buffer made again a tag removed after the upgrade: {flagged:?}"
    );
}

// folder-documents/upgraded-unbound-floor: no clock decides which items floor.
#[test]
fn an_item_dated_after_the_upgrade_deletes_no_link_its_old_buffer_never_showed() {
    let (folder, flagged) = away_at_upgrade(Some("2099-01-01T00:00:00.000Z"), |folder| {
        add_edge(folder, EDGE2, SHELF2);
    });
    assert_eq!(
        deletes_of(&folder, EDGE2),
        0,
        "the old buffer deleted a link added after the upgrade: {flagged:?}"
    );
}

// folder-documents/answered-record-joined
#[test]
fn an_answered_id_keeps_what_the_answered_items_record_shows() {
    const LOCAL: &str = "01a00000-0000-7000-8000-0000000000f1";
    let (dir, folder) = setup();
    let stale = read(dir.path(), "n.md").unwrap();
    add_edge(&folder, EDGE2, SHELF2);
    folder.pull().unwrap();
    assert!(read(dir.path(), "n.md").unwrap().contains(SHELF2));
    {
        let conn = folder.core.conn().unwrap();
        shown::keep(
            &conn,
            LOCAL,
            &shown::Shown {
                edges: Some(shown::EdgeRecord::first(None, &[], 1, &[])),
                ..shown::Shown::default()
            },
        )
        .unwrap();
        crate::store::adopt_answered_id(&conn, LOCAL, NOTE).unwrap();
    }
    forget_queue(&folder);
    std::fs::write(dir.path().join("n.md"), &stale).unwrap();
    let flagged = folder.scan().unwrap().flagged;
    assert_eq!(
        deletes_of(&folder, EDGE2),
        0,
        "the old buffer deleted a link the pull recorded as added: {flagged:?}"
    );
}

// folder-files/unproven-copy-lines-taken-out: a pull of the copy took a line out of its file before the buffer's edge lines were sent.
#[test]
fn a_copy_whose_file_a_pull_wrote_before_its_edge_lines_are_sent_refuses_none_of_them() {
    let (dir, folder) = setup();
    let stale = read(dir.path(), "n.md").unwrap();
    ask_copy(&folder, Some(original_snapshot(&folder, 1)));
    bound_as_copy(&folder, dir.path(), &stale);
    let shelf = state::Line {
        edge_type: "in-collection".into(),
        end: marfa_rules::catalog::End::From,
        other: SHELF.into(),
    };
    {
        let conn = folder.core.conn().unwrap();
        let mut record = shown::shown(&conn, COPY).unwrap().unwrap();
        record.edges = Some(shown::EdgeRecord::first(
            None,
            std::slice::from_ref(&shelf),
            1,
            &[],
        ));
        assert!(record.edges.as_ref().unwrap().dropped().contains(&shelf));
        shown::keep(&conn, COPY, &record).unwrap();
    }
    let mut flagged = Vec::new();
    folder.add_copy_edges(&mut flagged).unwrap();
    assert_eq!(creates_to(&folder, SHELF), 1, "{flagged:?}");
    assert!(
        !flagged
            .iter()
            .any(|file| file.reason.contains("” link to “")),
        "{flagged:?}"
    );
}

// folder-documents/answered-record-joined: a copy's snapshot of its original only one of two joined records held.
#[test]
fn an_answered_id_keeps_no_proof_of_a_copys_original_that_one_record_held() {
    const LOCAL: &str = "01a00000-0000-7000-8000-0000000000f1";
    let (_dir, folder) = setup();
    let snapshot = original_snapshot(&folder, 1);
    let snapshot_again = snapshot.clone();
    assert!(snapshot.at(Some(1)).is_some(), "the snapshot proves line 1");
    let conn = folder.core.conn().unwrap();
    shown::keep(
        &conn,
        LOCAL,
        &shown::Shown {
            original: Some(snapshot),
            ..shown::Shown::default()
        },
    )
    .unwrap();
    shown::keep(
        &conn,
        COPY,
        &shown::Shown {
            edges: Some(shown::EdgeRecord::first(None, &[], 1, &[])),
            ..shown::Shown::default()
        },
    )
    .unwrap();
    crate::store::adopt_answered_id(&conn, LOCAL, COPY).unwrap();
    let joined = shown::shown(&conn, COPY).unwrap().unwrap();
    assert_eq!(
        joined
            .original
            .as_ref()
            .and_then(|original| original.at(Some(1))),
        None,
        "the joined record kept a proof of the original's line"
    );
    // The witness: a record answered under an ID with no record moves as it is, proof and all.
    shown::keep(
        &conn,
        LOCAL,
        &shown::Shown {
            original: Some(snapshot_again),
            ..shown::Shown::default()
        },
    )
    .unwrap();
    const ANSWERED: &str = "01a00000-0000-7000-8000-0000000000f2";
    assert_eq!(shown::shown(&conn, ANSWERED).unwrap(), None);
    crate::store::adopt_answered_id(&conn, LOCAL, ANSWERED).unwrap();
    let moved = shown::shown(&conn, ANSWERED).unwrap().unwrap();
    assert!(moved.original.unwrap().at(Some(1)).is_some());
}

fn schema_21_own(folder: &Folder, line: i64, tags: &[&str], added: &[&str]) -> String {
    let mut own = super::fields::Own::of(&folder.core.get(NOTE).unwrap().unwrap());
    own.tags = tags.iter().map(|tag| tag.to_string()).collect();
    serde_json::json!({
        "line": line,
        "agreed": own,
        "moved": { "tags_added": added, "tags_removed": [], "states": [] },
    })
    .to_string()
}

// Files of one item at the upgrade from schema 21: `n.md` was written before another client added tag `b` at line 1,
// and, where `second`, `z.md` after. `stale` is a buffer of `n.md` read before the tag was added.
fn files_at_the_upgrade(dir: &std::path::Path, folder: &Folder, second: bool) -> String {
    let stale = read(dir, "n.md").unwrap();
    tagged_elsewhere(folder, NOTE, &["b"]);
    folder.pull().unwrap();
    let tagged = read(dir, "n.md").unwrap();
    assert!(
        tagged.contains("tags: [\"b\"]") && tagged.contains("marfa_version: 1"),
        "{tagged}"
    );
    let mut owns = vec![("n.md", schema_21_own(folder, 1, &["b"], &["b"]))];
    if second {
        std::fs::write(dir.join("z.md"), &tagged).unwrap();
        owns.push(("z.md", schema_21_own(folder, 1, &["b"], &[])));
    } else {
        owns[0].1 = schema_21_own(folder, 1, &["b"], &[]);
    }
    let conn = folder.core.conn().unwrap();
    if second {
        let mut bound = state::bound_at(&conn, "n.md").unwrap().unwrap();
        bound.path = "z.md".into();
        state::bind(&conn, &bound).unwrap();
    }
    crate::store::testing::folder_shown_from_21(
        &conn,
        &owns
            .iter()
            .map(|(path, own)| (*path, own.as_str()))
            .collect::<Vec<_>>(),
    );
    conn.execute("DELETE FROM queue", []).unwrap();
    stale
}

// folder-documents/behind-edges: two files of one item at the upgrade may show different tags, so neither proves its line.
#[test]
fn two_files_of_one_item_at_the_upgrade_prove_no_tag_line() {
    let (dir, folder) = setup();
    let stale = files_at_the_upgrade(dir.path(), &folder, true);
    std::fs::write(dir.path().join("n.md"), &stale).unwrap();
    let flagged = folder.scan().unwrap().flagged;
    assert_eq!(
        tag_removals(&folder, "b"),
        0,
        "a buffer that never showed the tag removed it: {flagged:?}"
    );
}

// The witness for the test above: the same buffer removes the tag where the item's one file proves the line at the upgrade (folder-documents/upgraded-lines-proven).
#[test]
fn one_file_of_an_item_at_the_upgrade_proves_its_tag_line() {
    let (dir, folder) = setup();
    let stale = files_at_the_upgrade(dir.path(), &folder, false);
    std::fs::write(dir.path().join("n.md"), &stale).unwrap();
    folder.scan().unwrap();
    assert_eq!(tag_removals(&folder, "b"), 1);
}

// folder-documents/old-buffer-edges-removed: at one version line a pull writes edge line X, takes it out, writes it back
// and takes it out again. A person who puts X back saves bytes identical to a buffer read after the first write, so it is refused.
#[test]
fn a_line_put_back_at_the_version_line_a_pull_took_it_out_under_is_refused_as_an_old_buffer_would_be()
 {
    let (dir, folder) = setup();
    add_edge(&folder, EDGE2, SHELF2);
    folder.pull().unwrap();
    let first_write = read(dir.path(), "n.md").unwrap();
    assert!(first_write.contains(SHELF2) && first_write.contains("marfa_version: 1"));
    for _ in 0..2 {
        crate::store::delete_edge(&folder.core.conn().unwrap(), EDGE2).unwrap();
        folder.pull().unwrap();
        assert!(!read(dir.path(), "n.md").unwrap().contains(SHELF2));
        add_edge(&folder, EDGE2, SHELF2);
        folder.pull().unwrap();
        assert!(read(dir.path(), "n.md").unwrap().contains(SHELF2));
    }
    crate::store::delete_edge(&folder.core.conn().unwrap(), EDGE2).unwrap();
    folder.pull().unwrap();
    let taken_out = read(dir.path(), "n.md").unwrap();
    assert!(!taken_out.contains(SHELF2) && taken_out.contains("marfa_version: 1"));
    forget_queue(&folder);
    let put_back = taken_out.replace(
        &format!("  - \"[[{SHELF}]]\"\n"),
        &format!("  - \"[[{SHELF}]]\"\n  - \"[[{SHELF2}]]\"\n"),
    );
    // The witness: the person's save is byte for byte a buffer read after the first write.
    assert_eq!(put_back, first_write);
    std::fs::write(dir.path().join("n.md"), &put_back).unwrap();
    let flagged = folder.scan().unwrap().flagged;
    assert_eq!(creates_to(&folder, SHELF2), 0, "{flagged:?}");
    assert!(
        flagged
            .iter()
            .any(|file| file.flag == "behind" && file.reason.contains("” link to “")),
        "{flagged:?}"
    );
}

// A file another device wrote under version 2, before the edge to SHELF2 existed, arrives through a git pull or a
// sync service once the store holds version 2, and judging adopts it. Another client then links SHELF2 under
// version 2 and a pull writes it. With `moved_on`, a text change moves the item to version 3 first and the file the
// pull wrote is saved without the line, in place of the arrived buffer.
fn adopted_from_elsewhere(moved_on: bool, let_go: bool) -> (usize, Vec<Flagged>) {
    let (dir, folder) = setup();
    let ours = read(dir.path(), "n.md").unwrap();
    assert!(ours.contains("marfa_version: 1"), "{ours}");
    let arrived = ours
        .replace("first\n", "second\n")
        .replace("marfa_version: 1", "marfa_version: 2");
    changed_elsewhere(&folder, NOTE, "second\n");
    std::fs::write(dir.path().join("n.md"), &arrived).unwrap();
    folder.scan().unwrap();
    forget_queue(&folder);
    folder
        .judge_held(true, &mut Vec::new(), &mut Judging::default())
        .unwrap();
    let bound = state::bound_at(&folder.core.conn().unwrap(), "n.md")
        .unwrap()
        .unwrap();
    assert!(bound.held.is_none(), "judging adopted the file: {bound:?}");
    forget_queue(&folder);
    if let_go {
        // The binding ends before any pull writes version 2, so no binding carries the line when one does.
        state::unbind(&folder.core.conn().unwrap(), "n.md").unwrap();
        std::fs::remove_file(dir.path().join("n.md")).unwrap();
        add_edge(&folder, EDGE2, SHELF2);
    }
    folder.scan().unwrap();
    folder.pull().unwrap();
    add_edge(&folder, EDGE2, SHELF2);
    folder.pull().unwrap();
    forget_queue(&folder);
    let after = read(dir.path(), "n.md").unwrap();
    assert!(
        after.contains(SHELF2) && after.contains("marfa_version: 2"),
        "{after}"
    );
    let saved = if moved_on {
        changed_elsewhere(&folder, NOTE, "third\n");
        folder.pull().unwrap();
        let moved = read(dir.path(), "n.md").unwrap();
        assert!(moved.contains("marfa_version: 3"), "{moved}");
        without_line(&moved, SHELF2)
    } else {
        arrived
    };
    std::fs::write(dir.path().join("n.md"), &saved).unwrap();
    let flagged = folder.scan().unwrap().flagged;
    (deletes_of(&folder, EDGE2), flagged)
}

#[test]
fn a_buffer_of_a_file_judging_adopted_at_a_line_this_folder_never_wrote_deletes_no_edge() {
    let (deleted, flagged) = adopted_from_elsewhere(false, false);
    assert_eq!(
        deleted, 0,
        "the arrived file's buffer deleted another client's edge: {flagged:?}"
    );
    assert!(
        flagged
            .iter()
            .any(|file| file.flag == "behind" && file.reason.contains(SHELF2)),
        "{flagged:?}"
    );
}

#[test]
fn a_file_judging_adopted_removes_the_edge_it_takes_out_once_a_text_change_moves_its_version() {
    // The witness: once the folder writes a version of its own, a buffer read from it deletes the same edge.
    let (deleted, flagged) = adopted_from_elsewhere(true, false);
    assert_eq!(deleted, 1, "{flagged:?}");
}

#[test]
fn a_buffer_of_a_file_judging_adopted_deletes_no_edge_after_its_binding_ends_and_a_pull_writes_its_line()
 {
    let (deleted, flagged) = adopted_from_elsewhere(false, true);
    assert_eq!(deleted, 0, "{flagged:?}");
    let (deleted, flagged) = adopted_from_elsewhere(true, true);
    assert_eq!(deleted, 1, "the witness: {flagged:?}");
}

// A binding that carries version 2 while the store holds 1, as a file from elsewhere does, so binding it cannot
// raise the record to 2: the pull that writes version 2 must prove nothing there. Without `carried`, no file but
// the folder's own carried 2.
fn bound_ahead_of_the_store(carried: bool) -> (usize, Vec<Flagged>) {
    let (dir, folder) = setup();
    let ahead = read(dir.path(), "n.md")
        .unwrap()
        .replace("marfa_version: 1", "marfa_version: 2");
    if carried {
        let conn = folder.core.conn().unwrap();
        let mut bound = state::bound_at(&conn, "n.md").unwrap().unwrap();
        bound.bases.add_written(
            super::bases::Generation {
                read_back: true,
                ..super::bases::Generation::written(2, None, Some(2))
            },
            super::bases::Since::Nothing,
        );
        state::bind(&conn, &bound).unwrap();
    }
    // Linked before the first pull at version 2, after the file from elsewhere was written there.
    changed_elsewhere(&folder, NOTE, "first\n");
    add_edge(&folder, EDGE2, SHELF2);
    folder.pull().unwrap();
    forget_queue(&folder);
    let after = read(dir.path(), "n.md").unwrap();
    assert!(
        after.contains(SHELF2) && after.contains("marfa_version: 2"),
        "{after}"
    );
    std::fs::write(dir.path().join("n.md"), &ahead).unwrap();
    let flagged = folder.scan().unwrap().flagged;
    (deletes_of(&folder, EDGE2), flagged)
}

#[test]
fn a_pull_proves_no_line_a_binding_carried_before_the_store_held_it() {
    let (deleted, flagged) = bound_ahead_of_the_store(true);
    assert_eq!(deleted, 0, "{flagged:?}");
    // The witness: where no binding carried the line first, the same save deletes the edge.
    let (deleted, flagged) = bound_ahead_of_the_store(false);
    assert_eq!(deleted, 1, "{flagged:?}");
}

#[test]
fn a_file_held_for_an_unproven_base_before_the_upgrade_from_schema_21_is_judged_after_it() {
    let (_dir, folder) = setup();
    let conn = folder.core.conn().unwrap();
    conn.execute(
        "UPDATE folder_files SET held = 'unproven: its base is unproven' WHERE path = 'n.md'",
        [],
    )
    .unwrap();
    // The witness: judging finds no file held in the words schema 21 stored.
    assert!(
        state::bound_judging(&conn, &super::judge::unproven_hold())
            .unwrap()
            .is_empty()
    );
    crate::store::testing::folder_shown_from_21(&conn, &[]);
    let judged = state::bound_judging(&conn, &super::judge::unproven_hold()).unwrap();
    assert_eq!(
        judged
            .iter()
            .map(|bound| bound.path.as_str())
            .collect::<Vec<_>>(),
        ["n.md"]
    );
}
