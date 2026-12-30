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
    let plain: Vec<(String, String)> = conn
        .prepare("SELECT id, secret FROM webhooks")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut sealing =
        conn.prepare("UPDATE webhooks SET secret = ?2, secret_tail = ?3 WHERE id = ?1")?;
    for (id, secret) in plain {
        let sealed = seal(sealer, &id, &Secret::new(secret)).ok_or_else(|| {
            rusqlite::Error::ToSqlConversionFailure("a webhook's secret could not be sealed".into())
        })?;
        sealing.execute(params![id, sealed.text, sealed.tail])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;
    use std::time::Duration;

    use rusqlite::Transaction;

    use super::super::roster::tests::{allowed, answering, signed_with};
    use super::super::send::attempt;
    use super::super::send::tests::STANDING;
    use super::super::started_in;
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

    async fn made_before_sealing(dir: &Path, url: &str) -> Db {
        let options = Options {
            path: DatabasePath::File(dir.join("marfa.db")),
            write_wait: Duration::from_secs(10),
            readers: 1,
            migrations: MIGRATIONS.get(..41).unwrap(),
            reserve: 0,
            upgrade_marks: None,
            upgrade_report: Duration::from_secs(10),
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
            tx.execute(
                "INSERT INTO instance (key, value) VALUES ('cursor_secret', 'the secret')",
                [],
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
        db
    }

    // Leaves replaced and deleted secrets in the free space of half-full pages, as before sealing.
    async fn halved(db: Db) {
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

    fn held_in(dir: &Path, text: &str) -> Vec<&'static str> {
        ["marfa.db", "marfa.db-wal"]
            .into_iter()
            .filter(|name| {
                let held = std::fs::read(dir.join(name)).unwrap_or_default();
                held.windows(text.len()).any(|at| at == text.as_bytes())
            })
            .collect()
    }

    #[tokio::test]
    async fn an_upgrade_seals_each_plain_secret_and_leaves_none_in_the_file() {
        let dir = tempfile::TempDir::new().unwrap();
        halved(made_before_sealing(dir.path(), "http://127.0.0.1:9/hook").await).await;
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
        for n in 0..=HOOKS {
            let held = held_in(dir.path(), &plain(n));
            assert!(held.is_empty(), "{held:?} hold secret {n}");
        }
    }

    #[tokio::test]
    async fn an_upgrade_leaves_no_copy_of_a_kept_secret_in_the_pages_a_shrinking_table_let_go() {
        const KEPT: [usize; 6] = [0, 7, 14, 21, 28, 39];
        let dir = tempfile::TempDir::new().unwrap();
        let db = made_before_sealing(dir.path(), "http://127.0.0.1:9/hook").await;
        for n in (0..HOOKS).filter(|n| !KEPT.contains(n)) {
            db.write(Write::own(), move |tx| {
                Ok(tx.execute(
                    "DELETE FROM webhooks WHERE id = ?1",
                    [format!("hook-{n:02}")],
                )?)
            })
            .await
            .unwrap();
        }
        db.close().await;
        // The witness: a kept secret stands in the file twice, in its row and in a page let go.
        let file = std::fs::read(dir.path().join("marfa.db")).unwrap();
        assert!(KEPT.iter().any(|&n| {
            let text = plain(n);
            file.windows(text.len())
                .filter(|at| *at == text.as_bytes())
                .count()
                > 1
        }));

        let _app = started_in(dir.path()).await;
        for n in 0..HOOKS {
            let held = held_in(dir.path(), &plain(n));
            assert!(held.is_empty(), "{held:?} hold secret {n}");
        }
    }

    #[tokio::test]
    async fn a_delivery_after_an_upgrade_is_signed_with_the_secret_from_before() {
        let dir = tempfile::TempDir::new().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/hook", listener.local_addr().unwrap());
        halved(made_before_sealing(dir.path(), &url).await).await;
        let app = started_in(dir.path()).await;
        allowed(&app).await;
        let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
        tokio::spawn(answering(
            listener,
            vec![],
            Duration::ZERO,
            requests.clone(),
        ));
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
}
