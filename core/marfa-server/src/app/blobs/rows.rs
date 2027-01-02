use std::collections::{BTreeMap, HashSet};

use rusqlite::types::ValueRef;
use rusqlite::{OptionalExtension, Transaction, params, params_from_iter};
use serde_json::Value;

use super::Blob;
use super::hash::Hash;
use super::references::Row;
use crate::app::clock::{Stamp, Unread, readable};
use crate::app::refusal::{Refusal, Result};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lender {
    Item {
        type_id: String,
    },
    Edge {
        edge_type: String,
        from_type: String,
    },
    Extension {
        namespace: String,
        item_type: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    pub store_id: String,
    pub object: String,
    pub written: bool,
    pub unread: bool,
}

impl Held {
    pub fn vouches(&self) -> bool {
        self.written && !self.unread
    }
}

#[derive(Clone, Debug)]
pub struct CopyRecord {
    pub store_id: String,
    pub kind: String,
    pub detached: bool,
    pub recorded_at: String,
    pub verified_at: Option<String>,
}

#[derive(Clone, Debug)]
pub struct StoreRecord {
    pub id: String,
    pub kind: String,
    pub locator: String,
    pub attached_at: String,
    pub detached_at: Option<String>,
    pub error: Option<String>,
}

fn unread(what: &str) -> Refusal {
    Refusal::internal(&format!("a stored {what} does not read"))
}

/// A stored object name, which must be empty for a store on a disk and, for an object store,
/// the blob's own hex and a name of one write, so that it can never name another blob.
fn object_of(hash: &Hash, kind: &str, object: String) -> Result<String> {
    let fits = match kind {
        "disk" | "folder" => object.is_empty(),
        "s3" => object
            .strip_prefix(hash.hex())
            .and_then(|rest| rest.strip_prefix('/'))
            .is_some_and(|write| {
                !write.is_empty() && write.bytes().all(|byte| byte.is_ascii_hexdigit())
            }),
        _ => false,
    };
    if fits {
        Ok(object)
    } else {
        Err(unread("blob object"))
    }
}

pub fn find(tx: &Transaction<'_>, hash: &Hash) -> Result<Option<Blob>> {
    let row = tx
        .query_row(
            "SELECT mime_type, size_bytes FROM blobs WHERE hash = ?1",
            [hash.as_str()],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
        )
        .optional()?;
    row.map(|(mime_type, size)| {
        Ok(Blob {
            hash: hash.clone(),
            mime_type,
            size_bytes: u64::try_from(size).map_err(|_| unread("blob size"))?,
        })
    })
    .transpose()
}

pub fn lenders<'a, 'c>(tx: &'a Transaction<'c>, hash: &'a Hash) -> Lenders<'a, 'c> {
    Lenders {
        tx,
        hash,
        after: Some(Default::default()),
        deepest: 0,
    }
}

// Separate ranges avoid scanning duplicates with SQLite's row-value comparisons.
const LENDER_AFTER: [&str; 4] = [
    "SELECT kind, item_type, edge_type, namespace FROM blob_references \
     WHERE hash = ?1 AND lends = 1 AND kind > ?2 \
     ORDER BY kind, item_type, edge_type, namespace LIMIT 1",
    "SELECT kind, item_type, edge_type, namespace FROM blob_references \
     WHERE hash = ?1 AND lends = 1 AND kind = ?2 AND item_type > ?3 \
     ORDER BY item_type, edge_type, namespace LIMIT 1",
    "SELECT kind, item_type, edge_type, namespace FROM blob_references \
     WHERE hash = ?1 AND lends = 1 AND kind = ?2 AND item_type = ?3 AND edge_type > ?4 \
     ORDER BY edge_type, namespace LIMIT 1",
    "SELECT kind, item_type, edge_type, namespace FROM blob_references \
     WHERE hash = ?1 AND lends = 1 AND kind = ?2 AND item_type = ?3 AND edge_type = ?4 \
     AND namespace > ?5 ORDER BY namespace LIMIT 1",
];

pub struct Lenders<'a, 'c> {
    tx: &'a Transaction<'c>,
    hash: &'a Hash,
    after: Option<[String; 4]>,
    /// Only the first query has a bound before any answer is read.
    deepest: usize,
}

impl Lenders<'_, '_> {
    fn step(&self, after: &[String; 4]) -> Result<Option<[String; 4]>> {
        for depth in (0..=self.deepest).rev() {
            let bound = after[..=depth].iter().map(String::as_str);
            let found = self
                .tx
                .prepare_cached(LENDER_AFTER[depth])?
                .query_row(
                    params_from_iter(std::iter::once(self.hash.as_str()).chain(bound)),
                    |row| Ok([row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?]),
                )
                .optional()?;
            if found.is_some() {
                return Ok(found);
            }
        }
        Ok(None)
    }
}

impl Iterator for Lenders<'_, '_> {
    type Item = Result<Lender>;

    fn next(&mut self) -> Option<Self::Item> {
        let after = self.after.take()?;
        let [kind, item_type, edge_type, namespace] = match self.step(&after) {
            Ok(Some(found)) => {
                self.after = Some(found.clone());
                self.deepest = LENDER_AFTER.len() - 1;
                found
            }
            Ok(None) => return None,
            Err(error) => return Some(Err(error)),
        };
        Some(match kind.as_str() {
            "item" => Ok(Lender::Item { type_id: item_type }),
            "edge" => Ok(Lender::Edge {
                edge_type,
                from_type: item_type,
            }),
            "extension" => Ok(Lender::Extension {
                namespace,
                item_type,
            }),
            _ => Err(unread("reference")),
        })
    }
}

fn keyed(row: Row<'_>) -> (&'static str, i64, &str, i64) {
    match row {
        Row::Item(seq) => ("item", seq, "", 0),
        Row::Edge(seq) => ("edge", seq, "", 0),
        Row::Extension(seq, namespace) => ("extension", seq, namespace, 0),
        Row::Version(seq, version) => ("version", seq, "", version),
        Row::Owner => ("owner", 0, "", 0),
    }
}

pub fn references(tx: &Transaction<'_>, row: Row<'_>) -> Result<BTreeMap<String, bool>> {
    let (kind, seq, namespace, version) = keyed(row);
    let mut statement = tx.prepare_cached(
        "SELECT hash, lends FROM blob_references \
         WHERE kind = ?1 AND seq = ?2 AND namespace = ?3 AND version = ?4",
    )?;
    let rows = statement.query_map(params![kind, seq, namespace, version], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, bool>(1)?))
    })?;
    Ok(rows.collect::<std::result::Result<_, _>>()?)
}

