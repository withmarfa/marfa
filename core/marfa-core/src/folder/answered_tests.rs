use std::path::Path;

use super::test_support::watched_notes;
use super::*;
use crate::model::{QueuedWrite, Verdict, WriteKind};
use crate::store::{self, Answered, ROWS_READ};

fn rows_read() -> usize {
    ROWS_READ.with(|read| read.replace(0))
}

fn queue(folder: &Folder) -> Vec<QueuedWrite> {
    folder.core.queue().unwrap()
}

fn item_of(folder: &Folder, path: &str) -> String {
    state::bound_at(&folder.core.conn().unwrap(), path)
        .unwrap()
        .unwrap()
        .item_id
}

fn edited(dir: &Path, folder: &Folder, name: &str, body: &str) {
    let path = dir.join(name);
    let text = std::fs::read_to_string(&path).unwrap();
    let end = text
        .strip_prefix("---\n")
        .and_then(|rest| rest.find("\n---\n"))
        .unwrap_or_else(|| panic!("{name} has no frontmatter: {text}"));
    let frontmatter = &text[..end + "---\n".len() + "\n---\n".len()];
    std::fs::write(&path, format!("{frontmatter}{body}\n")).unwrap();
    folder.scan().unwrap();
}

fn tagged(dir: &Path, folder: &Folder, name: &str, tag: &str) {
    let path = dir.join(name);
    let text = std::fs::read_to_string(&path).unwrap();
    let rest = text
        .strip_prefix("---\n")
        .unwrap_or_else(|| panic!("{name} has no frontmatter: {text}"));
    let rest: String = rest
        .split_inclusive('\n')
        .filter(|line| !line.starts_with("tags:"))
        .collect();
    std::fs::write(&path, format!("---\ntags: [{tag}]\n{rest}")).unwrap();
    folder.scan().unwrap();
}

fn answered(folder: &Folder, verdict: Verdict, copy: Option<&str>) -> Vec<QueuedWrite> {
    let conn = folder.core.conn().unwrap();
    let waiting = store::read_writes(&conn, "WHERE verdict IS NULL", []).unwrap();
    let answer = r#"{"error":{"code":"validation_error","message":"not taken"}}"#;
    for row in &waiting {
        store::mark_sent(&conn, &row.id).unwrap();
        store::record_verdict(
            &conn,
            &row.id,
            &Answered {
                verdict,
                reason: (verdict == Verdict::Refused).then_some("validation_error"),
                answer: (verdict == Verdict::Refused).then_some(answer),
                conflicted_copy_id: copy,
            },
        )
        .unwrap();
    }
    waiting
}

fn sent_long_ago(folder: &Folder, item: &str, count: usize) -> Vec<String> {
    let conn = folder.core.conn().unwrap();
    (0..count)
        .map(|n| {
            let id = format!("long-ago-{n}");
            conn.execute(
                "INSERT INTO queue (id, kind, item_id, idempotency_key, payload, sent, verdict, queued_at, answered_at)
                 VALUES (?1, 'update_item', ?2, ?1, '{\"properties\":{\"body\":\"then\"}}', 1, 'accepted',
                         '2026-01-01T00:00:00Z', '2026-01-01T00:00:01Z')",
                [&id, item],
            )
            .unwrap();
            id
        })
        .collect()
}

fn flagged(folder: &Folder, path: &str) -> (Option<&'static str>, Option<String>) {
    let file = folder
        .status()
        .unwrap()
        .files
        .into_iter()
        .find(|file| file.path == path)
        .unwrap_or_else(|| panic!("no status for {path}"));
    (file.flag, file.reason)
}

fn refused_in_status(folder: &Folder, path: &str) -> bool {
    let (flag, reason) = flagged(folder, path);
    flag == Some("refused") && reason.is_some_and(|reason| reason.contains("validation_error"))
}

