use super::test_support::{
    ScannedDir, commits_during, landed, scanned_folder_with, set_item_state,
};
use super::*;

pub(super) fn new_file_in_active_folder(state_line: &str) -> (ScannedDir, Folder, String) {
    let (dir, folder) = scanned_folder_with(
        serde_json::json!({ "query": { "state": ["active"] } }),
        None,
    );
    std::fs::write(
        dir.path().join("new.md"),
        format!("---\ntitle: new\n{state_line}---\nbody\n"),
    )
    .unwrap();
    assert_eq!(folder.scan().unwrap().created, 1);
    folder.scan().unwrap();
    let id = landed(&folder, "new.md");
    folder
        .core
        .conn()
        .unwrap()
        .execute("DELETE FROM queue", [])
        .unwrap();
    (dir, folder, id)
}

#[test]
fn a_new_file_whose_state_the_query_does_not_hold_stays_unmatched() {
    for line in ["state: archived\n", ""] {
        let (dir, folder, id) = if line.is_empty() {
            let (dir, folder) = scanned_folder_with(
                serde_json::json!({ "query": { "state": ["archived"] } }),
                None,
            );
            std::fs::write(dir.path().join("new.md"), "---\ntitle: new\n---\nbody\n").unwrap();
            assert_eq!(folder.scan().unwrap().created, 1);
            folder.scan().unwrap();
            let id = landed(&folder, "new.md");
            (dir, folder, id)
        } else {
            new_file_in_active_folder(line)
        };
        for _ in 0..2 {
            let pulled = folder.pull().unwrap();
            assert_eq!(
                (pulled.removed, pulled.unmatched),
                (0, 1),
                "{line:?} {pulled:?}"
            );
            assert!(dir.path().join("new.md").exists(), "{line:?}");
        }
        let kept = folder.unmatched_files().unwrap();
        assert_eq!(kept.len(), 1, "{line:?}");
        assert_eq!(kept[0].item_id.as_deref(), Some(id.as_str()));
    }
}

#[test]
fn a_new_file_stays_through_the_server_echoing_its_create_as_active() {
    let (dir, folder, id) = new_file_in_active_folder("state: archived\n");
    set_item_state(&folder, &id, "active");
    folder
        .core
        .conn()
        .unwrap()
        .execute(
            "INSERT INTO queue (id, kind, item_id, idempotency_key, payload, queued_at)
                 VALUES ('t1', 'transition_item', ?1, 'k1', '{}', '2026-01-01T00:00:00Z')",
            [&id],
        )
        .unwrap();
    let before = std::fs::read(dir.path().join("new.md")).unwrap();
    let pulled = folder.pull().unwrap();
    assert_eq!((pulled.rewritten, pulled.removed), (0, 0), "{pulled:?}");
    assert_eq!(std::fs::read(dir.path().join("new.md")).unwrap(), before);
    folder
        .core
        .conn()
        .unwrap()
        .execute("DELETE FROM queue", [])
        .unwrap();
    set_item_state(&folder, &id, "archived");
    let pulled = folder.pull().unwrap();
    assert_eq!((pulled.removed, pulled.unmatched), (0, 1), "{pulled:?}");
    assert_eq!(std::fs::read(dir.path().join("new.md")).unwrap(), before);
}

#[test]
fn a_new_file_that_the_query_holds_once_is_removed_when_it_leaves() {
    let (dir, folder, id) = new_file_in_active_folder("state: archived\n");
    assert_eq!(folder.pull().unwrap().unmatched, 1);
    set_item_state(&folder, &id, "active");
    let pulled = folder.pull().unwrap();
    assert_eq!(pulled.unmatched, 0, "{pulled:?}");
    assert!(dir.path().join("new.md").exists());
    set_item_state(&folder, &id, "archived");
    let pulled = folder.pull().unwrap();
    assert_eq!((pulled.removed, pulled.unmatched), (1, 0), "{pulled:?}");
    assert!(!dir.path().join("new.md").exists());
}

