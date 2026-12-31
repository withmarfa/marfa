use std::fs::File;
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use marfa_rules::server_log::{UpgradeRefusal, UpgradeStep, upgraded};
use marfa_rules::update_record::Folder as UpdateRecord;
use marfa_rules::whole_day::{OWN_DAY, own_day};
use rusqlite::functions::FunctionFlags;
use rusqlite::{Connection, ErrorCode, OpenFlags, OptionalExtension};

use super::migrate::{self, Migration, Standing};
use super::progress::Reporter;
use super::volume;
use crate::app::faults::{Faults, Volume};
use crate::app::instance;
use crate::failure::Failure;
use crate::server_lock::{self, Untaken};
use crate::settings::DatabasePath;
use crate::settings::registry::{DISK_RESERVE_BYTES, Seeds, Snapshot};
use crate::settings::sealed::Sealer;

const HEADER: &[u8; 16] = b"SQLite format 3\0";
/// What the log is cut back to once a checkpoint has moved it into the file.
const JOURNAL_SIZE_LIMIT: i64 = 64 * 1024 * 1024;
/// Each checkpoint syncs the log and the file in full, so they come about every 32 MiB of log.
const AUTOCHECKPOINT_PAGES: i64 = 8192;
const WRITER_STATEMENTS: usize = 128;

#[derive(Debug)]
pub struct Options {
    pub path: DatabasePath,
    pub write_wait: Duration,
    pub readers: usize,
    pub migrations: &'static [Migration],
    pub reserve: u64,
    pub upgrade_marks: Option<UpdateRecord>,
    pub upgrade_report: Duration,
    pub sealer: Arc<Sealer>,
}

pub const BEFORE_UPGRADE: &str = ".before-upgrade";

fn partial_copy(path: &Path) -> PathBuf {
    sibling(path, &format!("{BEFORE_UPGRADE}.partial"))
}

pub const SERVER_LOCK: &str = ".server-lock";

pub struct Opened {
    pub writer: Connection,
    pub readers: Vec<Connection>,
    pub lock: Option<File>,
}

enum Target {
    File(PathBuf),
    Uri(String),
    Memory(String),
}

impl Target {
    fn of(path: &DatabasePath) -> Target {
        match path {
            DatabasePath::File(path) => Target::File(path.clone()),
            DatabasePath::Uri(uri) => Target::Uri(uri.clone()),
            DatabasePath::Memory => {
                Target::Memory(format!("file:/marfa-{}?vfs=memdb", uuid::Uuid::now_v7()))
            }
        }
    }

    fn label(&self) -> String {
        match self {
            Target::File(path) => path.display().to_string(),
            Target::Uri(uri) => uri.clone(),
            Target::Memory(_) => "the in-memory database".to_string(),
        }
    }

    fn open(&self, flags: OpenFlags) -> rusqlite::Result<Connection> {
        let flags = flags | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_URI;
        match self {
            Target::File(path) => Connection::open_with_flags(path, flags),
            Target::Uri(uri) | Target::Memory(uri) => Connection::open_with_flags(uri, flags),
        }
    }
}

fn file_uri(path: &Path, query: &str) -> String {
    let mut uri = String::from("file:");
    for &byte in path.as_os_str().as_bytes() {
        match byte {
            b'%' | b'?' | b'#' | 0x80.. => uri.push_str(&format!("%{byte:02X}")),
            _ => uri.push(byte as char),
        }
    }
    uri.push('?');
    uri.push_str(query);
    uri
}

fn has_side_file(path: &Path, suffix: &str) -> bool {
    std::fs::metadata(sibling(path, suffix)).is_ok_and(|meta| meta.len() > 0)
}

fn is_busy(error: &rusqlite::Error) -> bool {
    matches!(
        error.sqlite_error_code(),
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
    )
}

fn refused_open(label: &str, error: rusqlite::Error) -> Failure {
    if is_busy(&error) {
        return Failure::start(format!("{label} is locked by another process"));
    }
    match error.sqlite_error_code() {
        Some(ErrorCode::NotADatabase) => Failure::start(format!("{label} is not a database")),
        _ => Failure::start(format!("{label} could not be opened: {error}")),
    }
}

#[derive(Debug)]
pub struct Lock(Option<File>);

