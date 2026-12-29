//! A store SQLite cannot read: refused by name with what its queue holds,
//! and set aside for a new store that carries every write it can read.
//!
//! A store that meets damage makes every core in its process keep its log
//! when it closes (`damage::note_met`), so these run with `cargo nextest`,
//! one process per test (`core/AGENTS.md`).
//!
//! Beside another test in one process, a healthy store here keeps its log
//! and a damaged header is read from the log, which fails a different test
//! each run.

use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use rusqlite::Connection;

use crate::damage::{BY_WRITE, TABLES_BY_WRITE};
use crate::stop_tests::note;
use crate::{Core, CoreError, QueuedWrite, Result, SetAside, blob, store};

/// Every test here makes its folder through `folder` or `folder_in_temp`,
/// which refuse to run outside nextest instead of failing by chance.
fn own_process() {
    assert!(
        std::env::var_os("NEXTEST").is_some(),
        "run these tests with `cargo nextest`: tests that share a process disturb each other"
    );
}

fn folder() -> tempfile::TempDir {
    own_process();
    tempfile::tempdir().unwrap()
}

fn folder_in_temp() -> tempfile::TempDir {
    own_process();
    tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap()
}

fn beside(path: &Path, suffix: &str) -> PathBuf {
    store::suffixed(path, suffix)
}

fn store_with(count: usize) -> (tempfile::TempDir, PathBuf, Vec<QueuedWrite>) {
    let dir = folder();
    let path = dir.path().join("core.sqlite");
    let core = Core::open(&path, None).unwrap();
    for _ in 0..count {
        core.create_item(&note(None)).unwrap();
    }
    let queued = core.queue().unwrap();
    drop(core);
    (dir, path, queued)
}

fn store_built_with(count: usize) -> (tempfile::TempDir, PathBuf, Vec<QueuedWrite>) {
    let dir = folder();
    let path = dir.path().join("core.sqlite");
    let core = Core::open(&path, None).unwrap();
    built_from(&core, crate::scripted::INSTANCE);
    for _ in 0..count {
        core.create_item(&note(None)).unwrap();
    }
    let queued = core.queue().unwrap();
    drop(core);
    (dir, path, queued)
}

fn built_from(core: &Core, instance: &str) {
    let conn = core.conn().unwrap();
    store::block_for_another_instance(&conn, instance, "http://scripted.test").unwrap();
    store::meta_set(&conn, store::META_INSTANCE_ID, instance).unwrap();
}

fn sent(write: &QueuedWrite) -> (String, String, String, Option<i64>, Option<String>) {
    (
        write.id.clone(),
        write.idempotency_key.clone(),
        write.kind.to_string(),
        write.base_version,
        write.item_id.clone(),
    )
}

fn page_of(path: &Path, table: &str) -> (u64, u64) {
    let conn = Connection::open(path).unwrap();
    let size: i64 = conn
        .query_row("PRAGMA page_size", [], |row| row.get(0))
        .unwrap();
    let root: i64 = conn
        .query_row(
            "SELECT rootpage FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [table],
            |row| row.get(0),
        )
        .unwrap();
    (size as u64, root as u64)
}

fn damage_table(path: &Path, table: &str) {
    let (size, root) = page_of(path, table);
    overwrite(path, (root - 1) * size, size as usize);
}

fn overwrite(path: &Path, at: u64, length: usize) {
    let mut file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    file.seek(SeekFrom::Start(at)).unwrap();
    file.write_all(&vec![0xA5; length]).unwrap();
}

fn bytes(path: &Path) -> Option<Vec<u8>> {
    std::fs::read(path).ok()
}

fn damaged(error: CoreError) -> (String, Option<u64>, String) {
    let said = error.to_string();
    match error {
        CoreError::StoreDamaged { path, unsent, .. } => (path, unsent, said),
        other => panic!("refused with something other than store_damaged: {other:?}"),
    }
}

fn set_aside(path: &Path) -> SetAside {
    Core::set_aside_damaged(path).unwrap()
}

#[test]
fn a_store_damaged_outside_its_queue_is_refused_by_name_with_its_writes_counted() {
    let (_dir, path, queued) = store_with(2);
    // The witness: the store opens and reads before it is damaged.
    Core::check_store(&path).unwrap();
    damage_table(&path, "items");
    let before = bytes(&path);

    let core = Core::open(&path, None).unwrap();
    let id = queued[0].item_id.clone().unwrap();
    let error = core.get(&id).unwrap_err();
    assert_eq!(error.code(), "store_damaged");
    let (named, _, said) = damaged(error);
    assert!(named.is_empty(), "{said}");
    assert!(said.contains("Check it"), "{said}");
    drop(core);

    let (named, unsent, said) = damaged(Core::check_store(&path).unwrap_err());
    assert_eq!(named, path.display().to_string());
    assert_eq!(unsent, Some(2), "{said}");
    assert!(
        said.contains("holds 2 writes the server has not taken"),
        "{said}"
    );
    assert!(said.contains("Set it aside"), "{said}");
    assert!(!said.to_lowercase().contains("delete"), "{said}");
    assert_eq!(bytes(&path), before, "refusing the store changed it");
}

#[test]
fn a_store_whose_header_is_damaged_is_refused_at_open_and_its_queue_unread() {
    let (_dir, path, _) = store_with(1);
    overwrite(&path, 0, 100);
    for error in [
        Core::open(&path, None).err().unwrap(),
        Core::open_reader(&path).err().unwrap(),
    ] {
        let (named, unsent, said) = damaged(error);
        assert_eq!(named, path.display().to_string());
        assert_eq!(unsent, None);
        assert!(said.contains("cannot be read whole"), "{said}");
    }
    let done = set_aside(&path);
    assert_eq!((done.carried, done.unread, done.whole), (0, 0, false));
    assert!(beside(&path, ".damaged-1").exists());
    Core::open(&path, None).unwrap();
}

#[test]
fn a_set_aside_keeps_the_damaged_store_and_carries_every_write_it_can_read() {
    let (dir, path, queued) = store_with(2);
    std::fs::write(beside(&path, ".damaged-1"), "taken").unwrap();
    damage_table(&path, "items");
    let damaged_bytes = bytes(&path);

    let done = set_aside(&path);
    let aside = dir.path().join("core.sqlite.damaged-2");
    assert_eq!(done.set_aside, aside.display().to_string());
    assert_eq!((done.carried, done.unread, done.whole), (2, 0, true));
    assert_eq!(bytes(&aside), damaged_bytes, "the store set aside changed");
    assert_eq!(
        std::fs::read_to_string(beside(&path, ".damaged-1")).unwrap(),
        "taken",
        "a file at a taken name was overwritten"
    );
    assert!(!beside(&path, ".carrying").exists());

    let core = Core::open(&path, None).unwrap();
    let carried = core.queue().unwrap();
    assert_eq!(
        carried.iter().map(sent).collect::<Vec<_>>(),
        queued.iter().map(sent).collect::<Vec<_>>()
    );
    let conn = core.conn().unwrap();
    for write in &queued {
        assert_eq!(
            store::payload_of(&conn, &write.id).unwrap(),
            payload_in(&aside, &write.id),
        );
    }
}

fn numbers(writes: &[QueuedWrite]) -> Vec<(String, i64, Option<i64>)> {
    writes
        .iter()
        .map(|write| (write.id.clone(), write.seq, write.answered_after_seq))
        .collect()
}

#[test]
fn a_set_aside_numbers_on_above_every_number_the_damaged_store_gave() {
    let (_dir, path, queued) = store_with(2);
    store::meta_set(
        &Connection::open(&path).unwrap(),
        store::META_QUEUE_SEQ,
        "50",
    )
    .unwrap();
    damage_table(&path, "items");
    set_aside(&path);

    let core = Core::open(&path, None).unwrap();
    assert_eq!(numbers(&core.queue().unwrap()), numbers(&queued));
    let next = core.create_item(&note(None)).unwrap();
    assert_eq!(
        next.seq, 51,
        "the write took a number the damaged store gave"
    );
}

#[test]
fn a_set_aside_whose_meta_and_queue_rows_do_not_read_numbers_above_every_write_found() {
    let (_dir, path, queued) = store_with(2);
    damage_table(&path, "meta");
    damage_table(&path, "queue");
    let done = set_aside(&path);
    assert_eq!((done.carried, done.unread), (0, 2));

    let core = Core::open(&path, None).unwrap();
    let top = queued.iter().map(|write| write.seq).max().unwrap();
    let next = core.create_item(&note(None)).unwrap();
    assert!(
        next.seq > top,
        "the write took {}, a number an unread write holds",
        next.seq
    );
}

fn payload_in(path: &Path, id: &str) -> String {
    Connection::open(path)
        .unwrap()
        .query_row("SELECT payload FROM queue WHERE id = ?1", [id], |row| {
            row.get(0)
        })
        .unwrap()
}

#[test]
fn writes_whose_rows_do_not_read_are_counted_and_named_by_id() {
    let (_dir, path, queued) = store_with(2);
    damage_table(&path, "queue");
    let (_, unsent, _) = damaged(Core::check_store(&path).unwrap_err());
    assert_eq!(unsent, None);

    let done = set_aside(&path);
    assert_eq!((done.carried, done.unread, done.whole), (0, 2, true));
    let mut named = done.unread_ids.clone();
    named.sort();
    let mut ids: Vec<String> = queued.iter().map(|write| write.id.clone()).collect();
    ids.sort();
    assert_eq!(named, ids);
}

