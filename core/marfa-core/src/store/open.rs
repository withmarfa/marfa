//! Opening a store: making it, checking its shape, and setting aside or replacing one this build cannot use.

use super::meta::{
    META_RELEASE, META_STORE_ID, RELEASE, is_release, meta_delete, meta_get, meta_set,
};
use super::queue::raise_queue_seq;
use super::unsent::{folder_unsent, unsendable, untaken, untaken_count};
use crate::error::CoreError;
use crate::file_cache::{Place, volume_is_full};
use rusqlite::{Connection, config::DbConfig};
use std::collections::HashMap;
use std::path::Path;

pub const SCHEMA: &str = include_str!("../schema.sql");

/// SQLite's `user_version`; a shape change increments it, appends to `SHAPES`
/// and appends its step to `UPGRADES`.
pub const SCHEMA_VERSION: i64 = 15;

/// The oldest version a writer upgrades in place; it refuses an older store.
pub(super) const OLDEST_UPGRADED: i64 = 11;

/// One SQL step per version, starting at `OLDEST_UPGRADED`.
pub(super) const UPGRADES: &[&str] = &[
    JOURNAL_BY_ITEM,
    HOLDS_WAIT_ON,
    MADE_FOR_AND_ORDER,
    IN_FLIGHT_RUN,
];

/// Keys `folder_journal` by path and item, and keeps with each row the
/// identity and bytes of the binding the item still has at its path.
const JOURNAL_BY_ITEM: &str = "
ALTER TABLE folder_journal RENAME TO folder_journal_before;
CREATE TABLE folder_journal (
  path TEXT NOT NULL,
  item_id TEXT NOT NULL,
  missing_since TEXT NOT NULL,
  kept TEXT CHECK (kept IN ('arriving', 'unsure', 'carried')),
  reason TEXT,
  identity TEXT,
  content_hash TEXT,
  PRIMARY KEY (path, item_id)
) WITHOUT ROWID;
INSERT INTO folder_journal
  SELECT j.path, j.item_id, j.missing_since, j.kept, j.reason, f.identity, f.content_hash
  FROM folder_journal_before j
  LEFT JOIN folder_files f ON f.path = j.path AND f.item_id = j.item_id;
DROP TABLE folder_journal_before;
";

/// Keeps with each held row the folders it waits on. A row held before has
/// none recorded, so its advice to forget an unreachable folder also says
/// that `folders held` settles the file.
const HOLDS_WAIT_ON: &str = "
ALTER TABLE folder_journal RENAME TO folder_journal_before;
CREATE TABLE folder_journal (
  path TEXT NOT NULL,
  item_id TEXT NOT NULL,
  missing_since TEXT NOT NULL,
  kept TEXT CHECK (kept IN ('arriving', 'unsure', 'carried')),
  reason TEXT,
  identity TEXT,
  content_hash TEXT,
  waits_on TEXT,
  PRIMARY KEY (path, item_id)
) WITHOUT ROWID;
INSERT INTO folder_journal
  SELECT path, item_id, missing_since, kept, reason, identity, content_hash, NULL
  FROM folder_journal_before;
DROP TABLE folder_journal_before;
UPDATE folder_journal
  SET reason = reason || ', and if it is gone, `folders forget` it and settle this file with `folders held`'
  WHERE kept = 'unsure'
    AND reason LIKE '% cannot be reached, and the registry no longer lists it; if its volume is not mounted, mount it';
UPDATE folder_journal
  SET reason = reason || ', then `folders forget` it and settle this file with `folders held`'
  WHERE kept = 'unsure' AND reason LIKE '% cannot be reached; if it is gone, `folders remove` it';
";

macro_rules! fill_made_for {
    () => {
        "
UPDATE queue SET made_for = CASE
    WHEN verdict = 'blocked' AND reason = 'instance_changed' THEN ''
    WHEN verdict = 'blocked' AND reason = 'record_unread'
      THEN ifnull(
        (SELECT value FROM meta WHERE key = 'carried_for_instance'),
        (SELECT value FROM meta WHERE key = 'instance_id' AND value <> '')
      )
    ELSE (SELECT value FROM meta WHERE key = 'instance_id' AND value <> '')
  END;
DELETE FROM meta WHERE key = 'carried_for_instance';
"
    };
}

/// Keeps with each write the instance it was made for, and numbers each
/// write it holds by its place in the queue. A write held `instance_changed`
/// was made for one the store no longer names, and one held `record_unread`
/// for the one its set-aside recorded. No older store kept the origin a
/// write was made for, nor the numbers of writes it cleared, nor the number
/// an answer came after, so those stay unknown.
const MADE_FOR_AND_ORDER: &str = concat!(
    "ALTER TABLE queue ADD COLUMN made_for TEXT;
     ALTER TABLE queue ADD COLUMN made_for_origin TEXT;
     ALTER TABLE queue ADD COLUMN queued_seq INTEGER;
     ALTER TABLE queue ADD COLUMN answered_after_seq INTEGER;
     DROP TRIGGER queue_revise_update;
     CREATE TRIGGER queue_revise_update AFTER UPDATE ON queue
       WHEN OLD.queued_seq IS NOT NULL BEGIN
       INSERT INTO meta (key, value) VALUES ('copy_revision', '1')
         ON CONFLICT (key) DO UPDATE SET value = CAST(value AS INTEGER) + 1;
     END;
     DROP TRIGGER queue_change_update;
     CREATE TRIGGER queue_change_update AFTER UPDATE ON queue
       WHEN OLD.queued_seq IS NOT NULL BEGIN
       INSERT INTO copy_changes (item_id, seq)
         SELECT id, (SELECT coalesce(max(seq), 0) + 1 FROM copy_changes)
         FROM (SELECT OLD.item_id AS id UNION SELECT OLD.to_id UNION SELECT NEW.item_id UNION SELECT NEW.to_id) WHERE id IS NOT NULL
         ON CONFLICT (item_id) DO UPDATE SET seq = excluded.seq;
     END;
     UPDATE queue SET queued_seq = seq;
     CREATE UNIQUE INDEX IF NOT EXISTS queue_queued_seq ON queue (queued_seq);
     CREATE TRIGGER IF NOT EXISTS queue_seq_given AFTER INSERT ON queue BEGIN
       UPDATE queue SET queued_seq = 1 + max(
           ifnull((SELECT CAST(value AS INTEGER) FROM meta WHERE key = 'queue_seq'), 0),
           ifnull((SELECT max(queued_seq) FROM queue), 0))
         WHERE seq = NEW.seq AND queued_seq IS NULL;
       INSERT INTO meta (key, value) SELECT 'queue_seq', queued_seq FROM queue WHERE seq = NEW.seq
         ON CONFLICT (key) DO UPDATE
           SET value = max(CAST(value AS INTEGER), CAST(excluded.value AS INTEGER));
     END;
     INSERT INTO meta (key, value)
       SELECT 'queue_seq', queued_seq FROM queue ORDER BY queued_seq DESC LIMIT 1;",
    fill_made_for!()
);

