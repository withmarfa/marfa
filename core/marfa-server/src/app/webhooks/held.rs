use rusqlite::{Connection, params};

use crate::app::oauth;
use crate::settings::sealed::Sealer;

/// Binds each app's subscription to a chain of its grant, at the grant's scopes within that
/// chain's newest access token while it is live.
#[allow(
    clippy::disallowed_methods,
    reason = "an upgrade runs before the clock starts"
)]
pub(crate) fn fill_held(conn: &Connection, _: &Sealer) -> rusqlite::Result<()> {
    let now = jiff::Timestamp::now().as_millisecond();
    let held: Vec<(String, String)> = conn
        .prepare("SELECT id, grant_id FROM webhooks WHERE grant_id IS NOT NULL")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (id, grant_id) in held {
        let (chain_id, scopes) = oauth::upgrade::hold(conn, &grant_id, now)?;
        conn.execute(
            "UPDATE webhooks SET chain_id = ?2, held_scopes = ?3 WHERE id = ?1",
            params![id, chain_id, scopes.to_text()],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use crate::db::migrate::{MIGRATIONS, upgrade};
    use crate::settings::sealed::Sealer;

    const PAST: &str = "2026-01-01T00:00:00.000Z";
    const FUTURE: &str = "2999-01-01T00:00:00.000Z";

    fn grant(db: &Connection, name: &str, scopes: &str) {
        db.execute_batch(&format!(
            "INSERT INTO oauth_clients (client_id, application_type, redirect_uris, grant_types, \
             response_types, scopes, contacts, created_at) \
             VALUES ('client-{name}', 'native', '[]', '[]', '[]', '', '[]', '{PAST}'); \
             INSERT INTO oauth_consents (client_id, owner_id, grant_id, scopes, created_at, \
             updated_at) VALUES ('client-{name}', 'owner', 'grant-{name}', '{scopes}', '{PAST}', \
             '{PAST}'); \
             INSERT INTO webhooks (id, url, events, type_filter, secret, active, grant_id, \
             starts_after, created_at, updated_at) VALUES ('hook-{name}', 'https://x.test', '[]', \
             NULL, 's', 1, 'grant-{name}', 0, '{PAST}', '{PAST}');"
        ))
        .unwrap();
    }

    struct Token<'t> {
        id: &'t str,
        name: &'t str,
        chain: &'t str,
        scopes: &'t str,
        created_at: &'t str,
        expires_at: &'t str,
    }

    fn access(db: &Connection, token: &Token<'_>) {
        db.execute(
            "INSERT INTO oauth_access_tokens (id, digest, client_id, owner_id, chain_id, \
             authenticated_at, scopes, created_at, expires_at) \
             VALUES (?1, ?1, 'client-' || ?2, 'owner', ?3, ?5, ?4, ?5, ?6)",
            [
                token.id,
                token.name,
                token.chain,
                token.scopes,
                token.created_at,
                token.expires_at,
            ],
        )
        .unwrap();
    }

    fn refresh(
        db: &Connection,
        token: &Token<'_>,
        rotated_at: Option<&str>,
        ended_at: Option<&str>,
    ) {
        db.execute(
            "INSERT INTO oauth_refresh_tokens (id, digest, client_id, owner_id, chain_id, \
             authenticated_at, scopes, created_at, expires_at, rotated_at, ended_at) \
             VALUES (?1, ?1, 'client-' || ?2, 'owner', ?3, ?5, ?4, ?5, ?6, ?7, ?8)",
            rusqlite::params![
                token.id,
                token.name,
                token.chain,
                token.scopes,
                token.created_at,
                token.expires_at,
                rotated_at,
                ended_at,
            ],
        )
        .unwrap();
    }

    fn at(minute: u8) -> String {
        format!("2026-06-01T00:{minute:02}:00.000Z")
    }

    fn held(db: &Connection, name: &str) -> (Option<String>, Option<String>) {
        db.query_row(
            "SELECT chain_id, held_scopes FROM webhooks WHERE id = 'hook-' || ?1",
            [name],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
    }

    #[test]
    fn an_upgrade_binds_each_app_webhook_to_a_chain_of_its_grant_within_its_live_token() {
        let mut db = Connection::open_in_memory().unwrap();
        for migration in MIGRATIONS
            .iter()
            .filter(|migration| migration.version <= 35)
        {
            db.execute_batch(migration.sql).unwrap();
        }
        db.execute(
            "INSERT INTO owner (id, name, username, password, created_at, updated_at) \
             VALUES ('owner', 'Owner', 'owner', 'x', ?1, ?1)",
            [PAST],
        )
        .unwrap();
        let both = r#"["notes:write","books:read"]"#;

        // A refresh narrowed the chain's newest access token to read only.
        grant(&db, "refreshed", both);
        let (one, two) = (at(1), at(2));
        let first = Token {
            id: "a1",
            name: "refreshed",
            chain: "c-refreshed",
            scopes: both,
            created_at: &one,
            expires_at: FUTURE,
        };
        access(&db, &first);
        refresh(&db, &Token { id: "r1", ..first }, Some(&two), None);
        let second = Token {
            id: "a2",
            scopes: r#"["books:read"]"#,
            created_at: &two,
            ..first
        };
        access(&db, &second);
        refresh(&db, &Token { id: "r2", ..second }, None, None);

        grant(&db, "unused", both);

        // The owner narrowed the grant below the token it issued.
        grant(&db, "narrowed", r#"["books:read"]"#);
        let wide = Token {
            id: "a3",
            name: "narrowed",
            chain: "c-narrowed",
            scopes: both,
            created_at: &one,
            expires_at: FUTURE,
        };
        access(&db, &wide);
        refresh(&db, &Token { id: "r3", ..wide }, None, None);

        // The newest chain has ended while an older one can still refresh.
        grant(&db, "ended", both);
        let older = Token {
            id: "a4",
            name: "ended",
            chain: "c-older",
            scopes: r#"["books:read"]"#,
            created_at: &one,
            expires_at: FUTURE,
        };
        access(&db, &older);
        refresh(&db, &Token { id: "r4", ..older }, None, None);
        let newer = Token {
            id: "a5",
            chain: "c-newer",
            scopes: both,
            created_at: &two,
            ..older
        };
        access(&db, &newer);
        refresh(&db, &Token { id: "r5", ..newer }, None, Some(&two));

        // The chain's newest access token has scopes that do not read.
        grant(&db, "unread", both);
        let unread = Token {
            id: "a6",
            name: "unread",
            chain: "c-unread",
            scopes: "notes:write",
            created_at: &one,
            expires_at: FUTURE,
        };
        access(&db, &unread);
        refresh(
            &db,
            &Token {
                id: "r6",
                scopes: both,
                ..unread
            },
            None,
            None,
        );

        // Every token of the chain has expired.
        grant(&db, "expired", both);
        let expired = Token {
            id: "a7",
            name: "expired",
            chain: "c-expired",
            scopes: r#"["books:read"]"#,
            created_at: &one,
            expires_at: PAST,
        };
        access(&db, &expired);

        // The grant's own scopes do not read.
        grant(&db, "garbled", "notes:write");

        upgrade(&mut db, MIGRATIONS, 35, &Sealer::for_tests(), &|_| {}).unwrap();

        let bound = |chain: &str, scopes: &str| (Some(chain.to_string()), Some(scopes.to_string()));
        assert_eq!(held(&db, "refreshed"), bound("c-refreshed", "books:read"));
        assert_eq!(
            held(&db, "unused"),
            (None, Some("notes:write books:read".to_string()))
        );
        assert_eq!(held(&db, "narrowed"), bound("c-narrowed", "books:read"));
        assert_eq!(held(&db, "ended"), bound("c-older", "books:read"));
        assert_eq!(
            held(&db, "unread"),
            bound("c-unread", "notes:write books:read")
        );
        assert_eq!(
            held(&db, "expired"),
            bound("c-expired", "notes:write books:read")
        );
        assert_eq!(held(&db, "garbled"), (None, Some(String::new())));
    }
}