#[test]
fn a_store_that_opens_is_not_set_aside() {
    let (_dir, path, _) = store_with(1);
    let before = bytes(&path);
    assert!(matches!(
        Core::set_aside_damaged(&path),
        Err(CoreError::Invalid(said)) if said.contains("opens as it is")
    ));
    assert_eq!(bytes(&path), before);
    assert!(!beside(&path, ".damaged-1").exists());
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

fn damaged_with_log() -> (tempfile::TempDir, PathBuf) {
    let (dir, path, _) = store_with(1);
    damage_table(&path, "items");
    in_log(
        &path,
        "INSERT INTO queue (id, kind, item_id, idempotency_key, payload, queued_at)
         VALUES ('logged', 'add_tag', 'n1', 'k-logged', '{\"tag\":\"a\"}', '2026-01-01T00:00:00Z')",
    );
    (dir, path)
}

#[test]
fn a_set_aside_reads_the_log_a_crash_left_and_moves_it_with_the_store() {
    let (_dir, path) = damaged_with_log();
    let log = bytes(&beside(&path, "-wal"));
    let done = set_aside(&path);
    assert_eq!((done.carried, done.unread), (2, 0));
    let aside = PathBuf::from(&done.set_aside);
    assert_eq!(
        bytes(&beside(&aside, "-wal")),
        log,
        "the log did not move with its store"
    );
    let core = Core::open(&path, None).unwrap();
    assert!(
        core.queue()
            .unwrap()
            .iter()
            .any(|write| write.id == "logged" && write.idempotency_key == "k-logged")
    );
}

#[cfg(debug_assertions)]
#[test]
fn a_set_aside_that_stops_part_way_loses_nothing_and_asking_again_finishes_it() {
    for stop in ["-wal", "store"] {
        let (_dir, path) = damaged_with_log();
        {
            let _stopping = crate::fault::fail_on_this_thread(&format!("set-aside-stop:{stop}"));
            assert!(Core::set_aside_damaged(&path).is_err(), "{stop}");
        }
        let refused = Core::open(&path, None).err().unwrap();
        assert!(
            matches!(
                refused,
                CoreError::StoreDamaged {
                    set_aside_stopped: true,
                    ..
                }
            ),
            "{stop}: {refused:?}"
        );
        let (named, unsent, said) = damaged(refused);
        assert_eq!(named, path.display().to_string());
        assert_eq!(unsent, Some(2), "{stop}: {said}");
        assert!(said.contains("stopped part way"), "{said}");

        let done = set_aside(&path);
        assert_eq!((done.carried, done.unread), (2, 0), "{stop}");
        let aside = PathBuf::from(&done.set_aside);
        assert!(
            aside.ends_with("core.sqlite.damaged-1"),
            "{stop}: {aside:?}"
        );
        assert!(beside(&aside, "-wal").exists(), "{stop}");
        assert_eq!(Core::open(&path, None).unwrap().queue().unwrap().len(), 2);
    }
}

#[test]
fn a_write_from_a_store_whose_instance_does_not_read_is_held_only_by_another_instance() {
    for (hydrated_from, held) in [(crate::scripted::INSTANCE, false), (ANOTHER_INSTANCE, true)] {
        let (_dir, path, queued) = store_built_with(1);
        damage_table(&path, "meta");
        let done = set_aside(&path);
        assert_eq!((done.carried, done.record_unread), (1, 0));
        let core = Core::open(&path, None).unwrap();
        assert_eq!(reason_of(&core, &queued[0].id), None);
        built_from(&core, hydrated_from);
        assert_eq!(
            reason_of(&core, &queued[0].id).as_deref(),
            held.then_some("instance_changed"),
            "hydrated from {hydrated_from}"
        );
    }
}

#[test]
fn a_write_queued_before_any_instance_goes_to_the_first_one_a_set_aside_store_is_built_from() {
    let (_dir, path, queued) = store_with(1);
    damage_table(&path, "meta");
    set_aside(&path);
    let core = Core::open(&path, None).unwrap();
    let later = core.create_item(&note(None)).unwrap();
    built_from(&core, ANOTHER_INSTANCE);
    for id in [&queued[0].id, &later.id] {
        assert_eq!(reason_of(&core, id), None);
    }
    built_from(&core, crate::scripted::INSTANCE);
    for id in [&queued[0].id, &later.id] {
        assert_eq!(reason_of(&core, id).as_deref(), Some("instance_changed"));
    }
}

#[test]
fn a_write_released_from_instance_changed_goes_to_the_instance_it_was_released_for() {
    let (_dir, path, queued) = store_built_with(1);
    let core = Core::open(&path, None).unwrap();
    built_from(&core, ANOTHER_INSTANCE);
    assert!(core.release(&queued[0].id).unwrap());
    drop(core);
    damage_table(&path, "meta");
    set_aside(&path);
    let core = Core::open(&path, None).unwrap();
    built_from(&core, ANOTHER_INSTANCE);
    assert_eq!(reason_of(&core, &queued[0].id), None);
}

#[test]
fn the_new_store_keeps_the_instance_and_a_drain_before_it_is_hydrated_sends_nothing() {
    let server = crate::scripted::Scripted::start();
    let (_dir, path, queued) = store_with(1);
    {
        let conn = Connection::open(&path).unwrap();
        store::meta_set(&conn, store::META_SERVER_ORIGIN, &server.url()).unwrap();
        store::meta_set(&conn, store::META_INSTANCE_ID, crate::scripted::INSTANCE).unwrap();
    }
    damage_table(&path, "items");
    let done = set_aside(&path);
    assert_eq!(done.carried, 1);
    let core = Core::open(
        &path,
        Some(crate::Server {
            url: server.url(),
            key: "k".into(),
        }),
    )
    .unwrap();
    assert_eq!(
        store::meta_get(&core.conn().unwrap(), store::META_INSTANCE_ID)
            .unwrap()
            .as_deref(),
        Some(crate::scripted::INSTANCE)
    );
    assert_eq!(core.drain(), Err(CoreError::NoCursor));
    assert_eq!(server.asked(), 0);
    let kept = core.queue().unwrap();
    assert_eq!(
        kept.iter().map(sent).collect::<Vec<_>>(),
        queued.iter().map(sent).collect::<Vec<_>>()
    );
    assert!(kept.iter().all(|write| write.verdict.is_none()));
}

#[test]
fn a_damaged_store_is_removed_only_when_every_write_is_agreed_lost() {
    let (_dir, path, _) = store_with(1);
    damage_table(&path, "queue");
    assert!(matches!(
        Core::remove_store(&path, &crate::store::confirmation(&[])),
        Err(CoreError::UnsentDiffers { unsent: None, .. })
    ));
    assert!(path.exists());
    Core::remove_store_losing_all(&path).unwrap();
    assert!(!path.exists());
}

#[test]
fn removing_losing_all_refuses_a_store_whose_queue_reads_and_keeps_its_writes() {
    let (_dir, path, queued) = store_with(2);
    let good = bytes(&path).unwrap();
    damage_table(&path, "queue");
    assert!(matches!(Core::read_unsent(&path), Err(CoreError::Store(_))));

    std::fs::write(&path, &good).unwrap();
    damage_table(&path, "items");
    let before = bytes(&path);
    let refused = Core::remove_store_losing_all(&path).unwrap_err();
    assert!(
        matches!(
            refused,
            CoreError::UnsentDiffers {
                unsent: Some(2),
                ..
            }
        ),
        "{refused:?}"
    );
    assert_eq!(bytes(&path), before);
    let shown = Core::read_unsent(&path).unwrap();
    assert_eq!(shown.writes.len(), queued.len());
    Core::remove_store(&path, &shown.confirmation).unwrap();
    assert!(!path.exists());
}

#[test]
fn removing_losing_all_goes_for_a_damaged_store_whose_queue_reads_empty() {
    let (_dir, path, _) = store_with(0);
    damage_table(&path, "items");
    Core::remove_store_losing_all(&path).unwrap();
    assert!(!path.exists());
}

fn stopped_flags(path: &Path) -> Vec<(&'static str, Option<bool>)> {
    let flag = |outcome: Result<()>| match outcome {
        Err(CoreError::StoreDamaged {
            set_aside_stopped, ..
        }) => Some(set_aside_stopped),
        _ => None,
    };
    vec![
        ("open", flag(Core::open(path, None).map(drop))),
        ("check", flag(Core::check_store(path))),
        ("read_unsent", flag(Core::read_unsent(path).map(drop))),
        (
            "remove",
            flag(Core::remove_store(path, &store::confirmation(&[]))),
        ),
        ("remove_all", flag(Core::remove_store_losing_all(path))),
        ("replace", flag(Core::replace_refused(path, None).map(drop))),
    ]
}

fn mark_carrying(path: &Path) {
    let conn = store::open(&beside(path, ".carrying")).unwrap();
    store::meta_set(&conn, "set_aside_making", "true").unwrap();
    store::without_log(&conn).unwrap();
}

#[test]
fn every_operation_gives_the_same_set_aside_flag_for_a_damaged_store_with_a_set_aside_marked() {
    let (_dir, path, _) = store_with(1);
    damage_table(&path, "items");
    // The witness: with no set-aside the flag is false wherever it is given.
    for (name, flag) in stopped_flags(&path) {
        assert_ne!(flag, Some(true), "{name}");
    }
    mark_carrying(&path);
    let flags = stopped_flags(&path);
    assert!(
        flags
            .iter()
            .any(|(name, flag)| *name == "check" && flag.is_some()),
        "{flags:?}"
    );
    for (name, flag) in flags {
        assert_eq!(flag, Some(true), "{name}");
    }
}

#[test]
fn a_file_at_the_set_asides_name_stops_every_operation_with_the_flag_true_until_it_is_moved() {
    let (_dir, path, queued) = store_with(1);
    let made = beside(&path, ".carrying");
    std::fs::write(&made, b"unrelated bytes").unwrap();
    for (name, flag) in stopped_flags(&path) {
        if name != "check" {
            assert_eq!(flag, Some(true), "{name}");
        }
    }
    assert_eq!(bytes(&made).unwrap(), b"unrelated bytes");
    assert!(path.exists());

    std::fs::remove_file(&made).unwrap();
    let shown = Core::read_unsent(&path).unwrap();
    assert_eq!(shown.writes.len(), queued.len());
    Core::remove_store(&path, &shown.confirmation).unwrap();
    assert!(!path.exists());
}

#[test]
fn removing_losing_all_goes_for_a_queue_with_one_readable_write_and_one_that_does_not() {
    let (_dir, path, queued) = store_with(2);
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute(
            "UPDATE queue SET payload = x'ff' WHERE id = ?1",
            [&queued[1].id],
        )
        .unwrap();
    }
    // The witness: the queue does not list, though one write in it reads.
    assert!(matches!(Core::read_unsent(&path), Err(CoreError::Store(_))));
    assert!(matches!(
        Core::remove_store(&path, &store::confirmation(&[])),
        Err(CoreError::UnsentDiffers { unsent: None, .. })
    ));
    assert!(path.exists());

    Core::remove_store_losing_all(&path).unwrap();
    assert!(!path.exists());
}

#[test]
fn a_store_sqlite_cannot_read_is_refused_without_the_set_aside_flag() {
    let (_dir, path, queued) = store_with(1);
    damage_table(&path, "items");
    let core = Core::open(&path, None).unwrap();
    let met = core.get(&queued[0].item_id.clone().unwrap()).unwrap_err();
    assert!(
        matches!(
            met,
            CoreError::StoreDamaged {
                set_aside_stopped: false,
                ..
            }
        ),
        "{met:?}"
    );
    drop(core);
    let checked = Core::check_store(&path).unwrap_err();
    assert!(
        matches!(
            checked,
            CoreError::StoreDamaged {
                set_aside_stopped: false,
                ..
            }
        ),
        "{checked:?}"
    );
    let junk = path.with_file_name("junk.sqlite");
    std::fs::write(&junk, "words, not a database. ".repeat(40)).unwrap();
    let opened = Core::open(&junk, None).err().unwrap();
    assert!(
        matches!(
            opened,
            CoreError::StoreDamaged {
                set_aside_stopped: false,
                ..
            }
        ),
        "{opened:?}"
    );
}

#[test]
fn a_folders_store_is_not_set_aside() {
    let (_dir, path, _) = store_with(1);
    store::meta_set(
        &Connection::open(&path).unwrap(),
        crate::folder::settings_file::META_FOLDER,
        "f1",
    )
    .unwrap();
    damage_table(&path, "items");
    assert!(matches!(
        Core::set_aside_damaged(&path),
        Err(CoreError::Invalid(said)) if said.contains("folder's store")
    ));
    assert!(!beside(&path, ".damaged-1").exists());
}

#[test]
fn a_carried_row_write_lays_its_rows_again() {
    let (_dir, path, _) = store_with(0);
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute(
            "INSERT INTO queue (id, kind, item_id, row_table, idempotency_key, payload, queued_at)
             VALUES ('rows', 'write_rows', 'n1', 'lines', 'k-rows',
                     '{\"operations\":[{\"op\":\"put\",\"id\":\"01890000-0000-7000-8000-000000000001\",\"values\":{\"a\":1}},{\"op\":\"delete\",\"id\":\"01890000-0000-7000-8000-000000000002\"}]}',
                     '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
    }
    damage_table(&path, "items");
    assert_eq!(set_aside(&path).carried, 1);
    let conn = Connection::open(&path).unwrap();
    let mut laid = conn
        .prepare("SELECT write_id, item_id, name, id FROM rows_laid ORDER BY id")
        .unwrap();
    let laid: Vec<(String, String, String, String)> = laid
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        laid,
        [
            "01890000-0000-7000-8000-000000000001",
            "01890000-0000-7000-8000-000000000002"
        ]
        .map(|id| ("rows".into(), "n1".into(), "lines".into(), id.to_string()))
        .to_vec()
    );
}