impl Lock {
    /// Taken before anything is read or written, so a second server changes nothing.
    pub fn take(database: &DatabasePath) -> Result<Lock, Failure> {
        let Some(path) = database.file() else {
            return Ok(Lock(None));
        };
        let label = Target::of(database).label();
        let lock = sibling(&path, SERVER_LOCK);
        // The lock file alone does not hold once it is removed or replaced; SQLite's own mark
        // of an open database does.
        if let Some(pid) = opened_by_another_server(&path) {
            return Err(Failure::start(format!(
                "{label} is open in another Marfa server (process {pid}). Stop that server, or \
                 give this one a database of its own."
            )));
        }
        if let Some(folder) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(folder).map_err(|error| {
                Failure::start(format!(
                    "{} could not be created: {error}",
                    folder.display()
                ))
            })?;
        }
        let file = server_lock::take(&lock).map_err(|untaken| match untaken {
            Untaken::Held => Failure::start(format!(
                "{label} is open in another Marfa server. Stop that server, or give this one a \
                 database of its own."
            )),
            Untaken::Unsupported(error) => Failure::start(format!(
                "{label} was not opened, because its lock file {} could not be taken: {error}. \
                 Keep the database on a local file system.",
                lock.display()
            )),
            Untaken::Refused(why) => Failure::start(format!(
                "{label} was not opened, because its lock file {} {why}",
                lock.display()
            )),
        })?;
        // Another name for the file is locked by another lock file, and keeps its own log.
        match std::fs::metadata(&path) {
            Ok(found) if found.nlink() > 1 => Err(Failure::start(format!(
                "{label} has {} hard links, so another Marfa server could open it by another \
                 name, with a write-ahead log of its own, and damage it. Remove the other links, \
                 or give each server a copy of its own.",
                found.nlink()
            ))),
            Ok(_) => Ok(Lock(Some(file))),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Lock(Some(file))),
            Err(error) => Err(Failure::start(format!(
                "{label} could not be read: {error}"
            ))),
        }
    }

    pub(super) fn into_file(self) -> Option<File> {
        self.0
    }
}

/// The process of another Marfa server that has the database at `path`
/// open, where one does. SQLite in WAL mode keeps a read lock on byte 128
/// of `<db>-shm` while a connection has the database open.
///
/// The system reports one holder, which may be another program while a
/// server also has it open.
///
/// Closing the descriptor drops this process's own record locks on that
/// file, so it runs before this process opens the database. It blocks.
fn opened_by_another_server(path: &Path) -> Option<libc::pid_t> {
    use std::os::fd::AsRawFd as _;
    let shm = without_waiting(&sibling(path, "-shm")).ok()?;
    // SAFETY: `flock` is plain integers, for which all zeroes is a valid value.
    let mut probe: libc::flock = unsafe { std::mem::zeroed() };
    probe.l_type = libc::F_WRLCK as _;
    probe.l_whence = libc::SEEK_SET as _;
    probe.l_start = 128;
    probe.l_len = 1;
    // SAFETY: the descriptor is open, and F_GETLK only writes into `probe`, which outlives the
    // call.
    let answered = unsafe { libc::fcntl(shm.as_raw_fd(), libc::F_GETLK, &mut probe) };
    if answered != 0 || i64::from(probe.l_type) == i64::from(libc::F_UNLCK) {
        return None;
    }
    // A holder in another PID namespace, or holding an OFD lock, has no pid here.
    let pid = probe.l_pid;
    (pid > 0 && same_program(pid)).then_some(pid)
}

/// Opens `path` to read; a FIFO planted there does not hold the open up.
fn without_waiting(path: &Path) -> std::io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
}

fn same_program(pid: libc::pid_t) -> bool {
    let own = std::process::id().cast_signed();
    match (executable_name(pid), executable_name(own)) {
        (Some(theirs), Some(ours)) => theirs == ours,
        _ => short_name(pid).is_some_and(|theirs| short_name(own) == Some(theirs)),
    }
}

#[cfg(target_os = "linux")]
fn executable_name(pid: libc::pid_t) -> Option<std::ffi::OsString> {
    let path = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    let name = path.file_name()?.as_bytes();
    // A program replaced on disk, as an upgrade does, keeps running under its old name.
    let name = name.strip_suffix(b" (deleted)").unwrap_or(name);
    Some(std::ffi::OsStr::from_bytes(name).to_owned())
}

#[cfg(target_os = "linux")]
fn short_name(pid: libc::pid_t) -> Option<String> {
    let name = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    Some(name.trim().to_string()).filter(|name| !name.is_empty())
}

