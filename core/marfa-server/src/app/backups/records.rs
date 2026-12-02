//! What the database records of backups, and the holds that keep the files a backup names.

use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use rusqlite::{OptionalExtension, Transaction, params};

use super::wording::{counted, first_ten};
use super::{Listing, found, parse, stock};
use crate::app::App;
use crate::app::archive;
use crate::app::blobs::{self, Hash};
use crate::app::clock::Stamp;
use crate::app::refusal::{Code, Refusal, Result};
use crate::db::Write;

/// What the database records of backups.
#[derive(Debug, Default)]
pub(super) struct State {
    pub(super) changes: i64,
    pub(super) backed_up: Option<i64>,
    /// The archive version of the last backup put.
    pub(super) backed_up_version: Option<i64>,
    pub(super) last_backup: Option<String>,
    pub(super) last_backup_at: Option<String>,
    pub(super) failures: i64,
    pub(super) last_error: Option<String>,
    pub(super) last_failed_at: Option<String>,
    /// Whether the last failure was the destination not answering.
    pub(super) last_error_in_store: bool,
    /// The files the last run's backup was put without, as JSON.
    pub(super) lost: Option<String>,
}

/// The change count a backup taken in this snapshot holds.
pub fn changes(tx: &Transaction<'_>) -> Result<i64> {
    Ok(tx
        .prepare_cached("SELECT changes FROM backup_state WHERE id = 1")?
        .query_row([], |row| row.get(0))
        .optional()?
        .unwrap_or(0))
}

pub(super) fn state(tx: &Transaction<'_>) -> Result<State> {
    let found = tx
        .prepare_cached(
            "SELECT changes, backed_up, backed_up_version, last_backup, last_backup_at, failures, \
             last_error, last_failed_at, last_error_in_store, lost FROM backup_state WHERE id = 1",
        )?
        .query_row([], |row| {
            Ok(State {
                changes: row.get(0)?,
                backed_up: row.get(1)?,
                backed_up_version: row.get(2)?,
                last_backup: row.get(3)?,
                last_backup_at: row.get(4)?,
                failures: row.get(5)?,
                last_error: row.get(6)?,
                last_failed_at: row.get(7)?,
                last_error_in_store: row.get(8)?,
                lost: row.get(9)?,
            })
        })
        .optional()?;
    Ok(found.unwrap_or_default())
}

/// Records the backup put; one put without the files in `lost` counts as a failed run.
pub(super) fn record_put(
    tx: &Transaction<'_>,
    store: &str,
    changes: i64,
    name: &str,
    at: Stamp,
    lost: &[String],
) -> Result<()> {
    tx.prepare_cached("UPDATE backups SET confirmed = 1 WHERE store_id = ?1 AND name = ?2")?
        .execute(params![store, name])?;
    tx.execute(
        "INSERT INTO backup_state (id, backed_up, backed_up_version, last_backup, last_backup_at) \
         VALUES (1, ?1, ?4, ?2, ?3) ON CONFLICT (id) DO UPDATE SET \
         backed_up = max(coalesce(backed_up, ?1), ?1), backed_up_version = ?4, \
         last_backup = ?2, last_backup_at = ?3",
        params![changes, name, at, archive::VERSION as i64],
    )?;
    match lost_message(name, lost) {
        Some(message) => {
            record_failure(tx, &message, at, false)?;
            let named = serde_json::to_string(lost)
                .map_err(|_| Refusal::internal("a backup's lost files did not print"))?;
            tx.execute("UPDATE backup_state SET lost = ?1 WHERE id = 1", [named])?;
        }
        None => {
            tx.execute(
                "UPDATE backup_state SET failures = 0, last_error = NULL, last_failed_at = NULL, \
                 last_error_in_store = 0, lost = NULL WHERE id = 1",
                [],
            )?;
        }
    }
    Ok(())
}

/// Records a failed run; `in_store` is whether the destination did not answer.
pub(super) fn record_failure(
    tx: &Transaction<'_>,
    error: &str,
    at: Stamp,
    in_store: bool,
) -> Result<()> {
    tx.execute(
        "INSERT INTO backup_state (id, failures, last_error, last_failed_at, last_error_in_store) \
         VALUES (1, 1, ?1, ?2, ?3) ON CONFLICT (id) DO UPDATE SET \
         failures = failures + 1, last_error = ?1, last_failed_at = ?2, last_error_in_store = ?3, \
         lost = NULL",
        params![error, at, in_store],
    )?;
    Ok(())
}

/// Records which of the store's backups were found archived by the last look: those named in
/// `archived`, and no other.
pub(super) fn note_archived(tx: &Transaction<'_>, store: &str, archived: &[String]) -> Result<()> {
    let named = serde_json::to_string(archived)
        .map_err(|_| Refusal::internal("the archived backups did not print"))?;
    tx.prepare_cached(
        "UPDATE backups SET archived = name IN (SELECT value FROM json_each(?2)) \
         WHERE store_id = ?1",
    )?
    .execute(params![store, named])?;
    Ok(())
}

