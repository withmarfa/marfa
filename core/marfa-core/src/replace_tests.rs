//! Replacing a store `Core::open` refuses `wrong_schema`: only under the
//! writer lock, only with nothing unsent, and never losing the store when it
//! cannot finish.
//!
//! `a_store_that_cannot_be_made_leaves_the_refused_one_where_it_was` flips a
//! process-global fault, so it must not share a process with another
//! replacement: run these tests with `cargo nextest`, one process per test
//! (`core/AGENTS.md`).

use std::path::{Path, PathBuf};

use rusqlite::Connection;

use crate::{Core, CoreError, Handle};

fn beside(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

// The `-shm` index is left out, as whoever opens the store makes it, and an empty log counts as none.
fn files(path: &Path) -> Vec<(PathBuf, Option<(usize, u64)>)> {
    use std::hash::{Hash, Hasher};
    ["", "-wal", "-journal"]
        .into_iter()
        .map(|suffix| {
            let file = beside(path, suffix);
            let held = std::fs::read(&file)
                .ok()
                .filter(|bytes| !(suffix == "-wal" && bytes.is_empty()))
                .map(|bytes| {
                    let mut digest = std::collections::hash_map::DefaultHasher::new();
                    bytes.hash(&mut digest);
                    (bytes.len(), digest.finish())
                });
            (file, held)
        })
        .collect()
}

fn queue_one(conn: &Connection) {
    conn.execute(
        "INSERT INTO queue (id, kind, idempotency_key, payload, queued_at)
         VALUES ('q1', 'create_item', 'k1', '{}', '2026-01-01T00:00:00Z')",
        [],
    )
    .unwrap();
}

fn refused_store(unsent: bool) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    drop(Core::open(&path, None).unwrap());
    let conn = Connection::open(&path).unwrap();
    if unsent {
        queue_one(&conn);
    }
    crate::store::meta_set(
        &conn,
        crate::store::META_SERVER_ORIGIN,
        "https://earlier.example",
    )
    .unwrap();
    conn.execute_batch("PRAGMA user_version = 0").unwrap();
    (dir, path)
}

fn in_log(path: &Path, sql: &str) {
    let conn = Connection::open(path).unwrap();
    conn.execute_batch("PRAGMA wal_autocheckpoint = 0;")
        .unwrap();
    conn.execute_batch(sql).unwrap();
    let kept = beside(path, ".kept");
    std::fs::copy(path, &kept).unwrap();
    std::fs::copy(beside(path, "-wal"), beside(&kept, "-wal")).unwrap();
    drop(conn);
    std::fs::rename(&kept, path).unwrap();
    std::fs::rename(beside(&kept, "-wal"), beside(path, "-wal")).unwrap();
    let _ = std::fs::remove_file(beside(path, "-shm"));
}

fn refusal(path: &Path) -> CoreError {
    match Core::open(path, None) {
        Err(error) => error,
        Ok(_) => panic!("{} opened", path.display()),
    }
}

fn no_set_aside_copy(path: &Path) {
    let left: Vec<String> = std::fs::read_dir(path.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.contains(".refused"))
        .collect();
    assert!(left.is_empty(), "{left:?} was left behind");
}

#[test]
fn a_refused_store_holding_nothing_unsent_is_replaced_and_opened_as_the_writer() {
    let (_dir, path) = refused_store(false);
    // The witness: the store is refused, holding nothing unsent.
    assert!(matches!(
        refusal(&path),
        CoreError::WrongSchema {
            unsent: Some(0),
            ..
        }
    ));

    let core = Core::replace_refused(&path, None).unwrap();
    assert_eq!(core.handle(), Handle::Writer);
    assert!(core.queue().unwrap().is_empty());
    drop(core);
    no_set_aside_copy(&path);

    let conn = Connection::open(&path).unwrap();
    assert_eq!(
        crate::store::meta_get(&conn, crate::store::META_SERVER_ORIGIN).unwrap(),
        None,
        "the new store holds what the refused one recorded"
    );
    drop(conn);
    drop(Core::open(&path, None).expect("the new store is refused"));
}

