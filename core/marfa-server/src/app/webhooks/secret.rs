use std::collections::BTreeSet;
use std::sync::{Mutex, PoisonError};

use rusqlite::{Connection, params};

use super::store::Subscription;
use crate::settings::sealed::{Sealer, Secret};

pub struct Sealed {
    pub text: String,
    pub tail: String,
}

// No setting's key holds a colon, and no other sealed value starts with `webhook:`, so a value
// moved to another row or setting does not open.
fn sealed_as(id: &str) -> String {
    format!("webhook:{id}")
}

fn tail(secret: &str) -> String {
    let chars: Vec<char> = secret.chars().collect();
    let last = chars.len().saturating_sub(4);
    chars.get(last..).unwrap_or_default().iter().collect()
}

pub fn seal(sealer: &Sealer, id: &str, secret: &Secret) -> Option<Sealed> {
    Some(Sealed {
        text: sealer.seal(&sealed_as(id), secret)?,
        tail: tail(secret.expose()),
    })
}

static UNOPENED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// `None`, reported once, where the settings key was lost or replaced or the value is damaged.
pub fn open(sealer: &Sealer, subscription: &Subscription) -> Option<Secret> {
    let opened = sealer.open(&sealed_as(&subscription.id), &subscription.sealed_secret);
    if opened.is_none()
        && UNOPENED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(subscription.id.clone())
    {
        tracing::error!(
            webhook = %subscription.id,
            "A webhook's signing secret does not open with the settings key, so it is sent \
             nothing until its secret is replaced"
        );
    }
    opened
}

/// Seals each secret an earlier release stored plain.
pub(crate) fn fill_sealed(conn: &Connection, sealer: &Sealer) -> rusqlite::Result<()> {
    // Each plain value is overwritten as its cell is freed, so none stays in the file's free
    // space; only the rows this fill rewrites pay for it.
    conn.pragma_update(None, "secure_delete", true)?;
    let plain: Vec<(String, String)> = conn
        .prepare("SELECT id, secret FROM webhooks")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (id, secret) in plain {
        let sealed = seal(sealer, &id, &Secret::new(secret)).ok_or_else(|| {
            rusqlite::Error::ToSqlConversionFailure("a webhook's secret could not be sealed".into())
        })?;
        conn.execute(
            "UPDATE webhooks SET secret = ?2, secret_tail = ?3 WHERE id = ?1",
            params![id, sealed.text, sealed.tail],
        )?;
    }
    conn.pragma_update(None, "secure_delete", false)
}
