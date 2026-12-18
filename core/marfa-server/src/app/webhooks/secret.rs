use std::collections::BTreeSet;
use std::sync::{Mutex, PoisonError};

use rusqlite::types::{Type, Value};
use rusqlite::{Connection, params_from_iter};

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

pub(crate) fn fill_sealed(conn: &Connection, sealer: &Sealer) -> rusqlite::Result<()> {
    let mut statement = conn.prepare("SELECT * FROM webhooks")?;
    let columns: Vec<String> = statement
        .column_names()
        .into_iter()
        .map(String::from)
        .collect();
    let rows: Vec<Vec<Value>> = statement
        .query_map([], |row| (0..columns.len()).map(|at| row.get(at)).collect())?
        .collect::<rusqlite::Result<_>>()?;
    let at = |name: &str| columns.iter().position(|column| column == name);
    let (Some(id_at), Some(secret_at), Some(tail_at)) = (at("id"), at("secret"), at("secret_tail"))
    else {
        return Err(rusqlite::Error::InvalidColumnName("secret_tail".into()));
    };
    let insert = format!(
        "INSERT INTO webhooks ({}) VALUES ({})",
        columns.join(", "),
        vec!["?"; columns.len()].join(", ")
    );
    // With secure_delete on, deleting every row zeroes each page the table held, and with them
    // the plain text an earlier release left in their free space, which an UPDATE would keep.
    let was: i64 = conn.pragma_query_value(None, "secure_delete", |row| row.get(0))?;
    conn.pragma_update(None, "secure_delete", true)?;
    conn.execute("DELETE FROM webhooks", [])?;
    for mut row in rows {
        let (Some(Value::Text(id)), Some(Value::Text(secret))) =
            (row.get(id_at), row.get(secret_at))
        else {
            return Err(rusqlite::Error::InvalidColumnType(
                secret_at,
                "secret".into(),
                Type::Null,
            ));
        };
        let sealed = seal(sealer, id, &Secret::new(secret.clone())).ok_or_else(|| {
            rusqlite::Error::ToSqlConversionFailure("a webhook's secret could not be sealed".into())
        })?;
        if let Some(cell) = row.get_mut(secret_at) {
            *cell = Value::Text(sealed.text);
        }
        if let Some(cell) = row.get_mut(tail_at) {
            *cell = Value::Text(sealed.tail);
        }
        conn.execute(&insert, params_from_iter(row))?;
    }
    conn.pragma_update(None, "secure_delete", was)
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;
    use std::time::Duration;

    use rusqlite::{Transaction, params};

    use super::super::roster::tests::{allowed, answering, signed_with};
    use super::super::send::attempt;
    use super::super::send::tests::{STANDING, seeded, stored};
    use super::super::store::{self, Status};
    use super::super::{SECRET_UNREAD, started, started_in};
    use super::*;
    use crate::app::faults::Faults;
    use crate::db::migrate::MIGRATIONS;
    use crate::db::{Db, Lock, Options, Write};
    use crate::settings::DatabasePath;

    const AT: &str = "2026-01-01T00:00:00.000Z";

    #[test]
    fn a_sealed_secret_opens_only_for_its_own_webhook() {
        let sealer = Sealer::for_tests();
        let secret = Secret::new("a secret of at least thirty-two characters".into());
        let sealed = seal(&sealer, "a", &secret).unwrap();
        assert_eq!(
            sealer.open(&sealed_as("a"), &sealed.text),
            Some(secret.clone())
        );
        assert_eq!(sealer.open(&sealed_as("b"), &sealed.text), None);
        assert_eq!(sealer.open("a", &sealed.text), None, "as a setting");
        let setting = sealer.seal("a", &secret).unwrap();
        assert_eq!(sealer.open(&sealed_as("a"), &setting), None);
        assert_eq!(sealed.tail, "ters");
    }

    fn receiving() -> (tokio::net::TcpListener, String) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!("http://{}/hook", listener.local_addr().unwrap());
        (tokio::net::TcpListener::from_std(listener).unwrap(), url)
    }

    fn received(listener: tokio::net::TcpListener) -> Arc<std::sync::Mutex<Vec<String>>> {
        let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
        tokio::spawn(answering(
            listener,
            vec![],
            Duration::ZERO,
            requests.clone(),
        ));
        requests
    }

    fn pending(tx: &Transaction<'_>, seq: i64, hook: &str) -> rusqlite::Result<usize> {
        tx.execute(
            "INSERT INTO webhook_deliveries (seq, id, webhook_id, event_id, event_type, type, \
             source, payload, status, due_at, created_at, updated_at) VALUES (?1, 'd' || ?1, ?2, \
             ?1, 'item.created', 'core.note', 'test', '{\"item\":{\"type\":\"core.note\"}}', \
             'pending', ?3, ?3, ?3)",
            params![seq, hook, AT],
        )
    }

    fn plain(n: usize) -> String {
        format!("plain secret {n:02} of the release before sealing")
    }

    // Enough rows, with addresses long enough, that the table spans several pages.
    const HOOKS: usize = 40;

    async fn made_before_sealing(dir: &Path, url: &str) {
        let options = Options {
            path: DatabasePath::File(dir.join("marfa.db")),
            write_wait: Duration::from_secs(10),
            readers: 1,
            migrations: MIGRATIONS.get(..41).unwrap(),
            reserve: 0,
            upgrade_marks: None,
            sealer: Arc::new(Sealer::for_tests()),
        };
        let lock = Lock::take(&options.path).unwrap();
        let db = Db::open(&options, lock, Arc::new(Faults::default())).unwrap();
        let url = format!("{url}?{}", "x".repeat(300));
        db.write(Write::own(), move |tx| {
            tx.execute(
                "INSERT INTO api_keys (id, hash, label, source, permissions, type_permissions, \
                 edge_permissions, extension_permissions, metadata_permissions, \
                 profile_permissions, created_at, expires_at) VALUES ('maker', 'maker', 'maker', \
                 'maker', '[\"webhooks.manage\"]', '{\"*\":\"read\"}', '{}', '{}', '{}', '{}', \
                 ?1, ?2)",
                params![AT, STANDING],
            )?;
            for n in 0..HOOKS {
                tx.execute(
                    "INSERT INTO webhooks (id, url, events, secret, active, key_id, \
                     starts_after, created_at, updated_at) VALUES (?1, ?2, \
                     '[\"item.created\"]', ?3, 1, 'maker', 0, ?4, ?4)",
                    params![format!("hook-{n:02}"), url, plain(n), AT],
                )?;
            }
            pending(tx, 1, "hook-00")?;
            pending(tx, 2, "hook-02")?;
            Ok(())
        })
        .await
        .unwrap();
        // The release before kept what an owner replaced or deleted in the free space of the
        // table's pages, which every other deletion leaves half full.
        db.write(Write::own(), |tx| {
            tx.execute(
                "UPDATE webhooks SET secret = ?1 WHERE id = 'hook-00'",
                [plain(HOOKS)],
            )?;
            for n in (1..HOOKS).step_by(2) {
                tx.execute(
                    "DELETE FROM webhooks WHERE id = ?1",
                    [format!("hook-{n:02}")],
                )?;
            }
            Ok(())
        })
        .await
        .unwrap();
        db.close().await;
    }

    #[tokio::test]
    async fn an_upgrade_seals_each_plain_secret_and_leaves_none_in_the_file() {
        let dir = tempfile::TempDir::new().unwrap();
        made_before_sealing(dir.path(), "http://127.0.0.1:9/hook").await;
        let file = std::fs::read(dir.path().join("marfa.db")).unwrap();
        assert!(
            file.windows(plain(1).len())
                .any(|at| at == plain(1).as_bytes())
        );

        let app = started_in(dir.path()).await;
        let rows: Vec<(String, String, String)> = app
            .db
            .read(|tx| {
                let mut statement = tx.prepare("SELECT id, secret, secret_tail FROM webhooks")?;
                let rows = statement
                    .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                    .collect::<rusqlite::Result<_>>()?;
                Ok(rows)
            })
            .await
            .unwrap();
        assert_eq!(rows.len(), HOOKS / 2);
        for (id, sealed, tail) in &rows {
            let n = if id == "hook-00" {
                HOOKS
            } else {
                id[5..].parse().unwrap()
            };
            assert!(sealed.starts_with("sealed:"), "{id}");
            assert_eq!(tail, &plain(n)[plain(n).len() - 4..]);
        }
        for name in ["marfa.db", "marfa.db-wal"] {
            let held = std::fs::read(dir.path().join(name)).unwrap_or_default();
            for n in 0..=HOOKS {
                let text = plain(n);
                assert!(
                    !held.windows(text.len()).any(|at| at == text.as_bytes()),
                    "{name} holds secret {n}"
                );
            }
        }
    }

    #[tokio::test]
    async fn a_delivery_after_an_upgrade_is_signed_with_the_secret_from_before() {
        let dir = tempfile::TempDir::new().unwrap();
        let (listener, url) = receiving();
        made_before_sealing(dir.path(), &url).await;
        let app = started_in(dir.path()).await;
        allowed(&app).await;
        let requests = received(listener);
        for id in ["d1", "d2"] {
            attempt(app.clone(), id.into(), "key:maker".into(), false)
                .await
                .unwrap();
        }
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 2);
        assert!(signed_with(&requests[0], &plain(HOOKS)));
        assert!(signed_with(&requests[1], &plain(2)));
    }

    #[tokio::test]
    async fn a_secret_that_does_not_open_sends_nothing_until_it_is_replaced() {
        let (_dir, app) = started().await;
        allowed(&app).await;
        let (listener, url) = receiving();
        let requests = received(listener);
        seeded(&app, STANDING, true).await;
        let elsewhere = seal(&Sealer::for_tests(), "hook", &Secret::new("secret".into())).unwrap();
        app.db
            .write(Write::own(), move |tx| {
                tx.execute(
                    "UPDATE webhooks SET url = ?1, secret = ?2 WHERE id = 'hook'",
                    params![url, elsewhere.text],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        attempt(app.clone(), "d1".into(), "key:maker".into(), false)
            .await
            .unwrap();
        let first = stored(&app, "d1").await;
        assert_eq!(first.status, Status::Failed);
        assert_eq!(first.error.as_deref(), Some(SECRET_UNREAD));
        assert_eq!(first.attempt, 0);
        assert!(requests.lock().unwrap().is_empty());

        let replaced = Secret::new("the secret that replaced it".into());
        let sealed = seal(app.settings.sealer(), "hook", &replaced).unwrap();
        app.db
            .write(Write::own(), move |tx| {
                store::replace_secret(tx, "hook", &sealed, AT)
            })
            .await
            .unwrap();
        attempt(app.clone(), "d2".into(), "key:maker".into(), false)
            .await
            .unwrap();
        assert_eq!(stored(&app, "d2").await.status, Status::Succeeded);
        let requests = requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert!(signed_with(&requests[0], replaced.expose()));
    }
}