fn types(tx: &Transaction<'_>, row: Row<'_>) -> Result<(String, String)> {
    let found = match row {
        Row::Item(seq) | Row::Extension(seq, _) => tx
            .prepare_cached("SELECT type, '' FROM items WHERE seq = ?1")?
            .query_row([seq], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?,
        Row::Edge(seq) => tx
            .prepare_cached(
                "SELECT s.type, e.edge_type FROM edges e JOIN items s ON s.id = e.from_id \
                 WHERE e.seq = ?1",
            )?
            .query_row([seq], |row| Ok((row.get(0)?, row.get(1)?)))
            .optional()?,
        Row::Version(..) | Row::Owner => Some((String::new(), String::new())),
    };
    found.ok_or_else(|| Refusal::internal("a reference names a row that is not written"))
}

pub fn reference(tx: &Transaction<'_>, row: Row<'_>, hash: &str, lends: bool) -> Result<()> {
    let (kind, seq, namespace, version) = keyed(row);
    let (item_type, edge_type) = types(tx, row)?;
    tx.prepare_cached(
        "INSERT INTO blob_references \
         (hash, kind, seq, namespace, version, lends, item_type, edge_type) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?
    .execute(params![
        hash, kind, seq, namespace, version, lends, item_type, edge_type
    ])?;
    tx.prepare_cached("DELETE FROM blob_orphans WHERE hash = ?1")?
        .execute([hash])?;
    Ok(())
}

pub fn unreference(tx: &Transaction<'_>, row: Row<'_>, hash: &str) -> Result<()> {
    let (kind, seq, namespace, version) = keyed(row);
    tx.prepare_cached(
        "DELETE FROM blob_references \
         WHERE hash = ?1 AND kind = ?2 AND seq = ?3 AND namespace = ?4 AND version = ?5",
    )?
    .execute(params![hash, kind, seq, namespace, version])?;
    Ok(())
}

pub fn forget(tx: &Transaction<'_>, row: Row<'_>) -> Result<()> {
    let (kind, seq, namespace, version) = keyed(row);
    tx.prepare_cached(
        "DELETE FROM blob_references \
         WHERE kind = ?1 AND seq = ?2 AND namespace = ?3 AND version = ?4",
    )?
    .execute(params![kind, seq, namespace, version])?;
    Ok(())
}

pub fn forget_item(tx: &Transaction<'_>, seq: i64) -> Result<()> {
    tx.prepare_cached(
        "DELETE FROM blob_references WHERE kind IN ('item', 'extension', 'version') AND seq = ?1",
    )?
    .execute([seq])?;
    Ok(())
}

pub fn keep_version(tx: &Transaction<'_>, seq: i64) -> Result<()> {
    tx.prepare_cached(
        "INSERT INTO blob_references \
         (hash, kind, seq, namespace, version, lends, item_type, edge_type) \
         SELECT r.hash, 'version', r.seq, '', i.version, 0, '', '' \
         FROM blob_references r JOIN items i ON i.seq = r.seq \
         WHERE r.kind = 'item' AND r.seq = ?1",
    )?
    .execute([seq])?;
    Ok(())
}

pub fn proved(tx: &Transaction<'_>, hash: &str, holder: &str) -> Result<bool> {
    Ok(tx
        .prepare_cached(
            "SELECT EXISTS (SELECT 1 FROM blob_proofs WHERE hash = ?1 AND holder = ?2)",
        )?
        .query_row(params![hash, holder], |row| row.get(0))?)
}

pub fn record_upload(
    tx: &Transaction<'_>,
    blob: &Blob,
    store_id: &str,
    holder: Option<&str>,
    at: &str,
) -> Result<Blob> {
    let size = i64::try_from(blob.size_bytes).map_err(|_| unread("blob size"))?;
    tx.execute(
        "INSERT INTO blobs (hash, mime_type, size_bytes, recorded_at) VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT (hash) DO NOTHING",
        params![blob.hash.as_str(), blob.mime_type, size, at],
    )?;
    let recorded = tx.execute(
        "INSERT INTO blob_copies (hash, store_id, written, recorded_at) VALUES (?1, ?2, 1, ?3) \
         ON CONFLICT (hash, store_id) DO NOTHING",
        params![blob.hash.as_str(), store_id, at],
    )?;
    if recorded > 0 {
        settle_kept(tx, &blob.hash, store_id, "", at)?;
    }
    read_again(tx, &blob.hash, store_id, "")?;
    if let Some(holder) = holder {
        tx.execute(
            "INSERT INTO blob_proofs (hash, holder) VALUES (?1, ?2) \
             ON CONFLICT (hash, holder) DO NOTHING",
            params![blob.hash.as_str(), holder],
        )?;
    }
    tx.execute(
        "DELETE FROM blob_orphans WHERE hash = ?1",
        [blob.hash.as_str()],
    )?;
    find(tx, &blob.hash)?.ok_or_else(|| unread("blob"))
}

pub fn record_found(tx: &Transaction<'_>, blob: &Blob, at: &str) -> Result<()> {
    let size = i64::try_from(blob.size_bytes).map_err(|_| unread("blob size"))?;
    tx.execute(
        "INSERT INTO blobs (hash, mime_type, size_bytes, recorded_at) VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT (hash) DO NOTHING",
        params![blob.hash.as_str(), blob.mime_type, size, at],
    )?;
    tx.execute(
        "DELETE FROM blob_orphans WHERE hash = ?1",
        [blob.hash.as_str()],
    )?;
    Ok(())
}

pub fn copies(tx: &Transaction<'_>, hash: &Hash) -> Result<Vec<CopyRecord>> {
    let mut statement = tx.prepare_cached(
        "SELECT c.store_id, s.kind, s.detached_at IS NOT NULL, c.recorded_at, c.verified_at \
         FROM blob_copies c JOIN stores s ON s.id = c.store_id WHERE c.hash = ?1 \
         ORDER BY c.recorded_at, c.store_id",
    )?;
    let rows = statement.query_map([hash.as_str()], |row| {
        Ok(CopyRecord {
            store_id: row.get(0)?,
            kind: row.get(1)?,
            detached: row.get(2)?,
            recorded_at: row.get(3)?,
            verified_at: row.get(4)?,
        })
    })?;
    Ok(rows.collect::<std::result::Result<_, _>>()?)
}

pub fn stores(tx: &Transaction<'_>) -> Result<Vec<StoreRecord>> {
    let mut statement = tx.prepare_cached(
        "SELECT id, kind, locator, attached_at, detached_at FROM stores \
         ORDER BY attached_at, id",
    )?;
    let rows = statement.query_map([], |row| {
        Ok(StoreRecord {
            id: row.get(0)?,
            kind: row.get(1)?,
            locator: row.get(2)?,
            attached_at: row.get(3)?,
            detached_at: row.get(4)?,
            error: None,
        })
    })?;
    Ok(rows.collect::<std::result::Result<_, _>>()?)
}

fn hash_of(text: &str) -> Result<Hash> {
    Hash::parse(text).map_err(|_| unread("blob hash"))
}

fn size_of(size: i64) -> Result<u64> {
    u64::try_from(size).map_err(|_| unread("blob size"))
}

pub fn attach(tx: &Transaction<'_>, id: &str, kind: &str, locator: &str, at: &str) -> Result<()> {
    tx.execute(
        "INSERT INTO stores (id, kind, locator, attached_at) VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT (id) DO UPDATE SET locator = excluded.locator, detached_at = NULL",
        params![id, kind, locator, at],
    )?;
    Ok(())
}

pub fn copies_in(tx: &Transaction<'_>, store: &str) -> Result<i64> {
    Ok(tx
        .prepare_cached("SELECT count(*) FROM blob_copies WHERE store_id = ?1")?
        .query_row([store], |row| row.get(0))?)
}

pub fn leftovers_in(tx: &Transaction<'_>, store: &str) -> Result<(i64, i64)> {
    Ok(tx
        .prepare_cached(
            "SELECT (SELECT count(*) FROM blob_pending_deletions WHERE store_id = ?1), \
             (SELECT count(*) FROM blob_copy_failures WHERE store_id = ?1)",
        )?
        .query_row([store], |row| Ok((row.get(0)?, row.get(1)?)))?)
}

pub fn unkept_among<'a>(
    tx: &Transaction<'_>,
    hashes: impl IntoIterator<Item = &'a str>,
) -> Result<i64> {
    let mut statement = tx.prepare_cached(&format!(
        "SELECT 1 FROM blobs b WHERE b.hash = ?1 AND NOT {}",
        kept("b.hash")
    ))?;
    let mut unkept = 0;
    for hash in hashes {
        if statement.exists([hash])? {
            unkept += 1;
        }
    }
    Ok(unkept)
}

pub fn forget_store(tx: &Transaction<'_>, id: &str, at: &str) -> Result<usize> {
    let copies = tx.execute("DELETE FROM blob_copies WHERE store_id = ?1", [id])?;
    tx.execute("DELETE FROM blob_copy_failures WHERE store_id = ?1", [id])?;
    tx.execute(
        "DELETE FROM blob_pending_deletions WHERE store_id = ?1",
        [id],
    )?;
    tx.execute(
        "UPDATE stores SET detached_at = ?2 WHERE id = ?1 AND detached_at IS NULL",
        params![id, at],
    )?;
    Ok(copies)
}

pub fn detach_others(tx: &Transaction<'_>, kept: &[&str], at: &str) -> Result<()> {
    let kept = serde_json::to_string(kept).map_err(|_| unread("store id"))?;
    tx.execute(
        "UPDATE stores SET detached_at = ?2 WHERE detached_at IS NULL \
         AND id NOT IN (SELECT value FROM json_each(?1))",
        params![kept, at],
    )?;
    Ok(())
}

pub fn disk_with_copies_at(tx: &Transaction<'_>, locator: &str) -> Result<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT s.id FROM stores s WHERE s.kind = 'disk' AND s.locator = ?1 \
             AND s.detached_at IS NULL \
             AND EXISTS (SELECT 1 FROM blob_copies c WHERE c.store_id = s.id) \
             ORDER BY s.attached_at DESC, s.id LIMIT 1",
            [locator],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn object_store_at(tx: &Transaction<'_>, locator: &str) -> Result<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT id FROM stores WHERE kind = 's3' AND locator = ?1 \
             ORDER BY detached_at IS NULL DESC, attached_at DESC, id LIMIT 1",
            [locator],
            |row| row.get(0),
        )
        .optional()?)
}

/// The backup folder store recorded at this locator: an attached one first, then the latest
/// attached, since a change of `backup_path` detaches it until the setting names it again.
pub fn folder_at(tx: &Transaction<'_>, locator: &str) -> Result<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT id FROM stores WHERE kind = 'folder' AND locator = ?1 \
             ORDER BY detached_at IS NULL DESC, attached_at DESC, id LIMIT 1",
            [locator],
            |row| row.get(0),
        )
        .optional()?)
}