/// Keeps with each write the time of its latest unanswered send and the send
/// an in-flight answer is measured from. A write in a run when its store is
/// upgraded starts the run again at its next in-flight answer.
const IN_FLIGHT_RUN: &str = "
ALTER TABLE queue ADD COLUMN unanswered_sent_at INTEGER;
ALTER TABLE queue ADD COLUMN claim_anchor INTEGER;
";

/// How a queue saved at `found` is read into this build's: the columns this
/// build added since, which the rows leave null for `queue_seq_given` to
/// number and the SQL to fill once the rows and the old store's `meta` are in. `None` where this build
/// does not upgrade from `found`.
pub(crate) fn queue_since(found: i64) -> Option<(&'static [&'static str], &'static str)> {
    if found == SCHEMA_VERSION {
        Some((&[], ""))
    } else if found == 14 {
        Some((&["unanswered_sent_at", "claim_anchor"], ""))
    } else if upgraded(found) {
        Some((
            &[
                "made_for",
                "made_for_origin",
                "queued_seq",
                "answered_after_seq",
                "unanswered_sent_at",
                "claim_anchor",
            ],
            fill_made_for!(),
        ))
    } else {
        None
    }
}

pub(crate) fn upgraded(found: i64) -> bool {
    (OLDEST_UPGRADED..SCHEMA_VERSION).contains(&found)
}

pub fn open(path: &Path) -> Result<Connection, CoreError> {
    crate::damage::refuse_emptied(path)?;
    let seen = crate::damage::seen();
    let conn = Connection::open(path)?;
    // The store may have been named by an environment variable rather than
    // typed, so the refusal names its path.
    prepare(&conn, Some(Place::Named(path))).map_err(|error| {
        crate::damage::keep_log_if_met(&conn, seen);
        crate::damage::at_path(at_path(error, path), path)
    })?;
    Ok(conn)
}

#[cfg(unix)]
pub(crate) fn open_directory(
    vfs: &crate::directory_vfs::DirectoryVfs,
    label: &Path,
) -> Result<Connection, CoreError> {
    let seen = crate::damage::seen();
    let conn = vfs.open(
        FOLDER_STORE,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
            | rusqlite::OpenFlags::SQLITE_OPEN_CREATE
            | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    prepare(&conn, Some(Place::Held(vfs.directory()))).map_err(|error| {
        crate::damage::keep_log_if_met(&conn, seen);
        in_folder(error, label, &conn)
    })?;
    Ok(conn)
}

pub(crate) fn at_path(error: CoreError, path: &Path) -> CoreError {
    match error {
        CoreError::WrongSchema {
            reason,
            unsent,
            folder,
            release,
            ..
        } => CoreError::WrongSchema {
            path: path.display().to_string(),
            reason,
            unsent,
            folder,
            release,
        },
        other => other,
    }
}

/// A refusal of the store a folder keeps in its state directory, which
/// `conn` opened.
#[cfg(unix)]
fn in_folder(error: CoreError, label: &Path, conn: &Connection) -> CoreError {
    match at_path(error, label) {
        CoreError::WrongSchema {
            path,
            reason,
            unsent,
            release,
            ..
        } => match folder_store(conn) {
            Ok(folder) => CoreError::WrongSchema {
                path,
                reason,
                unsent: unsent.and(folder_unsent(conn)),
                folder: Some(folder),
                release,
            },
            Err(error) => error,
        },
        CoreError::StoreDamaged { path, reason, .. } if path.is_empty() => {
            CoreError::StoreDamaged {
                path: label.display().to_string(),
                reason,
                unsent: folder_unsent(conn),
                set_aside_stopped: false,
            }
        }
        other => other,
    }
}

/// The tables in which a folder records its files: which item each is, what
/// the folder last read and wrote there, which files went missing, and the
/// pins that keep each bound item in the copy whatever the query says of it.
/// A hydration keeps them and brings none of them back, so a replacement of a
/// folder's store carries them.
#[cfg(unix)]
pub(crate) const FOLDER_TABLES: [&str; 4] =
    ["folder_files", "folder_journal", "folder_stats", "pins"];

/// What this build's folder commands can do with the folder store `conn`
/// opened, which this build refuses `wrong_schema` to read or as a writer.
#[cfg(unix)]
fn folder_store(conn: &Connection) -> Result<crate::FolderStore, CoreError> {
    if meta_get(conn, crate::folder::settings_file::META_FOLDER)?.is_none() {
        return Ok(crate::FolderStore::Unnamed);
    }
    if upgraded(version(conn)?) {
        return Ok(crate::FolderStore::Upgradable);
    }
    Ok(match uncarried(conn)? {
        Some(table) => crate::FolderStore::Uncarried(table.to_string()),
        None => crate::FolderStore::Replaceable,
    })
}

/// The first of the folder's tables that `conn`'s store holds with columns
/// other than this build's, which a replacement cannot carry, or for
/// `folder_files` with a file's record this build does not read. A change
/// of a table's checks alone is carried: a row the new check refuses fails
/// the copy, and the replacement with it.
#[cfg(unix)]
fn uncarried(conn: &Connection) -> Result<Option<&'static str>, CoreError> {
    let held = held_shape(conn)?;
    let built = built_columns()?;
    for table in FOLDER_TABLES {
        if held.contains_key(table) && built.get(table) != Some(&columns(conn, table)?) {
            return Ok(Some(table));
        }
    }
    if held.contains_key("folder_files") && crate::folder::state::unreadable_record(conn)?.is_some()
    {
        return Ok(Some("folder_files"));
    }
    Ok(None)
}

