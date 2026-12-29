use super::meta::{meta_delete, meta_get, meta_set};
use super::verdicts::{Answered, SELF_CLEARING, record_verdict};
use crate::error::CoreError;
use crate::model::{Verdict, WriteKind};
use rusqlite::{Connection, named_params, params, params_from_iter};
use std::collections::{HashMap, HashSet};

pub fn stated_size(conn: &Connection, hash: &str) -> Result<Option<u64>, CoreError> {
    let size: Option<i64> = conn.query_row(
        &format!(
            "WITH RECURSIVE {FILE_TYPES}
             SELECT MAX(size) FROM (
               SELECT CASE WHEN json_valid(properties) THEN
                        CASE WHEN json_extract(properties, '$.blob_ref') = ?1
                              AND json_type(properties, '$.size_bytes') = 'integer'
                             THEN json_extract(properties, '$.size_bytes') END
                      END AS size
                 FROM items AS f WHERE {IS_FILE})
             WHERE size > 0"
        ),
        [hash],
        |row| row.get(0),
    )?;
    Ok(size.and_then(|size| u64::try_from(size).ok()))
}

/// `core.file` and every type the catalog sets beneath it, as a common table
/// expression of a `WITH RECURSIVE`; `UNION` ends a cycle of parents.
const FILE_TYPES: &str = "file_types(id) AS (
    SELECT 'core.file'
    UNION SELECT types.id FROM types JOIN file_types ON types.parent = file_types.id)";

const IS_FILE: &str = "(f.type LIKE 'core.file.%' OR f.type IN (SELECT id FROM file_types))";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub item_id: String,
    pub hash: String,
    pub stated: Option<u64>,
}

pub fn attachments(conn: &Connection) -> Result<Vec<Attachment>, CoreError> {
    attachments_where(conn, "1", &[])
}

fn attachments_touching(conn: &Connection, ids: &[&str]) -> Result<Vec<Attachment>, CoreError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let marks = vec!["?"; ids.len()].join(", ");
    let attached: bool = conn
        .prepare_cached(&format!(
            "SELECT EXISTS (SELECT 1 FROM edges WHERE edge_type = '{ATTACHED_TO}' AND from_id IN ({marks}))
                 OR EXISTS (SELECT 1 FROM edges WHERE edge_type = '{ATTACHED_TO}' AND to_id IN ({marks}))"
        ))?
        .query_row(params_from_iter([ids, ids].concat()), |row| row.get(0))?;
    if !attached {
        return Ok(Vec::new());
    }
    attachments_where(
        conn,
        &format!(
            "(f.id IN ({marks}) OR f.id IN (
               SELECT from_id FROM edges
                WHERE edge_type = '{ATTACHED_TO}' AND to_id IN ({marks})))"
        ),
        &[ids, ids].concat(),
    )
}