/// The store beside the disk recorded last, and whether it is attached.
pub fn last_beside_disk(tx: &Transaction<'_>) -> Result<Option<(String, bool)>> {
    Ok(tx
        .query_row(
            "SELECT id, detached_at IS NULL FROM stores WHERE kind <> 'disk' \
             ORDER BY detached_at IS NULL DESC, detached_at DESC, attached_at DESC, id LIMIT 1",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

pub fn attached_folder(tx: &Transaction<'_>) -> Result<Option<String>> {
    Ok(tx
        .query_row(
            "SELECT id FROM stores WHERE kind = 'folder' AND detached_at IS NULL \
             ORDER BY attached_at DESC, id LIMIT 1",
            [],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn object_store_kept_copies(tx: &Transaction<'_>, id: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM stores s JOIN blob_copies c ON c.store_id = s.id \
         WHERE s.id = ?1 AND s.kind = 's3')",
        [id],
        |row| row.get(0),
    )?)
}

pub fn registered(tx: &Transaction<'_>, hash: &str) -> Result<bool> {
    Ok(tx
        .prepare_cached("SELECT 1 FROM blobs WHERE hash = ?1")?
        .exists([hash])?)
}

pub fn held_in(
    tx: &Transaction<'_>,
    store_id: &str,
    hashes: impl IntoIterator<Item = String>,
) -> Result<Vec<String>> {
    let mut statement =
        tx.prepare_cached("SELECT 1 FROM blob_copies WHERE hash = ?1 AND store_id = ?2")?;
    let mut held = Vec::new();
    for hash in hashes {
        if statement.exists(rusqlite::params![hash, store_id])? {
            held.push(hash);
        }
    }
    Ok(held)
}

pub fn holders(tx: &Transaction<'_>, hash: &Hash) -> Result<Vec<Held>> {
    let mut statement = tx.prepare_cached(
        "SELECT c.store_id, s.kind, c.object, c.written, c.unread_at IS NOT NULL \
         FROM blob_copies c \
         JOIN stores s ON s.id = c.store_id \
         WHERE c.hash = ?1 AND s.detached_at IS NULL ORDER BY c.store_id",
    )?;
    let rows = statement.query_map([hash.as_str()], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, bool>(3)?,
            row.get::<_, bool>(4)?,
        ))
    })?;
    let mut found = Vec::new();
    for row in rows {
        let (store_id, kind, object, written, unread) = row?;
        let object = object_of(hash, &kind, object)?;
        found.push(Held {
            store_id,
            object,
            written,
            unread,
        });
    }
    Ok(found)
}

pub fn deletion(tx: &Transaction<'_>, hash: &Hash, store_id: &str) -> Result<Vec<(String, bool)>> {
    let mut statement = tx.prepare_cached(
        "SELECT s.kind, p.object, EXISTS (SELECT 1 FROM blob_copies c \
                WHERE c.hash = p.hash AND c.store_id = p.store_id AND c.object = p.object) \
                OR EXISTS (SELECT 1 FROM blob_damaged_kept k \
                WHERE k.hash = p.hash AND k.store_id = p.store_id AND k.object = p.object) \
         FROM blob_pending_deletions p JOIN stores s ON s.id = p.store_id \
         WHERE p.hash = ?1 AND p.store_id = ?2 ORDER BY p.object",
    )?;
    let rows = statement.query_map(params![hash.as_str(), store_id], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, bool>(2)?,
        ))
    })?;
    let mut found = Vec::new();
    for row in rows {
        let (kind, object, recorded) = row?;
        found.push((object_of(hash, &kind, object)?, recorded));
    }
    Ok(found)
}

pub fn queue_deletion(
    tx: &Transaction<'_>,
    hash: &Hash,
    store_id: &str,
    object: &str,
    at: &str,
) -> Result<()> {
    tx.prepare_cached(
        "INSERT INTO blob_pending_deletions (hash, store_id, object, queued_at) \
         VALUES (?1, ?2, ?3, ?4) ON CONFLICT (hash, store_id, object) DO NOTHING",
    )?
    .execute(params![hash.as_str(), store_id, object, at])?;
    Ok(())
}

pub fn deleted(tx: &Transaction<'_>, hash: &Hash, store_id: &str, object: &str) -> Result<()> {
    tx.prepare_cached(
        "DELETE FROM blob_pending_deletions WHERE hash = ?1 AND store_id = ?2 AND object = ?3",
    )?
    .execute(params![hash.as_str(), store_id, object])?;
    Ok(())
}

pub fn deletion_failed(
    tx: &Transaction<'_>,
    hash: &Hash,
    store_id: &str,
    object: &str,
    error: &str,
) -> Result<()> {
    tx.prepare_cached(
        "UPDATE blob_pending_deletions SET attempts = attempts + 1, last_error = ?4 \
         WHERE hash = ?1 AND store_id = ?2 AND object = ?3",
    )?
    .execute(params![hash.as_str(), store_id, object, error])?;
    Ok(())
}

pub fn copy_failed(tx: &Transaction<'_>, hash: &Hash, store_id: &str) -> Result<()> {
    tx.prepare_cached(
        "INSERT INTO blob_copy_failures (hash, store_id, failures) \
         SELECT ?1, ?2, 1 WHERE EXISTS (SELECT 1 FROM blobs WHERE hash = ?1) \
         ON CONFLICT (hash, store_id) DO UPDATE SET failures = failures + 1",
    )?
    .execute(params![hash.as_str(), store_id])?;
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Recorded {
    Copy,
    Surplus,
    Gone,
}

/// Records a copy a store now holds in `object`. An object this server wrote takes the place of
/// a recorded copy it did not write.
pub fn record_copy(
    tx: &Transaction<'_>,
    hash: &Hash,
    store_id: &str,
    object: &str,
    written: bool,
    at: &str,
) -> Result<Recorded> {
    if find(tx, hash)?.is_none() {
        return Ok(Recorded::Gone);
    }
    let recorded = tx
        .prepare_cached(
            "INSERT INTO blob_copies (hash, store_id, object, written, recorded_at) \
             VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (hash, store_id) DO UPDATE SET \
             object = excluded.object, written = 1, recorded_at = excluded.recorded_at, \
             verified_at = NULL, archived_at = NULL \
             WHERE blob_copies.written = 0 AND excluded.written = 1",
        )?
        .execute(params![hash.as_str(), store_id, object, written, at])?;
    tx.prepare_cached("DELETE FROM blob_copy_failures WHERE hash = ?1 AND store_id = ?2")?
        .execute(params![hash.as_str(), store_id])?;
    read_again(tx, hash, store_id, object)?;
    if recorded == 0 {
        return Ok(Recorded::Surplus);
    }
    deleted(tx, hash, store_id, object)?;
    if written {
        settle_kept(tx, hash, store_id, object, at)?;
    }
    Ok(Recorded::Copy)
}

// Bytes kept at the new copy's own place are its bytes now. A detached store's keeps wait for a
// copy written once it is attached again.
fn settle_kept(
    tx: &Transaction<'_>,
    hash: &Hash,
    store_id: &str,
    object: &str,
    at: &str,
) -> Result<()> {
    tx.prepare_cached(
        "DELETE FROM blob_damaged_kept WHERE hash = ?1 AND store_id = ?2 AND object = ?3",
    )?
    .execute(params![hash.as_str(), store_id, object])?;
    queue_kept(tx, hash, at)?;
    tx.prepare_cached(
        "DELETE FROM blob_damaged_kept WHERE hash = ?1 \
         AND store_id IN (SELECT id FROM stores WHERE detached_at IS NULL)",
    )?
    .execute([hash.as_str()])?;
    Ok(())
}

fn queue_kept(tx: &Transaction<'_>, hash: &Hash, at: &str) -> Result<()> {
    tx.prepare_cached(
        "INSERT INTO blob_pending_deletions (hash, store_id, object, queued_at) \
         SELECT k.hash, k.store_id, k.object, ?2 FROM blob_damaged_kept k \
         JOIN stores s ON s.id = k.store_id \
         WHERE k.hash = ?1 AND s.detached_at IS NULL \
         ON CONFLICT (hash, store_id, object) DO NOTHING",
    )?
    .execute(params![hash.as_str(), at])?;
    Ok(())
}

// Altered bytes are kept even when the record names another copy: the record is what the check
// tests, and that copy's bytes can be gone too.
pub fn strike_copy(
    tx: &Transaction<'_>,
    hash: &Hash,
    store_id: &str,
    object: &str,
    found: Option<u64>,
    at: &str,
) -> Result<bool> {
    let removed: Option<bool> = tx
        .prepare_cached(
            "DELETE FROM blob_copies WHERE hash = ?1 AND store_id = ?2 AND object = ?3 \
             RETURNING written",
        )?
        .query_row(params![hash.as_str(), store_id, object], |row| row.get(0))
        .optional()?;
    match (removed, found) {
        (None, _) => return Ok(false),
        (Some(false), _) => {}
        (Some(true), Some(found)) => {
            keep_altered(tx, hash, store_id, object, found, at)?;
        }
        (Some(true), None) => queue_deletion(tx, hash, store_id, object, at)?,
    }
    Ok(true)
}

pub fn keep_altered(
    tx: &Transaction<'_>,
    hash: &Hash,
    store_id: &str,
    object: &str,
    found: u64,
    at: &str,
) -> Result<()> {
    let found = i64::try_from(found).map_err(|_| unread("blob size"))?;
    tx.prepare_cached(
        "INSERT INTO blob_damaged_kept (hash, store_id, object, size_bytes, kept_at) \
         VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (hash, store_id, object) \
         DO UPDATE SET size_bytes = excluded.size_bytes",
    )?
    .execute(params![hash.as_str(), store_id, object, found, at])?;
    Ok(())
}

pub fn kept_bytes(tx: &Transaction<'_>, hash: &Hash, store_id: &str, object: &str) -> Result<u64> {
    let found: Option<i64> = tx
        .prepare_cached(
            "SELECT size_bytes FROM blob_damaged_kept \
             WHERE hash = ?1 AND store_id = ?2 AND object = ?3",
        )?
        .query_row(params![hash.as_str(), store_id, object], |row| row.get(0))
        .optional()?;
    found.map_or(Ok(0), |size| {
        u64::try_from(size).map_err(|_| unread("kept bytes size"))
    })
}

pub struct DamagedKept {
    pub hash: Hash,
    pub size: u64,
    pub store_id: String,
    pub place: Place,
    pub found: u64,
}

pub enum Place {
    File(std::path::PathBuf),
    Object { bucket: String, key: String },
}

pub struct Damaged {
    pub files: u64,
    pub named: Vec<DamagedKept>,
}

const UNWRITTEN_KEPT: &str = "FROM blob_damaged_kept k WHERE NOT EXISTS \
     (SELECT 1 FROM blob_copies c WHERE c.hash = k.hash AND c.written = 1)";

pub fn kept_damaged(tx: &Transaction<'_>, named: usize) -> Result<Damaged> {
    let files: i64 = tx
        .prepare_cached(&format!("SELECT count(DISTINCT k.hash) {UNWRITTEN_KEPT}"))?
        .query_row([], |row| row.get(0))?;
    let mut statement = tx.prepare_cached(&format!(
        "SELECT k.hash, b.size_bytes, k.store_id, s.kind, s.locator, k.object, k.size_bytes \
         FROM blob_damaged_kept k JOIN stores s ON s.id = k.store_id \
         LEFT JOIN blobs b ON b.hash = k.hash \
         WHERE k.hash IN (SELECT DISTINCT k.hash {UNWRITTEN_KEPT} ORDER BY k.hash LIMIT ?1) \
         ORDER BY k.hash, k.store_id, k.object"
    ))?;
    let rows = statement.query_map([i64::try_from(named).unwrap_or(i64::MAX)], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Option<i64>>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
            row.get::<_, String>(5)?,
            row.get::<_, i64>(6)?,
        ))
    })?;
    let mut found = Vec::new();
    for row in rows {
        let (hash, size, store_id, kind, locator, object, kept) = row?;
        let hash = hash_of(&hash)?;
        let object = object_of(&hash, &kind, object)?;
        let place = if kind == "s3" {
            let (bucket, key) =
                super::s3::blob_key(&locator, &object).ok_or_else(|| unread("store locator"))?;
            Place::Object { bucket, key }
        } else {
            Place::File(super::disk::file_of(std::path::Path::new(&locator), &hash))
        };
        found.push(DamagedKept {
            size: size_of(size.ok_or_else(|| unread("blob"))?)?,
            hash,
            store_id,
            place,
            found: size_of(kept)?,
        });
    }
    Ok(Damaged {
        files: size_of(files)?,
        named: found,
    })
}