/// Opens another process's store to read: makes no store and applies no
/// schema. Read-only in SQLite rather than by promise, because a read-write
/// connection that closes last checkpoints the writer's journal into the file.
/// SQLite may still create the WAL's two side files, which a WAL reader needs.
pub fn open_to_read(path: &Path) -> Result<Connection, CoreError> {
    crate::damage::refuse_emptied(path)?;
    let seen = crate::damage::seen();
    let conn = Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|error| {
        CoreError::Invalid(format!(
            "{} is not a store to read ({error}); a reading open never makes one",
            path.display()
        ))
    })?;
    read_checked(&conn, path, Place::Named(path))
        .inspect_err(|_| crate::damage::keep_log_if_met(&conn, seen))?;
    Ok(conn)
}

/// Why a writer would refuse the store at `path`, read without changing it:
/// `None` where a writer would open it.
pub(crate) fn refusal(path: &Path) -> Result<Option<CoreError>, CoreError> {
    let conn = open_refused(path)?;
    match version(&conn)? {
        SCHEMA_VERSION => Ok(None),
        0 if !holds_tables(&conn)? => Ok(None),
        found if upgraded(found) => Ok(None),
        found => Ok(Some(at_path(refused(&conn, found), path))),
    }
}

/// The store at `path` opened to read, whatever its shape, for the caller
/// that holds its writer lock. SQLite may make a `-shm` index beside a log to
/// read it.
pub(crate) fn open_refused(path: &Path) -> Result<Connection, CoreError> {
    crate::damage::refuse_emptied(path)?;
    let flags =
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let logged = ["-wal", "-journal"]
        .iter()
        .any(|suffix| suffixed(path, suffix).symlink_metadata().is_ok());
    // Without a log the file alone is the store, and the caller's writer
    // lock keeps it so: read as immutable, SQLite makes no log beside it.
    let conn = match path.to_str() {
        Some(name) if !logged => Connection::open_with_flags(
            format!(
                "file:{}?immutable=1",
                name.replace('%', "%25")
                    .replace('?', "%3f")
                    .replace('#', "%23")
            ),
            flags | rusqlite::OpenFlags::SQLITE_OPEN_URI,
        )?,
        _ => Connection::open_with_flags(path, flags)?,
    };
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    Ok(conn)
}

/// The file budget the store at `path` records, which this build refuses
/// `wrong_schema`, read with raw SQL so the store's shape does not matter.
/// `None` where the store holds none this build reads as a setting, or
/// cannot be read: the new store then has the default.
pub(crate) fn refused_file_budget(path: &Path) -> Option<crate::FileBudget> {
    let conn = open_refused(path).ok()?;
    let text: String = conn
        .query_row(
            "SELECT value FROM meta WHERE key = ?1",
            [crate::file_cache::META_BUDGET],
            |row| row.get(0),
        )
        .ok()?;
    Some(crate::FileBudget::stored(Some(&text))).filter(|setting| setting.to_stored().is_some())
}

/// The writes the store at `path` holds that the server has not taken, in
/// queue order, as `read_unsent` lists them, read whatever the store's shape
/// for the caller that holds its writer lock. A store with no table holds
/// none. `None` where they cannot be read, as in a file that is not a store.
/// The caller refuses a folder's store first (`refuse_folders`).
pub(crate) fn removal_writes(path: &Path) -> Option<Vec<crate::UnsentWrite>> {
    let Ok(conn) = open_refused(path) else {
        return None;
    };
    let Ok(tables) = conn.query_row("SELECT COUNT(*) FROM sqlite_schema", [], |row| {
        row.get::<_, i64>(0)
    }) else {
        return None;
    };
    if tables == 0 {
        return Some(Vec::new());
    }
    untaken(&conn)
}

// The path and registry identify folder stores even when their pages do not read.
pub(crate) fn refuse_folders(path: &Path) -> Result<(), CoreError> {
    let bound = || {
        open_refused(path).is_ok_and(|conn| {
            meta_get(&conn, crate::folder::settings_file::META_FOLDER)
                .ok()
                .flatten()
                .is_some()
        })
    };
    if kept_by_folder(path) || bound() {
        return Err(folders(path));
    }
    Ok(())
}

fn folders(path: &Path) -> CoreError {
    CoreError::Invalid(format!(
        "{} is a folder's store: remove the folder instead (`marfa folders remove`), which keeps its registry and its files in step, and add it again",
        path.display()
    ))
}

