use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::time::Duration;

use marfa_rules::server_log::{
    DatabaseUpgrade, RefusedUpgrade, UpgradeRefusal, UpgradeStanding, UpgradeStep, last_upgrade,
    refused_upgrade, upgrade_standing, upgraded, upgrading,
};
use rusqlite::{Connection, Transaction, ffi};
use tempfile::TempDir;

use super::migrate::{MIGRATIONS, Migration};
use super::{After, Db, Lock, Options, Write};
use crate::app::clock::{self, Clock};
use crate::app::faults::Faults;
use crate::app::items::bulk::each;
use crate::app::provenance;
use crate::app::refusal::{Code, Refusal, Result};
use crate::failure::Failure;
use crate::settings::DatabasePath;
use crate::settings::sealed::Sealer;

const BASE: Migration = Migration {
    version: 1,
    sql: "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL) STRICT;
          CREATE TABLE child (
              parent INTEGER REFERENCES notes (id) DEFERRABLE INITIALLY DEFERRED
          ) STRICT;",
    done: None,
    fill: None,
    vacuum: false,
};
const ONE: &[Migration] = &[BASE];
const TWO: &[Migration] = &[
    BASE,
    Migration {
        version: 2,
        sql: "ALTER TABLE notes ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;",
        done: None,
        fill: None,
        vacuum: false,
    },
];
const THREE: &[Migration] = &[
    BASE,
    Migration {
        version: 2,
        sql: "ALTER TABLE notes ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;",
        done: None,
        fill: None,
        vacuum: false,
    },
    Migration {
        version: 3,
        sql: "CREATE INDEX notes_pinned ON notes (pinned);",
        done: None,
        fill: None,
        vacuum: false,
    },
];
const SETTINGS_BASE: Migration = Migration {
    version: 1,
    sql: "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL) STRICT;
          CREATE TABLE settings (key TEXT PRIMARY KEY, value TEXT NOT NULL) STRICT, WITHOUT ROWID;",
    done: None,
    fill: None,
    vacuum: false,
};
const SETTINGS_ONE: &[Migration] = &[SETTINGS_BASE];
const SETTINGS_TWO: &[Migration] = &[
    SETTINGS_BASE,
    Migration {
        version: 2,
        sql: "ALTER TABLE notes ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;",
        done: None,
        fill: None,
        vacuum: false,
    },
];
const INSTANCE_BASE: Migration = Migration {
    version: 1,
    sql: "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL) STRICT;
          CREATE TABLE instance (key TEXT PRIMARY KEY, value TEXT NOT NULL) STRICT, WITHOUT ROWID;",
    done: None,
    fill: None,
    vacuum: false,
};
const INSTANCE_ONE: &[Migration] = &[INSTANCE_BASE];
const PINNED: &str = "ALTER TABLE notes ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0;";
const VACUUMED_TWO: &[Migration] = &[
    INSTANCE_BASE,
    Migration {
        version: 2,
        sql: PINNED,
        done: None,
        fill: None,
        vacuum: true,
    },
];
const INDEXED: &[Migration] = &[Migration {
    version: 1,
    sql: "CREATE TABLE IF NOT EXISTS notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL) STRICT;
          CREATE INDEX IF NOT EXISTS notes_body ON notes (body);
          CREATE TABLE IF NOT EXISTS child (id INTEGER PRIMARY KEY) STRICT;",
    done: None,
    fill: None,
    vacuum: false,
}];

const WRITE: Write = Write::caller("key.create");

struct Folder {
    _dir: TempDir,
    file: PathBuf,
}

fn folder() -> Folder {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("marfa.db");
    Folder { _dir: dir, file }
}

fn options(file: &Path, migrations: &'static [Migration]) -> Options {
    Options {
        path: DatabasePath::File(file.to_path_buf()),
        write_wait: Duration::from_millis(200),
        readers: 2,
        migrations,
        reserve: 0,
        upgrade_marks: None,
        upgrade_report: Duration::from_secs(10),
        sealer: Arc::new(Sealer::for_tests()),
    }
}

fn db_open(options: &Options, faults: Arc<Faults>) -> std::result::Result<Db, Failure> {
    Db::open(options, Lock::take(&options.path)?, faults)
}

fn open(file: &Path) -> Db {
    open_with(file, Arc::new(Faults::default()))
}

fn open_with(file: &Path, faults: Arc<Faults>) -> Db {
    db_open(&options(file, ONE), faults)
        .map_err(|f| f.message)
        .unwrap()
}

// For a test that holds the writer on purpose and expects the writes queued behind it to run
// once it lets go: their wait must outlast the commit after the release, however slow the disk.
const PATIENCE: Duration = Duration::from_secs(10);

fn open_patiently(file: &Path, faults: Arc<Faults>) -> Db {
    open_waiting(file, faults, PATIENCE)
}

fn open_waiting(file: &Path, faults: Arc<Faults>, write_wait: Duration) -> Db {
    let waiting = Options {
        write_wait,
        ..options(file, ONE)
    };
    db_open(&waiting, faults).map_err(|f| f.message).unwrap()
}

// Shorter than the time the beating and held tests watch a queued write, so that only the beat
// or the hold keeps it waiting, and long enough for a loaded machine to keep beating within it.
const UNDER_THE_WATCH: Duration = Duration::from_secs(1);

fn refused(file: &Path, migrations: &'static [Migration]) -> Failure {
    match db_open(&options(file, migrations), Arc::default()) {
        Ok(_) => panic!("the start was not refused"),
        Err(failure) => failure,
    }
}

fn add(tx: &Transaction<'_>, id: i64) -> Result<()> {
    tx.execute("INSERT INTO notes (id, body) VALUES (?1, 'note')", [id])?;
    Ok(())
}

async fn ids(db: &Db) -> Vec<i64> {
    db.read(|tx| {
        let mut rows = tx.prepare("SELECT id FROM notes ORDER BY id")?;
        let found = rows.query_map([], |row| row.get(0))?;
        Ok(found.collect::<rusqlite::Result<Vec<i64>>>()?)
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn a_panic_in_a_write_rolls_back_and_the_writer_goes_on() {
    let place = folder();
    let db = open(&place.file);
    let answer: Result<()> = db
        .write(WRITE, |tx| {
            add(tx, 1)?;
            panic!("inside the job");
        })
        .await;
    assert_eq!(answer.unwrap_err().code, Code::InternalError);
    db.write(WRITE, |tx| add(tx, 2)).await.unwrap();
    assert_eq!(ids(&db).await, [2]);
}

#[tokio::test]
async fn an_error_after_a_partial_write_rolls_back() {
    let place = folder();
    let db = open(&place.file);
    let answer = db
        .write(WRITE, |tx| {
            add(tx, 1)?;
            add(tx, 2)?;
            Err::<(), _>(Refusal::validation("no"))
        })
        .await;
    assert_eq!(answer.unwrap_err().code, Code::ValidationError);
    assert!(ids(&db).await.is_empty());
}

#[tokio::test]
async fn a_commit_that_fails_keeps_nothing_and_leaves_no_transaction_open() {
    let place = folder();
    let db = open(&place.file);
    let answer = db
        .write(WRITE, |tx| {
            add(tx, 1)?;
            tx.execute("INSERT INTO child (parent) VALUES (99)", [])?;
            Ok(())
        })
        .await;
    assert!(answer.is_err());
    assert!(ids(&db).await.is_empty());
    db.write(WRITE, |tx| add(tx, 2)).await.unwrap();
    assert_eq!(ids(&db).await, [2]);
}

#[tokio::test]
async fn a_failed_commit_on_a_full_volume_says_its_outcome_is_unknown() {
    let place = folder();
    let faults = Arc::new(Faults::default());
    let db = open_with(&place.file, faults.clone());
    faults.set("fail:commit-full", None).unwrap();
    let refusal = db.write(WRITE, |tx| add(tx, 1)).await.unwrap_err();
    assert_eq!(refusal.code, Code::InsufficientStorage);
    assert_eq!(refusal.details.unwrap()["write_outcome"], "unknown");
    assert!(refusal.message.contains("may or may not have been saved"));
    assert!(ids(&db).await.is_empty());
}

#[tokio::test]
async fn a_volume_full_before_the_commit_is_refused_as_not_written() {
    let place = folder();
    let db = open(&place.file);
    let refusal = db
        .write(WRITE, |tx| {
            let pages: i64 = tx.query_row("PRAGMA page_count", [], |row| row.get(0))?;
            tx.query_row(&format!("PRAGMA max_page_count = {pages}"), [], |_| Ok(()))?;
            let body = "x".repeat(65_536);
            tx.execute("INSERT INTO notes (id, body) VALUES (1, ?1)", [body])?;
            Ok(())
        })
        .await
        .unwrap_err();
    assert_eq!(refusal.code, Code::InsufficientStorage);
    assert!(!refusal.commit_failed);
    assert!(refusal.details.is_none());
    assert!(ids(&db).await.is_empty());
}

#[tokio::test]
async fn a_stop_runs_what_is_queued_before_it() {
    let place = folder();
    let db = Arc::new(open_patiently(&place.file, Arc::default()));
    let (release, released) = mpsc::channel::<()>();
    let (started, running) = tokio::sync::oneshot::channel();
    let first = {
        let db = db.clone();
        tokio::spawn(async move {
            db.write(WRITE, move |tx| {
                let _ = started.send(());
                let _ = released.recv();
                add(tx, 1)
            })
            .await
        })
    };
    running.await.unwrap();
    let queued = {
        let db = db.clone();
        tokio::spawn(async move { db.write(WRITE, |tx| add(tx, 2)).await })
    };
    tokio::task::yield_now().await;
    let closing = {
        let db = db.clone();
        tokio::spawn(async move { db.close().await })
    };
    tokio::time::sleep(Duration::from_millis(20)).await;
    release.send(()).unwrap();
    first.await.unwrap().unwrap();
    queued.await.unwrap().unwrap();
    closing.await.unwrap();

    let conn = Connection::open(&place.file).unwrap();
    let kept: i64 = conn
        .query_row("SELECT count(*) FROM notes", [], |row| row.get(0))
        .unwrap();
    assert_eq!(kept, 2);
    assert_eq!(
        std::fs::metadata(wal(&place.file)).map_or(0, |m| m.len()),
        0
    );
}

fn wal(file: &Path) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push("-wal");
    PathBuf::from(name)
}

#[tokio::test]
async fn a_write_withdrawn_from_the_queue_never_runs() {
    let place = folder();
    let db = Arc::new(open(&place.file));
    let (release, released) = mpsc::channel::<()>();
    let (started, running) = tokio::sync::oneshot::channel();
    let first = {
        let db = db.clone();
        tokio::spawn(async move {
            db.write(WRITE, move |tx| {
                let _ = started.send(());
                let _ = released.recv();
                add(tx, 1)
            })
            .await
        })
    };
    running.await.unwrap();
    let ran = Arc::new(AtomicBool::new(false));
    let seen = ran.clone();
    let refusal = db
        .write(WRITE, move |tx| {
            seen.store(true, Ordering::SeqCst);
            add(tx, 2)
        })
        .await
        .unwrap_err();
    assert_eq!(refusal.code, Code::WriteContention);
    release.send(()).unwrap();
    first.await.unwrap().unwrap();
    db.write(WRITE, |tx| add(tx, 3)).await.unwrap();
    assert!(!ran.load(Ordering::SeqCst));
    assert_eq!(ids(&db).await, [1, 3]);
}

// Holds the writer while `request` queues a write of `action`, drops `request`, and returns once that write has ended.
pub(crate) async fn dropped_while_queued(db: &Db, action: &str, request: impl Future) {
    let (release, released) = mpsc::channel::<()>();
    let (started, running) = tokio::sync::oneshot::channel();
    let busy = db.write(Write::own(), move |_| {
        let _ = started.send(());
        let _ = released.recv();
        Ok(())
    });
    let leaving = async {
        running.await.unwrap();
        let mut request = Box::pin(request);
        std::future::poll_fn(|context| {
            assert!(request.as_mut().poll(context).is_pending());
            if db.faults().queued_writes().contains(&Some(action)) {
                return Poll::Ready(());
            }
            context.waker().wake_by_ref();
            Poll::Pending
        })
        .await;
        drop(request);
        release.send(()).unwrap();
    };
    let (held, ()) = tokio::join!(busy, leaving);
    held.unwrap();
    db.write(Write::own(), |_| Ok(())).await.unwrap();
}

#[tokio::test]
async fn what_follows_a_write_runs_before_its_answer_and_is_told_how_it_ended() {
    let place = folder();
    let faults = Arc::new(Faults::default());
    let db = Arc::new(open_patiently(&place.file, faults.clone()));
    let told = Arc::new(Mutex::new(Vec::new()));
    let telling = |ending: fn(&Transaction<'_>) -> Result<()>| {
        let told = told.clone();
        move |tx: &Transaction<'_>, after: &After| {
            after.then(move |committed| told.lock().unwrap().push(committed));
            ending(tx)
        }
    };
    let ended = || std::mem::take(&mut *told.lock().unwrap());

    db.write_then(WRITE, telling(|tx| add(tx, 1)))
        .await
        .unwrap();
    assert_eq!(ended(), [true]);

    let refuse = telling(|_| Err(Refusal::validation("no")));
    db.write_then(WRITE, refuse).await.unwrap_err();
    assert_eq!(ended(), [false]);

    let panicking = telling(|_| panic!("a bug"));
    db.write_then(WRITE, panicking).await.unwrap_err();
    assert_eq!(ended(), [false]);

    let after = |tx: &Transaction<'_>, after: &After| {
        after.then(|_| panic!("a bug"));
        add(tx, 4)
    };
    db.write_then(WRITE, after).await.unwrap();

    faults.set("fail:commit", None).unwrap();
    let failing = telling(|tx| add(tx, 2));
    db.write_then(WRITE, failing).await.unwrap_err();
    assert_eq!(ended(), [false]);
    faults.clear(Some("fail:commit"));

    let left = db.write_then(WRITE, telling(|tx| add(tx, 3)));
    dropped_while_queued(&db, "key.create", left).await;
    assert_eq!(ended(), [true]);
    assert_eq!(ids(&db).await, [1, 3, 4]);
}

#[tokio::test]
async fn a_write_is_listed_as_queued_from_its_admission_until_it_starts() {
    let place = folder();
    let faults = Arc::new(Faults::default());
    let db = Arc::new(open_patiently(&place.file, faults.clone()));
    let (release, released) = mpsc::channel::<()>();
    let (started, running) = tokio::sync::oneshot::channel();
    let busy = {
        let db = db.clone();
        tokio::spawn(async move {
            db.write(WRITE, move |tx| {
                let _ = started.send(());
                let _ = released.recv();
                add(tx, 1)
            })
            .await
        })
    };
    running.await.unwrap();
    assert!(faults.queued_writes().is_empty());
    let named = {
        let db = db.clone();
        tokio::spawn(async move { db.write(WRITE, |tx| add(tx, 2)).await })
    };
    while faults.queued_writes().is_empty() {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    let own = {
        let db = db.clone();
        tokio::spawn(async move { db.write(Write::own(), |tx| add(tx, 3)).await })
    };
    while faults.queued_writes().len() < 2 {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    let holding = db
        .hold_writes(Refusal::new(Code::WriteContention, "held"))
        .unwrap();
    db.write(WRITE, |tx| add(tx, 4)).await.unwrap_err();
    assert_eq!(faults.queued_writes(), [Some("key.create"), None]);
    release.send(()).unwrap();
    busy.await.unwrap().unwrap();
    named.await.unwrap().unwrap();
    own.await.unwrap().unwrap();
    drop(holding);
    assert!(faults.queued_writes().is_empty());
    assert_eq!(ids(&db).await, [1, 2, 3]);
}

#[tokio::test]
async fn a_hold_refuses_a_callers_write_at_once_and_queues_its_own_and_background_writes() {
    let place = folder();
    let db = Arc::new(open_patiently(&place.file, Arc::default()));
    let (release, released) = mpsc::channel::<()>();
    let (started, running) = tokio::sync::oneshot::channel();
    let busy = {
        let db = db.clone();
        tokio::spawn(async move {
            db.write(WRITE, move |tx| {
                let _ = started.send(());
                let _ = released.recv();
                add(tx, 1)
            })
            .await
        })
    };
    running.await.unwrap();
    let holding = db
        .hold_writes(Refusal::new(Code::WriteContention, "held"))
        .unwrap();
    let own = {
        let db = db.clone();
        tokio::spawn(
            holding
                .permit()
                .run(async move { db.write(WRITE, |tx| add(tx, 3)).await }),
        )
    };
    let ran = Arc::new(AtomicBool::new(false));
    let seen = ran.clone();
    let asked = std::time::Instant::now();
    let refusal = db
        .write(WRITE, move |tx| {
            seen.store(true, Ordering::SeqCst);
            add(tx, 2)
        })
        .await
        .unwrap_err();
    assert!(asked.elapsed() < PATIENCE / 2);
    assert_eq!(refusal.message, "held");
    assert!(refusal.details.is_none());
    assert!(db.writes_held().is_some());
    let background = {
        let db = db.clone();
        tokio::spawn(async move { db.write(Write::own(), |tx| add(tx, 4)).await })
    };
    tokio::task::yield_now().await;
    release.send(()).unwrap();
    busy.await.unwrap().unwrap();
    own.await.unwrap().unwrap();
    background.await.unwrap().unwrap();
    drop(holding);
    assert!(db.writes_held().is_none());
    db.write(WRITE, |tx| add(tx, 5)).await.unwrap();
    assert!(!ran.load(Ordering::SeqCst));
    assert_eq!(ids(&db).await, [1, 3, 4, 5]);
}

#[tokio::test]
async fn a_hold_refuses_bookkeeping_a_request_starts_on_another_task_and_queues_the_servers() {
    let place = folder();
    let db = Arc::new(open(&place.file));
    let _holding = db
        .hold_writes(Refusal::new(Code::WriteContention, "held"))
        .unwrap();
    let request = provenance::within(provenance::Origin::default(), async {
        let spawned = {
            let db = db.clone();
            tokio::spawn(provenance::carried(async move {
                db.write(Write::own(), |tx| add(tx, 1)).await
            }))
        };
        let blocking = {
            let db = db.clone();
            let handle = tokio::runtime::Handle::current();
            tokio::task::spawn_blocking(provenance::carried_blocking(move || {
                handle.block_on(db.write(Write::own(), |tx| add(tx, 2)))
            }))
        };
        let servers = {
            let db = db.clone();
            tokio::spawn(async move { db.write(Write::own(), |tx| add(tx, 3)).await })
        };
        (spawned.await, blocking.await, servers.await)
    });
    let (spawned, blocking, servers) = request.await;
    assert_eq!(spawned.unwrap().unwrap_err().message, "held");
    assert_eq!(blocking.unwrap().unwrap_err().message, "held");
    servers.unwrap().unwrap();
    assert_eq!(ids(&db).await, [3]);
}

#[tokio::test]
async fn a_slow_write_does_not_block_a_read() {
    let place = folder();
    let db = Arc::new(open(&place.file));
    db.write(WRITE, |tx| add(tx, 1)).await.unwrap();
    let (release, released) = mpsc::channel::<()>();
    let (started, running) = tokio::sync::oneshot::channel();
    let slow = {
        let db = db.clone();
        tokio::spawn(async move {
            db.write(WRITE, move |tx| {
                add(tx, 2)?;
                let _ = started.send(());
                let _ = released.recv();
                Ok(())
            })
            .await
        })
    };
    running.await.unwrap();
    let read = tokio::time::timeout(Duration::from_secs(2), ids(&db)).await;
    release.send(()).unwrap();
    assert_eq!(read.unwrap(), [1]);
    slow.await.unwrap().unwrap();
}

/// The runtime here has one worker, which must stay free to send the answer
/// the read waits for.
#[tokio::test(flavor = "current_thread")]
async fn a_read_does_not_hold_an_async_worker() {
    let place = folder();
    let db = Arc::new(open(&place.file));
    let (tell, told) = mpsc::channel::<()>();
    let reading = {
        let db = db.clone();
        tokio::spawn(async move {
            db.read(move |_| Ok(told.recv_timeout(Duration::from_secs(2)).is_ok()))
                .await
        })
    };
    tokio::task::yield_now().await;
    tell.send(()).unwrap();
    assert!(reading.await.unwrap().unwrap());
}

#[tokio::test]
async fn a_read_is_one_snapshot_while_a_write_commits() {
    let place = folder();
    let db = Arc::new(open(&place.file));
    db.write(WRITE, |tx| add(tx, 1)).await.unwrap();
    let (tell, told) = mpsc::channel::<()>();
    let (started, reading) = tokio::sync::oneshot::channel();
    let read = {
        let db = db.clone();
        tokio::spawn(async move {
            db.read(move |tx| {
                let count = |tx: &Transaction<'_>| -> rusqlite::Result<i64> {
                    tx.query_row("SELECT count(*) FROM notes", [], |row| row.get(0))
                };
                let before = count(tx)?;
                let _ = started.send(());
                let _ = told.recv();
                Ok((before, count(tx)?))
            })
            .await
        })
    };
    reading.await.unwrap();
    db.write(WRITE, |tx| add(tx, 2)).await.unwrap();
    tell.send(()).unwrap();
    assert_eq!(read.await.unwrap().unwrap(), (1, 1));
}

#[tokio::test]
async fn a_read_of_a_database_in_memory_is_one_snapshot_too() {
    let mut memory = options(Path::new("unused"), ONE);
    memory.path = DatabasePath::Memory;
    let db = Arc::new(
        db_open(&memory, Arc::default())
            .map_err(|f| f.message)
            .unwrap(),
    );
    db.write(WRITE, |tx| add(tx, 1)).await.unwrap();
    let (tell, told) = mpsc::channel::<()>();
    let (started, reading) = tokio::sync::oneshot::channel();
    let read = {
        let db = db.clone();
        tokio::spawn(async move {
            db.read(move |tx| {
                let count = |tx: &Transaction<'_>| -> rusqlite::Result<i64> {
                    tx.query_row("SELECT count(*) FROM notes", [], |row| row.get(0))
                };
                let before = count(tx)?;
                let _ = started.send(());
                let _ = told.recv();
                Ok((before, count(tx)?))
            })
            .await
        })
    };
    reading.await.unwrap();
    let held_back = db.write(WRITE, |tx| add(tx, 2)).await;
    tell.send(()).unwrap();
    assert_eq!(read.await.unwrap().unwrap(), (1, 1));
    assert_eq!(held_back.unwrap_err().code, Code::WriteContention);
    db.write(WRITE, |tx| add(tx, 2)).await.unwrap();
    assert_eq!(ids(&db).await, [1, 2]);
}