#[test]
fn a_replaced_store_numbers_on_above_every_number_the_refused_one_gave() {
    for (mark, answered, next) in [
        (Some(30), None, 31),
        (Some(30), Some(35), 36),
        (None, Some(4), 5),
    ] {
        let (_dir, path) = refused_store(false);
        let conn = Connection::open(&path).unwrap();
        if let Some(seq) = answered {
            conn.execute(
                "INSERT INTO queue (seq, id, kind, idempotency_key, payload, queued_at, verdict)
                 VALUES (?1, 'taken', 'create_item', 'taken', '{}', '2026-01-01T00:00:00Z', 'accepted')",
                [seq],
            )
            .unwrap();
        }
        conn.execute("DELETE FROM meta WHERE key = 'queue_seq'", [])
            .unwrap();
        if let Some(mark) = mark {
            crate::store::meta_set(&conn, crate::store::META_QUEUE_SEQ, &mark.to_string()).unwrap();
        }
        drop(conn);

        let core = Core::replace_refused(&path, None).unwrap();
        assert!(core.queue().unwrap().is_empty());
        let write = core.create_item(&crate::stop_tests::note(None)).unwrap();
        assert_eq!(
            write.seq, next,
            "the write took a number the refused store gave ({mark:?}, {answered:?})"
        );
    }
}

#[test]
fn a_refused_store_holding_unsent_writes_is_refused_with_the_count_and_left_as_it_was() {
    let (_dir, path) = refused_store(true);
    let before = files(&path);

    match Core::replace_refused(&path, None) {
        Err(CoreError::WrongSchema {
            path: named,
            unsent,
            ..
        }) => {
            assert_eq!(unsent, Some(1));
            assert_eq!(named, path.display().to_string());
        }
        other => panic!("replaced as {:?}", other.map(|core| core.handle())),
    }
    assert_eq!(files(&path), before, "the refused store changed");
    no_set_aside_copy(&path);

    Connection::open(&path)
        .unwrap()
        .execute_batch("ALTER TABLE queue RENAME COLUMN verdict TO answer_kind")
        .unwrap();
    let before = files(&path);
    assert!(matches!(
        Core::replace_refused(&path, None),
        Err(CoreError::WrongSchema { unsent: None, .. })
    ));
    assert_eq!(files(&path), before, "the uncounted store changed");
}

#[test]
fn a_write_held_only_in_the_log_is_counted_and_the_log_goes_with_its_store() {
    let (_dir, path) = refused_store(false);
    in_log(
        &path,
        "INSERT INTO queue (id, kind, idempotency_key, payload, queued_at)
         VALUES ('q1', 'create_item', 'k1', '{}', '2026-01-01T00:00:00Z')",
    );
    let before = files(&path);
    assert!(before[1].1.is_some_and(|(length, _)| length > 0));
    assert!(matches!(
        Core::replace_refused(&path, None),
        Err(CoreError::WrongSchema {
            unsent: Some(1),
            ..
        })
    ));
    assert_eq!(files(&path), before, "the store or its log changed");

    in_log(&path, "UPDATE queue SET verdict = 'accepted', sent = 1");
    assert!(matches!(
        refusal(&path),
        CoreError::WrongSchema {
            unsent: Some(0),
            ..
        }
    ));
    let core = Core::replace_refused(&path, None).unwrap();
    assert!(core.queue().unwrap().is_empty());
    drop(core);
    no_set_aside_copy(&path);
    drop(Core::open(&path, None).expect("the new store is refused"));
}