fn kept_by_folder(path: &Path) -> bool {
    let named = |name: Option<&std::ffi::OsStr>, expected: &str| {
        name.and_then(|name| name.to_str())
            .is_some_and(|name| name.eq_ignore_ascii_case(expected))
    };
    if !named(path.file_name(), FOLDER_STORE) {
        return false;
    }
    let state = path
        .parent()
        .filter(|state| !state.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    if named(state.file_name(), crate::folder::STATE_DIR) {
        return true;
    }
    let Ok(here) = std::fs::metadata(state) else {
        return false;
    };
    crate::folder::registry::listing().iter().any(|entry| {
        std::fs::metadata(entry.dir.join(crate::folder::STATE_DIR))
            .is_ok_and(|listed| same_file(&listed, &here))
    })
}

#[cfg(unix)]
fn same_file(one: &std::fs::Metadata, other: &std::fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    (one.dev(), one.ino()) == (other.dev(), other.ino())
}

#[cfg(not(unix))]
fn same_file(_: &std::fs::Metadata, _: &std::fs::Metadata) -> bool {
    false
}

/// Removes the store at `path` and the logs beside it, logs first, so a log
/// is never left beside a name a new store can take. A symbolic link at one
/// of these names is removed, never what it leads to.
pub(crate) fn remove(path: &Path) -> Result<(), CoreError> {
    for suffix in STORE_FILES.iter().rev() {
        crate::remove_name(&suffixed(path, suffix))?;
    }
    Ok(())
}

/// The store file, then the logs SQLite keeps beside it. A log is read into
/// whatever store holds its name, so each one moves with its store.
pub(crate) const STORE_FILES: [&str; 4] = ["", "-journal", "-wal", "-shm"];

pub(crate) fn suffixed(path: &Path, suffix: &str) -> std::path::PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    name.into()
}

/// The most set-aside copies one store's name can have beside it. Reached
/// only where something other than a copy keeps taking the names.
const MOST_SET_ASIDE: u32 = 1000;

/// The name, `<store><label>-<n>` for the first `n` from 1 whose store file
/// and logs are all absent, so a copy set aside before is never overwritten
/// or mistaken for part of this one.
pub(crate) fn free_set_aside(path: &Path, label: &str) -> Result<std::path::PathBuf, CoreError> {
    for n in 1..=MOST_SET_ASIDE {
        let aside = suffixed(path, &format!("{label}-{n}"));
        let mut free = true;
        for suffix in STORE_FILES {
            let name = suffixed(&aside, suffix);
            match name.symlink_metadata() {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    return Err(CoreError::Store(format!(
                        "{} cannot be set aside: {} cannot be checked: {error}",
                        path.display(),
                        name.display()
                    )));
                }
                Ok(_) => free = false,
            }
        }
        if free {
            return Ok(aside);
        }
    }
    Err(CoreError::Store(format!(
        "{} cannot be set aside: {MOST_SET_ASIDE} copies set aside beside it are left; remove them first",
        path.display()
    )))
}

/// Replaces the store at `path` with an empty one of this build's shape. The
/// caller holds the writer lock and has found nothing unsent. The old store
/// is set aside under a name of its own (`free_set_aside`), logs first, so a
/// log is never left beside a store that is not its own; it is put back if
/// the new store cannot be made, and removed only once it has been.
pub(crate) fn replace(path: &Path) -> Result<Connection, CoreError> {
    let given = open_refused(path).ok().and_then(|old| given_seq(&old));
    let aside = free_set_aside(path, ".refused")?;
    let mut moved = Vec::new();
    for suffix in STORE_FILES.iter().rev() {
        let (from, to) = (suffixed(path, suffix), suffixed(&aside, suffix));
        match std::fs::rename(&from, &to) {
            Ok(()) => moved.push(*suffix),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                let unmoved = restore_set_aside(path, &aside, &moved);
                return Err(CoreError::Store(format!(
                    "{} cannot be set aside: {error}{unmoved}",
                    from.display()
                )));
            }
        }
    }
    let made = (|| -> Result<Connection, CoreError> {
        crate::owner_only(path)?;
        let conn = open(path)?;
        raise_queue_seq(&conn, given)?;
        // After the new store's files exist, so a failure leaves a partial
        // store to clean up.
        #[cfg(debug_assertions)]
        if crate::fault::fails(|| "replace-refused-make") {
            return Err(CoreError::Store("replace-refused-make".into()));
        }
        Ok(conn)
    })();
    match made {
        Ok(conn) => {
            for suffix in &moved {
                let _ = std::fs::remove_file(suffixed(&aside, suffix));
            }
            Ok(conn)
        }
        Err(error) => {
            for suffix in STORE_FILES.iter().rev() {
                let _ = std::fs::remove_file(suffixed(path, suffix));
            }
            let unmoved = restore_set_aside(path, &aside, &moved);
            Err(CoreError::Store(format!(
                "{} cannot be replaced: {error}{unmoved}",
                path.display()
            )))
        }
    }
}

/// The highest queue number a store this build refuses records having
/// given, or the highest `seq` its queue holds where that is higher, as in a
/// store that kept no record. Read with raw SQL so its shape does not
/// matter. `None` where it gave none, or that cannot be read.
fn given_seq(conn: &Connection) -> Option<i64> {
    conn.query_row(
        "SELECT max(
           ifnull((SELECT CAST(value AS INTEGER) FROM meta WHERE key = 'queue_seq'), 0),
           ifnull((SELECT max(seq) FROM queue), 0))",
        [],
        |row| row.get::<_, i64>(0),
    )
    .ok()
    .filter(|top| *top > 0)
}

/// Moves what `replace` set aside back to `path`, the store file first.
/// Names what could not be moved, so the store is never lost from view.
fn restore_set_aside(path: &Path, aside: &Path, moved: &[&str]) -> String {
    let mut order: Vec<&str> = moved.to_vec();
    order.sort_by_key(|suffix| STORE_FILES.iter().position(|one| one == suffix));
    let stranded: Vec<String> = order
        .into_iter()
        .filter_map(|suffix| {
            let from = suffixed(aside, suffix);
            std::fs::rename(&from, suffixed(path, suffix))
                .err()
                .map(|error| format!("{} ({error})", from.display()))
        })
        .collect();
    if stranded.is_empty() {
        String::new()
    } else {
        format!(
            "; the old store could not be put back and is still at {}",
            stranded.join(", ")
        )
    }
}