/// The names of the store's backups last found archived.
pub(super) fn archived_backups(tx: &Transaction<'_>, store: &str) -> Result<Vec<String>> {
    let mut statement = tx.prepare_cached(
        "SELECT name FROM backups WHERE store_id = ?1 AND archived = 1 ORDER BY name",
    )?;
    let names = statement
        .query_map([store], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(names)
}

/// Files the backup names with no recorded copy in its store; `None` if it is not recorded.
pub(super) fn files_waiting(tx: &Transaction<'_>, store: &str, name: &str) -> Result<Option<u64>> {
    let seq: Option<i64> = tx
        .prepare_cached("SELECT seq FROM backups WHERE store_id = ?1 AND name = ?2")?
        .query_row(params![store, name], |row| row.get(0))
        .optional()?;
    let Some(seq) = seq else {
        return Ok(None);
    };
    let named: Vec<String> = tx
        .prepare_cached(
            "SELECT hash FROM backup_files WHERE store_id = ?1 AND first_seq <= ?2 \
             AND (last_seq IS NULL OR last_seq >= ?2)",
        )?
        .query_map(params![store, seq], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let total = named.len();
    let held = blobs::held_in(tx, store, named)?.len();
    Ok(Some((total - held) as u64))
}

/// Marks backup `name` refused, so no listing confirms it and the next run deletes its manifest.
pub(super) fn refuse(tx: &Transaction<'_>, store: &str, name: &str) -> Result<()> {
    tx.prepare_cached("UPDATE backups SET refused = 1 WHERE store_id = ?1 AND name = ?2")?
        .execute(params![store, name])?;
    Ok(())
}

/// The backups of `store` refused after they were put.
pub(super) fn refused(tx: &Transaction<'_>, store: &str) -> Result<HashSet<String>> {
    Ok(tx
        .prepare_cached("SELECT name FROM backups WHERE store_id = ?1 AND refused = 1")?
        .query_map([store], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

/// Forgets refused backup `name` once its manifest is deleted, with the holds only it covered.
pub(super) fn forget_refused(tx: &Transaction<'_>, store: &str, name: &str) -> Result<()> {
    tx.prepare_cached("DELETE FROM backups WHERE store_id = ?1 AND name = ?2 AND refused = 1")?
        .execute(params![store, name])?;
    drop_uncovered(tx, store)
}

/// The caller holds `running` so the open files cannot change between planning and recording.
fn open_files(tx: &Transaction<'_>, store: &str) -> Result<HashSet<String>> {
    Ok(tx
        .prepare_cached("SELECT hash FROM backup_files WHERE store_id = ?1 AND last_seq IS NULL")?
        .query_map([store], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

/// Records the backup `name` about to be put in `store`, refusing a name already recorded.
pub(super) fn begin(tx: &Transaction<'_>, store: &str, name: &str) -> Result<i64> {
    let taken = tx
        .prepare_cached("SELECT 1 FROM backups WHERE store_id = ?1 AND name = ?2")?
        .exists(params![store, name])?;
    if taken || found::recorded(tx, store, name)? {
        return Err(Refusal::new(
            Code::Conflict,
            format!(
                "A backup named {name} is already recorded where backups go; the next run \
                 takes another name."
            ),
        ));
    }
    tx.prepare_cached("INSERT INTO backups (store_id, name) VALUES (?1, ?2)")?
        .execute(params![store, name])?;
    Ok(tx.last_insert_rowid())
}

/// Holds `hashes` from backup `seq` on, refusing one purged or dropped from `store` since its read.
fn open(
    tx: &Transaction<'_>,
    store: &str,
    seq: i64,
    hashes: &[String],
    in_store: &HashSet<String>,
) -> Result<()> {
    for hash in hashes {
        if !blobs::registered(tx, hash)? {
            return Err(Refusal::new(
                Code::Conflict,
                format!(
                    "The file {hash} the backup names was purged while the backup was read; \
                     the next run takes it again."
                ),
            ));
        }
        if in_store.contains(hash) && blobs::held_in(tx, store, [hash.clone()])?.is_empty() {
            return Err(Refusal::new(
                Code::Conflict,
                format!(
                    "The copy of the file {hash} where backups go was dropped while the backup \
                     was read; the next run takes the file again."
                ),
            ));
        }
    }
    let mut opening = tx.prepare_cached(
        "INSERT INTO backup_files (store_id, hash, first_seq) VALUES (?1, ?2, ?3) \
         ON CONFLICT (store_id, hash) DO UPDATE SET last_seq = NULL",
    )?;
    for hash in hashes {
        opening.execute(params![store, hash, seq])?;
    }
    Ok(())
}

/// Ends the run of each file the newest backup before `seq` named and backup `seq` does not.
fn close(tx: &Transaction<'_>, store: &str, seq: i64, hashes: &[String]) -> Result<()> {
    let mut closing = tx.prepare_cached(
        "UPDATE backup_files SET last_seq = ?3 \
         WHERE store_id = ?1 AND hash = ?2 AND last_seq IS NULL",
    )?;
    for hash in hashes {
        closing.execute(params![store, hash, seq - 1])?;
    }
    Ok(())
}

/// Of the files a backup names, those to open, and of those open now, those to close.
fn plan(open_now: &HashSet<String>, files: Vec<String>) -> (Vec<String>, Vec<String>) {
    let named: HashSet<String> = files.into_iter().collect();
    let closing = open_now.difference(&named).cloned().collect();
    let opening = named
        .into_iter()
        .filter(|hash| !open_now.contains(hash))
        .collect();
    (opening, closing)
}

/// How many files one write of a hold looks up and opens.
const HOLD_PAGE: usize = 5_000;

/// Records backup `name` and holds its files a page per write; a file open now is held already.
pub(super) async fn hold(
    app: &Arc<App>,
    store: &str,
    name: &str,
    files: Vec<String>,
    in_store: Vec<String>,
) -> Result<()> {
    let looked = store.to_string();
    let (mut opening, closing) = app
        .db
        .read(move |tx| Ok(plan(&open_files(tx, &looked)?, files)))
        .await?;
    let (held, recorded) = (store.to_string(), name.to_string());
    let seq = app
        .db
        .write(Write::own(), move |tx| begin(tx, &held, &recorded))
        .await?;
    // Closing first leaves an interrupted attempt open on only the files it names.
    for page in closing.chunks(HOLD_PAGE) {
        let (held, page) = (store.to_string(), page.to_vec());
        app.db
            .write(Write::own(), move |tx| close(tx, &held, seq, &page))
            .await?;
    }
    let in_store: Arc<HashSet<String>> = Arc::new(in_store.into_iter().collect());
    while !opening.is_empty() {
        let page = opening.split_off(opening.len().saturating_sub(HOLD_PAGE));
        let (held, in_store) = (store.to_string(), in_store.clone());
        app.db
            .write(Write::own(), move |tx| {
                open(tx, &held, seq, &page, &in_store)
            })
            .await?;
    }
    Ok(())
}

/// How many listings in a row must omit a backup thinning would delete before it is gone.
pub(super) const OMISSIONS: i64 = 3;

/// A backup as the database records it.
struct Recorded {
    seq: i64,
    name: String,
    confirmed: bool,
    refused: bool,
    omissions: i64,
}

/// The name of the newest backup recorded in `store` that was not refused.
pub(super) fn newest_backup(tx: &Transaction<'_>, store: &str) -> Result<Option<String>> {
    Ok(tx
        .prepare_cached(
            "SELECT name FROM backups WHERE store_id = ?1 AND refused = 0 \
             ORDER BY seq DESC LIMIT 1",
        )?
        .query_row([store], |row| row.get(0))
        .optional()?)
}

/// When the newest backup of `store` was taken, the instant its thinning judged by, unless `now`
/// is earlier: no thinning yet to come forgets less than one judging by the instant answered.
pub(super) fn last_thinned(tx: &Transaction<'_>, store: &str, now: Stamp) -> Result<Option<Stamp>> {
    let newest = newest_backup(tx, store)?;
    Ok(newest
        .as_deref()
        .and_then(parse)
        .map(|taken| taken.min(now)))
}

/// Forgets an omitted backup only where thinning at `at` deletes it, and none without `at`.
pub(super) fn reconcile(
    tx: &Transaction<'_>,
    store: &str,
    listed: &HashSet<String>,
    deleted: &HashSet<String>,
    at: Option<Stamp>,
) -> Result<()> {
    let recorded: Vec<Recorded> = tx
        .prepare_cached(
            "SELECT seq, name, confirmed, refused, omissions FROM backups WHERE store_id = ?1",
        )?
        .query_map([store], |row| {
            Ok(Recorded {
                seq: row.get(0)?,
                name: row.get(1)?,
                confirmed: row.get(2)?,
                refused: row.get(3)?,
                omissions: row.get(4)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    let newest = recorded
        .iter()
        .filter(|backup| !backup.refused)
        .map(|backup| backup.seq)
        .max();
    let mut shown =
        tx.prepare_cached("UPDATE backups SET confirmed = 1, omissions = 0 WHERE seq = ?1")?;
    let mut omitted = tx.prepare_cached("UPDATE backups SET omissions = ?2 WHERE seq = ?1")?;
    let mut forget = tx.prepare_cached("DELETE FROM backups WHERE seq = ?1")?;
    let remaining = Listing::of(listed.iter().filter(|name| !deleted.contains(*name)));
    for backup in recorded {
        let seq = backup.seq;
        if deleted.contains(&backup.name) {
            forget.execute([seq])?;
        } else if backup.refused {
            continue;
        } else if listed.contains(&backup.name) {
            if !backup.confirmed || backup.omissions > 0 {
                shown.execute([seq])?;
            }
        } else if Some(seq) != newest {
            if parse(&backup.name).is_none() {
                tracing::error!(
                    backup = %backup.name,
                    "A recorded backup's name does not read, so the files it names stay held"
                );
                continue;
            }
            let omissions = backup.omissions.saturating_add(1);
            if omissions >= OMISSIONS && at.is_some_and(|at| remaining.would_thin(&backup.name, at))
            {
                forget.execute([seq])?;
            } else {
                omitted.execute(params![seq, omissions])?;
            }
        }
    }
    drop_uncovered(tx, store)
}

/// Forgets the backups recorded in `store` and their holds; answers how many backups.
pub(super) fn forget_backups(tx: &Transaction<'_>, store: &str) -> Result<usize> {
    let put = tx
        .prepare_cached("DELETE FROM backups WHERE store_id = ?1")?
        .execute([store])?;
    tx.prepare_cached("DELETE FROM backup_files WHERE store_id = ?1")?
        .execute([store])?;
    tx.execute(
        "UPDATE backup_state SET backed_up = NULL, backed_up_version = NULL, last_backup = NULL, \
         last_backup_at = NULL, lost = NULL WHERE id = 1",
        [],
    )?;
    stock::forget_store(tx, store)?;
    Ok(put + found::forget_store(tx, store)?)
}

/// Deletes each hold of `store` no recorded backup covers; an open one needs only the newest.
fn drop_uncovered(tx: &Transaction<'_>, store: &str) -> Result<()> {
    tx.prepare_cached(
        "DELETE FROM backup_files WHERE store_id = ?1 AND CASE WHEN last_seq IS NULL \
         THEN first_seq > (SELECT coalesce(max(seq), 0) FROM backups WHERE store_id = ?1) \
         ELSE NOT EXISTS (SELECT 1 FROM backups b WHERE b.store_id = ?1 \
         AND b.seq BETWEEN backup_files.first_seq AND backup_files.last_seq) END",
    )?
    .execute([store])?;
    Ok(())
}

/// Settles the backups of `store` by its listing at `now`, as if no manifest in `withdrawn` were
/// there.
pub(super) fn settle(
    tx: &Transaction<'_>,
    store: &str,
    listed: impl Iterator<Item = String>,
    withdrawn: &HashSet<String>,
    now: Stamp,
) -> Result<()> {
    let listed: HashSet<String> = listed.filter(|name| !withdrawn.contains(name)).collect();
    let at = last_thinned(tx, store, now)?;
    reconcile(tx, store, &listed, &HashSet::new(), at)
}

/// Of `hashes`, those a backup of `store` that this instance keeps or found may name.
pub fn held(tx: &Transaction<'_>, store: &str, hashes: &[Hash]) -> Result<HashSet<Hash>> {
    let mut statement = tx.prepare_cached(
        "SELECT 1 FROM backup_files f JOIN backups b ON b.store_id = f.store_id \
         AND b.seq >= f.first_seq AND (f.last_seq IS NULL OR b.seq <= f.last_seq) \
         WHERE f.store_id = ?1 AND f.hash = ?2",
    )?;
    let mut held = HashSet::new();
    for hash in hashes {
        if statement.exists(params![store, hash.as_str()])?
            || found::names(tx, store, hash.as_str())?
        {
            held.insert(hash.clone());
        }
    }
    Ok(held)
}

/// Every file a backup of `store` that this instance keeps or found names.
pub(super) fn named_in(tx: &Transaction<'_>, store: &str) -> Result<BTreeSet<String>> {
    let mut named: BTreeSet<String> = tx
        .prepare_cached(
            "SELECT f.hash FROM backup_files f WHERE f.store_id = ?1 AND EXISTS \
             (SELECT 1 FROM backups b WHERE b.store_id = f.store_id AND b.seq >= f.first_seq \
             AND (f.last_seq IS NULL OR b.seq <= f.last_seq))",
        )?
        .query_map([store], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    named.extend(found::files_in(tx, store)?);
    Ok(named)
}

/// What the failure record says of a backup put without the files in `lost`.
fn lost_message(name: &str, lost: &[String]) -> Option<String> {
    if lost.is_empty() {
        return None;
    }
    let shown = first_ten(lost);
    let count = counted(lost.len(), "file", "files");
    Some(format!(
        "The backup {name} was put without {count} that no store could give when it was taken: \
         {shown}. A restore of it goes ahead without them. Upload their bytes again to back them \
         up."
    ))
}

#[cfg(test)]
pub(in crate::app::backups) mod tests {
    use rusqlite::Connection;

    use super::super::{doomed, name_of};
    use super::*;

    const BUCKET: &str = "bucket";
    pub(in crate::app::backups) const HOUR_MS: i64 = 3_600_000;
    const DAY_MS: i64 = 24 * HOUR_MS;

    fn database() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&conn).unwrap();
        conn
    }

    pub(in crate::app::backups) fn hash(letter: char) -> Hash {
        Hash::parse(&format!("sha256:{}", letter.to_string().repeat(64))).unwrap()
    }

    fn numbered(index: usize) -> Hash {
        Hash::parse(&format!("sha256:{index:064x}")).unwrap()
    }

    /// `hours` after the first backup.
    fn at(hours: i64) -> Stamp {
        Stamp::read("2026-11-01T00:00:00.000Z")
            .unwrap()
            .plus_ms(hours * HOUR_MS)
            .unwrap()
    }

    fn named(hours: i64) -> String {
        name_of(at(hours))
    }

    /// Registers each blob with a copy in `BUCKET`.
    fn registered(tx: &Transaction<'_>, hashes: &[&Hash]) {
        tx.execute(
            "INSERT OR IGNORE INTO stores (id, kind, locator, attached_at) \
             VALUES (?1, 's3', 'bucket', '2026-11-01T00:00:00.000Z')",
            [BUCKET],
        )
        .unwrap();
        for hash in hashes {
            tx.execute(
                "INSERT INTO blobs (hash, mime_type, size_bytes, recorded_at) \
                 VALUES (?1, 'text/plain', 1, '2026-11-01T00:00:00.000Z')",
                [hash.as_str()],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO blob_copies (hash, store_id, object, written, recorded_at) \
                 VALUES (?1, ?2, ?1, 1, '2026-11-01T00:00:00.000Z')",
                params![hash.as_str(), BUCKET],
            )
            .unwrap();
        }
    }

    fn drop_copy(tx: &Transaction<'_>, hash: &Hash) {
        tx.execute(
            "DELETE FROM blob_copies WHERE hash = ?1 AND store_id = ?2",
            params![hash.as_str(), BUCKET],
        )
        .unwrap();
    }

    fn files(hashes: &[&Hash]) -> Vec<String> {
        hashes
            .iter()
            .map(|hash| hash.as_str().to_string())
            .collect()
    }

    /// What `hold` writes against the snapshot `in_store`, stopping before the opens if told.
    fn attempt(
        tx: &Transaction<'_>,
        store: &str,
        name: &str,
        named: &[String],
        in_store: &[String],
        interrupted: bool,
    ) -> Result<()> {
        let (opening, closing) = plan(&open_files(tx, store)?, named.to_vec());
        let seq = begin(tx, store, name)?;
        close(tx, store, seq, &closing)?;
        if interrupted {
            return Ok(());
        }
        open(
            tx,
            store,
            seq,
            &opening,
            &in_store.iter().cloned().collect(),
        )
    }

    /// What `hold` writes, the copies of the snapshot being those in `BUCKET` now.
    fn hold(tx: &Transaction<'_>, store: &str, name: &str, named: &[String]) -> Result<()> {
        let in_store = super::blobs::held_in(tx, store, named.iter().cloned())?;
        attempt(tx, store, name, named, &in_store, false)
    }

    fn names(listed: &[&str]) -> HashSet<String> {
        listed.iter().map(|name| name.to_string()).collect()
    }

    /// One backup at the start of each day in `days` after the first backup.
    fn daily(days: std::ops::RangeInclusive<i64>) -> Vec<String> {
        days.map(|day| named(day * 24)).collect()
    }

    fn refs(names: &[String]) -> Vec<&str> {
        names.iter().map(String::as_str).collect()
    }

    fn settled(tx: &Transaction<'_>, listed: &[&str], deleted: &[&str], now: Stamp) {
        reconcile(tx, BUCKET, &names(listed), &names(deleted), Some(now)).unwrap();
    }

    #[test]
    fn a_backup_listings_omit_after_the_clock_is_put_back_keeps_its_holds_while_thinning_keeps_it()
    {
        let mut conn = database();
        let tx = conn.transaction().unwrap();
        let a = hash('a');
        registered(&tx, &[&a]);
        let mut listed = daily(1..=32);
        for name in &listed {
            hold(&tx, BUCKET, name, &[]).unwrap();
        }
        // The clock is put back before those 32 days; a new backup holds a file.
        let fresh = named(0);
        hold(&tx, BUCKET, &fresh, &files(&[&a])).unwrap();
        record_put(&tx, BUCKET, 0, &fresh, at(0), &[]).unwrap();
        let next = named(1);
        hold(&tx, BUCKET, &next, &[]).unwrap();
        listed.push(next);
        let mut complete = listed.clone();
        complete.push(fresh.clone());
        assert!(!doomed(&complete, at(1)).contains(&fresh));
        assert_eq!(held_of(&tx, &[&a]), ['a']);
        for hour in 1..=3 {
            settled(&tx, &refs(&listed), &[], at(hour));
        }
        assert_eq!(
            held_of(&tx, &[&a]),
            ['a'],
            "listings omitting it released a backup thinning keeps"
        );
    }

    fn held_of(tx: &Transaction<'_>, hashes: &[&Hash]) -> Vec<char> {
        held_in(tx, BUCKET, hashes)
    }

    fn held_in(tx: &Transaction<'_>, store: &str, hashes: &[&Hash]) -> Vec<char> {
        let asked: Vec<Hash> = hashes.iter().map(|hash| (*hash).clone()).collect();
        let held = held(tx, store, &asked).unwrap();
        let mut letters: Vec<char> = held
            .iter()
            .map(|hash| hash.hex().chars().next().unwrap())
            .collect();
        letters.sort();
        letters
    }

    fn count(tx: &Transaction<'_>, sql: &str) -> i64 {
        tx.query_row(sql, [], |row| row.get(0)).unwrap()
    }

    #[test]
    fn a_file_is_held_while_a_kept_backup_named_it_and_let_go_once_thinning_deletes_it() {
        let mut conn = database();
        let tx = conn.transaction().unwrap();
        let (a, b, c) = (hash('a'), hash('b'), hash('c'));
        registered(&tx, &[&a, &b, &c]);
        let (first, second, third) = (named(0), named(1), named(2));

        hold(&tx, BUCKET, &first, &files(&[&a, &b])).unwrap();
        hold(&tx, BUCKET, &second, &files(&[&b])).unwrap();
        settled(&tx, &[&first, &second], &[], at(2));
        assert_eq!(held_of(&tx, &[&a, &b, &c]), ['a', 'b']);

        hold(&tx, BUCKET, &third, &files(&[&b])).unwrap();
        settled(&tx, &[&first, &second, &third], &[&first], at(3));
        assert_eq!(held_of(&tx, &[&a, &b, &c]), ['b']);
        assert_eq!(count(&tx, "SELECT COUNT(*) FROM backup_files"), 1);
    }

    #[test]
    fn a_file_named_again_after_a_gap_is_held_by_the_backup_before_the_gap() {
        let mut conn = database();
        let tx = conn.transaction().unwrap();
        let a = hash('a');
        registered(&tx, &[&a]);
        let backups: Vec<String> = (0..4).map(named).collect();

        hold(&tx, BUCKET, &backups[0], &files(&[&a])).unwrap();
        hold(&tx, BUCKET, &backups[1], &[]).unwrap();
        hold(&tx, BUCKET, &backups[2], &files(&[&a])).unwrap();
        hold(&tx, BUCKET, &backups[3], &[]).unwrap();
        settled(
            &tx,
            &[&backups[0], &backups[3]],
            &[&backups[1], &backups[2]],
            at(4),
        );
        assert_eq!(held_of(&tx, &[&a]), ['a']);
        settled(&tx, &[&backups[3]], &[&backups[0]], at(4));
        assert!(held_of(&tx, &[&a]).is_empty());
    }

    #[test]
    fn a_name_a_kept_backup_has_is_not_taken_again_and_its_holds_stay() {
        let mut conn = database();
        let tx = conn.transaction().unwrap();
        let a = hash('a');
        registered(&tx, &[&a]);

        hold(&tx, BUCKET, &named(0), &files(&[&a])).unwrap();
        hold(&tx, BUCKET, &named(1), &[]).unwrap();
        let refused = hold(&tx, BUCKET, &named(0), &[]).unwrap_err();
        assert_eq!(refused.code, Code::Conflict);
        assert_eq!(held_of(&tx, &[&a]), ['a']);
    }

    #[test]
    fn an_attempt_listings_omit_keeps_its_holds_until_one_names_it() {
        let mut conn = database();
        let tx = conn.transaction().unwrap();
        let a = hash('a');
        registered(&tx, &[&a]);
        let (late, next) = (named(0), named(1));

        hold(&tx, BUCKET, &late, &files(&[&a])).unwrap();
        settled(&tx, &[], &[], at(1));
        hold(&tx, BUCKET, &next, &[]).unwrap();
        record_put(&tx, BUCKET, 0, &next, at(1), &[]).unwrap();
        settled(&tx, &[&next], &[], at(1));
        assert_eq!(held_of(&tx, &[&a]), ['a']);

        settled(&tx, &[&late, &next], &[], at(2));
        assert_eq!(
            count(&tx, "SELECT COUNT(*) FROM backups WHERE confirmed = 0"),
            0
        );
        assert_eq!(held_of(&tx, &[&a]), ['a']);
    }

    #[test]
    fn a_refused_backup_no_listing_confirms_holds_its_files_until_it_is_forgotten() {
        let mut conn = database();
        let tx = conn.transaction().unwrap();
        let (a, b) = (hash('a'), hash('b'));
        registered(&tx, &[&a, &b]);
        let (kept, late) = (named(0), named(1));

        hold(&tx, BUCKET, &kept, &files(&[&a])).unwrap();
        record_put(&tx, BUCKET, 0, &kept, at(0), &[]).unwrap();
        hold(&tx, BUCKET, &late, &files(&[&b])).unwrap();
        refuse(&tx, BUCKET, &late).unwrap();
        for hour in 1..=OMISSIONS {
            settled(&tx, &[&kept, &late], &[], at(hour + 100 * 24));
        }
        assert_eq!(
            count(&tx, "SELECT COUNT(*) FROM backups WHERE confirmed = 1"),
            1,
            "a listing confirmed a refused backup"
        );
        assert_eq!(held_of(&tx, &[&a, &b]), ['a', 'b']);
        assert_eq!(refused(&tx, BUCKET).unwrap(), names(&[&late]));
        assert_eq!(last_thinned(&tx, BUCKET, at(5)).unwrap(), Some(at(0)));

        forget_refused(&tx, BUCKET, &kept).unwrap();
        forget_refused(&tx, BUCKET, &late).unwrap();
        assert_eq!(count(&tx, "SELECT COUNT(*) FROM backups"), 1);
        assert_eq!(held_of(&tx, &[&a, &b]), ['a']);
    }

    #[test]
    fn a_kept_backup_one_listing_omits_keeps_its_holds_until_it_is_deleted() {
        let mut conn = database();
        let tx = conn.transaction().unwrap();
        let a = hash('a');
        registered(&tx, &[&a]);
        let (first, second) = (named(0), named(1));

        hold(&tx, BUCKET, &first, &files(&[&a])).unwrap();
        record_put(&tx, BUCKET, 0, &first, at(0), &[]).unwrap();
        hold(&tx, BUCKET, &second, &[]).unwrap();
        settled(&tx, &[&second], &[], at(1));
        assert_eq!(held_of(&tx, &[&a]), ['a']);

        settled(&tx, &[&second], &[&first], at(1));
        assert!(held_of(&tx, &[&a]).is_empty());
    }

    #[test]
    fn a_backup_waits_for_each_file_it_names_that_its_store_holds_no_copy_of() {
        let mut conn = database();
        let tx = conn.transaction().unwrap();
        let (a, b, c) = (hash('a'), hash('b'), hash('c'));
        registered(&tx, &[&a, &b, &c]);
        drop_copy(&tx, &c);
        hold(&tx, BUCKET, &named(0), &files(&[&a, &c])).unwrap();
        hold(&tx, BUCKET, &named(1), &files(&[&a, &b])).unwrap();
        assert_eq!(files_waiting(&tx, BUCKET, &named(0)).unwrap(), Some(1));
        assert_eq!(files_waiting(&tx, BUCKET, &named(1)).unwrap(), Some(0));

        drop_copy(&tx, &b);
        assert_eq!(files_waiting(&tx, BUCKET, &named(1)).unwrap(), Some(1));
        tx.execute(
            "INSERT INTO blob_copies (hash, store_id, object, written, recorded_at) \
             VALUES (?1, ?2, 'found', 0, '2026-11-01T00:00:00.000Z')",
            params![b.as_str(), BUCKET],
        )
        .unwrap();
        assert_eq!(files_waiting(&tx, BUCKET, &named(1)).unwrap(), Some(0));
        assert_eq!(files_waiting(&tx, "elsewhere", &named(1)).unwrap(), None);
    }

    #[test]
    fn a_kept_backup_one_listing_omits_after_a_failed_attempt_keeps_its_files_past_retention() {
        let mut conn = database();
        let tx = conn.transaction().unwrap();
        let a = hash('a');
        registered(&tx, &[&a]);
        let (kept, failed) = (named(0), named(1));

        hold(&tx, BUCKET, &kept, &files(&[&a])).unwrap();
        record_put(&tx, BUCKET, 0, &kept, at(0), &[]).unwrap();
        hold(&tx, BUCKET, &failed, &[]).unwrap();
        settled(&tx, &refs(&daily(1..=40)), &[], at(40 * 24));

        assert_eq!(held_of(&tx, &[&a]), ['a']);
        assert_eq!(count(&tx, "SELECT COUNT(*) FROM backups"), 2);
    }

    #[test]
    fn a_backup_is_forgotten_once_three_listings_omit_it_and_thinning_over_them_would_delete_it() {
        let mut conn = database();
        let tx = conn.transaction().unwrap();
        let a = hash('a');
        registered(&tx, &[&a]);
        let (lost, next) = (named(0), named(1));

        hold(&tx, BUCKET, &lost, &files(&[&a])).unwrap();
        settled(&tx, &[], &[], at(0).plus_ms(400 * DAY_MS).unwrap());
        assert_eq!(held_of(&tx, &[&a]), ['a']);

        hold(&tx, BUCKET, &next, &[]).unwrap();
        let (month, more) = (daily(1..=30), daily(1..=32));
        let mut ahead = month.clone();
        ahead.push(named(400 * 24));
        settled(&tx, &[], &[], at(1));
        settled(&tx, &refs(&month), &[], at(2));
        settled(&tx, &refs(&ahead), &[], at(3));
        assert_eq!(held_of(&tx, &[&a]), ['a']);
        settled(&tx, &refs(&ahead), &[], at(31 * 24));
        assert_eq!(held_of(&tx, &[&a]), ['a']);
        settled(&tx, &refs(&more), &[], at(32 * 24));
        assert!(held_of(&tx, &[&a]).is_empty());
        assert_eq!(count(&tx, "SELECT COUNT(*) FROM backups"), 1);
        assert_eq!(count(&tx, "SELECT COUNT(*) FROM backup_files"), 0);
    }

    #[test]
    fn a_listing_that_shows_a_backup_again_restarts_the_count_of_listings_that_omit_it() {
        let mut conn = database();
        let tx = conn.transaction().unwrap();
        let (a, lost) = (hash('a'), named(0));
        registered(&tx, &[&a]);
        let later = daily(1..=40);
        let mut showing = later.clone();
        showing.push(lost.clone());
        let after = |hours: i64| at(41 * 24 + hours);

        hold(&tx, BUCKET, &lost, &files(&[&a])).unwrap();
        hold(&tx, BUCKET, &named(1), &[]).unwrap();
        settled(&tx, &refs(&later), &[], after(1));
        settled(&tx, &refs(&later), &[], after(2));
        settled(&tx, &refs(&showing), &[], after(3));
        settled(&tx, &refs(&later), &[], after(4));
        settled(&tx, &refs(&later), &[], after(5));
        assert_eq!(held_of(&tx, &[&a]), ['a']);
        settled(&tx, &refs(&later), &[], after(6));
        assert!(held_of(&tx, &[&a]).is_empty());
    }

    #[test]
    fn a_recorded_name_that_does_not_read_keeps_its_holds() {
        let mut conn = database();
        let tx = conn.transaction().unwrap();
        let a = hash('a');
        registered(&tx, &[&a]);

        hold(&tx, BUCKET, "stray.tar", &files(&[&a])).unwrap();
        hold(&tx, BUCKET, &named(0), &[]).unwrap();
        let later = daily(1..=40);
        for hours in 1..=3 {
            settled(&tx, &refs(&later), &[], at(hours));
        }
        assert_eq!(held_of(&tx, &[&a]), ['a']);
    }

    #[test]
    fn outside_thinning_omitted_backups_are_judged_by_the_newest_backup_or_an_earlier_clock() {
        let mut conn = database();
        let tx = conn.transaction().unwrap();
        assert_eq!(last_thinned(&tx, BUCKET, at(9)).unwrap(), None);
        hold(&tx, BUCKET, &named(7), &[]).unwrap();
        hold(&tx, BUCKET, &named(5), &[]).unwrap();
        assert_eq!(last_thinned(&tx, BUCKET, at(9)).unwrap(), Some(at(5)));
        assert_eq!(last_thinned(&tx, BUCKET, at(3)).unwrap(), Some(at(3)));
        hold(&tx, BUCKET, "stray.tar", &[]).unwrap();
        assert_eq!(last_thinned(&tx, BUCKET, at(9)).unwrap(), None);
    }

    #[test]
    fn interrupted_attempts_hold_rows_bounded_by_retention_and_clear_them_once_forgotten() {
        let mut conn = database();
        let tx = conn.transaction().unwrap();
        let hashes: Vec<Hash> = (0..1_000).map(numbered).collect();
        registered(&tx, &hashes.iter().collect::<Vec<_>>());

        let mut listed: Vec<String> = Vec::new();
        for (hour, hash) in hashes.iter().enumerate() {
            let hour = hour as i64;
            let gone = doomed(&listed, at(hour));
            listed.retain(|name| !gone.contains(name));
            settled(&tx, &refs(&listed), &refs(&gone), at(hour));
            let file = files(&[hash]);
            let interrupted = hour % 2 == 1;
            attempt(&tx, BUCKET, &named(hour), &file, &file, interrupted).unwrap();
            if !interrupted {
                listed.push(named(hour));
            }
        }
        let recorded = count(&tx, "SELECT COUNT(*) FROM backups");
        let open = count(
            &tx,
            "SELECT COUNT(*) FROM backup_files WHERE last_seq IS NULL",
        );
        let interrupted_kept = recorded - listed.len() as i64;
        // Those of the last day, and the newest of each of 31 days, which thinning keeps.
        assert!(
            (12..=13 + 31).contains(&interrupted_kept),
            "{interrupted_kept}"
        );
        assert_eq!(open, 0, "{open}");
        assert!(
            held(&tx, BUCKET, &hashes[998..])
                .unwrap()
                .contains(&hashes[998])
        );
        assert!(held(&tx, BUCKET, &hashes[1..100]).unwrap().is_empty());

        let last = named(2_000 + 32 * 24);
        hold(&tx, BUCKET, &last, &[]).unwrap();
        let later: Vec<String> = (0..=32).map(|day| named(2_000 + day * 24)).collect();
        settled(&tx, &[], &[], at(1_000));
        for hours in 1..=2 {
            settled(&tx, &refs(&later), &[], at(2_000 + 32 * 24 + hours));
        }
        assert_eq!(count(&tx, "SELECT COUNT(*) FROM backups"), 1);
        assert_eq!(count(&tx, "SELECT COUNT(*) FROM backup_files"), 0);
    }

    #[test]
    fn a_backup_never_put_holds_nothing_and_another_bucket_keeps_its_holds_after_a_thinning() {
        let mut conn = database();
        let tx = conn.transaction().unwrap();
        let (a, b) = (hash('a'), hash('b'));
        registered(&tx, &[&a, &b]);
        let (earlier, first, second) = (named(0), named(1), named(2));

        hold(&tx, "earlier bucket", &earlier, &files(&[&a])).unwrap();
        hold(&tx, BUCKET, &first, &files(&[&a])).unwrap();
        hold(&tx, BUCKET, &second, &files(&[&b])).unwrap();
        assert_eq!(held_of(&tx, &[&a, &b]), ['a', 'b']);

        settled(&tx, &[&second], &[&first], at(3));
        assert_eq!(held_of(&tx, &[&a, &b]), ['b']);
        assert_eq!(held_in(&tx, "earlier bucket", &[&a, &b]), ['a']);
        let recorded: Vec<String> = tx
            .prepare("SELECT store_id || '/' || name FROM backups ORDER BY seq")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(|row| row.unwrap())
            .collect();
        assert_eq!(
            recorded,
            [
                format!("earlier bucket/{earlier}"),
                format!("bucket/{second}")
            ]
        );
        assert_eq!(count(&tx, "SELECT COUNT(*) FROM backup_files"), 2);
    }

    #[test]
    fn a_file_held_in_one_bucket_stays_held_across_another_buckets_thinning() {
        let mut conn = database();
        let tx = conn.transaction().unwrap();
        let x = hash('a');
        registered(&tx, &[&x]);
        let (a1, b1, a2) = (named(0), named(1), named(2));

        hold(&tx, "bucket A", &a1, &files(&[&x])).unwrap();
        reconcile(&tx, "bucket A", &names(&[&a1]), &names(&[]), Some(at(0))).unwrap();
        hold(&tx, "bucket B", &b1, &[]).unwrap();
        reconcile(&tx, "bucket B", &names(&[&b1]), &names(&[]), Some(at(1))).unwrap();
        hold(&tx, "bucket A", &a2, &[]).unwrap();
        reconcile(
            &tx,
            "bucket A",
            &names(&[&a1, &a2]),
            &names(&[]),
            Some(at(2)),
        )
        .unwrap();

        assert_eq!(held_in(&tx, "bucket A", &[&x]), ['a']);
    }

    #[test]
    fn a_found_backup_holds_its_files_until_listings_omit_it_and_thinning_over_them_would_delete_it()
     {
        let mut conn = database();
        let tx = conn.transaction().unwrap();
        let (a, b) = (hash('a'), hash('b'));
        registered(&tx, &[&a, &b]);
        let found = named(5);
        tx.execute(
            "INSERT INTO found_backups (store_id, name, files_read) VALUES (?1, ?2, 1)",
            params![BUCKET, found],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO found_backup_files (seq, hash) SELECT seq, ?1 FROM found_backups",
            [a.as_str()],
        )
        .unwrap();
        assert_eq!(held_of(&tx, &[&a, &b]), ['a']);
        assert_eq!(begin(&tx, BUCKET, &found).unwrap_err().code, Code::Conflict);

        let mut ahead = daily(1..=30);
        ahead.push(named(400 * 24));
        for now in [at(6), at(7), at(8)] {
            found::settle(&tx, BUCKET, &names(&refs(&ahead)), Some(now)).unwrap();
        }
        assert_eq!(held_of(&tx, &[&a, &b]), ['a']);
        found::settle(&tx, BUCKET, &names(&refs(&daily(1..=32))), Some(at(9))).unwrap();
        assert_eq!(held_of(&tx, &[&a, &b]), ['a']);
        found::settle(
            &tx,
            BUCKET,
            &names(&refs(&daily(1..=32))),
            Some(at(33 * 24)),
        )
        .unwrap();
        assert!(held_of(&tx, &[&a, &b]).is_empty());
        assert_eq!(count(&tx, "SELECT COUNT(*) FROM found_backup_files"), 0);
    }

    #[test]
    fn a_backup_is_refused_when_a_file_its_snapshot_held_was_purged_before_the_hold() {
        let mut conn = database();
        let tx = conn.transaction().unwrap();
        let (a, b) = (hash('a'), hash('b'));
        registered(&tx, &[&a]);

        hold(&tx, BUCKET, &named(0), &files(&[&a])).unwrap();
        tx.execute("DELETE FROM blobs WHERE hash = ?1", [a.as_str()])
            .unwrap();
        // Held since the first backup, so a second one naming it is not refused.
        hold(&tx, BUCKET, &named(1), &files(&[&a])).unwrap();

        let refused = hold(&tx, BUCKET, &named(2), &files(&[&a, &b])).unwrap_err();
        assert_eq!(refused.code, Code::Conflict);
        assert!(refused.message.contains(b.as_str()), "{}", refused.message);
    }

    #[test]
    fn a_backup_is_refused_when_a_copy_its_snapshot_found_in_the_bucket_was_dropped_before_the_hold()
     {
        let mut conn = database();
        let tx = conn.transaction().unwrap();
        let (a, b) = (hash('a'), hash('b'));
        registered(&tx, &[&a, &b]);
        let snapshot = files(&[&a, &b]);

        drop_copy(&tx, &b);
        let refused = attempt(&tx, BUCKET, &named(0), &snapshot, &snapshot, false).unwrap_err();
        assert_eq!(refused.code, Code::Conflict);
        assert!(refused.message.contains(b.as_str()), "{}", refused.message);

        attempt(&tx, BUCKET, &named(1), &snapshot, &files(&[&a]), false).unwrap();
        assert_eq!(held_of(&tx, &[&a, &b]), ['a', 'b']);
    }

    #[test]
    fn a_refused_manifest_still_listed_does_not_count_toward_forgetting_a_backup() {
        let mut conn = database();
        let tx = conn.transaction().unwrap();
        let (a, b) = (hash('a'), hash('b'));
        registered(&tx, &[&a, &b]);
        let (kept, late, newest) = (named(0), named(1), named(48));
        hold(&tx, BUCKET, &kept, &files(&[&a])).unwrap();
        record_put(&tx, BUCKET, 0, &kept, at(0), &[]).unwrap();
        hold(&tx, BUCKET, &late, &files(&[&a])).unwrap();
        refuse(&tx, BUCKET, &late).unwrap();
        hold(&tx, BUCKET, &newest, &files(&[&b])).unwrap();
        record_put(&tx, BUCKET, 0, &newest, at(48), &[]).unwrap();
        settled(&tx, &[&kept, &late, &newest], &[], at(48));
        let listing = || [late.clone(), newest.clone()].into_iter();
        let withdrawn = names(&[&late]);

        for _ in 0..OMISSIONS {
            settle(&tx, BUCKET, listing(), &withdrawn, at(72)).unwrap();
        }
        let recorded = |tx: &Transaction<'_>| {
            count(
                tx,
                &format!("SELECT COUNT(*) FROM backups WHERE name = '{kept}'"),
            )
        };
        assert_eq!(recorded(&tx), 1, "the refused manifest counted");

        settle(&tx, BUCKET, listing(), &HashSet::new(), at(72)).unwrap();
        assert_eq!(recorded(&tx), 0, "a later backup that day does not thin it");
    }
}