#[tokio::test]
async fn a_path_outside_ascii_opens_as_the_same_file_again() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("caf\u{e9} 100%.db");
    let db = open(&file);
    db.write(WRITE, |tx| add(tx, 1)).await.unwrap();
    db.close().await;

    let again = open(&file);
    assert_eq!(ids(&again).await, [1]);
    again.close().await;
    assert_eq!(
        names_beside(&file),
        ["caf\u{e9} 100%.db", "caf\u{e9} 100%.db.server-lock"],
        "a second file was made beside the first"
    );
}

fn copy_of(file: &Path) -> PathBuf {
    let mut name = file.as_os_str().to_owned();
    name.push(super::open::BEFORE_UPGRADE);
    PathBuf::from(name)
}

fn version_of(file: &Path) -> u32 {
    Connection::open(file)
        .unwrap()
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap()
}

fn names_beside(file: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(file.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn opened(file: &Path, migrations: &'static [Migration], faults: Arc<Faults>) -> Db {
    db_open(&options(file, migrations), faults)
        .map_err(|f| f.message)
        .unwrap()
}

#[tokio::test]
async fn an_older_database_holding_rows_is_copied_beside_it_then_upgraded() {
    let place = folder();
    let db = open(&place.file);
    db.write(WRITE, |tx| add(tx, 1)).await.unwrap();
    db.close().await;

    let db = opened(&place.file, TWO, Arc::default());
    assert_eq!(ids(&db).await, [1]);
    let pinned: i64 = db
        .read(|tx| {
            Ok(
                tx.query_row("SELECT pinned FROM notes WHERE id = 1", [], |row| {
                    row.get(0)
                })?,
            )
        })
        .await
        .unwrap();
    assert_eq!(pinned, 0);
    db.close().await;
    assert_eq!(version_of(&place.file), 2);

    let copy = copy_of(&place.file);
    assert_eq!(version_of(&copy), 1);
    let kept: Vec<String> = Connection::open(&copy)
        .unwrap()
        .prepare("SELECT name FROM pragma_table_info('notes')")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(kept, ["id", "body"]);
}

fn logged_while_opening(file: &Path, migrations: &'static [Migration]) -> (Db, String) {
    crate::log::captured(|| opened(file, migrations, Arc::default()))
}

fn upgrade_lines(log: &str) -> Vec<serde_json::Value> {
    log.lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|line| line["message"] == upgraded::MESSAGE)
        .collect()
}

#[tokio::test]
async fn an_upgrade_logs_one_line_naming_its_versions_and_its_copy() {
    let place = folder();
    let db = open(&place.file);
    db.write(WRITE, |tx| add(tx, 1)).await.unwrap();
    db.close().await;

    let (db, log) = logged_while_opening(&place.file, TWO);
    db.close().await;
    let lines = upgrade_lines(&log);
    assert_eq!(lines.len(), 1, "{log}");
    assert_eq!(
        last_upgrade(&log, None),
        Some(DatabaseUpgrade {
            from: 1,
            to: 2,
            copy: Some(copy_of(&place.file).to_string_lossy().into_owned()),
        })
    );
    assert!(copy_of(&place.file).exists());
    assert_eq!(
        last_upgrade(&log, Some(env!("CARGO_PKG_VERSION"))).map(|up| up.to),
        Some(2),
        "the line names the release that wrote it: {log}"
    );

    let (db, log) = logged_while_opening(&place.file, TWO);
    db.close().await;
    assert!(upgrade_lines(&log).is_empty(), "{log}");
}

#[tokio::test]
async fn an_upgrade_of_a_database_with_no_rows_logs_its_versions_and_no_copy() {
    let place = folder();
    open(&place.file).close().await;

    let (db, log) = logged_while_opening(&place.file, TWO);
    db.close().await;
    let lines = upgrade_lines(&log);
    assert_eq!(lines.len(), 1, "{log}");
    assert!(lines[0].get(upgraded::COPY).is_none(), "{log}");
    assert_eq!(
        last_upgrade(&log, None),
        Some(DatabaseUpgrade {
            from: 1,
            to: 2,
            copy: None
        })
    );
}

const REPORT_EVERY: Duration = Duration::from_millis(5);

fn logged_while_reporting(file: &Path, migrations: &'static [Migration]) -> (Db, String) {
    let options = Options {
        upgrade_report: REPORT_EVERY,
        ..options(file, migrations)
    };
    crate::log::captured(|| {
        db_open(&options, Arc::default())
            .map_err(|failure| failure.message)
            .unwrap()
    })
}

fn step_lines(log: &str, step: UpgradeStep) -> Vec<serde_json::Value> {
    log.lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|line| line["message"] == step.message())
        .collect()
}

fn rising(lines: &[serde_json::Value], field: &str) -> bool {
    lines
        .windows(2)
        .all(|pair| pair[0][field].as_u64().unwrap() <= pair[1][field].as_u64().unwrap())
}

fn hold_megabytes(file: &Path, megabytes: u32) {
    Connection::open(file)
        .unwrap()
        .execute(
            "WITH RECURSIVE n (i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?1)
             INSERT INTO notes (body) SELECT hex(randomblob(500)) FROM n",
            [megabytes * 1000],
        )
        .unwrap();
}

#[tokio::test]
async fn an_upgrade_logs_its_copy_before_it_starts_and_how_far_it_is_until_it_ends() {
    let place = folder();
    opened(&place.file, INSTANCE_ONE, Arc::default())
        .close()
        .await;
    hold_megabytes(&place.file, 60);

    let (db, log) = logged_while_reporting(&place.file, VACUUMED_TWO);
    db.close().await;
    let first: serde_json::Value = serde_json::from_str(log.lines().next().unwrap()).unwrap();
    assert_eq!(first["message"], UpgradeStep::Copy.message(), "{log}");
    assert_eq!(
        first[upgrading::COPY],
        copy_of(&place.file).to_string_lossy().as_ref()
    );
    assert_eq!(first[upgrading::WRITTEN], 0, "logged before it is written");

    let copying = step_lines(&log, UpgradeStep::Copy);
    let bytes = copying[0][upgrading::BYTES].as_u64().unwrap();
    assert!(bytes > 60_000_000, "{log}");
    assert!(copying.len() > 2, "{log}");
    assert!(rising(&copying, upgrading::ELAPSED), "{log}");
    assert!(rising(&copying, upgrading::WRITTEN), "{log}");
    assert!(
        copying
            .iter()
            .all(|line| line[upgrading::BEGAN] == first[upgrading::BEGAN]),
        "{log}"
    );
    let written = copying.last().unwrap()[upgrading::WRITTEN]
        .as_u64()
        .unwrap();
    assert!(written > 0 && written <= bytes, "{log}");

    assert!(!step_lines(&log, UpgradeStep::Migrate).is_empty(), "{log}");
    let vacuuming = step_lines(&log, UpgradeStep::Vacuum);
    assert!(vacuuming.len() > 2, "{log}");
    assert_eq!(upgrade_standing(&log), Some(UpgradeStanding::Done), "{log}");

    let (db, log) = logged_while_reporting(&place.file, VACUUMED_TWO);
    db.close().await;
    assert_eq!(log, "", "a start with nothing to upgrade says nothing");
}

const WORK_FOR: Duration = Duration::from_millis(400);

fn fill_working(conn: &Connection, _: &Sealer) -> rusqlite::Result<()> {
    let began = std::time::Instant::now();
    while began.elapsed() < WORK_FOR {
        conn.execute("UPDATE notes SET body = body || 'x'", [])?;
    }
    Ok(())
}

fn fill_hanging(_: &Connection, _: &Sealer) -> rusqlite::Result<()> {
    std::thread::sleep(WORK_FOR);
    Ok(())
}

const fn filled_by(fill: fn(&Connection, &Sealer) -> rusqlite::Result<()>) -> [Migration; 2] {
    [
        BASE,
        Migration {
            version: 2,
            sql: PINNED,
            done: None,
            fill: Some(fill),
            vacuum: false,
        },
    ]
}
const WORKING_TWO: &[Migration] = &filled_by(fill_working);
const HANGING_TWO: &[Migration] = &filled_by(fill_hanging);

fn longest_silence(log: &str) -> i64 {
    let at: Vec<i64> = log
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .map(|line| marfa_rules::time::epoch_ms(line["timestamp"].as_str().unwrap()).unwrap())
        .collect();
    at.windows(2).map(|pair| pair[1] - pair[0]).max().unwrap()
}

#[tokio::test]
async fn an_upgrade_that_works_goes_on_saying_so_and_one_that_hangs_falls_silent() {
    for (migrations, works) in [(WORKING_TWO, true), (HANGING_TWO, false)] {
        let place = folder();
        let db = open(&place.file);
        db.write(WRITE, |tx| add(tx, 1)).await.unwrap();
        db.close().await;
        let (db, log) = logged_while_reporting(&place.file, migrations);
        db.close().await;
        let lines = step_lines(&log, UpgradeStep::Migrate);
        if works {
            assert!(lines.len() > 5, "{log}");
        } else {
            assert!(longest_silence(&log) > 300, "{log}");
        }
    }
}

#[tokio::test]
async fn a_refused_copy_logs_no_upgrade_and_names_its_refusal() {
    let place = folder();
    let db = open(&place.file);
    db.write(WRITE, |tx| add(tx, 1)).await.unwrap();
    db.close().await;
    let faults = Arc::new(Faults::default());
    faults.set("free:database", Some("4096")).unwrap();
    let (result, log) = crate::log::captured(|| db_open(&options(&place.file, TWO), faults));
    let failure = result.err().expect("the upgrade was not refused");
    assert!(upgrade_lines(&log).is_empty(), "{log}");
    assert_eq!(failure.refusal, Some(UpgradeRefusal::CopyNotMade));

    // The line the server writes as it stops carries the refusal the command line reads.
    let (_, stopped) = crate::log::captured(|| crate::log::start_failed(&failure));
    assert_eq!(
        refused_upgrade(&stopped),
        Some(RefusedUpgrade {
            refusal: UpgradeRefusal::CopyNotMade,
            error: failure.message.clone()
        }),
        "{stopped}"
    );
}

#[tokio::test]
async fn an_unreadable_stored_setting_is_refused_as_unreadable_settings() {
    let place = folder();
    with_stored_reserve(&place.file, "plenty").await;
    let failure = refused(&place.file, SETTINGS_TWO);
    assert_eq!(failure.refusal, Some(UpgradeRefusal::SettingsUnreadable));
}

#[tokio::test]
async fn a_failure_that_is_not_a_refused_upgrade_names_no_refusal() {
    let place = folder();
    open(&place.file).close().await;
    let failure = refused(&place.file, &[]);
    assert_eq!(failure.refusal, None);
    let (_, stopped) = crate::log::captured(|| crate::log::start_failed(&failure));
    assert_eq!(refused_upgrade(&stopped), None, "{stopped}");
    assert!(stopped.contains("Failed to start server"), "{stopped}");
}

#[tokio::test]
async fn only_the_copy_from_before_the_last_upgrade_is_kept() {
    let place = folder();
    let db = open(&place.file);
    db.write(WRITE, |tx| add(tx, 1)).await.unwrap();
    db.close().await;
    opened(&place.file, TWO, Arc::default()).close().await;
    assert_eq!(version_of(&copy_of(&place.file)), 1);

    opened(&place.file, THREE, Arc::default()).close().await;
    assert_eq!(version_of(&copy_of(&place.file)), 2);
    assert_eq!(
        names_beside(&place.file)
            .iter()
            .filter(|name| name.contains("before-upgrade"))
            .count(),
        1
    );
}

#[tokio::test]
async fn an_older_database_holding_no_rows_is_upgraded_with_no_copy() {
    let place = folder();
    open(&place.file).close().await;

    opened(&place.file, TWO, Arc::default()).close().await;
    assert_eq!(version_of(&place.file), 2);
    assert!(!copy_of(&place.file).exists());
}

#[tokio::test]
async fn an_upgrade_with_no_room_for_its_copy_is_refused_and_changes_nothing() {
    let place = folder();
    let db = open(&place.file);
    db.write(WRITE, |tx| add(tx, 1)).await.unwrap();
    db.close().await;
    let before = std::fs::read(&place.file).unwrap();
    let names = names_beside(&place.file);

    let faults = Arc::new(Faults::default());
    faults.set("free:database", Some("4096")).unwrap();
    let failure = match db_open(&options(&place.file, TWO), faults) {
        Ok(_) => panic!("the upgrade was not refused"),
        Err(failure) => failure,
    };
    assert_eq!(failure.status, 1);
    assert!(
        failure.message.contains("before-upgrade"),
        "{}",
        failure.message
    );
    assert!(
        failure.message.contains("4096 bytes are free"),
        "{}",
        failure.message
    );
    assert_eq!(std::fs::read(&place.file).unwrap(), before);
    assert_eq!(names_beside(&place.file), names);
    assert_eq!(version_of(&place.file), 1);

    let witness = Arc::new(Faults::default());
    witness.set("free:database", Some("1073741824")).unwrap();
    opened(&place.file, TWO, witness).close().await;
    assert_eq!(version_of(&place.file), 2);
}

// Notes long enough to take a page each, of which `kept` stay.
async fn notes_let_go(file: &Path, kept: i64) {
    let db = opened(file, INSTANCE_ONE, Arc::default());
    db.write(WRITE, move |tx| {
        for id in 0..64 {
            tx.execute(
                "INSERT INTO notes (id, body) VALUES (?1, ?2)",
                rusqlite::params![id, format!("let go {id:02} {}", "x".repeat(3000))],
            )?;
        }
        tx.execute("DELETE FROM notes WHERE id >= ?1", [kept])?;
        Ok(())
    })
    .await
    .unwrap();
    db.close().await;
}

fn pragma(file: &Path, name: &str) -> i64 {
    Connection::open(file)
        .unwrap()
        .pragma_query_value(None, name, |row| row.get(0))
        .unwrap()
}

fn vacuum_owed(file: &Path) -> bool {
    Connection::open(file)
        .unwrap()
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM instance WHERE key = 'vacuum_owed')",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

#[tokio::test]
async fn an_upgrade_that_asks_for_a_vacuum_leaves_no_free_page_and_owes_none() {
    let place = folder();
    notes_let_go(&place.file, 1).await;
    assert!(pragma(&place.file, "freelist_count") > 0);

    opened(&place.file, VACUUMED_TWO, Arc::default())
        .close()
        .await;
    assert_eq!(version_of(&place.file), 2);
    assert_eq!(pragma(&place.file, "freelist_count"), 0);
    assert!(!vacuum_owed(&place.file));
}

#[tokio::test]
async fn a_vacuum_with_no_room_leaves_the_upgrade_standing_and_the_next_start_runs_it() {
    let place = folder();
    notes_let_go(&place.file, 0).await;
    let faults = Arc::new(Faults::default());
    faults.set("free:database", Some("4096")).unwrap();
    let (db, log) = crate::log::captured(|| opened(&place.file, VACUUMED_TWO, faults));
    db.close().await;
    assert!(log.contains("was not vacuumed"), "{log}");
    assert!(log.contains("4096 bytes are free"), "{log}");
    assert_eq!(version_of(&place.file), 2);
    assert!(pragma(&place.file, "freelist_count") > 0);
    assert!(vacuum_owed(&place.file));

    opened(&place.file, VACUUMED_TWO, Arc::default())
        .close()
        .await;
    assert_eq!(pragma(&place.file, "freelist_count"), 0);
    assert!(!vacuum_owed(&place.file));
}

#[tokio::test]
async fn an_upgrade_with_room_for_its_copy_alone_goes_ahead_when_it_asks_for_a_vacuum() {
    let place = folder();
    notes_let_go(&place.file, 8).await;
    let live = (pragma(&place.file, "page_count") - pragma(&place.file, "freelist_count"))
        * pragma(&place.file, "page_size");
    let faults = Arc::new(Faults::default());
    faults
        .set("free:database", Some(&(live * 3 / 2).to_string()))
        .unwrap();
    opened(&place.file, VACUUMED_TWO, faults).close().await;
    assert_eq!(version_of(&place.file), 2);
}

async fn with_stored_reserve(file: &Path, reserve: &'static str) {
    let db = opened(file, SETTINGS_ONE, Arc::default());
    db.write(WRITE, move |tx| {
        add(tx, 1)?;
        tx.execute(
            "INSERT INTO settings (key, value) VALUES ('disk_reserve_bytes', ?1)",
            [reserve],
        )?;
        Ok(())
    })
    .await
    .unwrap();
    db.close().await;
}

#[tokio::test]
async fn an_upgrade_keeps_the_disk_reserve_the_file_stores() {
    let place = folder();
    with_stored_reserve(&place.file, "1000000").await;
    let faults = Arc::new(Faults::default());
    faults.set("free:database", Some("900000")).unwrap();
    let failure = match db_open(&options(&place.file, SETTINGS_TWO), faults) {
        Ok(_) => panic!("the upgrade was not refused"),
        Err(failure) => failure,
    };
    assert!(
        failure.message.contains("disk reserve of 1000000 bytes"),
        "{}",
        failure.message
    );
}

