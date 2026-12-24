use super::Cached;
use super::meta::{meta_get, meta_set};
use crate::error::CoreError;
use crate::model::{Tier, WriteKind};
use rusqlite::{Connection, OptionalExtension, params};

const CHOSEN_TIER: &str = "chosen_tier/";
const CLEARED_TIME: &str = "cleared_time/";

pub(super) fn chosen_tier_key(id: &str) -> String {
    format!("{CHOSEN_TIER}{id}")
}

pub(crate) fn cleared_time_key(create: &str) -> String {
    format!("{CLEARED_TIME}{create}")
}

pub(super) const MADE: &str = "made/";

fn made_key(item_id: &str) -> String {
    format!("{MADE}{item_id}")
}

/// Kept apart from the queue, which an app empties once it has read the answers.
pub(crate) fn note_made(conn: &Connection, item_id: &str, version: i64) -> Result<(), CoreError> {
    meta_set(conn, &made_key(item_id), &version.to_string())
}

pub fn made_version(conn: &Connection, item_id: &str) -> Result<Option<i64>, CoreError> {
    Ok(meta_get(conn, &made_key(item_id))?.and_then(|version| version.parse().ok()))
}

const COPY_KEPT: i64 = 0;

/// In place of the version its create made: an editor that read the item at version 0 may have read text that only the conflicted copy keeps.
pub(crate) fn note_copy_kept(conn: &Connection, item_id: &str) -> Result<(), CoreError> {
    note_made(conn, item_id, COPY_KEPT)
}

pub(crate) fn copy_kept(conn: &Connection, item_id: &str) -> Result<bool, CoreError> {
    Ok(made_version(conn, item_id)? == Some(COPY_KEPT))
}

pub(crate) fn forget_made(conn: &Connection, item_id: &str) -> Result<(), CoreError> {
    super::meta::meta_delete(conn, &made_key(item_id))
}

pub(crate) fn forget_owed_time_clears(conn: &Connection, item_id: &str) -> Result<(), CoreError> {
    conn.execute_cached(
        "DELETE FROM main.meta
          WHERE key IN (SELECT 'cleared_time/' || id FROM queue
                         WHERE item_id = ?1 AND kind = ?2)",
        params![item_id, WriteKind::CreateItem.as_str()],
    )?;
    Ok(())
}

pub fn choose_tier(conn: &Connection, id: &str, tier: Tier) -> Result<(), CoreError> {
    meta_set(conn, &chosen_tier_key(id), tier.as_str())
}

pub fn chosen_tier(conn: &Connection, id: &str) -> Result<Option<Tier>, CoreError> {
    meta_get(conn, &chosen_tier_key(id))?
        .map(|tier| tier.parse())
        .transpose()
}

const META_CREDENTIAL_SOURCE: &str = "credential_source";

#[derive(serde::Serialize, serde::Deserialize)]
struct CredentialSource {
    credential: String,
    source: Option<String>,
}

pub fn learn_source(
    conn: &Connection,
    credential: &str,
    source: Option<&str>,
) -> Result<(), CoreError> {
    meta_set(
        conn,
        META_CREDENTIAL_SOURCE,
        &serde_json::to_string(&CredentialSource {
            credential: credential.into(),
            source: source.map(str::to_string),
        })?,
    )
}

pub fn learned_source(
    conn: &Connection,
    credential: &str,
) -> Result<Option<Option<String>>, CoreError> {
    Ok(meta_get(conn, META_CREDENTIAL_SOURCE)?
        .map(|text| serde_json::from_str::<CredentialSource>(&text))
        .transpose()?
        .filter(|learned| learned.credential == credential)
        .map(|learned| learned.source))
}

const META_STAMPED_SOURCE: &str = "stamped_source";

// Kept apart from `learn_source`, which holds what the server says of the credential itself: for an app's token, nothing. A resend compares that with what it recorded at the first send.
pub(crate) fn learn_stamped(
    conn: &Connection,
    credential: &str,
    source: &str,
) -> Result<(), CoreError> {
    meta_set(
        conn,
        META_STAMPED_SOURCE,
        &serde_json::to_string(&CredentialSource {
            credential: credential.into(),
            source: Some(source.into()),
        })?,
    )
}

pub(crate) fn stamped_source(
    conn: &Connection,
    credential: &str,
) -> Result<Option<String>, CoreError> {
    Ok(meta_get(conn, META_STAMPED_SOURCE)?
        .map(|text| serde_json::from_str::<CredentialSource>(&text))
        .transpose()?
        .filter(|learned| learned.credential == credential)
        .and_then(|learned| learned.source))
}

const SENT_AS: &str = "sent_as/";
const SENT_SOURCE: &str = "sent_source/";

