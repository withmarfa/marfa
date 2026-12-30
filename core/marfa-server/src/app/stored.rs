use std::collections::HashSet;
use std::future::Future;
use std::sync::Arc;

use rusqlite::{OptionalExtension, Transaction, params};

use super::access::Levers;
use super::clock::Clock;
use super::config::ENFORCEMENT_ROW;
use super::faults::FAIL_SETTINGS_RELOAD;
use super::refusal::{Refusal, Result};
use super::{App, items, provenance};
use crate::db::Write;
use crate::settings::registry::{self, Kind, Reading, Seeds, Setting};
use crate::settings::report_unreadable;

#[derive(Clone, Debug)]
pub struct Change {
    pub key: String,
    pub value: Option<String>,
}

pub fn rows(tx: &Transaction<'_>) -> Result<Vec<(String, String)>> {
    Ok(tx
        .prepare("SELECT key, value FROM settings")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

// The names a row's clear is remembered under: the setting's own, or one for each enforcement
// setting the row holds, and none where it does not read, since what it held is not known.
fn names_in(key: &str, row: Option<&str>) -> Vec<String> {
    let Some(row) = row else {
        return Vec::new();
    };
    if key != ENFORCEMENT_ROW {
        return vec![key.to_string()];
    }
    Levers::from_row(row)
        .iter()
        .flat_map(Levers::names)
        .map(enforcement_name)
        .collect()
}

fn enforcement_name(lever: &str) -> String {
    format!("{ENFORCEMENT_ROW}.{lever}")
}

fn write_row(tx: &Transaction<'_>, key: &str, value: Option<&str>, at: &str) -> Result<()> {
    let held = names_in(key, get(tx, key)?.as_deref());
    match value {
        Some(value) => tx.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2) \
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?,
        None => tx.execute("DELETE FROM settings WHERE key = ?1", [key])?,
    };
    let set = names_in(key, value);
    for name in held.iter().filter(|name| !set.contains(name)) {
        tx.execute(
            "INSERT INTO cleared_settings (name, cleared_at) VALUES (?1, ?2) \
             ON CONFLICT (name) DO UPDATE SET cleared_at = excluded.cleared_at",
            params![name, at],
        )?;
    }
    for name in &set {
        tx.execute("DELETE FROM cleared_settings WHERE name = ?1", [name])?;
    }
    Ok(())
}

fn cleared_since(tx: &Transaction<'_>, exported_at: Option<&str>) -> Result<HashSet<String>> {
    Ok(tx
        .prepare("SELECT name FROM cleared_settings WHERE ?1 IS NULL OR cleared_at >= ?1")?
        .query_map([exported_at], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

/// Writes one of the server's notes. A note can never take a setting's row.
pub fn put(tx: &Transaction<'_>, key: &str, value: &str, at: &str) -> Result<()> {
    if registry::entry(key).is_some() {
        return Err(Refusal::internal("a note took a setting's key"));
    }
    write_row(tx, key, Some(value), at)
}

pub fn get(tx: &Transaction<'_>, key: &str) -> Result<Option<String>> {
    Ok(tx
        .prepare_cached("SELECT value FROM settings WHERE key = ?1")?
        .query_row([key], |row| row.get(0))
        .optional()?)
}

/// Read in this transaction, so a change committed while the write waited is seen.
pub fn setting<T: Kind>(tx: &Transaction<'_>, seeds: &Seeds, setting: Setting<T>) -> Result<T> {
    let row = get(tx, setting.entry.key)?;
    let (value, reading) = setting.resolve(seeds, row.as_deref());
    if reading == Reading::Unreadable {
        report_unreadable(setting.entry.key);
    }
    Ok(value)
}

/// An unreadable row refuses, since a fallback could delete what the stored value keeps.
pub fn deciding<T: Kind>(tx: &Transaction<'_>, seeds: &Seeds, setting: Setting<T>) -> Result<T> {
    if setting.entry.keeps.is_none() {
        return Err(Refusal::internal(&format!(
            "{} decides what is deleted and does not say what it keeps",
            setting.entry.key
        )));
    }
    let row = get(tx, setting.entry.key)?;
    match setting.resolve(seeds, row.as_deref()) {
        (_, Reading::Unreadable) => Err(Refusal::internal(&format!(
            "the stored setting {} does not read, so nothing it decides is deleted",
            setting.entry.key
        ))),
        (value, _) => Ok(value),
    }
}

fn row_of(change: Change) -> Result<(String, Option<String>)> {
    let Some(entry) = registry::entry(&change.key) else {
        return Err(Refusal::validation(format!(
            "{} is not a stored setting",
            change.key
        )));
    };
    let text = change
        .value
        .map(|value| entry.row_text(&value))
        .transpose()
        .map_err(|rule| Refusal::validation(format!("{} {rule}", entry.key)))?;
    Ok((change.key, text.filter(|text| !text.is_empty())))
}

pub type Rows = [(String, Option<String>)];

pub fn write_rows(tx: &Transaction<'_>, rows: &Rows, clock: &Clock) -> Result<()> {
    let at = clock.latest();
    rows.iter()
        .try_for_each(|(key, text)| write_row(tx, key, text.as_deref(), &at))
}

pub struct Staged {
    generation: u64,
    rows: Vec<(String, String)>,
}

/// Takes the table as this transaction holds it, in its place in the order of
/// the commits. Taken inside the write transaction, where writes are serial.
pub fn stage(tx: &Transaction<'_>, app: &App) -> Result<Staged> {
    Ok(Staged {
        generation: app.settings.next_generation(),
        rows: rows(tx)?,
    })
}

impl Staged {
    pub fn publish(self, app: &Arc<App>) {
        app.settings.publish(self.generation, &self.rows);
        app.telemetry.follow(&app.settings);
        super::housekeeping::wake(app);
        app.ask_stores_to_follow();
    }
}

/// Runs as a task of its own so the publish outlives a caller who goes away.
pub async fn committing<T, F>(app: &Arc<App>, write: F) -> Result<T>
where
    T: Send + 'static,
    F: Future<Output = Result<(T, Option<Staged>)>> + Send + 'static,
{
    let app = app.clone();
    tokio::spawn(provenance::carried(async move {
        match write.await {
            Ok((value, staged)) => {
                if let Some(staged) = staged {
                    staged.publish(&app);
                }
                Ok(value)
            }
            Err(refusal) => {
                if refusal.commit_failed {
                    reload(&app).await;
                }
                Err(refusal)
            }
        }
    }))
    .await
    .map_err(|_| Refusal::internal("a settings change did not finish"))?
}

/// The writer orders this reload after any settings write still running.
pub(crate) async fn reload(app: &Arc<App>) -> bool {
    let (numbering, faults) = (app.clone(), app.faults.clone());
    let staged = app
        .db
        .write(Write::own(), move |tx| {
            if faults.fail(FAIL_SETTINGS_RELOAD, None) {
                return Err(crate::db::io_refusal());
            }
            stage(tx, &numbering)
        })
        .await;
    match staged {
        Ok(staged) => {
            staged.publish(app);
            true
        }
        Err(_) => {
            app.blobs.doubt_settings();
            tracing::error!(
                "The settings could not be read again after a commit of unknown outcome"
            );
            false
        }
    }
}

pub async fn change(app: &Arc<App>, write: Write, changes: Vec<Change>) -> Result<()> {
    let changes = changes
        .into_iter()
        .map(row_of)
        .collect::<Result<Vec<_>>>()?;
    let writing = app.clone();
    let doing = app.clone();
    committing(app, async move {
        let staged = doing
            .db
            .write(write, move |tx| {
                write_rows(tx, &changes, &writing.clock)?;
                stage(tx, &writing).map(Some)
            })
            .await?;
        Ok(((), staged))
    })
    .await
}

const NOTES: [&str; 1] = [ENFORCEMENT_ROW];

pub fn report_unknown(rows: &[(String, String)]) {
    let unknown: Vec<&str> = rows
        .iter()
        .map(|(key, _)| key.as_str())
        .filter(|key| registry::entry(key).is_none() && !NOTES.contains(key))
        .collect();
    if !unknown.is_empty() {
        tracing::warn!(
            settings = unknown.join(", "),
            "Stored settings this server does not have are ignored; their rows stay in the database"
        );
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Archived {
    Unknown,
    Value(String),
    Secret,
}

pub fn archived(line: &serde_json::Value) -> Result<(String, Archived)> {
    let key = line
        .get("key")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let refused =
        |why: String| Refusal::validation(format!("The archive carries a setting {why}."));
    let Some(entry) = registry::entry(key) else {
        return Ok((key.to_string(), Archived::Unknown));
    };
    if entry.named_without_value() {
        if line.get("value").is_some() || line.get("secret") != Some(&serde_json::Value::Bool(true))
        {
            return Err(refused(format!("{key} that is a secret, with its value")));
        }
        return Ok((key.to_string(), Archived::Secret));
    }
    if !entry.carried() {
        return Err(refused(format!("this instance does not take: {key}")));
    }
    let value = line
        .get("value")
        .ok_or_else(|| refused(format!("with no value: {key}")))?;
    let text = entry
        .row_text_of_json(value)
        .and_then(|text| entry.row_text(&text))
        .map_err(|rule| refused(format!("{key} whose value {rule}")))?;
    Ok((key.to_string(), Archived::Value(text)))
}

const SET_AGAIN: &str = "set-again";

#[derive(Debug, Default)]
pub struct Restored {
    pub stored: Vec<String>,
    pub skipped: usize,
    // The archived settings the instance has another value of, or none.
    pub kept: Vec<String>,
    pub without_receiver: Vec<&'static str>,
    pub secrets_to_set: Vec<String>,
}

impl Restored {
    pub fn changed(&self) -> bool {
        !self.stored.is_empty() || !self.secrets_to_set.is_empty()
    }
}

struct Plan {
    before: Vec<(String, String)>,
    added: Vec<(String, String)>,
    set_again: Vec<String>,
    secrets_to_set: Vec<String>,
    secrets_cleared: Vec<String>,
}

fn with(rows: &[(String, String)], added: &[(String, String)]) -> Vec<(String, String)> {
    [rows, added].concat()
}

fn names(rows: &[(String, String)]) -> Vec<&str> {
    rows.iter().map(|(key, _)| key.as_str()).collect()
}

// Leaves settings that break a rule only among themselves, so that the write refuses them.
fn leave_out_what_does_not_fit(
    app: &App,
    before: &[(String, String)],
    archived: &[(String, String)],
    added: &mut Vec<(String, String)>,
) {
    loop {
        let taken = names(added);
        let left_out = |key: &&str| names(archived).contains(key) && !taken.contains(key);
        let held = names(before);
        let Some((rule, _)) = super::config::breaches(app, before, &with(before, added), &taken)
            .into_iter()
            .find(|(rule, _)| {
                rule.keys
                    .iter()
                    .any(|key| held.contains(key) || left_out(key))
            })
        else {
            return;
        };
        added.retain(|(key, _)| !rule.keys.contains(&key.as_str()));
    }
}

fn plan(
    tx: &Transaction<'_>,
    app: &App,
    archived: &[(String, String)],
    secrets: &[String],
    exported_at: Option<&str>,
) -> Result<Plan> {
    let before = rows(tx)?;
    let cleared = cleared_since(tx, exported_at)?;
    let held = |key: &str| before.iter().any(|(stored, _)| stored == key);
    let readable = app.settings.candidate(&before);
    let mut set_again = Vec::new();
    let mut secrets_to_set = Vec::new();
    let mut secrets_cleared = Vec::new();
    for key in secrets {
        let Some(entry) = registry::entry(key) else {
            continue;
        };
        if readable.secret_set(entry) {
            continue;
        }
        if cleared.contains(key) {
            secrets_cleared.push(key.clone());
            continue;
        }
        if !held(key) {
            set_again.push(key.clone());
        }
        secrets_to_set.push(key.clone());
    }
    let mut added: Vec<(String, String)> = archived
        .iter()
        .filter(|(key, _)| !held(key) && !cleared.contains(key))
        .cloned()
        .collect();
    if items::any(tx)? {
        let proposed = app.settings.candidate(&with(&before, &added));
        added.retain(|(key, _)| {
            registry::entry(key).is_none_or(|entry| proposed.keeps(entry) >= readable.keeps(entry))
        });
    }
    leave_out_what_does_not_fit(app, &before, archived, &mut added);
    Ok(Plan {
        before,
        added,
        set_again,
        secrets_to_set,
        secrets_cleared,
    })
}

pub fn restoring(
    tx: &Transaction<'_>,
    app: &App,
    archived: &[(String, String)],
    secrets: &[String],
    enforcement: Option<&serde_json::Map<String, serde_json::Value>>,
    exported_at: Option<&str>,
) -> Result<Vec<String>> {
    let plan = plan(tx, app, archived, secrets, exported_at)?;
    let mut names: Vec<String> = plan
        .added
        .into_iter()
        .map(|(key, _)| key)
        .chain(plan.set_again)
        .collect();
    if let Some(levers) = enforcement
        && plan_levers(tx, levers, exported_at)?.0.is_some()
    {
        names.push(ENFORCEMENT_ROW.to_string());
    }
    Ok(names)
}

pub fn restore(
    tx: &Transaction<'_>,
    app: &App,
    archived: &[(String, String)],
    secrets: &[String],
    exported_at: Option<&str>,
    at: &str,
) -> Result<Restored> {
    let Plan {
        before,
        added,
        set_again,
        secrets_to_set,
        secrets_cleared,
    } = plan(tx, app, archived, secrets, exported_at)?;
    for key in &set_again {
        write_row(tx, key, Some(SET_AGAIN), at)?;
    }
    super::config::judge_together(app, &before, &with(&before, &added), &names(&added))?;
    for (key, text) in &added {
        write_row(tx, key, Some(text), at)?;
    }
    let now = app.settings.candidate(&rows(tx)?);
    let without_receiver = [
        registry::HEARTBEAT_ENABLED.entry.key,
        registry::ERROR_REPORTING_ENABLED.entry.key,
    ]
    .into_iter()
    .filter(|switch| {
        added
            .iter()
            .any(|(key, text)| key == switch && text == "true")
            && crate::settings::together::lacks_receiver(&now, switch)
    })
    .collect();
    let kept = archived
        .iter()
        .filter(|(key, text)| registry::entry(key).is_some_and(|entry| !now.has(entry, text)))
        .map(|(key, _)| key.clone())
        .chain(secrets_cleared)
        .collect();
    Ok(Restored {
        skipped: archived.len() - added.len(),
        kept,
        stored: added.into_iter().map(|(key, _)| key).collect(),
        without_receiver,
        secrets_to_set,
    })
}

#[derive(Debug, Default)]
pub struct RestoredLevers {
    pub added: Vec<String>,
    pub skipped: Vec<String>,
    // Those skipped that the instance has another value of, or none.
    pub kept: Vec<String>,
    /// The types and sources of the source allow-list, where the restore stored it.
    pub allowlist: Option<(Vec<String>, Vec<String>)>,
}

/// An unreadable enforcement row must survive a restore intact.
fn plan_levers(
    tx: &Transaction<'_>,
    archived: &serde_json::Map<String, serde_json::Value>,
    exported_at: Option<&str>,
) -> Result<(Option<Levers>, RestoredLevers)> {
    let mut held = match get(tx, ENFORCEMENT_ROW)? {
        None => serde_json::Map::new(),
        Some(text) => match Levers::from_row(&text) {
            Some(levers) => match levers.to_json() {
                serde_json::Value::Object(held) => held,
                _ => return Err(Refusal::internal("stored levers read as no object")),
            },
            None => {
                let skipped: Vec<String> = archived.keys().cloned().collect();
                return Ok((
                    None,
                    RestoredLevers {
                        kept: skipped.clone(),
                        skipped,
                        ..RestoredLevers::default()
                    },
                ));
            }
        },
    };
    let cleared = cleared_since(tx, exported_at)?;
    let mut restored = RestoredLevers::default();
    for (name, setting) in archived {
        if held.contains_key(name) || cleared.contains(&enforcement_name(name)) {
            restored.skipped.push(name.clone());
            if held.get(name) != Some(setting) {
                restored.kept.push(name.clone());
            }
        } else {
            held.insert(name.clone(), setting.clone());
            restored.added.push(name.clone());
        }
    }
    if restored.added.is_empty() {
        return Ok((None, restored));
    }
    let levers = Levers::from_body_at(&serde_json::Value::Object(held), "enforcement")?;
    Ok((Some(levers), restored))
}

pub fn restore_enforcement(
    tx: &Transaction<'_>,
    archived: &serde_json::Map<String, serde_json::Value>,
    exported_at: Option<&str>,
    at: &str,
) -> Result<RestoredLevers> {
    let (levers, mut restored) = plan_levers(tx, archived, exported_at)?;
    if let Some(levers) = levers {
        if restored.added.iter().any(|name| name == "source_allowlist") {
            restored.allowlist = levers.source_allowlist();
        }
        put(tx, ENFORCEMENT_ROW, &levers.to_json().to_string(), at)?;
    }
    Ok(restored)
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::*;
    use crate::app::refusal::Code;
    use crate::settings::registry::{
        ENTRIES, FILE_FETCH_TIMEOUT_SECONDS, RATE_LIMIT_ENABLED, VERSION_MAX_VERSIONS, Value,
    };

    const AT: &str = "2026-01-01T00:00:00.000Z";

    fn table() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&conn).unwrap();
        conn
    }

    #[test]
    fn one_setting_reads_its_row_then_its_seed_then_its_default() {
        let mut conn = table();
        let tx = conn.transaction().unwrap();
        let none = Seeds::new();
        let seeded = Seeds::from([(FILE_FETCH_TIMEOUT_SECONDS.entry.key, Value::Whole(5))]);
        assert_eq!(setting(&tx, &none, FILE_FETCH_TIMEOUT_SECONDS).unwrap(), 60);
        assert_eq!(
            setting(&tx, &seeded, FILE_FETCH_TIMEOUT_SECONDS).unwrap(),
            5
        );
        write_row(&tx, "file_fetch_timeout_seconds", Some("9"), AT).unwrap();
        assert_eq!(
            setting(&tx, &seeded, FILE_FETCH_TIMEOUT_SECONDS).unwrap(),
            9
        );
        write_row(&tx, "file_fetch_timeout_seconds", Some(""), AT).unwrap();
        assert_eq!(
            setting(&tx, &seeded, FILE_FETCH_TIMEOUT_SECONDS).unwrap(),
            5
        );
        assert!(setting(&tx, &seeded, RATE_LIMIT_ENABLED).unwrap());
    }

    #[test]
    fn a_row_that_does_not_read_falls_back_as_the_live_settings_do() {
        let mut conn = table();
        let tx = conn.transaction().unwrap();
        let seeded = Seeds::from([(FILE_FETCH_TIMEOUT_SECONDS.entry.key, Value::Whole(5))]);
        for broken in ["soon", "-1", "0", "3601"] {
            write_row(&tx, "file_fetch_timeout_seconds", Some(broken), AT).unwrap();
            let rows = rows(&tx).unwrap();
            let live = registry::Snapshot::resolve(&seeded, None, &rows, 0);
            assert_eq!(
                live.unreadable(),
                ["file_fetch_timeout_seconds"],
                "{broken}"
            );
            assert_eq!(
                setting(&tx, &seeded, FILE_FETCH_TIMEOUT_SECONDS).unwrap(),
                live.get(FILE_FETCH_TIMEOUT_SECONDS),
                "{broken}"
            );
            assert_eq!(live.get(FILE_FETCH_TIMEOUT_SECONDS), 5);
        }
    }

    #[test]
    fn a_deciding_row_that_does_not_read_refuses_and_an_absent_one_takes_its_seed() {
        let mut conn = table();
        let tx = conn.transaction().unwrap();
        let key = VERSION_MAX_VERSIONS.entry.key;
        let seeded = Seeds::from([(key, Value::Whole(5))]);
        assert_eq!(deciding(&tx, &seeded, VERSION_MAX_VERSIONS).unwrap(), 5);
        write_row(&tx, key, Some(""), AT).unwrap();
        assert_eq!(deciding(&tx, &seeded, VERSION_MAX_VERSIONS).unwrap(), 5);
        for broken in ["soon", "-1", "0", "1000001"] {
            write_row(&tx, key, Some(broken), AT).unwrap();
            let refused = deciding(&tx, &seeded, VERSION_MAX_VERSIONS).unwrap_err();
            assert_eq!(refused.code, Code::InternalError, "{broken}");
        }
        let undeclared = deciding(&tx, &seeded, FILE_FETCH_TIMEOUT_SECONDS).unwrap_err();
        assert_eq!(undeclared.code, Code::InternalError);
    }

    #[test]
    fn an_archived_line_for_a_setting_the_server_lacks_gives_no_text_and_one_kept_by_the_machine_is_refused()
     {
        let line = |key: &str| serde_json::json!({ "key": key, "value": 3_600_000 });
        assert_eq!(
            archived(&line("audit_cleanup_interval_ms")).unwrap(),
            ("audit_cleanup_interval_ms".to_string(), Archived::Unknown)
        );
        assert_eq!(
            archived(&serde_json::json!({ "key": "trash_retention_days", "value": 7 })).unwrap(),
            (
                "trash_retention_days".to_string(),
                Archived::Value("7".to_string())
            )
        );
        for machine in [
            "addresses",
            "sign_in_address",
            "backup_path",
            "object_store_bucket",
            "allow_private_addresses",
        ] {
            assert!(archived(&line(machine)).is_err(), "{machine}");
        }
        let machine_secret =
            serde_json::json!({ "key": "object_store_secret_access_key", "secret": true });
        assert!(archived(&machine_secret).is_err());
        assert_eq!(
            archived(&serde_json::json!({ "key": "heartbeat_url", "secret": true })).unwrap(),
            ("heartbeat_url".to_string(), Archived::Secret)
        );
        assert!(
            archived(&serde_json::json!({ "key": "heartbeat_url", "value": "https://a.example" }))
                .is_err()
        );
        assert!(archived(&serde_json::json!({ "key": "trash_retention_days" })).is_err());
    }

    #[test]
    fn levers_are_planned_only_where_one_is_new_and_the_stored_ones_read_or_were_cleared_before() {
        let mut conn = table();
        let tx = conn.transaction().unwrap();
        let archived = serde_json::json!({ "strict_mode": { "types": ["core.task"] } });
        let archived = archived.as_object().unwrap();

        let (levers, planned) = plan_levers(&tx, archived, None).unwrap();
        assert!(levers.is_some());
        assert_eq!(planned.added, ["strict_mode"]);
        assert!(get(&tx, ENFORCEMENT_ROW).unwrap().is_none());

        restore_enforcement(&tx, archived, None, AT).unwrap();
        let (levers, planned) = plan_levers(&tx, archived, None).unwrap();
        assert!(levers.is_none());
        assert_eq!(planned.skipped, ["strict_mode"]);

        tx.execute("UPDATE settings SET value = 'not levers'", [])
            .unwrap();
        let (levers, planned) = plan_levers(&tx, archived, None).unwrap();
        assert!(levers.is_none());
        assert_eq!(planned.skipped, ["strict_mode"]);

        write_row(&tx, ENFORCEMENT_ROW, None, AT).unwrap();
        let (levers, _) = plan_levers(&tx, archived, Some(AT)).unwrap();
        assert!(levers.is_some());

        restore_enforcement(&tx, archived, None, AT).unwrap();
        write_row(&tx, ENFORCEMENT_ROW, None, AT).unwrap();
        let (levers, planned) = plan_levers(&tx, archived, Some(AT)).unwrap();
        assert!(levers.is_none());
        assert_eq!(planned.skipped, ["strict_mode"]);
        let (levers, _) = plan_levers(&tx, archived, Some("2026-01-01T00:00:00.001Z")).unwrap();
        assert!(levers.is_some());
    }

    #[test]
    fn a_note_cannot_take_a_settings_row() {
        let mut conn = table();
        let tx = conn.transaction().unwrap();
        for entry in ENTRIES {
            assert!(put(&tx, entry.key, "note", AT).is_err(), "{}", entry.key);
        }
        put(&tx, ENFORCEMENT_ROW, "note", AT).unwrap();
        assert_eq!(rows(&tx).unwrap().len(), 1);
    }
}