#[test]
fn a_store_another_process_writes_is_refused_as_held_and_never_replaced() {
    let (_dir, path) = refused_store(false);
    let before = files(&path);
    let held = crate::lock::WriterLock::claim(Some(&path)).unwrap();
    assert_eq!(held.handle(), Handle::Writer);

    assert!(matches!(
        Core::replace_refused(&path, None),
        Err(CoreError::ReadingHandle)
    ));
    assert_eq!(
        files(&path),
        before,
        "a store another process holds changed"
    );

    // The witness: once let go, the same store is replaced.
    drop(held);
    let core = Core::replace_refused(&path, None).unwrap();
    assert_eq!(core.handle(), Handle::Writer);
}

#[test]
fn a_store_this_build_opens_is_never_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    {
        let core = Core::open(&path, None).unwrap();
        drop(core);
        let conn = Connection::open(&path).unwrap();
        crate::store::meta_set(
            &conn,
            crate::store::META_SERVER_ORIGIN,
            "https://kept.example",
        )
        .unwrap();
    }
    let before = files(&path);
    assert!(matches!(
        Core::replace_refused(&path, None),
        Err(CoreError::Invalid(message)) if message.contains("nothing to replace")
    ));
    assert_eq!(files(&path), before, "a store this build opens changed");
    let conn = Connection::open(&path).unwrap();
    assert_eq!(
        crate::store::meta_get(&conn, crate::store::META_SERVER_ORIGIN)
            .unwrap()
            .as_deref(),
        Some("https://kept.example")
    );
}

#[test]
fn no_store_and_a_file_that_is_not_a_store_are_refused_and_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let absent = dir.path().join("absent.sqlite");
    assert!(matches!(
        Core::replace_refused(&absent, None),
        Err(CoreError::Invalid(_))
    ));
    assert!(
        !absent.exists(),
        "a replacement made a store where there was none"
    );

    let words = dir.path().join("words.sqlite");
    std::fs::write(&words, "words, not a database. ".repeat(40)).unwrap();
    let before = files(&words);
    match Core::replace_refused(&words, None) {
        Err(CoreError::WrongSchema { .. }) | Ok(_) => {
            panic!("a file that is not a store was replaced")
        }
        Err(_) => {}
    }
    assert_eq!(files(&words), before);
}

// Without the `-shm` index, which reading a store that has a log makes.
fn listing(path: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(path.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| !name.ends_with("-shm"))
        .collect();
    names.sort();
    names
}

#[cfg(debug_assertions)]
#[test]
fn a_store_that_cannot_be_made_leaves_the_refused_one_where_it_was() {
    let (_dir, path) = refused_store(false);
    in_log(
        &path,
        "INSERT INTO meta (key, value) VALUES ('in_log', '1')",
    );
    let before = files(&path);
    assert!(before[1].1.is_some_and(|(length, _)| length > 0));
    let names = listing(&path);
    let failed = {
        let _fault = crate::fault::fail_on_this_thread("replace-refused-make");
        Core::replace_refused(&path, None)
    };
    assert!(
        matches!(&failed, Err(CoreError::Store(message)) if message.contains("replace-refused-make")),
        "{:?}",
        failed.map(|core| core.handle())
    );
    assert_eq!(
        files(&path),
        before,
        "the refused store was not put back whole"
    );
    assert_eq!(
        listing(&path),
        names,
        "a file of the store or a set-aside copy was left or lost"
    );
    no_set_aside_copy(&path);
    assert!(matches!(
        refusal(&path),
        CoreError::WrongSchema {
            unsent: Some(0),
            ..
        }
    ));

    // The witness: without the fault, the same call replaces it.
    assert_eq!(
        Core::replace_refused(&path, None).unwrap().handle(),
        Handle::Writer
    );
}

fn leave_copies(path: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut left = Vec::new();
    for aside in [".refused-1", ".refused-2"] {
        for suffix in ["", "-wal"] {
            let file = beside(&beside(path, aside), suffix);
            let bytes = format!("what an earlier replacement set aside as {aside}{suffix}");
            std::fs::write(&file, &bytes).unwrap();
            left.push((file, bytes.into_bytes()));
        }
    }
    left
}