#[tokio::test]
async fn an_upgrade_is_refused_when_the_stored_disk_reserve_does_not_read() {
    let place = folder();
    with_stored_reserve(&place.file, "plenty").await;
    let before = std::fs::read(&place.file).unwrap();
    let names = names_beside(&place.file);

    let faults = Arc::new(Faults::default());
    faults.set("free:database", Some("1073741824")).unwrap();
    let failure = match db_open(&options(&place.file, SETTINGS_TWO), faults) {
        Ok(_) => panic!("the upgrade was not refused"),
        Err(failure) => failure,
    };
    assert_eq!(failure.status, 1);
    assert!(
        failure.message.contains("disk_reserve_bytes"),
        "{}",
        failure.message
    );
    assert_eq!(std::fs::read(&place.file).unwrap(), before);
    assert_eq!(names_beside(&place.file), names);
    assert_eq!(version_of(&place.file), 1);
}

#[tokio::test]
async fn an_upgrade_whose_copy_fails_to_write_is_refused_and_changes_nothing() {
    let place = folder();
    let db = open(&place.file);
    db.write(WRITE, |tx| add(tx, 1)).await.unwrap();
    db.close().await;
    let before = std::fs::read(&place.file).unwrap();
    let mut blocked = place.file.as_os_str().to_owned();
    blocked.push(".before-upgrade.partial");
    let blocked = PathBuf::from(blocked);
    std::fs::create_dir(&blocked).unwrap();
    std::fs::write(blocked.join("held"), b"x").unwrap();

    let failure = refused(&place.file, TWO);
    assert_eq!(failure.status, 1);
    assert!(
        failure.message.contains("Nothing was changed"),
        "{}",
        failure.message
    );
    assert_eq!(std::fs::read(&place.file).unwrap(), before);
    assert!(!copy_of(&place.file).exists());
    assert_eq!(version_of(&place.file), 1);
}

#[tokio::test]
async fn an_older_database_whose_schema_is_not_that_versions_is_refused() {
    let place = folder();
    let db = open(&place.file);
    db.write(WRITE, |tx| add(tx, 1)).await.unwrap();
    db.close().await;
    Connection::open(&place.file)
        .unwrap()
        .execute_batch("CREATE INDEX stray ON notes (body);")
        .unwrap();
    let before = std::fs::read(&place.file).unwrap();

    let failure = refused(&place.file, TWO);
    assert_eq!(failure.status, 78);
    assert!(
        failure.message.contains("is not this build's"),
        "{}",
        failure.message
    );
    assert_eq!(std::fs::read(&place.file).unwrap(), before);
    assert!(!copy_of(&place.file).exists());
}