#[test]
fn a_store_another_core_writes_is_neither_checked_nor_set_aside() {
    let (_dir, path, _) = store_with(1);
    let writer = Core::open(&path, None).unwrap();
    assert_eq!(Core::check_store(&path), Err(CoreError::ReadingHandle));
    assert_eq!(
        Core::set_aside_damaged(&path),
        Err(CoreError::ReadingHandle)
    );
    drop(writer);
    Core::check_store(&path).unwrap();
}

#[test]
fn a_writer_that_meets_damage_leaves_the_log_and_the_file_as_they_were() {
    // The witness: a store that reads loses its log into the file at close.
    let (_held, healthy, _) = store_with(1);
    in_log(
        &healthy,
        "INSERT INTO meta (key, value) VALUES ('logged', 'x')",
    );
    drop(Core::open(&healthy, None).unwrap());
    assert!(!beside(&healthy, "-wal").exists());

    let (_dir, path) = damaged_with_log();
    let before = bytes(&path);
    let log = bytes(&beside(&path, "-wal"));
    assert!(log.is_some());
    let core = Core::open(&path, None).unwrap();
    assert_eq!(core.status().unwrap_err().code(), "store_damaged");
    drop(core);
    assert!(
        bytes(&beside(&path, "-wal")) == log,
        "the refusal changed the log"
    );
    assert!(bytes(&path) == before, "the refusal changed the store");
    let done = set_aside(&path);
    assert_eq!((done.carried, done.unread), (2, 0));
}

#[test]
fn a_folders_store_whose_header_is_damaged_is_not_removed_or_replaced() {
    let dir = folder();
    let state = dir.path().join(crate::folder::STATE_DIR);
    std::fs::create_dir(&state).unwrap();
    let path = state.join(store::FOLDER_STORE);
    drop(Core::open(&path, None).unwrap());
    overwrite(&path, 0, 100);
    let before = bytes(&path);

    // The witness: the same file anywhere else is removed.
    let elsewhere = dir.path().join("copy.sqlite");
    std::fs::copy(&path, &elsewhere).unwrap();
    Core::remove_store_losing_all(&elsewhere).unwrap();
    assert!(!elsewhere.exists());

    assert!(matches!(
        Core::remove_store_losing_all(&path),
        Err(CoreError::Invalid(said)) if said.contains("folder's store")
    ));
    assert!(matches!(
        Core::remove_store(&path, &crate::store::confirmation(&[])),
        Err(CoreError::Invalid(_))
    ));
    assert!(matches!(
        Core::replace_refused(&path, None),
        Err(CoreError::Invalid(_))
    ));
    assert!(matches!(
        Core::set_aside_damaged(&path),
        Err(CoreError::Invalid(_))
    ));
    assert_eq!(bytes(&path), before);
}

#[cfg(unix)]
#[test]
fn a_listed_folders_store_reached_by_another_name_is_not_removed() {
    let (registry, _own) = crate::folder::registry::tests::own_registry();
    let dir = folder_in_temp();
    let root = dir.path().join("folder");
    let state = root.join(crate::folder::STATE_DIR);
    std::fs::create_dir_all(&state).unwrap();
    let store_at = state.join(store::FOLDER_STORE);
    drop(Core::open(&store_at, None).unwrap());
    let link = dir.path().join("elsewhere");
    std::os::unix::fs::symlink(&state, &link).unwrap();
    let path = link.join(store::FOLDER_STORE);

    // The witness: unlisted, the folder's state reached by another name is taken for a store of its own.
    overwrite(&path, 0, 100);
    let copy = bytes(&path);
    Core::remove_store_losing_all(&path).unwrap();
    assert!(!store_at.exists());
    std::fs::write(&store_at, copy.as_deref().unwrap()).unwrap();

    registry
        .add(
            &root,
            &crate::directory::Directory::open(&root).unwrap(),
            "f1",
            None,
        )
        .unwrap();
    assert!(matches!(
        Core::remove_store_losing_all(&path),
        Err(CoreError::Invalid(said)) if said.contains("folder's store")
    ));
    assert_eq!(bytes(&store_at), copy);
}

#[cfg(debug_assertions)]
#[test]
fn a_store_whose_set_aside_stopped_is_not_removed_or_replaced_until_it_finishes() {
    let (dir, path, _) = store_with(0);
    let core = Core::open(&path, None).unwrap();
    let source = dir.path().join("offline.txt");
    std::fs::write(&source, b"only upload copy").unwrap();
    core.add_file(&source, &crate::Attachment::default(), &[])
        .unwrap();
    let hash = core
        .queue()
        .unwrap()
        .iter()
        .find(|q| q.kind == crate::WriteKind::UploadBlob)
        .unwrap()
        .blob
        .clone()
        .unwrap();
    drop(core);
    std::fs::remove_file(&source).unwrap();
    damage_table(&path, "items");
    {
        let _stopping = crate::fault::fail_on_this_thread("set-aside-stop:store");
        assert!(Core::set_aside_damaged(&path).is_err());
    }
    assert!(!path.exists());
    let made = beside(&path, ".carrying");
    let carried = bytes(&made);
    let held = || crate::blob::Cache::beside(&path).open_held(&hash).is_ok();
    assert!(held());

    for refused in [
        Core::remove_store(&path, &crate::store::confirmation(&[])).err(),
        Core::remove_store_losing_all(&path).err(),
        Core::replace_refused(&path, None).err(),
        Core::read_unsent(&path).err(),
    ] {
        let refused = refused.expect("refused");
        assert!(
            matches!(
                refused,
                CoreError::StoreDamaged {
                    set_aside_stopped: true,
                    ..
                }
            ),
            "{refused:?}"
        );
        let (named, _, said) = damaged(refused);
        assert_eq!(named, path.display().to_string());
        assert!(said.contains("stopped part way"), "{said}");
        assert!(said.contains("Set it aside"), "{said}");
    }
    assert_eq!(bytes(&made), carried);
    assert!(
        held(),
        "a refused removal took the bytes the carried upload needs"
    );

    let done = set_aside(&path);
    assert!(done.carried > 0);
    assert!(held());
    let shown = Core::read_unsent(&path).unwrap();
    let all = Core::remove_store_losing_all(&path);
    assert!(
        matches!(all, Err(CoreError::UnsentDiffers { .. })),
        "{all:?} {:?}",
        shown.writes
    );
    Core::remove_store(&path, &shown.confirmation).unwrap();
    assert!(!path.exists() && !made.exists());
    Core::open(&path, None).unwrap();
}

#[test]
fn a_file_a_set_aside_did_not_make_is_left_where_it_makes_the_new_store() {
    let (_dir, path, _) = store_with(1);
    damage_table(&path, "items");
    let damaged_bytes = bytes(&path);
    let made = beside(&path, ".carrying");

    // The witness: what a set-aside made before it carried anything is its own, and is made again.
    {
        let conn = store::open(&made).unwrap();
        store::meta_set(&conn, "set_aside_making", "true").unwrap();
        store::without_log(&conn).unwrap();
    }
    assert!(matches!(
        Core::open(&path, None).err(),
        Some(CoreError::StoreDamaged { .. })
    ));
    assert_eq!(set_aside(&path).carried, 1);
    store::remove(&path).unwrap();
    std::fs::rename(beside(&path, ".damaged-1"), &path).unwrap();

    for other in [
        b"unrelated bytes".to_vec(),
        bytes(&path).unwrap()[..4096].to_vec(),
    ] {
        std::fs::write(&made, &other).unwrap();
        let before = bytes(&path);
        let said = Core::set_aside_damaged(&path).unwrap_err().to_string();
        assert!(said.contains(&made.display().to_string()), "{said}");
        assert!(said.contains("Move it elsewhere"), "{said}");
        assert_eq!(bytes(&made), Some(other));
        assert_eq!(bytes(&path), before);
        assert!(!beside(&path, ".damaged-1").exists());
        let (_, _, said) = damaged(Core::open(&path, None).err().unwrap());
        assert!(said.contains("is not one a set-aside made"), "{said}");
    }
    assert_eq!(bytes(&path), damaged_bytes);
}