/// A folder's store, in the folder's state directory.
#[cfg(unix)]
pub(crate) const FOLDER_STORE: &str = "core.sqlite";

/// Where a replacement makes a folder's new store before it takes the old
/// one's name.
#[cfg(unix)]
pub(crate) const FOLDER_STORE_MADE: &str = "core.sqlite.replacing";

/// The values `keys` hold in the meta of the folder store in `vfs`'s
/// directory, read without its shape checked, as from a store this build
/// refuses `wrong_schema`. A key the store does not hold is absent.
#[cfg(unix)]
pub(crate) fn refused_folder_meta(
    vfs: &crate::directory_vfs::DirectoryVfs,
    keys: &[&str],
) -> Result<HashMap<String, String>, CoreError> {
    let conn = vfs.open(
        FOLDER_STORE,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    meta_of(&conn, keys)
}

#[cfg(unix)]
fn meta_of(conn: &Connection, keys: &[&str]) -> Result<HashMap<String, String>, CoreError> {
    let mut held = HashMap::new();
    for key in keys {
        if let Some(value) = meta_get(conn, key)? {
            held.insert((*key).to_string(), value);
        }
    }
    Ok(held)
}

/// Leaves the store `conn` opened as one file, with no log beside it that a
/// store later at its name would read as its own.
pub(crate) fn without_log(conn: &Connection) -> Result<(), CoreError> {
    let mode: String = conn.query_row("PRAGMA journal_mode = DELETE", [], |row| row.get(0))?;
    if !mode.eq_ignore_ascii_case("delete") {
        return Err(CoreError::Store(
            "another process has it open, so its log cannot be let go; try again once that process ends".into(),
        ));
    }
    Ok(())
}

/// Replaces the folder store in `state`, which this build refuses
/// `wrong_schema`, with one of this build's shape that holds the old store's
/// rows of `FOLDER_TABLES` and the values of its meta keys `carried` keeps,
/// and answers those values. The caller holds the writer lock and has found
/// nothing unsent. The new store is made whole under another name, then
/// takes the old one's in one rename, so a failure or a crash at any step
/// leaves one whole store at the name.
#[cfg(unix)]
pub(crate) fn replace_folder_store(
    state: &crate::directory::Directory,
    label: &Path,
    carried: impl Fn(&str) -> bool,
) -> Result<HashMap<String, String>, CoreError> {
    let unreplaced = |reason: String| {
        CoreError::Store(format!("{} cannot be replaced: {reason}", label.display()))
    };
    crate::damage::refuse_emptied_in(state, label)?;
    let vfs = crate::directory_vfs::DirectoryVfs::new(state.file())?;
    let named = |store: &str, suffix: &str| std::path::PathBuf::from(format!("{store}{suffix}"));
    let log_beside = |store: &str| {
        ["-wal", "-journal"]
            .into_iter()
            .map(|suffix| named(store, suffix))
            .find(|log| state.entry_kind(log).is_ok())
    };
    // A store a replacement left part made is that replacement's, never the
    // person's.
    let clear_made = || {
        for suffix in STORE_FILES {
            let _ = state.unlink(&named(FOLDER_STORE_MADE, suffix));
        }
    };
    let seen = crate::damage::seen();
    let old = vfs.open(
        FOLDER_STORE,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    old.busy_timeout(std::time::Duration::from_secs(5))?;
    let given = given_seq(&old);
    let read = (|| -> Result<(HashMap<String, String>, Vec<&'static str>), CoreError> {
        if let Some(table) = uncarried(&old)? {
            return Err(CoreError::Store(format!(
                "its table {table} is not of this build's shape"
            )));
        }
        let held = held_shape(&old)?;
        let tables = FOLDER_TABLES
            .into_iter()
            .filter(|table| held.contains_key(*table))
            .collect();
        let mut statement = old.prepare("SELECT key, value FROM meta")?;
        let kept = statement
            .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get(1)?)))?
            .filter(|row| row.as_ref().map_or(true, |(key, _)| carried(key)))
            .collect::<rusqlite::Result<_>>()?;
        Ok((kept, tables))
    })();
    let (kept, tables) = read.map_err(|error| {
        crate::damage::keep_log_if_met(&old, seen);
        unreplaced(format!(
            "what it records of the folder cannot be read: {error}"
        ))
    })?;
    without_log(&old).map_err(|error| unreplaced(error.to_string()))?;
    if let Some(log) = log_beside(FOLDER_STORE) {
        return Err(unreplaced(format!(
            "its log {} is still beside it",
            log.display()
        )));
    }
    let _ = state.unlink(&named(FOLDER_STORE, "-shm"));
    clear_made();
    let made = (|| -> Result<(), CoreError> {
        let conn = vfs.open(
            FOLDER_STORE_MADE,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE
                | rusqlite::OpenFlags::SQLITE_OPEN_CREATE
                | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        prepare(&conn, Some(Place::Held(vfs.directory())))?;
        let tx = conn.unchecked_transaction()?;
        for (key, value) in &kept {
            meta_set(&tx, key, value)?;
        }
        for table in &tables {
            carry_rows(&old, &tx, table)?;
        }
        raise_queue_seq(&tx, given)?;
        tx.commit()?;
        without_log(&conn)?;
        drop(conn);
        // After the new store's file exists, so a failure leaves one to clear.
        #[cfg(debug_assertions)]
        if crate::fault::fails(|| "replace-refused-make") {
            return Err(CoreError::Store("replace-refused-make".into()));
        }
        if let Some(log) = log_beside(FOLDER_STORE_MADE) {
            return Err(CoreError::Store(format!(
                "the new store's log {} is still beside it",
                log.display()
            )));
        }
        let _ = state.unlink(&named(FOLDER_STORE_MADE, "-shm"));
        state
            .rename(
                Path::new(FOLDER_STORE_MADE),
                state,
                Path::new(FOLDER_STORE),
                false,
            )
            .map_err(|error| CoreError::Store(error.to_string()))
    })();
    crate::damage::keep_log_if_met(&old, seen);
    drop(old);
    if let Err(error) = made {
        clear_made();
        return Err(unreplaced(error.to_string()));
    }
    let _ = state.sync();
    Ok(kept)
}