#[cfg(target_os = "macos")]
fn executable_name(pid: libc::pid_t) -> Option<std::ffi::OsString> {
    let mut buffer = [0u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    // SAFETY: `buffer` is writable for the length given, and `proc_pidpath` writes no more.
    let written =
        unsafe { libc::proc_pidpath(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    let written = usize::try_from(written).ok().filter(|count| *count > 0)?;
    let path = Path::new(std::ffi::OsStr::from_bytes(
        buffer.get(..written).unwrap_or(&buffer),
    ));
    path.file_name().map(std::ffi::OsStr::to_owned)
}

#[cfg(target_os = "macos")]
fn short_name(pid: libc::pid_t) -> Option<String> {
    let mut buffer = [0u8; 256];
    // SAFETY: `buffer` is writable for the length given, and `proc_name` writes no more.
    let written = unsafe { libc::proc_name(pid, buffer.as_mut_ptr().cast(), buffer.len() as u32) };
    let written = usize::try_from(written).ok().filter(|count| *count > 0)?;
    Some(String::from_utf8_lossy(&buffer[..written.min(buffer.len())]).into_owned())
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn executable_name(_pid: libc::pid_t) -> Option<std::ffi::OsString> {
    None
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn short_name(_pid: libc::pid_t) -> Option<String> {
    None
}

/// Changes nothing but a rollback journal put back; a file with no log is opened immutable.
fn judge_file(path: &Path, options: &Options, label: &str) -> Result<Judged, Failure> {
    let unreadable =
        |error: std::io::Error| Failure::start(format!("{label} could not be read: {error}"));
    let mut header = [0u8; 16];
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Judged::plain(Standing::Unfinished));
        }
        Err(error) => return Err(unreadable(error)),
    };
    let read = file.read(&mut header).map_err(unreadable)?;
    if read == 0 {
        return Ok(Judged::plain(Standing::Unfinished));
    }
    if read < header.len() || &header != HEADER {
        return Err(Failure::start(format!("{label} is not a database")));
    }
    let flags = OpenFlags::SQLITE_OPEN_URI | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let read_only = flags | OpenFlags::SQLITE_OPEN_READ_ONLY;
    let inspected = if has_side_file(path, "-wal") {
        Connection::open_with_flags(file_uri(path, "mode=ro"), read_only)
    } else if has_side_file(path, "-journal") {
        // A read-only connection refuses a hot journal rather than putting it back.
        Connection::open_with_flags(
            file_uri(path, "mode=rw"),
            flags | OpenFlags::SQLITE_OPEN_READ_WRITE,
        )
    } else {
        Connection::open_with_flags(file_uri(path, "immutable=1"), read_only)
    }
    .map_err(|error| refused_open(label, error))?;
    inspected
        .busy_timeout(options.write_wait)
        .map_err(|error| refused_open(label, error))?;
    let standing = migrate::judge(&inspected, options.migrations, label)?;
    let copy = match standing {
        Standing::Behind(_) => {
            migrate::holds_rows(&inspected).map_err(|error| refused_open(label, error))?
        }
        _ => false,
    };
    Ok(Judged { standing, copy })
}

struct Judged {
    standing: Standing,
    copy: bool,
}

impl Judged {
    fn plain(standing: Standing) -> Judged {
        Judged {
            standing,
            copy: false,
        }
    }
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn reserve_of(conn: &Connection, options: &Options, label: &str) -> Result<u64, Failure> {
    let key = DISK_RESERVE_BYTES.entry.key;
    let unread = |error: rusqlite::Error| {
        Failure::refused_upgrade(
            UpgradeRefusal::SettingsUnreadable,
            format!(
                "{label} was not upgraded, because its stored settings could not be read: {error}. \
                 Nothing was changed."
            ),
        )
    };
    let has_settings: bool = conn
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'settings')",
            [],
            |row| row.get(0),
        )
        .map_err(unread)?;
    if !has_settings {
        return Ok(options.reserve);
    }
    let stored: Option<String> = conn
        .query_row("SELECT value FROM settings WHERE key = ?1", [key], |row| {
            row.get(0)
        })
        .optional()
        .map_err(unread)?;
    let rows: Vec<(String, String)> = stored
        .into_iter()
        .map(|text| (key.to_string(), text))
        .collect();
    let resolved = Snapshot::resolve(&Seeds::new(), None, &rows, 0);
    if resolved.unreadable().contains(&key) {
        return Err(Failure::refused_upgrade(
            UpgradeRefusal::SettingsUnreadable,
            format!(
                "{label} was not upgraded, because its stored setting {key} does not read as {}. \
                 Correct that row, then start again. Nothing was changed.",
                DISK_RESERVE_BYTES.entry.words().to_lowercase()
            ),
        ));
    }
    Ok(match resolved.stored(DISK_RESERVE_BYTES.entry) {
        Some(_) => resolved.get(DISK_RESERVE_BYTES),
        None => options.reserve,
    })
}

fn live_bytes(conn: &Connection) -> rusqlite::Result<u64> {
    let pages = |pragma: &str| {
        conn.pragma_query_value(None, pragma, |row| row.get::<_, i64>(0))
            .map(|count| u64::try_from(count).unwrap_or(0))
    };
    Ok(pages("page_count")?.saturating_sub(pages("freelist_count")?) * pages("page_size")?)
}

fn folder_of(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

// Why `needed` bytes beside the database, then a `VACUUM` of `vacuumed` live bytes, do not fit.
fn short_of_room(
    folder: &Path,
    faults: &Faults,
    needed: u64,
    reserve: u64,
    vacuumed: Option<u64>,
) -> Option<String> {
    let mut needed = needed;
    if let Some(live) = vacuumed {
        // It builds the live pages in SQLite's temporary folder, then writes each into the log.
        needed = needed.saturating_add(live);
        let temporary = volume::sqlite_temporary();
        if volume::shares_with(&temporary, &[folder]) {
            needed = needed.saturating_add(live);
        } else if let Some(free) = volume::free_bytes(&temporary)
            && free < live
        {
            return Some(format!(
                "its VACUUM needs {live} bytes in {}, and {free} bytes are free there",
                temporary.display()
            ));
        }
    }
    let free = match faults.free(Volume::Database) {
        Some(set) => set,
        None => volume::free_bytes(folder),
    }?;
    let with = if vacuumed.is_some() {
        ", with its VACUUM,"
    } else {
        ""
    };
    (free < needed.saturating_add(reserve)).then(|| {
        format!(
            "it needs {needed} bytes{with} and must leave the disk reserve of {reserve} bytes, \
             and {free} bytes are free"
        )
    })
}

fn copy_before_upgrade(
    conn: &Connection,
    path: &Path,
    options: &Options,
    faults: &Faults,
    label: &str,
    from: u32,
    reporter: &Reporter,
) -> Result<PathBuf, Failure> {
    let copy = sibling(path, BEFORE_UPGRADE);
    let partial = partial_copy(path);
    let refused = |why: String| {
        Failure::refused_upgrade(
            UpgradeRefusal::CopyNotMade,
            format!(
                "{label} was not upgraded from schema version {from}, because the copy kept \
                 before an upgrade could not be written to {}: {why}. Nothing was changed.",
                copy.display()
            ),
        )
    };
    let live = live_bytes(conn).map_err(|error| refused(error.to_string()))?;
    let reserve = reserve_of(conn, options, label)?;
    let folder = folder_of(path);
    if let Some(why) = short_of_room(folder, faults, live, reserve, None) {
        return Err(refused(why));
    }
    let written = (|| -> std::io::Result<()> {
        match std::fs::remove_file(&partial) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let reporting = reporter.step(UpgradeStep::Copy, Some(live), Some(&copy));
        conn.execute("VACUUM INTO ?1", [partial.to_string_lossy().as_ref()])
            .map_err(std::io::Error::other)?;
        File::open(&partial)?.sync_all()?;
        drop(reporting);
        std::fs::rename(&partial, &copy)?;
        File::open(folder)?.sync_all()
    })();
    if let Err(error) = written {
        let _ = std::fs::remove_file(&partial);
        return Err(refused(error.to_string()));
    }
    Ok(copy)
}

// A `VACUUM` that fails leaves the file whole, so the start goes on and the next one tries again.
fn vacuum_if_owed(
    conn: &Connection,
    path: &Path,
    options: &Options,
    faults: &Faults,
    label: &str,
    reporter: &Reporter,
) {
    if !options.migrations.iter().any(|migration| migration.vacuum) {
        return;
    }
    let vacuumed = (|| -> Result<bool, String> {
        let read = |error: rusqlite::Error| error.to_string();
        if !instance::vacuum_owed(conn).map_err(read)? {
            return Ok(false);
        }
        let live = live_bytes(conn).map_err(read)?;
        let reserve = reserve_of(conn, options, label).map_err(|failure| failure.message)?;
        if let Some(why) = short_of_room(folder_of(path), faults, 0, reserve, Some(live)) {
            return Err(why);
        }
        let _reporting = reporter.step(UpgradeStep::Vacuum, Some(live), None);
        conn.execute_batch("VACUUM").map_err(read)?;
        instance::vacuumed(conn).map_err(read)?;
        Ok(true)
    })();
    match vacuumed {
        Ok(true) => move_schema_into_file(conn),
        Ok(false) => {}
        Err(why) => tracing::error!(
            error = %why,
            "The database was not vacuumed after its upgrade, so pages it no longer uses may \
             still hold what it replaced. The next start tries again."
        ),
    }
}

/// On macOS only the full flush gets past the drive's cache.
fn make_durable(conn: &Connection) -> rusqlite::Result<()> {
    conn.pragma_update(None, "synchronous", "FULL")?;
    conn.pragma_update(None, "fullfsync", true)?;
    conn.pragma_update(None, "checkpoint_fullfsync", true)
}

/// Where it cannot keep a log, SQLite answers with the mode it kept instead of failing.
fn keep_log(conn: &Connection, label: &str, in_file: bool) -> Result<(), Failure> {
    let mode: String = conn
        .pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get(0))
        .map_err(|error| {
            if is_busy(&error) {
                refused_open(label, error)
            } else {
                Failure::start(format!(
                    "{label} could not be opened with a write-ahead log: {error}"
                ))
            }
        })?;
    if in_file && !mode.eq_ignore_ascii_case("wal") {
        return Err(Failure::start(format!(
            "{label} cannot keep a write-ahead log, which the server needs: SQLite left it in \
             {mode} mode. Keep the database on a local file system."
        )));
    }
    Ok(())
}

fn prepare_writer(conn: &Connection) -> rusqlite::Result<()> {
    make_durable(conn)?;
    conn.pragma_update(None, "foreign_keys", true)?;
    conn.pragma_update(None, "journal_size_limit", JOURNAL_SIZE_LIMIT)?;
    conn.pragma_update(None, "wal_autocheckpoint", AUTOCHECKPOINT_PAGES)?;
    conn.set_prepared_statement_cache_capacity(WRITER_STATEMENTS);
    register_functions(conn)
}

fn prepare_reader(conn: &Connection, options: &Options) -> rusqlite::Result<()> {
    conn.busy_timeout(options.write_wait)?;
    make_durable(conn)?;
    conn.pragma_update(None, "foreign_keys", true)?;
    conn.pragma_update(None, "query_only", true)?;
    register_functions(conn)
}

pub fn register_functions(conn: &Connection) -> rusqlite::Result<()> {
    super::rank::register(conn)?;
    conn.create_scalar_function(
        OWN_DAY,
        2,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |context| {
            let text = |at| context.get_raw(at).as_str().ok();
            Ok(text(0)
                .zip(text(1))
                .and_then(|(text, zone)| own_day(text, zone)))
        },
    )
}

/// So a new or upgraded file holds its schema without its log.
fn move_schema_into_file(conn: &Connection) {
    if let Err(error) = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)") {
        tracing::warn!(error = %error, "The database log was not moved into its file");
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Inspection {
    pub schema: Option<u32>,
    pub standing: Standing,
}

pub fn inspect(path: &Path, migrations: &[Migration]) -> Result<Inspection, Failure> {
    let label = path.display().to_string();
    match std::fs::metadata(path) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Inspection {
                schema: None,
                standing: Standing::Unfinished,
            });
        }
        Err(error) => {
            return Err(Failure::start(format!(
                "{label} could not be read: {error}"
            )));
        }
    }
    let flags = OpenFlags::SQLITE_OPEN_URI
        | OpenFlags::SQLITE_OPEN_NO_MUTEX
        | OpenFlags::SQLITE_OPEN_READ_ONLY;
    let conn = Connection::open_with_flags(file_uri(path, "mode=ro"), flags)
        .map_err(|error| refused_open(&label, error))?;
    conn.busy_timeout(Duration::from_secs(5))
        .map_err(|error| refused_open(&label, error))?;
    let standing = migrate::judge(&conn, migrations, &label)?;
    let schema = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(|error| refused_open(&label, error))?;
    Ok(Inspection {
        schema: Some(schema),
        standing,
    })
}