fn assert_untouched(left: &[(PathBuf, Vec<u8>)]) {
    for (file, bytes) in left {
        assert_eq!(
            &std::fs::read(file).unwrap(),
            bytes,
            "{} was overwritten or removed",
            file.display()
        );
    }
}

#[test]
fn a_copy_left_set_aside_does_not_block_a_replacement_and_is_never_overwritten() {
    let (_dir, path) = refused_store(false);
    let left = leave_copies(&path);

    // The witness: the store is refused, so the call has something to do.
    assert!(matches!(refusal(&path), CoreError::WrongSchema { .. }));
    let core = Core::replace_refused(&path, None).unwrap();
    assert_eq!(core.handle(), Handle::Writer);
    drop(core);

    assert_untouched(&left);
    no_numbered_copy_beyond_leftovers(&path);
    drop(Core::open(&path, None).expect("the new store is refused"));
}

#[test]
fn replacements_in_a_row_after_a_leftover_set_aside_overwrite_nothing() {
    let (_dir, path) = refused_store(false);
    let left = leave_copies(&path);

    for _ in 0..2 {
        drop(Core::replace_refused(&path, None).unwrap());
        assert_untouched(&left);
        no_numbered_copy_beyond_leftovers(&path);
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch("PRAGMA user_version = 0").unwrap();
    }
}

fn no_numbered_copy_beyond_leftovers(path: &Path) {
    for n in 3..6 {
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let aside = beside(&beside(path, &format!(".refused-{n}")), suffix);
            assert!(!aside.exists(), "{} was left behind", aside.display());
        }
    }
}

#[test]
fn a_set_aside_copy_takes_the_first_name_whose_every_file_is_free() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    let name = |n: u32| beside(&path, &format!(".refused-{n}"));
    assert_eq!(
        crate::store::free_set_aside(&path, ".refused").unwrap(),
        name(1)
    );

    for (n, suffix) in [(1, "-shm"), (2, "-wal"), (3, "-journal"), (4, "")] {
        std::fs::write(beside(&name(n), suffix), b"left").unwrap();
        assert_eq!(
            crate::store::free_set_aside(&path, ".refused").unwrap(),
            name(n + 1),
            "{suffix} did not take the name {n}"
        );
    }
}

#[test]
fn a_store_whose_path_holds_characters_a_uri_reserves_is_read_where_it_is() {
    let (dir, path) = refused_store(true);
    let odd = dir.path().join("100% notes?#1 b");
    std::fs::create_dir(&odd).unwrap();
    let moved = odd.join("core.sqlite");
    std::fs::rename(&path, &moved).unwrap();
    let before = files(&moved);
    assert!(matches!(
        Core::replace_refused(&moved, None),
        Err(CoreError::WrongSchema {
            unsent: Some(1),
            ..
        })
    ));
    assert_eq!(files(&moved), before);
}

#[test]
fn a_store_with_every_set_aside_name_taken_is_refused_and_left_alone() {
    let (_dir, path) = refused_store(false);
    for n in 1..=1000u32 {
        std::fs::write(beside(&path, &format!(".refused-{n}")), b"x").unwrap();
    }
    let before = files(&path);
    let names = listing(&path);
    assert!(matches!(
        Core::replace_refused(&path, None),
        Err(CoreError::Store(ref message)) if message.contains("1000 copies")
    ));
    assert_eq!(files(&path), before);
    assert_eq!(listing(&path), names);
}

fn refused_store_with(sql: &str) -> (tempfile::TempDir, PathBuf) {
    let (dir, path) = refused_store(false);
    Connection::open(&path).unwrap().execute_batch(sql).unwrap();
    (dir, path)
}

fn budget_after_replacing(path: &Path) -> crate::FileBudget {
    let core = Core::replace_refused(path, None).unwrap();
    core.file_budget().unwrap()
}