#[test]
fn a_folder_that_sent_hundreds_of_edits_keeps_only_what_it_still_needs() {
    let (dir, folder, _server, _passes) = watched_notes(&["a.md"]);
    for n in 0..300 {
        edited(dir.path(), &folder, "a.md", &format!("edit {n}"));
        assert!(
            !answered(&folder, Verdict::Accepted, None).is_empty(),
            "edit {n} queued no write"
        );
        folder.drain().unwrap();
    }
    let left = queue(&folder);
    assert!(
        left.len() <= 1,
        "{} answered writes stayed in the queue",
        left.len()
    );
}

#[test]
fn the_rows_a_drain_reads_do_not_grow_with_the_writes_the_folder_sent() {
    let (dir, folder, _server, _passes) = watched_notes(&["a.md", "b.md"]);
    let mut sent = 0;
    let mut reads_after = |edits: usize| {
        for _ in 0..edits {
            edited(dir.path(), &folder, "a.md", &format!("edit {sent}"));
            answered(&folder, Verdict::Accepted, None);
            folder.drain().unwrap();
            sent += 1;
        }
        edited(dir.path(), &folder, "b.md", &format!("edit {sent}"));
        answered(&folder, Verdict::Accepted, None);
        rows_read();
        folder.drain().unwrap();
        rows_read()
    };
    let after_twenty = reads_after(20);
    assert!(
        after_twenty > 0,
        "the witness: the drain read the answer the file waited on"
    );
    let after_two_hundred_more = reads_after(200);
    assert_eq!(after_two_hundred_more, after_twenty);
}

#[test]
fn a_drain_reads_the_writes_its_files_wait_on_by_id_not_the_whole_queue() {
    let (dir, folder, _server, _passes) = watched_notes(&["a.md", "b.md"]);
    sent_long_ago(&folder, &item_of(&folder, "b.md"), 500);
    edited(dir.path(), &folder, "a.md", "edited");
    let edit = answered(&folder, Verdict::Accepted, None);
    rows_read();
    folder.settle_answers().unwrap();
    folder.make_edges_gone_before_their_move().unwrap();
    let read = rows_read();
    assert!(read <= edit.len(), "read {read} queue rows");
    // The witness: the answer the file waited on was read, and recorded.
    let bound = state::bound_at(&folder.core.conn().unwrap(), "a.md")
        .unwrap()
        .unwrap();
    assert!(
        edit.iter().all(|write| bound
            .writes
            .queued
            .iter()
            .all(|queued| queued.id != write.id)),
        "{:?}",
        bound.writes.queued
    );
}

#[test]
fn a_refused_edit_keeps_its_words_and_a_refused_tag_its_reason_once_the_answers_are_cleared() {
    let (dir, folder, _server, _passes) = watched_notes(&["a.md", "b.md"]);
    edited(dir.path(), &folder, "a.md", "words the server refused");
    tagged(dir.path(), &folder, "b.md", "kept");
    let refused = answered(&folder, Verdict::Refused, None);
    assert!(
        refused.iter().any(|row| row.kind == WriteKind::AddTag),
        "the witness: the tag was sent, {refused:?}"
    );
    folder.drain().unwrap();
    let before = folder.status().unwrap();
    assert!(refused_in_status(&folder, "a.md"), "{before:?}");
    assert!(refused_in_status(&folder, "b.md"), "{before:?}");

    folder.drain().unwrap();
    folder.drain().unwrap();
    assert_eq!(folder.status().unwrap(), before);
    let left = queue(&folder);
    assert!(
        left.iter().any(|row| row.kind == WriteKind::UpdateItem
            && row.verdict == Some(Verdict::Refused)
            && store::payload_of(&folder.core.conn().unwrap(), &row.id)
                .unwrap()
                .contains("words the server refused")),
        "the refused edit's words left the queue: {left:?}"
    );
    assert!(
        !left.iter().any(|row| row.kind == WriteKind::AddTag),
        "the refused tag, which carries nothing, stayed: {left:?}"
    );
}