#[test]
fn a_new_file_outside_the_query_by_state_is_no_longer_unmatched_once_trashed() {
    let (_dir, folder, id) = new_file_in_active_folder("state: archived\n");
    assert_eq!(folder.pull().unwrap().unmatched, 1);
    set_item_state(&folder, &id, "trashed");
    assert_eq!(folder.pull().unwrap().unmatched, 0);
    assert!(
        state::new_outside_state(&folder.core.conn().unwrap())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_new_file_item_stays_where_the_query_holds_only_archived() {
    let (dir, folder) = scanned_folder_with(
        serde_json::json!({ "query": { "state": ["archived"] } }),
        None,
    );
    std::fs::write(dir.path().join("pic.png"), [7, 7, 5]).unwrap();
    assert_eq!(folder.scan().unwrap().created, 1);
    folder.scan().unwrap();
    let id = landed(&folder, "pic.png");
    let item = folder.core.get(&id).unwrap().unwrap();
    assert!(
        item.r#type.starts_with("core.file"),
        "{}: not a file item",
        item.r#type
    );
    for _ in 0..2 {
        let pulled = folder.pull().unwrap();
        assert_eq!((pulled.removed, pulled.unmatched), (0, 1), "{pulled:?}");
        assert!(dir.path().join("pic.png").exists());
    }
}

#[test]
fn a_new_file_record_outlasts_its_item_being_absent_from_the_copy() {
    let (dir, folder, id) = new_file_in_active_folder("state: archived\n");
    let conn = folder.core.conn().unwrap();
    conn.execute("DELETE FROM items WHERE id = ?1", [&id])
        .unwrap();
    drop(conn);
    folder.pull().unwrap();
    assert_eq!(
        state::new_outside_state(&folder.core.conn().unwrap()).unwrap(),
        vec![id.clone()],
        "an absent item's entry was pruned"
    );
    assert!(dir.path().join("new.md").exists());
    crate::store::meta_set(
        &folder.core.conn().unwrap(),
        &format!("{}{id}", crate::store::PURGED_PIN),
        "1",
    )
    .unwrap();
    folder.pull().unwrap();
    assert!(
        state::new_outside_state(&folder.core.conn().unwrap())
            .unwrap()
            .is_empty(),
        "a purged item's entry stayed"
    );
}

#[test]
fn a_refused_write_is_not_a_write_that_waits_for_a_new_file() {
    let (_dir, folder, id) = new_file_in_active_folder("state: archived\n");
    assert_eq!(folder.pull().unwrap().unmatched, 1);
    set_item_state(&folder, &id, "active");
    folder
        .core
        .conn()
        .unwrap()
        .execute(
            "INSERT INTO queue (id, kind, item_id, idempotency_key, payload, queued_at, verdict)
                 VALUES ('t1', 'transition_item', ?1, 'k1', '{}', '2026-01-01T00:00:00Z', 'refused')",
            [&id],
        )
        .unwrap();
    let pulled = folder.pull().unwrap();
    assert_eq!(pulled.unmatched, 0, "{pulled:?}");
    assert!(
        state::new_outside_state(&folder.core.conn().unwrap())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn removing_unmatched_takes_a_new_file_outside_the_query_and_ends_its_record() {
    let (dir, folder, id) = new_file_in_active_folder("state: archived\n");
    set_item_state(&folder, &id, "archived");
    assert_eq!(folder.pull().unwrap().unmatched, 1);
    let conn = folder.core.conn().unwrap();
    let mut row = state::bound_at(&conn, "new.md").unwrap().unwrap();
    row.writes.queued.clear();
    state::bind(&conn, &row).unwrap();
    drop(conn);
    let listed = folder.unmatched_files().unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].kept, None, "{listed:?}");
    let done = folder.remove_unmatched(&["new.md".to_string()]).unwrap();
    assert_eq!(done.removed.len(), 1, "{done:?}");
    assert!(done.kept.is_empty(), "{done:?}");
    assert!(!dir.path().join("new.md").exists());
    assert!(
        state::new_outside_state(&folder.core.conn().unwrap())
            .unwrap()
            .is_empty()
    );
    assert!(folder.core.get(&id).unwrap().is_some(), "the item went");
}

#[test]
fn removing_unmatched_keeps_a_new_file_the_person_edited_since_the_scan() {
    let (dir, folder, id) = new_file_in_active_folder("state: archived\n");
    set_item_state(&folder, &id, "archived");
    assert_eq!(folder.pull().unwrap().unmatched, 1);
    let conn = folder.core.conn().unwrap();
    let mut row = state::bound_at(&conn, "new.md").unwrap().unwrap();
    row.writes.queued.clear();
    state::bind(&conn, &row).unwrap();
    drop(conn);
    std::fs::write(
        dir.path().join("new.md"),
        "---\nstate: archived\n---\nedited\n",
    )
    .unwrap();
    let done = folder.remove_unmatched(&["new.md".to_string()]).unwrap();
    assert!(done.removed.is_empty(), "{done:?}");
    assert_eq!(done.kept.len(), 1, "{done:?}");
    assert!(dir.path().join("new.md").exists());
    assert_eq!(
        state::new_outside_state(&folder.core.conn().unwrap()).unwrap(),
        vec![id]
    );
}

fn new_files(dir: &ScannedDir, count: usize) {
    for n in 0..count {
        std::fs::write(dir.path().join(format!("{n:02}.md")), format!("{n}\n")).unwrap();
    }
}

#[test]
fn a_scan_commits_a_new_file_once_and_its_links_once() {
    let [few, many] = [10, 90].map(|count| {
        let (dir, folder) = scanned_folder_with(serde_json::json!({ "query": {} }), None);
        new_files(&dir, count);
        commits_during(&folder, || {
            assert_eq!(folder.scan().unwrap().created, count);
        })
    });
    assert_eq!(
        many - few,
        80 * 2,
        "10 files took {few} commits and 90 {many}"
    );
}

#[test]
fn a_scan_that_breaks_off_in_a_new_file_leaves_none_of_it_and_no_long_log_and_the_next_scan_takes_it()
 {
    let (dir, folder) = scanned_folder_with(serde_json::json!({ "query": {} }), None);
    new_files(&dir, 90);
    let sql = |sql: &str| folder.core.conn().unwrap().execute_batch(sql).unwrap();
    let count = |of: &str| -> i64 {
        folder
            .core
            .conn()
            .unwrap()
            .query_row(&format!("SELECT count(*) FROM {of}"), [], |row| row.get(0))
            .unwrap()
    };
    sql(
        "CREATE TRIGGER breaks BEFORE INSERT ON folder_files WHEN NEW.path = '80.md'
         BEGIN SELECT RAISE(ABORT, 'the disk went'); END",
    );
    let error = folder.scan().unwrap_err();
    assert!(error.to_string().contains("the disk went"), "{error}");
    let bound = count("folder_files");
    assert!((1..90).contains(&bound), "{bound} files were taken first");
    assert_eq!(count("queue WHERE kind = 'create_item'"), bound);
    assert_eq!(count("queue WHERE kind = 'create_edge'"), bound);
    let log = dir.path().join(STATE_DIR).join("core.sqlite-wal");
    assert_eq!(std::fs::metadata(log).unwrap().len(), 0);

    sql("DROP TRIGGER breaks");
    assert_eq!(folder.scan().unwrap().created as i64, 90 - bound);
    assert_eq!(count("queue WHERE kind = 'create_item'"), 90);
}

#[test]
fn a_statement_that_ends_the_transaction_leaves_nothing_of_the_new_file() {
    let (dir, folder) = scanned_folder_with(serde_json::json!({ "query": {} }), None);
    new_files(&dir, 3);
    let sql = |sql: &str| folder.core.conn().unwrap().execute_batch(sql).unwrap();
    sql("CREATE TRIGGER breaks BEFORE INSERT ON edges
         BEGIN SELECT RAISE(ROLLBACK, 'the disk went'); END");
    for _ in 0..2 {
        let error = folder.scan().unwrap_err();
        assert!(error.to_string().contains("the disk went"), "{error}");
        assert!(
            state::bindings(&folder.core.conn().unwrap())
                .unwrap()
                .is_empty()
        );
        assert!(folder.core.queue().unwrap().is_empty());
    }
    sql("DROP TRIGGER breaks");
    let report = folder.scan().unwrap();
    assert_eq!((report.created, report.lost), (3, 0), "{report:?}");
}
