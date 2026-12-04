use super::test_support::{ScannedDir, documents_read, scanned_folder, scanned_folder_with};
use super::*;

#[test]
fn a_scanned_file_item_is_bound_with_no_text_copy_of_its_bytes() {
    let (dir, folder) = scanned_folder();
    let binary: Vec<u8> = (0..1 << 20).map(|at| 0x80 | (at % 64) as u8).collect();
    std::fs::write(dir.path().join("archive.bin"), &binary).unwrap();
    std::fs::write(dir.path().join("table.csv"), "a,b\n1,2\n".repeat(1 << 16)).unwrap();
    std::fs::write(dir.path().join("note.md"), "a note\n").unwrap();
    let report = folder.scan().unwrap();
    assert_eq!(report.created, 3, "{report:?}");
    let conn = folder.core.conn().unwrap();
    let bound = |path: &str| state::bound_at(&conn, path).unwrap().unwrap();
    // The witness: a document's binding holds its presentation.
    assert!(bound("note.md").presentation.is_some());
    for path in ["archive.bin", "table.csv"] {
        let bound = bound(path);
        assert!(
            bound.presentation.is_none(),
            "{path} is bound with a text copy of its bytes"
        );
        assert!(bound.held.is_none(), "{path} is held: {:?}", bound.held);
    }
    let stored: i64 = conn
        .query_row(
            "SELECT COALESCE(SUM(LENGTH(presentation)), 0) FROM folder_files",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(stored < 1024, "the bindings hold {stored} bytes of text");
}

#[test]
fn a_file_item_renamed_to_a_document_name_stays_a_file_item_and_is_not_decoded() {
    let binary: Vec<u8> = (0..1 << 16).map(|at| 0x80 | (at % 64) as u8).collect();
    for name in ["archive.md", "archive.markdown", "archive.txt"] {
        let (dir, folder) = scanned_folder();
        std::fs::write(dir.path().join("archive.bin"), &binary).unwrap();
        // The witness: a note's rename does build its document.
        std::fs::write(dir.path().join("note.md"), "a note\n").unwrap();
        assert_eq!(folder.scan().unwrap().created, 2);
        let item = |path: &str| {
            state::bound_at(&folder.core.conn().unwrap(), path)
                .unwrap()
                .unwrap_or_else(|| panic!("{path} is not bound"))
                .item_id
        };
        let (file_item, note_item) = (item("archive.bin"), item("note.md"));

        std::fs::rename(dir.path().join("note.md"), dir.path().join("moved.md")).unwrap();
        let before = documents_read();
        assert_eq!(folder.scan().unwrap().renamed, 1);
        assert!(
            documents_read() > before,
            "a note's rename read no document"
        );

        std::fs::rename(dir.path().join("archive.bin"), dir.path().join(name)).unwrap();
        let before = documents_read();
        let report = folder.scan().unwrap();
        assert_eq!(
            documents_read(),
            before,
            "{name} was read as a document though its item is bytes"
        );
        assert_eq!(report.renamed, 1, "{name}: {report:?}");
        assert!(report.flagged.is_empty(), "{name}: {:?}", report.flagged);
        assert!(report.warnings.is_empty(), "{name}: {:?}", report.warnings);
        assert_eq!(item("moved.md"), note_item);
        let held = folder.core.get(&file_item).unwrap().unwrap();
        let conn = folder.core.conn().unwrap();
        assert!(bytes_of(&held, &crate::catalog::load(&conn).unwrap()).is_some());
        assert!(state::bound_at(&conn, "archive.bin").unwrap().is_none());
        let bound = state::bound_at(&conn, name).unwrap().expect(name);
        assert_eq!(bound.item_id, file_item, "{name} lost its item");
        assert!(bound.held.is_none(), "{name} is held: {:?}", bound.held);
        assert!(
            bound.presentation.is_none(),
            "{name} is bound with a text copy"
        );
        assert_eq!(bound.content_hash, state::hash(&binary));
    }
}

#[test]
fn a_file_item_at_a_document_name_is_sent_as_bytes_whatever_they_hold() {
    for (label, edited) in [
        ("unclosed list", "---\ntitle: [unclosed\n---\nbody\n"),
        ("duplicate key", "---\ntitle: a\ntitle: b\n---\nbody\n"),
        ("unterminated quote", "---\ntitle: 'x\n---\nbody\n"),
    ] {
        let (dir, folder) = scanned_folder();
        std::fs::write(dir.path().join("archive.bin"), [0x80; 4096]).unwrap();
        // The witness: a note with the same bytes is held.
        std::fs::write(dir.path().join("note.md"), "a note\n").unwrap();
        assert_eq!(folder.scan().unwrap().created, 2);
        std::fs::write(dir.path().join("note.md"), edited).unwrap();
        let report = folder.scan().unwrap();
        let flagged = |report: &ScanReport, path: &str| {
            report.flagged.iter().any(|flagged| flagged.path == path)
        };
        assert!(flagged(&report, "note.md"), "{label}: {report:?}");

        std::fs::rename(dir.path().join("archive.bin"), dir.path().join("notes.md")).unwrap();
        let report = folder.scan().unwrap();
        assert_eq!(report.renamed, 1, "{label}: {report:?}");
        let item_id = {
            let conn = folder.core.conn().unwrap();
            let bound = state::bound_at(&conn, "notes.md").unwrap().unwrap();
            assert!(bound.held.is_none(), "{label}: {:?}", bound.held);
            bound.item_id
        };

        std::fs::write(dir.path().join("notes.md"), edited).unwrap();
        let report = folder.scan().unwrap();
        assert!(!flagged(&report, "notes.md"), "{label}: {report:?}");
        assert_eq!(report.updated, 1, "{label}: {report:?}");
        let conn = folder.core.conn().unwrap();
        let bound = state::bound_at(&conn, "notes.md").unwrap().unwrap();
        assert_eq!(bound.item_id, item_id, "{label}");
        assert!(bound.held.is_none(), "{label}: {:?}", bound.held);
        assert_eq!(
            bound.content_hash,
            state::hash(edited.as_bytes()),
            "{label}"
        );
        assert!(bound.presentation.is_none(), "{label}");
    }
}

#[test]
fn a_document_that_is_not_utf8_is_held_and_keeps_its_item_by_its_id_line() {
    let (dir, folder) = scanned_folder();
    std::fs::write(dir.path().join("note.md"), "a note\n").unwrap();
    assert_eq!(folder.scan().unwrap().created, 1);
    let item_id = {
        let conn = folder.core.conn().unwrap();
        state::bound_at(&conn, "note.md").unwrap().unwrap().item_id
    };
    let mut latin1 = format!("---\nmarfa_id: {item_id}\n---\ncaf").into_bytes();
    latin1.extend([0xe9, b'\n']);
    latin1.extend((0..1 << 16).map(|at| 0x80 | (at % 64) as u8));
    std::fs::remove_file(dir.path().join("note.md")).unwrap();
    std::fs::write(dir.path().join("cafe.md"), &latin1).unwrap();
    std::fs::write(dir.path().join("dump.txt"), &latin1).unwrap();
    std::fs::write(
        dir.path().join("wide.txt"),
        "wide\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    )
    .unwrap();
    let before = documents_read();
    let report = folder.scan().unwrap();
    assert_eq!(documents_read(), before);
    let mut flagged: Vec<(&str, &str)> = report
        .flagged
        .iter()
        .map(|flagged| (flagged.path.as_str(), flagged.flag))
        .collect();
    flagged.sort_unstable();
    assert_eq!(
        flagged,
        [
            ("cafe.md", "encoding"),
            ("dump.txt", "encoding"),
            ("wide.txt", "encoding")
        ],
        "{report:?}"
    );
    let reasons: HashMap<&str, &str> = report
        .flagged
        .iter()
        .map(|flagged| (flagged.path.as_str(), flagged.reason.as_str()))
        .collect();
    assert_eq!(reasons["cafe.md"], NOT_UTF8);
    assert_eq!(reasons["dump.txt"], NOT_UTF8);
    assert_eq!(reasons["wide.txt"], HOLDS_NUL);
    assert_eq!((report.created, report.updated), (0, 0), "{report:?}");
    let conn = folder.core.conn().unwrap();
    let bound = state::bound_at(&conn, "cafe.md").unwrap().unwrap();
    assert_eq!(
        bound.item_id, item_id,
        "the id line no longer names its item"
    );
    assert_eq!(
        bound.held.as_deref(),
        Some(format!("{}{NOT_UTF8}", state::UNREADABLE).as_str())
    );
    assert!(state::bound_at(&conn, "note.md").unwrap().is_none());
    for path in ["dump.txt", "wide.txt"] {
        assert!(state::bound_at(&conn, path).unwrap().is_none(), "{path}");
    }
}

#[test]
fn a_file_item_at_a_document_name_gets_no_size_warning() {
    let valid = "\u{1}".repeat(200_000);
    let invalid: Vec<u8> = vec![0x80; 400_000];
    for (name, bytes) in [("big.md", valid.as_bytes()), ("big.txt", &invalid)] {
        let (dir, folder) = scanned_folder_with(
            serde_json::json!({ "query": {}, "defaults": { "type": "user.large_text" } }),
            Some(serde_json::json!([
                {
                    "id": "user.large_text",
                    "display_hints": { "title_field": "title", "body_field": "body" },
                    "fields": {
                        "title": { "type": "string" },
                        "body": { "type": "string", "max_length": 1_000_000 },
                    },
                },
            ])),
        );
        std::fs::write(dir.path().join("big.bin"), bytes).unwrap();
        // The witness: a note this size is warned of.
        std::fs::write(dir.path().join("note.md"), &valid).unwrap();
        let report = folder.scan().unwrap();
        assert_eq!(report.created, 2, "{report:?}");
        let warned: Vec<&str> = report.warnings.iter().map(|w| w.path.as_str()).collect();
        assert_eq!(warned, ["note.md"], "{name}: {report:?}");

        std::fs::rename(dir.path().join("big.bin"), dir.path().join(name)).unwrap();
        let report = folder.scan().unwrap();
        assert_eq!(report.renamed, 1, "{name}: {report:?}");
        assert!(report.warnings.is_empty(), "{name}: {:?}", report.warnings);
        std::fs::write(dir.path().join(name), [bytes, b"."].concat()).unwrap();
        let report = folder.scan().unwrap();
        assert_eq!(report.updated, 1, "{name}: {report:?}");
        assert!(report.warnings.is_empty(), "{name}: {:?}", report.warnings);
    }
}

#[test]
fn a_file_item_emptied_at_a_document_name_waits_and_fails_no_scan() {
    for name in ["notes.md", "notes.markdown", "notes.txt"] {
        let (dir, folder) = scanned_folder();
        let bytes = vec![0x82; 4096];
        std::fs::write(dir.path().join("archive.bin"), &bytes).unwrap();
        std::fs::write(dir.path().join("note.md"), "a note\n").unwrap();
        assert_eq!(folder.scan().unwrap().created, 2, "{name}");
        std::fs::rename(dir.path().join("archive.bin"), dir.path().join(name)).unwrap();
        assert_eq!(folder.scan().unwrap().renamed, 1, "{name}");
        let held = |folder: &Folder| {
            state::bound_at(&folder.core.conn().unwrap(), name)
                .unwrap()
                .unwrap_or_else(|| panic!("{name} is not bound"))
        };
        let bound = held(&folder);

        std::fs::write(dir.path().join(name), b"").unwrap();
        std::fs::write(dir.path().join("note.md"), "").unwrap();
        std::fs::write(dir.path().join("witness.bin"), [7, 7, 1]).unwrap();
        let report = folder.scan().unwrap_or_else(|error| {
            panic!("{name}: an emptied file item failed the scan: {error}")
        });
        assert_eq!(
            (report.created, report.updated),
            (1, 1),
            "{name}: {report:?}"
        );
        assert!(report.flagged.is_empty(), "{name}: {:?}", report.flagged);
        assert!(report.skipped >= 1, "{name}: {report:?}");
        let waiting = held(&folder);
        assert_eq!(waiting.item_id, bound.item_id, "{name}");
        assert_eq!(waiting.content_hash, bound.content_hash, "{name}");
        assert!(waiting.held.is_none(), "{name}: {:?}", waiting.held);

        let edited = [bytes.as_slice(), b"."].concat();
        std::fs::write(dir.path().join(name), &edited).unwrap();
        let report = folder.scan().unwrap();
        assert_eq!(report.updated, 1, "{name}: {report:?}");
        assert_eq!(held(&folder).content_hash, state::hash(&edited), "{name}");
    }
}

fn note_where_a_file_item_was(note: &str) -> (ScannedDir, Folder, String) {
    let (dir, folder) = scanned_folder();
    std::fs::write(dir.path().join("archive.bin"), [0x83; 4096]).unwrap();
    assert_eq!(folder.scan().unwrap().created, 1);
    std::fs::rename(dir.path().join("archive.bin"), dir.path().join("notes.md")).unwrap();
    assert_eq!(folder.scan().unwrap().renamed, 1);
    let file_item = state::bound_at(&folder.core.conn().unwrap(), "notes.md")
        .unwrap()
        .unwrap()
        .item_id;
    std::fs::rename(dir.path().join("notes.md"), dir.path().join("moved.md")).unwrap();
    std::fs::write(dir.path().join("notes.md"), note).unwrap();
    (dir, folder, file_item)
}

#[test]
fn a_new_note_where_a_moved_file_item_was_is_read_as_a_note() {
    let note = "---\ntitle: Fresh\ntags: [kept]\n---\nthe body\n![[y.png]]\n";
    let (dir, folder, file_item) = note_where_a_file_item_was(note);
    std::fs::write(dir.path().join("y.png"), [7, 7, 5]).unwrap();
    let report = folder.scan().unwrap();
    assert!(report.flagged.is_empty(), "{:?}", report.flagged);
    let bound = |path: &str| state::bound_at(&folder.core.conn().unwrap(), path).unwrap();
    let moved = bound("moved.md").unwrap();
    assert_eq!(moved.item_id, file_item, "the file item lost its file");
    assert!(moved.presentation.is_none() && moved.held.is_none());
    let fresh = bound("notes.md").unwrap();
    assert_ne!(fresh.item_id, file_item, "the new note took the file item");
    assert!(fresh.held.is_none(), "{:?}", fresh.held);
    let item = folder.core.get(&fresh.item_id).unwrap().unwrap();
    assert_eq!(item.r#type, "core.note");
    assert_eq!(
        item.properties.get("body").and_then(Value::as_str),
        Some("the body\n![[y.png]]\n"),
        "the new note was created without its body"
    );
    assert_eq!(
        item.properties.get("title").and_then(Value::as_str),
        Some("Fresh")
    );
    let text = std::fs::read_to_string(dir.path().join("notes.md")).unwrap();
    assert!(
        text.contains("title: Fresh") && text.contains("the body\n"),
        "the note's file lost its frontmatter or its body: {text}"
    );
    assert!(
        bound("y.png").is_some(),
        "an embed in the new note was not followed"
    );
}

#[test]
fn a_note_that_takes_a_file_items_name_is_not_sent_as_its_bytes() {
    for watching in [true, false] {
        let (dir, folder) = scanned_folder();
        let bytes = vec![0x84; 4096];
        std::fs::write(dir.path().join("archive.bin"), &bytes).unwrap();
        std::fs::write(dir.path().join("note.md"), "a note\n").unwrap();
        assert_eq!(folder.scan().unwrap().created, 2);
        std::fs::rename(dir.path().join("archive.bin"), dir.path().join("notes.md")).unwrap();
        assert_eq!(folder.scan().unwrap().renamed, 1);
        let bound = |path: &str| state::bound_at(&folder.core.conn().unwrap(), path).unwrap();
        let file_item = bound("notes.md").unwrap();
        let note_item = bound("note.md").unwrap().item_id;
        assert_ne!(file_item.item_id, note_item);

        let note = format!("---\nmarfa_id: {note_item}\n---\na note\n").into_bytes();
        std::fs::write(dir.path().join("note.tmp"), &note).unwrap();
        std::fs::rename(dir.path().join("note.tmp"), dir.path().join("notes.md")).unwrap();
        std::fs::remove_file(dir.path().join("note.md")).unwrap();

        let mut missing = 0;
        if watching {
            let report = folder
                .scan_watching(true, Duration::from_secs(3600))
                .unwrap();
            missing += report.missing;
            assert!(report.settling.is_empty(), "{report:?}");
            assert_eq!(bound("notes.md").unwrap().item_id, note_item, "{report:?}");
        }
        let report = folder.scan().unwrap();
        missing += report.missing;
        assert_eq!(missing, 0, "watching {watching}: the note went missing");
        let now = bound("notes.md").unwrap();
        assert_eq!(now.item_id, note_item, "watching {watching}: {report:?}");
        assert!(now.held.is_none(), "watching {watching}: {:?}", now.held);
        assert_eq!(
            now.content_hash,
            state::hash(&note),
            "watching {watching}: the file is not the note"
        );
        let held = folder.core.get(&file_item.item_id).unwrap().unwrap();
        let item = folder.core.get(&note_item).unwrap().unwrap();
        let catalog = crate::catalog::load(&folder.core.conn().unwrap()).unwrap();
        assert!(bytes_of(&held, &catalog).is_some());
        assert_eq!(item.r#type, "core.note", "watching {watching}");
        assert_ne!(item.state, ItemState::Trashed, "watching {watching}");
        assert_eq!(
            item.properties.get("body").and_then(Value::as_str),
            Some("a note\n"),
            "watching {watching}: the note lost its body"
        );
    }
}

fn large_text_folder() -> (ScannedDir, Folder) {
    scanned_folder_with(
        serde_json::json!({ "query": {}, "defaults": { "type": "user.large_text" } }),
        Some(serde_json::json!([
            {
                "id": "user.large_text",
                "display_hints": { "title_field": "title", "body_field": "body" },
                "fields": {
                    "title": { "type": "string" },
                    "body": { "type": "string", "max_length": 1_000_000 },
                },
            },
        ])),
    )
}

#[test]
fn status_reads_a_file_item_at_a_document_name_as_its_item() {
    let binary: Vec<u8> = (0..4096).map(|at| 0x80 | (at % 64) as u8).collect();
    let large = "\u{1}".repeat(200_000);
    let mut latin1 = b"caf".to_vec();
    latin1.extend([0xe9, b'\n']);
    for ext in ["md", "markdown", "txt"] {
        let (dir, folder) = large_text_folder();
        let path = |name: &str| dir.path().join(name);
        std::fs::write(path("archive.bin"), &binary).unwrap();
        std::fs::write(path("large.bin"), &large).unwrap();
        assert_eq!(folder.scan().unwrap().created, 2, "{ext}");
        let (archive, big) = (format!("archive.{ext}"), format!("large.{ext}"));
        std::fs::rename(path("archive.bin"), path(&archive)).unwrap();
        std::fs::rename(path("large.bin"), path(&big)).unwrap();
        let cafe = format!("cafe.{ext}");
        std::fs::write(path(&cafe), &latin1).unwrap();
        std::fs::write(path("note.md"), &large).unwrap();

        for when in ["renamed", "scanned"] {
            let status = folder.status().unwrap();
            let of = |name: &str| {
                status
                    .files
                    .iter()
                    .find(|file| file.path == name)
                    .unwrap_or_else(|| panic!("{ext} {when}: no status for {name}"))
                    .clone()
            };
            for name in [&archive, &big] {
                let file = of(name);
                assert_ne!(file.status, "held", "{ext} {when}: {file:?}");
                assert_eq!(file.flag, None, "{ext} {when}: {file:?}");
                assert_eq!(file.warning, None, "{ext} {when}: {file:?}");
            }
            let held = of(&cafe);
            assert_eq!(
                (held.status, held.flag),
                ("held", Some("encoding")),
                "{ext} {when}"
            );
            assert!(of("note.md").warning.is_some(), "{ext} {when}");
            if when == "renamed" {
                let report = folder.scan().unwrap();
                assert_eq!(report.renamed, 2, "{ext}: {report:?}");
                let flagged: Vec<&str> = report.flagged.iter().map(|f| f.path.as_str()).collect();
                assert_eq!(flagged, [cafe.as_str()], "{ext}: {report:?}");
            }
        }
    }
}

#[test]
fn a_file_item_at_a_document_name_waits_for_the_settle_window() {
    let settle = Duration::from_secs(3600);
    for name in ["notes.md", "notes.markdown", "notes.txt"] {
        let (dir, folder) = scanned_folder();
        let bytes = vec![0x85; 4096];
        std::fs::write(dir.path().join("archive.bin"), &bytes).unwrap();
        assert_eq!(folder.scan().unwrap().created, 1, "{name}");
        std::fs::rename(dir.path().join("archive.bin"), dir.path().join(name)).unwrap();
        assert_eq!(folder.scan().unwrap().renamed, 1, "{name}");
        let bound = |folder: &Folder| {
            state::bound_at(&folder.core.conn().unwrap(), name)
                .unwrap()
                .unwrap_or_else(|| panic!("{name} is not bound"))
        };
        let before = bound(&folder);

        let edited = [bytes.as_slice(), b"."].concat();
        std::fs::write(dir.path().join(name), &edited).unwrap();
        std::fs::write(dir.path().join("witness.bin"), [7, 7, 6]).unwrap();
        let report = folder.scan_watching(true, settle).unwrap();
        let mut settling = report.settling.clone();
        settling.sort();
        assert_eq!(settling, [name, "witness.bin"], "{name}: {report:?}");
        assert_eq!(report.updated, 0, "{name}: {report:?}");
        let waiting = bound(&folder);
        assert_eq!(waiting.item_id, before.item_id, "{name}");
        assert_eq!(waiting.content_hash, before.content_hash, "{name}");

        let report = folder.scan_watching(false, Duration::ZERO).unwrap();
        assert_eq!(report.updated, 1, "{name}: {report:?}");
        assert_eq!(bound(&folder).content_hash, state::hash(&edited), "{name}");
    }
}

#[test]
fn a_new_note_where_a_moved_file_item_was_does_not_wait_for_the_settle_window() {
    let (dir, folder, file_item) = note_where_a_file_item_was("---\ntitle: Fresh\n---\nbody\n");
    let report = folder
        .scan_watching(true, Duration::from_secs(3600))
        .unwrap();
    assert!(
        !report.settling.iter().any(|path| path == "notes.md"),
        "{report:?}"
    );
    assert_eq!(report.created, 1, "{report:?}");
    let fresh = state::bound_at(&folder.core.conn().unwrap(), "notes.md")
        .unwrap()
        .expect("the new note is not bound");
    assert_ne!(fresh.item_id, file_item);
    assert_eq!(
        fresh.content_hash,
        state::hash(&std::fs::read(dir.path().join("notes.md")).unwrap())
    );
}

#[test]
fn a_file_items_bytes_at_a_document_name_embed_nothing() {
    for name in ["notes.md", "notes.markdown"] {
        let (dir, folder) = scanned_folder_with(
            serde_json::json!({ "query": { "types": ["core.note", "core.file.audio"] } }),
            None,
        );
        let path = |file: &str| dir.path().join(file);
        std::fs::write(path("archive.mp3"), "![[x.png]]\n").unwrap();
        std::fs::write(path("x.png"), [7, 7, 7]).unwrap();
        let report = folder.scan().unwrap();
        assert_eq!(report.created, 1, "{name}: {report:?}");
        std::fs::rename(path("archive.mp3"), path(name)).unwrap();
        // The witness: a note's embed in the same scan is followed.
        std::fs::write(path("note.md"), "a note\n![[y.png]]\n").unwrap();
        std::fs::write(path("y.png"), [7, 7, 8]).unwrap();
        let report = folder.scan().unwrap();
        assert_eq!(report.renamed, 1, "{name}: {report:?}");
        let bound = |file: &str| state::bound_at(&folder.core.conn().unwrap(), file).unwrap();
        assert!(bound("y.png").is_some(), "{name}: {report:?}");
        assert!(
            bound("x.png").is_none(),
            "{name}: an embed in a file item's bytes was followed"
        );
        assert_eq!(report.created, 2, "{name}: {report:?}");
        assert!(report.embeds.is_empty(), "{name}: {:?}", report.embeds);
        let item = folder
            .core
            .get(&bound(name).unwrap().item_id)
            .unwrap()
            .unwrap();
        assert_eq!(item.r#type, "core.file.audio", "{name}");
    }
}

#[test]
fn a_file_item_moved_from_a_document_name_is_followed_whatever_the_query_says() {
    // The witness first: from a name that is no document, the move is followed though the query holds no type for `archive.bin`.
    for via in [None, Some("notes.md"), Some("notes.markdown")] {
        let (dir, folder) = scanned_folder_with(
            serde_json::json!({ "query": { "types": ["core.note", "core.file.audio"] } }),
            None,
        );
        let path = |file: &str| dir.path().join(file);
        std::fs::write(path("archive.mp3"), [7, 7, 7]).unwrap();
        assert_eq!(folder.scan().unwrap().created, 1, "{via:?}");
        let mut at = "archive.mp3";
        if let Some(via) = via {
            std::fs::rename(path(at), path(via)).unwrap();
            assert_eq!(folder.scan().unwrap().renamed, 1, "{via:?}");
            at = via;
        }
        let item_id = state::bound_at(&folder.core.conn().unwrap(), at)
            .unwrap()
            .unwrap()
            .item_id;
        std::fs::rename(path(at), path("archive.bin")).unwrap();
        let report = folder.scan().unwrap();
        assert_eq!(
            (report.renamed, report.missing),
            (1, 0),
            "{via:?}: {report:?}"
        );
        let bound = state::bound_at(&folder.core.conn().unwrap(), "archive.bin").unwrap();
        assert_eq!(bound.map(|bound| bound.item_id), Some(item_id), "{via:?}");
    }
}