/// Copies every row of `table` from `from` to `to`, whose tables are of the
/// same shape. Two connections, since a folder's store is opened through a
/// file system that refuses `ATTACH`.
#[cfg(unix)]
fn carry_rows(from: &Connection, to: &Connection, table: &str) -> Result<(), CoreError> {
    let columns = {
        let mut statement = to.prepare("SELECT name FROM pragma_table_info(?1)")?;
        statement
            .query_map([table], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let list = columns
        .iter()
        .map(|column| format!("\"{column}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let marks = (1..=columns.len())
        .map(|at| format!("?{at}"))
        .collect::<Vec<_>>()
        .join(", ");
    let mut read = from.prepare(&format!("SELECT {list} FROM \"{table}\""))?;
    let mut write = to.prepare(&format!(
        "INSERT INTO \"{table}\" ({list}) VALUES ({marks})"
    ))?;
    let mut rows = read.query([])?;
    while let Some(row) = rows.next()? {
        let values = (0..columns.len())
            .map(|at| row.get::<_, rusqlite::types::Value>(at))
            .collect::<rusqlite::Result<Vec<_>>>()?;
        write.execute(rusqlite::params_from_iter(values))?;
    }
    Ok(())
}

#[cfg(unix)]
pub(crate) fn read_directory(
    vfs: &crate::directory_vfs::DirectoryVfs,
    label: &Path,
) -> Result<Connection, CoreError> {
    let seen = crate::damage::seen();
    let conn = vfs.open(
        FOLDER_STORE,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    read_checked(&conn, label, Place::Held(vfs.directory())).map_err(|error| {
        crate::damage::keep_log_if_met(&conn, seen);
        in_folder(error, label, &conn)
    })?;
    Ok(conn)
}

/// SQLite's default page cache of 2 MiB holds a few thousand rows, so a
/// listing of a larger copy would read every page again from the file. The
/// cache grows only as pages are read. The statement cache holds the
/// statements a read of many bodies prepares for each body, and those a
/// hydration runs for each row it writes.
fn tune(conn: &Connection) -> Result<(), CoreError> {
    conn.execute_batch("PRAGMA cache_size = -32768;")?;
    conn.set_prepared_statement_cache_capacity(256);
    // Without it, a bound value makes each cached statement plan again at every reuse.
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_QPSG, true)?;
    Ok(())
}

/// The pages the log may hold during a hydration. At the default, each
/// checkpoint writes the same pages again.
const HYDRATION_LOG_PAGES: i64 = 32_768;

/// Raises the checkpoint interval to `HYDRATION_LOG_PAGES` and answers the
/// one it replaces, for `restore_log_interval`.
pub(crate) fn lengthen_log_interval(conn: &Connection) -> Result<i64, CoreError> {
    let kept: i64 = conn.query_row("PRAGMA wal_autocheckpoint", [], |row| row.get(0))?;
    conn.execute_batch(&format!(
        "PRAGMA wal_autocheckpoint = {HYDRATION_LOG_PAGES}"
    ))?;
    Ok(kept)
}

/// Gives back the interval `kept` and empties the log into the store without
/// waiting on a reader that holds it. Emptying the log only saves its size, so
/// a failure there is a warning and never the caller's.
pub(crate) fn restore_log_interval(conn: &Connection, kept: i64) -> Result<(), CoreError> {
    conn.execute_batch(&format!("PRAGMA wal_autocheckpoint = {kept}"))?;
    #[allow(
        clippy::redundant_closure_call,
        reason = "the early return exists only with debug assertions"
    )]
    let emptied = (|| {
        #[cfg(debug_assertions)]
        if crate::fault::fails(|| "hydration-checkpoint") {
            return Err(CoreError::Store("hydration-checkpoint".into()));
        }
        crate::reclaim::without_waiting(conn, || crate::reclaim::checkpointed(conn))
    })();
    if let Err(error) = &emptied {
        crate::telemetry::unemptied!(error);
    }
    Ok(())
}

/// `write` in a transaction whose statement journals are held in memory.
///
/// Every write to an indexed table inside a transaction keeps a statement
/// journal. SQLite moves one past 64 KiB to a temporary file, where every
/// later statement in the transaction writes its pages again, which is nearly
/// a third of the time a hydration spends writing a page. The in-memory
/// journal releases pages when the statement or enclosing savepoint ends.
/// It holds the pages changed within that scope, which for one row is small,
/// and for a statement that clears a large copy could be most of it, so the
/// connection takes up the default again once the transaction ends. SQLite
/// reads the setting when the transaction starts to write, and cannot change
/// it inside one.
pub(crate) fn with_journals_in_memory<T>(
    conn: &mut Connection,
    write: impl FnOnce(&rusqlite::Transaction) -> Result<T, CoreError>,
) -> Result<T, CoreError> {
    conn.execute_batch("PRAGMA temp_store = MEMORY;")?;
    let written = (|| -> Result<T, CoreError> {
        let tx = conn.transaction()?;
        let written = write(&tx)?;
        tx.commit()?;
        Ok(written)
    })();
    let restored = conn.execute_batch("PRAGMA temp_store = DEFAULT;");
    let written = written?;
    restored?;
    Ok(written)
}

fn read_checked(conn: &Connection, path: &Path, place: Place<'_>) -> Result<(), CoreError> {
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    let no_schema = || {
        CoreError::Invalid(format!(
            "{} is not a store: it has no schema to read",
            path.display()
        ))
    };
    let found = version(conn)
        .map_err(|error| crate::damage::at_path(on_volume(error, Some(place)), path))?;
    if found != SCHEMA_VERSION {
        let has_meta: bool = conn
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'meta')",
                [],
                |row| row.get(0),
            )
            .map_err(|error| crate::damage::at_path(error.into(), path))?;
        if !has_meta {
            return Err(no_schema());
        }
        return Err(at_path(refused(conn, found), path));
    }
    tune(conn)
}