/// The server holds an idempotency key, and credits an upload, to the credential that sent it (`items/idempotency-credential`).
pub fn record_sent_as(conn: &Connection, id: &str, credential: &str) -> Result<(), CoreError> {
    meta_set(conn, &format!("{SENT_AS}{id}"), credential)
}

pub fn sent_as(conn: &Connection, id: &str) -> Result<Option<String>, CoreError> {
    meta_get(conn, &format!("{SENT_AS}{id}"))
}

/// A renewal replaces the bearer a credential sends, not the credential: the server holds a key and an upload to the sign-in the new token carries (`items/idempotency-signed-in`).
pub fn move_sent_as(conn: &Connection, from: &str, to: &str) -> Result<(), CoreError> {
    conn.execute(
        "UPDATE meta SET value = ?2 WHERE key >= ?3 AND key < ?4 AND value = ?1",
        params![from, to, SENT_AS, super::meta::prefix_end(SENT_AS)],
    )?;
    if let Some(source) = stamped_source(conn, from)? {
        learn_stamped(conn, to, &source)?;
    }
    Ok(())
}

pub fn record_sent_source(
    conn: &Connection,
    id: &str,
    source: Option<&str>,
) -> Result<(), CoreError> {
    meta_set(
        conn,
        &format!("{SENT_SOURCE}{id}"),
        &serde_json::to_string(&source)?,
    )
}

pub fn sent_source(conn: &Connection, id: &str) -> Result<Option<Option<String>>, CoreError> {
    Ok(meta_get(conn, &format!("{SENT_SOURCE}{id}"))?
        .map(|text| serde_json::from_str(&text))
        .transpose()?)
}

const SENT_AT_VERSION: &str = "sent_at_version/";
const RESENT_AT_VERSION: &str = "resent_at_version/";

pub fn record_sent_at_version(conn: &Connection, id: &str, version: i64) -> Result<(), CoreError> {
    meta_set(
        conn,
        &format!("{SENT_AT_VERSION}{id}"),
        &version.to_string(),
    )
}

pub fn sent_at_version(conn: &Connection, id: &str) -> Result<Option<i64>, CoreError> {
    version_at(conn, &format!("{SENT_AT_VERSION}{id}"))
}

/// The server fingerprints the query and body a key was first sent with, so every send under it names this version.
pub fn record_resent_at_version(
    conn: &Connection,
    id: &str,
    version: i64,
) -> Result<(), CoreError> {
    meta_set(
        conn,
        &format!("{RESENT_AT_VERSION}{id}"),
        &version.to_string(),
    )
}

pub fn resent_at_version(conn: &Connection, id: &str) -> Result<Option<i64>, CoreError> {
    version_at(conn, &format!("{RESENT_AT_VERSION}{id}"))
}

pub(super) fn forget_versions_named(conn: &Connection, id: &str) -> Result<(), CoreError> {
    super::meta::meta_delete(conn, &format!("{SENT_AT_VERSION}{id}"))?;
    super::meta::meta_delete(conn, &format!("{RESENT_AT_VERSION}{id}"))
}

pub(crate) fn forget_read_tags(conn: &Connection, id: &str) -> Result<(), CoreError> {
    let payload: String =
        conn.query_row_cached("SELECT payload FROM queue WHERE id = ?1", [id], |row| {
            row.get(0)
        })?;
    let mut body: serde_json::Value = serde_json::from_str(&payload)?;
    if body
        .as_object_mut()
        .and_then(|object| object.remove("read_tags"))
        .is_some()
    {
        conn.execute_cached(
            "UPDATE queue SET payload = ?2 WHERE id = ?1",
            params![id, serde_json::to_string(&body)?],
        )?;
    }
    Ok(())
}

const READ_REVISION: &str = "read_revision/";

pub(crate) fn record_read_revision(
    conn: &Connection,
    id: &str,
    revision: &str,
) -> Result<(), CoreError> {
    meta_set(conn, &format!("{READ_REVISION}{id}"), revision)
}

pub fn read_revision(conn: &Connection, id: &str) -> Result<Option<String>, CoreError> {
    meta_get(conn, &format!("{READ_REVISION}{id}"))
}

pub(crate) fn forget_read_revision(conn: &Connection, id: &str) -> Result<(), CoreError> {
    super::meta::meta_delete(conn, &format!("{READ_REVISION}{id}"))
}

const REFUSED_WHEN_MOVED: &str = "refused_when_moved/";

pub(crate) fn refuse_when_moved(conn: &Connection, id: &str) -> Result<(), CoreError> {
    meta_set(conn, &format!("{REFUSED_WHEN_MOVED}{id}"), "1")
}

const UNSHOWN: &str = "unshown";

/// Whether an exact edit was made over text the server's item does not hold, and so names a base it is refused on.
pub(crate) fn note_exact_unshown(
    conn: &Connection,
    id: &str,
    unshown: bool,
) -> Result<(), CoreError> {
    if refused_when_moved(conn, id)? {
        let value = if unshown { UNSHOWN } else { "1" };
        meta_set(conn, &format!("{REFUSED_WHEN_MOVED}{id}"), value)?;
    }
    Ok(())
}

