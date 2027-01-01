use super::edge_refusal_tests::status_of_file;
use super::test_support::{
    ScannedDir, bound_item, folder_with, landed, queued_edge_writes, scanned_folder,
    scanned_folder_with,
};
use super::*;

type Image<'a> = (&'a str, &'a str, &'a [u8], Option<&'a [u8]>);

fn added_again_over_embeds(
    n: usize,
    images: &[Image<'_>],
    attached: bool,
    embedded: bool,
) -> (ScannedDir, Folder) {
    let folder_id = format!("01a00000-0000-7000-8000-0000000024{n:02}");
    let (_, registry) = registry::tests::own_registry();
    let (dir, folder) = folder_with(
        &folder_id,
        serde_json::json!({ "query": { "types": ["core.note"] } }),
        Some(serde_json::json!([])),
    );
    let dir = ScannedDir {
        dir,
        _registry: registry,
    };
    let note = format!("01a00000-0000-7000-8000-0000000025{n:02}");
    let embeds: String = images
        .iter()
        .filter(|_| embedded)
        .map(|(_, path, _, _)| format!("![image]({path})\n"))
        .collect();
    let body = format!("The images.\n\n{embeds}");
    let at = "2026-01-01T00:00:00Z";
    let conn = folder.core.conn().unwrap();
    let catalog = crate::catalog::load(&conn).unwrap();
    let placed = |id: &str, source: &str, path: &str| {
        let mut edge =
            crate::store::testing::wire_edge(id, source, &folder_id, placement::PLACEMENT_EDGE);
        edge.properties.insert("path".into(), path.into());
        crate::store::put_server_edge(&conn, &edge).unwrap();
    };
    crate::store::put_server_item(
        &conn,
        &crate::store::testing::note(&note, "Note", &body, at),
        None,
        &catalog,
    )
    .unwrap();
    placed(&format!("placed-{note}"), &note, "Note.md");
    for (id, path, held, _) in images {
        let item = crate::store::testing::wire_item(
            id,
            "core.file.image",
            "active",
            at,
            serde_json::json!({
                "title": path.rsplit('/').next().unwrap(),
                "blob_ref": crate::blob::name_of(held),
                "mime_type": "image/png",
            }),
        );
        crate::store::put_server_item(&conn, &item, None, &catalog).unwrap();
        placed(&format!("placed-{id}"), id, path);
        if attached {
            let edge = crate::store::testing::wire_edge(
                &format!("attached-{id}"),
                id,
                &note,
                ATTACHMENT_EDGE,
            );
            crate::store::put_server_edge(&conn, &edge).unwrap();
        }
    }
    drop(conn);
    std::fs::write(
        dir.path().join("Note.md"),
        format!("---\ntitle: Note\nmarfa_id: {note}\nmarfa_version: 1\n---\n{body}"),
    )
    .unwrap();
    for (_, path, _, on_disk) in images {
        if let Some(bytes) = on_disk {
            let file = dir.path().join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, bytes).unwrap();
        }
    }
    (dir, folder)
}

fn created(folder: &Folder) -> usize {
    folder
        .core
        .queue()
        .unwrap()
        .iter()
        .filter(|write| write.kind == crate::model::WriteKind::CreateItem)
        .count()
}

#[test]
fn a_folder_added_again_takes_back_the_images_its_notes_embed() {
    let photo = b"\x89PNG\r\n\x1a\nphoto".as_slice();
    let [one, two] = [
        "01a00000-0000-7000-8000-0000000026a1",
        "01a00000-0000-7000-8000-0000000026a2",
    ];
    // The witness: an image attached to no note the folder holds is not the folder's, so its file is sent as new.
    let (_dir, folder) = added_again_over_embeds(
        0,
        &[(one, "Pictures/photo.png", photo, Some(photo))],
        false,
        true,
    );
    folder.scan().unwrap();
    assert_eq!(created(&folder), 1);
    assert_ne!(
        bound_item(&folder, "Pictures/photo.png").as_deref(),
        Some(one)
    );

    let (_dir, folder) = added_again_over_embeds(
        1,
        &[
            (one, "Pictures/photo.png", photo, Some(photo)),
            (two, "Copies/photo.png", photo, Some(photo)),
        ],
        true,
        true,
    );
    let report = folder.scan().unwrap();
    assert_eq!(created(&folder), 0, "{report:?}");
    assert_eq!(
        bound_item(&folder, "Pictures/photo.png").as_deref(),
        Some(one)
    );
    assert_eq!(
        bound_item(&folder, "Copies/photo.png").as_deref(),
        Some(two)
    );
}

