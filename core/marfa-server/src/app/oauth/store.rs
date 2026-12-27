//! The OAuth tables' SQL. A caller reads a row and judges it inside the write that acts on it.

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::Value;

use super::client::{GrantType, Registration, ResponseType};
use super::redirect::{AppKind, web_origins};
use super::scope::ScopeSet;
use crate::app::access::printable;
use crate::app::clock::Stamp;
use crate::app::refusal::Result;

fn json_list(text: &str) -> rusqlite::Result<Vec<String>> {
    serde_json::from_str::<Vec<Value>>(text)
        .map(|values| {
            values
                .iter()
                .filter_map(|value| value.as_str().map(str::to_string))
                .collect()
        })
        .map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                0,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })
}

fn unreadable(column: &str, word: &str) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        0,
        rusqlite::types::Type::Text,
        format!("{column} {word:?} is not one this server writes").into(),
    )
}

fn scopes_at(row: &Row<'_>, column: &str) -> rusqlite::Result<ScopeSet> {
    let text: String = row.get(column)?;
    let literals = json_list(&text)?;
    Ok(literals.iter().map(String::as_str).collect())
}

fn list_at(row: &Row<'_>, column: &str) -> rusqlite::Result<Vec<String>> {
    json_list(&row.get::<_, String>(column)?)
}

pub fn scopes_text(scopes: &ScopeSet) -> String {
    Value::from(scopes.literals().to_vec()).to_string()
}

fn list_text(list: &[String]) -> String {
    Value::from(list.to_vec()).to_string()
}

#[derive(Clone, Debug)]
pub struct Client {
    pub id: String,
    pub registration: Registration,
    pub created_at: Stamp,
}

impl Client {
    pub fn name(&self) -> String {
        let named = self
            .registration
            .client_name
            .as_deref()
            .map(printable)
            .unwrap_or_default();
        if named.trim().is_empty() {
            printable(&self.id)
        } else {
            named
        }
    }
}

fn client_of(row: &Row<'_>) -> rusqlite::Result<Client> {
    let grants = list_at(row, "grant_types")?;
    let responses = list_at(row, "response_types")?;
    let kind: String = row.get("application_type")?;
    Ok(Client {
        id: row.get("client_id")?,
        registration: Registration {
            application_type: AppKind::from_word(&kind)
                .ok_or_else(|| unreadable("application_type", &kind))?,
            grant_types: grants
                .iter()
                .filter_map(|word| GrantType::from_word(word))
                .collect(),
            response_types: responses
                .iter()
                .filter_map(|word| ResponseType::from_word(word))
                .collect(),
            redirect_uris: list_at(row, "redirect_uris")?,
            scope: scopes_at(row, "scopes")?,
            client_name: row.get("client_name")?,
            client_uri: row.get("client_uri")?,
            logo_uri: row.get("logo_uri")?,
            tos_uri: row.get("tos_uri")?,
            policy_uri: row.get("policy_uri")?,
            contacts: list_at(row, "contacts")?,
            software_id: row.get("software_id")?,
            software_version: row.get("software_version")?,
        },
        created_at: row.get("created_at")?,
    })
}

pub fn client(tx: &Connection, id: &str) -> Result<Option<Client>> {
    Ok(tx
        .query_row(
            "SELECT * FROM oauth_clients WHERE client_id = ?1",
            [id],
            client_of,
        )
        .optional()?)
}

/// Replaces any copy already there, which keeps its first date and when it was last offered.
pub fn put_client(
    tx: &Connection,
    id: &str,
    registration: &Registration,
    now: Stamp,
) -> Result<()> {
    let words = |list: Vec<&'static str>| Value::from(list).to_string();
    tx.execute(
        "INSERT INTO oauth_clients (client_id, application_type, redirect_uris, grant_types, \
         response_types, scopes, client_name, client_uri, logo_uri, tos_uri, policy_uri, \
         contacts, software_id, software_version, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15) \
         ON CONFLICT (client_id) DO UPDATE SET \
         application_type = excluded.application_type, \
         redirect_uris = excluded.redirect_uris, grant_types = excluded.grant_types, \
         response_types = excluded.response_types, scopes = excluded.scopes, \
         client_name = excluded.client_name, client_uri = excluded.client_uri, \
         logo_uri = excluded.logo_uri, tos_uri = excluded.tos_uri, \
         policy_uri = excluded.policy_uri, contacts = excluded.contacts, \
         software_id = excluded.software_id, software_version = excluded.software_version",
        params![
            id,
            registration.application_type.word(),
            list_text(&registration.redirect_uris),
            words(
                registration
                    .grant_types
                    .iter()
                    .map(|grant| grant.word())
                    .collect()
            ),
            words(
                registration
                    .response_types
                    .iter()
                    .map(|kind| kind.word())
                    .collect()
            ),
            scopes_text(&registration.scope),
            registration.client_name,
            registration.client_uri,
            registration.logo_uri,
            registration.tos_uri,
            registration.policy_uri,
            list_text(&registration.contacts),
            registration.software_id,
            registration.software_version,
            now,
        ],
    )?;
    keep_unoffered_within_bound(tx, id)
}

