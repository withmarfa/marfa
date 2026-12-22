use super::*;

#[test]
fn a_server_debug_shows_its_url_and_never_its_key() {
    let server = Server {
        url: "https://marfa.example".into(),
        key: "marfa_k1_debug_witness".into(),
    };
    let shown = format!("{server:?} {server:#?}");
    assert!(shown.contains("https://marfa.example"), "{shown}");
    assert!(!shown.contains("marfa_k1_debug_witness"), "{shown}");
}

fn holding_a_write(path: &Path) -> rusqlite::Connection {
    let other = rusqlite::Connection::open(path).unwrap();
    other
        .execute_batch("BEGIN IMMEDIATE; INSERT OR REPLACE INTO meta VALUES ('held', 'x');")
        .unwrap();
    other
}

#[test]
fn an_open_with_nothing_to_write_opens_while_another_connection_writes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    drop(Core::open(&path, None).unwrap());
    let other = holding_a_write(&path);

    let started = std::time::Instant::now();
    let writer = Core::open(&path, None).unwrap();
    assert_eq!(writer.handle(), Handle::Writer);
    let reader = Core::open(&path, None).unwrap();
    assert_eq!(reader.handle(), Handle::Reader);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(1),
        "the opens waited {:?} on a write they did not need",
        started.elapsed()
    );
    other.execute_batch("COMMIT").unwrap();
    drop((writer, reader));

    let watching = rusqlite::Connection::open(&path).unwrap();
    let before = store::data_version(&watching).unwrap();
    drop(Core::open(&path, None).unwrap());
    assert_eq!(
        store::data_version(&watching).unwrap(),
        before,
        "an open with nothing to change committed a write"
    );
}

#[test]
fn an_open_that_writes_waits_for_another_connections_write() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    let shipped = {
        let core = Core::open(&path, None).unwrap();
        let conn = core.conn().unwrap();
        let shipped = store::edge_type_rows(&conn).unwrap();
        conn.execute(
            "DELETE FROM edge_types WHERE id = (SELECT max(id) FROM edge_types)",
            [],
        )
        .unwrap();
        shipped
    };
    // The witness for the other test's unchanged data_version: an open that writes moves it.
    let watching = rusqlite::Connection::open(&path).unwrap();
    let before = store::data_version(&watching).unwrap();
    let other = holding_a_write(&path);
    let held = std::time::Duration::from_millis(300);
    let letting_go = std::thread::spawn(move || {
        std::thread::sleep(held);
        other.execute_batch("COMMIT").unwrap();
    });

    let started = std::time::Instant::now();
    let core = Core::open(&path, None).unwrap();
    assert!(
        started.elapsed() >= held,
        "the open wrote under another's write"
    );
    letting_go.join().unwrap();
    assert_ne!(
        store::data_version(&watching).unwrap(),
        before,
        "an open that changed the catalog committed nothing"
    );
    assert_eq!(
        store::edge_type_rows(&core.conn().unwrap()).unwrap(),
        shipped
    );
}

#[test]
fn the_writer_sweeps_old_half_written_copies_when_it_opens() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    let blobs = dir.path().join("core.sqlite.blobs");
    std::fs::create_dir_all(&blobs).unwrap();
    let old = blobs.join(".incoming-old");
    let young = blobs.join(".incoming-young");
    std::fs::write(&old, b"half").unwrap();
    std::fs::write(&young, b"half").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&old)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - 2 * INCOMING_GRACE)
        .unwrap();
    let _writer = Core::open(&path, None).unwrap();
    assert!(
        !old.exists(),
        "a half-written copy older than the grace survived the writer's open"
    );
    assert!(
        young.exists(),
        "a copy something may still be writing was taken"
    );
}

#[test]
fn an_origin_only_copy_opens_offline_but_refuses_to_send_to_another_origin() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    {
        let core = Core::open(&path, unreachable_server("http://one.test:8600/")).unwrap();
        let conn = core.conn().unwrap();
        store::meta_set(&conn, store::META_SERVER_ORIGIN, "http://one.test:8600").unwrap();
    }
    assert!(Core::open(&path, unreachable_server("HTTP://ONE.test:8600")).is_ok());
    assert!(Core::open(&path, None).is_ok());
    assert_eq!(
        Core::open(&path, unreachable_server("http://two.test:8600"))
            .unwrap()
            .http()
            .unwrap()
            .types()
            .err(),
        Some(CoreError::WrongServer {
            expected: "http://one.test:8600".into(),
            got: "http://two.test:8600".into()
        })
    );
}