fn reporter_of(
    conn: &mut Connection,
    path: &Path,
    options: &Options,
) -> rusqlite::Result<Reporter> {
    Reporter::new(
        conn,
        path,
        sibling(path, "-wal"),
        partial_copy(path),
        options.upgrade_report,
        options.upgrade_marks.clone(),
    )
}

/// Nothing is written until the judgment has passed.
pub fn open(options: &Options, lock: Lock, faults: &Faults) -> Result<Opened, Failure> {
    let target = Target::of(&options.path);
    let label = target.label();
    let file = options.path.file();
    // A disk URI's mode=rw would reject a read-only inspection.
    let judged = match (&target, file.as_deref()) {
        (Target::Memory(_), _) => Judged::plain(Standing::Unfinished),
        (_, Some(path)) => judge_file(path, options, &label)?,
        (_, None) => {
            let read_only = OpenFlags::SQLITE_OPEN_READ_ONLY;
            Judged::plain(match target.open(read_only) {
                Ok(conn) => migrate::judge(&conn, options.migrations, &label)?,
                Err(_) => Standing::Unfinished,
            })
        }
    };
    let standing = judged.standing;
    let only_on_disk = || {
        Failure::start(format!(
            "{label} is at an earlier schema version, and only a database on disk is upgraded, \
             since a copy is kept beside it first"
        ))
    };
    if matches!(standing, Standing::Behind(_)) && file.is_none() {
        return Err(only_on_disk());
    }

    let write_flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE;
    let refused = |error| refused_open(&label, error);
    let unapplied = |from: Option<u32>, error: migrate::Unapplied| match error {
        migrate::Unapplied::Failed(error) if is_busy(&error) => refused_open(&label, error),
        error => error.failure(&label, from, options.migrations),
    };
    let mut writer = target.open(write_flags).map_err(refused)?;
    writer.busy_timeout(options.write_wait).map_err(refused)?;
    keep_log(&writer, &label, file.is_some())?;
    prepare_writer(&writer).map_err(refused)?;
    let on_disk = match &file {
        Some(path) => Some((
            path,
            reporter_of(&mut writer, path, options).map_err(refused)?,
        )),
        None => None,
    };
    let mut copy = None;
    if let (Standing::Behind(from), true, Some((path, reporter))) =
        (&standing, judged.copy, &on_disk)
    {
        copy = Some(copy_before_upgrade(
            &writer, path, options, faults, &label, *from, reporter,
        )?);
    }
    match standing {
        Standing::Current => {
            if let Some((path, reporter)) = &on_disk {
                vacuum_if_owed(&writer, path, options, faults, &label, reporter);
                reporter.end();
            }
        }
        Standing::Unfinished => {
            migrate::complete(&mut writer, options.migrations, &options.sealer)
                .map_err(|error| unapplied(None, error))?;
            move_schema_into_file(&writer);
        }
        Standing::Behind(from) => {
            let (path, reporter) = on_disk.as_ref().ok_or_else(only_on_disk)?;
            let reporting = reporter.step(UpgradeStep::Migrate, None, None);
            migrate::upgrade(&mut writer, options.migrations, from, &options.sealer)
                .map_err(|error| unapplied(Some(from), error))?;
            move_schema_into_file(&writer);
            drop(reporting);
            vacuum_if_owed(&writer, path, options, faults, &label, reporter);
            reporter.end();
            tracing::info!(
                { upgraded::SCHEMA_FROM } = from,
                { upgraded::SCHEMA_TO } = migrate::latest(options.migrations),
                { upgraded::RELEASE } = env!("CARGO_PKG_VERSION"),
                { upgraded::COPY } = copy
                    .as_ref()
                    .map(|copy| copy.to_string_lossy().into_owned()),
                "{}",
                upgraded::MESSAGE
            );
        }
    }
    writer
        .progress_handler(0, None::<fn() -> bool>)
        .map_err(refused)?;

    let readers = (0..options.readers)
        .map(|_| {
            let conn = target.open(write_flags)?;
            prepare_reader(&conn, options)?;
            Ok(conn)
        })
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(refused)?;
    Ok(Opened {
        writer,
        readers,
        lock: lock.into_file(),
    })
}