#[test]
fn a_conflicted_copy_stays_with_its_original_once_the_conflicted_edit_is_cleared() {
    let (dir, folder, _server, _passes) = watched_notes(&["a.md", "b.md"]);
    let (original, copy) = (item_of(&folder, "a.md"), item_of(&folder, "b.md"));
    edited(dir.path(), &folder, "a.md", "kept on the copy");
    {
        let conn = folder.core.conn().unwrap();
        store::add_tags(&conn, &copy, &[crate::CONFLICTED_COPY_TAG.into()]).unwrap();
        store::upsert_edge(
            &conn,
            &store::testing::wire_edge("derivation", &copy, &original, crate::CONFLICTED_COPY_EDGE),
        )
        .unwrap();
    }
    answered(&folder, Verdict::Conflicted, Some(&copy));
    folder.drain().unwrap();
    let before = folder.status().unwrap();
    let copies = |folder: &Folder| {
        folder
            .core
            .conflicted_copies_of(&original)
            .unwrap()
            .into_iter()
            .map(|item| item.id)
            .collect::<Vec<_>>()
    };
    assert_eq!(copies(&folder), std::slice::from_ref(&copy));

    folder.drain().unwrap();
    folder.drain().unwrap();
    assert!(
        !queue(&folder)
            .iter()
            .any(|row| row.verdict == Some(Verdict::Conflicted)),
        "the witness: the conflicted edit left the queue"
    );
    assert_eq!(copies(&folder), std::slice::from_ref(&copy));
    assert_eq!(
        folder.core.original_of_conflicted_copy(&copy).unwrap(),
        Some(original)
    );
    assert_eq!(folder.status().unwrap(), before);
}

#[test]
fn a_store_holding_thousands_of_answered_writes_is_cleared_on_its_first_pass_without_losing_a_refusal()
 {
    let (dir, folder, _server, mut passes) = watched_notes(&["a.md", "b.md"]);
    sent_long_ago(&folder, &item_of(&folder, "a.md"), 3000);
    edited(dir.path(), &folder, "b.md", "words the server refused");
    let refused = answered(&folder, Verdict::Refused, None);
    assert!(queue(&folder).len() > 3000);

    passes.run(&folder, true).unwrap();
    assert_eq!(
        queue(&folder)
            .into_iter()
            .map(|row| row.id)
            .collect::<Vec<_>>(),
        refused
            .iter()
            .filter(|row| row.kind == WriteKind::UpdateItem)
            .map(|row| row.id.clone())
            .collect::<Vec<_>>(),
        "the queue holds more than the refused edit"
    );
    assert!(refused_in_status(&folder, "b.md"));
}

#[test]
fn an_answer_recorded_before_the_folder_read_it_stays_until_the_file_records_it() {
    let (dir, folder, _server, _passes) = watched_notes(&["a.md", "b.md"]);
    tagged(dir.path(), &folder, "a.md", "kept");
    let refused = answered(&folder, Verdict::Refused, None);
    let tag = refused
        .iter()
        .find(|row| row.kind == WriteKind::AddTag)
        .expect("the tag was sent")
        .id
        .clone();
    let unnamed = sent_long_ago(&folder, &item_of(&folder, "b.md"), 1);

    assert_eq!(folder.clear_answered().unwrap(), 1);
    let ids: Vec<String> = queue(&folder).into_iter().map(|row| row.id).collect();
    assert!(ids.contains(&tag), "{ids:?}");
    assert!(!ids.contains(&unnamed[0]), "the witness: {ids:?}");

    folder.drain().unwrap();
    assert!(refused_in_status(&folder, "a.md"));
    folder.drain().unwrap();
    assert!(!queue(&folder).iter().any(|row| row.id == tag));
    assert!(refused_in_status(&folder, "a.md"));
}

#[test]
fn a_pull_writes_over_no_edit_whose_refusal_a_stopped_run_did_not_record() {
    for (verdict, keeps) in [(Verdict::Refused, true), (Verdict::Accepted, false)] {
        let (dir, folder, _server, _passes) = watched_notes(&["a.md"]);
        edited(dir.path(), &folder, "a.md", "mine");
        assert_eq!(answered(&folder, verdict, None).len(), 1);
        super::test_support::changed_elsewhere(&folder, &item_of(&folder, "a.md"), "theirs\n");

        folder.pull().unwrap();
        let text = std::fs::read_to_string(dir.path().join("a.md")).unwrap();
        assert_eq!(text.contains("mine"), keeps, "{verdict:?}: {text}");
        assert_eq!(refused_in_status(&folder, "a.md"), keeps, "{verdict:?}");
    }
}