fn attachments_where(
    conn: &Connection,
    condition: &str,
    values: &[&str],
) -> Result<Vec<Attachment>, CoreError> {
    let sql = format!(
        "WITH RECURSIVE {FILE_TYPES}
         SELECT id, hash, size FROM (
           SELECT f.id AS id,
                  CASE WHEN json_valid(f.properties) THEN
                    CASE WHEN json_type(f.properties, '$.blob_ref') = 'text'
                         THEN json_extract(f.properties, '$.blob_ref') END
                  END AS hash,
                  CASE WHEN json_valid(f.properties) THEN
                    CASE WHEN json_type(f.properties, '$.size_bytes') = 'integer'
                         THEN json_extract(f.properties, '$.size_bytes') END
                  END AS size
             FROM items AS f
            WHERE {IS_FILE} AND f.state != 'trashed'
              AND EXISTS (
                SELECT 1 FROM edges AS e JOIN items AS t ON t.id = e.to_id
                 WHERE e.from_id = f.id AND e.edge_type = '{ATTACHED_TO}'
                   AND t.state != 'trashed')
              AND {condition})
          WHERE hash IS NOT NULL
          ORDER BY id"
    );
    let mut statement = conn.prepare_cached(&sql)?;
    let found = statement
        .query_map(params_from_iter(values), |row| {
            Ok(Attachment {
                item_id: row.get(0)?,
                hash: row.get(1)?,
                stated: row
                    .get::<_, Option<i64>>(2)?
                    .and_then(|size| u64::try_from(size).ok())
                    .filter(|size| *size > 0),
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(found)
}

pub fn attachments_not_in_copy(conn: &Connection) -> Result<u64, CoreError> {
    let outside: i64 = conn.query_row(
        &format!(
            "SELECT COUNT(DISTINCT e.from_id)
               FROM edges AS e JOIN items AS t ON t.id = e.to_id
              WHERE e.edge_type = '{ATTACHED_TO}' AND t.state != 'trashed'
                AND NOT EXISTS (SELECT 1 FROM items AS f WHERE f.id = e.from_id)"
        ),
        [],
        |row| row.get(0),
    )?;
    Ok(u64::try_from(outside).unwrap_or(0))
}

const ATTACHED_TO: &str = "attached-to";

/// Present from the start of a hydration until one completes: the copy is not whole, so the kept set only grows. Not cleared when the copy expires, which can happen part way.
const META_ATTACHMENTS_GROWING: &str = "attachments_growing";

fn hexes(found: &[Attachment]) -> HashSet<String> {
    found
        .iter()
        .filter_map(|attachment| crate::blob::hex_of(&attachment.hash).ok())
        .map(str::to_string)
        .collect()
}

pub fn kept_attachments(conn: &Connection) -> Result<HashSet<String>, CoreError> {
    let mut statement = conn.prepare_cached("SELECT hex FROM attachment_bytes")?;
    let found = statement
        .query_map([], |row| row.get(0))?
        .collect::<Result<HashSet<String>, _>>()?;
    Ok(found)
}

pub fn attachments_growing(conn: &Connection) -> Result<bool, CoreError> {
    Ok(meta_get(conn, META_ATTACHMENTS_GROWING)?.is_some())
}

/// Called in the transaction that starts a hydration, before it clears the
/// copy.
pub fn attachments_start_growing(conn: &Connection) -> Result<(), CoreError> {
    meta_set(conn, META_ATTACHMENTS_GROWING, "1")
}

/// Called in the transaction that completes a hydration: the copy is whole,
/// so the kept set becomes exactly its attachments.
pub fn attachments_whole(conn: &Connection) -> Result<(), CoreError> {
    meta_delete(conn, META_ATTACHMENTS_GROWING)?;
    reconcile_attachments(conn)
}

pub fn reconcile_attachments(conn: &Connection) -> Result<(), CoreError> {
    let now = hexes(&attachments(conn)?);
    if !attachments_growing(conn)? {
        for hex in kept_attachments(conn)?.difference(&now) {
            conn.execute("DELETE FROM attachment_bytes WHERE hex = ?1", [hex])?;
        }
    }
    let mut insert =
        conn.prepare_cached("INSERT OR IGNORE INTO attachment_bytes (hex) VALUES (?1)")?;
    for hex in now {
        insert.execute([hex])?;
    }
    Ok(())
}

/// The kept bytes a change to the rows or edges of `ids` can end, read
/// before the change, for `attachments_changed` after it.
pub(super) fn attachments_before(
    conn: &Connection,
    ids: &[&str],
) -> Result<HashSet<String>, CoreError> {
    Ok(hexes(&attachments_touching(conn, ids)?))
}

pub(super) fn attachments_changed(
    conn: &Connection,
    ids: &[&str],
    before: HashSet<String>,
) -> Result<(), CoreError> {
    let now = hexes(&attachments_touching(conn, ids)?);
    let mut insert =
        conn.prepare_cached("INSERT OR IGNORE INTO attachment_bytes (hex) VALUES (?1)")?;
    for hex in &now {
        insert.execute([hex])?;
    }
    if before.is_subset(&now) || attachments_growing(conn)? {
        return Ok(());
    }
    for hex in before.difference(&now) {
        let named = [format!("{}{hex}", crate::blob::PREFIX), hex.clone()];
        let named: Vec<&str> = named.iter().map(String::as_str).collect();
        let condition = "CASE WHEN json_valid(f.properties)
                           THEN json_extract(f.properties, '$.blob_ref') END IN (?, ?)";
        if attachments_where(conn, condition, &named)?.is_empty() {
            conn.execute("DELETE FROM attachment_bytes WHERE hex = ?1", [hex])?;
        }
    }
    Ok(())
}

pub fn attachment_misses(conn: &Connection) -> Result<HashMap<String, String>, CoreError> {
    let mut statement =
        conn.prepare_cached("SELECT hex, miss FROM attachment_bytes WHERE miss IS NOT NULL")?;
    let found = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<HashMap<String, String>, _>>()?;
    Ok(found)
}

pub fn set_attachment_miss(
    conn: &Connection,
    hex: &str,
    reason: Option<&str>,
) -> Result<(), CoreError> {
    conn.execute(
        "UPDATE attachment_bytes SET miss = ?2 WHERE hex = ?1",
        params![hex, reason],
    )?;
    Ok(())
}

#[derive(Default)]
struct NeededByUntaken {
    uploads: HashSet<String>,
    bytes: HashSet<String>,
}

fn needed_by_untaken(conn: &Connection) -> Result<NeededByUntaken, CoreError> {
    let mut needed = NeededByUntaken::default();
    let mut statement = conn.prepare_cached(
        "SELECT depends_on, payload FROM queue
          WHERE kind <> ?1 AND (verdict IS NULL OR verdict NOT IN (?2, ?3, ?4))",
    )?;
    let mut rows = statement.query([
        WriteKind::UploadBlob.as_str(),
        Verdict::Accepted.as_str(),
        Verdict::Merged.as_str(),
        Verdict::Conflicted.as_str(),
    ])?;
    while let Some(row) = rows.next()? {
        if let Some(waits_on) = row.get::<_, Option<String>>(0)? {
            needed
                .uploads
                .extend(serde_json::from_str::<Vec<String>>(&waits_on)?);
        }
        let payload = row.get_ref(1)?.as_str().map_err(rusqlite::Error::from)?;
        needed
            .bytes
            .extend(digests_in(payload).into_iter().map(str::to_string));
    }
    Ok(needed)
}

// Looks at one letter in 64 until it meets a digit, because a trim reads every waiting write whole. Takes the last 64 digits of a longer run: the escaped `sha256%3a` runs into the digest.
fn digests_in(text: &str) -> Vec<&str> {
    const DIGITS: usize = 64;
    let bytes = text.as_bytes();
    let is_digit = |byte: &u8| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
    let mut found = Vec::new();
    let mut at = DIGITS - 1;
    while at < bytes.len() {
        if is_digit(&bytes[at]) {
            let before = bytes[..at].iter().rev().take_while(|b| is_digit(b)).count();
            let after = bytes[at..].iter().take_while(|b| is_digit(b)).count();
            at += after;
            if before + after >= DIGITS {
                found.extend(text.get(at - DIGITS..at));
            }
        }
        at += DIGITS;
    }
    found
}

/// The hex of the bytes the queue needs: those of an upload not taken, and those a write not taken names or waits on.
pub fn bytes_queue_needs(conn: &Connection) -> Result<HashSet<String>, CoreError> {
    let NeededByUntaken { uploads, mut bytes } = needed_by_untaken(conn)?;
    let mut statement = conn.prepare_cached(
        "SELECT id, blob, verdict IS NULL OR verdict NOT IN (?2, ?3, ?4) FROM queue
          WHERE kind = ?1 AND blob IS NOT NULL",
    )?;
    let mut rows = statement.query([
        WriteKind::UploadBlob.as_str(),
        Verdict::Accepted.as_str(),
        Verdict::Merged.as_str(),
        Verdict::Conflicted.as_str(),
    ])?;
    while let Some(row) = rows.next()? {
        if (row.get(2)? || uploads.contains(&row.get::<_, String>(0)?))
            && let Ok(hex) = crate::blob::hex_of(&row.get::<_, String>(1)?)
        {
            bytes.insert(hex.to_string());
        }
    }
    Ok(bytes)
}

/// Of the bytes the queue needs, those an upload in the queue names.
pub fn uploads_queue_needs(conn: &Connection) -> Result<HashSet<String>, CoreError> {
    let needed = bytes_queue_needs(conn)?;
    let uploads = conn
        .prepare_cached("SELECT blob FROM queue WHERE kind = ?1 AND blob IS NOT NULL")?
        .query_map([WriteKind::UploadBlob.as_str()], |row| row.get(0))?
        .collect::<Result<Vec<String>, _>>()?;
    Ok(uploads
        .iter()
        .filter_map(|hash| crate::blob::hex_of(hash).ok())
        .filter(|hex| needed.contains(*hex))
        .map(str::to_string)
        .collect())
}

pub(super) fn answered_uploads_needed(conn: &Connection) -> Result<Vec<String>, CoreError> {
    let answered = conn
        .prepare_cached(
            "SELECT id, blob FROM queue
              WHERE kind = ?1 AND blob IS NOT NULL AND verdict IS NOT NULL",
        )?
        .query_map([WriteKind::UploadBlob.as_str()], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?
        .collect::<Result<Vec<(String, String)>, _>>()?;
    if answered.is_empty() {
        return Ok(Vec::new());
    }
    let NeededByUntaken { uploads, bytes } = needed_by_untaken(conn)?;
    Ok(answered
        .into_iter()
        .filter(|(id, hash)| {
            uploads.contains(id) || crate::blob::hex_of(hash).is_ok_and(|hex| bytes.contains(hex))
        })
        .map(|(id, _)| id)
        .collect())
}

/// The server refuses a file write from a credential that neither sent its bytes nor may read them (`blobs/proof-file-refused`).
pub fn uploads_to_send_again(
    conn: &Connection,
    credential: &str,
) -> Result<Vec<(String, String)>, CoreError> {
    let [credential_refused, awaiting] = SELF_CLEARING;
    let mut statement = conn.prepare(
        "SELECT upload.id, upload.blob FROM queue AS upload
          WHERE upload.kind = :upload AND upload.blob IS NOT NULL
            AND upload.verdict IN (:accepted, :merged, :conflicted)
            AND (SELECT value FROM meta WHERE key = 'sent_as/' || upload.id)
                IS NOT :credential
            AND EXISTS (
              SELECT 1 FROM queue AS waiting, json_each(waiting.depends_on) AS named
               WHERE named.value = upload.id
                 AND (waiting.verdict IS NULL
                      OR waiting.verdict = :blocked
                         AND waiting.reason IN (:credential_refused, :awaiting))
            )
          ORDER BY upload.seq",
    )?;
    let rows = statement
        .query_map(
            named_params! {
                ":upload": WriteKind::UploadBlob.as_str(),
                ":accepted": Verdict::Accepted.as_str(),
                ":merged": Verdict::Merged.as_str(),
                ":conflicted": Verdict::Conflicted.as_str(),
                ":credential": credential,
                ":blocked": Verdict::Blocked.as_str(),
                ":credential_refused": credential_refused,
                ":awaiting": awaiting,
            },
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// An upload carries no idempotency key: the door is idempotent by content.
pub fn send_upload_again(conn: &Connection, id: &str) -> Result<(), CoreError> {
    conn.execute(
        "UPDATE queue
            SET verdict = NULL, reason = NULL, answer = NULL,
                conflicted_copy_id = NULL, answered_at = NULL, answered_after_seq = NULL,
                refusals = 0, sent = 0
          WHERE id = ?1 AND kind = ?2",
        params![id, WriteKind::UploadBlob.as_str()],
    )?;
    Ok(())
}

pub const BYTES_ABSENT: &str = "blob_not_found";

pub(super) const BYTES_SENT_AGAIN: &str = "bytes_sent_again/";

fn bytes_sent_again_key(id: &str) -> String {
    format!("{BYTES_SENT_AGAIN}{id}")
}

pub fn forget_bytes_sent_again(conn: &Connection, id: &str) -> Result<(), CoreError> {
    meta_delete(conn, &bytes_sent_again_key(id))
}

pub fn send_bytes_again(
    conn: &Connection,
    id: &str,
    held: impl Fn(&str) -> bool,
) -> Result<bool, CoreError> {
    let key = bytes_sent_again_key(id);
    if meta_get(conn, &key)?.is_some() {
        return Ok(false);
    }
    let mut statement = conn.prepare(
        "SELECT upload.id, upload.blob,
                EXISTS (SELECT 1 FROM queue AS ahead
                         WHERE ahead.kind = :upload AND ahead.blob = upload.blob
                           AND ahead.verdict IS NULL AND ahead.seq < waiting.seq)
           FROM queue AS waiting, json_each(waiting.depends_on) AS named, queue AS upload
          WHERE waiting.id = :id AND upload.id = named.value
            AND upload.kind = :upload AND upload.blob IS NOT NULL
            AND upload.verdict IN (:accepted, :merged, :conflicted)",
    )?;
    let taken = statement
        .query_map(
            named_params! {
                ":id": id,
                ":upload": WriteKind::UploadBlob.as_str(),
                ":accepted": Verdict::Accepted.as_str(),
                ":merged": Verdict::Merged.as_str(),
                ":conflicted": Verdict::Conflicted.as_str(),
            },
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, bool>(2)?,
                ))
            },
        )?
        .collect::<Result<Vec<_>, _>>()?;
    let mut waits = false;
    for (upload, hash, going) in taken {
        if !held(&hash) {
            continue;
        }
        if !going {
            send_upload_again(conn, &upload)?;
        }
        waits = true;
    }
    if waits {
        record_verdict(
            conn,
            id,
            &Answered {
                verdict: Verdict::Blocked,
                reason: Some(crate::model::AWAITING_DEPENDENCY),
                answer: None,
                conflicted_copy_id: None,
            },
        )?;
        meta_set(conn, &key, "1")?;
    }
    Ok(waits)
}

#[cfg(test)]
mod tests {
    use super::digests_in;

    #[test]
    fn finds_every_digest_a_payload_names_wherever_it_stands() {
        let [a, b] = ["0a", "f7"].map(|pair| pair.repeat(32));
        for before in 0..130 {
            let lead = "é ".repeat(before / 2) + &"-".repeat(before % 2);
            for text in [
                format!("{lead}{a} {b}"),
                format!("{lead}sha256:{a}{lead}\"{b}\""),
                format!("{lead}sha256%3a{a}, sha256%3A{b}{lead}"),
            ] {
                assert_eq!(digests_in(&text), [&a, &b], "{text}");
            }
        }
        assert!(digests_in(&format!("{} {}", &a[1..], &b[1..])).is_empty());
    }
}