#[test]
fn a_replaced_store_keeps_the_file_budget_the_refused_one_held() {
    for (stored, expected) in [
        ("1048576", crate::FileBudget::Bytes(1_048_576)),
        ("0", crate::FileBudget::Bytes(0)),
        ("keep_all", crate::FileBudget::KeepAll),
    ] {
        let (_dir, path) = refused_store_with(&format!(
            "INSERT INTO meta (key, value) VALUES ('file_budget', '{stored}')"
        ));
        assert_eq!(budget_after_replacing(&path), expected, "{stored}");
        let reopened = Core::open(&path, None).unwrap();
        assert_eq!(
            reopened.file_budget().unwrap(),
            expected,
            "{stored} was not kept in the store"
        );
    }
}

#[test]
fn a_refused_store_with_no_file_budget_set_gives_the_default() {
    let (_dir, path) = refused_store(false);
    assert_eq!(budget_after_replacing(&path), crate::FileBudget::Default);
}

#[test]
fn a_file_budget_in_the_log_of_the_refused_store_is_kept() {
    let (_dir, path) = refused_store(false);
    in_log(
        &path,
        "INSERT INTO meta (key, value) VALUES ('file_budget', '4096')",
    );
    assert_eq!(
        budget_after_replacing(&path),
        crate::FileBudget::Bytes(4096)
    );
}

#[test]
fn a_file_budget_the_refused_store_cannot_give_is_the_default_and_no_error() {
    for (label, sql) in [
        (
            "a value that is no setting",
            "INSERT INTO meta (key, value) VALUES ('file_budget', 'plenty')",
        ),
        (
            "a negative count",
            "INSERT INTO meta (key, value) VALUES ('file_budget', '-5')",
        ),
    ] {
        let (_dir, path) = refused_store_with(sql);
        assert!(
            matches!(
                refusal(&path),
                CoreError::WrongSchema {
                    unsent: Some(0),
                    ..
                }
            ),
            "{label}: the store is not refused with nothing unsent: {:?}",
            refusal(&path)
        );
        assert_eq!(
            budget_after_replacing(&path),
            crate::FileBudget::Default,
            "{label}"
        );
        no_set_aside_copy(&path);
    }
}

#[test]
fn a_refused_store_lists_each_write_it_holds_unsent() {
    let (_dir, path) = refused_store(true);
    {
        let conn = Connection::open(&path).unwrap();
        crate::store::testing::queue_admitting(&conn, "merge_metadata");
        conn.execute(
            "INSERT INTO queue (id, kind, item_id, idempotency_key, payload, queued_at, verdict, sent)
             VALUES ('q2', 'merge_metadata', 'n1', 'k2', '{\"tags\":[\"a\"]}', '2026-01-01T00:00:01Z', 'dead', 1),
                    ('q3', 'add_tag', 'n1', 'k3', '{}', '2026-01-01T00:00:02Z', 'accepted', 1)",
            [],
        )
        .unwrap();
    }
    let before = files(&path);
    let listed = Core::read_unsent(&path).unwrap().writes;
    assert_eq!(
        listed
            .iter()
            .map(|write| (
                write.id.as_str(),
                write.kind.as_str(),
                write.body.as_str(),
                write.verdict.as_deref()
            ))
            .collect::<Vec<_>>(),
        [
            ("q1", "create_item", "{}", None),
            ("q2", "merge_metadata", "{\"tags\":[\"a\"]}", Some("dead")),
        ]
    );
    assert!(matches!(
        refusal(&path),
        CoreError::WrongSchema {
            unsent: Some(2),
            ..
        }
    ));
    assert_eq!(files(&path), before, "listing the writes changed the store");
}

#[test]
fn a_store_another_core_writes_is_not_listed() {
    let (_dir, path) = refused_store(true);
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch(&format!(
        "PRAGMA user_version = {}",
        crate::store::SCHEMA_VERSION
    ))
    .unwrap();
    let writer = Core::open(&path, None).unwrap();
    assert_eq!(Core::read_unsent(&path), Err(CoreError::ReadingHandle));
    drop(writer);
    assert_eq!(Core::read_unsent(&path).unwrap().writes.len(), 1);
}
