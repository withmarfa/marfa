use super::health::tests::aged;
use super::test_support::{
    FILES_CAPTURED, FILES_READ, QUICK, ScannedDir, bound_item, changed_elsewhere, id_at, landed,
    limited, queued_edge_writes, scanned_folder_with, settle, watched_notes_in,
};
use super::*;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nphoto";

fn notes_alone() -> Value {
    serde_json::json!({ "query": { "types": ["core.note"] } })
}

fn write(dir: &ScannedDir, name: &str, bytes: impl AsRef<[u8]>) {
    let path = dir.path().join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn note(dir: &ScannedDir, name: &str, body: &str) {
    write(dir, name, format!("---\ntitle: {name}\n---\n{body}\n"));
}

fn quick(folder: &Folder) -> ScanReport {
    folder.scan_watching(false, Duration::ZERO).unwrap()
}

// The edges between the note's item and the picture's, by type.
fn joined_by(folder: &Folder, note: &str, picture: &str) -> Vec<String> {
    let (note, picture) = (id_at(folder, note), id_at(folder, picture));
    let mut found: Vec<String> = folder
        .edges_at(&note)
        .unwrap()
        .into_iter()
        .filter(|edge| edge.from_id == picture || edge.to_id == picture)
        .map(|edge| edge.edge_type)
        .collect();
    found.sort();
    found
}

#[test]
fn a_picture_that_settles_after_its_note_was_sent_is_sent_and_attached() {
    let (dir, folder) = scanned_folder_with(notes_alone(), None);
    folder.scan().unwrap();
    write(&dir, "photo.png", PNG);
    note(&dir, "a.md", "![[photo.png]]");
    let first = folder.scan_watching(false, QUICK).unwrap();
    assert_eq!(first.settling, ["photo.png"]);
    assert!(bound_item(&folder, "a.md").is_some());

    quick(&folder);
    assert!(bound_item(&folder, "photo.png").is_some(), "not sent");
    assert_eq!(
        joined_by(&folder, "a.md", "photo.png"),
        [ATTACHMENT_EDGE, LINK_EDGE]
    );
}

#[test]
fn a_picture_written_after_its_note_was_sent_is_sent_and_attached() {
    for full in [false, true] {
        let (dir, folder) = scanned_folder_with(notes_alone(), None);
        note(&dir, "sub/a.md", "![](photo.png)");
        folder.scan().unwrap();
        write(&dir, "sub/photo.png", PNG);
        folder.scan_watching(full, Duration::ZERO).unwrap();
        assert!(bound_item(&folder, "sub/photo.png").is_some(), "not sent");
        assert_eq!(
            joined_by(&folder, "sub/a.md", "sub/photo.png"),
            [ATTACHMENT_EDGE, LINK_EDGE],
            "full: {full}"
        );
    }
}

fn awaited(folder: &Folder, note: &str) -> Vec<String> {
    state::bound_at(&folder.core.conn().unwrap(), note)
        .unwrap()
        .unwrap()
        .writes
        .awaited
        .into_iter()
        .map(|embed| embed.name)
        .collect()
}

fn files_read(work: impl FnOnce()) -> usize {
    FILES_READ.with(std::cell::Cell::take);
    work();
    FILES_READ.with(std::cell::Cell::take)
}

fn settled_note(body: &str) -> (ScannedDir, Folder) {
    let (dir, folder) = scanned_folder_with(notes_alone(), None);
    note(&dir, "a.md", body);
    folder.scan().unwrap();
    quick(&folder);
    (dir, folder)
}

#[test]
fn a_quick_pass_reads_no_note_whose_embed_names_no_file() {
    let (dir, folder) = settled_note("![[one.png]] ![](two.png)");
    write(&dir, "loose.png", PNG);
    assert_eq!(files_read(|| drop(quick(&folder))), 0);

    // The witness: the note is read in the pass its picture comes, and not after it.
    write(&dir, "one.png", PNG);
    assert!(files_read(|| drop(quick(&folder))) > 0);
    assert_eq!(joined_by(&folder, "a.md", "one.png").len(), 2);
    assert_eq!(awaited(&folder, "a.md"), ["two.png"]);
    let edges = queued_edge_writes(&folder);
    quick(&folder);
    assert_eq!(files_read(|| drop(quick(&folder))), 0);
    assert_eq!(queued_edge_writes(&folder), edges);
    assert!(bound_item(&folder, "loose.png").is_none());
}

#[test]
fn a_pass_told_only_of_the_picture_sends_it_with_the_edges_of_its_note() {
    let names: Vec<String> = (0..20).map(|at| format!("n{at}.md")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let (dir, folder, server, mut passes) = watched_notes_in(notes_alone(), &refs);
    for name in &refs {
        limited(&server, &folder, &id_at(&folder, name));
        aged(&dir.path().join(name));
    }
    passes.run(&folder, true).unwrap();
    settle(&folder, &mut passes);
    let host = dir.path().join("n1.md");
    let text = std::fs::read_to_string(&host).unwrap();
    std::fs::write(&host, format!("{text}![[late.png]]\n")).unwrap();
    passes.touching(&folder, &[&host]).unwrap();
    assert_eq!(awaited(&folder, "n1.md"), ["late.png"]);

    write(&dir, "late.png", PNG);
    FILES_CAPTURED.with(std::cell::Cell::take);
    passes
        .touching(&folder, &[&dir.path().join("late.png")])
        .unwrap();
    assert!(bound_item(&folder, "late.png").is_none(), "it had settled");
    // Only the clock ends the time a picture takes to settle.
    std::thread::sleep(Duration::from_millis(300));
    // The server answers no create, so the pass ends in its refusal once the scan is done.
    let _ = passes.touching(&folder, &[]);
    let captured = FILES_CAPTURED.with(std::cell::Cell::take);
    assert!(captured < 10, "the pass looked at {captured} files");
    assert_eq!(
        joined_by(&folder, "n1.md", "late.png"),
        [ATTACHMENT_EDGE, LINK_EDGE]
    );
}

#[test]
fn an_empty_picture_is_sent_and_attached_once_it_is_filled() {
    let (dir, folder) = settled_note("![[photo.png]]");
    write(&dir, "photo.png", b"");
    quick(&folder);
    assert_eq!(files_read(|| drop(quick(&folder))), 0);
    assert!(bound_item(&folder, "photo.png").is_none());
    write(&dir, "photo.png", PNG);
    quick(&folder);
    assert_eq!(joined_by(&folder, "a.md", "photo.png").len(), 2);
}

#[test]
fn a_picture_comes_after_its_note_was_edited_or_renamed() {
    let (dir, folder) = settled_note("![](photo.png)");
    note(&dir, "a.md", "more ![](photo.png)");
    quick(&folder);
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    std::fs::rename(dir.path().join("a.md"), dir.path().join("sub/a.md")).unwrap();
    quick(&folder);
    // Beside the note's old name, where its embed no longer looks.
    write(&dir, "photo.png", PNG);
    quick(&folder);
    assert!(bound_item(&folder, "photo.png").is_none());
    write(&dir, "sub/photo.png", PNG);
    quick(&folder);
    assert_eq!(joined_by(&folder, "sub/a.md", "sub/photo.png").len(), 2);
}

#[test]
fn a_picture_whose_embed_or_note_went_before_it_came_is_not_sent() {
    let (dir, folder) = settled_note("![[photo.png]]");
    note(&dir, "a.md", "no picture");
    note(&dir, "b.md", "![[other.png]]");
    quick(&folder);
    std::fs::remove_file(dir.path().join("b.md")).unwrap();
    write(&dir, "photo.png", PNG);
    write(&dir, "other.png", PNG);
    quick(&folder);
    folder.scan().unwrap();
    assert!(bound_item(&folder, "photo.png").is_none());
    assert!(bound_item(&folder, "other.png").is_none());
}

#[test]
fn a_late_file_of_a_type_no_extension_names_is_attached_after_a_pull_wrote_its_note() {
    let (dir, folder) = settled_note("![[Board.canvas]] ![[Dr. Smith]]");
    let id = landed(&folder, "a.md");
    folder
        .core
        .conn()
        .unwrap()
        .execute("DELETE FROM queue", [])
        .unwrap();
    changed_elsewhere(&folder, &id, "again ![[Board.canvas]]\n");
    folder.pull().unwrap();
    assert!(
        std::fs::read_to_string(dir.path().join("a.md"))
            .unwrap()
            .contains("again"),
        "the pull did not write the note"
    );
    assert_eq!(awaited(&folder, "a.md"), ["Board.canvas"]);
    write(&dir, "Board.canvas", "{}");
    let report = quick(&folder);
    assert!(bound_item(&folder, "Board.canvas").is_some(), "{report:?}");
    assert_eq!(joined_by(&folder, "a.md", "Board.canvas").len(), 2);
}

#[test]
fn a_late_picture_leaves_the_note_s_held_lines_as_they_were() {
    let (dir, folder) = scanned_folder_with(notes_alone(), None);
    write(
        &dir,
        "a.md",
        "---\ntitle: A\nhas-attachment: \"[[nowhere.png]]\"\n---\n[[Nobody]] ![[photo.png]]\n",
    );
    folder.scan().unwrap();
    let held = |folder: &Folder| {
        state::bound_at(&folder.core.conn().unwrap(), "a.md")
            .unwrap()
            .unwrap()
            .held
    };
    let before = held(&folder);
    assert!(before.is_some());
    write(&dir, "photo.png", PNG);
    quick(&folder);
    // The attachment waits for the line, as `folder-documents/embed-edge-held-line` says.
    assert_eq!(joined_by(&folder, "a.md", "photo.png"), [LINK_EDGE]);
    assert_eq!(held(&folder), before);
    note(&dir, "a.md", "[[Nobody]] ![[photo.png]]");
    quick(&folder);
    assert_eq!(joined_by(&folder, "a.md", "photo.png").len(), 2);
}

#[test]
fn a_pull_that_writes_a_note_again_awaits_no_picture_the_folder_has() {
    let (dir, folder) = scanned_folder_with(notes_alone(), None);
    write(&dir, "one.png", PNG);
    note(&dir, "a.md", "![[one.png]]");
    folder.scan().unwrap();
    let id = landed(&folder, "a.md");
    landed(&folder, "one.png");
    taken_away(&folder, ATTACHMENT_EDGE);
    taken_away(&folder, LINK_EDGE);
    changed_elsewhere(&folder, &id, "again ![[one.png]] ![[two.png]]\n");
    folder.pull().unwrap();
    assert_eq!(awaited(&folder, "a.md"), ["two.png"]);
    folder.scan().unwrap();
    assert_eq!(queued_edge_writes(&folder), []);
}

fn taken_away(folder: &Folder, edge_type: &str) {
    let conn = folder.core.conn().unwrap();
    conn.execute("DELETE FROM queue", []).unwrap();
    conn.execute("DELETE FROM edges WHERE edge_type = ?1", [edge_type])
        .unwrap();
}

#[test]
fn an_attachment_taken_away_elsewhere_stays_away_when_another_picture_comes() {
    let (dir, folder) = scanned_folder_with(notes_alone(), None);
    write(&dir, "one.png", PNG);
    note(&dir, "a.md", "![[one.png]] ![[two.png]]");
    folder.scan().unwrap();
    assert_eq!(joined_by(&folder, "a.md", "one.png").len(), 2);
    taken_away(&folder, ATTACHMENT_EDGE);
    write(&dir, "two.png", [PNG, b"2"].concat());
    quick(&folder);
    assert_eq!(joined_by(&folder, "a.md", "two.png").len(), 2);
    assert_eq!(joined_by(&folder, "a.md", "one.png"), [LINK_EDGE]);
}

#[cfg(debug_assertions)]
#[test]
fn a_scan_stopped_before_it_joins_a_picture_leaves_it_to_the_next_one() {
    let stopped = |folder: &Folder| {
        let _stop = crate::fault::fail_on_this_thread("folder-scan-edges");
        folder.scan().unwrap_err();
    };
    let both = [ATTACHMENT_EDGE, LINK_EDGE];
    for full in [false, true] {
        let (dir, folder) = scanned_folder_with(notes_alone(), None);
        write(&dir, "one.png", PNG);
        note(&dir, "a.md", "![[one.png]]");
        note(&dir, "b.md", "![](one.png)");
        stopped(&folder);
        assert!(bound_item(&folder, "one.png").is_some());
        assert!(joined_by(&folder, "a.md", "one.png").is_empty());
        folder.scan_watching(full, Duration::ZERO).unwrap();
        assert_eq!(joined_by(&folder, "a.md", "one.png"), both, "full: {full}");
        assert_eq!(joined_by(&folder, "b.md", "one.png"), both, "full: {full}");

        // An edit that adds a picture, where the attachment of the first was taken away elsewhere.
        folder
            .core
            .conn()
            .unwrap()
            .execute_batch(
                "DELETE FROM queue WHERE edge_id IN
                   (SELECT id FROM edges WHERE edge_type = 'attached-to');
                 DELETE FROM edges WHERE edge_type = 'attached-to';",
            )
            .unwrap();
        write(&dir, "two.png", [PNG, b"2"].concat());
        note(&dir, "a.md", "![[one.png]] ![[two.png]]");
        stopped(&folder);
        folder.scan_watching(full, Duration::ZERO).unwrap();
        assert_eq!(joined_by(&folder, "a.md", "two.png"), both, "full: {full}");
        assert_eq!(joined_by(&folder, "a.md", "one.png"), [LINK_EDGE]);
        assert!(awaited(&folder, "a.md").is_empty());
    }
}

// The mark a folder has before its one-time read, and records of these notes that list no embed.
fn as_the_rule_before(folder: &Folder, notes: &[&str]) {
    let conn = folder.core.conn().unwrap();
    for note in notes {
        let bound = state::bound_at(&conn, note).unwrap().unwrap();
        state::bind(
            &conn,
            &state::Bound {
                embeds: Vec::new(),
                writes: state::Writes {
                    awaited: Vec::new(),
                    ..bound.writes.clone()
                },
                ..bound
            },
        )
        .unwrap();
    }
    crate::store::meta_set(&conn, scan::EMBEDS_REREAD, "1").unwrap();
}

#[test]
fn a_folder_that_kept_no_awaited_embeds_joins_its_pictures_to_their_notes_once() {
    let (dir, folder) = scanned_folder_with(notes_alone(), None);
    write(&dir, "kept.png", PNG);
    write(&dir, "late.png", [PNG, b"2"].concat());
    note(&dir, "a.md", "![[kept.png]]");
    note(&dir, "b.md", "![[late.png]] ![[never.png]]");
    folder.scan().unwrap();
    let host = id_at(&folder, "b.md");
    // As the rule before left them: the late picture sent with no edge and in no record.
    as_the_rule_before(&folder, &["b.md"]);
    folder
        .core
        .conn()
        .unwrap()
        .execute(
            "DELETE FROM edges WHERE edge_type = ?1 AND from_id = ?2",
            [LINK_EDGE, host.as_str()],
        )
        .unwrap();
    taken_away(&folder, ATTACHMENT_EDGE);
    folder.scan().unwrap();
    assert_eq!(joined_by(&folder, "b.md", "late.png").len(), 2);
    assert_eq!(awaited(&folder, "b.md"), ["never.png"]);
    assert_eq!(
        joined_by(&folder, "a.md", "kept.png"),
        [LINK_EDGE],
        "an attachment taken away elsewhere came back"
    );

    taken_away(&folder, ATTACHMENT_EDGE);
    folder.scan().unwrap();
    assert_eq!(queued_edge_writes(&folder), []);
}

#[test]
fn an_attachment_taken_away_elsewhere_stays_away_where_the_record_does_not_list_its_embed() {
    let (dir, folder) = scanned_folder_with(notes_alone(), None);
    write(&dir, "one.png", PNG);
    note(&dir, "a.md", "![[one.png]]");
    note(&dir, "linked.md", "![[one.png]] [[one.png]]");
    note(&dir, "edited.md", "![[one.png]]");
    folder.scan().unwrap();
    as_the_rule_before(&folder, &["a.md", "linked.md", "edited.md"]);
    taken_away(&folder, ATTACHMENT_EDGE);
    landed(&folder, "edited.md");
    note(&dir, "edited.md", "again ![[one.png]]");
    folder.scan().unwrap();
    assert_eq!(joined_by(&folder, "a.md", "one.png"), [LINK_EDGE]);
    // The witnesses: a link's edge says nothing of the embed, and an edit takes an embed as new.
    for witness in ["linked.md", "edited.md"] {
        assert_eq!(joined_by(&folder, witness, "one.png").len(), 2, "{witness}");
    }
}

#[cfg(unix)]
#[test]
fn a_quick_pass_reads_no_file_after_an_unreadable_folder_kept_the_one_time_read_from_ending() {
    let (dir, folder) = settled_note("![[one.png]]");
    write(&dir, "one.png", PNG);
    quick(&folder);
    note(&dir, "shut/b.md", "shut");
    quick(&folder);
    as_the_rule_before(&folder, &[]);
    let marked = |folder: &Folder| {
        crate::store::meta_get(&folder.core.conn().unwrap(), scan::EMBEDS_REREAD)
            .unwrap()
            .unwrap()
    };
    let shut = crate::test_folders::locked(dir.path().join("shut"), 0o000);
    folder.scan().unwrap();
    assert_eq!(marked(&folder), "1", "the read ended with a folder unread");
    assert_eq!(files_read(|| drop(quick(&folder))), 0);

    drop(shut);
    assert!(files_read(|| drop(folder.scan().unwrap())) > 0);
    assert_eq!(marked(&folder), "2", "a full pass did not end the read");
}