#[tokio::test]
async fn a_table_gone_with_its_index_is_made_again_with_it() {
    let place = folder();
    db_open(&options(&place.file, INDEXED), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;
    Connection::open(&place.file)
        .unwrap()
        .execute_batch("DROP TABLE notes;")
        .unwrap();

    db_open(&options(&place.file, INDEXED), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;

    let held: i64 = Connection::open(&place.file)
        .unwrap()
        .query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name IN ('notes', 'notes_body')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(held, 2);
}

#[tokio::test]
async fn a_completed_unstamped_schema_can_be_opened_again() {
    let place = folder();
    db_open(&options(&place.file, MIGRATIONS), Arc::default())
        .unwrap()
        .close()
        .await;
    Connection::open(&place.file)
        .unwrap()
        .pragma_update(None, "user_version", 0)
        .unwrap();
    for _ in 0..2 {
        db_open(&options(&place.file, MIGRATIONS), Arc::default())
            .map_err(|failure| failure.message)
            .unwrap()
            .close()
            .await;
    }
}

#[tokio::test]
async fn a_shipped_file_missing_tables_and_holding_no_rows_is_completed() {
    let place = folder();
    db_open(&options(&place.file, MIGRATIONS), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;
    Connection::open(&place.file)
        .unwrap()
        .execute_batch("DELETE FROM webhook_position; DROP TABLE items; DROP TABLE audit_log;")
        .unwrap();

    db_open(&options(&place.file, MIGRATIONS), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;
}

#[tokio::test]
async fn a_shipped_file_missing_a_table_and_holding_a_row_is_refused() {
    let place = folder();
    db_open(&options(&place.file, MIGRATIONS), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;
    Connection::open(&place.file)
        .unwrap()
        .execute_batch("DROP TABLE audit_log; INSERT INTO items_fts_pending (seq) VALUES (1);")
        .unwrap();

    let failure = refused(&place.file, MIGRATIONS);
    assert!(
        failure.message.contains("lacks the audit_log table"),
        "{}",
        failure.message
    );
}

#[tokio::test]
async fn an_index_gone_from_a_table_still_there_is_refused() {
    let place = folder();
    db_open(&options(&place.file, INDEXED), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;
    Connection::open(&place.file)
        .unwrap()
        .execute_batch("DROP INDEX notes_body;")
        .unwrap();

    let failure = refused(&place.file, INDEXED);
    assert!(
        failure.message.contains("lacks the notes_body index"),
        "{}",
        failure.message
    );
}

#[tokio::test]
async fn a_newer_database_is_refused_and_left_as_it_was() {
    let place = folder();
    db_open(&options(&place.file, TWO), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;
    let before = std::fs::read(&place.file).unwrap();

    let failure = refused(&place.file, ONE);
    assert_eq!(failure.status, 78);
    assert!(
        failure.message.contains("newer build"),
        "{}",
        failure.message
    );
    assert_eq!(std::fs::read(&place.file).unwrap(), before);
}

#[test]
fn a_file_that_is_not_a_database_is_refused_and_left_as_it_was() {
    let place = folder();
    let bytes = b"this is plainly not a database, though it is long enough to look";
    std::fs::write(&place.file, bytes).unwrap();

    let failure = refused(&place.file, ONE);
    assert!(
        failure.message.ends_with("is not a database"),
        "{}",
        failure.message
    );
    assert_eq!(std::fs::read(&place.file).unwrap(), bytes);
    let name = place
        .file
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    assert_eq!(
        names_beside(&place.file),
        [name.clone(), format!("{name}.server-lock")]
    );
}

async fn long_write(db: &Arc<Db>, naps: u32) -> tokio::task::JoinHandle<Result<()>> {
    let (holding, held) = tokio::sync::oneshot::channel();
    let writing = db.clone();
    let write = tokio::spawn(async move {
        writing
            .write(WRITE, move |_| {
                let _ = holding.send(());
                for _ in 0..naps {
                    std::thread::sleep(Duration::from_millis(100));
                }
                Ok(())
            })
            .await
    });
    held.await.unwrap();
    write
}

async fn beating_write(
    db: &Arc<Db>,
) -> (
    tokio::task::JoinHandle<Result<()>>,
    std::sync::mpsc::Sender<()>,
) {
    let (holding, held) = tokio::sync::oneshot::channel();
    let (release, released) = std::sync::mpsc::channel();
    let pulse = db.pulse();
    let writing = db.clone();
    let write = tokio::spawn(async move {
        writing
            .write(WRITE, move |_| {
                let _ = holding.send(());
                let beat = Duration::from_millis(10);
                while released.recv_timeout(beat) == Err(mpsc::RecvTimeoutError::Timeout) {
                    pulse.tick();
                }
                Ok(())
            })
            .await
    });
    held.await.unwrap();
    (write, release)
}

#[tokio::test]
async fn a_write_behind_a_job_that_keeps_beating_waits_until_it_ends() {
    let folder = folder();
    let db = Arc::new(open_waiting(
        &folder.file,
        Arc::default(),
        UNDER_THE_WATCH,
    ));
    let (write, release) = beating_write(&db).await;
    let mut behind = tokio::spawn({
        let db = db.clone();
        async move { db.write(WRITE, |_| Ok(())).await }
    });

    let held = tokio::time::timeout(Duration::from_secs(2), &mut behind).await;
    assert!(
        held.is_err(),
        "a write behind a beating job was refused or finished early: {held:?}"
    );
    // Nothing beats during the commit that follows the release, however slow the disk.
    let _over_the_commit = db.pulse().hold();
    drop(release);
    behind.await.unwrap().unwrap();
    write.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_write_behind_a_job_that_stopped_beating_meets_its_budget() {
    let folder = folder();
    let db = Arc::new(open(&folder.file));
    let write = long_write(&db, 8).await;

    let refused = db.write(WRITE, |_| Ok(())).await.unwrap_err();

    assert_eq!(refused.code, Code::WriteContention);
    write.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_write_behind_a_held_job_waits_without_a_beat_until_the_hold_is_dropped() {
    let folder = folder();
    let db = Arc::new(open_waiting(
        &folder.file,
        Arc::default(),
        UNDER_THE_WATCH,
    ));
    let (holding, held) = tokio::sync::oneshot::channel();
    let (release, released) = mpsc::channel::<()>();
    let pulse = db.pulse();
    let writing = db.clone();
    let write = tokio::spawn(async move {
        writing
            .write(WRITE, move |_| {
                let _holding = pulse.hold();
                let _ = holding.send(());
                let _ = released.recv();
                Ok(())
            })
            .await
    });
    held.await.unwrap();

    let behind = tokio::spawn({
        let db = db.clone();
        async move { db.write(WRITE, |_| Ok(())).await }
    });
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    assert!(!behind.is_finished());

    // The job's hold ends before its commit, which nothing else covers.
    let _over_the_commit = db.pulse().hold();
    release.send(()).unwrap();
    write.await.unwrap().unwrap();
    behind.await.unwrap().unwrap();
}

#[test]
fn a_database_locked_elsewhere_is_refused_within_its_budget() {
    let place = folder();
    let holder = Connection::open(&place.file).unwrap();
    holder.execute_batch(BASE.sql).unwrap();
    holder.pragma_update(None, "user_version", 1).unwrap();
    holder.execute_batch("BEGIN EXCLUSIVE").unwrap();

    let failure = refused(&place.file, ONE);
    assert!(
        failure.message.ends_with("is locked by another process"),
        "{}",
        failure.message
    );
    holder.execute_batch("ROLLBACK").unwrap();
    drop(holder);
    drop(open(&place.file));
}

#[tokio::test]
async fn a_commit_raises_the_watch_after_its_rows_can_be_read() {
    let place = folder();
    let db = open(&place.file);
    let mut commits = db.commits();
    let seen = *commits.borrow_and_update();
    assert!(!commits.has_changed().unwrap());

    db.write(WRITE, |tx| add(tx, 1)).await.unwrap();
    commits.changed().await.unwrap();
    assert!(*commits.borrow_and_update() > seen);
    assert_eq!(ids(&db).await, [1]);
}

#[tokio::test]
async fn a_commit_that_errors_raises_the_watch_all_the_same() {
    let place = folder();
    let db = open(&place.file);
    let mut commits = db.commits();
    commits.borrow_and_update();

    let answer = db
        .write(WRITE, |tx| {
            add(tx, 1)?;
            tx.execute("INSERT INTO child (parent) VALUES (99)", [])?;
            Ok(())
        })
        .await;
    assert!(answer.is_err());
    assert!(
        commits.has_changed().unwrap(),
        "a stream would not look for a write that landed despite the error"
    );
}

#[tokio::test]
async fn a_write_that_rolls_back_raises_nothing() {
    let place = folder();
    let db = open(&place.file);
    let mut commits = db.commits();
    commits.borrow_and_update();

    let refused = db
        .write(WRITE, |tx| {
            add(tx, 1)?;
            Err::<(), _>(Refusal::validation("no"))
        })
        .await;
    assert!(refused.is_err());
    assert!(!commits.has_changed().unwrap());

    db.write(WRITE, |tx| add(tx, 2)).await.unwrap();
    assert!(commits.has_changed().unwrap());
}

#[tokio::test]
async fn a_write_that_changed_no_row_commits_nothing_and_raises_nothing() {
    let place = folder();
    let db = opened(&place.file, MIGRATIONS, Arc::default());
    let clock = Arc::new(Clock::new(0));
    db.keep_clock(clock.clone());
    let beside = Connection::open(&place.file).unwrap();
    let version = || -> i64 {
        beside
            .pragma_query_value(None, "data_version", |row| row.get(0))
            .unwrap()
    };
    let (before, mut commits) = (version(), db.commits());
    commits.borrow_and_update();

    let asking = clock.clone();
    db.write(WRITE, move |_| Ok(asking.instant()))
        .await
        .unwrap();
    assert_eq!(version(), before);
    assert!(!commits.has_changed().unwrap());

    let at = db
        .write(WRITE, move |tx| {
            let at = clock.instant();
            tx.execute(
                "INSERT INTO passkey_challenges_answered (digest, expires_at) VALUES ('d', ?1)",
                [at],
            )?;
            Ok(at)
        })
        .await
        .unwrap();
    assert_ne!(version(), before, "the witness: a row written is committed");
    assert!(commits.has_changed().unwrap());
    let kept = db.read(clock::kept).await.unwrap().unwrap();
    assert!(kept.trusted_at >= at);
}

#[tokio::test]
async fn a_reader_woken_by_a_commit_never_misses_one_that_follows() {
    let place = folder();
    let db = Arc::new(open(&place.file));
    let mut commits = db.commits();
    let reader = {
        let db = db.clone();
        tokio::spawn(async move {
            let mut seen = 0;
            while seen < 40 {
                commits.borrow_and_update();
                let found = ids(&db).await.len();
                assert!(found >= seen);
                seen = found;
                if seen < 40 {
                    commits.changed().await.unwrap();
                }
            }
            seen
        })
    };
    for id in 0..40 {
        db.write(WRITE, move |tx| add(tx, id)).await.unwrap();
    }
    let reached = tokio::time::timeout(Duration::from_secs(5), reader)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(reached, 40);
}

fn synchronous(tx: &Transaction<'_>) -> Result<i64> {
    Ok(tx.pragma_query_value(None, "synchronous", |row| row.get(0))?)
}

#[tokio::test]
async fn every_connection_syncs_each_commit_in_full() {
    let place = folder();
    let db = open(&place.file);
    let settings = db.connection_settings().await.unwrap();
    let full = serde_json::json!({
        "journal_mode": "wal",
        "synchronous": 2,
        "fullfsync": 1,
        "checkpoint_fullfsync": 1,
        "foreign_keys": 1,
    });
    assert_eq!(settings["writer"], full);
    let readers = settings["readers"].as_array().unwrap();
    assert_eq!(readers.len(), 2);
    for reader in readers {
        assert_eq!(reader["synchronous"], 2);
        assert_eq!(reader["fullfsync"], 1);
        assert_eq!(reader["checkpoint_fullfsync"], 1);
    }
}

#[tokio::test]
async fn only_an_unsynced_write_commits_unsynced() {
    let place = folder();
    let db = open(&place.file);
    let during = db
        .write(WRITE.unsynced(), |tx| {
            add(tx, 1)?;
            synchronous(tx)
        })
        .await
        .unwrap();
    assert_eq!(during, 1);
    assert_eq!(db.write(WRITE, synchronous).await.unwrap(), 2);

    let refused = db
        .write(WRITE.unsynced(), |_| -> Result<()> {
            Err(Refusal::internal("refused"))
        })
        .await;
    assert!(refused.is_err());
    assert_eq!(db.write(WRITE, synchronous).await.unwrap(), 2);
    assert_eq!(ids(&db).await, [1]);
}

#[tokio::test]
async fn a_damaged_page_met_after_an_entry_landed_ends_the_page_and_marks_the_file() {
    let folder = folder();
    let db = open(&folder.file);
    let faults = Faults::default();
    let pulse = db.pulse();

    let refused = db
        .write(WRITE, move |tx| {
            each(
                tx,
                "items.bulk",
                &faults,
                &pulse,
                vec![Ok(1), Ok(2)],
                |index, id: i64| {
                    if index == 1 {
                        let corrupt = ffi::Error::new(ffi::SQLITE_CORRUPT);
                        return Err(rusqlite::Error::SqliteFailure(corrupt, None).into());
                    }
                    tx.execute("INSERT INTO notes (id, body) VALUES (?1, 'kept')", [id])?;
                    Ok(serde_json::json!({ "index": index, "outcome": "created" }))
                },
            )
        })
        .await
        .map(drop);

    assert_eq!(refused.unwrap_err().code, Code::InternalError);
    assert!(db.damaged());
    let notes: i64 = db
        .read(|tx| Ok(tx.query_row("SELECT count(*) FROM notes", [], |row| row.get(0))?))
        .await
        .unwrap();
    assert_eq!(notes, 0);
}

const KIN_BASE: Migration = Migration {
    version: 1,
    sql: "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT NOT NULL) STRICT;
          CREATE TABLE tags (
              note INTEGER NOT NULL REFERENCES notes (id) ON DELETE CASCADE,
              tag TEXT NOT NULL
          ) STRICT;
          CREATE INDEX tags_note ON tags (note);
          CREATE TABLE stores (id TEXT PRIMARY KEY, kind TEXT NOT NULL) STRICT, WITHOUT ROWID;
          CREATE TABLE copies (
              store TEXT NOT NULL REFERENCES stores (id),
              hash TEXT NOT NULL
          ) STRICT;",
    done: None,
    fill: None,
    vacuum: false,
};
const KIN_ONE: &[Migration] = &[KIN_BASE];
const KIN_REBUILT: &[Migration] = &[
    KIN_BASE,
    Migration {
        version: 2,
        sql: "CREATE TABLE notes_new (
                  id INTEGER PRIMARY KEY,
                  body TEXT NOT NULL CHECK (body <> ''),
                  pinned INTEGER NOT NULL DEFAULT 0 CHECK (pinned IN (0, 1))
              ) STRICT;
              INSERT INTO notes_new (id, body) SELECT id, body FROM notes;
              DROP TABLE notes;
              ALTER TABLE notes_new RENAME TO notes;
              CREATE TABLE stores_new (
                  id TEXT PRIMARY KEY,
                  kind TEXT NOT NULL CHECK (kind IN ('disk', 's3'))
              ) STRICT, WITHOUT ROWID;
              INSERT INTO stores_new (id, kind) SELECT id, kind FROM stores;
              DROP TABLE stores;
              ALTER TABLE stores_new RENAME TO stores;",
        done: None,
        fill: None,
        vacuum: false,
    },
];
/// Moves the old table aside before making the new one, so its children follow the old name.
const KIN_DANGLING: &[Migration] = &[
    KIN_BASE,
    Migration {
        version: 2,
        sql: "ALTER TABLE notes RENAME TO notes_old;
              CREATE TABLE notes (
                  id INTEGER PRIMARY KEY,
                  body TEXT NOT NULL CHECK (body <> '')
              ) STRICT;
              INSERT INTO notes (id, body) SELECT id, body FROM notes_old;
              DROP TABLE notes_old;",
        done: None,
        fill: None,
        vacuum: false,
    },
];
/// Fails at its last statement, after the old table has gone and the new one took its name.
const KIN_FAILING: &[Migration] = &[
    KIN_BASE,
    Migration {
        version: 2,
        sql: "CREATE TABLE notes_new (
                  id INTEGER PRIMARY KEY,
                  body TEXT NOT NULL CHECK (body <> '')
              ) STRICT;
              INSERT INTO notes_new (id, body) SELECT id, body FROM notes;
              DROP TABLE notes;
              ALTER TABLE notes_new RENAME TO notes;
              INSERT INTO copies (store, hash) VALUES ('disk-1', NULL);",
        done: None,
        fill: None,
        vacuum: false,
    },
];

async fn kin_with_rows(file: &Path) {
    let db = opened(file, KIN_ONE, Arc::default());
    db.write(WRITE, |tx| {
        tx.execute_batch(
            "INSERT INTO notes (id, body) VALUES (1, 'one'), (2, 'two'), (3, 'three');
             INSERT INTO tags (note, tag) VALUES (1, 'a'), (1, 'b'), (2, 'c'), (3, 'd');
             INSERT INTO stores (id, kind) VALUES ('disk-1', 'disk'), ('s3-1', 's3');
             INSERT INTO copies (store, hash) VALUES ('disk-1', 'h1'), ('disk-1', 'h2'), ('s3-1', 'h1');",
        )?;
        Ok(())
    })
    .await
    .unwrap();
    db.close().await;
}

fn counts(file: &Path) -> Vec<(String, i64)> {
    let conn = Connection::open(file).unwrap();
    ["notes", "tags", "stores", "copies"]
        .iter()
        .map(|table| {
            let count = conn
                .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .unwrap();
            (table.to_string(), count)
        })
        .collect()
}

fn columns_of(file: &Path, table: &str) -> Vec<String> {
    Connection::open(file)
        .unwrap()
        .prepare("SELECT name FROM pragma_table_info(?1)")
        .unwrap()
        .query_map([table], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

fn kin_counts() -> Vec<(String, i64)> {
    [("notes", 3), ("tags", 4), ("stores", 2), ("copies", 3)]
        .iter()
        .map(|(table, count)| (table.to_string(), *count))
        .collect()
}

#[tokio::test]
async fn an_upgrade_that_rebuilds_parent_tables_keeps_every_row_of_their_children() {
    let place = folder();
    kin_with_rows(&place.file).await;

    let db = opened(&place.file, KIN_REBUILT, Arc::default());
    let settings = db.connection_settings().await.unwrap();
    assert_eq!(settings["writer"]["foreign_keys"], 1);
    let dangling = db
        .write(WRITE, |tx| {
            tx.execute(
                "INSERT INTO copies (store, hash) VALUES ('nowhere', 'h3')",
                [],
            )?;
            Ok(())
        })
        .await;
    assert!(dangling.is_err(), "foreign keys were not enforced again");
    db.close().await;

    assert_eq!(version_of(&place.file), 2);
    assert_eq!(counts(&place.file), kin_counts());
    assert_eq!(columns_of(&place.file, "notes"), ["id", "body", "pinned"]);
    let cascade: i64 = Connection::open(&place.file)
        .unwrap()
        .query_row(
            "SELECT count(*) FROM pragma_foreign_key_list('tags') WHERE \"table\" = 'notes'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(cascade, 1);

    let again = opened(&place.file, KIN_REBUILT, Arc::default());
    again.close().await;
    assert_eq!(counts(&place.file), kin_counts());
}

#[tokio::test]
async fn a_rebuild_that_leaves_a_reference_to_a_missing_row_is_refused_and_changes_nothing() {
    let place = folder();
    kin_with_rows(&place.file).await;

    let failure = refused(&place.file, KIN_DANGLING);
    assert_eq!(failure.status, 78, "a start again would meet the same rows");
    assert!(failure.message.contains("tags"), "{}", failure.message);
    assert!(
        failure.message.contains("Nothing was changed"),
        "{}",
        failure.message
    );
    assert_eq!(version_of(&place.file), 1);
    assert_eq!(counts(&place.file), kin_counts());
    assert_eq!(columns_of(&place.file, "notes"), ["id", "body"]);
    assert!(columns_of(&place.file, "notes_old").is_empty());

    opened(&place.file, KIN_ONE, Arc::default()).close().await;
}

#[tokio::test]
async fn an_upgrade_marks_when_it_began_and_when_it_ended_for_the_run_that_times_the_start() {
    use marfa_rules::update_record::{Folder as Record, Upgrade};
    let open_marked = |file: &Path, migrations: &'static [Migration]| {
        let record = Record::beside(file);
        let options = Options {
            upgrade_marks: Some(record.clone()),
            ..options(file, migrations)
        };
        (db_open(&options, Arc::default()), record)
    };

    let fresh = folder();
    let (db, record) = open_marked(&fresh.file, KIN_ONE);
    db.map_err(|f| f.message).unwrap().close().await;
    assert_eq!(
        record.upgrade().unwrap(),
        None,
        "a new file is not upgraded"
    );

    let place = folder();
    kin_with_rows(&place.file).await;
    let (refused, record) = open_marked(&place.file, KIN_FAILING);
    assert!(refused.is_err());
    assert_eq!(record.upgrade().unwrap(), Some(Upgrade::Began));
    let (db, record) = open_marked(&place.file, KIN_REBUILT);
    db.map_err(|f| f.message).unwrap().close().await;
    assert_eq!(record.upgrade().unwrap(), Some(Upgrade::Ended));
}

#[tokio::test]
async fn a_rebuild_that_fails_part_way_leaves_the_database_and_its_version_as_they_were() {
    let place = folder();
    kin_with_rows(&place.file).await;

    let failure = refused(&place.file, KIN_FAILING);
    assert_eq!(failure.status, 1);
    assert!(
        failure.message.contains("Nothing was changed"),
        "{}",
        failure.message
    );
    assert_eq!(version_of(&place.file), 1);
    assert_eq!(counts(&place.file), kin_counts());
    assert_eq!(columns_of(&place.file, "notes"), ["id", "body"]);
    assert!(columns_of(&place.file, "notes_new").is_empty());

    opened(&place.file, KIN_ONE, Arc::default()).close().await;
}

#[tokio::test]
async fn a_database_another_server_has_open_is_refused_however_its_path_is_written() {
    let place = folder();
    let db = open(&place.file);
    db.write(WRITE, |tx| add(tx, 1)).await.unwrap();
    let through = place._dir.path().join("through");
    std::os::unix::fs::symlink(place._dir.path(), &through).unwrap();
    let paths = [
        DatabasePath::File(place.file.clone()),
        DatabasePath::File(through.join("marfa.db")),
        DatabasePath::Uri(format!("file:{}", place.file.display())),
    ];
    for path in paths {
        let mut second = options(&place.file, TWO);
        second.path = path;
        let failure = match db_open(&second, Arc::default()) {
            Ok(_) => panic!("the second start was not refused"),
            Err(failure) => failure,
        };
        assert_eq!(failure.status, 1);
        assert!(
            failure.message.contains("is open in another Marfa server"),
            "{}",
            failure.message
        );
        assert!(!copy_of(&place.file).exists());
        assert_eq!(version_of(&place.file), 1);
    }
    db.write(WRITE, |tx| add(tx, 2)).await.unwrap();
    assert_eq!(ids(&db).await, [1, 2]);
    db.close().await;

    opened(&place.file, TWO, Arc::default()).close().await;
    assert_eq!(version_of(&place.file), 2);
    assert!(copy_of(&place.file).exists());
}

const HELD_DATABASE: &str = "MARFA_TEST_HELD_DATABASE";
const HELD_TO_READ: &str = "MARFA_TEST_HELD_TO_READ";

struct Holder(std::process::Child);

impl Holder {
    fn start(file: &Path) -> Holder {
        Holder::run(&std::env::current_exe().unwrap(), file, false)
    }

    fn reader(program: &Path, file: &Path) -> Holder {
        Holder::run(program, file, true)
    }

    fn run(program: &Path, file: &Path, to_read: bool) -> Holder {
        use std::io::BufRead as _;
        let mut command = std::process::Command::new(program);
        command
            .args([
                "--exact",
                "db::tests::holds_a_database_open_for_another_test",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(HELD_DATABASE, file)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped());
        if to_read {
            command.env(HELD_TO_READ, "1");
        }
        let mut child = command.spawn().unwrap();
        let out = child.stdout.take().unwrap();
        let held = std::io::BufReader::new(out)
            .lines()
            .any(|line| line.is_ok_and(|line| line.contains("database held")));
        assert!(held, "the other process did not open the database");
        Holder(child)
    }
}

impl Drop for Holder {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
#[ignore = "run in a process of its own by the tests that need another holder"]
fn holds_a_database_open_for_another_test() {
    let Some(file) = std::env::var_os(HELD_DATABASE) else {
        return;
    };
    let path = DatabasePath::File(PathBuf::from(file));
    let to_read = std::env::var_os(HELD_TO_READ).is_some();
    let _lock = (!to_read).then(|| Lock::take(&path).unwrap());
    let conn = Connection::open(path.file().unwrap()).unwrap();
    conn.pragma_update(None, "journal_mode", "WAL").unwrap();
    if to_read {
        conn.execute_batch("BEGIN").unwrap();
    }
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(()))
        .unwrap();
    println!("database held");
    let mut rest = String::new();
    let _ = std::io::Read::read_to_string(&mut std::io::stdin(), &mut rest);
}

#[tokio::test]
async fn a_database_whose_lock_file_was_removed_or_replaced_while_another_process_has_it_is_refused()
 {
    for replaced in [false, true] {
        let place = folder();
        open(&place.file).close().await;
        let holder = Holder::start(&place.file);
        let sidecar = place._dir.path().join("marfa.db.server-lock");
        std::fs::remove_file(&sidecar).unwrap();
        if replaced {
            std::fs::write(&sidecar, b"").unwrap();
        }
        let failure = Lock::take(&DatabasePath::File(place.file.clone())).unwrap_err();
        assert!(
            failure
                .message
                .contains(&format!("(process {})", holder.0.id())),
            "{}",
            failure.message
        );
        assert_eq!(sidecar.exists(), replaced);
        // The witness: once the other process ends, the database opens.
        drop(holder);
        drop(Lock::take(&DatabasePath::File(place.file.clone())).unwrap());
    }
}

#[tokio::test]
async fn a_database_another_program_holds_a_read_snapshot_of_opens_with_its_lock_file_or_without() {
    let place = folder();
    let program = place._dir.path().join("reader");
    std::fs::copy(std::env::current_exe().unwrap(), &program).unwrap();
    let sidecar = place._dir.path().join("marfa.db.server-lock");
    for removed in [false, true] {
        let db = open(&place.file);
        db.write(WRITE, move |tx| add(tx, i64::from(removed)))
            .await
            .unwrap();
        db.close().await;
        if removed {
            std::fs::remove_file(&sidecar).unwrap();
        }
        // The witness: the same snapshot, held by a program named as the server is, is refused.
        let as_server = Holder::reader(&std::env::current_exe().unwrap(), &place.file);
        let failure = Lock::take(&DatabasePath::File(place.file.clone())).unwrap_err();
        assert!(
            failure.message.contains("is open in another Marfa server"),
            "{}",
            failure.message
        );
        drop(as_server);

        let reader = Holder::reader(&program, &place.file);
        let db = open(&place.file);
        db.write(WRITE, move |tx| add(tx, 10 + i64::from(removed)))
            .await
            .unwrap();
        db.close().await;
        drop(reader);
        let db = open(&place.file);
        assert_eq!(ids(&db).await.len(), if removed { 4 } else { 2 });
        db.close().await;
    }
}

#[tokio::test]
async fn a_database_is_let_go_when_its_server_drops_it_without_closing() {
    let place = folder();
    let db = open(&place.file);
    db.write(WRITE, |tx| add(tx, 1)).await.unwrap();
    drop(db);
    assert_eq!(ids(&open(&place.file)).await, [1]);
}

#[tokio::test]
async fn two_databases_in_memory_open_side_by_side() {
    let mut memory = options(Path::new("unused"), ONE);
    memory.path = DatabasePath::Memory;
    let first = db_open(&memory, Arc::default())
        .map_err(|f| f.message)
        .unwrap();
    let second = db_open(&memory, Arc::default())
        .map_err(|f| f.message)
        .unwrap();
    first.write(WRITE, |tx| add(tx, 1)).await.unwrap();
    assert!(ids(&second).await.is_empty());
}

#[test]
fn a_database_whose_file_system_keeps_no_write_ahead_log_is_refused_saying_so() {
    let place = folder();
    let mut no_log = options(&place.file, ONE);
    no_log.path = DatabasePath::Uri(format!("file:{}?vfs=unix-dotfile", place.file.display()));
    let failure = match db_open(&no_log, Arc::default()) {
        Ok(_) => panic!("the start was not refused"),
        Err(failure) => failure,
    };
    assert_eq!(failure.status, 1);
    assert!(
        failure.message.contains("write-ahead log"),
        "{}",
        failure.message
    );
    let mut witness = options(&place.file, ONE);
    witness.path = DatabasePath::Uri(format!("file:{}", place.file.display()));
    drop(
        db_open(&witness, Arc::default())
            .map_err(|f| f.message)
            .unwrap(),
    );
}

#[tokio::test]
async fn a_database_file_with_a_second_hard_link_is_refused_by_either_name() {
    let place = folder();
    let db = open(&place.file);
    db.write(WRITE, |tx| add(tx, 1)).await.unwrap();
    let link = place._dir.path().join("copy.db");
    std::fs::hard_link(&place.file, &link).unwrap();
    let linked = |named: &Path| {
        let failure = match db_open(&options(named, ONE), Arc::default()) {
            Ok(_) => panic!("{} was opened", named.display()),
            Err(failure) => failure,
        };
        assert_eq!(failure.status, 1);
        assert!(
            failure.message.contains("has 2 hard links"),
            "{}",
            failure.message
        );
    };
    linked(&link);
    assert!(!place._dir.path().join("copy.db-wal").exists());
    db.write(WRITE, |tx| add(tx, 2)).await.unwrap();
    db.close().await;
    linked(&place.file);

    std::fs::remove_file(&link).unwrap();
    assert_eq!(ids(&open(&place.file)).await, [1, 2]);
}

unsafe extern "C" fn refuse_commit(_: *mut std::ffi::c_void) -> std::ffi::c_int {
    1
}

#[tokio::test]
async fn an_upgrade_whose_commit_fails_says_it_may_have_committed() {
    let place = folder();
    let db = open(&place.file);
    db.write(WRITE, |tx| add(tx, 1)).await.unwrap();
    db.close().await;
    let mut conn = Connection::open(&place.file).unwrap();
    // SAFETY: the hook takes no data and outlives nothing, and the connection is open.
    unsafe {
        ffi::sqlite3_commit_hook(conn.handle(), Some(refuse_commit), std::ptr::null_mut());
    }
    let unapplied = super::migrate::upgrade(&mut conn, TWO, 1, &Sealer::for_tests()).unwrap_err();
    assert!(
        matches!(unapplied, super::migrate::Unapplied::CommitFailed(_)),
        "{unapplied:?}"
    );
    let failure = unapplied.failure("marfa.db", Some(1), TWO);
    assert_eq!(failure.status, 1);
    assert!(
        failure.message.contains("may have been upgraded") && !failure.message.contains("Nothing"),
        "{}",
        failure.message
    );
}

#[tokio::test]
async fn a_start_refused_for_its_log_keeps_the_last_copy_from_before_an_upgrade() {
    let place = folder();
    let db = open(&place.file);
    db.write(WRITE, |tx| add(tx, 1)).await.unwrap();
    db.close().await;
    std::fs::write(copy_of(&place.file), b"the last copy").unwrap();
    let mut shm = place.file.as_os_str().to_owned();
    shm.push("-shm");
    // SQLite opens the shared memory without following a link, so it cannot keep the log.
    std::os::unix::fs::symlink(place._dir.path().join("nowhere"), PathBuf::from(&shm)).unwrap();

    let failure = refused(&place.file, TWO);
    assert!(
        failure.message.contains("write-ahead log"),
        "{}",
        failure.message
    );
    assert_eq!(
        std::fs::read(copy_of(&place.file)).unwrap(),
        b"the last copy"
    );

    std::fs::remove_file(PathBuf::from(&shm)).unwrap();
    assert_eq!(version_of(&place.file), 1);
    opened(&place.file, TWO, Arc::default()).close().await;
    assert_ne!(
        std::fs::read(copy_of(&place.file)).unwrap(),
        b"the last copy"
    );
}

fn leave_hot_journal(file: &Path) {
    const SECTOR: usize = 512;
    const NONCE: u32 = 0x5eed_0001;
    let conn = Connection::open(file).unwrap();
    let mode: String = conn
        .pragma_update_and_check(None, "journal_mode", "DELETE", |row| row.get(0))
        .unwrap();
    assert_eq!(mode, "delete");
    let page_size: u32 = conn
        .pragma_query_value(None, "page_size", |row| row.get(0))
        .unwrap();
    let pages: u32 = conn
        .pragma_query_value(None, "page_count", |row| row.get(0))
        .unwrap();
    drop(conn);
    let size = page_size as usize;
    let mut bytes = std::fs::read(file).unwrap();
    let first = bytes[..size].to_vec();
    let mut journal = vec![0u8; SECTOR];
    journal[..8].copy_from_slice(&[0xd9, 0xd5, 0x05, 0xf9, 0x20, 0xa1, 0x63, 0xd7]);
    journal[8..12].copy_from_slice(&1u32.to_be_bytes());
    journal[12..16].copy_from_slice(&NONCE.to_be_bytes());
    journal[16..20].copy_from_slice(&pages.to_be_bytes());
    journal[20..24].copy_from_slice(&(SECTOR as u32).to_be_bytes());
    journal[24..28].copy_from_slice(&page_size.to_be_bytes());
    journal.extend_from_slice(&1u32.to_be_bytes());
    journal.extend_from_slice(&first);
    let checksum = (1..=(size - 1) / 200)
        .map(|step| size - 200 * step)
        .fold(NONCE, |sum, at| sum.wrapping_add(u32::from(first[at])));
    journal.extend_from_slice(&checksum.to_be_bytes());
    let mut path = file.as_os_str().to_owned();
    path.push("-journal");
    std::fs::write(PathBuf::from(path), journal).unwrap();
    bytes[100..size].fill(0);
    std::fs::write(file, bytes).unwrap();
}

#[tokio::test]
async fn a_rollback_journal_left_by_a_crash_is_put_back_before_the_file_is_judged() {
    let place = folder();
    let db = open(&place.file);
    db.write(WRITE, |tx| add(tx, 1)).await.unwrap();
    db.close().await;
    leave_hot_journal(&place.file);

    let db = open(&place.file);
    assert_eq!(ids(&db).await, [1]);
    db.close().await;
    let mut journal = place.file.as_os_str().to_owned();
    journal.push("-journal");
    assert!(!PathBuf::from(journal).exists());
}

fn has_login_after(file: &Path) -> bool {
    Connection::open(file)
        .unwrap()
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM pragma_table_info('oauth_consents') \
             WHERE name = 'login_after')",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

#[tokio::test]
async fn a_database_at_schema_version_1_gains_login_after_and_keeps_its_rows() {
    let place = folder();
    db_open(&options(&place.file, &MIGRATIONS[..1]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;
    Connection::open(&place.file)
        .unwrap()
        .execute_batch("INSERT INTO instance (key, value) VALUES ('kept', 'yes');")
        .unwrap();
    assert!(!has_login_after(&place.file));

    db_open(&options(&place.file, MIGRATIONS), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;

    assert!(has_login_after(&place.file));
    let conn = Connection::open(&place.file).unwrap();
    let version: u32 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, MIGRATIONS.len() as u32);
    let kept: String = conn
        .query_row("SELECT value FROM instance WHERE key = 'kept'", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(kept, "yes");
    assert!(copy_of(&place.file).exists());
}

fn compatible_with_of(file: &Path, id: &str) -> Option<String> {
    Connection::open(file)
        .unwrap()
        .query_row(
            "SELECT json_extract(definition, '$.compatible_with') FROM types WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .unwrap()
}

#[tokio::test]
async fn a_database_at_schema_version_2_loses_compatible_with_and_keeps_the_rest_of_each_type() {
    let place = folder();
    db_open(&options(&place.file, &MIGRATIONS[..2]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;
    Connection::open(&place.file)
        .unwrap()
        .execute_batch(
            "INSERT INTO types (id, parent, origin, definition, created_at, updated_at) VALUES \
             ('user.reader', NULL, 'user', \
              '{\"id\":\"user.reader\",\"label\":\"Reader\",\"compatible_with\":[\"core.note\"]}', 't', 't'), \
             ('user.plain', NULL, 'user', '{\"id\":\"user.plain\",\"label\":\"Plain\"}', 't', 't');",
        )
        .unwrap();
    assert_eq!(
        compatible_with_of(&place.file, "user.reader").as_deref(),
        Some("[\"core.note\"]")
    );

    db_open(&options(&place.file, MIGRATIONS), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;

    assert_eq!(compatible_with_of(&place.file, "user.reader"), None);
    let conn = Connection::open(&place.file).unwrap();
    let kept: String = conn
        .query_row(
            "SELECT definition FROM types WHERE id = 'user.reader'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(kept, "{\"id\":\"user.reader\",\"label\":\"Reader\"}");
    let plain: String = conn
        .query_row(
            "SELECT definition FROM types WHERE id = 'user.plain'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(plain, "{\"id\":\"user.plain\",\"label\":\"Plain\"}");
}

#[tokio::test]
async fn a_database_at_schema_version_2_upgrades_through_4_naming_registered_types_and_who_made_each_key()
 {
    let place = folder();
    db_open(&options(&place.file, &MIGRATIONS[..2]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;
    Connection::open(&place.file)
        .unwrap()
        .execute_batch(
            "INSERT INTO types (id, parent, origin, created_by, owner_icon, definition, created_at, updated_at) VALUES \
             ('acme.deal', NULL, 'user', '{\"kind\":\"key\",\"id\":\"k1\",\"name\":\"Old\"}', 'lucide:coins', '{\"id\":\"acme.deal\",\"compatible_with\":[\"core.note\"],\"fields\":{}}', 'a', 'b'), \
             ('acme.deal.big', 'acme.deal', 'user', NULL, NULL, '{\"id\":\"acme.deal.big\",\"parent\":\"acme.deal\",\"fields\":{}}', 'a', 'b'), \
             ('core.note', NULL, 'platform', NULL, NULL, '{\"id\":\"core.note\",\"fields\":{}}', 'a', 'b');",
        )
        .unwrap();
    let keyed = |id: &str, client: Option<&str>| {
        format!(
            "INSERT INTO api_keys (id, hash, label, source, oauth_client_id, permissions, \
             type_permissions, edge_permissions, extension_permissions, metadata_permissions, \
             profile_permissions, created_at) VALUES ('{id}', '{id}', '{id}', '{id}', {}, '[]', \
             '{{}}', '{{}}', '{{}}', '{{}}', '{{}}', 'a');",
            client.map_or("NULL".to_string(), |client| format!("'{client}'"))
        )
    };
    let made = |id: &str, key_id: &str, actor: &str| {
        format!(
            "INSERT INTO audit_log (id, created_at, key_id, actor, action, kind, resource_type, \
             resource_id, details) VALUES ('audit-{id}', 'a', '{key_id}', '{actor}', \
             'key.create', 'access', 'key', '{id}', '{{}}');"
        )
    };
    let local = r#"{"kind":"local","id":"local","name":"Local command"}"#;
    let by_key = |id: &str| format!(r#"{{"kind":"key","id":"{id}","name":"{id}"}}"#);
    let app = r#"{"kind":"app","id":"grant","name":"An app"}"#;
    Connection::open(&place.file)
        .unwrap()
        .execute_batch(
            &[
                keyed("by-local", None),
                made("by-local", "local:process", local),
                keyed("by-owners-key", None),
                made("by-owners-key", "by-local", &by_key("by-local")),
                keyed("apps-key", Some("client")),
                made("apps-key", "token", app),
                keyed("owner-key-by-app", None),
                made("owner-key-by-app", "token", app),
                keyed("by-that-key", None),
                made(
                    "by-that-key",
                    "owner-key-by-app",
                    &by_key("owner-key-by-app"),
                ),
                keyed("no-trail", None),
            ]
            .concat(),
        )
        .unwrap();

    db_open(&options(&place.file, &MIGRATIONS[..4]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;

    let conn = Connection::open(&place.file).unwrap();
    let version: u32 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 4);
    let app_made: Vec<(String, bool)> = conn
        .prepare("SELECT id, app_made FROM api_keys ORDER BY id")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(|row| row.unwrap())
        .collect();
    assert_eq!(
        app_made,
        [
            ("apps-key".to_string(), true),
            ("by-local".to_string(), false),
            ("by-owners-key".to_string(), false),
            ("by-that-key".to_string(), true),
            ("no-trail".to_string(), true),
            ("owner-key-by-app".to_string(), true),
        ]
    );
    let cleaned: String = conn
        .query_row(
            "SELECT definition FROM types WHERE id = 'acme.deal'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!cleaned.contains("compatible_with"), "{cleaned}");
    type Row = (
        String,
        Option<String>,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
    );
    let rows: Vec<Row> = conn
        .prepare(
            "SELECT id, parent, origin, plugin_name, created_by, owner_icon FROM types ORDER BY id",
        )
        .unwrap()
        .query_map([], |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
            ))
        })
        .unwrap()
        .map(|row| row.unwrap())
        .collect();
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].0, "acme.deal");
    assert_eq!(rows[0].2, "registered");
    assert_eq!(rows[0].3, None);
    assert!(rows[0].4.as_deref().unwrap().contains("\"k1\""));
    assert_eq!(rows[0].5.as_deref(), Some("lucide:coins"));
    assert_eq!(
        (rows[1].1.as_deref(), rows[1].2.as_str()),
        (Some("acme.deal"), "registered")
    );
    assert_eq!(rows[2].2, "platform");
    let refused = conn.execute(
        "INSERT INTO types (id, origin, definition, created_at, updated_at) VALUES ('x.y', 'user', '{}', 'a', 'a')",
        [],
    );
    assert!(refused.is_err(), "the origin user is no longer stored");
    let plugins: i64 = conn
        .query_row("SELECT count(*) FROM plugins", [], |row| row.get(0))
        .unwrap();
    assert_eq!(plugins, 0);
    let before: i64 = conn
        .query_row(
            "SELECT coalesce(max(changes), 0) FROM backup_state",
            [],
            |row| row.get(0),
        )
        .unwrap();
    conn.execute(
        "UPDATE types SET updated_at = 'c' WHERE id = 'acme.deal'",
        [],
    )
    .unwrap();
    let after: i64 = conn
        .query_row(
            "SELECT coalesce(max(changes), 0) FROM backup_state",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        after,
        before + 1,
        "a change to a type still counts toward the next backup"
    );
}

#[tokio::test]
async fn a_new_database_is_made_with_login_after() {
    let place = folder();
    db_open(&options(&place.file, MIGRATIONS), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;
    assert!(has_login_after(&place.file));
}

#[tokio::test]
async fn a_database_named_by_a_uri_that_asks_for_rw_is_upgraded_with_its_copy() {
    let place = folder();
    upgraded_by_uri(
        &place.file,
        &format!("file:{}?mode=rw", place.file.display()),
    )
    .await;
}

#[tokio::test]
async fn a_database_named_by_a_bare_file_name_uri_is_upgraded_with_its_copy() {
    let place = folder();
    std::env::set_current_dir(place.file.parent().unwrap()).unwrap();
    upgraded_by_uri(&place.file, "file:marfa.db?mode=rw").await;
}

#[tokio::test]
async fn a_database_named_by_a_uri_that_asks_for_rwc_is_upgraded_with_its_copy() {
    let place = folder();
    upgraded_by_uri(
        &place.file,
        &format!("file:{}?mode=rwc", place.file.display()),
    )
    .await;
}

#[tokio::test]
async fn a_new_database_named_by_a_uri_that_asks_for_rwc_is_made_and_read_back() {
    let place = folder();
    let by_uri = Options {
        path: DatabasePath::Uri(format!("file:{}?mode=rwc", place.file.display())),
        ..options(&place.file, MIGRATIONS)
    };

    let db = db_open(&by_uri, Arc::default())
        .map_err(|f| f.message)
        .unwrap();
    db.close().await;

    assert!(has_login_after(&place.file));
    assert!(!copy_of(&place.file).exists());
    let again = db_open(&by_uri, Arc::default())
        .map_err(|f| f.message)
        .unwrap();
    let kept = again
        .read(|tx| {
            Ok(tx
                .query_row("SELECT count(*) FROM instance", [], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap())
        })
        .await;
    assert!(kept.is_ok());
    again.close().await;
}

#[tokio::test]
async fn a_uri_that_asks_for_rw_does_not_make_a_missing_database() {
    let place = folder();
    let by_uri = Options {
        path: DatabasePath::Uri(format!("file:{}?mode=rw", place.file.display())),
        ..options(&place.file, MIGRATIONS)
    };

    let failure = db_open(&by_uri, Arc::default()).err().unwrap();

    assert!(
        failure.message.contains("could not be opened"),
        "{}",
        failure.message
    );
    assert!(!place.file.exists());
}

#[tokio::test]
async fn a_uri_that_asks_for_ro_keeps_every_connection_read_only() {
    let place = folder();
    db_open(&options(&place.file, MIGRATIONS), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;
    let by_uri = Options {
        path: DatabasePath::Uri(format!("file:{}?mode=ro", place.file.display())),
        ..options(&place.file, MIGRATIONS)
    };
    let db = db_open(&by_uri, Arc::default())
        .map_err(|f| f.message)
        .unwrap();

    let make = |tx: &Transaction<'_>| {
        tx.execute_batch("CREATE TABLE touched (id INTEGER)")?;
        Ok(())
    };
    assert!(db.read(make).await.is_err());
    assert!(db.write(WRITE, make).await.is_err());
    db.close().await;

    let touched: bool = Connection::open(&place.file)
        .unwrap()
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE name = 'touched')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!touched);
}

async fn upgraded_by_uri(file: &Path, uri: &str) {
    db_open(&options(file, &MIGRATIONS[..1]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;
    Connection::open(file)
        .unwrap()
        .execute_batch("INSERT INTO instance (key, value) VALUES ('kept', 'yes');")
        .unwrap();
    let by_uri = Options {
        path: DatabasePath::Uri(uri.to_string()),
        ..options(file, MIGRATIONS)
    };

    db_open(&by_uri, Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;

    assert!(has_login_after(file));
    assert!(copy_of(file).exists());
}

fn vendors_of(file: &Path) -> Vec<(String, Option<String>)> {
    Connection::open(file)
        .unwrap()
        .prepare("SELECT vendor, client_id FROM app_vendors ORDER BY vendor")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

fn backup_changes(conn: &Connection) -> i64 {
    conn.query_row(
        "SELECT coalesce((SELECT changes FROM backup_state WHERE id = 1), 0)",
        [],
        |row| row.get(0),
    )
    .unwrap()
}

#[tokio::test]
async fn a_database_at_schema_version_2_upgrades_through_5_giving_a_vendor_only_to_the_one_known_app_that_made_its_types()
 {
    let place = folder();
    db_open(&options(&place.file, &MIGRATIONS[..2]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;
    let client = |id: &str| {
        format!(
            "INSERT INTO oauth_clients (client_id, application_type, redirect_uris, grant_types, \
             response_types, scopes, contacts, created_at) \
             VALUES ('{id}', 'native', '[]', '[]', '[]', '', '[]', '2026-11-01T00:00:00.000Z');"
        )
    };
    let made = |id: &str, by: &str, at: &str| {
        format!(
            "INSERT INTO types (id, origin, created_by, definition, created_at, updated_at) \
             VALUES ('{id}', 'user', {by}, '{{}}', '{at}', '{at}');"
        )
    };
    let by_app = |grant: &str| format!(r#"'{{"kind":"app","id":"{grant}","name":"App"}}'"#);
    let by_key = |key: &str| format!(r#"'{{"kind":"key","id":"{key}","name":"Key"}}'"#);
    let local = r#"'{"kind":"local","id":"local","name":"Local command"}'"#;
    let batch = [
        client("client-a"),
        client("client-b"),
        "INSERT INTO owner (id, name, username, password, created_at, updated_at) \
         VALUES ('owner', 'Owner', 'owner', 'x', '2026-11-01T00:00:00.000Z', '2026-11-01T00:00:00.000Z');"
            .to_string(),
        "INSERT INTO oauth_consents (client_id, owner_id, grant_id, scopes, created_at, updated_at) VALUES \
         ('client-a', 'owner', 'grant-a', 'content:write', '2026-11-01T00:00:00.000Z', '2026-11-01T00:00:00.000Z'), \
         ('client-b', 'owner', 'grant-b', 'content:write', '2026-11-01T00:00:00.000Z', '2026-11-01T00:00:00.000Z');"
            .to_string(),
        "INSERT INTO api_keys (id, hash, label, source, oauth_client_id, permissions, type_permissions, \
         edge_permissions, extension_permissions, metadata_permissions, profile_permissions, created_at) \
         VALUES ('key-b', 'hash-b', 'B', 'b', 'client-b', '[]', '{}', '{}', '{}', '{}', '{}', \
         '2026-11-01T00:00:00.000Z'), ('key-owner', 'hash-o', 'O', 'o', NULL, '[]', '{}', '{}', '{}', \
         '{}', '{}', '2026-11-01T00:00:00.000Z'), ('key-through-a', 'hash-ta', 'TA', 'ta', NULL, '[]', \
         '{}', '{}', '{}', '{}', '{}', '2026-11-01T00:00:00.000Z'), ('key-through-b', 'hash-tb', 'TB', \
         'tb', NULL, '[]', '{}', '{}', '{}', '{}', '{}', '2026-11-01T00:00:00.000Z'), ('key-chained', \
         'hash-c', 'C', 'c', NULL, '[]', '{}', '{}', '{}', '{}', '{}', '2026-11-01T00:00:00.000Z'), \
         ('key-local', 'hash-l', 'L', 'l', NULL, '[]', '{}', '{}', '{}', '{}', '{}', \
         '2026-11-01T00:00:00.000Z'), ('key-of-local', 'hash-ol', 'OL', 'ol', NULL, '[]', '{}', '{}', \
         '{}', '{}', '{}', '2026-11-01T00:00:00.000Z'), ('key-of-unknown', 'hash-ou', 'OU', 'ou', NULL, \
         '[]', '{}', '{}', '{}', '{}', '{}', '2026-11-01T00:00:00.000Z'), ('key-ended-grant', 'hash-eg', \
         'EG', 'eg', NULL, '[]', '{}', '{}', '{}', '{}', '{}', '2026-11-01T00:00:00.000Z'), \
         ('key-unknown-grant', 'hash-ug', 'UG', 'ug', NULL, '[]', '{}', '{}', '{}', '{}', '{}', \
         '2026-11-01T00:00:00.000Z'), ('key-under-gone-app', 'hash-uga', 'UGA', 'uga', NULL, '[]', \
         '{}', '{}', '{}', '{}', '{}', '2026-11-01T00:00:00.000Z'), ('key-under-gone-owner', \
         'hash-ugo', 'UGO', 'ugo', NULL, '[]', '{}', '{}', '{}', '{}', '{}', \
         '2026-11-01T00:00:00.000Z'), ('key-under-gone-through', 'hash-ugt', 'UGT', 'ugt', NULL, \
         '[]', '{}', '{}', '{}', '{}', '{}', '2026-11-01T00:00:00.000Z'), ('key-under-gone-unknown', \
         'hash-ugu', 'UGU', 'ugu', NULL, '[]', '{}', '{}', '{}', '{}', '{}', \
         '2026-11-01T00:00:00.000Z');"
            .to_string(),
        "INSERT INTO audit_log (id, created_at, key_id, actor, action, kind, resource_type, \
         resource_id, details) VALUES \
         ('audit-1', '2026-11-01T00:00:00.000Z', 'token-a', '{\"kind\":\"app\",\"id\":\"grant-a\",\"name\":\"A\"}', \
         'key.create', 'access', 'key', 'key-through-a', '{\"owner_key\":true}'), \
         ('audit-2', '2026-11-01T00:00:00.000Z', 'key-b', '{\"kind\":\"key\",\"id\":\"key-b\",\"name\":\"B\"}', \
         'key.create', 'access', 'key', 'key-through-b', '{\"owner_key\":true}'), \
         ('audit-3', '2026-11-01T00:00:00.000Z', 'key-through-b', \
         '{\"kind\":\"key\",\"id\":\"key-through-b\",\"name\":\"TB\"}', \
         'key.create', 'access', 'key', 'key-chained', '{}'), \
         ('audit-4', '2026-11-01T00:00:00.000Z', 'key-owner', '{\"kind\":\"key\",\"id\":\"key-owner\",\"name\":\"O\"}', \
         'key.create', 'access', 'key', 'key-b', '{}'), \
         ('audit-5', '2026-11-01T00:00:00.000Z', NULL, '{\"kind\":\"local\",\"id\":\"local\",\"name\":\"Local\"}', \
         'key.create', 'access', 'key', 'key-local', '{}'), \
         ('audit-6', '2026-11-01T00:00:00.000Z', 'key-local', '{\"kind\":\"key\",\"id\":\"key-local\",\"name\":\"L\"}', \
         'key.create', 'access', 'key', 'key-of-local', '{}'), \
         ('audit-7', '2026-11-01T00:00:00.000Z', 'key-owner', '{\"kind\":\"key\",\"id\":\"key-owner\",\"name\":\"O\"}', \
         'key.create', 'access', 'key', 'key-of-unknown', '{}'), \
         ('audit-8', '2026-11-01T00:00:00.000Z', NULL, '{\"kind\":\"browser\",\"id\":\"s\",\"name\":\"Owner\"}', \
         'auth.grant.revoked', 'access', 'oauth_grant', 'client-c', '{\"grant_item_id\":\"grant-ended\"}'), \
         ('audit-9', '2026-11-01T00:00:00.000Z', 'token-c', '{\"kind\":\"app\",\"id\":\"grant-ended\",\"name\":\"C\"}', \
         'key.create', 'access', 'key', 'key-ended-grant', '{\"owner_key\":true}'), \
         ('audit-10', '2026-11-01T00:00:00.000Z', 'token-u', '{\"kind\":\"app\",\"id\":\"grant-unnamed\",\"name\":\"U\"}', \
         'key.create', 'access', 'key', 'key-unknown-grant', '{\"owner_key\":true}'), \
         ('audit-11', '2026-11-01T00:00:00.000Z', 'token-b', '{\"kind\":\"app\",\"id\":\"grant-b\",\"name\":\"B\"}', \
         'key.create', 'access', 'key', 'key-gone-app', '{}'), \
         ('audit-12', '2026-11-01T00:00:00.000Z', 'key-gone-app', '{\"kind\":\"key\",\"id\":\"key-gone-app\",\"name\":\"GA\"}', \
         'key.create', 'access', 'key', 'key-under-gone-app', '{}'), \
         ('audit-13', '2026-11-01T00:00:00.000Z', NULL, '{\"kind\":\"local\",\"id\":\"local\",\"name\":\"Local\"}', \
         'key.create', 'access', 'key', 'key-gone-owner', '{}'), \
         ('audit-14', '2026-11-01T00:00:00.000Z', 'key-gone-owner', '{\"kind\":\"key\",\"id\":\"key-gone-owner\",\"name\":\"GO\"}', \
         'key.create', 'access', 'key', 'key-under-gone-owner', '{}'), \
         ('audit-15', '2026-11-01T00:00:00.000Z', 'token-a', '{\"kind\":\"app\",\"id\":\"grant-a\",\"name\":\"A\"}', \
         'key.create', 'access', 'key', 'key-gone-through', '{\"owner_key\":true}'), \
         ('audit-16', '2026-11-01T00:00:00.000Z', 'key-gone-through', '{\"kind\":\"key\",\"id\":\"key-gone-through\",\"name\":\"GT\"}', \
         'key.create', 'access', 'key', 'key-under-gone-through', '{}'), \
         ('audit-17', '2026-11-01T00:00:00.000Z', 'key-gone-unknown', '{\"kind\":\"key\",\"id\":\"key-gone-unknown\",\"name\":\"GU\"}', \
         'key.create', 'access', 'key', 'key-under-gone-unknown', '{}');"
            .to_string(),
        made("app.alpha.setting", &by_app("grant-a"), "2026-11-02T00:00:00.000Z"),
        made("app.alpha.later", &by_app("grant-b"), "2026-11-03T00:00:00.000Z"),
        made("app.beta.setting", &by_key("key-b"), "2026-11-02T00:00:00.000Z"),
        made("app.beta.later", &by_app("grant-b"), "2026-11-03T00:00:00.000Z"),
        made("app.gamma.setting", &by_key("key-owner"), "2026-11-02T00:00:00.000Z"),
        made("app.delta.setting", local, "2026-11-02T00:00:00.000Z"),
        made("app.epsilon.setting", &by_app("grant-gone"), "2026-11-02T00:00:00.000Z"),
        made("app.zeta.setting", &by_key("key-owner"), "2026-11-01T00:00:00.000Z"),
        made("app.zeta.later", &by_app("grant-a"), "2026-11-03T00:00:00.000Z"),
        made("app.eta.setting", "NULL", "2026-11-02T00:00:00.000Z"),
        made("app.theta.setting", &by_key("key-gone"), "2026-11-02T00:00:00.000Z"),
        made("app.iota.setting", &by_key("key-through-a"), "2026-11-02T00:00:00.000Z"),
        made("app.kappa.setting", &by_key("key-chained"), "2026-11-02T00:00:00.000Z"),
        made("acme.widget", &by_app("grant-a"), "2026-11-02T00:00:00.000Z"),
    ]
    .concat();
    Connection::open(&place.file)
        .unwrap()
        .execute_batch(&batch)
        .unwrap();

    db_open(&options(&place.file, MIGRATIONS), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;

    assert_eq!(version_of(&place.file), super::migrate::latest(MIGRATIONS));
    let owner = |vendor: &str| (vendor.to_string(), None);
    let app = |vendor: &str, client: &str| (vendor.to_string(), Some(client.to_string()));
    assert_eq!(
        vendors_of(&place.file),
        [
            owner("app.alpha"),
            app("app.beta", "client-b"),
            owner("app.delta"),
            owner("app.epsilon"),
            owner("app.eta"),
            owner("app.gamma"),
            app("app.iota", "client-a"),
            app("app.kappa", "client-b"),
            owner("app.theta"),
            owner("app.zeta"),
        ]
    );

    let conn = Connection::open(&place.file).unwrap();
    let makers: Vec<(String, Option<String>, Option<String>, bool)> = conn
        .prepare(
            "SELECT id, oauth_client_id, made_by_client, maker_unknown FROM api_keys ORDER BY id",
        )
        .unwrap()
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    let key = |id: &str, client: Option<&str>, maker: Option<&str>, unknown: bool| {
        (
            id.to_string(),
            client.map(str::to_string),
            maker.map(str::to_string),
            unknown,
        )
    };
    assert_eq!(
        makers,
        [
            key("key-b", Some("client-b"), Some("client-b"), false),
            key("key-chained", None, Some("client-b"), false),
            key("key-ended-grant", None, Some("client-c"), false),
            key("key-local", None, None, false),
            key("key-of-local", None, None, false),
            key("key-of-unknown", None, None, true),
            key("key-owner", None, None, true),
            key("key-through-a", None, Some("client-a"), false),
            key("key-through-b", None, Some("client-b"), false),
            key("key-under-gone-app", None, Some("client-b"), false),
            key("key-under-gone-owner", None, None, false),
            key("key-under-gone-through", None, Some("client-a"), false),
            key("key-under-gone-unknown", None, None, true),
            key("key-unknown-grant", None, None, true),
        ]
    );
    assert!(!columns_of(&place.file, "api_keys").contains(&"app_made".to_string()));
    let before = backup_changes(&conn);
    conn.execute(
        "UPDATE app_vendors SET client_id = 'client-a' WHERE vendor = 'app.alpha'",
        [],
    )
    .unwrap();
    assert_eq!(backup_changes(&conn), before + 1);
}

#[tokio::test]
async fn upgrading_binds_each_vendor_to_the_software_id_its_holder_registered() {
    let place = folder();
    db_open(&options(&place.file, &MIGRATIONS[..26]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;
    let client = |id: &str, software: &str| {
        format!(
            "INSERT INTO oauth_clients (client_id, application_type, redirect_uris, grant_types, \
             response_types, scopes, contacts, software_id, created_at) \
             VALUES ('{id}', 'native', '[]', '[]', '[]', '', '[]', {software}, \
             '2026-11-01T00:00:00.000Z');"
        )
    };
    let held = |vendor: &str, by: &str| {
        format!(
            "INSERT INTO app_vendors (vendor, client_id, claimed_at) \
             VALUES ('{vendor}', {by}, '2026-11-01T00:00:00.000Z');"
        )
    };
    let batch = [
        client("named", "'dev.example.app'"),
        client("empty", "''"),
        client("unnamed", "NULL"),
        held("app.named", "'named'"),
        held("app.empty", "'empty'"),
        held("app.unnamed", "'unnamed'"),
        held("app.gone", "'removed'"),
        held("app.owners", "NULL"),
    ]
    .concat();
    Connection::open(&place.file)
        .unwrap()
        .execute_batch(&batch)
        .unwrap();

    db_open(&options(&place.file, MIGRATIONS), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;

    let conn = Connection::open(&place.file).unwrap();
    let bound: Vec<(String, Option<String>)> = conn
        .prepare("SELECT vendor, software_id FROM app_vendors ORDER BY vendor")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    let none = |vendor: &str| (vendor.to_string(), None);
    assert_eq!(
        bound,
        [
            none("app.empty"),
            none("app.gone"),
            ("app.named".to_string(), Some("dev.example.app".to_string())),
            none("app.owners"),
            none("app.unnamed"),
        ]
    );
}

#[tokio::test]
async fn a_database_at_schema_version_4_names_each_keys_maker_from_its_records_then_from_app_made()
{
    let place = folder();
    db_open(&options(&place.file, &MIGRATIONS[..4]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;
    let keyed = |id: &str, client: Option<&str>, app_made: bool| {
        format!(
            "INSERT INTO api_keys (id, hash, label, source, oauth_client_id, permissions, \
             type_permissions, edge_permissions, extension_permissions, metadata_permissions, \
             profile_permissions, created_at, app_made) VALUES ('{id}', '{id}', '{id}', '{id}', \
             {}, '[]', '{{}}', '{{}}', '{{}}', '{{}}', '{{}}', 'a', {});",
            client.map_or("NULL".to_string(), |client| format!("'{client}'")),
            i32::from(app_made)
        )
    };
    let made = |id: &str, actor: &str| {
        format!(
            "INSERT INTO audit_log (id, created_at, key_id, actor, action, kind, resource_type, \
             resource_id, details) VALUES ('audit-{id}', 'a', NULL, '{actor}', 'key.create', \
             'access', 'key', '{id}', '{{}}');"
        )
    };
    let local = r#"{"kind":"local","id":"local","name":"Local command"}"#;
    let app = r#"{"kind":"app","id":"grant-a","name":"A"}"#;
    let by_key = |id: &str| format!(r#"{{"kind":"key","id":"{id}","name":"{id}"}}"#);
    Connection::open(&place.file)
        .unwrap()
        .execute_batch(
            &[
                "INSERT INTO owner (id, name, username, password, created_at, updated_at) \
                 VALUES ('owner', 'Owner', 'owner', 'x', 'a', 'a'); \
                 INSERT INTO oauth_clients (client_id, application_type, redirect_uris, \
                 grant_types, response_types, scopes, contacts, created_at) \
                 VALUES ('client-a', 'native', '[]', '[]', '[]', '', '[]', 'a'); \
                 INSERT INTO oauth_consents (client_id, owner_id, grant_id, scopes, created_at, \
                 updated_at) VALUES ('client-a', 'owner', 'grant-a', 'content:write', 'a', 'a');"
                    .to_string(),
                keyed("apps-key", Some("client-a"), true),
                keyed("owner-no-trail", None, false),
                keyed("app-made-no-trail", None, true),
                keyed("app-made-by-local", None, true),
                made("app-made-by-local", local),
                keyed("owner-made-by-app", None, false),
                made("owner-made-by-app", app),
                keyed("app-made-by-app", None, true),
                made("app-made-by-app", app),
                keyed("child-of-owner-no-trail", None, false),
                made("child-of-owner-no-trail", &by_key("owner-no-trail")),
                keyed("child-of-app-made-no-trail", None, true),
                made("child-of-app-made-no-trail", &by_key("app-made-no-trail")),
            ]
            .concat(),
        )
        .unwrap();

    db_open(&options(&place.file, MIGRATIONS), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;

    assert_eq!(version_of(&place.file), super::migrate::latest(MIGRATIONS));
    assert!(!columns_of(&place.file, "api_keys").contains(&"app_made".to_string()));
    let makers: Vec<(String, Option<String>, bool)> = Connection::open(&place.file)
        .unwrap()
        .prepare("SELECT id, made_by_client, maker_unknown FROM api_keys ORDER BY id")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    let key = |id: &str, maker: Option<&str>, unknown: bool| {
        (id.to_string(), maker.map(str::to_string), unknown)
    };
    assert_eq!(
        makers,
        [
            key("app-made-by-app", Some("client-a"), false),
            key("app-made-by-local", None, false),
            key("app-made-no-trail", None, true),
            key("apps-key", Some("client-a"), false),
            key("child-of-app-made-no-trail", None, true),
            key("child-of-owner-no-trail", None, false),
            key("owner-made-by-app", Some("client-a"), false),
            key("owner-no-trail", None, false),
        ]
    );
}

#[tokio::test]
async fn a_database_at_schema_version_5_upgrades_through_6_keeping_its_keys_and_plugins_with_no_host()
 {
    let place = folder();
    db_open(&options(&place.file, &MIGRATIONS[..5]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;
    Connection::open(&place.file)
        .unwrap()
        .execute_batch(&format!(
            "INSERT INTO api_keys (id, hash, label, source, permissions, type_permissions, \
             edge_permissions, extension_permissions, metadata_permissions, profile_permissions, \
             created_at) VALUES ('rss-key', 'rss-key', 'RSS', 'rss', '[]', '{{}}', '{{}}', '{{}}', \
             '{{}}', '{{}}', 'a'); \
             INSERT INTO plugins (name, version, title, description, mark, maker, marfa, manifest, \
             edge_types, installed_at, updated_at, fingerprint) VALUES ('rss', '1.0.0', 'RSS', \
             'Feeds.', 'lucide:rss', 'Marfa', '0.0.1', '{{\"connector\":{{\"source\":\"rss\"}}}}', \
             '[]', 'a', 'a', '{}');",
            "0".repeat(64)
        ))
        .unwrap();

    db_open(&options(&place.file, &MIGRATIONS[..6]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;

    let conn = Connection::open(&place.file).unwrap();
    let version: u32 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 6);
    let key: (String, Option<String>) = conn
        .query_row(
            "SELECT source, made_by_host FROM api_keys WHERE id = 'rss-key'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(key, ("rss".to_string(), None));
    let counted = |table: &str| -> i64 {
        conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .unwrap()
    };
    assert_eq!(counted("plugins"), 1);
    assert_eq!(counted("plugin_connectors"), 0);
    assert_eq!(counted("connector_hosts"), 0);
    assert_eq!(counted("connector_host_links"), 0);
}

#[tokio::test]
async fn a_database_at_schema_version_6_upgrades_through_7_giving_each_plugin_connector_an_install()
{
    let place = folder();
    db_open(&options(&place.file, &MIGRATIONS[..6]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;
    Connection::open(&place.file)
        .unwrap()
        .execute_batch(
            "INSERT INTO plugins (name, version, title, description, mark, maker, marfa, manifest, \
             edge_types, installed_at, updated_at, fingerprint) VALUES ('rss', '1.0.0', 'RSS', \
             'Feeds.', 'lucide:rss', 'Marfa', '0.0.1', '{\"connector\":{\"source\":\"rss\"}}', \
             '[]', 'a', 'a', '0000000000000000000000000000000000000000000000000000000000000000'), ('atom', '1.0.0', 'Atom', 'Feeds.', 'lucide:rss', 'Marfa', \
             '0.0.1', '{\"connector\":{\"source\":\"atom\"}}', '[]', 'a', 'a', '0000000000000000000000000000000000000000000000000000000000000000'); \
             INSERT INTO plugin_connectors (plugin, source, created_at, updated_at) VALUES \
             ('rss', 'rss', 'a', 'a'), ('atom', 'atom', 'a', 'a');",
        )
        .unwrap();

    db_open(&options(&place.file, &MIGRATIONS[..7]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;

    let conn = Connection::open(&place.file).unwrap();
    let version: u32 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 7);
    let ids: Vec<Option<String>> = conn
        .prepare("SELECT id FROM plugin_connectors ORDER BY plugin")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(ids.len(), 2);
    assert!(
        ids.iter()
            .all(|id| id.as_ref().is_some_and(|id| id.len() == 32))
    );
    assert_ne!(ids[0], ids[1]);
    conn.execute(
        "INSERT INTO plugin_connector_settings (plugin, name, value, updated_at) \
         VALUES ('rss', 'feed', '\"x\"', 'a')",
        [],
    )
    .unwrap();
    conn.execute_batch(
        "PRAGMA foreign_keys = ON; DELETE FROM plugin_connectors WHERE plugin = 'rss';",
    )
    .unwrap();
    let left: i64 = conn
        .query_row(
            "SELECT count(*) FROM plugin_connector_settings",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn a_database_at_schema_version_7_upgrades_to_hold_mappings_that_go_with_their_plugin() {
    let place = folder();
    db_open(&options(&place.file, &MIGRATIONS[..7]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;
    let fingerprint = "0".repeat(64);
    Connection::open(&place.file)
        .unwrap()
        .execute(
            "INSERT INTO plugins (name, version, title, description, mark, maker, marfa, \
             manifest, edge_types, installed_at, updated_at, fingerprint) \
             VALUES ('tracker', '1.0.0', 'T', 'T.', 'lucide:bug', 'M', '0.0.1', \
             '{\"connector\":{\"source\":\"trk\",\"kinds\":[]}}', '[]', 'a', 'a', ?1)",
            [&fingerprint],
        )
        .unwrap();

    db_open(&options(&place.file, MIGRATIONS), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;

    assert_eq!(version_of(&place.file), super::migrate::latest(MIGRATIONS));
    let conn = Connection::open(&place.file).unwrap();
    conn.pragma_update(None, "foreign_keys", true).unwrap();
    let generation = |conn: &Connection| -> i64 {
        conn.query_row(
            "SELECT coalesce((SELECT value FROM read_only_generation), 0)",
            [],
            |row| row.get(0),
        )
        .unwrap()
    };
    let before = generation(&conn);
    conn.execute(
        "INSERT INTO connector_mappings (plugin, version, kinds, updated_at) \
         VALUES ('tracker', 1, '{}', 'a')",
        [],
    )
    .unwrap();
    assert_eq!(generation(&conn), before + 1);
    let orphan = conn.execute(
        "INSERT INTO connector_mappings (plugin, version, kinds, updated_at) \
         VALUES ('absent', 1, '{}', 'a')",
        [],
    );
    assert!(orphan.is_err(), "a mapping took a plugin no row holds");
    conn.execute("DELETE FROM plugins WHERE name = 'tracker'", [])
        .unwrap();
    let left: i64 = conn
        .query_row("SELECT count(*) FROM connector_mappings", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(left, 0);
    conn.execute(
        "INSERT INTO plugins (name, version, title, description, mark, maker, marfa, \
         manifest, edge_types, installed_at, updated_at, fingerprint) \
         VALUES ('tracker', '1.0.0', 'T', 'T.', 'lucide:bug', 'M', '0.0.1', '{}', '[]', 'a', 'a', ?1)",
        [&fingerprint],
    )
    .unwrap();
    let ask = |conn: &Connection| -> i64 {
        conn.query_row(
            "INSERT INTO connector_rewrites (plugin, version, kinds, requested_at) \
             VALUES ('tracker', 0, '[]', 'a') RETURNING number",
            [],
            |row| row.get(0),
        )
        .unwrap()
    };
    let first = ask(&conn);
    conn.execute("DELETE FROM connector_rewrites", []).unwrap();
    assert!(ask(&conn) > first, "a rewrite number was given again");
}

#[tokio::test]
async fn a_schema_9_database_upgrades_through_10_and_a_sign_in_goes_with_its_connector() {
    let place = folder();
    db_open(&options(&place.file, &MIGRATIONS[..9]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;
    Connection::open(&place.file)
        .unwrap()
        .execute_batch(
            "INSERT INTO plugins (name, version, title, description, mark, maker, marfa, manifest, \
             edge_types, installed_at, updated_at, fingerprint) VALUES ('rss', '1.0.0', 'RSS', \
             'Feeds.', 'lucide:rss', 'Marfa', '0.0.1', '{\"connector\":{\"source\":\"rss\"}}', \
             '[]', 'a', 'a', '0000000000000000000000000000000000000000000000000000000000000000'); \
             INSERT INTO plugin_connectors (plugin, source, created_at, updated_at, id) VALUES \
             ('rss', 'rss', 'a', 'a', 'install');",
        )
        .unwrap();

    db_open(&options(&place.file, &MIGRATIONS[..10]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;

    let conn = Connection::open(&place.file).unwrap();
    let version: u32 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 10);
    conn.execute(
        "INSERT INTO connector_sign_ins (plugin, id, install, state_hash, verifier, redirect_uri, \
         started_at, expires_at) VALUES ('rss', 'one', 'install', 'hash', 'sealed', 'r', 'a', 'b')",
        [],
    )
    .unwrap();
    conn.execute_batch(
        "PRAGMA foreign_keys = ON; DELETE FROM plugin_connectors WHERE plugin = 'rss';",
    )
    .unwrap();
    let left: i64 = conn
        .query_row("SELECT count(*) FROM connector_sign_ins", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn a_schema_10_database_upgrades_through_11_and_a_preview_goes_with_its_connector() {
    let place = folder();
    db_open(&options(&place.file, &MIGRATIONS[..10]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;
    Connection::open(&place.file)
        .unwrap()
        .execute_batch(
            "INSERT INTO plugins (name, version, title, description, mark, maker, marfa, manifest, \
             edge_types, installed_at, updated_at, fingerprint) VALUES ('rss', '1.0.0', 'RSS', \
             'Feeds.', 'lucide:rss', 'Marfa', '0.0.1', '{\"connector\":{\"source\":\"rss\"}}', \
             '[]', 'a', 'a', '0000000000000000000000000000000000000000000000000000000000000000'); \
             INSERT INTO plugin_connectors (plugin, source, created_at, updated_at, id) VALUES \
             ('rss', 'rss', 'a', 'a', 'install');",
        )
        .unwrap();

    db_open(&options(&place.file, &MIGRATIONS[..11]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;

    assert_eq!(version_of(&place.file), 11);
    let conn = Connection::open(&place.file).unwrap();
    let (paused, run_requested_at): (i64, Option<String>) = conn
        .query_row(
            "SELECT paused, run_requested_at FROM plugin_connectors WHERE plugin = 'rss'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!((paused, run_requested_at), (0, None));
    assert!(
        conn.execute("UPDATE plugin_connectors SET paused = 2", [])
            .is_err(),
        "paused took a value other than 0 or 1"
    );
    conn.execute(
        "INSERT INTO connector_previews (id, plugin, kind, status, created_at, expires_at) \
         VALUES ('one', 'rss', 'post', 'pending', 'a', 'b')",
        [],
    )
    .unwrap();
    conn.execute_batch(
        "PRAGMA foreign_keys = ON; DELETE FROM plugin_connectors WHERE plugin = 'rss';",
    )
    .unwrap();
    let left: i64 = conn
        .query_row("SELECT count(*) FROM connector_previews", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn a_schema_28_database_upgrades_through_29_with_no_interval_chosen_and_takes_only_one_a_connector_runs_at()
 {
    let place = folder();
    db_open(&options(&place.file, &MIGRATIONS[..28]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;
    Connection::open(&place.file)
        .unwrap()
        .execute_batch(
            "INSERT INTO plugins (name, version, title, description, mark, maker, marfa, manifest, \
             edge_types, installed_at, updated_at, fingerprint) VALUES ('rss', '1.0.0', 'RSS', \
             'Feeds.', 'lucide:rss', 'Marfa', '0.0.1', '{\"connector\":{\"source\":\"rss\"}}', \
             '[]', 'a', 'a', '0000000000000000000000000000000000000000000000000000000000000000'); \
             INSERT INTO plugin_connectors (plugin, source, created_at, updated_at, id) VALUES \
             ('rss', 'rss', 'a', 'a', 'install');",
        )
        .unwrap();

    db_open(&options(&place.file, &MIGRATIONS[..29]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;

    assert_eq!(version_of(&place.file), 29);
    let conn = Connection::open(&place.file).unwrap();
    let chosen: Option<i64> = conn
        .query_row(
            "SELECT run_every_minutes FROM plugin_connectors WHERE plugin = 'rss'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(chosen, None);
    for minutes in [5, 1440] {
        conn.execute(
            "UPDATE plugin_connectors SET run_every_minutes = ?1",
            [minutes],
        )
        .unwrap();
    }
    for minutes in [0, 4, 1441, -5] {
        assert!(
            conn.execute(
                "UPDATE plugin_connectors SET run_every_minutes = ?1",
                [minutes]
            )
            .is_err(),
            "run_every_minutes took {minutes}"
        );
    }
}

#[tokio::test]
async fn a_schema_11_database_upgrades_through_12_keeping_its_link_with_no_origin_port() {
    let place = folder();
    db_open(&options(&place.file, &MIGRATIONS[..11]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;
    Connection::open(&place.file)
        .unwrap()
        .execute(
            "INSERT INTO cloud_link (id, link_id, state, user_code, approval_url, expires_at, \
             interval_ms, started_at, sign_in_move) VALUES (1, 'link', 'linked', 'ABCD-1234', \
             'https://cloud.example/link', 'a', 5000, 'a', 'keep')",
            [],
        )
        .unwrap();

    db_open(&options(&place.file, &MIGRATIONS[..12]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;

    assert_eq!(version_of(&place.file), 12);
    let conn = Connection::open(&place.file).unwrap();
    let (link_id, origin_port): (String, Option<i64>) = conn
        .query_row(
            "SELECT link_id, origin_port FROM cloud_link WHERE id = 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!((link_id.as_str(), origin_port), ("link", None));
    for port in [0, 65536] {
        assert!(
            conn.execute("UPDATE cloud_link SET origin_port = ?1", [port])
                .is_err(),
            "origin_port took {port}"
        );
    }
    conn.execute("UPDATE cloud_link SET origin_port = 65535", [])
        .unwrap();
}

#[tokio::test]
async fn a_schema_12_database_upgrades_through_13_keeping_former_targets_that_go_with_their_plugin()
{
    let place = folder();
    db_open(&options(&place.file, &MIGRATIONS[..12]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;
    Connection::open(&place.file)
        .unwrap()
        .execute(
            "INSERT INTO plugins (name, version, title, description, mark, maker, marfa, \
             manifest, edge_types, installed_at, updated_at, fingerprint) \
             VALUES ('tracker', '1.0.0', 'T', 'T.', 'lucide:bug', 'M', '0.0.1', \
             '{\"connector\":{\"source\":\"trk\",\"kinds\":[]}}', '[]', 'a', 'a', ?1)",
            [&"0".repeat(64)],
        )
        .unwrap();

    db_open(&options(&place.file, &MIGRATIONS[..13]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;

    assert_eq!(version_of(&place.file), 13);
    let conn = Connection::open(&place.file).unwrap();
    conn.pragma_update(None, "foreign_keys", true).unwrap();
    let keep = |plugin: &str| {
        conn.execute(
            "INSERT INTO connector_former_targets (plugin, kind, type_id) \
             VALUES (?1, 'issue', 'user.ticket')",
            [plugin],
        )
    };
    keep("tracker").unwrap();
    assert!(
        keep("absent").is_err(),
        "a former target took a plugin no row holds"
    );
    conn.execute("DELETE FROM plugins WHERE name = 'tracker'", [])
        .unwrap();
    let left: i64 = conn
        .query_row("SELECT count(*) FROM connector_former_targets", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(left, 0);
}

#[tokio::test]
async fn a_schema_38_database_upgrades_through_39_leaving_purgeable_only_what_keys_of_its_source_wrote()
 {
    let place = folder();
    db_open(&options(&place.file, &MIGRATIONS[..38]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;
    let conn = Connection::open(&place.file).unwrap();
    for (id, source) in [("held", "rss"), ("claims", "mail")] {
        conn.execute(
            "INSERT INTO api_keys (id, hash, label, source, permissions, type_permissions, \
             edge_permissions, extension_permissions, metadata_permissions, profile_permissions, \
             created_at) VALUES (?1, ?1, ?1, ?2, '[]', '{}', '{}', '{}', '{}', '{}', 'a')",
            [id, source],
        )
        .unwrap();
    }
    conn.execute(
        "INSERT INTO api_key_sources (key_id, source, position) VALUES ('claims', 'rss', 0)",
        [],
    )
    .unwrap();
    type Wrote = Option<(&'static str, &'static str)>;
    // (id, source, current writer, earlier writers)
    let items: [(&str, &str, Wrote, &[Wrote]); 11] = [
        (
            "alone",
            "rss",
            Some(("key", "held")),
            &[Some(("key", "held"))],
        ),
        (
            "claimed",
            "rss",
            Some(("key", "claims")),
            &[Some(("key", "held"))],
        ),
        ("enriched", "rss", None, &[Some(("key", "held")), None]),
        (
            "edited",
            "rss",
            Some(("key", "held")),
            &[Some(("browser", "session"))],
        ),
        ("owners", "rss", Some(("browser", "session")), &[]),
        (
            "rotated",
            "rss",
            Some(("key", "held")),
            &[Some(("key", "reaped"))],
        ),
        ("elsewhere", "news", Some(("key", "held")), &[]),
        ("copy", "rss", Some(("key", "held")), &[]),
        ("asked", "rss", Some(("key", "held")), &[]),
        ("by app", "rss", Some(("app", "held")), &[]),
        (
            "thinned",
            "rss",
            Some(("key", "held")),
            &[Some(("key", "held")), Some(("key", "held"))],
        ),
    ];
    for (seq, (id, source, writer, earlier)) in (1_i64..).zip(items) {
        conn.execute(
            "INSERT INTO items (seq, id, type, state, tier, source, version, schema_version, \
             occurred_at, created_at, updated_at, last_activity_at, properties, writer_kind, \
             writer_id) VALUES (?1, ?2, 'core.note', 'trashed', 'library', ?3, ?4, 1, 'a', 'a', \
             'a', 'a', X'7B7D', ?5, ?6)",
            rusqlite::params![
                seq,
                id,
                source,
                i64::try_from(earlier.len()).unwrap() + 1,
                writer.map(|(kind, _)| kind),
                writer.map(|(_, by)| by)
            ],
        )
        .unwrap();
        for (version, by) in (1_i64..).zip(earlier) {
            conn.execute(
                "INSERT INTO item_versions (item_seq, version, id, properties, type, tier, \
                 occurred_at, writer_kind, writer_id, created_at) VALUES (?1, ?2, ?3, X'7B7D', \
                 'core.note', 'library', 'a', ?4, ?5, 'a')",
                rusqlite::params![
                    seq,
                    version,
                    id,
                    by.map(|(kind, _)| kind),
                    by.map(|(_, by)| by)
                ],
            )
            .unwrap();
        }
    }
    conn.execute_batch(
        "INSERT INTO item_tags (item_seq, tag, position) \
         SELECT seq, 'conflicted-copy', 0 FROM items WHERE id = 'copy'; \
         INSERT INTO asked_copies (item_seq, original_id) \
         SELECT seq, 'alone' FROM items WHERE id = 'asked';",
    )
    .unwrap();
    // A thinned history no longer names every writer.
    conn.execute(
        "DELETE FROM item_versions WHERE version = 1 AND item_seq = \
         (SELECT seq FROM items WHERE id = 'thinned')",
        [],
    )
    .unwrap();
    drop(conn);

    db_open(&options(&place.file, &MIGRATIONS[..39]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;

    assert_eq!(version_of(&place.file), 39);
    let conn = Connection::open(&place.file).unwrap();
    let alone: Vec<String> = conn
        .prepare("SELECT id FROM items WHERE only_source_wrote = 1 ORDER BY seq")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(alone, ["alone", "claimed", "enriched"]);
}

#[tokio::test]
async fn a_schema_40_database_upgrades_through_41_leaving_purgeable_nothing_another_writer_moved() {
    let place = folder();
    db_open(&options(&place.file, &MIGRATIONS[..40]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;
    let conn = Connection::open(&place.file).unwrap();
    for (id, source) in [("held", "rss"), ("claims", "mail"), ("cli", "cli")] {
        conn.execute(
            "INSERT INTO api_keys (id, hash, label, source, permissions, type_permissions, \
             edge_permissions, extension_permissions, metadata_permissions, profile_permissions, \
             created_at) VALUES (?1, ?1, ?1, ?2, '[]', '{}', '{}', '{}', '{}', '{}', 'a')",
            [id, source],
        )
        .unwrap();
    }
    conn.execute(
        "INSERT INTO api_key_sources (key_id, source, position) VALUES ('claims', 'rss', 0)",
        [],
    )
    .unwrap();
    type By = Option<(&'static str, &'static str)>;
    let again = Some(("key", "held"));
    // (id, source, flag, last state mover, binned by)
    let items: [(&str, &str, bool, By, By); 21] = [
        ("unmoved", "rss", true, None, None),
        ("own move", "rss", true, Some(("key", "held")), None),
        (
            "claimed move",
            "rss",
            true,
            Some(("key", "claims")),
            Some(("key", "claims")),
        ),
        ("restored", "rss", true, Some(("browser", "session")), None),
        (
            "binned",
            "rss",
            true,
            Some(("key", "held")),
            Some(("local", "local")),
        ),
        ("by app", "rss", true, Some(("app", "held")), None),
        ("gone key", "rss", true, Some(("key", "reaped")), None),
        ("elsewhere", "news", true, Some(("key", "held")), None),
        ("written", "rss", false, Some(("key", "held")), None),
        (
            "restored before",
            "rss",
            true,
            Some(("key", "held")),
            Some(("key", "held")),
        ),
        ("audited own", "rss", true, Some(("key", "held")), None),
        ("updated", "rss", true, Some(("key", "held")), None),
        ("bulk restored", "rss", true, again, again),
        ("bulk running", "rss", true, again, None),
        ("bulk waiting", "rss", true, again, None),
        ("bulk carried", "rss", true, again, None),
        ("bulk own", "rss", true, again, None),
        ("bulk tagged", "rss", true, again, None),
        ("set trashed", "rss", true, again, again),
        ("named trashed", "rss", true, again, again),
        ("own set", "rss", true, again, again),
    ];
    for (seq, (id, source, alone, moved, binned)) in (1_i64..).zip(items) {
        conn.execute(
            "INSERT INTO items (seq, id, type, state, tier, source, version, schema_version, \
             occurred_at, created_at, updated_at, last_activity_at, properties, writer_kind, \
             writer_id, only_source_wrote, state_writer_kind, state_writer_id, trashed_by_kind, \
             trashed_by_id) VALUES (?1, ?2, 'core.note', 'trashed', 'library', ?3, 1, 1, 'a', \
             'a', 'a', 'a', X'7B7D', 'key', 'held', ?4, ?5, ?6, ?7, ?8)",
            rusqlite::params![
                seq,
                id,
                source,
                alone,
                moved.map(|(kind, _)| kind),
                moved.map(|(_, by)| by),
                binned.map(|(kind, _)| kind),
                binned.map(|(_, by)| by)
            ],
        )
        .unwrap();
    }
    // (item, action, actor kind, actor id)
    let audited = [
        ("restored before", "item.restore", "browser", "session"),
        ("audited own", "item.transition", "key", "held"),
        ("audited own", "item.restore", "server", "server"),
        ("updated", "item.update", "browser", "session"),
    ];
    for (at, (item, action, kind, by)) in audited.into_iter().enumerate() {
        conn.execute(
            "INSERT INTO audit_log (id, created_at, actor, action, kind, resource_type, \
             resource_id) VALUES (?1, 'a', json_object('kind', ?2, 'id', ?3), ?4, 'data', \
             'item', ?5)",
            rusqlite::params![at.to_string(), kind, by, action, item],
        )
        .unwrap();
    }
    // (action, actor kind, actor id, items named)
    let sets = [
        ("items.trash", "browser", "session", "set trashed"),
        ("items.trash_named", "app", "grant", "named trashed"),
        ("items.trash", "key", "held", "own set"),
    ];
    for (at, (action, kind, by, item)) in sets.into_iter().enumerate() {
        conn.execute(
            "INSERT INTO audit_log (id, created_at, actor, action, kind, resource_type, details) \
             VALUES (?1, 'a', json_object('kind', ?2, 'id', ?3), ?4, 'data', ?4, \
             json_object('ids', json_array(?5), 'trashed', 1))",
            rusqlite::params![format!("set {at}"), kind, by, action, item],
        )
        .unwrap();
    }
    // (job, action, holding key or grant, id its ended result lists or none while it runs)
    let jobs = [
        ("ended", "transition", "key_id", Some("bulk restored")),
        ("running", "transition", "grant_id", None),
        ("own", "transition", "key_id", Some("bulk own")),
        ("tags", "update_tags", "key_id", Some("bulk tagged")),
    ];
    for (id, action, holder, listed) in jobs {
        let by = if id == "own" { "held" } else { "cli" };
        conn.execute(
            &format!(
                "INSERT INTO bulk_jobs (id, action, input, {holder}, status, matched, processed, \
                 succeeded, created_at, result) VALUES (?1, ?2, json_object('action', ?2), ?3, \
                 iif(?4 IS NULL, 'in_progress', 'completed'), 2, 1, 1, 'a', \
                 iif(?4 IS NULL, NULL, json_object('action', ?2, 'ids', json_array(?4))))"
            ),
            rusqlite::params![id, action, by, listed],
        )
        .unwrap();
    }
    for (position, item) in (0_i64..).zip(["bulk running", "bulk waiting"]) {
        conn.execute(
            "INSERT INTO bulk_job_items (job_id, position, item_id, version, state) \
             VALUES ('running', ?1, ?2, 1, 'trashed')",
            rusqlite::params![position, item],
        )
        .unwrap();
    }
    conn.execute(
        "INSERT INTO bulk_job_notes (job_id, kind, name) VALUES ('running', 'carried', 'bulk carried')",
        [],
    )
    .unwrap();
    drop(conn);

    db_open(&options(&place.file, &MIGRATIONS[..41]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;

    assert_eq!(version_of(&place.file), 41);
    let conn = Connection::open(&place.file).unwrap();
    let alone: Vec<String> = conn
        .prepare("SELECT id FROM items WHERE only_source_wrote = 1 ORDER BY seq")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    assert_eq!(
        alone,
        [
            "unmoved",
            "own move",
            "claimed move",
            "audited own",
            "updated",
            "bulk waiting",
            "bulk own",
            "bulk tagged",
            "own set"
        ]
    );
}

#[tokio::test]
async fn a_schema_45_database_upgrades_through_47_keeping_each_binned_item_from_when_it_went_there()
{
    for trusted_at in ["2026-01-03T00:00:00.000Z", "2999-01-01T00:00:00.000Z"] {
        let before = jiff::Timestamp::now().to_string();
        let kept_from = binned_through_schema_47(trusted_at).await;
        assert_eq!(kept_from["binned"], "2026-01-02T00:00:00.000Z");
        // With no recorded time, from the upgrade or, on a machine set back, the trusted time.
        let unrecorded = &kept_from["unrecorded"];
        if trusted_at > before.as_str() {
            assert_eq!(unrecorded, trusted_at);
        } else {
            assert!(unrecorded.as_str() >= &before[..19], "{unrecorded}");
            assert_eq!(unrecorded.len(), trusted_at.len());
        }
    }
}

async fn binned_through_schema_47(trusted_at: &str) -> HashMap<String, String> {
    let place = folder();
    db_open(&options(&place.file, &MIGRATIONS[..45]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;
    Connection::open(&place.file)
        .unwrap()
        .execute_batch(&format!(
            "INSERT INTO items (id, type, state, tier, source, version, schema_version, \
             occurred_at, created_at, updated_at, trashed_at, last_activity_at, properties) \
             VALUES ('binned', 'core.note', 'trashed', 'library', 's', 1, 0, 'a', 'a', 'a', \
             '2026-01-02T00:00:00.000Z', 'a', jsonb('{{}}')), \
             ('unrecorded', 'core.note', 'trashed', 'library', 's', 1, 0, 'a', 'a', 'a', \
             NULL, 'a', jsonb('{{}}')); \
             INSERT OR REPLACE INTO clock_trust (id, trusted_at) VALUES (1, '{trusted_at}'); \
             INSERT INTO settings (key, value) VALUES ('trash_retention_days', '7');"
        ))
        .unwrap();

    db_open(&options(&place.file, &MIGRATIONS[..47]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;

    assert_eq!(version_of(&place.file), 47);
    let conn = Connection::open(&place.file).unwrap();
    let cleared: i64 = conn
        .query_row("SELECT count(*) FROM cleared_settings", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(cleared, 0);
    conn.prepare(
        "SELECT id, COALESCE(retained_from, trashed_at) FROM items INDEXED BY items_bin_age \
         WHERE state = 'trashed'",
    )
    .unwrap()
    .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
    .unwrap()
    .collect::<rusqlite::Result<_>>()
    .unwrap()
}

#[tokio::test]
async fn a_schema_52_database_upgrades_through_53_keeping_the_fetch_settings_it_stored() {
    let place = folder();
    db_open(&options(&place.file, &MIGRATIONS[..52]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;
    Connection::open(&place.file)
        .unwrap()
        .execute_batch(
            "INSERT INTO settings (key, value) VALUES ('mcp_fetch_enabled', 'false'), \
             ('mcp_fetch_max_bytes', '1000'), ('trash_retention_days', '7'); \
             INSERT INTO cleared_settings (name, cleared_at) VALUES \
             ('mcp_fetch_timeout_seconds', 'then'), ('version_recent_days', 'then');",
        )
        .unwrap();

    let rows = |conn: &Connection, sql: &str| -> Vec<(String, String)> {
        conn.prepare(sql)
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    };
    // The second round is a file whose upgrade landed and whose version did not.
    for _ in 0..2 {
        db_open(&options(&place.file, &MIGRATIONS[..53]), Arc::default())
            .map_err(|f| f.message)
            .unwrap()
            .close()
            .await;
        assert_eq!(version_of(&place.file), 53);
        let conn = Connection::open(&place.file).unwrap();
        assert_eq!(
            rows(&conn, "SELECT key, value FROM settings ORDER BY key"),
            [
                ("file_fetch_enabled", "false"),
                ("file_fetch_max_bytes", "1000"),
                ("trash_retention_days", "7"),
            ]
            .map(|(key, value)| (key.to_string(), value.to_string()))
        );
        assert_eq!(
            rows(
                &conn,
                "SELECT name, cleared_at FROM cleared_settings ORDER BY name"
            ),
            ["file_fetch_timeout_seconds", "version_recent_days"]
                .map(|name| (name.to_string(), "then".to_string()))
        );
        conn.pragma_update(None, "user_version", 52).unwrap();
    }
}

#[tokio::test]
async fn a_schema_56_database_upgrades_through_57_with_what_no_backup_counted_left_to_back_up() {
    let place = folder();
    db_open(&options(&place.file, &MIGRATIONS[..56]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;
    let held = |conn: &Connection| -> (i64, i64) {
        conn.query_row("SELECT changes, backed_up FROM backup_state", [], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .unwrap()
    };
    let conn = Connection::open(&place.file).unwrap();
    conn.execute_batch(&format!(
        "INSERT INTO plugins (name, version, title, description, mark, maker, marfa, manifest, \
         edge_types, installed_at, updated_at, fingerprint) VALUES ('rss', '1.0.0', 'RSS', \
         'Feeds.', 'lucide:rss', 'Marfa', '0.0.1', '{{\"connector\":{{\"source\":\"rss\"}}}}', \
         '[]', 'a', 'a', '{}'); \
         INSERT INTO plugin_connectors (plugin, source, id, created_at, updated_at) \
         VALUES ('rss', 'rss', 'install', 'a', 'a'); \
         UPDATE backup_state SET backed_up = changes; \
         INSERT INTO plugin_connector_settings (plugin, name, value, updated_at) \
         VALUES ('rss', 'every', '30', 'a');",
        "0".repeat(64)
    ))
    .unwrap();
    let (changes, backed_up) = held(&conn);
    assert_eq!(
        changes, backed_up,
        "the witness: the setting was not counted"
    );
    drop(conn);

    db_open(&options(&place.file, &MIGRATIONS[..57]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;

    assert_eq!(version_of(&place.file), 57);
    let conn = Connection::open(&place.file).unwrap();
    let (upgraded, backed_up) = held(&conn);
    assert!(upgraded > backed_up);
    conn.execute_batch("UPDATE plugin_connector_settings SET value = '60'")
        .unwrap();
    assert!(held(&conn).0 > upgraded);
}

#[tokio::test]
async fn a_schema_53_database_upgrades_through_54_saying_no_restore_brought_a_state_it_held() {
    let place = folder();
    db_open(&options(&place.file, &MIGRATIONS[..53]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;
    Connection::open(&place.file)
        .unwrap()
        .execute(
            "INSERT INTO connector_states (source, state, problems, updated_at) \
             VALUES ('github', '{\"cursor\":1}', '{}', 'then')",
            [],
        )
        .unwrap();

    db_open(&options(&place.file, &MIGRATIONS[..54]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;

    assert_eq!(version_of(&place.file), 54);
    let conn = Connection::open(&place.file).unwrap();
    let held: (String, String, Option<String>, Option<i64>) = conn
        .query_row(
            "SELECT state, updated_at, restored_at, restored_event_id FROM connector_states",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(held, (r#"{"cursor":1}"#.into(), "then".into(), None, None));
    let marks = |set: &str| conn.execute(&format!("UPDATE connector_states SET {set}"), []);
    assert!(marks("restored_at = 'then'").is_err());
    assert!(marks("restored_event_id = 0").is_err());
    assert_eq!(marks("restored_at = 'then', restored_event_id = 0"), Ok(1));
}

#[tokio::test]
async fn a_schema_47_database_upgrades_through_48_holding_each_open_job_to_its_grants_scopes() {
    let place = folder();
    db_open(&options(&place.file, &MIGRATIONS[..47]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;
    let conn = Connection::open(&place.file).unwrap();
    conn.execute_batch(
        "INSERT INTO owner (id, name, username, password, created_at, updated_at) \
         VALUES ('owner', 'Owner', 'owner', 'x', 'a', 'a')",
    )
    .unwrap();
    for (name, scopes) in [
        ("sound", r#"["core.note:write","core.file:read"]"#),
        ("garbled", "core.note:write"),
    ] {
        conn.execute_batch(&format!(
            "INSERT INTO oauth_clients (client_id, application_type, redirect_uris, grant_types, \
             response_types, scopes, contacts, created_at) \
             VALUES ('client-{name}', 'native', '[]', '[]', '[]', '', '[]', 'a'); \
             INSERT INTO oauth_consents (client_id, owner_id, grant_id, scopes, created_at, \
             updated_at) VALUES ('client-{name}', 'owner', '{name}', '{scopes}', 'a', 'a');"
        ))
        .unwrap();
    }
    // (job, holder column, holder, status)
    for (job, column, holder, status) in [
        ("running", "grant_id", "sound", "in_progress"),
        ("waiting", "grant_id", "sound", "queued"),
        ("garbled", "grant_id", "garbled", "queued"),
        ("grant gone", "grant_id", "gone", "queued"),
        ("ended", "grant_id", "sound", "completed"),
        ("a key's", "key_id", "key", "in_progress"),
    ] {
        conn.execute(
            &format!(
                "INSERT INTO bulk_jobs (id, action, input, {column}, status, matched, created_at) \
                 VALUES (?1, 'purge', '{{}}', ?2, ?3, 1, 'a')"
            ),
            [job, holder, status],
        )
        .unwrap();
    }
    drop(conn);

    db_open(&options(&place.file, &MIGRATIONS[..48]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;

    assert_eq!(version_of(&place.file), 48);
    let conn = Connection::open(&place.file).unwrap();
    let held = |job: &str| -> Option<String> {
        conn.query_row(
            "SELECT held_scopes FROM bulk_jobs WHERE id = ?1",
            [job],
            |row| row.get(0),
        )
        .unwrap()
    };
    let grants = Some("core.note:write core.file:read".to_string());
    assert_eq!(held("running"), grants);
    assert_eq!(held("waiting"), grants);
    assert_eq!(held("garbled"), Some(String::new()));
    assert_eq!(held("grant gone"), Some(String::new()));
    assert_eq!(held("ended"), None);
    assert_eq!(held("a key's"), None);
}

#[tokio::test]
async fn a_schema_48_database_upgrades_through_49_naming_the_plugin_that_registered_each_edge_type()
{
    let place = folder();
    db_open(&options(&place.file, &MIGRATIONS[..48]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;
    let conn = Connection::open(&place.file).unwrap();
    let digest = "0".repeat(64);
    for (name, manifest, edge_types) in [
        (
            "rss",
            r#"{"connector":{}}"#,
            r#"["first","between","latest","alike"]"#,
        ),
        ("mail", r#"{"connector":{"sign_in":{}}}"#, r#"["first"]"#),
    ] {
        conn.execute(
            "INSERT INTO plugins (name, version, title, description, mark, maker, marfa, manifest, \
             edge_types, installed_at, updated_at, fingerprint) \
             VALUES (?1, '1.0.0', 'T', 'D', 'm', 'M', '0.0.1', ?2, ?3, ?1 || ' one', ?1 || ' three', ?4)",
            [name, manifest, edge_types, &digest],
        )
        .unwrap();
        conn.execute_batch(&format!(
            "INSERT INTO plugin_connectors (plugin, source, created_at, updated_at, id) \
             VALUES ('{name}', '{name}', 'a', 'a', '{name}'); \
             INSERT INTO connector_sign_in_refusals (plugin, reason, refused_at) \
             VALUES ('{name}', 'invalid_grant', 'a');"
        ))
        .unwrap();
    }
    for (id, plugin, at) in [
        ("1", "rss", "rss one"),
        ("2", "rss", "rss two"),
        ("3", "gone", "gone one"),
    ] {
        conn.execute(
            "INSERT INTO audit_log (id, created_at, action, kind, resource_type, resource_id) \
             VALUES (?1, ?3, 'plugin.install', 'data', 'plugin', ?2)",
            [id, plugin, at],
        )
        .unwrap();
    }
    for (id, at) in [
        ("first", "rss one"),
        ("between", "rss two"),
        ("latest", "rss three"),
        ("removed", "gone one"),
        ("alike", "a person"),
    ] {
        conn.execute(
            "INSERT INTO edge_types (id, definition, created_at, updated_at) \
             VALUES (?1, '{}', ?2, ?2)",
            [id, at],
        )
        .unwrap();
    }
    drop(conn);

    db_open(&options(&place.file, &MIGRATIONS[..49]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;

    assert_eq!(version_of(&place.file), 49);
    let conn = Connection::open(&place.file).unwrap();
    for (id, plugin) in [
        ("first", Some("rss")),
        ("between", Some("rss")),
        ("latest", Some("rss")),
        ("removed", Some("gone")),
        ("alike", None),
    ] {
        let held: Option<String> = conn
            .query_row(
                "SELECT plugin_name FROM edge_types WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(held.as_deref(), plugin, "{id}");
    }
    let refused: Vec<String> = conn
        .prepare("SELECT plugin FROM connector_sign_in_refusals")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(|name| name.unwrap())
        .collect();
    assert_eq!(refused, ["mail"]);
}

#[tokio::test]
async fn a_schema_47_database_upgrades_through_48_moving_what_each_app_made_key_kept_to_its_id() {
    const BEFORE: &str = "2026-12-01T09:00:00.000Z";
    const MADE: &str = "2026-12-01T09:00:00.001Z";
    const AFTER: &str = "2026-12-02T08:00:00.000Z";
    const PLAIN: &str = "01a2b194-0fc0-7259-9d7e-000000000001";
    const CASED: &str = "01a2b194-0fc0-7259-9d7e-000000000002";
    const RENEWED: &str = "01a2b194-0fc0-7259-9d7e-000000000003";
    const REVOKED: &str = "01a2b194-0fc0-7259-9d7e-000000000004";
    const OWNERS: &str = "01a2b194-0fc0-7259-9d7e-000000000005";
    const GONE: &str = "01a2b194-0fc0-7259-9d7e-000000000006";
    let place = folder();
    db_open(&options(&place.file, &MIGRATIONS[..47]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;
    let conn = Connection::open(&place.file).unwrap();
    // (key, its source, the app that made it, made, revoked)
    for (id, source, client, made, revoked) in [
        (PLAIN, "phone", Some("client"), MADE, None),
        (CASED, "Phone", Some("client"), MADE, None),
        (REVOKED, "renewed", Some("client"), BEFORE, Some(MADE)),
        (RENEWED, "renewed", Some("client"), MADE, None),
        (OWNERS, "owners", None, BEFORE, None),
        ("names the owner's", OWNERS, Some("client"), BEFORE, None),
        ("names one gone", GONE, Some("client"), BEFORE, None),
        ("names an app's", PLAIN, Some("client"), BEFORE, None),
        ("names local", "local", Some("client"), BEFORE, None),
        ("names a session", "owner:1", Some("client"), BEFORE, None),
    ] {
        conn.execute(
            "INSERT INTO api_keys (id, hash, label, source, oauth_client_id, permissions, \
             type_permissions, edge_permissions, extension_permissions, metadata_permissions, \
             profile_permissions, created_at, revoked_at) \
             VALUES (?1, ?1, ?1, ?2, ?3, '[]', '{}', '{}', '{}', '{}', '{}', ?4, ?5)",
            rusqlite::params![id, source, client, made, revoked],
        )
        .unwrap();
    }
    // (what, whose, when, whose after the upgrade)
    let kept = [
        ("its first", "phone", MADE, Some(PLAIN)),
        (
            "from a key whose row is gone",
            "phone",
            BEFORE,
            Some("phone"),
        ),
        ("in another case", "Phone", AFTER, Some(CASED)),
        ("from a revoked key", "renewed", BEFORE, Some("renewed")),
        (
            "after the source was freed",
            "renewed",
            AFTER,
            Some(RENEWED),
        ),
        ("an owner's", OWNERS, AFTER, Some(OWNERS)),
        ("a gone key's", GONE, AFTER, Some(GONE)),
        ("local", "local", AFTER, Some("local")),
        ("a session's", "owner:1", AFTER, Some("owner:1")),
        ("both", "phone", AFTER, Some(PLAIN)),
        ("both", PLAIN, AFTER, None),
    ];
    for (what, whose, at, _) in kept {
        conn.execute(
            "INSERT OR IGNORE INTO blobs (hash, mime_type, size_bytes, recorded_at) \
             VALUES (?1, 'a/b', 1, ?2)",
            [what, at],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO blob_proofs (hash, holder) VALUES (?1, ?2)",
            [what, whose],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO idempotency_records (credential, idempotency_key, fingerprint, contract, \
             state, created_at) VALUES (?2, ?1, ?2, 1, 'complete', ?3)",
            [what, whose, at],
        )
        .unwrap();
    }
    drop(conn);

    db_open(&options(&place.file, &MIGRATIONS[..48]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;

    let conn = Connection::open(&place.file).unwrap();
    let rows = |query: &str| -> Vec<(String, String)> {
        let mut rows: Vec<(String, String)> = conn
            .prepare(query)
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        rows.sort();
        rows
    };
    let expected = |named: fn(&str, &str) -> String| {
        let mut rows: Vec<(String, String)> = kept
            .iter()
            .filter_map(|(what, whose, _, after)| {
                Some((named(what, whose), after.as_ref()?.to_string()))
            })
            .collect();
        rows.sort();
        rows
    };
    assert_eq!(
        rows("SELECT hash, holder FROM blob_proofs"),
        expected(|what, _| what.to_string())
    );
    assert_eq!(
        rows(
            "SELECT idempotency_key || ' by ' || fingerprint, credential FROM idempotency_records"
        ),
        expected(|what, whose| format!("{what} by {whose}"))
    );
}

#[tokio::test]
async fn a_schema_49_database_upgrades_through_50_with_one_registration_for_each_source() {
    let place = folder();
    db_open(&options(&place.file, &MIGRATIONS[..49]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;
    let conn = Connection::open(&place.file).unwrap();
    conn.execute(
        "INSERT INTO connector_hosts (id, name, created_at, updated_at) \
         VALUES ('host', 'Studio', 'a', 'a')",
        [],
    )
    .unwrap();
    for (plugin, assigned_to) in [("github", Some("host")), ("rss", None)] {
        conn.execute(
            "INSERT INTO plugins (name, version, title, description, mark, maker, marfa, \
             manifest, edge_types, installed_at, updated_at, fingerprint) \
             VALUES (?1, '1.0.0', ?1, 'Feeds.', 'lucide:rss', 'Marfa', '0.0.1', '{}', '[]', 'a', \
             'a', ?2)",
            [plugin, &"0".repeat(64)],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO plugin_connectors (plugin, source, host_id, created_at, updated_at) \
             VALUES (?1, ?1, ?2, 'a', 'b')",
            rusqlite::params![plugin, assigned_to],
        )
        .unwrap();
    }
    // (registration, source, who minted its key, whether the key's row and its audit entry stand)
    let host = Some("host");
    for (n, (id, source, minted_by, row, audited)) in [
        ("github 1", "github", host, false, true),
        ("github 2", "github", host, true, true),
        ("github 3", "github", host, true, true),
        ("rss by hand", "rss", None, false, true),
        ("rss 1", "rss", host, true, true),
        ("rss 2", "rss", host, true, true),
        ("mail by hand", "mail", None, true, true),
        ("unknown", "unknown", None, false, false),
    ]
    .into_iter()
    .enumerate()
    {
        let day = format!("2026-12-{:02}", n + 1);
        if row {
            conn.execute(
                "INSERT INTO api_keys (id, hash, label, source, made_by_host, permissions, \
                 type_permissions, edge_permissions, extension_permissions, \
                 metadata_permissions, profile_permissions, created_at, revoked_at) \
                 VALUES (?1, ?1, ?1, ?2, ?3, '[]', '{}', '{}', '{}', '{}', '{}', ?4, ?4)",
                rusqlite::params![id, source, minted_by, day],
            )
            .unwrap();
        }
        if audited {
            let details = serde_json::json!({ "actor": "local:process", "host": minted_by });
            conn.execute(
                "INSERT INTO audit_log (id, created_at, action, kind, resource_type, resource_id, \
                 details) VALUES (?1, ?2, 'key.create', 'access', 'key', ?1, ?3)",
                rusqlite::params![id, day, details.to_string()],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO connectors (id, key_id, source, name, read_only_types, registered_at, \
             updated_at) VALUES (?1, ?1, ?2, ?1, '[]', ?3, ?3)",
            [id, source, &day],
        )
        .unwrap();
        // The clock ran years ahead while the second one reported.
        let reported = if id == "github 2" { "2028-01-01" } else { &day };
        for run in 0..if source == "github" { 60 } else { 20 } {
            conn.execute(
                "INSERT INTO connector_runs (id, connector_id, outcome, started_at, finished_at, \
                 reported_at) VALUES (?1, ?2, 'failed', ?3, ?3, ?3)",
                [
                    &format!("{id} run {run:02}"),
                    id,
                    &format!("{reported}T{:02}:{:02}:00.000Z", run / 10, run % 10),
                ],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO connector_holds (connector_id, process, expires_at) VALUES (?1, 'p', ?2)",
            [id, &day],
        )
        .unwrap();
    }
    for (source, bound_to) in [
        ("github", "github 2"),
        ("rss", "rss 2"),
        ("mail", "mail by hand"),
    ] {
        conn.execute_batch(&format!(
            "INSERT INTO inbound_sources (source, connector_id) VALUES ('{source}', '{bound_to}'); \
             INSERT INTO inbound_endpoints (id, source, token_hash, token_last4, created_at) \
             VALUES ('{source} endpoint', '{source}', '{hash}', 'abcd', 'a'); \
             INSERT INTO inbound_deliveries (id, endpoint_id, source, received_at, method, query, \
             headers, size, sha256, charge) VALUES ('{source} delivery', '{source} endpoint', \
             '{source}', 'a', 'POST', '', '[]', 1, '{hash}', 1); \
             INSERT INTO inbound_bodies (delivery_seq, body) VALUES (last_insert_rowid(), x'00'); \
             INSERT INTO connector_states (source, state, problems, updated_at) \
             VALUES ('{source}', '{{}}', '{{\"quota\":\"spent\"}}', 'a');",
            hash = format!("{source:0>64}"),
        ))
        .unwrap();
    }
    drop(conn);

    db_open(&options(&place.file, &MIGRATIONS[..50]), Arc::default())
        .map_err(|f| f.message)
        .unwrap()
        .close()
        .await;

    assert_eq!(version_of(&place.file), 50);
    let conn = Connection::open(&place.file).unwrap();
    let texts = |query: &str| -> Vec<String> {
        conn.prepare(query)
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    };
    assert_eq!(
        texts("SELECT plugin || ' ' || ifnull(expected_from, '') FROM plugin_connectors"),
        ["github b", "rss "]
    );
    let kept = ["github 3", "rss 2", "unknown"];
    assert_eq!(texts("SELECT id FROM connectors ORDER BY source"), kept);
    assert_eq!(
        texts("SELECT connector_id FROM connector_holds ORDER BY connector_id"),
        kept
    );
    assert_eq!(
        texts("SELECT source || ' by ' || connector_id FROM inbound_sources ORDER BY source"),
        ["github by github 3", "rss by rss 2", "unknown by unknown"]
    );
    for (table, of) in [
        ("inbound_endpoints", "id"),
        ("inbound_deliveries", "endpoint_id"),
        (
            "inbound_bodies JOIN inbound_deliveries ON seq = delivery_seq",
            "endpoint_id",
        ),
    ] {
        assert_eq!(
            texts(&format!("SELECT {of} FROM {table} ORDER BY 1")),
            ["github endpoint", "rss endpoint"],
            "{table}"
        );
    }
    assert_eq!(
        texts("SELECT source FROM connector_states ORDER BY source"),
        ["github", "mail", "rss"]
    );
    let runs = |connector: &str| {
        texts(&format!(
            "SELECT id FROM connector_runs WHERE connector_id = '{connector}' \
             ORDER BY seq DESC"
        ))
    };
    let github = runs("github 3");
    assert_eq!(github.len(), 100);
    assert_eq!(github[0], "github 3 run 59");
    assert_eq!(github[60], "github 2 run 59");
    assert_eq!(github[99], "github 2 run 20");
    let rss = runs("rss 2");
    assert_eq!(rss.len(), 40);
    assert_eq!((&*rss[0], &*rss[20]), ("rss 2 run 19", "rss 1 run 19"));
    assert_eq!(runs("unknown").len(), 20);
    assert_eq!(texts("SELECT id FROM connector_runs").len(), 160);
    assert!(
        conn.execute(
            "INSERT INTO connectors (id, key_id, source, name, read_only_types, registered_at, \
             updated_at) VALUES ('next', 'next', 'github', 'next', '[]', 'a', 'a')",
            [],
        )
        .is_err()
    );
}