#[test]
fn a_drain_cut_short_by_a_rate_limit_records_its_answers_before_they_leave_the_queue() {
    let (dir, folder, server, _passes) = watched_notes(&["a.md", "b.md"]);
    tagged(dir.path(), &folder, "a.md", "kept");
    let refused = answered(&folder, Verdict::Refused, None);
    edited(dir.path(), &folder, "b.md", "sent later");
    let b = item_of(&folder, "b.md");
    server.on(
        &format!("/items/{b}"),
        (0..4)
            .map(|_| crate::scripted::refusal(429, "rate_limited"))
            .collect(),
    );

    let cut = folder.drain().unwrap();
    assert!(cut.report.unavailable.is_some(), "{cut:?}");
    assert!(refused_in_status(&folder, "a.md"));
    folder.drain().unwrap();
    let left = queue(&folder);
    assert!(
        refused
            .iter()
            .filter(|row| row.kind == WriteKind::AddTag)
            .all(|tag| left.iter().all(|row| row.id != tag.id)),
        "{left:?}"
    );
    assert!(
        left.iter()
            .any(|row| row.item_id.as_deref() == Some(b.as_str()) && row.verdict.is_none()),
        "the edit the server could not take left the queue: {left:?}"
    );
    assert!(refused_in_status(&folder, "a.md"));
}

#[test]
fn a_drain_with_nothing_to_send_clears_the_answers_and_leaves_the_copy_as_it_was() {
    let (dir, folder, _server, _passes) = watched_notes(&["a.md"]);
    edited(dir.path(), &folder, "a.md", "edited");
    let edit = answered(&folder, Verdict::Accepted, None);
    folder.drain().unwrap();
    assert!(
        queue(&folder).iter().any(|row| row.id == edit[0].id),
        "the witness: the answer is in the queue"
    );
    let marks = || {
        let conn = folder.core.conn().unwrap();
        (
            store::copy_revision(&conn).unwrap(),
            store::last_change(&conn, store::Changes::Items).unwrap(),
        )
    };
    let before = marks();

    folder.drain().unwrap();
    assert_eq!(queue(&folder), []);
    assert_eq!(marks(), before, "clearing an answer changed the copy");
}

#[test]
fn clearing_an_answered_edit_renders_its_file_no_more() {
    let (dir, folder, _server, mut passes) = watched_notes(&["a.md", "b.md"]);
    let (a, b) = (item_of(&folder, "a.md"), item_of(&folder, "b.md"));
    edited(dir.path(), &folder, "a.md", "edited");
    let edit = answered(&folder, Verdict::Accepted, None);
    // An answer stays while a write that waits depends on it.
    let conn = folder.core.conn().unwrap();
    conn.execute(
        "INSERT INTO queue (id, kind, idempotency_key, payload, verdict, queued_at, depends_on)
         VALUES ('waits', 'delete_extension', 'waits', '{}', 'dead', '2026-01-01T00:00:00Z', json_array(?1))",
        [&edit[0].id],
    )
    .unwrap();
    drop(conn);
    passes.run(&folder, false).unwrap();
    assert!(
        queue(&folder).iter().any(|row| row.id == edit[0].id),
        "the witness: the answer is in the queue"
    );
    let conn = folder.core.conn().unwrap();
    conn.execute("DELETE FROM queue WHERE id = 'waits'", [])
        .unwrap();
    drop(conn);
    super::test_support::rendered();

    edited(dir.path(), &folder, "b.md", "edited too");
    answered(&folder, Verdict::Accepted, None);
    passes.run(&folder, false).unwrap();
    assert!(
        !queue(&folder).iter().any(|row| row.id == edit[0].id),
        "the pass kept the answer"
    );
    let rendered = super::test_support::rendered_items();
    assert!(
        !rendered.contains(&a),
        "a.md was rendered again: {rendered:?}"
    );
    assert!(rendered.iter().all(|id| *id == b), "{rendered:?}");
}