pub const MOST_UNOFFERED_CLIENTS: i64 = 1_000;

/// Removes the oldest unoffered clients past the bound; `kept`, just stored, is never one.
fn keep_unoffered_within_bound(tx: &Connection, kept: &str) -> Result<()> {
    tx.execute(
        "DELETE FROM oauth_clients WHERE rowid IN ( \
         SELECT c.rowid FROM oauth_clients AS c WHERE c.offered_at IS NULL \
         AND NOT EXISTS (SELECT 1 FROM oauth_consents AS x WHERE x.client_id = c.client_id) \
         AND NOT EXISTS (SELECT 1 FROM oauth_access_tokens AS x WHERE x.client_id = c.client_id) \
         AND NOT EXISTS (SELECT 1 FROM oauth_refresh_tokens AS x WHERE x.client_id = c.client_id) \
         ORDER BY c.client_id = ?1 DESC, c.created_at DESC, c.rowid DESC \
         LIMIT -1 OFFSET ?2)",
        params![kept, MOST_UNOFFERED_CLIENTS],
    )?;
    Ok(())
}

pub fn set_client_scopes(tx: &Connection, id: &str, scopes: &ScopeSet) -> Result<()> {
    tx.execute(
        "UPDATE oauth_clients SET scopes = ?2 WHERE client_id = ?1",
        params![id, scopes_text(scopes)],
    )?;
    Ok(())
}

pub fn note_offered(tx: &Connection, id: &str, now: Stamp) -> Result<()> {
    tx.execute(
        "UPDATE oauth_clients SET offered_at = ?2 WHERE client_id = ?1",
        params![id, now],
    )?;
    Ok(())
}