/// Removes the copy and queues the deletion of what the server wrote, in one step.
pub fn remove_copy(
    tx: &Transaction<'_>,
    hash: &Hash,
    store_id: &str,
    object: &str,
    at: &str,
) -> Result<bool> {
    let removed: Option<bool> = tx
        .prepare_cached(
            "DELETE FROM blob_copies WHERE hash = ?1 AND store_id = ?2 AND object = ?3 \
             RETURNING written",
        )?
        .query_row(params![hash.as_str(), store_id, object], |row| row.get(0))
        .optional()?;
    match removed {
        None => Ok(false),
        Some(written) => {
            if written {
                queue_deletion(tx, hash, store_id, object, at)?;
            }
            Ok(true)
        }
    }
}

pub fn queued_objects(
    tx: &Transaction<'_>,
    hash: &Hash,
    store_id: &str,
) -> Result<HashSet<String>> {
    Ok(tx
        .prepare_cached(
            "SELECT object FROM blob_pending_deletions WHERE hash = ?1 AND store_id = ?2",
        )?
        .query_map(params![hash.as_str(), store_id], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

/// Whether the server queued `object` in `store_id` for deletion, which it does for each object
/// before it writes one.
pub fn queued(tx: &Transaction<'_>, hash: &Hash, store_id: &str, object: &str) -> Result<bool> {
    Ok(tx
        .prepare_cached(
            "SELECT 1 FROM blob_pending_deletions WHERE hash = ?1 AND store_id = ?2 AND object = ?3",
        )?
        .exists(params![hash.as_str(), store_id, object])?)
}

#[derive(Debug)]
pub struct Missing {
    pub blob: Blob,
    pub store_id: String,
}

const MISSING: &str = "FROM blobs b JOIN stores t ON t.detached_at IS NULL \
     LEFT JOIN blob_copy_failures f ON f.hash = b.hash AND f.store_id = t.id \
     WHERE NOT EXISTS (SELECT 1 FROM blob_copies c \
                       WHERE c.hash = b.hash AND c.store_id = t.id AND c.written = 1)";

const HELD: &str = "EXISTS (SELECT 1 FROM blob_copies c JOIN stores s ON s.id = c.store_id \
     WHERE c.hash = b.hash AND s.detached_at IS NULL)";

pub fn missing(tx: &Transaction<'_>, limit: u64) -> Result<Vec<Missing>> {
    let mut statement = tx.prepare_cached(&format!(
        "SELECT b.hash, b.mime_type, b.size_bytes, t.id {MISSING} AND {HELD} \
         ORDER BY coalesce(f.failures, 0), b.recorded_at, b.hash, t.id LIMIT ?1"
    ))?;
    let rows = statement.query_map([i64::try_from(limit).unwrap_or(i64::MAX)], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, String>(3)?,
        ))
    })?;
    let mut found = Vec::new();
    for row in rows {
        let (hash, mime_type, size, store_id) = row?;
        found.push(Missing {
            blob: Blob {
                hash: hash_of(&hash)?,
                mime_type,
                size_bytes: size_of(size)?,
            },
            store_id,
        });
    }
    Ok(found)
}

pub fn missing_count(tx: &Transaction<'_>) -> Result<u64> {
    let count: i64 = tx.query_row(
        &format!("SELECT COUNT(*) {MISSING} AND {HELD}"),
        [],
        |row| row.get(0),
    )?;
    size_of(count)
}

pub fn count_not_in(tx: &Transaction<'_>, store: Option<&str>) -> Result<u64> {
    let count: i64 = tx.query_row(
        &format!(
            "SELECT COUNT(*) FROM blobs b WHERE {HELD} \
             AND NOT EXISTS (SELECT 1 FROM blob_copies c \
                             WHERE c.hash = b.hash AND c.store_id = ?1 AND c.written = 1)"
        ),
        [store],
        |row| row.get(0),
    )?;
    size_of(count)
}

pub fn pending_deletions(
    tx: &Transaction<'_>,
    limit: u64,
    unregistered_only: bool,
) -> Result<Vec<(Hash, String)>> {
    let mut statement = tx.prepare_cached(
        "SELECT p.hash, p.store_id FROM blob_pending_deletions p \
         JOIN stores s ON s.id = p.store_id \
         WHERE s.detached_at IS NULL \
         AND (?2 = 0 OR NOT EXISTS (SELECT 1 FROM blobs b WHERE b.hash = p.hash)) \
         ORDER BY p.attempts, p.queued_at, p.hash, p.store_id LIMIT ?1",
    )?;
    let rows = statement.query_map(
        params![i64::try_from(limit).unwrap_or(i64::MAX), unregistered_only],
        |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
    )?;
    let mut found = Vec::new();
    for row in rows {
        let (hash, store_id) = row?;
        found.push((hash_of(&hash)?, store_id));
    }
    Ok(found)
}