#[test]
fn an_open_that_cannot_record_its_writer_origin_fails_and_queues_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    let earlier = "http://earlier.test:8600";
    let later = "http://later.test:8600";
    let kept = {
        let core = Core::open(&path, unreachable_server(earlier)).unwrap();
        let queued = core.create_item(&crate::stop_tests::note(None)).unwrap();
        let conn = core.conn().unwrap();
        assert_eq!(
            store::meta_get(&conn, store::META_WRITER_ORIGIN)
                .unwrap()
                .as_deref(),
            Some(earlier)
        );
        let origin: Option<String> = conn
            .query_row(
                "SELECT made_for_origin FROM queue WHERE id = ?1",
                [&queued.id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(origin.as_deref(), Some(earlier));
        queued.id
    };
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TRIGGER no_writer_origin_insert BEFORE INSERT ON meta
               WHEN NEW.key = 'writer_origin'
               BEGIN SELECT RAISE(ABORT, 'database or disk is full'); END;
             CREATE TRIGGER no_writer_origin_update BEFORE UPDATE ON meta
               WHEN NEW.key = 'writer_origin'
               BEGIN SELECT RAISE(ABORT, 'database or disk is full'); END;",
        )
        .unwrap();
    }
    let failed = Core::open(&path, unreachable_server(later));
    let Err(error) = failed else {
        panic!("an open that could not record its origin succeeded");
    };
    assert!(
        error.to_string().contains("database or disk is full"),
        "{error}"
    );
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        assert_eq!(
            store::meta_get(&conn, store::META_WRITER_ORIGIN)
                .unwrap()
                .as_deref(),
            Some(earlier),
            "a failed stamp forgot the origin the store recorded"
        );
        let ids: Vec<String> = conn
            .prepare("SELECT id FROM queue ORDER BY queued_seq")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(ids, vec![kept.clone()], "the failed open accepted a write");
        conn.execute_batch(
            "DROP TRIGGER no_writer_origin_insert;
             DROP TRIGGER no_writer_origin_update;",
        )
        .unwrap();
    }
    let core = Core::open(&path, unreachable_server(later)).unwrap();
    let queued = core.create_item(&crate::stop_tests::note(None)).unwrap();
    let conn = core.conn().unwrap();
    assert_eq!(
        store::meta_get(&conn, store::META_WRITER_ORIGIN)
            .unwrap()
            .as_deref(),
        Some(later)
    );
    let origin: Option<String> = conn
        .query_row(
            "SELECT made_for_origin FROM queue WHERE id = ?1",
            [&queued.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(origin.as_deref(), Some(later));
    let earlier_origin: Option<String> = conn
        .query_row(
            "SELECT made_for_origin FROM queue WHERE id = ?1",
            [&kept],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(earlier_origin.as_deref(), Some(earlier));
}

#[test]
fn a_log_grows_until_the_last_that_asked_for_it_ends_and_a_reader_delays_only_its_emptying() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("core.sqlite");
    let core = Core::open(&path, None).unwrap();
    let length = || {
        std::fs::metadata(temp.path().join("core.sqlite-wal"))
            .unwrap()
            .len()
    };
    let write = || {
        for n in 0..1500 {
            core.conn()
                .unwrap()
                .execute(
                    "INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)",
                    [format!("filler/{n}"), "x".repeat(4000)],
                )
                .unwrap();
        }
    };
    let outer = core.long_log().unwrap();
    drop(core.long_log().unwrap());
    write();
    let grown = length();
    assert!(grown > 6_000_000, "{grown}");

    let reader = rusqlite::Connection::open(&path).unwrap();
    reader
        .execute_batch("BEGIN; SELECT count(*) FROM meta;")
        .unwrap();
    write();
    drop(outer);
    assert!(length() > grown, "the reader held the log");

    reader.execute_batch("COMMIT").unwrap();
    drop(core.long_log().unwrap());
    assert_eq!(length(), 0);
    write();
    assert!(length() < grown, "the default interval is back");
}