// A record can list a waiting move among the sends its file is based on.
#[test]
fn an_answer_to_a_write_of_an_edge_gives_a_file_no_version_of_its_note() {
    let (dir, folder) =
        super::test_support::answered_notes_in(serde_json::json!({ "query": {} }), &["a.md"]);
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    std::fs::rename(dir.path().join("a.md"), dir.path().join("sub/a.md")).unwrap();
    assert_eq!(folder.scan().unwrap().renamed, 1);
    let write = answered(&folder, Verdict::Accepted, None).remove(0);
    assert!(write.edge_id.is_some(), "the witness: {write:?}");
    {
        let conn = folder.core.conn().unwrap();
        let mut bound = state::bound_at(&conn, "sub/a.md").unwrap().unwrap();
        let sent = bases::Generation::sent(&write.id, 1, Some(1), true);
        bound.bases.add_sent(sent, None);
        state::bind(&conn, &bound).unwrap();
        conn.execute(
            "INSERT INTO answer_receipts
               (write_id, subject, id, version, updated_at, removal, answered_at, seen)
             VALUES (?1, 'edge', ?2, 7, '2026-01-01T00:00:00Z', 0, ?3, 1)",
            rusqlite::params![write.id, write.edge_id, store::now_millis()],
        )
        .unwrap();
    }

    folder.settle_answers().unwrap();

    let bound = state::bound_at(&folder.core.conn().unwrap(), "sub/a.md")
        .unwrap()
        .unwrap();
    assert_eq!(bound.bases.sent_writes(), Vec::<String>::new());
    assert!(
        bound.bases.held.iter().all(|known| known.version == 1),
        "{:?}",
        bound.bases
    );
}

#[test]
fn a_write_whose_read_after_its_answer_is_owed_stays() {
    let (_dir, folder, _server, _passes) = watched_notes(&["a.md"]);
    let ids = sent_long_ago(&folder, &item_of(&folder, "a.md"), 2);
    store::meta_set(
        &folder.core.conn().unwrap(),
        &format!("receipt_pending/{}", ids[0]),
        "refused",
    )
    .unwrap();
    assert_eq!(folder.clear_answered().unwrap(), 1, "the witness");
    assert_eq!(
        queue(&folder)
            .into_iter()
            .map(|row| row.id)
            .collect::<Vec<_>>(),
        [ids[0].clone()]
    );
}

#[test]
fn the_body_write_a_waiting_link_edge_was_read_from_stays() {
    let (_dir, folder, _server, _passes) = watched_notes(&["a.md", "b.md"]);
    let (host, other) = (item_of(&folder, "a.md"), item_of(&folder, "b.md"));
    let ids = sent_long_ago(&folder, &host, 2);
    {
        let conn = folder.core.conn().unwrap();
        conn.execute(
            "INSERT INTO queue (id, kind, item_id, to_id, idempotency_key, payload, queued_at, depends_on)
             VALUES ('link', 'create_edge', ?1, ?2, 'link', '{\"edge_type\":\"references\"}',
                     '2026-01-01T00:00:02Z', json_array(?3))",
            [&host, &other, &ids[0]],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO body_edges (write_id, item_id, kind, other_id, body_write)
             VALUES ('link', ?1, 'link', ?2, ?3)",
            [&host, &other, &ids[0]],
        )
        .unwrap();
    }
    assert_eq!(folder.clear_answered().unwrap(), 1, "the witness");
    let left: Vec<String> = queue(&folder).into_iter().map(|row| row.id).collect();
    assert_eq!(left, [ids[0].clone(), "link".to_string()]);
}