// In no order, so that more of them than `limit` are all reached in time.
pub fn copyless(tx: &Transaction<'_>, limit: u64) -> Result<Vec<Blob>> {
    let mut statement = tx.prepare_cached(
        "SELECT b.hash, b.mime_type, b.size_bytes FROM blobs b WHERE NOT EXISTS \
         (SELECT 1 FROM blob_copies c JOIN stores s ON s.id = c.store_id \
          WHERE c.hash = b.hash AND c.written = 1 AND s.detached_at IS NULL) \
         ORDER BY random() LIMIT ?1",
    )?;
    let rows = statement.query_map([i64::try_from(limit).unwrap_or(i64::MAX)], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?,
        ))
    })?;
    let mut found = Vec::new();
    for row in rows {
        let (hash, mime_type, size) = row?;
        found.push(Blob {
            hash: hash_of(&hash)?,
            mime_type,
            size_bytes: size_of(size)?,
        });
    }
    Ok(found)
}

#[derive(Debug)]
pub struct ToCheck {
    pub hash: Hash,
    pub size: u64,
    pub store_id: String,
    pub object: String,
}

pub fn to_check(tx: &Transaction<'_>, left_out: &[String], limit: u64) -> Result<Vec<ToCheck>> {
    let left_out = serde_json::to_string(left_out).map_err(|_| unread("store id"))?;
    let mut statement = tx.prepare_cached(
        "SELECT c.hash, b.size_bytes, c.store_id, s.kind, c.object FROM blob_copies c \
         JOIN blobs b ON b.hash = c.hash JOIN stores s ON s.id = c.store_id \
         WHERE s.detached_at IS NULL AND c.store_id NOT IN (SELECT value FROM json_each(?1)) \
         ORDER BY max(coalesce(c.verified_at, ''), coalesce(c.archived_at, ''), \
         coalesce(c.unread_at, '')), c.hash, c.store_id \
         LIMIT ?2",
    )?;
    let rows = statement.query_map(
        params![left_out, i64::try_from(limit).unwrap_or(i64::MAX)],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        },
    )?;
    let mut found = Vec::new();
    for row in rows {
        let (hash, size, store_id, kind, object) = row?;
        let hash = hash_of(&hash)?;
        let object = object_of(&hash, &kind, object)?;
        found.push(ToCheck {
            hash,
            size: size_of(size)?,
            store_id,
            object,
        });
    }
    Ok(found)
}

/// Notes that the store keeps the copy archived, only while it is still the object that was
/// checked. Nothing else of the copy changes: its bytes are neither proved nor lost.
pub fn archived(
    tx: &Transaction<'_>,
    hash: &Hash,
    store_id: &str,
    object: &str,
    at: &str,
) -> Result<bool> {
    let noted = tx
        .prepare_cached(
            "UPDATE blob_copies SET archived_at = ?4, unread_at = NULL \
             WHERE hash = ?1 AND store_id = ?2 AND object = ?3",
        )?
        .execute(params![hash.as_str(), store_id, object, at])?;
    Ok(noted > 0)
}

pub fn archived_count(tx: &Transaction<'_>, store_id: &str) -> Result<u64> {
    let count: i64 = tx
        .prepare_cached(
            "SELECT count(*) FROM blob_copies WHERE store_id = ?1 AND archived_at IS NOT NULL",
        )?
        .query_row([store_id], |row| row.get(0))?;
    Ok(u64::try_from(count).unwrap_or(0))
}

/// Stamps the copy only while it is still the object that was checked.
pub fn verified(
    tx: &Transaction<'_>,
    hash: &Hash,
    store_id: &str,
    object: &str,
    at: &str,
) -> Result<bool> {
    let stamped = tx
        .prepare_cached(
            "UPDATE blob_copies SET verified_at = ?4, archived_at = NULL, unread_at = NULL \
             WHERE hash = ?1 AND store_id = ?2 AND object = ?3",
        )?
        .execute(params![hash.as_str(), store_id, object, at])?;
    Ok(stamped > 0)
}

pub fn unreadable(
    tx: &Transaction<'_>,
    hash: &Hash,
    store_id: &str,
    object: &str,
    at: &str,
) -> Result<bool> {
    let noted = tx
        .prepare_cached(
            "UPDATE blob_copies SET unread_at = ?4 \
             WHERE hash = ?1 AND store_id = ?2 AND object = ?3",
        )?
        .execute(params![hash.as_str(), store_id, object, at])?;
    Ok(noted > 0)
}

fn read_again(tx: &Transaction<'_>, hash: &Hash, store_id: &str, object: &str) -> Result<()> {
    tx.prepare_cached(
        "UPDATE blob_copies SET unread_at = NULL \
         WHERE hash = ?1 AND store_id = ?2 AND object = ?3 AND unread_at IS NOT NULL",
    )?
    .execute(params![hash.as_str(), store_id, object])?;
    Ok(())
}

pub struct Unreadable {
    pub files: u64,
    pub in_blob_folder: bool,
    pub in_second_copies: bool,
    pub named: Vec<(Hash, Vec<String>)>,
}

const UNREAD_COPIES: &str = "FROM blob_copies c JOIN stores s ON s.id = c.store_id \
     WHERE c.unread_at IS NOT NULL AND s.detached_at IS NULL";