#[test]
fn a_set_aside_carries_every_queue_column_and_keeps_upload_bytes() {
    let (dir, path, _) = store_with(0);
    let core = Core::open(&path, None).unwrap();
    let source = dir.path().join("offline.txt");
    std::fs::write(&source, b"offline upload bytes").unwrap();
    core.add_file(&source, &crate::Attachment::default(), &[])
        .unwrap();
    let queued = core.queue().unwrap();
    let hash = queued
        .iter()
        .find(|q| q.kind == crate::WriteKind::UploadBlob)
        .unwrap()
        .blob
        .clone()
        .unwrap();
    core.set_file_budget(crate::FileBudget::Bytes(0)).unwrap();
    let rows = |path: &Path| {
        let conn = Connection::open(path).unwrap();
        let mut statement = conn.prepare("SELECT * FROM queue ORDER BY seq").unwrap();
        let count = statement.column_count();
        statement
            .query_map([], |row| {
                (0..count)
                    .map(|i| row.get::<_, rusqlite::types::Value>(i))
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
    };
    drop(core);
    let before = rows(&path);
    damage_table(&path, "items");
    assert_eq!(set_aside(&path).carried, queued.len() as u64);
    assert_eq!(rows(&path), before);
    let core = Core::open(&path, None).unwrap();
    core.trim_files().unwrap();
    let mut contents = Vec::new();
    std::io::Read::read_to_end(
        &mut core.cache().unwrap().open_held(&hash).unwrap(),
        &mut contents,
    )
    .unwrap();
    assert_eq!(contents, b"offline upload bytes");
}

#[test]
fn a_set_aside_of_a_store_at_schema_13_carries_its_writes_with_the_instance_each_was_made_for() {
    let (_dir, path, queued) = store_built_with(3);
    let ids: Vec<&str> = queued.iter().map(|write| write.id.as_str()).collect();
    {
        let conn = Connection::open(&path).unwrap();
        for (id, reason) in [(ids[1], "instance_changed"), (ids[2], "record_unread")] {
            conn.execute(
                "UPDATE queue SET verdict = 'blocked', reason = ?2 WHERE id = ?1",
                [id, reason],
            )
            .unwrap();
        }
        store::meta_set(&conn, "carried_for_instance", ANOTHER_INSTANCE).unwrap();
    }
    store::testing::as_schema_13(&path);
    damage_table(&path, "items");
    let done = set_aside(&path);
    assert_eq!((done.carried, done.unread), (3, 0));
    let core = Core::open(&path, None).unwrap();
    assert_eq!(
        core.queue().unwrap().iter().map(sent).collect::<Vec<_>>(),
        queued.iter().map(sent).collect::<Vec<_>>()
    );
    let conn = core.conn().unwrap();
    let made_for = |id: &str| -> Option<String> {
        conn.query_row("SELECT made_for FROM queue WHERE id = ?1", [id], |row| {
            row.get(0)
        })
        .unwrap()
    };
    assert_eq!(
        ids.iter().map(|id| made_for(id)).collect::<Vec<_>>(),
        [
            Some(crate::scripted::INSTANCE.to_string()),
            Some(String::new()),
            Some(ANOTHER_INSTANCE.to_string()),
        ]
    );
    assert_eq!(
        store::meta_get(&conn, "carried_for_instance").unwrap(),
        None
    );
}

#[test]
fn a_set_aside_that_cannot_read_which_instance_a_write_held_record_unread_was_made_for_makes_it_for_none()
 {
    let (_dir, path, queued) = store_built_with(2);
    let ids: Vec<&str> = queued.iter().map(|write| write.id.as_str()).collect();
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute(
            "UPDATE queue SET verdict = 'blocked', reason = 'record_unread' WHERE id = ?1",
            [ids[1]],
        )
        .unwrap();
        // Rows enough that the instance and the instance the write was carried for sit on different pages of `meta`.
        for at in 0..16 {
            store::meta_set(&conn, &format!("filler/{at}"), &"x".repeat(1000)).unwrap();
        }
        store::meta_set(&conn, "carried_for_instance", ANOTHER_INSTANCE).unwrap();
    }
    store::testing::as_schema_13(&path);
    Connection::open(&path)
        .unwrap()
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
        .unwrap();
    let (size, _) = page_of(&path, "meta");
    let file = std::fs::read(&path).unwrap();
    let holding: Vec<usize> = file
        .chunks(size as usize)
        .enumerate()
        .filter(|(_, page)| {
            let has = |needle: &[u8]| page.windows(needle.len()).any(|at| at == needle);
            has(b"carried_for_instance") && has(ANOTHER_INSTANCE.as_bytes())
        })
        .map(|(at, _)| at)
        .collect();
    assert_eq!(holding.len(), 1, "the carried instance is on one page");
    let held_instance = &file[holding[0] * size as usize..][..size as usize];
    assert!(
        !held_instance
            .windows(crate::scripted::INSTANCE.len())
            .any(|at| at == crate::scripted::INSTANCE.as_bytes()),
        "the instance shares the page"
    );
    overwrite(&path, holding[0] as u64 * size, size as usize);
    set_aside(&path);
    let core = Core::open(&path, None).unwrap();
    let conn = core.conn().unwrap();
    // The witness: the instance itself still reads.
    assert_eq!(
        store::meta_get(&conn, store::META_INSTANCE_ID)
            .unwrap()
            .as_deref(),
        Some(crate::scripted::INSTANCE)
    );
    let made_for = |id: &str| -> Option<String> {
        conn.query_row("SELECT made_for FROM queue WHERE id = ?1", [id], |row| {
            row.get(0)
        })
        .unwrap()
    };
    assert_eq!(
        ids.iter().map(|id| made_for(id)).collect::<Vec<_>>(),
        [
            Some(crate::scripted::INSTANCE.to_string()),
            Some(String::new())
        ]
    );
}

fn store_with_a_lost_bodys_edge() -> (tempfile::TempDir, PathBuf, String) {
    let (dir, path, queued) = store_with(1);
    let write = &queued[0];
    let item = write.item_id.as_ref().unwrap();
    let core = Core::open(&path, None).unwrap();
    let conn = core.conn().unwrap();
    conn.execute(
        "UPDATE queue SET kind = 'update_item', verdict = 'conflicted',
                answer = '{\"conflict_resolution\":{\"fields\":[\"body\"]}}',
                conflicted_copy_id = 'sibling'
          WHERE id = ?1",
        [&write.id],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO queue (id, kind, item_id, to_id, edge_id, idempotency_key, payload, depends_on, queued_at)
         VALUES ('edge', 'create_edge', ?1, 'other', 'edge-id', 'edge-key', '{}', ?2, '2026-01-01T00:00:00Z')",
        rusqlite::params![item, serde_json::to_string(&[&write.id]).unwrap()],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO body_edges (write_id, item_id, kind, other_id, body_write)
         VALUES ('edge', ?1, 'link', 'other', ?2)",
        rusqlite::params![item, write.id],
    )
    .unwrap();
    let edge = store::queued_write(&conn, "edge").unwrap().unwrap();
    assert!(
        crate::body::rule::lost_body(&conn, &edge)
            .unwrap()
            .is_some()
    );
    drop(conn);
    drop(core);
    (dir, path, "edge".into())
}

fn verdict_of(path: &Path, id: &str) -> (Option<crate::Verdict>, Option<String>) {
    let core = Core::open(path, None).unwrap();
    let conn = core.conn().unwrap();
    let write = store::queued_write(&conn, id).unwrap().unwrap();
    (write.verdict, write.reason)
}

#[test]
fn a_carried_write_whose_guarding_record_does_not_read_is_held() {
    // The witness: with its record read, the edge is carried waiting, and the record goes with it.
    let (_held, path, edge) = store_with_a_lost_bodys_edge();
    damage_table(&path, "items");
    let done = set_aside(&path);
    assert_eq!((done.whole, done.record_unread), (true, 0));
    assert_eq!(verdict_of(&path, &edge), (None, None));
    let rows: i64 = Connection::open(&path)
        .unwrap()
        .query_row("SELECT COUNT(*) FROM body_edges", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 1);

    let (_dir, path, edge) = store_with_a_lost_bodys_edge();
    damage_table(&path, "body_edges");
    let done = set_aside(&path);
    assert_eq!((done.whole, done.record_unread), (false, 1));
    assert_eq!(
        verdict_of(&path, &edge),
        (
            Some(crate::Verdict::Blocked),
            Some("record_unread".to_string())
        )
    );
}

#[test]
fn a_carried_update_stays_one_a_moved_item_refuses() {
    let (_dir, path, queued) = store_with(2);
    {
        let conn = Connection::open(&path).unwrap();
        store::refuse_when_moved(&conn, &queued[0].id).unwrap();
    }
    damage_table(&path, "items");
    assert_eq!(set_aside(&path).carried, 2);
    let core = Core::open(&path, None).unwrap();
    let conn = core.conn().unwrap();
    assert!(store::refused_when_moved(&conn, &queued[0].id).unwrap());
    assert!(!store::refused_when_moved(&conn, &queued[1].id).unwrap());
}

#[test]
fn a_create_whose_chosen_tier_does_not_read_is_held_and_the_rest_wait() {
    let (_dir, path, queued) = store_built_with(2);
    store::choose_tier(
        &Connection::open(&path).unwrap(),
        &queued[0].id,
        crate::Tier::Feed,
    )
    .unwrap();
    damage_table(&path, "meta");
    let done = set_aside(&path);
    assert_eq!(
        (done.carried, done.whole, done.record_unread),
        (2, false, 1)
    );
    assert_eq!(
        verdict_of(&path, &queued[0].id).1.as_deref(),
        Some("record_unread")
    );
    assert_eq!(verdict_of(&path, &queued[1].id), (None, None));
}

#[test]
fn a_log_with_no_store_of_a_set_asides_beside_it_is_left_and_named() {
    for (name, log) in [
        (".carrying", "-wal"),
        (".carrying", "-journal"),
        (".carrying", "-shm"),
        (".making", "-wal"),
    ] {
        let (_dir, path, _) = store_with(1);
        damage_table(&path, "items");
        let stray = beside(&beside(&path, name), log);
        std::fs::write(&stray, b"a person's log").unwrap();
        let before = bytes(&path);
        let said = Core::set_aside_damaged(&path).unwrap_err().to_string();
        assert!(said.contains(&stray.display().to_string()), "{said}");
        assert_eq!(bytes(&stray).as_deref(), Some(&b"a person's log"[..]));
        assert_eq!(bytes(&path), before, "{name}{log}");
        assert!(!beside(&path, ".damaged-1").exists(), "{name}{log}");
        assert!(!beside(&path, name).exists(), "{name}{log}");

        // The witness: with the log moved, the set-aside goes ahead.
        std::fs::remove_file(&stray).unwrap();
        assert_eq!(set_aside(&path).carried, 1, "{name}{log}");
    }
}

#[test]
fn a_new_store_left_part_made_is_removed_only_where_it_holds_nothing_or_a_set_aside_marked_it() {
    let making = |path: &Path| beside(path, ".making");
    let empty = |path: &Path| std::fs::write(making(path), b"").unwrap();
    let marked = |path: &Path| {
        store::make_marked(&making(path), &[("set_aside_making", "true")]).unwrap();
    };
    let crashed = |path: &Path| logged(path, false);
    for (left, make) in [
        ("empty", &empty as &dyn Fn(&Path)),
        ("marked", &marked),
        ("crashed", &crashed),
    ] {
        let (_dir, path, _) = store_with(1);
        damage_table(&path, "items");
        make(&path);
        assert_eq!(set_aside(&path).carried, 1, "{left}");
        for log in store::STORE_FILES {
            assert!(!beside(&making(&path), log).exists(), "{left}{log}");
        }
    }

    let unmarked = |path: &Path| drop(store::open(&making(path)).unwrap());
    let other = |path: &Path| std::fs::write(making(path), b"unrelated bytes").unwrap();
    let committed = |path: &Path| logged(path, true);
    for (left, make) in [
        ("unmarked", &unmarked as &dyn Fn(&Path)),
        ("other", &other),
        ("committed", &committed),
    ] {
        let (_dir, path, _) = store_with(1);
        damage_table(&path, "items");
        make(&path);
        let kept = bytes(&making(&path));
        let before = bytes(&path);
        let said = match Core::set_aside_damaged(&path) {
            Err(error) => error.to_string(),
            Ok(done) => panic!("{left}: set aside past what it did not make: {done:?}"),
        };
        assert!(
            said.contains(&making(&path).display().to_string()),
            "{said}"
        );
        assert_eq!(bytes(&making(&path)), kept, "{left}");
        assert_eq!(bytes(&path), before, "{left}");
        assert!(!beside(&path, ".carrying").exists(), "{left}");
        assert!(!beside(&path, ".damaged-1").exists(), "{left}");
    }
}

fn logged(path: &Path, committed: bool) {
    empty_with_log(&beside(path, ".making"), committed);
}

fn empty_with_log(made: &Path, committed: bool) {
    let scratch = beside(made, ".scratch");
    std::fs::write(made, b"").unwrap();
    let conn = Connection::open(&scratch).unwrap();
    conn.execute_batch(
        "PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0; PRAGMA cache_size = 1;
         BEGIN; CREATE TABLE t (x);
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 500)
         INSERT INTO t SELECT randomblob(1000) FROM n;",
    )
    .unwrap();
    if committed {
        conn.execute_batch("COMMIT").unwrap();
    }
    let log = bytes(&beside(&scratch, "-wal")).unwrap();
    assert!(!log.is_empty());
    std::fs::write(beside(made, "-wal"), log).unwrap();
    drop(conn);
    store::remove(&scratch).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn a_set_aside_stopped_while_it_makes_the_new_store_leaves_nothing_at_carrying_and_finishes() {
    for stop in ["made", "making"] {
        let (_dir, path, queued) = store_with(1);
        damage_table(&path, "items");
        let damaged_bytes = bytes(&path);
        {
            let _stopping = crate::fault::fail_on_this_thread(&format!("set-aside-stop:{stop}"));
            assert!(Core::set_aside_damaged(&path).is_err(), "{stop}");
        }
        assert!(!beside(&path, ".carrying").exists(), "{stop}");
        assert_eq!(bytes(&path), damaged_bytes, "{stop}");
        let done = set_aside(&path);
        assert_eq!((done.carried, done.unread), (1, 0), "{stop}");
        assert!(done.set_aside.ends_with("core.sqlite.damaged-1"), "{stop}");
        assert!(!beside(&path, ".making").exists(), "{stop}");
        let carried = Core::open(&path, None).unwrap().queue().unwrap();
        assert_eq!(
            carried.iter().map(sent).collect::<Vec<_>>(),
            queued.iter().map(sent).collect::<Vec<_>>()
        );
    }
}

#[test]
fn every_carried_write_whose_record_does_not_read_is_held_whatever_its_verdict() {
    let (_dir, path, queued) = store_with(3);
    {
        let conn = Connection::open(&path).unwrap();
        for write in &queued {
            store::choose_tier(&conn, &write.id, crate::Tier::Feed).unwrap();
        }
        conn.execute(
            "UPDATE queue SET verdict = 'blocked', reason = 'key_spent',
                    answered_at = '2026-01-01T00:00:00Z' WHERE id = ?1",
            [&queued[0].id],
        )
        .unwrap();
        conn.execute(
            "UPDATE queue SET verdict = 'dead', answered_at = '2026-01-01T00:00:00Z' WHERE id = ?1",
            [&queued[1].id],
        )
        .unwrap();
    }
    damage_table(&path, "meta");
    let done = set_aside(&path);
    assert_eq!((done.carried, done.record_unread), (3, 3));
    for write in &queued {
        assert_eq!(
            verdict_of(&path, &write.id),
            (
                Some(crate::Verdict::Blocked),
                Some("record_unread".to_string())
            ),
            "{}",
            write.id
        );
    }

    let core = Core::open(&path, None).unwrap();
    assert!(core.release(&queued[0].id).unwrap());
    let released = core
        .queue()
        .unwrap()
        .into_iter()
        .find(|write| write.id == queued[0].id)
        .unwrap();
    assert_eq!(
        (released.verdict, released.idempotency_key),
        (None, queued[0].idempotency_key.clone())
    );
}

#[test]
fn a_kept_write_carried_from_a_damaged_store_still_waits_for_the_one_it_goes_after() {
    let (_dir, path, queued) = store_with(2);
    let [behind, ahead] = [&queued[0].id, &queued[1].id];
    let conn = Connection::open(&path).unwrap();
    store::restored::go_after(&conn, behind, &[ahead]).unwrap();
    drop(conn);
    damage_table(&path, "items");
    assert!(set_aside(&path).whole);
    let conn = Connection::open(&path).unwrap();
    let waits = |id: &str| store::restored::behind_kept(&conn, id).unwrap();
    assert_eq!([waits(behind), waits(ahead)], [true, false]);
}

#[test]
fn a_write_held_record_unread_keeps_its_reason_when_the_copy_moves_to_another_instance() {
    let (_dir, path, edge) = store_with_a_lost_bodys_edge();
    damage_table(&path, "body_edges");
    assert_eq!(set_aside(&path).record_unread, 1);
    let core = Core::open(&path, None).unwrap();
    built_from(&core, crate::scripted::INSTANCE);
    let waiting = core.create_item(&note(None)).unwrap();
    built_from_another_instance(&core);
    let conn = core.conn().unwrap();
    let reason = |id: &str| store::queued_write(&conn, id).unwrap().unwrap().reason;
    // The witness: a write that was waiting is held for the instance.
    assert_eq!(reason(&waiting.id).as_deref(), Some("instance_changed"));
    assert_eq!(reason(&edge).as_deref(), Some("record_unread"));
}

#[cfg(unix)]
#[test]
fn a_folders_store_that_fails_to_open_on_damage_keeps_its_log() {
    let dir = folder_in_temp();
    let state = dir.path().join(crate::folder::STATE_DIR);
    std::fs::create_dir(&state).unwrap();
    let path = state.join(store::FOLDER_STORE);
    drop(Core::open(&path, None).unwrap());
    damage_table(&path, "meta");
    in_log(
        &path,
        "CREATE TABLE logged (x); INSERT INTO logged VALUES (1);",
    );
    let before = bytes(&path);
    let log = bytes(&beside(&path, "-wal"));
    assert!(log.is_some());
    let directory = crate::directory::Directory::open(&state).unwrap();
    let error = Core::open_directory(&directory, &path, None).err().unwrap();
    assert_eq!(error.code(), "store_damaged", "{error}");
    assert!(
        bytes(&beside(&path, "-wal")) == log,
        "the open changed the log"
    );
    assert!(bytes(&path) == before, "the open changed the store");
}

#[test]
fn an_empty_file_whose_log_holds_writes_keeps_its_log() {
    // SQLite 3.54.1 deletes a log beside an empty file at the first read of it (`pagerOpenWalIfPresent`).
    let (_dir, path, _) = store_with(0);
    store::remove(&path).unwrap();
    empty_with_log(&path, true);
    let log = bytes(&beside(&path, "-wal"));
    let (named, unsent, _) = damaged(Core::check_store(&path).unwrap_err());
    assert_eq!((named, unsent), (path.display().to_string(), None));
    assert_eq!(bytes(&beside(&path, "-wal")), log);
    let done = set_aside(&path);
    assert_eq!(bytes(&beside(Path::new(&done.set_aside), "-wal")), log);

    let (_dir, path, _) = store_with(1);
    damage_table(&path, "items");
    let made = beside(&path, ".carrying");
    empty_with_log(&made, true);
    let log = bytes(&beside(&made, "-wal"));
    let said = Core::set_aside_damaged(&path).unwrap_err().to_string();
    assert!(said.contains(&made.display().to_string()), "{said}");
    assert!(Core::open(&path, None).is_err());
    assert_eq!(bytes(&beside(&made, "-wal")), log);
}

fn reason_of(core: &Core, id: &str) -> Option<String> {
    store::queued_write(&core.conn().unwrap(), id)
        .unwrap()
        .unwrap()
        .reason
}

const ANOTHER_INSTANCE: &str = "another-instance";

fn carried_record_unread(count: usize) -> (tempfile::TempDir, PathBuf, Vec<QueuedWrite>) {
    let (dir, path, queued) = store_built_with(count);
    damage_table(&path, "body_checks");
    assert_eq!(set_aside(&path).record_unread, count as u64);
    (dir, path, queued)
}

fn built_from_another_instance(core: &Core) {
    built_from(core, ANOTHER_INSTANCE);
}

#[test]
fn a_write_held_record_unread_whose_instance_changed_needs_a_second_release() {
    let (_dir, path, queued) = carried_record_unread(2);
    let core = Core::open(&path, None).unwrap();
    let (first, second) = (&queued[0].id, &queued[1].id);
    // The witness: with the instance unchanged, one release sends it.
    assert!(core.release(second).unwrap());
    assert_eq!(reason_of(&core, second), None);

    built_from_another_instance(&core);
    assert_eq!(reason_of(&core, first).as_deref(), Some("record_unread"));
    assert!(!core.release(first).unwrap());
    assert_eq!(reason_of(&core, first).as_deref(), Some("instance_changed"));
    assert!(core.release(first).unwrap());
    assert_eq!(reason_of(&core, first), None);
}

#[test]
fn a_later_set_aside_keeps_record_unread_writes_held_for_the_instance() {
    // The witness: with the instance unchanged, a later set-aside's store sends the write on one release.
    for (damaged, moved, held) in [("items", false, false), ("items", true, true)] {
        let (_dir, path, queued) = carried_record_unread(1);
        if moved {
            built_from_another_instance(&Core::open(&path, None).unwrap());
        }
        damage_table(&path, damaged);
        set_aside(&path);
        let core = Core::open(&path, None).unwrap();
        let id = &queued[0].id;
        assert_eq!(
            reason_of(&core, id).as_deref(),
            Some("record_unread"),
            "{damaged}"
        );
        assert_eq!(core.release(id).unwrap(), !held, "{damaged}, moved {moved}");
        if held {
            assert_eq!(reason_of(&core, id).as_deref(), Some("instance_changed"));
            assert!(core.release(id).unwrap());
        }
        assert_eq!(reason_of(&core, id), None);
    }
}

#[test]
fn a_write_released_from_record_unread_before_hydration_is_held_by_another_instance() {
    for (hydrated_from, held) in [(crate::scripted::INSTANCE, false), (ANOTHER_INSTANCE, true)] {
        let (_dir, path, queued) = carried_record_unread(1);
        damage_table(&path, "meta");
        set_aside(&path);
        let core = Core::open(&path, None).unwrap();
        let id = &queued[0].id;
        assert_eq!(reason_of(&core, id).as_deref(), Some("record_unread"));
        assert!(core.release(id).unwrap());
        built_from(&core, hydrated_from);
        assert_eq!(
            reason_of(&core, id).as_deref(),
            held.then_some("instance_changed"),
            "hydrated from {hydrated_from}"
        );
    }
}

fn one_batch(core: &Core, queued: &[QueuedWrite]) {
    let conn = core.conn().unwrap();
    conn.execute("UPDATE queue SET kind = 'write_rows'", [])
        .unwrap();
    conn.execute(
        "UPDATE queue SET batched_with = ?1 WHERE id = ?2",
        rusqlite::params![queued[0].id, queued[1].id],
    )
    .unwrap();
}

#[test]
fn a_conditional_release_of_a_batch_member_checks_its_reason_before_releasing_the_batch() {
    let (_dir, path, queued) = carried_record_unread(2);
    let core = Core::open(&path, None).unwrap();
    one_batch(&core, &queued);
    built_from_another_instance(&core);
    let member = &queued[1].id;
    let before = core.queue().unwrap();
    let revision = || store::copy_revision(&core.conn().unwrap()).unwrap();
    let unchanged = revision();
    assert!(
        !core
            .release_if_blocked(member, crate::BlockedReason::KeySpent)
            .unwrap()
    );
    assert_eq!(core.queue().unwrap(), before);
    assert_eq!(revision(), unchanged);
    let held = core
        .release_one(member, Some(crate::BlockedReason::RecordUnread))
        .unwrap();
    assert_eq!((held.released, held.instance_changed), (0, 2));
    assert!(
        core.release_if_blocked(member, crate::BlockedReason::InstanceChanged)
            .unwrap()
    );
    let released = core.queue().unwrap();
    assert_eq!(released.len(), 2);
    assert!(released.iter().all(|write| write.verdict.is_none()));
    assert!(revision() > unchanged);
}

#[test]
fn a_row_batch_released_from_record_unread_is_held_for_the_instance_as_one() {
    // The witness: with the instance unchanged, a release by reason sends the batch.
    let (_dir, path, queued) = carried_record_unread(2);
    let core = Core::open(&path, None).unwrap();
    one_batch(&core, &queued);
    assert_eq!(
        core.release_reason(crate::BlockedReason::RecordUnread)
            .unwrap(),
        2
    );

    let (_dir, path, queued) = carried_record_unread(2);
    let core = Core::open(&path, None).unwrap();
    one_batch(&core, &queued);
    built_from_another_instance(&core);
    let held = core
        .release_reason_report(crate::BlockedReason::RecordUnread)
        .unwrap();
    assert_eq!((held.released, held.instance_changed), (0, 2));
    for write in &queued {
        assert_eq!(
            reason_of(&core, &write.id).as_deref(),
            Some("instance_changed")
        );
    }

    let (_dir, path, queued) = carried_record_unread(2);
    let core = Core::open(&path, None).unwrap();
    one_batch(&core, &queued);
    built_from_another_instance(&core);
    assert!(!core.release(&queued[1].id).unwrap());
    for write in &queued {
        assert_eq!(
            reason_of(&core, &write.id).as_deref(),
            Some("instance_changed")
        );
    }
    assert_eq!(
        core.release_reason(crate::BlockedReason::InstanceChanged)
            .unwrap(),
        2
    );
}

#[test]
fn a_write_held_record_unread_from_a_store_whose_instance_does_not_read_needs_one_release() {
    let (_dir, path, queued) = store_built_with(2);
    store::choose_tier(
        &Connection::open(&path).unwrap(),
        &queued[0].id,
        crate::Tier::Feed,
    )
    .unwrap();
    damage_table(&path, "meta");
    assert_eq!(set_aside(&path).record_unread, 1);
    let core = Core::open(&path, None).unwrap();
    built_from(&core, crate::scripted::INSTANCE);
    assert_eq!(
        core.release_reason(crate::BlockedReason::RecordUnread)
            .unwrap(),
        1
    );
    for write in &queued {
        assert_eq!(reason_of(&core, &write.id), None);
    }
}

fn emptied_with_log(count: usize) -> (tempfile::TempDir, PathBuf, Vec<QueuedWrite>) {
    let (dir, path, queued) = store_with(count);
    in_log(&path, "VACUUM;");
    std::fs::write(&path, b"").unwrap();
    (dir, path, queued)
}

#[test]
fn every_open_refuses_an_empty_file_whose_log_holds_writes_and_a_set_aside_carries_them() {
    // The witness: a log with nothing committed beside an empty file is an empty store, which opens.
    let (_dir, path, _) = store_with(0);
    store::remove(&path).unwrap();
    empty_with_log(&path, false);
    drop(Core::open(&path, None).unwrap());

    let (_dir, path, queued) = emptied_with_log(2);
    let log = bytes(&beside(&path, "-wal"));
    let (named, unsent, said) = damaged(Core::open(&path, None).err().unwrap());
    assert_eq!((named, unsent), (path.display().to_string(), None));
    assert!(said.contains("log holds committed writes"), "{said}");
    assert_eq!(bytes(&beside(&path, "-wal")), log);
    assert_eq!(bytes(&path), Some(Vec::new()));
    let (named, _, _) = damaged(Core::open_reader(&path).err().unwrap());
    assert_eq!(named, path.display().to_string());
    assert_eq!(bytes(&beside(&path, "-wal")), log);

    let done = set_aside(&path);
    assert_eq!((done.carried, done.unread), (2, 0));
    let aside = PathBuf::from(&done.set_aside);
    assert_eq!(bytes(&beside(&aside, "-wal")), log);
    assert_eq!(bytes(&aside), Some(Vec::new()));
    let core = Core::open(&path, None).unwrap();
    let carried = core.queue().unwrap();
    assert_eq!(
        carried.iter().map(sent).collect::<Vec<_>>(),
        queued.iter().map(sent).collect::<Vec<_>>()
    );
    let holder = path.parent().unwrap();
    let left: Vec<_> = std::fs::read_dir(holder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .filter(|name| name.to_string_lossy().starts_with(".marfa-reading"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn an_emptied_store_is_shown_damaged_by_read_unsent_and_removed_losing_all() {
    let (_dir, path, _) = emptied_with_log(2);
    let log = bytes(&beside(&path, "-wal"));
    let (named, _, said) = damaged(Core::read_unsent(&path).err().unwrap());
    assert_eq!(named, path.display().to_string());
    assert!(said.contains("log holds committed writes"), "{said}");
    assert_eq!(bytes(&beside(&path, "-wal")), log);
    assert_eq!(bytes(&path), Some(Vec::new()));

    Core::remove_store_losing_all(&path).unwrap();
    assert!(!path.exists() && !beside(&path, "-wal").exists());
}

#[cfg(unix)]
#[test]
fn a_folders_store_whose_file_is_empty_and_whose_log_holds_writes_is_refused_and_kept() {
    let dir = folder_in_temp();
    let state = dir.path().join(crate::folder::STATE_DIR);
    std::fs::create_dir(&state).unwrap();
    let path = state.join(store::FOLDER_STORE);
    drop(Core::open(&path, None).unwrap());
    in_log(&path, "VACUUM;");
    std::fs::write(&path, b"").unwrap();
    let log = bytes(&beside(&path, "-wal"));
    let directory = crate::directory::Directory::open(&state).unwrap();
    let (named, _, _) = damaged(Core::open_directory(&directory, &path, None).err().unwrap());
    assert_eq!(named, path.display().to_string());
    assert_eq!(bytes(&beside(&path, "-wal")), log);
    let (named, _, _) = damaged(Core::read_directory(&directory, &path).err().unwrap());
    assert_eq!(named, path.display().to_string());
    assert_eq!(bytes(&beside(&path, "-wal")), log);
    assert_eq!(bytes(&path), Some(Vec::new()));
}

#[test]
fn a_log_of_64_kib_pages_beside_an_empty_file_is_refused_and_carried() {
    let (_dir, path, queued) = store_with(2);
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode = DELETE; PRAGMA page_size = 65536; VACUUM;
             PRAGMA journal_mode = WAL;",
        )
        .unwrap();
    }
    in_log(&path, "VACUUM;");
    std::fs::write(&path, b"").unwrap();
    let log = bytes(&beside(&path, "-wal")).unwrap();
    assert_eq!(log[8..12], 65_536u32.to_be_bytes());
    damaged(Core::open(&path, None).err().unwrap());
    assert_eq!(bytes(&beside(&path, "-wal")), Some(log.clone()));
    let done = set_aside(&path);
    assert_eq!((done.carried, done.unread), (2, 0), "{done:?}");
    assert_eq!(
        bytes(&beside(Path::new(&done.set_aside), "-wal")),
        Some(log)
    );
    assert_eq!(
        Core::open(&path, None)
            .unwrap()
            .queue()
            .unwrap()
            .iter()
            .map(sent)
            .collect::<Vec<_>>(),
        queued.iter().map(sent).collect::<Vec<_>>()
    );
}

#[test]
fn a_log_whose_tail_is_torn_or_foreign_still_gives_its_committed_writes() {
    for tail in ["torn", "foreign"] {
        let (_dir, path, _) = emptied_with_log(2);
        let log_path = beside(&path, "-wal");
        let mut log = bytes(&log_path).unwrap();
        if tail == "torn" {
            log.extend_from_slice(&[0, 0, 0, 1, 0, 0, 0, 0, 11]);
        } else {
            let mut frame = log[32..32 + 24 + 4096].to_vec();
            frame[8] ^= 1;
            log.extend_from_slice(&frame);
        }
        std::fs::write(&log_path, &log).unwrap();
        let done = set_aside(&path);
        assert_eq!(done.carried, 2, "{tail}, {done:?}");
        assert_eq!(
            bytes(&beside(Path::new(&done.set_aside), "-wal")),
            Some(log)
        );
    }
}

#[cfg(target_os = "macos")]
struct AclCleared(PathBuf);

#[cfg(target_os = "macos")]
impl Drop for AclCleared {
    fn drop(&mut self) {
        let _ = std::process::Command::new("chmod")
            .arg("-N")
            .arg(&self.0)
            .status();
    }
}

#[cfg(target_os = "macos")]
#[test]
fn a_log_that_cannot_be_copied_to_be_read_stops_the_set_aside_before_anything_moves() {
    let (dir, path, _) = emptied_with_log(2);
    let _unlocked = AclCleared(dir.path().to_path_buf());
    let log = bytes(&beside(&path, "-wal"));
    let acl = |args: &[&str]| {
        assert!(
            std::process::Command::new("chmod")
                .args(args)
                .arg(dir.path())
                .status()
                .unwrap()
                .success()
        );
    };
    acl(&["+a", "everyone deny add_subdirectory"]);
    let refused = Core::set_aside_damaged(&path);
    acl(&["-N"]);
    let said = refused.unwrap_err().to_string();
    assert!(said.contains("cannot be copied to be read"), "{said}");
    assert_eq!(bytes(&path), Some(Vec::new()));
    assert_eq!(bytes(&beside(&path, "-wal")), log);
    assert!(
        present_beside(&path).is_empty(),
        "{:?}",
        present_beside(&path)
    );
    let done = set_aside(&path);
    assert_eq!(
        (done.carried, done.set_aside.ends_with(".damaged-1")),
        (2, true)
    );
}

#[cfg(target_os = "macos")]
fn present_beside(path: &Path) -> Vec<std::ffi::OsString> {
    let own = [
        path.to_path_buf(),
        beside(path, "-wal"),
        beside(path, ".writer-lock"),
    ];
    std::fs::read_dir(path.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|name| !own.contains(name))
        .map(|name| name.file_name().unwrap().to_owned())
        .collect()
}

#[test]
fn a_write_refused_unsent_whose_record_does_not_read_is_held_past_its_dependencys_release() {
    // The witness: with its record read, the edge is carried refused, and releasing the dead write it depends on releases it.
    for (damaged, kept) in [("items", None), ("body_edges", Some("record_unread"))] {
        let (_dir, path, edge) = store_with_a_lost_bodys_edge();
        let body: String = {
            let conn = Connection::open(&path).unwrap();
            conn.execute(
                "UPDATE queue SET verdict = 'dead', answer = NULL, conflicted_copy_id = NULL,
                        answered_at = '2026-01-01T00:00:00Z' WHERE id <> 'edge'",
                [],
            )
            .unwrap();
            conn.execute(
                "UPDATE queue SET verdict = 'refused', reason = 'the write it depends on died',
                        sent = 0, answered_at = '2026-01-01T00:00:00Z',
                        payload = json_object('id', edge_id, 'from_id', item_id,
                          'to_id', to_id, 'edge_type', 'link', 'properties', json('{}'))
                  WHERE id = 'edge'",
                [],
            )
            .unwrap();
            conn.query_row("SELECT id FROM queue WHERE id <> 'edge'", [], |row| {
                row.get(0)
            })
            .unwrap()
        };
        damage_table(&path, damaged);
        let done = set_aside(&path);
        assert_eq!(done.record_unread, u64::from(kept.is_some()), "{damaged}");
        let core = Core::open(&path, None).unwrap();
        assert!(core.release(&body).unwrap(), "{damaged}");
        assert_eq!(reason_of(&core, &edge).as_deref(), kept, "{damaged}");
        let verdict = store::queued_write(&core.conn().unwrap(), &edge)
            .unwrap()
            .unwrap()
            .verdict;
        assert_eq!(verdict, kept.map(|_| crate::Verdict::Blocked), "{damaged}");
    }
}

fn index_from(path: &Path, before: &[u8], index: &str) {
    let conn = Connection::open(path).unwrap();
    let size: i64 = conn
        .query_row("PRAGMA page_size", [], |row| row.get(0))
        .unwrap();
    let root: i64 = conn
        .query_row(
            "SELECT rootpage FROM sqlite_master WHERE type = 'index' AND name = ?1",
            [index],
            |row| row.get(0),
        )
        .unwrap();
    drop(conn);
    let (size, at) = (size as usize, (root as usize - 1) * size as usize);
    let mut file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
    file.seek(SeekFrom::Start(at as u64)).unwrap();
    file.write_all(&before[at..at + size]).unwrap();
}

#[test]
fn a_store_whose_index_is_out_of_step_with_its_rows_is_refused_by_name_and_set_aside() {
    let (_dir, path, queued) = store_with(2);
    let before = bytes(&path).unwrap();
    Connection::open(&path)
        .unwrap()
        .execute(
            "UPDATE queue SET verdict = 'dead', answered_at = '2026-01-01T00:00:00Z' WHERE id = ?1",
            [&queued[1].id],
        )
        .unwrap();
    Core::check_store(&path).unwrap();
    index_from(&path, &before, "queue_verdict_seq");
    // The witness: SQLite's quick check reads such a store as whole.
    let quick: String = Connection::open(&path)
        .unwrap()
        .query_row("PRAGMA quick_check", [], |row| row.get(0))
        .unwrap();
    assert_eq!(quick, "ok");

    let (named, unsent, said) = damaged(Core::check_store(&path).unwrap_err());
    assert_eq!(named, path.display().to_string());
    assert_eq!(unsent, Some(2), "{said}");
    assert!(said.contains("queue_verdict_seq"), "{said}");
    let done = set_aside(&path);
    assert_eq!((done.carried, done.unread, done.whole), (2, 0, true));
    Core::check_store(&path).unwrap();
}

#[test]
fn a_device_store_in_a_folder_named_like_a_folders_state_is_set_aside() {
    let dir = folder_in_temp();
    let state = dir.path().join(crate::folder::STATE_DIR);
    std::fs::create_dir(&state).unwrap();
    // The witness: the folder's store's name, in any case, is refused.
    for name in [
        store::FOLDER_STORE.to_string(),
        store::FOLDER_STORE.to_uppercase(),
    ] {
        let path = state.join(&name);
        drop(Core::open(&path, None).unwrap());
        damage_table(&path, "items");
        assert!(
            matches!(
                Core::set_aside_damaged(&path),
                Err(CoreError::Invalid(said)) if said.contains("folder's store")
            ),
            "{name}"
        );
        store::remove(&path).unwrap();
    }
    let path = state.join("device.sqlite");
    let core = Core::open(&path, None).unwrap();
    core.create_item(&note(None)).unwrap();
    drop(core);
    damage_table(&path, "items");
    assert_eq!(set_aside(&path).carried, 1);
}

#[cfg(unix)]
#[test]
fn a_device_store_in_a_listed_folders_state_by_another_name_is_set_aside() {
    let (registry, _own) = crate::folder::registry::tests::own_registry();
    let dir = folder_in_temp();
    let root = dir.path().join("folder");
    let state = root.join(crate::folder::STATE_DIR);
    std::fs::create_dir_all(&state).unwrap();
    registry
        .add(
            &root,
            &crate::directory::Directory::open(&root).unwrap(),
            "f1",
            None,
        )
        .unwrap();
    let link = dir.path().join("elsewhere");
    std::os::unix::fs::symlink(&state, &link).unwrap();
    // The witness: the folder's store's name there is refused.
    let folders = link.join(store::FOLDER_STORE);
    drop(Core::open(&folders, None).unwrap());
    damage_table(&folders, "items");
    assert!(matches!(
        Core::remove_store_losing_all(&folders),
        Err(CoreError::Invalid(said)) if said.contains("folder's store")
    ));
    let path = link.join("device.sqlite");
    let core = Core::open(&path, None).unwrap();
    core.create_item(&note(None)).unwrap();
    drop(core);
    damage_table(&path, "items");
    assert_eq!(set_aside(&path).carried, 1);
}

#[cfg(debug_assertions)]
#[test]
fn a_set_aside_stopped_after_the_new_store_took_the_path_answers_when_asked_again() {
    let (_dir, path, queued) = store_with(1);
    damage_table(&path, "items");
    {
        let _stopping = crate::fault::fail_on_this_thread("set-aside-stop:taken");
        assert!(Core::set_aside_damaged(&path).is_err());
    }
    assert!(!beside(&path, ".carrying").exists());
    let done = set_aside(&path);
    assert_eq!(
        (done.carried, done.unread, done.whole),
        (1, 0, true),
        "{done:?}"
    );
    assert!(
        done.set_aside.ends_with("core.sqlite.damaged-1"),
        "{done:?}"
    );
    let conn = Connection::open(&path).unwrap();
    for key in ["set_aside", "set_aside_to"] {
        assert_eq!(store::meta_get(&conn, key).unwrap(), None, "{key}");
    }
    drop(conn);
    assert_eq!(
        Core::open(&path, None).unwrap().queue().unwrap()[0].id,
        queued[0].id
    );
    assert!(matches!(
        Core::set_aside_damaged(&path),
        Err(CoreError::Invalid(said)) if said.contains("nothing to set aside")
    ));
}

const FETCHED: &str = "0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f0f";

fn store_with_bytes() -> (tempfile::TempDir, PathBuf, String) {
    let (dir, path, _) = store_with(0);
    let core = Core::open(&path, None).unwrap();
    let source = dir.path().join("offline.txt");
    std::fs::write(&source, b"offline upload bytes").unwrap();
    core.add_file(&source, &crate::Attachment::default(), &[])
        .unwrap();
    let hash = core
        .queue()
        .unwrap()
        .into_iter()
        .find_map(|q| q.blob)
        .unwrap();
    core.set_file_budget(crate::FileBudget::Bytes(0)).unwrap();
    drop(core);
    std::fs::write(
        blob::Cache::dir_beside(&path).join(FETCHED),
        b"fetched bytes",
    )
    .unwrap();
    (dir, path, hash)
}

fn cached(path: &Path, name: &str) -> bool {
    blob::Cache::dir_beside(path).join(name).exists()
}

#[test]
fn bytes_a_set_aside_could_not_read_every_write_for_stay_until_the_store_set_aside_goes() {
    // The witness: after a set-aside that read every write, a trim takes the bytes no carried write names.
    let (_dir, path, hash) = store_with_bytes();
    damage_table(&path, "items");
    assert!(set_aside(&path).whole);
    Core::open(&path, None).unwrap().trim_files().unwrap();
    assert!(!cached(&path, FETCHED));
    assert!(cached(&path, blob::hex_of(&hash).unwrap()));

    let (_dir, path, hash) = store_with_bytes();
    let hex = blob::hex_of(&hash).unwrap().to_string();
    damage_table(&path, "queue");
    let done = set_aside(&path);
    assert!(done.unread > 0 || !done.whole, "{done:?}");
    let core = Core::open(&path, None).unwrap();
    core.trim_files().unwrap();
    assert!(cached(&path, &hex));
    assert!(cached(&path, FETCHED));
    drop(core);

    let keeps = |path: &Path| {
        store::meta_keys(&Connection::open(path).unwrap(), "set_aside_keeps/")
            .unwrap()
            .len()
    };
    assert_eq!(keeps(&path), 2);
    damage_table(&path, "items");
    assert!(set_aside(&path).whole);
    Core::open(&path, None).unwrap().trim_files().unwrap();
    assert!(cached(&path, &hex));
    assert!(cached(&path, FETCHED));
    assert_eq!(keeps(&path), 2);

    store::remove(Path::new(&done.set_aside)).unwrap();
    Core::open(&path, None).unwrap().trim_files().unwrap();
    assert!(!cached(&path, &hex));
    assert!(!cached(&path, FETCHED));
    assert_eq!(keeps(&path), 0);
}

fn keeps(path: &Path) -> Vec<String> {
    store::meta_keys(&Connection::open(path).unwrap(), "set_aside_keeps/").unwrap()
}

fn damage_index(path: &Path, index: &str) {
    let conn = Connection::open(path).unwrap();
    let size: i64 = conn
        .query_row("PRAGMA page_size", [], |row| row.get(0))
        .unwrap();
    let root: i64 = conn
        .query_row(
            "SELECT rootpage FROM sqlite_master WHERE type = 'index' AND name = ?1",
            [index],
            |row| row.get(0),
        )
        .unwrap();
    drop(conn);
    overwrite(path, (root as u64 - 1) * size as u64, size as usize);
}

fn kept_then_meta_damaged() -> (tempfile::TempDir, PathBuf, String, SetAside) {
    let (dir, path, hash) = store_with_bytes();
    damage_table(&path, "queue");
    let first = set_aside(&path);
    assert!(first.unread > 0 || !first.whole, "{first:?}");
    assert_eq!(keeps(&path).len(), 2);
    damage_table(&path, "meta");
    (dir, path, hash, first)
}

fn trim_at_nothing(path: &Path) {
    let core = Core::open(path, None).unwrap();
    core.set_file_budget(crate::FileBudget::Bytes(0)).unwrap();
    core.trim_files().unwrap();
}

#[test]
fn an_earlier_set_asides_kept_bytes_survive_a_later_set_aside_that_cannot_read_meta() {
    let (_dir, path, hash, first) = kept_then_meta_damaged();
    let hex = blob::hex_of(&hash).unwrap().to_string();
    set_aside(&path);
    assert_eq!(keeps(&path).len(), 2);
    trim_at_nothing(&path);
    assert!(cached(&path, &hex));
    assert!(cached(&path, FETCHED));
    // The witness: once the earlier store set aside is gone, a trim takes them.
    store::remove(Path::new(&first.set_aside)).unwrap();
    trim_at_nothing(&path);
    assert!(!cached(&path, FETCHED));
    assert!(keeps(&path).is_empty());

    let (_dir, path, hash, first) = kept_then_meta_damaged();
    let hex = blob::hex_of(&hash).unwrap().to_string();
    damage_index(&path, "sqlite_autoindex_meta_1");
    let second = set_aside(&path);
    assert!(!second.whole, "{second:?}");
    trim_at_nothing(&path);
    assert!(cached(&path, &hex));
    assert!(cached(&path, FETCHED));
    store::remove(Path::new(&first.set_aside)).unwrap();
    trim_at_nothing(&path);
    assert!(cached(&path, FETCHED));
    store::remove(Path::new(&second.set_aside)).unwrap();
    trim_at_nothing(&path);
    assert!(!cached(&path, FETCHED));
    assert!(keeps(&path).is_empty());
}

#[test]
fn a_set_aside_of_a_store_from_before_last_activity_gives_each_read_its_last_change() {
    for (version, older) in [
        (20, store::testing::as_schema_20 as fn(&Path)),
        (19, store::testing::as_schema_19),
    ] {
        let (_dir, path, queued) = store_built_with(2);
        let at = "2026-01-01T00:00:00.000Z";
        Connection::open(&path)
            .unwrap()
            .execute(
                "UPDATE queue SET read = json_object('updated_at', ?2, 'properties', json_object())
                  WHERE id = ?1",
                [queued[0].id.as_str(), at],
            )
            .unwrap();
        older(&path);
        damage_table(&path, "items");
        let done = set_aside(&path);
        assert_eq!((done.carried, done.unread), (2, 0), "schema {version}");
        let core = Core::open(&path, None).unwrap();
        let conn = core.conn().unwrap();
        let read = |id: &str| -> (Option<String>, Option<String>) {
            conn.query_row(
                "SELECT json_extract(read, '$.last_activity_at'), made_for FROM queue WHERE id = ?1",
                [id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
        };
        let instance = Some(crate::scripted::INSTANCE.to_string());
        assert_eq!(
            read(&queued[0].id),
            (Some(at.to_string()), instance.clone()),
            "schema {version}"
        );
        assert_eq!(read(&queued[1].id), (None, instance), "schema {version}");
    }
}

const KEPT_ROWS: [&str; 2] = [
    "01890000-0000-7000-8000-000000000001",
    "01890000-0000-7000-8000-000000000002",
];

fn store_with_a_kept_row_write() -> (tempfile::TempDir, PathBuf) {
    let (dir, path, _) = store_with(0);
    let conn = Connection::open(&path).unwrap();
    let ops = KEPT_ROWS
        .map(|id| serde_json::json!({ "op": "put", "id": id, "values": { "a": 1 } }))
        .to_vec();
    conn.execute(
        "INSERT INTO queue (id, kind, item_id, row_table, idempotency_key, payload, queued_at, verdict, reason)
         VALUES ('rows', 'write_rows', 'n1', 'lines', 'k-rows', ?1, '2026-01-01T00:00:00Z', 'blocked', 'server_restored')",
        [serde_json::json!({ "operations": ops }).to_string()],
    )
    .unwrap();
    for id in KEPT_ROWS {
        conn.execute(
            "INSERT INTO row_bases (write_id, id, version, fingerprint) VALUES ('rows', ?1, 7, 'print')",
            [id],
        )
        .unwrap();
    }
    (dir, path)
}

fn kept_rows_sent(path: &Path) -> Option<String> {
    let core = Core::open(path, None).unwrap();
    let conn = core.conn().unwrap();
    let write = store::queued_write(&conn, "rows").unwrap().unwrap();
    match crate::kept_rows::prepare(&conn, &write).unwrap() {
        Some(crate::kept_rows::Prepared::Send(body)) => Some(body),
        _ => None,
    }
}

#[test]
fn a_kept_row_write_is_carried_with_the_rows_it_was_compared_with() {
    let (_dir, path) = store_with_a_kept_row_write();
    let before = kept_rows_sent(&path).unwrap();
    assert!(before.contains("\"version\":7") && before.contains("\"fingerprint\":\"print\""));
    damage_table(&path, "items");
    let done = set_aside(&path);
    assert_eq!((done.whole, done.record_unread, done.carried), (true, 0, 1));
    assert_eq!(
        verdict_of(&path, "rows").1.as_deref(),
        Some("server_restored")
    );
    assert_eq!(kept_rows_sent(&path), Some(before));
}

#[test]
fn a_kept_row_write_missing_the_row_of_any_operation_is_held() {
    let one = format!("DELETE FROM row_bases WHERE id = '{}'", KEPT_ROWS[1]);
    for (lost, sql, damaged) in [
        ("the table", "", "row_bases"),
        ("every base", "DELETE FROM row_bases", "items"),
        ("one base", one.as_str(), "items"),
    ] {
        let (_dir, path) = store_with_a_kept_row_write();
        Connection::open(&path).unwrap().execute_batch(sql).unwrap();
        damage_table(&path, damaged);
        let done = set_aside(&path);
        assert_eq!((done.whole, done.record_unread), (false, 1), "{lost}");
        assert_eq!(
            verdict_of(&path, "rows").1.as_deref(),
            Some("record_unread"),
            "{lost}"
        );
        // Released, only an operation whose base did not read goes without one.
        assert!(Core::open(&path, None).unwrap().release("rows").unwrap());
        let guarded: Option<Vec<bool>> = kept_rows_sent(&path).map(|body| {
            let body: serde_json::Value = serde_json::from_str(&body).unwrap();
            let ops = body["operations"].as_array().unwrap();
            ops.iter().map(|op| op["version"] == 7).collect()
        });
        assert_eq!(
            guarded,
            (lost == "one base").then(|| vec![true, false]),
            "{lost}"
        );
    }
}

fn store_with_a_kept_edit() -> (tempfile::TempDir, PathBuf, String) {
    let (dir, path, queued) = store_built_with(1);
    let id = queued[0].id.clone();
    let core = Core::open(&path, None).unwrap();
    let conn = core.conn().unwrap();
    conn.execute(
        "UPDATE queue SET kind = 'update_item', base_version = 1, verdict = 'blocked',
                reason = 'server_restored' WHERE id = ?1",
        [&id],
    )
    .unwrap();
    let item = queued[0].item_id.clone().unwrap();
    let held = store::items_by_ids(&conn, std::slice::from_ref(&item))
        .unwrap()
        .pop()
        .unwrap();
    store::restored::keep_recovery(&conn, &id, &item, Some(&held)).unwrap();
    drop(conn);
    drop(core);
    (dir, path, id)
}

#[test]
fn a_kept_edit_is_carried_with_its_record_and_held_where_that_does_not_read() {
    let (_dir, path, id) = store_with_a_kept_edit();
    let record = |path: &Path| {
        let core = Core::open(path, None).unwrap();
        let conn = core.conn().unwrap();
        store::restored::recovery(&conn, &id)
            .unwrap()
            .map(|kept| (kept.copy, kept.copy_id, kept.phase))
    };
    let before = record(&path);
    assert!(before.is_some());
    damage_table(&path, "items");
    let done = set_aside(&path);
    assert_eq!((done.whole, done.record_unread), (true, 0));
    assert_eq!(record(&path), before);
    assert_eq!(verdict_of(&path, &id).1.as_deref(), Some("server_restored"));

    let (_dir, path, id) = store_with_a_kept_edit();
    damage_table(&path, "recoveries");
    let done = set_aside(&path);
    assert_eq!((done.whole, done.record_unread), (false, 1));
    assert_eq!(verdict_of(&path, &id).1.as_deref(), Some("record_unread"));
}

#[test]
fn a_kept_edit_whose_record_does_not_parse_or_is_gone_is_held_without_it() {
    for sql in [
        "UPDATE recoveries SET copy = substr(copy, 1, 20)",
        "UPDATE recoveries SET copy = substr(copy, 1, 20) || CAST(zeroblob(9) AS TEXT) || substr(copy, 30)",
        "UPDATE recoveries SET copy = CAST(x'7BFF' AS TEXT)",
        "UPDATE recoveries SET next_base = '{\"version\":'",
        "DELETE FROM recoveries",
    ] {
        let (_dir, path, id) = store_with_a_kept_edit();
        Connection::open(&path).unwrap().execute_batch(sql).unwrap();
        damage_table(&path, "items");
        let done = set_aside(&path);
        assert_eq!((done.whole, done.record_unread), (false, 1), "{sql}");
        assert_eq!(
            verdict_of(&path, &id).1.as_deref(),
            Some("record_unread"),
            "{sql}"
        );
        let left: i64 = Connection::open(&path)
            .unwrap()
            .query_row("SELECT count(*) FROM recoveries", [], |row| row.get(0))
            .unwrap();
        assert_eq!(left, 0, "{sql}");
    }
}

#[test]
fn a_refused_conflicted_copy_that_never_had_a_record_keeps_its_reason() {
    let (_dir, path, queued) = store_built_with(1);
    Connection::open(&path)
        .unwrap()
        .execute(
            "UPDATE queue SET payload = json_set(payload, '$.conflicted_copy_of', 'n1'),
                    verdict = 'blocked', reason = 'server_restored'",
            [],
        )
        .unwrap();
    damage_table(&path, "items");
    let done = set_aside(&path);
    assert_eq!((done.whole, done.record_unread), (true, 0));
    assert_eq!(
        verdict_of(&path, &queued[0].id).1.as_deref(),
        Some("server_restored")
    );
}

#[test]
fn a_record_the_new_store_refuses_holds_only_its_own_write() {
    for sql in [
        "UPDATE recoveries SET phase = 'bogus'",
        "UPDATE recoveries SET phase = CAST(x'FF' AS TEXT)",
    ] {
        let (_dir, path, id) = store_with_a_kept_edit();
        let core = Core::open(&path, None).unwrap();
        for _ in 0..5 {
            core.create_item(&note(None)).unwrap();
        }
        drop(core);
        Connection::open(&path)
            .unwrap()
            .execute_batch(&format!("PRAGMA ignore_check_constraints = ON; {sql}"))
            .unwrap();
        damage_table(&path, "items");
        let done = set_aside(&path);
        assert_eq!(
            (done.whole, done.carried, done.record_unread),
            (false, 6, 1),
            "{sql}"
        );
        assert_eq!(verdict_of(&path, &id).1.as_deref(), Some("record_unread"));
    }
}

#[test]
fn a_write_whose_bytes_went_again_is_carried_as_one_whose_did() {
    let (_dir, path, queued) = store_with(1);
    let key = format!("bytes_sent_again/{}", queued[0].id);
    store::meta_set(&Connection::open(&path).unwrap(), &key, "true").unwrap();
    damage_table(&path, "items");
    assert!(set_aside(&path).whole);
    let held = store::meta_get(&Connection::open(&path).unwrap(), &key).unwrap();
    assert_eq!(held.as_deref(), Some("true"));
}

#[test]
fn an_extension_write_is_carried_with_the_revision_it_read() {
    let made = || {
        let (dir, path, queued) = store_with(1);
        let id = queued[0].id.clone();
        let conn = Connection::open(&path).unwrap();
        conn.execute(
            "UPDATE queue SET kind = 'write_extension', namespace = 'app' WHERE id = ?1",
            [&id],
        )
        .unwrap();
        store::record_read_revision(&conn, &id, "r1").unwrap();
        (dir, path, id)
    };
    let (_dir, path, id) = made();
    damage_table(&path, "items");
    let done = set_aside(&path);
    assert_eq!((done.whole, done.record_unread), (true, 0));
    assert_eq!(
        store::read_revision(&Connection::open(&path).unwrap(), &id)
            .unwrap()
            .as_deref(),
        Some("r1")
    );

    let (_dir, path, id) = made();
    damage_table(&path, "meta");
    assert_eq!(set_aside(&path).record_unread, 1);
    assert_eq!(verdict_of(&path, &id).1.as_deref(), Some("record_unread"));
}

#[test]
fn a_set_aside_of_an_older_store_reads_the_records_that_store_kept() {
    // The second is from before the records, which the store proves it kept none of.
    for as_schema in [store::testing::as_schema_33, store::testing::as_schema_18] {
        let (_dir, path, queued) = store_built_with(1);
        as_schema(&path);
        damage_table(&path, "items");
        let done = set_aside(&path);
        assert_eq!((done.whole, done.record_unread), (true, 0));
        assert_eq!(verdict_of(&path, &queued[0].id), (None, None));
    }

    // From before an item held its last activity.
    let (_dir, path, id) = store_with_a_kept_edit();
    Connection::open(&path)
        .unwrap()
        .execute(
            "UPDATE recoveries SET copy = json_remove(copy, '$.last_activity_at')",
            [],
        )
        .unwrap();
    store::testing::as_schema_20(&path);
    damage_table(&path, "items");
    assert!(set_aside(&path).whole);
    let core = Core::open(&path, None).unwrap();
    let kept = store::restored::recovery(&core.conn().unwrap(), &id)
        .unwrap()
        .unwrap();
    let copy = kept.copy.unwrap();
    assert_eq!(copy.last_activity_at, copy.updated_at);
}

#[test]
fn every_record_kept_by_write_is_carried_or_named_here() {
    const NOT_CARRIED: [(&str, &str); 4] = [
        (
            "answer_receipts",
            "of writes the server answered; without them a kept edit goes as a conflicted copy",
        ),
        ("row_receipts", "of writes the server answered"),
        ("rows_laid", "laid again from each carried write"),
        (
            "body_names",
            "read again from the bodies a hydration brings",
        ),
    ];
    let (_dir, path, _) = store_with(0);
    let conn = Connection::open(&path).unwrap();
    let mut query = conn
        .prepare(
            "SELECT t.name FROM pragma_table_list t, pragma_table_info(t.name) c
              WHERE t.schema = 'main' AND t.type = 'table' AND c.name = 'write_id'
              ORDER BY t.name",
        )
        .unwrap();
    let by_write: Vec<String> = query
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    let mut known: Vec<&str> = TABLES_BY_WRITE
        .iter()
        .map(|(table, ..)| *table)
        .chain(NOT_CARRIED.iter().map(|(table, _)| *table))
        .collect();
    known.sort_unstable();
    assert_eq!(by_write, known);
    for prefix in store::WRITE_STATE {
        assert!(
            BY_WRITE.iter().any(|(carried, _)| *carried == prefix),
            "{prefix}"
        );
    }
}
