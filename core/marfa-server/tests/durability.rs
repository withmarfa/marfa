//! A start that is killed leaves a database the next start accepts whole.

use std::io::{BufRead, BufReader};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::RecvTimeoutError;
use std::thread;
use std::time::{Duration, Instant};

use rusqlite::Connection;
use tempfile::TempDir;

const KILLS: u64 = 48;
/// A new database file holds one page until a checkpoint moves the schema into it.
const PAGE: u64 = 4096;
const HANG: Duration = Duration::from_secs(30);

fn program(dir: &Path) -> Command {
    let control = dir.canonicalize().unwrap().join("control").join("s.sock");
    let mut command = Command::new(env!("CARGO_BIN_EXE_marfa-server"));
    command
        .env_clear()
        .env("MARFA_PORT", "0")
        .env("MARFA_LISTEN_HOST", "127.0.0.1")
        .env("MARFA_DATABASE_PATH", dir.join("marfa.db"))
        .env("MARFA_BLOB_PATH", dir.join("blobs"))
        .env("MARFA_CONTROL_SOCKET", control)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    command
}

/// Has the kernel kill the program inside the first write that takes a file past `bytes`, so a
/// kill lands at the same point of a start however fast the machine is.
fn kill_at_a_file_of(command: &mut Command, bytes: u64) {
    let size = libc::rlimit {
        rlim_cur: bytes,
        rlim_max: bytes,
    };
    let no_core = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: the closure allocates nothing and calls only async-signal-safe functions.
    unsafe {
        command.pre_exec(move || {
            // An ignored signal survives `exec`, and the write would fail instead.
            if libc::signal(libc::SIGXFSZ, libc::SIG_DFL) == libc::SIG_ERR
                || libc::setrlimit(libc::RLIMIT_CORE, &no_core) != 0
                || libc::setrlimit(libc::RLIMIT_FSIZE, &size) != 0
            {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// Whether the program printed that it listens, or ended without doing so.
fn listens(child: &mut Child) -> bool {
    let stdout = child.stdout.take().unwrap();
    let (found, heard) = std::sync::mpsc::channel();
    thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if line.contains("listening on port") {
                let _ = found.send(());
                return;
            }
        }
    });
    match heard.recv_timeout(HANG) {
        Ok(()) => true,
        Err(RecvTimeoutError::Disconnected) => false,
        Err(RecvTimeoutError::Timeout) => {
            stop(child);
            panic!("the start neither listened nor ended");
        }
    }
}

/// Read from a copy, so that recovering the log changes nothing in the folder under test.
fn shape(file: &Path) -> (String, i64) {
    let copy = TempDir::new().unwrap();
    let kept = copy.path().join("marfa.db");
    std::fs::copy(file, &kept).unwrap();
    let mut log = file.as_os_str().to_owned();
    log.push("-wal");
    if Path::new(&log).exists() {
        std::fs::copy(&log, copy.path().join("marfa.db-wal")).unwrap();
    }
    let db = Connection::open(kept).unwrap();
    let checked: String = db
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .unwrap();
    let tables = db
        .query_row(
            "SELECT count(*) FROM sqlite_schema WHERE type = 'table'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    (checked, tables)
}

fn stop(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn length(file: &Path) -> u64 {
    std::fs::metadata(file).map_or(0, |found| found.len())
}

/// What a start that was left to finish makes.
struct Whole {
    tables: i64,
    bytes: u64,
}

fn whole_start() -> Whole {
    let dir = TempDir::new().unwrap();
    let mut reference = program(dir.path()).spawn().unwrap();
    assert!(listens(&mut reference));
    stop(&mut reference);
    let file = dir.path().join("marfa.db");
    let (_, tables) = shape(&file);
    assert!(tables > 0);
    let bytes = length(&file);
    assert!(bytes > PAGE);
    Whole { tables, bytes }
}

/// Starts under a file size limit, and says whether it got as far as listening. One that did not
/// was killed by the limit and by nothing else.
fn starts_under(dir: &Path, limit: u64) -> bool {
    let mut command = program(dir);
    kill_at_a_file_of(&mut command, limit);
    let mut first = command.spawn().unwrap();
    if listens(&mut first) {
        stop(&mut first);
        return true;
    }
    let ended = first.wait().unwrap();
    assert_eq!(
        ended.signal(),
        Some(libc::SIGXFSZ),
        "the start limited to {limit} bytes ended another way: {ended}"
    );
    false
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Left {
    NoDatabase,
    /// A database with no table, and how long its log is.
    NoTables(u64),
    EveryTable,
}

/// What a killed start left: never some of the tables.
fn left(dir: &Path, whole: &Whole) -> Left {
    let file = dir.join("marfa.db");
    if length(&file) == 0 {
        return Left::NoDatabase;
    }
    match shape(&file).1 {
        0 => Left::NoTables(length(&dir.join("marfa.db-wal"))),
        found if found == whole.tables => Left::EveryTable,
        found => panic!("a kill left {found} of {} tables", whole.tables),
    }
}

fn the_next_start_accepts(dir: &Path, whole: &Whole, kill: &str) {
    let started = Instant::now();
    let mut second = program(dir).spawn().unwrap();
    assert!(
        listens(&mut second),
        "the start after a kill {kill} did not listen"
    );
    assert!(started.elapsed() < HANG);
    stop(&mut second);
    let (checked, tables) = shape(&dir.join("marfa.db"));
    assert_eq!(checked, "ok", "after a kill {kill}");
    assert_eq!(tables, whole.tables, "after a kill {kill}");
}

// The kills are split between four tests, so that each ends well within the time a test may
// take on a slow runner.
#[test]
fn a_kill_in_the_first_quarter_of_the_schemas_writes_leaves_a_database_the_next_start_accepts() {
    kills_in_a_quarter(0);
}

#[test]
fn a_kill_in_the_second_quarter_of_the_schemas_writes_leaves_a_database_the_next_start_accepts() {
    kills_in_a_quarter(1);
}

#[test]
fn a_kill_in_the_third_quarter_of_the_schemas_writes_leaves_a_database_the_next_start_accepts() {
    kills_in_a_quarter(2);
}

#[test]
fn a_kill_in_the_last_quarter_of_the_schemas_writes_leaves_a_database_the_next_start_accepts() {
    kills_in_a_quarter(3);
}

fn kills_in_a_quarter(quarter: u64) {
    let whole = whole_start();
    let mut inside_the_schema = 0;
    for kill in quarter * KILLS / 4..(quarter + 1) * KILLS / 4 {
        let dir = TempDir::new().unwrap();
        // The log that commits the schema is longer than the file it becomes, so every one of
        // these limits is reached.
        let limit = whole.bytes * kill / KILLS;
        assert!(
            !starts_under(dir.path(), limit),
            "no kill: the start limited to {limit} bytes listened"
        );
        if matches!(left(dir.path(), &whole), Left::NoTables(log) if log > 0) {
            inside_the_schema += 1;
        }
        the_next_start_accepts(dir.path(), &whole, &format!("at {limit} bytes"));
    }
    assert!(
        inside_the_schema > 0,
        "no kill landed while the schema was being written, so none tested the migration"
    );
}

#[test]
fn a_kill_at_or_after_the_schemas_commit_leaves_a_database_the_next_start_accepts_whole() {
    let whole = whole_start();

    // Halves in on the shortest limit a start gets through, so the last kills fall in the last
    // writes that a limit can stop.
    let (mut killed, mut listened) = (whole.bytes, 4 * whole.bytes);
    while listened - killed > PAGE {
        let limit = killed + (listened - killed) / 2;
        let dir = TempDir::new().unwrap();
        if starts_under(dir.path(), limit) {
            assert_eq!(left(dir.path(), &whole), Left::EveryTable);
            listened = limit;
        } else {
            left(dir.path(), &whole);
            killed = limit;
        }
        the_next_start_accepts(dir.path(), &whole, &format!("at {limit} bytes"));
    }
    assert!(
        killed > whole.bytes && listened < 4 * whole.bytes,
        "no limit parted a killed start from one that listened"
    );

    // No limit stops what follows the commit in a smaller file, so the server is watched, and
    // killed once the checkpoint has begun to write the schema into the database file.
    for _ in 0..4 {
        let dir = TempDir::new().unwrap();
        let file = dir.path().join("marfa.db");
        let mut first = program(dir.path()).spawn().unwrap();
        let spawned = Instant::now();
        while length(&file) <= PAGE {
            if first.try_wait().unwrap().is_some() || spawned.elapsed() > HANG {
                stop(&mut first);
                panic!("the start never wrote its schema into the database file");
            }
            thread::sleep(Duration::from_micros(100));
        }
        stop(&mut first);
        assert_eq!(left(dir.path(), &whole), Left::EveryTable);
        the_next_start_accepts(dir.path(), &whole, "once the checkpoint began");
    }
}