pub fn unreadable_files(tx: &Transaction<'_>, named: usize) -> Result<Unreadable> {
    let (files, in_blob_folder, in_second_copies) = tx
        .prepare_cached(&format!(
            "SELECT count(DISTINCT c.hash), coalesce(max(s.kind = 'disk'), 0), \
             coalesce(max(s.kind <> 'disk'), 0) {UNREAD_COPIES}"
        ))?
        .query_row([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
    let mut statement = tx.prepare_cached(&format!(
        "SELECT c.hash, json_group_array(c.store_id ORDER BY c.store_id) {UNREAD_COPIES} \
         GROUP BY c.hash ORDER BY c.hash LIMIT ?1"
    ))?;
    let rows = statement.query_map([i64::try_from(named).unwrap_or(i64::MAX)], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut found = Vec::new();
    for row in rows {
        let (hash, stores) = row?;
        let stores = serde_json::from_str(&stores).map_err(|_| unread("store id"))?;
        found.push((hash_of(&hash)?, stores));
    }
    Ok(Unreadable {
        files: size_of(files)?,
        in_blob_folder,
        in_second_copies,
        named: found,
    })
}

fn kept(hash: &str) -> String {
    format!(
        "(EXISTS (SELECT 1 FROM blob_references r WHERE r.hash = {hash}) \
         OR EXISTS (SELECT 1 FROM blob_job_holds j WHERE j.hash = {hash}) \
         OR EXISTS (SELECT 1 FROM transfers t WHERE t.blob_hash = {hash}))"
    )
}

pub fn hold_for_job(tx: &Transaction<'_>, job_id: &str, hash: &str) -> Result<()> {
    tx.prepare_cached(
        "INSERT INTO blob_job_holds (hash, job_id) VALUES (?1, ?2) \
         ON CONFLICT (hash, job_id) DO NOTHING",
    )?
    .execute(params![hash, job_id])?;
    tx.prepare_cached("DELETE FROM blob_orphans WHERE hash = ?1")?
        .execute([hash])?;
    Ok(())
}

/// A transfer's file stays while the transfer's own row names it, so a hold takes only the hash out of the orphans' list.
pub fn hold_for_transfer(tx: &Transaction<'_>, hash: &str) -> Result<()> {
    tx.prepare_cached("DELETE FROM blob_orphans WHERE hash = ?1")?
        .execute([hash])?;
    Ok(())
}

pub fn release_job(tx: &Transaction<'_>, job_id: &str) -> Result<()> {
    tx.prepare_cached("DELETE FROM blob_job_holds WHERE job_id = ?1")?
        .execute([job_id])?;
    Ok(())
}

pub fn report_orphans(tx: &Transaction<'_>, at: &str) -> Result<u64> {
    tx.execute(
        &format!(
            "INSERT INTO blob_orphans (hash, reported_at) SELECT b.hash, ?1 FROM blobs b \
             WHERE NOT {} ON CONFLICT (hash) DO NOTHING",
            kept("b.hash")
        ),
        [at],
    )?;
    tx.execute(
        &format!(
            "DELETE FROM blob_orphans WHERE {}",
            kept("blob_orphans.hash")
        ),
        [],
    )?;
    report_size(tx)
}

pub fn report_size(tx: &Transaction<'_>) -> Result<u64> {
    let count: i64 = tx.query_row("SELECT COUNT(*) FROM blob_orphans", [], |row| row.get(0))?;
    size_of(count)
}

pub const UNREAD_ORPHANS: Unread<'static> = Unread {
    table: "blob_orphans",
    time: "reported_at",
    scope: "1",
};

pub fn purge_candidates(tx: &Transaction<'_>, cutoff: &str) -> Result<Vec<Hash>> {
    let mut statement = tx.prepare_cached(&format!(
        "SELECT o.hash FROM blob_orphans o WHERE {} AND o.reported_at <= ?1 \
         AND NOT {} ORDER BY o.reported_at, o.hash",
        readable("o.reported_at"),
        kept("o.hash")
    ))?;
    let rows = statement.query_map([cutoff], |row| row.get::<_, String>(0))?;
    let mut found = Vec::new();
    for row in rows {
        found.push(hash_of(&row?)?);
    }
    Ok(found)
}

pub fn unreport(tx: &Transaction<'_>, hash: &Hash) -> Result<()> {
    tx.prepare_cached("DELETE FROM blob_orphans WHERE hash = ?1")?
        .execute([hash.as_str()])?;
    Ok(())
}

const NAMING: [(&str, &str); 4] = [
    ("items", "properties"),
    ("item_extensions", "data"),
    ("edges", "properties"),
    ("item_versions", "properties"),
];

/// Read from the rows themselves, not the index.
pub fn named(tx: &Transaction<'_>, candidates: &HashSet<String>) -> Result<HashSet<String>> {
    let windows: HashSet<&[u8]> = candidates.iter().map(|hex| hex.as_bytes()).collect();
    let mut found = HashSet::new();
    for (table, column) in NAMING {
        let mut hits = Vec::new();
        {
            let mut statement = tx.prepare(&format!("SELECT rowid, {column} FROM {table}"))?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                let raw = match row.get_ref(1)? {
                    ValueRef::Blob(bytes) | ValueRef::Text(bytes) => bytes,
                    _ => continue,
                };
                if may_name(raw, &windows) {
                    hits.push(row.get::<_, i64>(0)?);
                }
            }
        }
        let mut read = tx.prepare(&format!(
            "SELECT json({column}) FROM {table} WHERE rowid = ?1"
        ))?;
        for rowid in hits {
            let text: Option<String> = read.query_row([rowid], |row| row.get(0)).optional()?;
            let Some(Ok(value)) = text.map(|text| serde_json::from_str::<Value>(&text)) else {
                tracing::error!(
                    table,
                    rowid,
                    "A stored row does not read, so every blob is kept"
                );
                return Ok(candidates.clone());
            };
            let properties = match value {
                Value::Object(properties) => properties,
                other => serde_json::Map::from_iter([(String::new(), other)]),
            };
            for digest in super::digests::digests(&properties) {
                if let Some(hex) = digest.strip_prefix("sha256:")
                    && candidates.contains(hex)
                {
                    found.insert(hex.to_string());
                }
            }
        }
    }
    Ok(found)
}

/// Never narrower than the digest rule, so a row it passes over names none of the hashes.
fn may_name(raw: &[u8], names: &HashSet<&[u8]>) -> bool {
    const HEX_LEN: usize = 64;
    let is_hex = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
    if raw
        .windows(2)
        .any(|pair| pair[0] == b'\\' && matches!(pair[1], b'u' | b'x'))
    {
        return true;
    }
    let mut at = 0;
    while at < raw.len() {
        if !is_hex(raw[at]) {
            at += 1;
            continue;
        }
        let start = at;
        while at < raw.len() && is_hex(raw[at]) {
            at += 1;
        }
        if at - start >= HEX_LEN
            && raw[start..at]
                .windows(HEX_LEN)
                .any(|window| names.contains(window))
        {
            return true;
        }
    }
    false
}

/// Queues deletion of the blob's bytes in each store, including a file a failed write left, but
/// for an object the server did not write.
pub fn purge(tx: &Transaction<'_>, hash: &Hash, at: &str) -> Result<()> {
    tx.prepare_cached(
        "INSERT INTO blob_pending_deletions (hash, store_id, object, queued_at) \
         SELECT c.hash, c.store_id, c.object, ?2 FROM blob_copies c \
         JOIN stores s ON s.id = c.store_id \
         WHERE c.hash = ?1 AND c.written = 1 AND s.kind = 's3' AND s.detached_at IS NULL \
         ON CONFLICT (hash, store_id, object) DO NOTHING",
    )?
    .execute(params![hash.as_str(), at])?;
    tx.prepare_cached(
        "INSERT INTO blob_pending_deletions (hash, store_id, object, queued_at) \
         SELECT ?1, id, '', ?2 FROM stores WHERE kind IN ('disk', 'folder') \
         AND detached_at IS NULL \
         ON CONFLICT (hash, store_id, object) DO NOTHING",
    )?
    .execute(params![hash.as_str(), at])?;
    queue_kept(tx, hash, at)?;
    for table in [
        "blob_damaged_kept",
        "blob_copies",
        "blob_copy_failures",
        "blob_proofs",
        "blob_orphans",
    ] {
        tx.prepare_cached(&format!("DELETE FROM {table} WHERE hash = ?1"))?
            .execute([hash.as_str()])?;
    }
    tx.prepare_cached("DELETE FROM blobs WHERE hash = ?1")?
        .execute([hash.as_str()])?;
    Ok(())
}

#[derive(Clone, Debug)]
pub struct OrphanRecord {
    pub blob: Blob,
    pub reported_at: String,
}

#[derive(Clone, Debug)]
pub struct OrphanPage {
    pub records: Vec<OrphanRecord>,
    pub next: Option<(String, String)>,
    pub count: u64,
    pub size_bytes: u64,
    pub found_at: Option<String>,
}

pub fn orphans(
    tx: &Transaction<'_>,
    after: Option<&(String, String)>,
    limit: i64,
) -> Result<OrphanPage> {
    let (count, size, smallest): (i64, i64, i64) = tx.query_row(
        "SELECT COUNT(*), COALESCE(SUM(b.size_bytes), 0), COALESCE(MIN(b.size_bytes), 0) \
         FROM blob_orphans o JOIN blobs b ON b.hash = o.hash",
        [],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    if smallest < 0 {
        return Err(unread("blob size"));
    }
    let found_at: Option<String> = tx
        .query_row(
            "SELECT last_finished_at FROM housekeeping_jobs \
             WHERE name = 'blob-orphans' AND last_outcome = 'succeeded'",
            [],
            |row| row.get(0),
        )
        .optional()?
        .flatten();
    if let Some(found_at) = &found_at {
        Stamp::read(found_at)?;
    }
    let (reported_after, hash_after) = after.map_or(("", ""), |(at, hash)| (at, hash));
    let mut statement = tx.prepare_cached(
        "SELECT o.hash, b.mime_type, b.size_bytes, o.reported_at FROM blob_orphans o \
         JOIN blobs b ON b.hash = o.hash \
         WHERE (?1 = 0 OR (o.reported_at, o.hash) > (?2, ?3)) \
         ORDER BY o.reported_at, o.hash LIMIT ?4",
    )?;
    let rows = statement.query_map(
        params![
            i64::from(after.is_some()),
            reported_after,
            hash_after,
            limit + 1
        ],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, i64>(2)?,
                row.get::<_, String>(3)?,
            ))
        },
    )?;
    let mut records = Vec::new();
    for row in rows {
        let (hash, mime_type, size, reported_at) = row?;
        records.push(OrphanRecord {
            blob: Blob {
                hash: hash_of(&hash)?,
                mime_type,
                size_bytes: size_of(size)?,
            },
            reported_at,
        });
    }
    let more = records.len() > usize::try_from(limit).unwrap_or(usize::MAX);
    if more {
        records.pop();
    }
    let next = records.last().filter(|_| more).map(|last| {
        (
            last.reported_at.clone(),
            last.blob.hash.as_str().to_string(),
        )
    });
    Ok(OrphanPage {
        records,
        next,
        count: size_of(count)?,
        size_bytes: size_of(size)?,
        found_at,
    })
}

#[cfg(test)]
mod tests {
    use rusqlite::{Connection, StatementStatus};

    use super::*;

    fn lent(tx: &Transaction<'_>, hash: &Hash, seq: i64, kind: &str, types: [&str; 3]) {
        tx.execute(
            "INSERT INTO blob_references \
             (hash, kind, seq, namespace, version, lends, item_type, edge_type) \
             VALUES (?1, ?2, ?3, ?4, 0, 1, ?5, ?6)",
            params![hash.as_str(), kind, seq, types[2], types[0], types[1]],
        )
        .unwrap();
    }

    #[test]
    fn an_open_jobs_hold_keeps_a_blob_off_the_report_and_out_of_the_purge_until_released() {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&conn).unwrap();
        let tx = conn.transaction().unwrap();
        let hash = Hash::parse(&format!("sha256:{}", "c".repeat(64))).unwrap();
        let at = "2026-01-01T00:00:00.000Z";
        tx.execute(
            "INSERT INTO blobs (hash, mime_type, size_bytes, recorded_at) \
             VALUES (?1, 'text/plain', 1, ?2)",
            params![hash.as_str(), at],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO bulk_jobs (id, action, input, key_id, status, matched, created_at) \
             VALUES ('job', 'update_properties', '{}', 'key', 'queued', 0, ?1)",
            [at],
        )
        .unwrap();

        assert_eq!(report_orphans(&tx, at).unwrap(), 1);
        hold_for_job(&tx, "job", hash.as_str()).unwrap();
        assert_eq!(report_size(&tx).unwrap(), 0, "the hold lifts the report");
        tx.execute(
            "INSERT INTO blob_orphans (hash, reported_at) VALUES (?1, ?2)",
            params![hash.as_str(), at],
        )
        .unwrap();
        assert!(purge_candidates(&tx, at).unwrap().is_empty());
        assert_eq!(report_orphans(&tx, at).unwrap(), 0);

