use rusqlite::{Connection, OptionalExtension, params};

use super::scope::{ScopeSet, common};
use crate::app::clock::Stamp;

// An upgrade runs this before later migrations, so it names only the columns it reads, and a row
// that does not read binds what it can rather than stop the upgrade.

/// A grant whose scopes do not read holds nothing.
pub(crate) fn hold(
    conn: &Connection,
    grant_id: &str,
    now: i64,
) -> rusqlite::Result<(Option<String>, ScopeSet)> {
    let granted: Option<String> = conn
        .query_row(
            "SELECT scopes FROM oauth_consents WHERE grant_id = ?1",
            [grant_id],
            |row| row.get(0),
        )
        .optional()?;
    let Some(granted) = granted.as_deref().and_then(scopes_of) else {
        tracing::warn!(grant = %grant_id, "A grant's scopes do not read, so its webhooks hold none");
        return Ok((None, ScopeSet::default()));
    };
    let Some(chain_id) = chain_of(conn, grant_id, now)? else {
        return Ok((None, granted));
    };
    let scopes = match live_token_scopes(conn, &chain_id, now)? {
        Some(token) => common(&granted, &token),
        None => granted,
    };
    Ok((Some(chain_id), scopes))
}

/// The newest chain that can still refresh, or else the newest chain of any state.
fn chain_of(conn: &Connection, grant_id: &str, now: i64) -> rusqlite::Result<Option<String>> {
    let now = Stamp::from_ms(now).map(|stamp| stamp.to_string()).ok();
    conn.query_row(
        "SELECT chain_id FROM ( \
         SELECT r.chain_id, r.created_at, r.id, \
                r.rotated_at IS NULL AND r.ended_at IS NULL AND r.expires_at > ?2 AS live \
         FROM oauth_refresh_tokens r \
         JOIN oauth_consents c ON c.client_id = r.client_id AND c.owner_id = r.owner_id \
         WHERE c.grant_id = ?1 \
         UNION ALL \
         SELECT t.chain_id, t.created_at, t.id, 0 FROM oauth_access_tokens t \
         JOIN oauth_consents c ON c.client_id = t.client_id AND c.owner_id = t.owner_id \
         WHERE c.grant_id = ?1) \
         ORDER BY live DESC, created_at DESC, id DESC LIMIT 1",
        params![grant_id, now],
        |row| row.get(0),
    )
    .optional()
}

/// None when the chain's newest access token has expired or does not read.
fn live_token_scopes(
    conn: &Connection,
    chain_id: &str,
    now: i64,
) -> rusqlite::Result<Option<ScopeSet>> {
    let newest: Option<(String, String)> = conn
        .query_row(
            "SELECT scopes, expires_at FROM oauth_access_tokens WHERE chain_id = ?1 \
             ORDER BY created_at DESC, id DESC LIMIT 1",
            [chain_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((scopes, expires_at)) = newest else {
        return Ok(None);
    };
    let read = Stamp::parsed(&expires_at).zip(scopes_of(&scopes));
    if read.is_none() {
        tracing::warn!(chain = %chain_id, "A chain's newest access token does not read, so its grant's scopes bind its webhooks");
    }
    Ok(read
        .filter(|(expires, _)| expires.ms() > now)
        .map(|(_, scopes)| scopes))
}

fn scopes_of(text: &str) -> Option<ScopeSet> {
    let literals: Vec<String> = serde_json::from_str(text).ok()?;
    Some(literals.iter().map(String::as_str).collect())
}
