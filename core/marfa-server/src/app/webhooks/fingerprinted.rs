use rusqlite::{Connection, params};

use crate::app::events::fingerprint;
use crate::app::instance;
use crate::app::refusal::Refusal;
use crate::settings::sealed::Sealer;

fn failed(refusal: Refusal) -> rusqlite::Error {
    rusqlite::Error::ToSqlConversionFailure(refusal.to_string().into())
}

/// Sets the fingerprint of each delivery that can still be sent: one pending, or one failed that
/// a redelivery puts back.
pub(crate) fn fill_fingerprints(conn: &Connection, _: &Sealer) -> rusqlite::Result<()> {
    let owed: Vec<(i64, i64)> = conn
        .prepare(
            "SELECT seq, event_id FROM webhook_deliveries \
             WHERE status IN ('pending', 'failed') AND event_fingerprint IS NULL",
        )?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    if owed.is_empty() {
        return Ok(());
    }
    let secret = instance::secret(conn).map_err(failed)?;
    let mut setting =
        conn.prepare("UPDATE webhook_deliveries SET event_fingerprint = ?2 WHERE seq = ?1")?;
    for (seq, event_id) in owed {
        let logged = fingerprint::at(conn, &secret, event_id).map_err(failed)?;
        let made =
            match logged {
                Some(made) => made,
                None => {
                    let (event_type, type_id, source, payload, created_at): (
                    String,
                    String,
                    String,
                    String,
                    String,
                ) = conn.query_row(
                    "SELECT event_type, type, source, payload, created_at FROM webhook_deliveries \
                     WHERE seq = ?1",
                    [seq],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
                )?;
                    fingerprint::retired(
                        &secret,
                        event_id,
                        &event_type,
                        &type_id,
                        &source,
                        &payload,
                        &created_at,
                    )
                    .map_err(failed)?
                }
            };
        setting.execute(params![seq, made])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::*;
    use crate::app::query::Secret;
    use crate::db::migrate::{MIGRATIONS, upgrade};

    const AT: &str = "2026-01-01T00:00:00.000Z";
    const PAYLOAD: &str = r#"{"item":{"type":"core.note"}}"#;

    fn delivery(db: &Connection, seq: i64, event_id: i64, status: &str, payload: Option<&str>) {
        db.execute(
            "INSERT INTO webhook_deliveries (seq, id, webhook_id, event_id, event_type, type, \
             source, payload, status, due_at, created_at, updated_at) VALUES (?1, 'd' || ?1, \
             'hook', ?2, 'item.created', 'core.note', 'test', ?3, ?4, ?5, ?5, ?5)",
            params![seq, event_id, payload, status, AT],
        )
        .unwrap();
    }

    fn held(db: &Connection, seq: i64) -> Option<String> {
        db.query_row(
            "SELECT event_fingerprint FROM webhook_deliveries WHERE seq = ?1",
            [seq],
            |row| row.get(0),
        )
        .unwrap()
    }

    #[test]
    fn the_upgrade_gives_each_delivery_that_can_be_sent_its_events_fingerprint() {
        let mut db = Connection::open_in_memory().unwrap();
        for migration in MIGRATIONS.iter().filter(|migration| migration.version < 44) {
            db.execute_batch(migration.sql).unwrap();
        }
        db.execute_batch(&format!(
            "INSERT INTO instance (key, value) VALUES ('cursor_secret', 'the secret'); \
             INSERT INTO api_keys (id, hash, label, source, permissions, type_permissions, \
             edge_permissions, extension_permissions, metadata_permissions, profile_permissions, \
             created_at) VALUES ('k', 'k', 'k', 'k', '[]', '{{}}', '{{}}', '{{}}', '{{}}', '{{}}', \
             '{AT}'); \
             INSERT INTO webhooks (id, url, events, secret, secret_tail, active, key_id, \
             starts_after, created_at, updated_at) VALUES ('hook', 'https://x.test', '[]', 's', \
             's', 1, 'k', 0, '{AT}', '{AT}'); \
             INSERT INTO event_log (id, event_type, item_id, type, source, at, payload, fanout) \
             VALUES (2, 'item.created', 'i', 'core.note', 'test', '{AT}', '{PAYLOAD}', 1);"
        ))
        .unwrap();
        delivery(&db, 1, 1, "failed", Some(PAYLOAD));
        delivery(&db, 2, 2, "pending", Some(PAYLOAD));
        delivery(&db, 3, 3, "succeeded", None);
        upgrade(&mut db, MIGRATIONS, 43, &Sealer::for_tests()).unwrap();
        let secret = Secret(b"the secret".to_vec());
        assert_eq!(
            held(&db, 2),
            fingerprint::at(&db, &secret, 2).unwrap(),
            "the log holds its event"
        );
        assert_eq!(
            held(&db, 1),
            Some(
                fingerprint::retired(&secret, 1, "item.created", "core.note", "test", PAYLOAD, AT)
                    .unwrap()
            ),
            "retention took its event"
        );
        assert_eq!(held(&db, 3), None, "it is never sent again");
    }
}