#[test]
fn a_folder_added_again_takes_back_a_large_embedded_image() {
    let large: Vec<u8> = (0..8 << 20).map(|at| (at % 251) as u8).collect();
    let id = "01a00000-0000-7000-8000-0000000026b1";
    let (_dir, folder) = added_again_over_embeds(
        2,
        &[(id, "Pictures/large.png", &large, Some(&large))],
        true,
        true,
    );
    folder.scan().unwrap();
    assert_eq!(created(&folder), 0);
    assert_eq!(
        bound_item(&folder, "Pictures/large.png").as_deref(),
        Some(id)
    );
}

#[test]
fn a_folder_added_again_judges_an_embedded_image_whose_bytes_differ_and_takes_back_none_whose_path_does()
 {
    let (held, changed) = (
        b"\x89PNG\r\n\x1a\nheld".as_slice(),
        b"\x89PNG\r\n\x1a\nnew".as_slice(),
    );
    let [kept, elsewhere] = [
        "01a00000-0000-7000-8000-0000000026c1",
        "01a00000-0000-7000-8000-0000000026c2",
    ];
    let (_dir, folder) = added_again_over_embeds(
        3,
        &[(kept, "Pictures/photo.png", held, Some(changed))],
        true,
        true,
    );
    folder.scan().unwrap();
    assert_eq!(created(&folder), 0, "the changed bytes became a new item");
    assert_eq!(
        bound_item(&folder, "Pictures/photo.png").as_deref(),
        Some(kept)
    );
    let bound = super::state::bound_at(&folder.core.conn().unwrap(), "Pictures/photo.png")
        .unwrap()
        .unwrap();
    assert!(bound.unproven(), "{bound:?}");

    let (dir, folder) = added_again_over_embeds(
        4,
        &[(elsewhere, "Elsewhere/photo.png", held, None)],
        true,
        true,
    );
    std::fs::create_dir_all(dir.path().join("Pictures")).unwrap();
    std::fs::write(dir.path().join("Pictures/photo.png"), held).unwrap();
    std::fs::write(
        dir.path().join("Note.md"),
        std::fs::read_to_string(dir.path().join("Note.md"))
            .unwrap()
            .replace("Elsewhere/photo.png", "Pictures/photo.png"),
    )
    .unwrap();
    folder.scan().unwrap();
    assert_eq!(created(&folder), 1);
    assert_ne!(
        bound_item(&folder, "Pictures/photo.png").as_deref(),
        Some(elsewhere)
    );
}

#[test]
fn a_folder_added_again_takes_back_no_image_only_another_file_embeds() {
    let photo = b"\x89PNG\r\n\x1a\nphoto".as_slice();
    let id = "01a00000-0000-7000-8000-0000000026d1";
    let (dir, folder) = added_again_over_embeds(
        5,
        &[(id, "Pictures/photo.png", photo, Some(photo))],
        true,
        false,
    );
    std::fs::write(
        dir.path().join("Other.md"),
        "---\ntitle: Other\n---\n![image](Pictures/photo.png)\n",
    )
    .unwrap();
    folder.scan().unwrap();
    assert_ne!(
        bound_item(&folder, "Pictures/photo.png").as_deref(),
        Some(id)
    );
    assert_eq!(created(&folder), 2);
}