/// A number that moves each time another connection commits to the store,
/// which is how a reader learns the writer saved.
pub fn data_version(conn: &Connection) -> Result<i64, CoreError> {
    Ok(conn.query_row("PRAGMA data_version", [], |row| row.get(0))?)
}

pub fn open_in_memory() -> Result<Connection, CoreError> {
    let conn = Connection::open_in_memory()?;
    prepare(&conn, None)?;
    Ok(conn)
}

/// `StorageFull` where SQLite could not make the files beside the store
/// because its volume has no room.
pub(crate) fn on_volume(error: rusqlite::Error, place: Option<Place<'_>>) -> CoreError {
    if matches!(
        error.sqlite_error_code(),
        Some(rusqlite::ErrorCode::CannotOpen | rusqlite::ErrorCode::SystemIoFailure)
    ) && place.is_some_and(volume_is_full)
    {
        return CoreError::StorageFull(error.to_string());
    }
    error.into()
}

/// Reads the store's version before anything that writes to it, so a store
/// this build refuses is left as it was found. `place` is where the store
/// is, for a failure to open it, and `None` for a store in memory.
pub(super) fn prepare(conn: &Connection, place: Option<Place<'_>>) -> Result<(), CoreError> {
    conn.execute_batch("PRAGMA foreign_keys = ON;")?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    let found = version(conn).map_err(|error| on_volume(error, place))?;
    let step = match found {
        SCHEMA_VERSION => Step::None,
        0 if !holds_tables(conn)? => Step::Make,
        found if upgraded(found) => Step::Upgrade,
        found => return Err(refused(conn, found)),
    };
    // SQLite keeps the mode a store had when it cannot use WAL, and says so
    // only in the answer: an in-memory store answers `memory`.
    let mode: String = conn
        .query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))
        .map_err(|error| on_volume(error, place))?;
    let mode = if crate::fault::named("wal-unavailable").is_some() {
        "delete".into()
    } else {
        mode
    };
    if mode != "wal" && mode != "memory" {
        return Err(CoreError::Store(format!(
            "the store could not be put in write-ahead mode and stays in {mode} mode, so it cannot be kept here"
        )));
    }
    // `NORMAL` leaves commits unsynced; Apple's `fsync` lets a checkpoint land out of order.
    conn.execute_batch("PRAGMA synchronous = FULL; PRAGMA checkpoint_fullfsync = ON;")?;
    tune(conn)?;
    match step {
        Step::None => {}
        Step::Make => make(conn)?,
        Step::Upgrade => upgrade(conn, OLDEST_UPGRADED, UPGRADES)?,
    }
    if meta_get(conn, META_STORE_ID)?.is_none() {
        meta_set(
            conn,
            META_STORE_ID,
            &uuid::Uuid::now_v7().simple().to_string(),
        )?;
    }
    // The record only names this build in a later refusal, so a store that
    // cannot take it (a full disk, a read-only file, a busy writer) still
    // opens. A record that cannot be renewed is removed where it can be, so
    // it never names a release that was not the last to save the store.
    if meta_get(conn, META_RELEASE).ok().flatten().as_deref() != Some(RELEASE)
        && meta_set(conn, META_RELEASE, RELEASE).is_err()
    {
        let _ = meta_delete(conn, META_RELEASE);
    }
    Ok(())
}

enum Step {
    None,
    Make,
    Upgrade,
}

/// Makes this build's schema in an empty store, in one transaction, so a
/// crash leaves the store empty or whole.
pub(super) fn make(conn: &Connection) -> Result<(), CoreError> {
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    // Another program may have made it between the read and the lock.
    match version(&tx)? {
        SCHEMA_VERSION => return Ok(()),
        0 if !holds_tables(&tx)? => {}
        found => return Err(refused(&tx, found)),
    }
    tx.execute_batch(SCHEMA)?;
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    tx.commit()?;
    Ok(())
}

/// Makes a store at `path`, an empty file, with `marks` in its meta, in one
/// transaction, so a crash leaves it holding no tables or holding the marks.
pub(crate) fn make_marked(path: &Path, marks: &[(&str, &str)]) -> Result<(), CoreError> {
    let conn = Connection::open(path)?;
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    let not_empty = || {
        CoreError::Store(format!(
            "{} is not empty, so no store is made there",
            path.display()
        ))
    };
    // Before the log mode is set, which writes to a file that holds a store.
    let place = Some(Place::Named(path));
    if version(&conn).map_err(|error| on_volume(error, place))? != 0 || holds_tables(&conn)? {
        return Err(not_empty());
    }
    // SQLite keeps the mode a store had when it cannot use WAL, and says so
    // only in the answer: an in-memory store answers `memory`.
    let mode: String = conn
        .query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))
        .map_err(|error| on_volume(error, place))?;
    let mode = if crate::fault::named("wal-unavailable").is_some() {
        "delete".into()
    } else {
        mode
    };
    if mode != "wal" && mode != "memory" {
        return Err(CoreError::Store(format!(
            "the store could not be put in write-ahead mode and stays in {mode} mode, so it cannot be kept here"
        )));
    }
    let tx = rusqlite::Transaction::new_unchecked(&conn, rusqlite::TransactionBehavior::Immediate)?;
    if version(&tx)? != 0 || holds_tables(&tx)? {
        return Err(not_empty());
    }
    tx.execute_batch(SCHEMA)?;
    tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    meta_set(
        &tx,
        META_STORE_ID,
        &uuid::Uuid::now_v7().simple().to_string(),
    )?;
    for (key, value) in marks {
        meta_set(&tx, key, value)?;
    }
    tx.commit()?;
    without_log(&conn)
}