        release_job(&tx, "job").unwrap();
        let later = "2026-01-01T00:00:01.000Z";
        assert_eq!(report_orphans(&tx, later).unwrap(), 1);
        assert!(
            purge_candidates(&tx, "2026-01-01T00:00:00.999Z")
                .unwrap()
                .is_empty(),
            "a report younger than the grace is kept"
        );
        assert_eq!(purge_candidates(&tx, later).unwrap(), vec![hash]);
    }

    const AT: &str = "2026-01-01T00:00:00.000Z";

    fn kept_world(tx: &Transaction<'_>) -> Blob {
        for (id, kind, locator) in [
            ("disk", "disk", "/blobs"),
            ("bucket", "s3", "s3://bucket/marfa"),
        ] {
            attach(tx, id, kind, locator, AT).unwrap();
        }
        let blob = Blob {
            hash: Hash::parse(&format!("sha256:{}", "d".repeat(64))).unwrap(),
            mime_type: "text/plain".to_string(),
            size_bytes: 10,
        };
        record_upload(tx, &blob, "disk", None, AT).unwrap();
        blob
    }

    fn object(blob: &Blob, write: &str) -> String {
        format!("{}/{write}", blob.hash.hex())
    }

    fn kept_rows(tx: &Transaction<'_>) -> Vec<(String, String, i64)> {
        tx.prepare("SELECT store_id, object, size_bytes FROM blob_damaged_kept ORDER BY store_id")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    fn pending(tx: &Transaction<'_>) -> Vec<(String, String)> {
        tx.prepare("SELECT store_id, object FROM blob_pending_deletions ORDER BY store_id, object")
            .unwrap()
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    #[test]
    fn a_strike_keeps_and_deletes_nothing_of_a_copy_the_server_did_not_write() {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&conn).unwrap();
        let tx = conn.transaction().unwrap();
        let blob = kept_world(&tx);
        let theirs = object(&blob, "01");
        record_copy(&tx, &blob.hash, "bucket", &theirs, false, AT).unwrap();

        assert!(strike_copy(&tx, &blob.hash, "bucket", &theirs, Some(9), AT).unwrap());
        assert!(kept_rows(&tx).is_empty());
        assert!(pending(&tx).is_empty());
        assert!(!strike_copy(&tx, &blob.hash, "bucket", &theirs, Some(9), AT).unwrap());
    }

    #[test]
    fn a_strike_of_a_missing_copy_keeps_nothing() {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&conn).unwrap();
        let tx = conn.transaction().unwrap();
        let blob = kept_world(&tx);
        assert!(strike_copy(&tx, &blob.hash, "disk", "", None, AT).unwrap());
        assert!(kept_rows(&tx).is_empty());
        assert_eq!(pending(&tx), [("disk".to_string(), String::new())]);
    }

    #[test]
    fn no_queued_deletion_takes_kept_bytes() {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&conn).unwrap();
        let tx = conn.transaction().unwrap();
        let blob = kept_world(&tx);
        strike_copy(&tx, &blob.hash, "disk", "", Some(10), AT).unwrap();
        // An upload queues the deletion of what stands at its place before it writes there.
        queue_deletion(&tx, &blob.hash, "disk", "", AT).unwrap();
        assert_eq!(
            deletion(&tx, &blob.hash, "disk").unwrap(),
            [(String::new(), true)]
        );
    }

    #[test]
    fn a_copy_recorded_again_ends_the_keep_and_deletes_bytes_kept_elsewhere() {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&conn).unwrap();
        let tx = conn.transaction().unwrap();
        let blob = kept_world(&tx);
        strike_copy(&tx, &blob.hash, "disk", "", Some(10), AT).unwrap();
        record_upload(&tx, &blob, "disk", None, AT).unwrap();
        assert!(kept_rows(&tx).is_empty());
        assert!(
            pending(&tx).is_empty(),
            "the upload's bytes stand where the kept ones were"
        );

        let kept = object(&blob, "01");
        record_copy(&tx, &blob.hash, "bucket", &kept, true, AT).unwrap();
        strike_copy(&tx, &blob.hash, "disk", "", None, AT).unwrap();
        strike_copy(&tx, &blob.hash, "bucket", &kept, Some(3), AT).unwrap();
        assert_eq!(kept_rows(&tx), [("bucket".to_string(), kept.clone(), 3)]);
        record_upload(&tx, &blob, "disk", None, AT).unwrap();
        assert!(kept_rows(&tx).is_empty());
        assert!(pending(&tx).contains(&("bucket".to_string(), kept.clone())));
        assert_eq!(
            deletion(&tx, &blob.hash, "bucket").unwrap(),
            [(kept, false)]
        );
    }

    #[test]
    fn a_purge_takes_the_kept_bytes_with_the_blob() {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&conn).unwrap();
        let tx = conn.transaction().unwrap();
        let blob = kept_world(&tx);
        let kept = object(&blob, "01");
        record_copy(&tx, &blob.hash, "bucket", &kept, true, AT).unwrap();
        strike_copy(&tx, &blob.hash, "disk", "", None, AT).unwrap();
        strike_copy(&tx, &blob.hash, "bucket", &kept, Some(3), AT).unwrap();
        assert_eq!(kept_damaged(&tx, 3).unwrap().files, 1);

        purge(&tx, &blob.hash, AT).unwrap();
        assert_eq!(kept_damaged(&tx, 3).unwrap().files, 0);
        assert_eq!(
            deletion(&tx, &blob.hash, "bucket").unwrap(),
            [(kept, false)]
        );
    }

    #[test]
    fn an_altered_copy_keeps_its_bytes_though_the_record_names_another_copy() {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&conn).unwrap();
        let tx = conn.transaction().unwrap();
        let blob = kept_world(&tx);
        let stale = object(&blob, "01");
        record_copy(&tx, &blob.hash, "bucket", &stale, true, AT).unwrap();

        strike_copy(&tx, &blob.hash, "disk", "", Some(10), AT).unwrap();
        assert_eq!(kept_rows(&tx), [("disk".to_string(), String::new(), 10)]);
        assert!(pending(&tx).is_empty());
        assert_eq!(kept_damaged(&tx, 3).unwrap().files, 0);
        strike_copy(&tx, &blob.hash, "bucket", &stale, None, AT).unwrap();
        assert_eq!(kept_rows(&tx), [("disk".to_string(), String::new(), 10)]);
        assert_eq!(pending(&tx), [("bucket".to_string(), stale)]);
        let named = kept_damaged(&tx, 3).unwrap();
        assert_eq!(named.files, 1);
        assert!(matches!(
            &named.named[..],
            [DamagedKept { place: Place::File(path), found: 10, size: 10, .. }]
                if *path == std::path::Path::new("/blobs/dddd").join(blob.hash.hex())
        ));
    }

    #[test]
    fn a_copy_the_server_did_not_write_leaves_the_keep() {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&conn).unwrap();
        let tx = conn.transaction().unwrap();
        let blob = kept_world(&tx);
        strike_copy(&tx, &blob.hash, "disk", "", Some(10), AT).unwrap();

        record_copy(&tx, &blob.hash, "bucket", &object(&blob, "01"), false, AT).unwrap();
        assert_eq!(kept_rows(&tx), [("disk".to_string(), String::new(), 10)]);
        assert!(pending(&tx).is_empty());
    }

    #[test]
    fn a_keep_in_a_detached_store_waits_for_a_copy_written_once_it_is_attached() {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&conn).unwrap();
        let tx = conn.transaction().unwrap();
        let blob = kept_world(&tx);
        let kept = object(&blob, "01");
        record_copy(&tx, &blob.hash, "bucket", &kept, true, AT).unwrap();
        strike_copy(&tx, &blob.hash, "disk", "", None, AT).unwrap();
        deleted(&tx, &blob.hash, "disk", "").unwrap();
        strike_copy(&tx, &blob.hash, "bucket", &kept, Some(3), AT).unwrap();
        detach_others(&tx, &["disk"], AT).unwrap();

        record_upload(&tx, &blob, "disk", None, AT).unwrap();
        assert_eq!(kept_rows(&tx), [("bucket".to_string(), kept.clone(), 3)]);
        assert!(pending(&tx).is_empty());

        attach(&tx, "bucket", "s3", "s3://bucket/marfa", AT).unwrap();
        record_copy(&tx, &blob.hash, "bucket", &object(&blob, "02"), true, AT).unwrap();
        assert!(kept_rows(&tx).is_empty());
        assert_eq!(
            deletion(&tx, &blob.hash, "bucket").unwrap(),
            [(kept, false)]
        );
    }

    #[test]
    fn a_database_from_before_unread_copies_were_noted_upgrades_with_its_order_kept() {
        let mut conn = Connection::open_in_memory().unwrap();
        let (before, after) = crate::db::migrate::MIGRATIONS.split_at(55);
        for migration in before {
            conn.execute_batch(migration.sql).unwrap();
        }
        conn.execute_batch(
            "INSERT INTO stores (id, kind, locator, attached_at) VALUES ('disk', 'disk', '/b', 'a');",
        )
        .unwrap();
        for (letter, verified) in [("a", Some(AT)), ("b", None)] {
            let hash = format!("sha256:{}", letter.repeat(64));
            conn.execute(
                "INSERT INTO blobs (hash, mime_type, size_bytes, recorded_at) \
                 VALUES (?1, 'text/plain', 1, 'a')",
                [&hash],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO blob_copies (hash, store_id, written, recorded_at, verified_at) \
                 VALUES (?1, 'disk', 1, 'a', ?2)",
                params![hash, verified],
            )
            .unwrap();
        }
        for migration in after {
            conn.execute_batch(migration.sql).unwrap();
        }
        let tx = conn.transaction().unwrap();
        let order: Vec<String> = to_check(&tx, &[], 9)
            .unwrap()
            .iter()
            .map(|copy| copy.hash.hex()[..1].to_string())
            .collect();
        assert_eq!(order, ["b", "a"]);
        assert_eq!(unreadable_files(&tx, 3).unwrap().files, 0);
    }

    #[test]
    fn the_unreadable_files_are_found_without_reading_every_copy() {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&conn).unwrap();
        let plan: Vec<String> = conn
            .prepare(&format!(
                "EXPLAIN QUERY PLAN SELECT count(DISTINCT c.hash) {UNREAD_COPIES}"
            ))
            .unwrap()
            .query_map([], |row| row.get(3))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert!(
            plan.iter().any(|step| step.contains("blob_copies_unread")),
            "{plan:?}"
        );
    }

    fn orphaned(tx: &Transaction<'_>, letter: &str, size: i64, reported_at: &str) -> String {
        let hash = format!("sha256:{}", letter.repeat(64));
        tx.execute(
            "INSERT INTO blobs (hash, mime_type, size_bytes, recorded_at) \
             VALUES (?1, 'text/plain', ?2, ?3)",
            params![hash, size, reported_at],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO blob_orphans (hash, reported_at) VALUES (?1, ?2)",
            params![hash, reported_at],
        )
        .unwrap();
        hash
    }

    #[test]
    fn the_orphans_page_oldest_first_with_the_totals_of_the_whole_list() {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&conn).unwrap();
        let tx = conn.transaction().unwrap();
        let empty = orphans(&tx, None, 2).unwrap();
        assert_eq!((empty.count, empty.size_bytes, empty.next), (0, 0, None));
        assert_eq!(empty.found_at, None);

        let (b, a, c) = (
            orphaned(&tx, "b", 20, "2026-01-01T00:00:00.000Z"),
            orphaned(&tx, "a", 10, "2026-01-01T00:00:00.000Z"),
            orphaned(&tx, "c", 5, "2026-01-02T00:00:00.000Z"),
        );
        let first = orphans(&tx, None, 2).unwrap();
        let hashes = |page: &OrphanPage| -> Vec<String> {
            page.records
                .iter()
                .map(|record| record.blob.hash.as_str().to_string())
                .collect()
        };
        assert_eq!(hashes(&first), vec![a, b.clone()]);
        assert_eq!((first.count, first.size_bytes), (3, 35));
        let next = first.next.clone().unwrap();
        assert_eq!(next, ("2026-01-01T00:00:00.000Z".to_string(), b));

        tx.execute("DELETE FROM blob_orphans WHERE hash = ?1", [&next.1])
            .unwrap();
        let last = orphans(&tx, Some(&next), 2).unwrap();
        assert_eq!(hashes(&last), vec![c]);
        assert_eq!((last.count, last.size_bytes, last.next), (2, 15, None));
    }

    #[test]
    fn the_orphans_say_when_the_last_run_finished_and_refuse_a_damaged_time_or_size() {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&conn).unwrap();
        let tx = conn.transaction().unwrap();
        let held = "INSERT INTO housekeeping_jobs (name, next_run_at, last_finished_at, last_outcome) \
                    VALUES ('blob-orphans', '2026-01-02T00:00:00.000Z', ?1, ?2)";
        tx.execute(held, params!["2026-01-01T00:00:00.000Z", "held"])
            .unwrap();
        assert_eq!(orphans(&tx, None, 1).unwrap().found_at, None);
        tx.execute("UPDATE housekeeping_jobs SET last_outcome = 'failed'", [])
            .unwrap();
        assert_eq!(orphans(&tx, None, 1).unwrap().found_at, None);
        tx.execute(
            "UPDATE housekeeping_jobs SET last_outcome = 'succeeded'",
            [],
        )
        .unwrap();
        assert_eq!(
            orphans(&tx, None, 1).unwrap().found_at.as_deref(),
            Some("2026-01-01T00:00:00.000Z")
        );
        tx.execute("UPDATE housekeeping_jobs SET last_finished_at = 'soon'", [])
            .unwrap();
        assert!(orphans(&tx, None, 1).is_err());
        tx.execute("UPDATE housekeeping_jobs SET last_finished_at = NULL", [])
            .unwrap();
        orphaned(&tx, "d", 1, "2026-01-01T00:00:00.000Z");
        tx.execute("PRAGMA ignore_check_constraints = ON", [])
            .unwrap();
        tx.execute("UPDATE blobs SET size_bytes = -4", []).unwrap();
        assert!(orphans(&tx, None, 1).is_err(), "a negative size is refused");
    }

    #[test]
    fn the_lenders_walk_one_seek_per_distinct_answer_however_many_rows_lend() {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&conn).unwrap();
        let tx = conn.transaction().unwrap();
        let hash = Hash::parse(&format!("sha256:{}", "a".repeat(64))).unwrap();
        let other = Hash::parse(&format!("sha256:{}", "b".repeat(64))).unwrap();
        for seq in 0..2_000 {
            lent(&tx, &hash, seq, "item", ["core.note", "", ""]);
            lent(&tx, &hash, seq, "extension", ["core.note", "", "acme"]);
            lent(&tx, &other, seq, "item", ["core.task", "", ""]);
        }
        lent(&tx, &hash, 1, "edge", ["core.note", "parent-of", ""]);
        lent(&tx, &hash, 9_000, "item", ["core.task", "", ""]);
        tx.execute(
            "UPDATE blob_references SET lends = 0 WHERE hash = ?1 AND seq = 9000",
            [hash.as_str()],
        )
        .unwrap();

        let walked: Vec<Lender> = lenders(&tx, &hash).map(Result::unwrap).collect();
        assert_eq!(
            walked,
            vec![
                Lender::Edge {
                    edge_type: "parent-of".into(),
                    from_type: "core.note".into(),
                },
                Lender::Extension {
                    namespace: "acme".into(),
                    item_type: "core.note".into(),
                },
                Lender::Item {
                    type_id: "core.note".into(),
                },
            ]
        );

        let steps: i32 = LENDER_AFTER
            .iter()
            .map(|sql| {
                let statement = tx.prepare_cached(sql).unwrap();
                statement.get_status(StatementStatus::VmStep)
            })
            .sum();
        assert!(
            steps < 1_000,
            "{steps} steps for 4,000 rows that lend alike"
        );
        for (depth, sql) in LENDER_AFTER.iter().enumerate() {
            let bound = vec![""; depth + 2];
            let plan: Vec<String> = tx
                .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .unwrap()
                .query_map(params_from_iter(bound), |row| row.get(3))
                .unwrap()
                .map(|detail| detail.unwrap())
                .collect();
            let plan = plan.join("; ");
            assert!(plan.contains("COVERING INDEX blob_lenders"), "{plan}");
            assert!(!plan.contains("TEMP B-TREE"), "{plan}");
        }
    }

    const HEX: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn names() -> HashSet<&'static [u8]> {
        HashSet::from([HEX.as_bytes()])
    }

    #[test]
    fn a_row_may_name_a_candidate_inside_a_longer_hex_run_or_behind_an_escape() {
        for raw in [
            format!("see sha256:{HEX}."),
            format!("sha256%3a{HEX}"),
            format!("ab{HEX}cd"),
            "an escape \\u0030 hides a digest".to_string(),
        ] {
            assert!(may_name(raw.as_bytes(), &names()), "{raw}");
        }
    }

    #[test]
    fn a_row_without_a_candidate_is_passed_over() {
        let other = "f".repeat(64);
        for raw in [
            String::new(),
            other,
            HEX[..63].to_string(),
            HEX.to_uppercase(),
            format!("{} {}", &HEX[..32], &HEX[32..]),
        ] {
            assert!(!may_name(raw.as_bytes(), &names()), "{raw}");
        }
    }
}