pub(crate) fn exact_unshown(conn: &Connection, id: &str) -> Result<bool, CoreError> {
    Ok(meta_get(conn, &format!("{REFUSED_WHEN_MOVED}{id}"))?.as_deref() == Some(UNSHOWN))
}

pub(crate) fn refused_when_moved(conn: &Connection, id: &str) -> Result<bool, CoreError> {
    Ok(meta_get(conn, &format!("{REFUSED_WHEN_MOVED}{id}"))?.is_some())
}

const BASES_UNREAD: &str = "bases_unread/";

/// The rows of a kept row write whose base did not read, which a release sends without one.
pub(crate) fn unread_bases(conn: &Connection, id: &str) -> Result<Vec<String>, CoreError> {
    Ok(meta_get(conn, &format!("{BASES_UNREAD}{id}"))?
        .and_then(|rows| serde_json::from_str(&rows).ok())
        .unwrap_or_default())
}

pub(crate) fn record_unread_bases(
    conn: &Connection,
    id: &str,
    rows: &str,
) -> Result<(), CoreError> {
    meta_set(conn, &format!("{BASES_UNREAD}{id}"), rows)
}

const FIRST_FAILED: &str = "first_failed/";

/// Notes the send that met a write's first environmental failure since it was queued or released, by its place in the order of sends.
pub fn note_first_failure(conn: &Connection, id: &str) -> Result<(), CoreError> {
    let key = format!("{FIRST_FAILED}{id}");
    if meta_get(conn, &key)?.is_none()
        && let Some(sent) = super::last_sent_seq(conn, id)?
    {
        meta_set(conn, &key, &sent.to_string())?;
    }
    Ok(())
}

/// 0, before every send, where the write has met no such failure.
pub fn first_failed_send(conn: &Connection, id: &str) -> Result<i64, CoreError> {
    Ok(meta_get(conn, &format!("{FIRST_FAILED}{id}"))?
        .and_then(|sent| sent.parse().ok())
        .unwrap_or_default())
}

pub(super) fn forget_first_failure(conn: &Connection, id: &str) -> Result<(), CoreError> {
    super::meta::meta_delete(conn, &format!("{FIRST_FAILED}{id}"))
}

fn version_at(conn: &Connection, key: &str) -> Result<Option<i64>, CoreError> {
    meta_get(conn, key)?
        .map(|version| {
            version
                .parse()
                .map_err(|_| CoreError::Store(format!("{key} holds no version: {version}")))
        })
        .transpose()
}

/// The `meta` prefixes of what a write keeps beside its queue row, each ending in the write's id.
pub(crate) const WRITE_STATE: [&str; 11] = [
    CHOSEN_TIER,
    CLEARED_TIME,
    SENT_AS,
    SENT_SOURCE,
    SENT_AT_VERSION,
    RESENT_AT_VERSION,
    READ_REVISION,
    REFUSED_WHEN_MOVED,
    BASES_UNREAD,
    FIRST_FAILED,
    super::attachments::BYTES_SENT_AGAIN,
];

pub(super) fn forget_write_state(conn: &Connection, id: &str) -> Result<(), CoreError> {
    for prefix in WRITE_STATE {
        super::meta::meta_delete(conn, &format!("{prefix}{id}"))?;
    }
    Ok(())
}

/// What a credential is known by in the copy: a digest of what it sends,
/// never the credential itself.
pub fn credential_digest(authorization: &str) -> String {
    use sha2::Digest;
    hex::encode(sha2::Sha256::digest(authorization.as_bytes()))
}

pub fn source_of(
    conn: &Connection,
    named: Option<&str>,
    credential: Option<&str>,
) -> Result<Option<String>, CoreError> {
    if let Some(named) = named {
        return Ok(Some(named.into()));
    }
    let Some(credential) = credential else {
        return Ok(None);
    };
    match learned_source(conn, credential)?.flatten() {
        Some(source) => Ok(Some(source)),
        None => stamped_source(conn, credential),
    }
}

pub fn unsent(conn: &Connection, id: &str) -> Result<bool, CoreError> {
    Ok(conn
        .query_row_cached("SELECT sent FROM queue WHERE id = ?1", [id], |row| {
            row.get::<_, i64>(0)
        })
        .optional()?
        == Some(0))
}

/// Only before the write is first sent: the body sent is the one every
/// retry under its key sends again.
pub fn set_unsent_payload(conn: &Connection, id: &str, payload: &str) -> Result<(), CoreError> {
    conn.execute_cached(
        "UPDATE queue SET payload = ?2 WHERE id = ?1 AND sent = 0",
        params![id, payload],
    )?;
    Ok(())
}