/// A crash must leave the store at its original version or the target version.
pub(super) fn upgrade(conn: &Connection, oldest: i64, steps: &[&str]) -> Result<(), CoreError> {
    let tx = rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)?;
    let target = oldest + steps.len() as i64;
    // Another program may have upgraded it between the read and the lock.
    let found = version(&tx)?;
    if found == target {
        return Ok(());
    }
    let Some(from) = usize::try_from(found - oldest)
        .ok()
        .filter(|from| *from < steps.len())
    else {
        return Err(refused(&tx, found));
    };
    for step in &steps[from..] {
        tx.execute_batch(step)?;
    }
    tx.pragma_update(None, "user_version", target)?;
    tx.commit()?;
    Ok(())
}

pub(crate) fn version(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row("PRAGMA user_version", [], |row| row.get(0))
}

pub(crate) fn holds_tables(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table')",
        [],
        |row| row.get(0),
    )
}

/// The refusal of a store at version `found`, with what it holds.
pub(crate) fn refused(conn: &Connection, found: i64) -> CoreError {
    // Closing would otherwise checkpoint the log into a store this build refuses.
    let _ = conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true);
    CoreError::WrongSchema {
        path: String::new(),
        reason: format!(
            "it is at schema version {found}, and this build reads schema version {SCHEMA_VERSION}{}",
            unsendable(conn)
        ),
        unsent: untaken_count(conn),
        folder: None,
        release: meta_get(conn, META_RELEASE)
            .ok()
            .flatten()
            .filter(|release| is_release(release)),
    }
}

pub(crate) fn store_id(conn: &Connection) -> Result<String, CoreError> {
    meta_get(conn, META_STORE_ID)?.ok_or_else(|| {
        CoreError::Store("the store has no id; open it once with this build's writer".into())
    })
}

/// Each table's statement as SQLite recorded it, keyed by table.
type Shape = HashMap<String, String>;

/// Without comments or whitespace outside its quoted strings and names, so
/// a comment or a line break in `schema.sql` is no change of shape, and a
/// change inside a string is. SQLite records a statement as it was written,
/// comments inside it included.
pub(super) fn statement(sql: &str) -> String {
    let mut kept = String::with_capacity(sql.len());
    let mut rest = sql.chars().peekable();
    while let Some(character) = rest.next() {
        let closing = match character {
            '\'' | '"' | '`' => Some(character),
            '[' => Some(']'),
            _ => None,
        };
        if let Some(closing) = closing {
            kept.push(character);
            for inside in rest.by_ref() {
                kept.push(inside);
                if inside == closing {
                    break;
                }
            }
        } else if character == '-' && rest.peek() == Some(&'-') {
            rest.by_ref().find(|&skipped| skipped == '\n');
        } else if character == '/' && rest.peek() == Some(&'*') {
            rest.next();
            let mut last = ' ';
            rest.by_ref()
                .find(|&skipped| std::mem::replace(&mut last, skipped) == '*' && skipped == '/');
        } else if !character.is_whitespace() {
            kept.push(character);
        }
    }
    kept
}

pub(super) fn held_shape(conn: &Connection) -> rusqlite::Result<Shape> {
    held_statements(conn, "table")
}

/// Each statement of `kind`, `table` or `trigger`, that SQLite records, keyed
/// by name in lowercase, since SQLite folds the case of ASCII letters in a
/// name.
fn held_statements(conn: &Connection, kind: &str) -> rusqlite::Result<Shape> {
    let mut query =
        conn.prepare("SELECT name, sql FROM sqlite_master WHERE type = ?1 AND sql IS NOT NULL")?;
    let rows = query.query_map([kind], |row| {
        Ok((
            row.get::<_, String>(0)?.to_ascii_lowercase(),
            statement(&row.get::<_, String>(1)?),
        ))
    })?;
    rows.collect()
}

/// A table's columns as SQLite records them: name, declared type, `NOT
/// NULL`, default, place in the primary key and whether hidden.
#[cfg(unix)]
type Columns = Vec<(String, String, bool, Option<String>, i64, i64)>;

#[cfg(unix)]
fn columns(conn: &Connection, table: &str) -> rusqlite::Result<Columns> {
    let mut query = conn.prepare(
        "SELECT lower(name), upper(type), \"notnull\", dflt_value, pk, hidden
         FROM pragma_table_xinfo(?1) ORDER BY cid",
    )?;
    let rows = query.query_map([table], |row| {
        Ok((
            row.get(0)?,
            row.get(1)?,
            row.get(2)?,
            row.get(3)?,
            row.get(4)?,
            row.get(5)?,
        ))
    })?;
    rows.collect()
}

/// The columns of each folder table this build makes, read from SQLite
/// rather than from the file so they are compared as SQLite records them.
#[cfg(unix)]
fn built_columns() -> Result<&'static HashMap<&'static str, Columns>, CoreError> {
    static BUILT: std::sync::OnceLock<HashMap<&'static str, Columns>> = std::sync::OnceLock::new();
    if let Some(built) = BUILT.get() {
        return Ok(built);
    }
    let conn = Connection::open_in_memory()?;
    conn.execute_batch(SCHEMA)?;
    let built = FOLDER_TABLES
        .into_iter()
        .map(|table| Ok((table, columns(&conn, table)?)))
        .collect::<rusqlite::Result<_>>()?;
    Ok(BUILT.get_or_init(|| built))
}