pub fn document_fresh_until(tx: &Connection, id: &str) -> Result<Option<Stamp>> {
    Ok(tx
        .query_row(
            "SELECT fresh_until FROM oauth_client_documents WHERE client_id = ?1",
            [id],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn document_fetched_at(tx: &Connection, id: &str) -> Result<Option<Stamp>> {
    Ok(tx
        .query_row(
            "SELECT fetched_at FROM oauth_client_documents WHERE client_id = ?1",
            [id],
            |row| row.get(0),
        )
        .optional()?)
}

pub fn note_document(tx: &Connection, id: &str, now: Stamp, fresh_until: Stamp) -> Result<()> {
    tx.execute(
        "INSERT INTO oauth_client_documents (client_id, fetched_at, fresh_until) \
         VALUES (?1, ?2, ?3) ON CONFLICT (client_id) DO UPDATE SET \
         fetched_at = excluded.fetched_at, fresh_until = excluded.fresh_until",
        params![id, now, fresh_until],
    )?;
    Ok(())
}

#[derive(Clone, Debug)]
pub struct Consent {
    pub client_id: String,
    pub owner_id: String,
    pub grant_id: String,
    pub scopes: ScopeSet,
    pub created_at: Stamp,
    pub updated_at: Stamp,
    pub last_used_at: Option<Stamp>,
    pub withdrawn_at: Option<Stamp>,
    pub login_after: Option<Stamp>,
}

impl Consent {
    pub fn stands(&self) -> bool {
        self.withdrawn_at.is_none()
    }
}

fn consent_of(row: &Row<'_>) -> rusqlite::Result<Consent> {
    Ok(Consent {
        client_id: row.get("client_id")?,
        owner_id: row.get("owner_id")?,
        grant_id: row.get("grant_id")?,
        scopes: scopes_at(row, "scopes")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
        last_used_at: row.get("last_used_at")?,
        withdrawn_at: row.get("withdrawn_at")?,
        login_after: row.get("login_after")?,
    })
}

/// Has the app's next authorization ask for a browser session begun at or after `at`, unless it
/// already asks for one begun after `signed_in`, the refused token's sign-in.
pub fn ask_login_after(
    tx: &Connection,
    client_id: &str,
    owner_id: &str,
    signed_in: Option<Stamp>,
    at: Stamp,
) -> Result<()> {
    let asked = login_after(tx, client_id, owner_id)?;
    if asked.is_some_and(|after| signed_in.is_none_or(|signed_in| after.ms() > signed_in.ms())) {
        return Ok(());
    }
    tx.execute(
        "UPDATE oauth_consents SET login_after = ?3 \
         WHERE client_id = ?1 AND owner_id = ?2 AND withdrawn_at IS NULL",
        params![client_id, owner_id, at],
    )?;
    Ok(())
}

pub fn login_after(tx: &Connection, client_id: &str, owner_id: &str) -> Result<Option<Stamp>> {
    Ok(consent(tx, client_id, owner_id)?.and_then(|consent| consent.login_after))
}

pub fn consent(tx: &Connection, client_id: &str, owner_id: &str) -> Result<Option<Consent>> {
    Ok(tx
        .query_row(
            "SELECT * FROM oauth_consents WHERE client_id = ?1 AND owner_id = ?2",
            [client_id, owner_id],
            consent_of,
        )
        .optional()?)
}

pub fn standing_consent_of_client(tx: &Connection, client_id: &str) -> Result<Option<Consent>> {
    Ok(tx
        .query_row(
            "SELECT * FROM oauth_consents WHERE client_id = ?1 AND withdrawn_at IS NULL",
            [client_id],
            consent_of,
        )
        .optional()?)
}

pub fn consent_by_grant(tx: &Connection, grant_id: &str) -> Result<Option<Consent>> {
    Ok(tx
        .query_row(
            "SELECT * FROM oauth_consents WHERE grant_id = ?1",
            [grant_id],
            consent_of,
        )
        .optional()?)
}

pub fn clients_naming_type(tx: &Connection, type_id: &str) -> Result<Vec<String>> {
    let mut statement = tx.prepare(
        "SELECT * FROM oauth_consents WHERE withdrawn_at IS NULL ORDER BY created_at, client_id",
    )?;
    let consents = statement.query_map([], consent_of)?;
    let mut clients: Vec<String> = Vec::new();
    for consent in consents {
        let consent = consent?;
        let named = consent.scopes.literals().iter().any(|scope| {
            scope
                .rsplit_once(':')
                .is_some_and(|(name, _)| name == type_id)
        });
        if named && !clients.contains(&consent.client_id) {
            clients.push(consent.client_id);
        }
    }
    Ok(clients)
}

pub fn standing_grant(tx: &Connection, grant_id: &str, owner_id: &str) -> Result<Option<Consent>> {
    Ok(tx
        .query_row(
            "SELECT * FROM oauth_consents \
             WHERE grant_id = ?1 AND owner_id = ?2 AND withdrawn_at IS NULL",
            [grant_id, owner_id],
            consent_of,
        )
        .optional()?)
}

pub fn standing_consents(tx: &Connection, owner_id: &str) -> Result<Vec<Consent>> {
    let mut query = tx.prepare(
        "SELECT * FROM oauth_consents WHERE owner_id = ?1 AND withdrawn_at IS NULL \
         ORDER BY updated_at, grant_id",
    )?;
    Ok(query
        .query_map([owner_id], consent_of)?
        .collect::<rusqlite::Result<_>>()?)
}

pub fn standing_grant_ids(tx: &Connection) -> Result<Vec<String>> {
    Ok(tx
        .prepare(
            "SELECT grant_id FROM oauth_consents WHERE withdrawn_at IS NULL ORDER BY grant_id",
        )?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

pub fn held_scopes(tx: &Connection, client_id: &str, owner_id: &str) -> Result<ScopeSet> {
    Ok(consent(tx, client_id, owner_id)?
        .filter(Consent::stands)
        .map(|consent| consent.scopes)
        .unwrap_or_default())
}

pub fn insert_consent(tx: &Connection, consent: &Consent) -> Result<()> {
    tx.execute(
        "INSERT INTO oauth_consents (client_id, owner_id, grant_id, scopes, created_at, \
         updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
        params![
            consent.client_id,
            consent.owner_id,
            consent.grant_id,
            scopes_text(&consent.scopes),
            consent.created_at,
        ],
    )?;
    Ok(())
}

pub fn renew_consent(
    tx: &Connection,
    client_id: &str,
    owner_id: &str,
    scopes: &ScopeSet,
    now: Stamp,
) -> Result<()> {
    tx.execute(
        "UPDATE oauth_consents SET scopes = ?3, updated_at = ?4, withdrawn_at = NULL, \
         last_used_at = CASE WHEN withdrawn_at IS NULL THEN last_used_at END \
         WHERE client_id = ?1 AND owner_id = ?2",
        params![client_id, owner_id, scopes_text(scopes), now],
    )?;
    Ok(())
}

/// The approval date stays, so the inactivity boundary does too.
pub fn narrow_consent(
    tx: &Connection,
    client_id: &str,
    owner_id: &str,
    scopes: &ScopeSet,
) -> Result<()> {
    tx.execute(
        "UPDATE oauth_consents SET scopes = ?3 WHERE client_id = ?1 AND owner_id = ?2",
        params![client_id, owner_id, scopes_text(scopes)],
    )?;
    Ok(())
}

fn destinations_of(client: &Client) -> impl Iterator<Item = (&str, Option<String>)> {
    let kind = client.registration.application_type;
    client.registration.redirect_uris.iter().map(move |uri| {
        (
            uri.as_str(),
            web_origins(kind, std::slice::from_ref(uri)).pop(),
        )
    })
}

pub fn approve_destinations(tx: &Connection, client: &Client, owner_id: &str) -> Result<()> {
    tx.execute(
        "DELETE FROM oauth_consent_destinations WHERE client_id = ?1 AND owner_id = ?2",
        [&client.id, owner_id],
    )?;
    for (uri, page_origin) in destinations_of(client) {
        tx.execute(
            "INSERT INTO oauth_consent_destinations \
             (client_id, owner_id, redirect_uri, page_origin) VALUES (?1, ?2, ?3, ?4)",
            params![client.id, owner_id, uri, page_origin],
        )?;
    }
    Ok(())
}

pub fn approves_new_destination(tx: &Connection, client: &Client, owner_id: &str) -> Result<bool> {
    let mut approved = tx.prepare(
        "SELECT EXISTS (SELECT 1 FROM oauth_consent_destinations \
         WHERE client_id = ?1 AND owner_id = ?2 AND redirect_uri = ?3 AND page_origin IS ?4)",
    )?;
    for (uri, page_origin) in destinations_of(client) {
        let found: bool = approved
            .query_row(params![client.id, owner_id, uri, page_origin], |row| {
                row.get(0)
            })?;
        if !found {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn approved_destinations(
    tx: &Connection,
    client_id: &str,
    owner_id: &str,
) -> Result<Vec<String>> {
    let mut query = tx.prepare(
        "SELECT redirect_uri FROM oauth_consent_destinations \
         WHERE client_id = ?1 AND owner_id = ?2",
    )?;
    let rows = query.query_map([client_id, owner_id], |row| row.get(0))?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

pub fn narrow_destinations(
    tx: &Connection,
    client_id: &str,
    registration: &Registration,
) -> Result<()> {
    tx.execute(
        "DELETE FROM oauth_consent_destinations WHERE client_id = ?1 \
         AND redirect_uri NOT IN (SELECT value FROM json_each(?2))",
        params![
            client_id,
            Value::from(registration.redirect_uris.clone()).to_string()
        ],
    )?;
    if registration.application_type == AppKind::Native {
        tx.execute(
            "UPDATE oauth_consent_destinations SET page_origin = NULL WHERE client_id = ?1",
            [client_id],
        )?;
    }
    Ok(())
}

pub fn origin_approved(tx: &Connection, origin: &str) -> Result<bool> {
    Ok(tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM oauth_consent_destinations AS destination \
         JOIN oauth_consents AS consent USING (client_id, owner_id) \
         WHERE destination.page_origin = ?1 AND consent.withdrawn_at IS NULL)",
        [origin],
        |row| row.get(0),
    )?)
}

pub fn withdraw_consent(
    tx: &Connection,
    client_id: &str,
    owner_id: &str,
    now: Stamp,
) -> Result<()> {
    tx.execute(
        "UPDATE oauth_consents SET withdrawn_at = ?3, updated_at = ?3, login_after = NULL \
         WHERE client_id = ?1 AND owner_id = ?2",
        params![client_id, owner_id, now],
    )?;
    tx.execute(
        "DELETE FROM oauth_consent_destinations WHERE client_id = ?1 AND owner_id = ?2",
        [client_id, owner_id],
    )?;
    Ok(())
}

pub fn remove_consent(tx: &Connection, client_id: &str, owner_id: &str) -> Result<()> {
    tx.execute(
        "DELETE FROM oauth_consents WHERE client_id = ?1 AND owner_id = ?2",
        [client_id, owner_id],
    )?;
    Ok(())
}

pub fn note_consent_used(
    tx: &Connection,
    client_id: &str,
    owner_id: &str,
    now: Stamp,
) -> Result<()> {
    tx.execute(
        "UPDATE oauth_consents SET last_used_at = ?3 \
         WHERE client_id = ?1 AND owner_id = ?2 AND withdrawn_at IS NULL",
        params![client_id, owner_id, now],
    )?;
    Ok(())
}

#[derive(Clone, Debug)]
pub struct Code {
    pub digest: String,
    pub client_id: String,
    pub owner_id: String,
    pub session_id: String,
    pub authenticated_at: Stamp,
    pub grant_id: String,
    pub redirect_uri: String,
    pub scopes: ScopeSet,
    pub challenge: String,
    pub resources: Vec<String>,
    pub expires_at: Stamp,
    pub spent_at: Option<Stamp>,
    pub chain_id: Option<String>,
}

pub fn insert_code(tx: &Connection, code: &Code) -> Result<()> {
    tx.execute(
        "INSERT INTO oauth_codes (digest, client_id, owner_id, session_id, authenticated_at, \
         grant_id, redirect_uri, scopes, challenge, resources, expires_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            code.digest,
            code.client_id,
            code.owner_id,
            code.session_id,
            code.authenticated_at,
            code.grant_id,
            code.redirect_uri,
            scopes_text(&code.scopes),
            code.challenge,
            list_text(&code.resources),
            code.expires_at,
        ],
    )?;
    Ok(())
}

pub fn code(tx: &Connection, digest: &str) -> Result<Option<Code>> {
    Ok(tx
        .query_row(
            "SELECT * FROM oauth_codes WHERE digest = ?1",
            [digest],
            |row| {
                Ok(Code {
                    digest: row.get("digest")?,
                    client_id: row.get("client_id")?,
                    owner_id: row.get("owner_id")?,
                    session_id: row.get("session_id")?,
                    authenticated_at: row.get("authenticated_at")?,
                    grant_id: row.get("grant_id")?,
                    redirect_uri: row.get("redirect_uri")?,
                    scopes: scopes_at(row, "scopes")?,
                    challenge: row.get("challenge")?,
                    resources: list_at(row, "resources")?,
                    expires_at: row.get("expires_at")?,
                    spent_at: row.get("spent_at")?,
                    chain_id: row.get("chain_id")?,
                })
            },
        )
        .optional()?)
}

pub fn spend_code(tx: &Connection, digest: &str, now: Stamp) -> Result<()> {
    tx.execute(
        "UPDATE oauth_codes SET spent_at = ?2 WHERE digest = ?1",
        params![digest, now],
    )?;
    Ok(())
}

pub fn name_code_chain(tx: &Connection, digest: &str, chain_id: Option<&str>) -> Result<()> {
    tx.execute(
        "UPDATE oauth_codes SET chain_id = ?2 WHERE digest = ?1",
        params![digest, chain_id],
    )?;
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DeviceStatus {
    Pending,
    Approved,
    Denied,
    Spent,
}

impl DeviceStatus {
    const fn word(self) -> &'static str {
        match self {
            DeviceStatus::Pending => "pending",
            DeviceStatus::Approved => "approved",
            DeviceStatus::Denied => "denied",
            DeviceStatus::Spent => "spent",
        }
    }

    fn from_word(word: &str) -> Option<DeviceStatus> {
        [
            DeviceStatus::Pending,
            DeviceStatus::Approved,
            DeviceStatus::Denied,
            DeviceStatus::Spent,
        ]
        .into_iter()
        .find(|status| status.word() == word)
    }
}

#[derive(Clone, Debug)]
pub struct DeviceCode {
    pub digest: String,
    pub user_code_digest: String,
    pub client_id: String,
    pub scopes: ScopeSet,
    pub destinations: String,
    pub status: DeviceStatus,
    pub owner_id: Option<String>,
    pub authenticated_at: Option<Stamp>,
    pub signed_in_after: Option<Stamp>,
    pub interval_seconds: i64,
    pub last_polled_at: Option<Stamp>,
    pub expires_at: Stamp,
    pub checked_by: Option<String>,
}

fn device_code_of(row: &Row<'_>) -> rusqlite::Result<DeviceCode> {
    Ok(DeviceCode {
        digest: row.get("device_code")?,
        user_code_digest: row.get("user_code")?,
        client_id: row.get("client_id")?,
        scopes: scopes_at(row, "scopes")?,
        destinations: row.get("destinations")?,
        status: {
            let word: String = row.get("status")?;
            DeviceStatus::from_word(&word).ok_or_else(|| unreadable("status", &word))?
        },
        owner_id: row.get("owner_id")?,
        authenticated_at: row.get("authenticated_at")?,
        signed_in_after: row.get("signed_in_after")?,
        interval_seconds: row.get("interval_seconds")?,
        last_polled_at: row.get("last_polled_at")?,
        expires_at: row.get("expires_at")?,
        checked_by: row.get("checked_by")?,
    })
}

pub fn insert_device_code(tx: &Connection, code: &DeviceCode) -> Result<()> {
    tx.execute(
        "INSERT INTO oauth_device_codes (device_code, user_code, client_id, scopes, \
         destinations, status, signed_in_after, interval_seconds, expires_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        params![
            code.digest,
            code.user_code_digest,
            code.client_id,
            scopes_text(&code.scopes),
            code.destinations,
            code.status.word(),
            code.signed_in_after,
            code.interval_seconds,
            code.expires_at,
        ],
    )?;
    tx.execute(
        "DELETE FROM oauth_device_codes WHERE device_code IN ( \
         SELECT device_code FROM oauth_device_codes WHERE owner_id IS NULL \
         ORDER BY device_code = ?1 DESC, expires_at DESC, device_code DESC \
         LIMIT -1 OFFSET ?2)",
        params![code.digest, MOST_UNENTERED_DEVICE_CODES],
    )?;
    Ok(())
}

pub const MOST_UNENTERED_DEVICE_CODES: i64 = 1_000;

pub fn note_device_code_checked(
    tx: &Connection,
    digest: &str,
    owner_id: &str,
    session_id: &str,
) -> Result<()> {
    tx.execute(
        "UPDATE oauth_device_codes SET owner_id = ?2, checked_by = ?3 WHERE device_code = ?1",
        params![digest, owner_id, session_id],
    )?;
    Ok(())
}

pub fn carry_device_checks(tx: &Connection, from: &str, to: &str) -> Result<()> {
    tx.execute(
        "UPDATE oauth_device_codes SET checked_by = ?2 WHERE checked_by = ?1",
        params![from, to],
    )?;
    Ok(())
}

pub fn device_code(tx: &Connection, digest: &str) -> Result<Option<DeviceCode>> {
    Ok(tx
        .query_row(
            "SELECT * FROM oauth_device_codes WHERE device_code = ?1",
            [digest],
            device_code_of,
        )
        .optional()?)
}

pub fn device_code_by_user_code(tx: &Connection, digest: &str) -> Result<Option<DeviceCode>> {
    Ok(tx
        .query_row(
            "SELECT * FROM oauth_device_codes WHERE user_code = ?1",
            [digest],
            device_code_of,
        )
        .optional()?)
}

pub fn decide_device_code(
    tx: &Connection,
    digest: &str,
    status: DeviceStatus,
    owner_id: &str,
    authenticated_at: Stamp,
    scopes: &ScopeSet,
) -> Result<()> {
    tx.execute(
        "UPDATE oauth_device_codes SET status = ?2, owner_id = ?3, authenticated_at = ?4, \
         scopes = ?5, last_polled_at = NULL WHERE device_code = ?1",
        params![
            digest,
            status.word(),
            owner_id,
            authenticated_at,
            scopes_text(scopes)
        ],
    )?;
    Ok(())
}

pub fn note_device_poll(tx: &Connection, digest: &str, now: Stamp) -> Result<()> {
    tx.execute(
        "UPDATE oauth_device_codes SET last_polled_at = ?2 WHERE device_code = ?1",
        params![digest, now],
    )?;
    Ok(())
}

pub fn remove_device_code(tx: &Connection, digest: &str) -> Result<()> {
    tx.execute(
        "DELETE FROM oauth_device_codes WHERE device_code = ?1",
        [digest],
    )?;
    Ok(())
}

pub fn spend_device_code(tx: &Connection, digest: &str) -> Result<()> {
    tx.execute(
        "UPDATE oauth_device_codes SET status = 'spent' WHERE device_code = ?1",
        [digest],
    )?;
    Ok(())
}

#[derive(Clone, Debug)]
pub struct AccessToken {
    pub id: String,
    pub digest: String,
    pub client_id: String,
    pub owner_id: String,
    pub chain_id: String,
    pub authenticated_at: Stamp,
    pub scopes: ScopeSet,
    pub audience: Option<String>,
    pub created_at: Stamp,
    pub expires_at: Stamp,
}

pub fn insert_access_token(tx: &Connection, token: &AccessToken) -> Result<()> {
    tx.execute(
        "INSERT INTO oauth_access_tokens (id, digest, client_id, owner_id, chain_id, \
         authenticated_at, scopes, audience, created_at, expires_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            token.id,
            token.digest,
            token.client_id,
            token.owner_id,
            token.chain_id,
            token.authenticated_at,
            scopes_text(&token.scopes),
            token.audience,
            token.created_at,
            token.expires_at,
        ],
    )?;
    Ok(())
}

fn access_token_of(row: &Row<'_>) -> rusqlite::Result<AccessToken> {
    Ok(AccessToken {
        id: row.get("id")?,
        digest: row.get("digest")?,
        client_id: row.get("client_id")?,
        owner_id: row.get("owner_id")?,
        chain_id: row.get("chain_id")?,
        authenticated_at: row.get("authenticated_at")?,
        scopes: scopes_at(row, "scopes")?,
        audience: row.get("audience")?,
        created_at: row.get("created_at")?,
        expires_at: row.get("expires_at")?,
    })
}

pub fn access_token_by_digest(tx: &Connection, digest: &str) -> Result<Option<AccessToken>> {
    Ok(tx
        .query_row(
            "SELECT * FROM oauth_access_tokens WHERE digest = ?1",
            [digest],
            access_token_of,
        )
        .optional()?)
}

pub fn access_token_by_id(tx: &Connection, id: &str) -> Result<Option<AccessToken>> {
    Ok(tx
        .query_row(
            "SELECT * FROM oauth_access_tokens WHERE id = ?1",
            [id],
            access_token_of,
        )
        .optional()?)
}

pub fn delete_access_token(tx: &Connection, id: &str) -> Result<()> {
    tx.execute("DELETE FROM oauth_access_tokens WHERE id = ?1", [id])?;
    Ok(())
}

#[derive(Clone, Debug)]
pub struct RefreshToken {
    pub id: String,
    pub digest: String,
    pub client_id: String,
    pub owner_id: String,
    pub chain_id: String,
    pub authenticated_at: Stamp,
    pub scopes: ScopeSet,
    pub audience: Option<String>,
    pub created_at: Stamp,
    pub expires_at: Stamp,
    pub rotated_at: Option<Stamp>,
    pub ended_at: Option<Stamp>,
}

pub fn insert_refresh_token(tx: &Connection, token: &RefreshToken) -> Result<()> {
    tx.execute(
        "INSERT INTO oauth_refresh_tokens (id, digest, client_id, owner_id, chain_id, \
         authenticated_at, scopes, audience, created_at, expires_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            token.id,
            token.digest,
            token.client_id,
            token.owner_id,
            token.chain_id,
            token.authenticated_at,
            scopes_text(&token.scopes),
            token.audience,
            token.created_at,
            token.expires_at,
        ],
    )?;
    Ok(())
}

fn refresh_token_of(row: &Row<'_>) -> rusqlite::Result<RefreshToken> {
    Ok(RefreshToken {
        id: row.get("id")?,
        digest: row.get("digest")?,
        client_id: row.get("client_id")?,
        owner_id: row.get("owner_id")?,
        chain_id: row.get("chain_id")?,
        authenticated_at: row.get("authenticated_at")?,
        scopes: scopes_at(row, "scopes")?,
        audience: row.get("audience")?,
        created_at: row.get("created_at")?,
        expires_at: row.get("expires_at")?,
        rotated_at: row.get("rotated_at")?,
        ended_at: row.get("ended_at")?,
    })
}

pub fn refresh_token_by_digest(tx: &Connection, digest: &str) -> Result<Option<RefreshToken>> {
    Ok(tx
        .query_row(
            "SELECT * FROM oauth_refresh_tokens WHERE digest = ?1",
            [digest],
            refresh_token_of,
        )
        .optional()?)
}

pub fn newest_access_token_of_chain(
    tx: &Connection,
    chain_id: &str,
) -> Result<Option<AccessToken>> {
    Ok(tx
        .query_row(
            "SELECT * FROM oauth_access_tokens WHERE chain_id = ?1 \
             ORDER BY created_at DESC, id DESC LIMIT 1",
            [chain_id],
            access_token_of,
        )
        .optional()?)
}

pub fn unspent_refresh_token_of_chain(
    tx: &Connection,
    chain_id: &str,
) -> Result<Option<RefreshToken>> {
    Ok(tx
        .query_row(
            "SELECT * FROM oauth_refresh_tokens \
             WHERE chain_id = ?1 AND ended_at IS NULL AND rotated_at IS NULL \
             ORDER BY created_at DESC, id DESC LIMIT 1",
            [chain_id],
            refresh_token_of,
        )
        .optional()?)
}

pub fn rotate_refresh_token(tx: &Connection, id: &str, now: Stamp) -> Result<()> {
    tx.execute(
        "UPDATE oauth_refresh_tokens SET rotated_at = ?2 WHERE id = ?1",
        params![id, now],
    )?;
    Ok(())
}

pub fn end_chain(tx: &Connection, chain_id: &str, now: Stamp) -> Result<()> {
    tx.execute(
        "DELETE FROM oauth_access_tokens WHERE chain_id = ?1",
        [chain_id],
    )?;
    tx.execute(
        "UPDATE oauth_refresh_tokens SET ended_at = ?2 \
         WHERE chain_id = ?1 AND ended_at IS NULL",
        params![chain_id, now],
    )?;
    Ok(())
}

/// A chain can appear once for each of its tokens.
pub fn usable_tokens(
    tx: &Connection,
    client_id: &str,
    owner_id: &str,
) -> Result<Vec<(String, ScopeSet)>> {
    let mut query = tx.prepare(
        "SELECT chain_id, scopes FROM oauth_access_tokens \
         WHERE client_id = ?1 AND owner_id = ?2 \
         UNION ALL SELECT chain_id, scopes FROM oauth_refresh_tokens \
         WHERE client_id = ?1 AND owner_id = ?2 AND ended_at IS NULL AND rotated_at IS NULL",
    )?;
    Ok(query
        .query_map([client_id, owner_id], |row| {
            Ok((row.get("chain_id")?, scopes_at(row, "scopes")?))
        })?
        .collect::<rusqlite::Result<_>>()?)
}

pub fn end_outstanding_codes(tx: &Connection, client_id: &str, owner_id: &str) -> Result<()> {
    tx.execute(
        "DELETE FROM oauth_codes WHERE client_id = ?1 AND owner_id = ?2",
        [client_id, owner_id],
    )?;
    tx.execute(
        "UPDATE oauth_device_codes SET status = 'spent' \
         WHERE client_id = ?1 AND owner_id = ?2 AND status = 'approved'",
        [client_id, owner_id],
    )?;
    Ok(())
}

pub fn end_grant_credentials(
    tx: &Connection,
    client_id: &str,
    owner_id: &str,
    now: Stamp,
) -> Result<()> {
    tx.execute(
        "DELETE FROM oauth_access_tokens WHERE client_id = ?1 AND owner_id = ?2",
        [client_id, owner_id],
    )?;
    tx.execute(
        "UPDATE oauth_refresh_tokens SET ended_at = ?3 \
         WHERE client_id = ?1 AND owner_id = ?2 AND ended_at IS NULL",
        params![client_id, owner_id, now],
    )?;
    tx.execute(
        "DELETE FROM oauth_device_codes WHERE client_id = ?1 AND status = 'pending'",
        [client_id],
    )?;
    end_outstanding_codes(tx, client_id, owner_id)
}

pub fn end_every_sign_in(tx: &Connection, now: Stamp) -> Result<()> {
    tx.execute("DELETE FROM oauth_access_tokens", [])?;
    tx.execute(
        "UPDATE oauth_refresh_tokens SET ended_at = ?1 WHERE ended_at IS NULL",
        [now],
    )?;
    tx.execute("DELETE FROM oauth_codes", [])?;
    tx.execute("DELETE FROM oauth_device_codes", [])?;
    Ok(())
}