fn scanned_over_an_unread_attachment(
    n: usize,
    answers: Option<Vec<crate::scripted::Answer>>,
    renew: Option<fn(&std::path::Path) -> crate::http::Renew>,
) -> (
    Result<ScanReport>,
    Folder,
    ScannedDir,
    Option<crate::scripted::Scripted>,
) {
    let (folder, dir, server, _) = over_an_unread_attachment(n, answers, renew, |dir| {
        std::fs::write(dir.join("New.md"), "A new note.\n").unwrap();
    });
    let scanned = folder.scan();
    if let Some(server) = &server {
        assert!(!server.seen("/items/bulk-get").is_empty());
    }
    (scanned, folder, dir, server)
}

fn over_an_unread_attachment(
    n: usize,
    answers: Option<Vec<crate::scripted::Answer>>,
    renew: Option<fn(&std::path::Path) -> crate::http::Renew>,
    prepare: impl FnOnce(&std::path::Path),
) -> (
    Folder,
    ScannedDir,
    Option<crate::scripted::Scripted>,
    &'static str,
) {
    let photo = b"\x89PNG\r\n\x1a\nphoto".as_slice();
    let id = "01a00000-0000-7000-8000-0000000026e1";
    let (dir, folder) = added_again_over_embeds(
        n,
        &[(id, "Pictures/photo.png", photo, Some(photo))],
        true,
        true,
    );
    {
        let conn = folder.core.conn().unwrap();
        crate::store::evict_item(&conn, id, &[ATTACHMENT_EDGE.to_string()]).unwrap();
        crate::store::meta_set(&conn, crate::store::META_EVENT_CURSOR, "10").unwrap();
        crate::store::meta_set(&conn, crate::reach::FENCE, crate::scripted::FENCE).unwrap();
        crate::store::meta_set(
            &conn,
            crate::store::META_INSTANCE_ID,
            crate::scripted::INSTANCE,
        )
        .unwrap();
        crate::store::meta_set(&conn, crate::store::META_SLICE_TYPES, "[\"core.note\"]").unwrap();
        crate::store::meta_set(&conn, crate::store::META_SLICE_TIER, "library").unwrap();
    }
    let attachments = folder.core.edges_of_type(ATTACHMENT_EDGE).unwrap();
    assert_eq!(attachments.len(), 1);
    assert!(folder.core.get(id).unwrap().is_none());
    drop(folder);
    prepare(dir.path());
    let server = answers.map(|answers| {
        let server = crate::scripted::Scripted::start();
        server.on(
            "/items/bulk-get",
            answers
                .into_iter()
                .map(|answer| match answer {
                    crate::scripted::Answer::Json { status: 404, .. } => {
                        crate::scripted::json(200, r#"{"data":[],"metadata":[],"listed":[]}"#)
                    }
                    other => other,
                })
                .map(crate::scripted::certified)
                .collect(),
        );
        server.on(
            "/items",
            vec![crate::scripted::certified(crate::scripted::json(
                200,
                r#"{"data":[],"next_cursor":null}"#,
            ))],
        );
        server
    });
    let url = server.as_ref().map_or_else(
        || {
            let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            format!("http://127.0.0.1:{}", closed.local_addr().unwrap().port())
        },
        crate::scripted::Scripted::url,
    );
    let folder = Folder::open(
        dir.path(),
        Some(crate::Server {
            url,
            key: "fixture".into(),
        }),
    )
    .unwrap();
    if let Some(renew) = renew {
        folder.core.renew_credential_with(renew(dir.path()));
    }
    (folder, dir, server, id)
}

#[test]
fn a_scan_holds_a_file_an_unreadable_attachment_may_be_and_sends_the_rest() {
    use crate::scripted::refusal;

    // The witness: an image the server says is gone is not the file's item, so the file is sent as new beside the new note.
    let (scanned, folder, _dir, _server) =
        scanned_over_an_unread_attachment(6, Some(vec![refusal(404, "item_not_found")]), None);
    let report = scanned.unwrap();
    assert_eq!(created(&folder), 2, "{report:?}");
    assert!(report.flagged.is_empty(), "{report:?}");

    let locked: fn(&std::path::Path) -> crate::http::Renew =
        |_| Box::new(|_| Err(CoreError::Network("the keychain is locked".into())));
    let mut failed = Vec::new();
    for (case, answers, renew) in [
        ("409", Some(vec![refusal(409, "conflict")]), None),
        ("400", Some(vec![refusal(400, "invalid_request")]), None),
        ("offline", None, None),
        (
            "renewal unreachable",
            Some(vec![refusal(401, "unauthorized")]),
            Some(locked),
        ),
    ] {
        let (scanned, folder, _dir, _server) = scanned_over_an_unread_attachment(7, answers, renew);
        let report = match scanned {
            Ok(report) => report,
            Err(error) => {
                failed.push(format!("{case}: the scan failed: {error}"));
                continue;
            }
        };
        let held: Vec<_> = report
            .flagged
            .iter()
            .map(|flagged| (flagged.path.as_str(), flagged.flag))
            .collect();
        if created(&folder) != 1
            || bound_item(&folder, "New.md").is_none()
            || bound_item(&folder, "Pictures/photo.png").is_some()
            || held != [("Pictures/photo.png", "waiting")]
            || !report.flagged[0].reason.contains("cannot be read yet")
        {
            failed.push(format!("{case}: {} created, {report:?}", created(&folder)));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");

    let (scanned, _folder, _dir, _server) =
        scanned_over_an_unread_attachment(8, Some(vec![refusal(401, "unauthorized")]), None);
    assert!(
        matches!(
            &scanned,
            Err(CoreError::CopyExpired { reason, .. }) if reason == "credential_ended"
        ),
        "{scanned:?}"
    );

    let moved: fn(&std::path::Path) -> crate::http::Renew = |dir| {
        let store = dir.join(STATE_DIR).join("core.sqlite");
        Box::new(move |_| {
            let conn = rusqlite::Connection::open(&store).unwrap();
            crate::reach::pins_changed(&conn).unwrap();
            Ok("renewed".into())
        })
    };
    let (scanned, _folder, _dir, _server) = scanned_over_an_unread_attachment(
        9,
        Some(vec![
            refusal(401, "unauthorized"),
            refusal(404, "item_not_found"),
        ]),
        Some(moved),
    );
    assert!(
        scanned.as_ref().is_err_and(super::copy_changed),
        "{scanned:?}"
    );
}

fn pulled_over_an_unread_attachment(
    n: usize,
    answers: Vec<crate::scripted::Answer>,
    renew: Option<fn(&std::path::Path) -> crate::http::Renew>,
) -> (
    Result<PullReport>,
    Folder,
    ScannedDir,
    crate::scripted::Scripted,
    &'static str,
) {
    let (folder, dir, server, id) = over_an_unread_attachment(n, Some(answers), renew, |dir| {
        std::fs::remove_file(dir.join("Note.md")).unwrap();
    });
    {
        let conn = folder.core.conn().unwrap();
        let catalog = crate::catalog::load(&conn).unwrap();
        crate::store::put_server_item(
            &conn,
            &crate::store::testing::note(
                "01a00000-0000-7000-8000-0000000027a1",
                "Other",
                "Another note.",
                "2026-01-01T00:00:00Z",
            ),
            None,
            &catalog,
        )
        .unwrap();
    }
    let pulled = folder.pull();
    (pulled, folder, dir, server.unwrap(), id)
}

fn unread_attachments(report: &PullReport) -> Vec<(&str, Option<&str>, &str)> {
    report
        .embeds
        .iter()
        .filter(|flagged| flagged.flag == "attachment")
        .map(|flagged| {
            (
                flagged.path.as_str(),
                flagged.item.as_deref(),
                flagged.reason.as_str(),
            )
        })
        .collect()
}

#[test]
fn a_pull_holds_the_attachment_whose_read_is_refused_and_writes_the_rest() {
    use crate::scripted::refusal;

    // The witness: an attachment the server says is gone is neither written nor reported, and the rest is written.
    let (pulled, dir_folder, dir, _server, _) =
        pulled_over_an_unread_attachment(10, vec![refusal(404, "item_not_found")], None);
    let report = pulled.unwrap();
    assert_eq!(report.written, 2, "{report:?}");
    assert!(unread_attachments(&report).is_empty(), "{report:?}");
    assert!(dir.path().join("Note.md").is_file() && dir.path().join("Other.md").is_file());
    drop(dir_folder);

    let mut failed = Vec::new();
    for (case, answer, said) in [
        ("409", refusal(409, "conflict"), "409"),
        ("400", refusal(400, "invalid_request"), "invalid_request"),
    ] {
        let (pulled, folder, dir, server, id) =
            pulled_over_an_unread_attachment(11, vec![answer.clone(), answer], None);
        let report = match pulled {
            Ok(report) => report,
            Err(error) => {
                failed.push(format!("{case}: the pull failed: {error}"));
                continue;
            }
        };
        let held = unread_attachments(&report);
        if report.written != 2
            || !dir.path().join("Note.md").is_file()
            || !dir.path().join("Other.md").is_file()
            || held.len() != 1
            || held[0].0 != "Note.md"
            || held[0].1 != Some(id)
            || !held[0].2.contains(said)
            || !held[0].2.contains(id)
            || !held[0].2.contains("cannot be read")
        {
            failed.push(format!("{case}: {report:?}"));
            continue;
        }
        let said = |path: &str| status_of_file(&folder, path);
        let (note, other) = (said("Note.md"), said("Other.md"));
        if (note.status, note.flag) != ("held", Some("attachment"))
            || !note.reason.as_ref().is_some_and(|said| said.contains(id))
            || other.flag.is_some()
        {
            failed.push(format!("{case}: the status says {note:?} and {other:?}"));
        }
        let again = folder.pull().unwrap();
        if server.seen("/items/bulk-get").len() != 2
            || unread_attachments(&again).len() != 1
            || again.written != 0
        {
            failed.push(format!(
                "{case}: the second pull {again:?}, asked {} times",
                server.seen("/items/bulk-get").len()
            ));
        }
    }
    assert!(failed.is_empty(), "{failed:#?}");

    let (pulled, _folder, _dir, _server, _) =
        pulled_over_an_unread_attachment(12, vec![refusal(401, "unauthorized")], None);
    assert!(
        matches!(
            &pulled,
            Err(CoreError::CopyExpired { reason, .. }) if reason == "credential_ended"
        ),
        "{pulled:?}"
    );
}

#[test]
fn a_folder_reads_its_embeds_again_once_and_keeps_only_an_outside_file_s_attachment() {
    for (types, inside) in [
        (serde_json::json!(["core.note"]), false),
        (serde_json::json!(["core.note", "core.file"]), true),
    ] {
        let (dir, folder) =
            scanned_folder_with(serde_json::json!({ "query": { "types": types } }), None);
        std::fs::write(dir.path().join("photo.png"), [7, 7, 5]).unwrap();
        std::fs::write(
            dir.path().join("a.md"),
            "---\ntitle: A\n---\n![](photo.png)\n",
        )
        .unwrap();
        folder.scan().unwrap();
        let (a, file) = (landed(&folder, "a.md"), landed(&folder, "photo.png"));
        {
            let conn = folder.core.conn().unwrap();
            conn.execute("DELETE FROM queue", []).unwrap();
            conn.execute(
                "DELETE FROM edges WHERE edge_type IN (?1, ?2)",
                [LINK_EDGE, ATTACHMENT_EDGE],
            )
            .unwrap();
            let edge = crate::store::testing::wire_edge("embedded", &file, &a, ATTACHMENT_EDGE);
            crate::store::put_server_edge(&conn, &edge).unwrap();
            let bound = state::bound_at(&conn, "a.md").unwrap().unwrap();
            state::bind(
                &conn,
                &state::Bound {
                    links: Vec::new(),
                    embeds: Vec::new(),
                    lines: vec![state::Line {
                        edge_type: ATTACHMENT_EDGE.into(),
                        end: marfa_rules::catalog::End::To,
                        other: file.clone(),
                    }],
                    ..bound
                },
            )
            .unwrap();
            crate::store::meta_delete(&conn, scan::EMBEDS_REREAD).unwrap();
        }
        folder.scan().unwrap();
        let mut wanted = vec![("create", a.clone(), LINK_EDGE.to_string(), file.clone())];
        if inside {
            wanted.push(("delete", "embedded".into(), String::new(), String::new()));
        }
        wanted.sort();
        assert_eq!(queued_edge_writes(&folder), wanted, "inside: {inside}");

        folder
            .core
            .conn()
            .unwrap()
            .execute("DELETE FROM queue", [])
            .unwrap();
        folder.scan().unwrap();
        assert_eq!(queued_edge_writes(&folder), [], "inside: {inside}");
    }
}

#[test]
fn an_embed_taken_out_leaves_its_attachment_written_as_a_line() {
    let (dir, folder) = scanned_folder_with(
        serde_json::json!({ "query": { "types": ["core.note"] } }),
        None,
    );
    std::fs::write(dir.path().join("photo.png"), [7, 7, 5]).unwrap();
    std::fs::write(
        dir.path().join("a.md"),
        "---\ntitle: A\n---\nsee ![](photo.png)\n",
    )
    .unwrap();
    folder.scan().unwrap();
    let (a, file) = (landed(&folder, "a.md"), landed(&folder, "photo.png"));
    folder.pull().unwrap();
    assert!(
        !std::fs::read_to_string(dir.path().join("a.md"))
            .unwrap()
            .contains("has-attachment"),
        "a line repeats the attachment the embed shows"
    );

    std::fs::write(dir.path().join("a.md"), "---\ntitle: A\n---\nsee\n").unwrap();
    folder.scan().unwrap();
    let held = |edge_type: &str, from: &str, to: &str| {
        folder
            .core
            .edges_from(from)
            .unwrap()
            .iter()
            .any(|edge| edge.edge_type == edge_type && edge.to_id == to)
    };
    assert!(!held(LINK_EDGE, &a, &file), "the embed's reference stayed");
    assert!(
        held(ATTACHMENT_EDGE, &file, &a),
        "the attachment went with the embed"
    );
    folder.pull().unwrap();
    let text = std::fs::read_to_string(dir.path().join("a.md")).unwrap();
    assert!(
        text.contains("has-attachment: [\"[[photo.png]]\"]"),
        "the attachment the body no longer shows is in no line: {text}"
    );
}

#[test]
fn an_embed_reads_as_the_attached_file_before_a_referenced_one_of_its_name() {
    let (_dir, folder) = scanned_folder();
    let conn = folder.core.conn().unwrap();
    let catalog = crate::catalog::load(&conn).unwrap();
    let at = "2026-01-01T00:00:00Z";
    let note = "01a00000-0000-7000-8000-000000002601";
    crate::store::put_server_item(
        &conn,
        &crate::store::testing::note(note, "Note", "![[pic.png]]", at),
        None,
        &catalog,
    )
    .unwrap();
    for (id, held, edge_type) in [
        (
            "01a00000-0000-7000-8000-000000002602",
            "attached",
            ATTACHMENT_EDGE,
        ),
        (
            "01a00000-0000-7000-8000-000000002603",
            "referenced",
            LINK_EDGE,
        ),
    ] {
        let item = crate::store::testing::wire_item(
            id,
            "core.file.image",
            "active",
            at,
            serde_json::json!({
                "title": "pic.png",
                "blob_ref": crate::blob::name_of(held.as_bytes()),
                "mime_type": "image/png",
            }),
        );
        crate::store::put_server_item(&conn, &item, None, &catalog).unwrap();
        let (source, target) = if edge_type == ATTACHMENT_EDGE {
            (id, note)
        } else {
            (note, id)
        };
        let edge = crate::store::testing::wire_edge(held, source, target, edge_type);
        crate::store::put_server_edge(&conn, &edge).unwrap();
    }
    let host = crate::store::item_by_id(&conn, note).unwrap().unwrap();
    let shown = embeds::shown_in(&conn, &host, "Note.md", "![[pic.png]]", &catalog).unwrap();
    drop(conn);
    assert_eq!(
        shown
            .iter()
            .map(|shown| shown.item.as_deref())
            .collect::<Vec<_>>(),
        [Some("01a00000-0000-7000-8000-000000002602")],
        "the embed did not read as the file attached to the item"
    );
}

#[test]
fn a_folder_reading_again_keeps_an_outside_file_s_attachment_a_link_also_names() {
    let (dir, folder) = scanned_folder_with(
        serde_json::json!({ "query": { "types": ["core.note"] } }),
        None,
    );
    std::fs::write(dir.path().join("photo.png"), [7, 7, 5]).unwrap();
    std::fs::write(
        dir.path().join("a.md"),
        "---\ntitle: A\n---\n[[photo.png]] ![](photo.png)\n",
    )
    .unwrap();
    folder.scan().unwrap();
    let (a, file) = (landed(&folder, "a.md"), landed(&folder, "photo.png"));
    {
        let conn = folder.core.conn().unwrap();
        conn.execute("DELETE FROM queue", []).unwrap();
        conn.execute(
            "DELETE FROM edges WHERE edge_type IN (?1, ?2)",
            [LINK_EDGE, ATTACHMENT_EDGE],
        )
        .unwrap();
        for edge in [
            crate::store::testing::wire_edge("embedded", &file, &a, ATTACHMENT_EDGE),
            crate::store::testing::wire_edge("linked", &a, &file, LINK_EDGE),
        ] {
            crate::store::put_server_edge(&conn, &edge).unwrap();
        }
        let bound = state::bound_at(&conn, "a.md").unwrap().unwrap();
        state::bind(
            &conn,
            &state::Bound {
                links: vec![file.clone()],
                embeds: Vec::new(),
                lines: vec![state::Line {
                    edge_type: ATTACHMENT_EDGE.into(),
                    end: marfa_rules::catalog::End::To,
                    other: file.clone(),
                }],
                ..bound
            },
        )
        .unwrap();
        crate::store::meta_delete(&conn, scan::EMBEDS_REREAD).unwrap();
    }
    folder.scan().unwrap();
    assert_eq!(
        queued_edge_writes(&folder),
        [],
        "the attachment of a file outside the query went"
    );
}

#[test]
fn a_new_embed_of_an_outside_file_a_link_names_attaches_it() {
    let (dir, folder) = scanned_folder_with(
        serde_json::json!({ "query": { "types": ["core.note"] } }),
        None,
    );
    std::fs::write(dir.path().join("photo.png"), [7, 7, 5]).unwrap();
    std::fs::write(
        dir.path().join("b.md"),
        "---\ntitle: B\n---\n![](photo.png)\n",
    )
    .unwrap();
    folder.scan().unwrap();
    let file = landed(&folder, "photo.png");
    std::fs::write(
        dir.path().join("a.md"),
        format!("---\ntitle: A\n---\n[[{file}]]\n"),
    )
    .unwrap();
    folder.scan().unwrap();
    let a = landed(&folder, "a.md");
    let held = |edge_type: &str, from: &str, to: &str| {
        folder
            .core
            .edges_from(from)
            .unwrap()
            .iter()
            .any(|edge| edge.edge_type == edge_type && edge.to_id == to)
    };
    assert!(
        held(LINK_EDGE, &a, &file),
        "the link named no file, so the embed below is not one a link named first"
    );
    assert!(
        !held(ATTACHMENT_EDGE, &file, &a),
        "a link attached the file"
    );
    std::fs::write(
        dir.path().join("a.md"),
        format!("---\ntitle: A\n---\n[[{file}]] ![](photo.png)\n"),
    )
    .unwrap();
    folder.scan().unwrap();
    assert!(
        held(ATTACHMENT_EDGE, &file, &a),
        "a new embed of a file outside the query did not attach it"
    );
}