#[test]
fn a_folder_opened_at_an_origin_it_cannot_confirm_clears_nothing() {
    let (dir, folder, _server, _passes) = watched_notes(&["a.md", "b.md"]);
    let (a, b) = (item_of(&folder, "a.md"), item_of(&folder, "b.md"));
    let long_ago = sent_long_ago(&folder, &b, 3);
    edited(dir.path(), &folder, "a.md", "edited");
    {
        let conn = folder.core.conn().unwrap();
        store::meta_set(&conn, store::META_SERVER_ORIGIN, "http://127.0.0.1:8").unwrap();
        store::meta_set(&conn, store::META_INSTANCE_ID, crate::scripted::INSTANCE).unwrap();
        store::pin(&conn, &a).unwrap();
        conn.execute("INSERT INTO body_pins (item_id) VALUES (?1)", [&a])
            .unwrap();
    }
    let pins = |folder: &Folder| {
        let conn = folder.core.conn().unwrap();
        (
            store::pinned(&conn, &a).unwrap(),
            conn.query_row("SELECT count(*) FROM body_pins", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap(),
        )
    };
    assert_eq!(pins(&folder), (true, 1));
    let before = queue(&folder);
    assert!(
        long_ago
            .iter()
            .all(|id| before.iter().any(|row| row.id == *id)),
        "{before:?}"
    );
    drop(folder);

    let moved = crate::scripted::Scripted::start();
    moved.on("/", vec![crate::scripted::json(503, "{}")]);
    let server = crate::Server {
        url: moved.url(),
        key: "fixture".into(),
    };
    let folder = Folder::open(dir.path(), Some(server)).unwrap();
    let drained = folder.drain().unwrap();
    assert!(drained.report.unavailable.is_some(), "{drained:?}");
    assert!(
        !moved.seen("/").is_empty(),
        "the identity read was not asked"
    );
    assert_eq!(queue(&folder), before, "a write left the queue");
    assert_eq!(pins(&folder), (true, 1), "the pinned item was let go");
    let conn = folder.core.conn().unwrap();
    assert_eq!(
        store::meta_get(&conn, store::META_SERVER_ORIGIN)
            .unwrap()
            .as_deref(),
        Some("http://127.0.0.1:8")
    );
    drop(conn);

    // The witness: once the origin confirms the copy's instance, the answered writes clear.
    assert_eq!(folder.clear_answered().unwrap(), 0);
    moved.on("/", vec![crate::scripted::root(crate::scripted::INSTANCE)]);
    folder.core.http().unwrap().confirm_origin().unwrap();
    assert_eq!(folder.clear_answered().unwrap(), long_ago.len());
    let left = queue(&folder);
    assert!(
        long_ago
            .iter()
            .all(|id| left.iter().all(|row| row.id != *id)),
        "{left:?}"
    );
}

fn changed_picture() -> (super::test_support::ScannedDir, Folder) {
    let (dir, folder) = super::test_support::scanned_folder();
    std::fs::write(dir.path().join("a.png"), [0x80; 8]).unwrap();
    folder.scan().unwrap();
    super::test_support::landed(&folder, "a.png");
    answered(&folder, Verdict::Accepted, None);
    folder.settle_answers().unwrap();
    std::fs::write(dir.path().join("a.png"), [0x81; 8]).unwrap();
    folder.scan().unwrap();
    (dir, folder)
}

#[test]
fn a_new_name_the_server_takes_leaves_a_pictures_refused_bytes_held() {
    let (dir, folder) = changed_picture();
    answered(&folder, Verdict::Refused, None);
    folder.settle_answers().unwrap();
    assert!(refused_in_status(&folder, "a.png"), "the witness");

    std::fs::rename(dir.path().join("a.png"), dir.path().join("b.png")).unwrap();
    folder.scan().unwrap();
    let named = answered(&folder, Verdict::Accepted, None);
    assert!(named.iter().any(|row| row.kind == WriteKind::UpdateItem));
    folder.settle_answers().unwrap();
    assert!(refused_in_status(&folder, "b.png"));
}

#[test]
fn a_picture_waits_on_no_withdrawn_change() {
    let (_dir, folder) = changed_picture();
    let waits = || {
        let conn = folder.core.conn().unwrap();
        let bound = state::bound_at(&conn, "a.png").unwrap().unwrap();
        bound.writes.queued.len()
    };
    folder.settle_answers().unwrap();
    assert_eq!(waits(), 1, "the witness");
    let conn = folder.core.conn().unwrap();
    conn.execute("DELETE FROM queue", []).unwrap();
    drop(conn);
    folder.settle_answers().unwrap();
    assert_eq!(waits(), 0);
}
