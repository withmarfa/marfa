//! What the owner should look at: one list over the instance's own state, where a check that
//! cannot answer is itself an entry, so an empty list always means every check found nothing.

pub mod faults;
mod memory;
mod wording;

use std::collections::HashSet;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};

use rusqlite::{Transaction, params};

use super::access::Caller;
use super::backups::{BackupHealth, StoreFault};
use super::blobs::disk::{Disk, PENDING};
use super::blobs::folder::Folder;
use super::connectors::{self, Reason};
use super::events::Event;
use super::faults::{FAIL_ATTENTION, HOLD_ATTENTION};
use super::housekeeping::{Report, Run};
use super::refusal::{Code, Refusal, Result};
use super::unit::Unit;
use super::{App, blobs, folders, health, housekeeping, keys, restore_running, webhooks};
use crate::app::clock::{Stamp, Standing};
use crate::app::connector_settings::UnreadableSecret;
use crate::app::inbound::HeldSecret;
use crate::settings::registry::{
    BACKUP_INTERVAL_SECONDS, BACKUP_PATH, OBJECT_STORE_ACCESS_KEY_ID, OBJECT_STORE_BUCKET,
    OBJECT_STORE_ENDPOINT, OBJECT_STORE_SECRET_ACCESS_KEY, words_for,
};
use crate::telemetry::{Finished, Kind, RequestSpan};
use faults::Entry;
use memory::{Key, Mark, Memory};
use wording::{capitalized, plain};

const CHECK_WAIT: Duration = Duration::from_secs(3);
const SOON_MS: i64 = 7 * housekeeping::DAY_MS;

pub const HEALTH: &str = "health";
pub const HOUSEKEEPING: &str = "housekeeping";
pub const CONNECTORS: &str = "connectors";
pub const FOLDERS: &str = "folders";
pub const KEYS: &str = "keys";
pub const WEBHOOKS: &str = "webhooks";

pub const CHECKS: [(&str, &str); 6] = [
    (HEALTH, "Health"),
    (HOUSEKEEPING, "Housekeeping"),
    (CONNECTORS, "Connectors"),
    (FOLDERS, "Folders"),
    (KEYS, "API keys"),
    (WEBHOOKS, "Webhooks"),
];

pub const RAISED: &str = "attention.raised";

const FAULT: &str = "fault";
const WRITE_ACTION: &str = "attention.check";

const FOUND_BY: [(&str, &[&str]); 6] = [
    (HEALTH, &["health", "backup", "setting", "file"]),
    (HOUSEKEEPING, &["job"]),
    (CONNECTORS, &["connector"]),
    (FOLDERS, &["folder"]),
    (KEYS, &["key"]),
    (WEBHOOKS, &["webhook"]),
];

#[derive(Clone)]
struct Concern {
    kind: &'static str,
    reference: String,
    title: String,
    description: String,
    settings: Vec<&'static str>,
    failed_run: bool,
}

impl Concern {
    fn new(
        kind: &'static str,
        reference: impl Into<String>,
        title: impl Into<String>,
        description: impl Into<String>,
    ) -> Concern {
        Concern {
            kind,
            reference: reference.into(),
            title: title.into(),
            description: description.into(),
            settings: Vec::new(),
            failed_run: false,
        }
    }

    fn changing(mut self, settings: impl IntoIterator<Item = &'static str>) -> Concern {
        self.settings.extend(settings);
        self
    }

    fn to_json(&self) -> Value {
        let mut concern = json!({
            "kind": self.kind,
            "reference": self.reference,
            "title": self.title,
            "description": self.description,
        });
        if !self.settings.is_empty() {
            concern["settings"] = json!(self.settings);
        }
        concern
    }

    /// The entry without its title or description, which can name a path or an error.
    fn to_event(&self) -> Value {
        let description = match self.kind {
            "health" => "A part of the server is degraded or down.",
            "job" => "A housekeeping job failed its last run.",
            "connector" => {
                "A connector failed its last run, reports problems, has gone quiet or hasn't started."
            }
            "folder" => "A folder's sync needs a look.",
            "key" => "An API key expires within seven days.",
            "webhook" => "Every recorded attempt to deliver to a webhook has failed for a day.",
            "backup" => "The backups need a look.",
            "clock" => "The server's clock disagrees with the time it last trusted.",
            "setting" => "A secret must be set again.",
            "file" => "Stored files are damaged or can't be read.",
            FAULT => faults::DESCRIPTION,
            _ => "A check of what needs attention could not answer.",
        };
        json!({
            "kind": self.kind,
            "reference": self.reference,
            "description": description,
        })
    }
}

fn words(text: &str) -> String {
    text.replace('_', " ")
}

fn plural(count: i64, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

const OBJECT_STORE_SETTINGS: [&str; 4] = [
    OBJECT_STORE_BUCKET.entry.key,
    OBJECT_STORE_ENDPOINT.entry.key,
    OBJECT_STORE_ACCESS_KEY_ID.entry.key,
    // Last, because changing the bucket or the endpoint removes a stored secret.
    OBJECT_STORE_SECRET_ACCESS_KEY.entry.key,
];

fn backing(health: &BackupHealth) -> Vec<Concern> {
    let backups = &health.report;
    let text = |field: &str| backups[field].as_str().filter(|text| !text.is_empty());
    let concern = |reference: &str, title: &str, description: String| {
        Concern::new("backup", reference, title, description)
    };
    let place = match text("destination") {
        Some("folder") => "backup folder",
        _ => "object store",
    };
    let mut found = Vec::new();
    if text("reason") == Some("no_backup_destination") {
        found.push(
            concern(
                "no_backup_destination",
                "No backups are kept",
                "Marfa has nowhere to keep backups, so a lost or damaged disk would take \
                 everything with it. Choose a folder on another disk, or connect an object store."
                    .to_string(),
            )
            .changing([BACKUP_PATH.entry.key])
            .changing(OBJECT_STORE_SETTINGS),
        );
    }
    // Told whatever else the destination is doing, so a refused store does not hide it.
    if health.turned_off {
        found.push(
            concern(
                "turned_off",
                "Scheduled backups are turned off",
                "Marfa takes a backup only when you ask for one. Choose how often to take them, \
                 or take one now."
                    .to_string(),
            )
            .changing([BACKUP_INTERVAL_SECONDS.entry.key]),
        );
    }
    // What a run said of the store before is not told of the one being opened.
    let mut folded = health.run_in_store && text("reason") == Some("destination_opening");
    if let (Some(error), Some(fault)) = (text("store_error"), health.fault) {
        let title = match fault {
            StoreFault::FolderGone => "The backup folder is not there".to_string(),
            StoreFault::FolderHeld => {
                "The backup folder is open in another Marfa server".to_string()
            }
            StoreFault::FolderWaits => {
                "The backup folder waits for earlier work to end".to_string()
            }
            StoreFault::FolderSilent => "The backup folder is not answering".to_string(),
            StoreFault::FolderAsking => {
                "macOS may be asking about access to the backup folder".to_string()
            }
            StoreFault::FolderRefused => {
                "macOS does not let Marfa use the backup folder".to_string()
            }
            StoreFault::Refused => format!("Files are waiting for their copy in the {place}"),
            StoreFault::Unmarked => {
                "The object store is not the one the server keeps copies in".to_string()
            }
            StoreFault::Unusable => "The backup destination cannot be used".to_string(),
        };
        let waiting = backups["copies_waiting"].as_u64().unwrap_or(0);
        let (error, settings) = plain(error);
        let settings = match fault {
            StoreFault::Unmarked => OBJECT_STORE_SETTINGS.to_vec(),
            _ => settings,
        };
        let error = error.trim_end_matches('.');
        let mut description = match waiting {
            0 => format!("{error}."),
            1 => format!("{error}. 1 file waits for its second copy."),
            count => format!("{error}. {count} files wait for their second copy."),
        };
        folded = health.run_in_store && backups["failures"].as_i64().unwrap_or(0) > 0;
        if folded {
            description.push_str(" The last backup run failed too.");
        }
        found.push(concern("store", &title, description).changing(settings));
    }
    if !folded && backups["failures"].as_i64().unwrap_or(0) > 0 && !backups["destination"].is_null()
    {
        let (error, settings) = plain(text("last_error").unwrap_or("The run did not complete."));
        found.push(
            concern(
                "run",
                "The last backup run failed or lost files",
                format!(
                    "{} Take another backup once this is put right.",
                    sentence(error)
                ),
            )
            .changing(settings),
        );
    }
    let damaged = backups["damaged_parts"].as_u64().unwrap_or(0);
    if damaged > 0 {
        let parts = match damaged {
            1 => format!(
                "1 part in the {place} does not hold the bytes its name gives or cannot be read"
            ),
            count => format!(
                "{count} parts in the {place} do not hold the bytes their names give or cannot \
                 be read"
            ),
        };
        found.push(concern(
            "parts_damaged",
            "Parts of backups are damaged",
            format!(
                "{parts}. A backup that needs one can't be restored. Take a backup now to store again \
                 each damaged part it needs. A part that only older backups need stays damaged \
                 until those backups are gone."
            ),
        ));
    }
    let archived_files = backups["archived_files"].as_u64().unwrap_or(0);
    if archived_files > 0 {
        let files = match archived_files {
            1 => "1 file's copy in the object store is".to_string(),
            count => format!("{count} files' copies in the object store are"),
        };
        found.push(concern(
            "files_archived",
            "Files are archived in the object store",
            format!(
                "{files} in an archived storage class, which no read answers until it is \
                 restored there. Nothing was struck or deleted. A restore that needs one is \
                 refused until it is restored in the object store; the next check of the copies \
                 counts it intact again."
            ),
        ));
    }
    let archived_backups: Vec<&str> = backups["archived_backups"]
        .as_array()
        .map(|names| names.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if !archived_backups.is_empty() {
        found.push(concern(
            "manifests_archived",
            "Backups are archived in the object store",
            format!(
                "The {place} keeps the manifest of {} in an archived storage class, so it cannot \
                 be read: {}. No backup part is deleted while a manifest is unread. Restore the \
                 manifest in the {place}, or delete the backup, for the next run to clean up \
                 parts again.",
                plural(archived_backups.len() as i64, "backup", "backups"),
                archived_backups.join(", "),
            ),
        ));
    }
    let waiting = backups["last_backup_files_waiting"].as_u64().unwrap_or(0);
    if waiting > 0 && backups["status"] != "failing" {
        let files = match waiting {
            1 => "1 file it names waits".to_string(),
            count => format!("{count} files it names wait"),
        };
        found.push(concern(
            "incomplete",
            "The newest backup is not complete yet",
            format!(
                "{files} for a copy in the {place}. A restore needs those files unless the \
                 restoring instance holds them or the backup lists them as lost. Marfa keeps \
                 copying them. If this stays, check that the {place} has room and answers."
            ),
        ));
    }
    found
}

fn unwell(name: &str, status: &str, reason: &str) -> Concern {
    let (reason, settings) = match reason {
        "" => (
            format!("The {} check reports {status}", words(name)),
            vec![],
        ),
        reason => plain(reason),
    };
    let advice = match (name, status) {
        ("disk", _) if reason.contains("can never be met") => "",
        ("disk", _) if !settings.is_empty() => {
            " Free some space on the server's disk, or lower the reserve."
        }
        ("disk", _) if reason.contains("bytes free") => " Free some space on the server's disk.",
        ("blob_storage", "down") => {
            " Check that the disk that holds the server's files is connected, and that no other \
             Marfa server uses it."
        }
        ("blob_storage", _) if reason.contains("network file system") => "",
        _ if reason.eq_ignore_ascii_case(restore_running::HEALTH) => {
            " This ends when the restore does."
        }
        _ => " If this stays, restart the server. Its log has the detail.",
    };
    Concern::new(
        "health",
        name,
        format!("{} is {status}", capitalized(&words(name))),
        sentence(reason) + advice,
    )
    .changing(settings)
}

async fn healthy(app: &Arc<App>) -> Result<Vec<Concern>> {
    let report = health::check(app).await;
    let mut found: Vec<Concern> = report
        .failing()
        .into_iter()
        .map(|(name, status, reason)| unwell(name, status, &reason))
        .collect();
    found.extend(backing(report.backups()));
    if let Some(folder) = app.blobs.folder() {
        let looked = folder.run(|folder| {
            let mut found = locking(&folder.disk());
            found.extend(claim_kept(folder));
            Ok(found)
        });
        if let Ok(Ok(looked)) = tokio::time::timeout(health::PROBE_WAIT, looked).await {
            found.extend(looked);
        }
    }
    found.extend(secrets_to_set(&app.settings.live()));
    found.extend(connector_secrets_to_set(app).await);
    found.extend(connector_sign_ins_to_redo(app).await);
    found.extend(webhook_secrets_to_set(app).await);
    found.extend(damaged_files(app).await);
    Ok(found)
}

// A failed read lists none, so it never hides the other concerns.
async fn damaged_files(app: &Arc<App>) -> Option<Concern> {
    let found = app.db.read(|tx| {
        Ok((
            blobs::kept_damaged(tx, PROBLEMS_NAMED)?,
            blobs::unreadable_files(tx, PROBLEMS_NAMED)?,
        ))
    });
    match found.await {
        Ok((kept, unread)) => damaged(&kept, &unread),
        Err(refused) => {
            tracing::warn!(error = %refused, "The record of damaged and unreadable files was not read");
            None
        }
    }
}

fn counted(files: u64) -> String {
    plural(i64::try_from(files).unwrap_or(i64::MAX), "file", "files")
}

fn named_with_more(named: &[String], files: u64) -> String {
    let more = files.saturating_sub(named.len() as u64);
    let mut listed = named.join("; ");
    if more > 0 {
        listed.push_str(&format!("; and {more} more"));
    }
    listed
}

fn damaged(kept: &blobs::Damaged, unread: &blobs::Unreadable) -> Option<Concern> {
    let title = match (kept.files, unread.files) {
        (0, 0) => return None,
        (1, 0) => "A file is damaged".to_string(),
        (_, 0) => format!("{} are damaged", counted(kept.files)),
        (0, 1) => "A file can't be read".to_string(),
        (0, _) => format!("{} can't be read", counted(unread.files)),
        (altered, unread) => format!(
            "{} damaged, and {unread} can't be read",
            plural(
                i64::try_from(altered).unwrap_or(i64::MAX),
                "file is",
                "files are"
            )
        ),
    };
    let mut said = Vec::new();
    if kept.files > 0 {
        said.push(altered_said(kept));
    }
    if unread.files > 0 {
        said.push(unread_said(unread));
    }
    Some(Concern::new("file", "damaged", title, said.join(" ")))
}

fn altered_said(kept: &blobs::Damaged) -> String {
    let mut named: Vec<String> = Vec::new();
    for file in kept.named.chunk_by(|a, b| a.hash == b.hash) {
        let places: Vec<String> = file
            .iter()
            .map(|kept| {
                let place = match &kept.place {
                    blobs::KeptPlace::File(path) => path.display().to_string(),
                    blobs::KeptPlace::Object { bucket, key } => {
                        format!("object {key} in bucket {bucket}")
                    }
                };
                format!(
                    "{place}, in store {}, holds {} bytes",
                    kept.store_id, kept.found
                )
            })
            .collect();
        if let Some(first) = file.first() {
            named.push(format!(
                "file {}, of {} bytes: {}",
                first.hash.as_str(),
                first.size,
                places.join(", and ")
            ));
        }
    }
    format!(
        "The server found the bytes of {} altered and has no good copy of its own, so it kept \
         the altered bytes where they were instead of deleting them: {}. A store named here may \
         since have been detached or stopped answering. To give a file a good copy, upload it \
         again. If a file isn't needed, delete every item that names it. Its kept bytes are \
         removed after those items leave the trash, once nothing else names the file.",
        counted(kept.files),
        named_with_more(&named, kept.files)
    )
}

fn unread_said(unread: &blobs::Unreadable) -> String {
    let named: Vec<String> = unread
        .named
        .iter()
        .map(|(hash, stores)| format!("file {}, in store {}", hash.as_str(), stores.join(" and ")))
        .collect();
    let mut said = format!(
        "The server couldn't read {} when it last checked: {}. The disk may be failing, or the \
         server may not be allowed to read there. Check the disk or the object store that holds \
         each file. The server tries each file again in a later check.",
        counted(unread.files),
        named_with_more(&named, unread.files)
    );
    if unread.in_blob_folder {
        said.push_str(
            " To replace a file in the blob folder, restore it from a backup or upload it again.",
        );
    }
    if unread.in_second_copies {
        said.push_str(
            " If a second copy in the backup folder or the object store stays unreadable, remove \
             it there, and the server makes a new one from a copy that reads.",
        );
    }
    said
}

// A failed read lists none, so it never hides the other concerns.
async fn webhook_secrets_to_set(app: &Arc<App>) -> Vec<Concern> {
    let sealer = app.settings.shared_sealer();
    let unread = match app
        .db
        .read(move |tx| webhooks::secrets_unread(tx, &sealer))
        .await
    {
        Ok(unread) => unread,
        Err(refused) => {
            tracing::warn!(error = %refused, "The webhooks' signing secrets were not read");
            return Vec::new();
        }
    };
    unread.iter().map(|id| webhook_secret_to_set(id)).collect()
}

fn webhook_secret_to_set(id: &str) -> Concern {
    Concern::new(
        "setting",
        format!("webhooks/{id}/secret"),
        format!("Replace the signing secret of webhook {id}"),
        format!(
            "This server can't read the signing secret of webhook {id}: the database was restored \
             or moved without the settings key beside it, or that key was lost or replaced. Until \
             the secret is replaced, each delivery to the webhook fails without being sent. Only \
             the key or app that registered the webhook can replace it, and replacing it sends \
             those deliveries again as far as the webhook's backlog allows. If that key or app \
             can't, delete the webhook and register it again."
        ),
    )
}

/// A failed read lists none, so it never hides the other concerns.
async fn connector_secrets_to_set(app: &Arc<App>) -> Vec<Concern> {
    let unreadable = match crate::app::connector_settings::unreadable(app).await {
        Ok(unreadable) => unreadable,
        Err(refused) => {
            tracing::warn!(error = %refused, "The plugin connectors' settings were not read");
            Vec::new()
        }
    };
    let signing = match crate::app::inbound::held_secrets(app).await {
        Ok(signing) => signing,
        Err(refused) => {
            tracing::warn!(error = %refused, "The connectors' signing secrets were not read");
            Vec::new()
        }
    };
    let same = |secret: &UnreadableSecret, held: &HeldSecret| {
        held.plugin == secret.plugin && held.setting == secret.name
    };
    let mut found: Vec<Concern> = signing
        .iter()
        .map(|held| {
            let label = unreadable
                .iter()
                .find(|secret| same(secret, held))
                .map_or_else(|| words(&held.setting), |secret| secret.label.clone());
            signing_secret_to_set(held, &label)
        })
        .collect();
    found.extend(
        unreadable
            .iter()
            .filter(|secret| !signing.iter().any(|held| same(secret, held)))
            .map(connector_secret_to_set),
    );
    found
}

fn connector_secret_to_set(secret: &UnreadableSecret) -> Concern {
    let UnreadableSecret {
        plugin,
        name,
        label,
    } = secret;
    Concern::new(
        "setting",
        format!("{plugin}/{name}"),
        format!("Set “{label}” of {plugin} again"),
        format!(
            "“{label}” is a secret setting of the connector of plugin {plugin}, and this server \
             can't read the value stored for it: this Marfa was restored from a backup or an \
             archive, which never holds a secret, or the settings key beside the database was \
             lost or replaced. Set it again in the connector's settings. Until then, the \
             connector reads it as unset."
        ),
    )
}

fn signing_secret_to_set(held: &HeldSecret, label: &str) -> Concern {
    let (plugin, name, source) = (&held.plugin, &held.setting, &held.source);
    let count = plural(held.held, "delivery is", "deliveries are");
    Concern::new(
        "setting",
        format!("{plugin}/{name}"),
        format!("Set “{label}” of {plugin} again"),
        format!(
            "This server can't read “{label}”, the secret the connector of plugin {plugin} \
             (source {source}) checks inbound signatures with. A restore from a backup or an \
             archive, or a lost or replaced settings key, causes this. Until it reads again, the \
             server holds each delivery from the connector; {count} held now. If you have the \
             same secret, set it again to check the held deliveries. If you don't, clear it \
             first so the held deliveries are offered unchecked, then set the new secret. A new \
             secret rejects every held delivery signed with the old one."
        ),
    )
}

/// A failed read lists none, so it never hides the other concerns.
async fn connector_sign_ins_to_redo(app: &Arc<App>) -> Vec<Concern> {
    let refused = match crate::app::connector_sign_in::refused(app).await {
        Ok(refused) => refused,
        Err(refused) => {
            tracing::warn!(error = %refused, "The plugin connectors' sign-ins were not read");
            return Vec::new();
        }
    };
    refused
        .iter()
        .map(|(plugin, reason)| sign_in_to_redo(plugin, reason))
        .collect()
}

fn sign_in_to_redo(plugin: &str, reason: &str) -> Concern {
    Concern::new(
        "setting",
        format!("{plugin}/connector/sign-in"),
        format!("Sign in again for {plugin}"),
        format!(
            "The provider refused the sign-in of the connector of plugin {plugin} ({}), so the \
             connector can't get new data. Sign in again from the connector's settings. Until \
             then, the server doesn't ask the provider again.",
            words(reason)
        ),
    )
}

fn secrets_to_set(settings: &crate::settings::Snapshot) -> Vec<Concern> {
    settings
        .secrets_to_set()
        .into_iter()
        .map(secret_to_set)
        .collect()
}

fn secret_to_set(key: &'static str) -> Concern {
    let name = words_for(key);
    Concern::new(
        "setting",
        key,
        format!("Set {name} again"),
        format!(
            "This server can't read the secret stored for {name}: this Marfa was restored from a \
             backup or an archive, which never holds a secret, or the settings key beside the \
             database was lost or replaced. Set it again. Until then, the server can't use it."
        ),
    )
    .changing([key])
}

/// What keeps the backup folder's files area from being this server's alone. It blocks.
fn locking(files: &Disk) -> Vec<Concern> {
    let folder = files.root().display().to_string();
    let backup = |reference: &str, title: &str, description: String| {
        Concern::new("backup", reference, title, description)
    };
    let mut found: Vec<Concern> = unlocked(files).into_iter().collect();
    // A folder that is not there is the backup store's own entry.
    if files.reachable()
        && let Some(unwritable) = files.unwritable()
    {
        let (title, advice) = if unwritable.waits {
            (
                "The backup folder waits for earlier work to end",
                "The server copies to it again when that work ends.",
            )
        } else {
            (
                "The backup folder is not this server's alone",
                "Stop any other Marfa server that uses the backup folder, then restart this one.",
            )
        };
        found.push(backup(
            "folder_lock_lost",
            title,
            format!(
                "The server stopped copying files to {folder}: {}. {advice}",
                unwritable.why
            ),
        ));
    }
    if let Some(fs) = files.shared() {
        found.push(shared(&folder, &fs.to_string()));
    }
    if let Some(note) = files.lock_note() {
        found.push(backup(
            "folder_lock_restored",
            "A file the server keeps in the backup folder was put back",
            format!(
                "Something other than this server changed {folder}: {note}. Check that no other \
                 program or server changes the backup folder."
            ),
        ));
    }
    found
}

fn shared(folder: &str, fs: &str) -> Concern {
    Concern::new(
        "backup",
        "folder_shared",
        "The backup folder is on a network file system",
        format!(
            "{folder} is on a network file system ({fs}), whose locks may not keep out a Marfa \
             server on another machine. A copy of this instance started there could remove the \
             files this one is still copying. Keep the backup folder on a disk of this machine, \
             or make sure only one server uses it."
        ),
    )
    .changing([BACKUP_PATH.entry.key])
}

/// An adopt's claim the server kept in a files area that takes no locks. It blocks.
fn claim_kept(folder: &Folder) -> Option<Concern> {
    folder.kept_claim().map(|id| {
        Concern::new(
            "backup",
            "folder_claim_kept",
            "The backup folder keeps an adopt's claim",
            format!(
                "{} holds the claim of an adopt for the store {id}, which the record does not \
                 name. The server did not remove it: the folder is not locked, so the claim may \
                 be another Marfa server's. Stop any other server that uses the backup folder, \
                 then remove {}.",
                folder.files().root().display(),
                folder.files().root().join(PENDING).display()
            ),
        )
    })
}

fn unlocked(files: &Disk) -> Option<Concern> {
    files.unlocked().map(|why| {
        Concern::new(
            "backup",
            "folder_unlocked",
            "The backup folder is not locked",
            format!(
                "The server could not lock {} against another Marfa server: {why}. A copy of this \
                 instance started on the same backup folder could remove the files this one is \
                 still copying there. Keep the backup folder on a file system that supports file \
                 locks.",
                files.root().display()
            ),
        )
        .changing([BACKUP_PATH.entry.key])
    })
}

fn span(ms: i64) -> String {
    const HOUR_MS: i64 = housekeeping::HOUR_MS;
    match ms {
        ms if ms >= 2 * housekeeping::DAY_MS => format!("{} days", ms / housekeeping::DAY_MS),
        ms if ms >= 2 * HOUR_MS => format!("{} hours", ms / HOUR_MS),
        ms => plural((ms / 60_000).max(1), "minute", "minutes"),
    }
}

fn clocked(standing: Standing) -> Option<Concern> {
    match standing {
        Standing::Agrees => None,
        Standing::Ahead {
            trusted,
            wall,
            ends,
        } => Some(Concern::new(
            "clock",
            "clock_ahead",
            "Clean-up is held because the clock is ahead",
            format!(
                "The server's clock reads {wall}, {} later than the last time the server trusted, \
                 {trusted}. Jobs that delete old records do nothing until {ends}, once the clock \
                 has run a day without jumping. If the clock is right, confirm it to let them run \
                 now. If it is wrong, set it right.",
                span(wall.ms() - trusted.ms())
            ),
        )),
        Standing::Behind { trusted, wall } => Some(Concern::new(
            "clock",
            "clock_behind",
            "The server's clock is behind",
            format!(
                "The server's clock reads {wall}, {} earlier than the last time the server \
                 trusted, {trusted}. The server stamps records by its clock, so records written \
                 now can carry earlier times than records written before. If the clock is right, \
                 confirm it. If it is wrong, set it right.",
                span(trusted.ms() - wall.ms())
            ),
        )),
    }
}

async fn jobs(app: &Arc<App>) -> Result<Vec<Concern>> {
    // Read before the rows: taking the store clears them before it ends the opening.
    let opening = app.destination_opening();
    Ok(housekeeping::failed(app)
        .await?
        .into_iter()
        .filter(|(name, _)| !(opening && name == "backup"))
        .map(|(name, error)| failed_job(&name, error.as_deref()))
        .collect())
}

fn failed_job(name: &str, error: Option<&str>) -> Concern {
    let (error, settings) = plain(error.unwrap_or("The last run failed."));
    Concern::new(
        "job",
        name,
        format!("The {name} job failed its last run"),
        format!(
            "{} It runs again on its schedule. If it keeps failing, the server's log has the detail.",
            sentence(error)
        ),
    )
    .changing(settings)
}

async fn connected(app: &Arc<App>, at: &str) -> Result<Vec<Concern>> {
    let at = at.to_string();
    let found = app.db.read(move |tx| connectors::concerns(tx, &at)).await?;
    Ok(found.into_iter().map(|concern| ailing(&concern)).collect())
}

fn ailing(concern: &connectors::Concern) -> Concern {
    let mut said = Vec::new();
    for reason in &concern.reasons {
        said.push(match reason {
                    Reason::Failed(error) => match error.as_deref().map(str::trim_end) {
                        None | Some("") => "The last run failed.".to_string(),
                        Some(error) => sentence(format!("The last run failed: {error}")),
                    },
                    Reason::Problems(problems) => reported(problems),
                    Reason::Quiet => "Nothing heard from it for more than a day. Check that the machine it runs on is on and connected.".to_string(),
                    Reason::NotStarted { host } => format!(
                        "The connector host {host} was to start it, but it hasn't registered with \
                         this server. Check that machine to see why. If it no longer runs \
                         connectors, choose another host for the connector of plugin {}.",
                        concern.name
                    ),
                });
    }
    let title = match concern.reasons.first() {
        Some(Reason::Failed(_)) => format!("{} failed its last run", concern.name),
        Some(Reason::Problems(problems)) if problems.len() == 1 => {
            format!("{} reports a problem", concern.name)
        }
        Some(Reason::Problems(_)) => format!("{} reports problems", concern.name),
        Some(Reason::NotStarted { .. }) => {
            format!("The connector of plugin {} hasn't started", concern.name)
        }
        _ => format!("{} has gone quiet", concern.name),
    };
    Concern {
        failed_run: matches!(concern.reasons.first(), Some(Reason::Failed(_))),
        ..Concern::new("connector", &concern.reference, title, said.join(" "))
    }
}

const PROBLEMS_NAMED: usize = 3;
const PROBLEM_CHARACTERS_NAMED: usize = 200;

fn sentence(mut text: String) -> String {
    let ends = text
        .trim_end_matches(['"', '\'', '”', '’', '»', ')', ']', '}'])
        .ends_with(['.', '!', '?', '…', '。', '！', '？']);
    if !ends {
        text.push('.');
    }
    text
}

fn reported(problems: &[String]) -> String {
    let named: Vec<String> = problems
        .iter()
        .take(PROBLEMS_NAMED)
        .map(|problem| {
            let problem = problem
                .strip_suffix('.')
                .filter(|before| !before.ends_with('.'))
                .unwrap_or(problem);
            match problem.char_indices().nth(PROBLEM_CHARACTERS_NAMED) {
                Some((cut, _)) => format!("{}…", problem[..cut].trim_end()),
                None => problem.to_string(),
            }
        })
        .collect();
    let mut said = match problems.len() {
        1 => format!("It reports a problem: {}", named.join("")),
        count => format!("It reports {count} problems: {}", named.join("; ")),
    };
    let more = problems.len().saturating_sub(PROBLEMS_NAMED);
    if more > 0 {
        said.push_str(&format!("; and {more} more"));
    }
    sentence(said)
}

async fn synced(app: &Arc<App>, at: &str) -> Result<Vec<Concern>> {
    let at = at.to_string();
    let found = app.db.read(move |tx| folders::concerns(tx, &at)).await?;
    Ok(found.into_iter().map(|folder| unsettled(&folder)).collect())
}

fn unsettled(folder: &folders::Concern) -> Concern {
    let mut said = Vec::new();
    if folder.problems > 0 {
        said.push(plural(folder.problems, "problem", "problems"));
    }
    if folder.paused_removals > 0 {
        said.push(plural(
            folder.paused_removals,
            "paused removal",
            "paused removals",
        ));
    }
    if folder.first_sync_waiting {
        said.push("a first sync waiting for confirmation".to_string());
    }
    Concern::new(
        "folder",
        &folder.id,
        format!("{} needs a look", folder.title),
        format!(
            "A current sign-in reports {}. Look at the folder on the computer that syncs it.",
            said.join(", ")
        ),
    )
}

async fn ending(app: &Arc<App>, at: &str) -> Result<Vec<Concern>> {
    let at = at.to_string();
    let live = app
        .db
        .read(move |tx| {
            let now = Stamp::read(&at)?.ms();
            let mut soon = Vec::new();
            for key in keys::all_live(tx, &at)? {
                let Some(expires) = key.expires_at.as_deref() else {
                    continue;
                };
                if Stamp::read(expires)?.ms() - now <= SOON_MS {
                    soon.push((key.id, key.label, expires.to_string()));
                }
            }
            Ok(soon)
        })
        .await?;
    Ok(live
        .into_iter()
        .map(|(id, label, expires)| expiring(&id, &label, &expires))
        .collect())
}

fn expiring(id: &str, label: &str, expires: &str) -> Concern {
    Concern::new(
        "key",
        id,
        format!("{label} expires soon"),
        format!(
            "It expires at {expires}. Scripts using it will stop working. If they still need it, \
             give it a later expiry before then."
        ),
    )
}

async fn delivering(app: &Arc<App>) -> Result<Vec<Concern>> {
    let now_ms = app.clock.now_ms();
    let failing = app.db.read(move |tx| webhooks::failing(tx, now_ms)).await?;
    Ok(failing
        .into_iter()
        .map(|(id, since)| undelivered(&id, since))
        .collect())
}

fn undelivered(id: &str, since: Stamp) -> Concern {
    Concern::new(
        "webhook",
        id,
        "A webhook's deliveries are failing",
        format!(
            "Every recorded delivery attempt to webhook {id} has failed since {since}. Check the \
             receiver and the webhook's delivery log. You can turn the webhook off or delete it."
        ),
    )
}

async fn checked<F>(app: &App, name: &'static str, check: F) -> (Vec<Concern>, bool)
where
    F: Future<Output = Result<Vec<Concern>>>,
{
    let held = async {
        app.faults.hold(HOLD_ATTENTION, Some(name)).await;
        if app.faults.fail(FAIL_ATTENTION, Some(name)) {
            return None;
        }
        match check.await {
            Ok(found) => Some(found),
            Err(refused) => {
                tracing::warn!(check = name, error = %refused, "An attention check failed");
                None
            }
        }
    };
    match tokio::time::timeout(CHECK_WAIT, held).await {
        Ok(Some(found)) => (found, true),
        _ => {
            let label = CHECKS
                .iter()
                .find(|(key, _)| *key == name)
                .map_or(name, |(_, label)| *label);
            (vec![unanswered(label)], false)
        }
    }
}

fn unanswered(label: &str) -> Concern {
    Concern::new(
        "unavailable",
        label,
        format!("Couldn't check {}", label.to_lowercase()),
        "The check failed or did not answer in time. Its state is unknown. Look again in a few \
         minutes. If this stays, the server's log has the detail.",
    )
}

/// A job whose failure a backup concern already tells is left out, so one fault is one entry.
/// A failed backup run always lands in the backup state, which `run` or `store` tells.
fn without_covered_jobs(health: &[Concern], jobs: Vec<Concern>) -> Vec<Concern> {
    let told = |reference: &str| {
        health
            .iter()
            .any(|concern| concern.kind == "backup" && concern.reference == reference)
    };
    jobs.into_iter()
        .filter(|job| {
            !((job.reference == "backup" && (told("run") || told("store")))
                || (job.reference == "blob-replicate" && told("store")))
        })
        .collect()
}

/// Checks are numbered as they begin, so a check's write knows whether a newer one has looked.
#[derive(Default)]
pub struct Order {
    begun: AtomicU64,
    looked: Arc<AtomicU64>,
    pub reported: Arc<faults::Faults>,
    told: Arc<Memory>,
}

fn fault_concern(entry: &Entry) -> Concern {
    Concern::new(FAULT, &entry.reference, entry.title(), faults::DESCRIPTION)
}

#[derive(Clone)]
struct Gathered {
    concerns: Vec<Concern>,
    unknown: Vec<&'static str>,
    order: u64,
}

impl Gathered {
    /// Holds back a covered job while health cannot answer, so one fault is announced once.
    fn announceable(&self) -> impl Iterator<Item = &Concern> {
        let health_unknown = self.unknown.contains(&"health");
        self.concerns.iter().filter(move |concern| {
            !(health_unknown
                && concern.kind == "job"
                && COVERED_JOBS.contains(&concern.reference.as_str()))
        })
    }
}

const COVERED_JOBS: [&str; 2] = ["backup", "blob-replicate"];

async fn gather(app: &Arc<App>) -> Gathered {
    let order = app.attention.begun.fetch_add(1, Ordering::AcqRel) + 1;
    let at = app.clock.stamp();
    let (health, jobs, connectors, folders, keys, hooks) = tokio::join!(
        checked(app, HEALTH, healthy(app)),
        checked(app, HOUSEKEEPING, jobs(app)),
        checked(app, CONNECTORS, connected(app, &at)),
        checked(app, FOLDERS, synced(app, &at)),
        checked(app, KEYS, ending(app, &at)),
        checked(app, WEBHOOKS, delivering(app)),
    );
    let answered = [
        (HEALTH, health.1),
        (HOUSEKEEPING, jobs.1),
        (CONNECTORS, connectors.1),
        (FOLDERS, folders.1),
        (KEYS, keys.1),
        (WEBHOOKS, hooks.1),
    ];
    let unknown = FOUND_BY
        .iter()
        .filter(|(check, _)| answered.contains(&(*check, false)))
        .flat_map(|(_, kinds)| kinds.iter().copied())
        .collect();
    let jobs = without_covered_jobs(&health.0, jobs.0);
    let clock: Vec<Concern> = clocked(app.clock.standing()).into_iter().collect();
    let met: Vec<Concern> = app
        .attention
        .reported
        .standing(app.clock.now_ms())
        .iter()
        .map(fault_concern)
        .collect();
    let concerns = [
        health.0,
        clock,
        met,
        jobs,
        connectors.0,
        folders.0,
        keys.0,
        hooks.0,
    ]
    .into_iter()
    .flatten()
    .collect();
    app.attention.looked.fetch_max(order, Ordering::AcqRel);
    Gathered {
        concerns,
        unknown,
        order,
    }
}

fn announced(tx: &Transaction<'_>) -> Result<Vec<(String, String)>> {
    let mut statement = tx.prepare("SELECT kind, reference FROM attention_announced")?;
    let rows = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

fn unannounced<'a>(tx: &Transaction<'_>, gathered: &'a Gathered) -> Result<Vec<&'a Concern>> {
    let announced = announced(tx)?;
    Ok(gathered
        .announceable()
        .filter(|concern| {
            !announced
                .iter()
                .any(|(kind, reference)| kind == concern.kind && *reference == concern.reference)
        })
        .collect())
}

/// The announced entries that are gone, so that one is announced again should it come back.
/// An entry of a check that could not answer is kept, and a fault is judged by `faults`, the
/// faults standing as the write runs, since one can be met after the check looked.
fn forgotten(
    tx: &Transaction<'_>,
    gathered: &Gathered,
    faults: &HashSet<String>,
) -> Result<Vec<(String, String)>> {
    Ok(announced(tx)?
        .into_iter()
        .filter(|(kind, reference)| {
            if kind == FAULT {
                return !faults.contains(reference);
            }
            !gathered.unknown.contains(&kind.as_str())
                && !gathered
                    .concerns
                    .iter()
                    .any(|concern| concern.kind == kind && concern.reference == *reference)
        })
        .collect())
}

fn remember(tx: &Transaction<'_>, kind: &str, reference: &str, at: &str) -> Result<()> {
    tx.execute(
        "INSERT INTO attention_announced (kind, reference, announced_at) VALUES (?1, ?2, ?3)",
        params![kind, reference, at],
    )?;
    Ok(())
}

fn raised_event(concern: &Concern) -> Event<'static> {
    Event {
        event_type: RAISED,
        item_id: "",
        type_id: "",
        source: "",
        payload: json!({ "attention": concern.to_event() }).to_string(),
    }
}

#[derive(Debug, Default)]
struct Written {
    raised: usize,
    failed_runs: usize,
    settled: Vec<(Key, u64)>,
}

fn key_of(concern: &Concern) -> Key {
    (concern.kind.to_string(), concern.reference.clone())
}

/// The entries an announcing write's job chose to announce from the log, decided on the state
/// it would commit, so a failed write sends from memory only what it would have announced.
#[derive(Clone, Default)]
struct Chosen(Arc<Mutex<Option<Vec<Concern>>>>);

impl Chosen {
    /// Set empty as the job starts, then to its choice before it records any entry.
    fn choose(&self, concerns: Vec<Concern>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Some(concerns);
    }

    /// What a failed write sends from memory: what its job chose, or `unread` if it never ran.
    fn or(self, unread: Vec<Concern>) -> Vec<Concern> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .unwrap_or(unread)
    }
}

/// Records a new entry, announcing it unless memory sent it; one still on its way waits.
fn record_new(
    unit: &Unit<'_, '_>,
    concern: &Concern,
    mark: Option<Mark>,
    written: &mut Written,
) -> Result<()> {
    match mark {
        Some(Mark::Pending(_)) => return Ok(()),
        Some(Mark::Sent(serial)) => written.settled.push((key_of(concern), serial)),
        None => {
            unit.announce(&raised_event(concern))?;
            written.raised += 1;
            written.failed_runs += usize::from(concern.failed_run);
        }
    }
    remember(unit.tx(), concern.kind, &concern.reference, &unit.at)
}

fn forget_gone(app: &App, gathered: &Gathered) {
    let looked = &app.attention.looked;
    let standing = || app.attention.reported.references(app.clock.now_ms());
    app.attention
        .told
        .retain(standing, |standing, (kind, reference)| {
            if looked.load(Ordering::Acquire) != gathered.order {
                return true;
            }
            if kind == FAULT {
                return standing.contains(reference);
            }
            gathered.unknown.contains(&kind.as_str())
                || gathered
                    .concerns
                    .iter()
                    .any(|concern| concern.kind == kind && concern.reference == *reference)
        });
}

/// The new entries, read before the write; `None` when no entry is gone and every new one is
/// already on its way from memory.
async fn to_write(app: &Arc<App>, gathered: &Gathered) -> Result<Option<Vec<Concern>>> {
    let looking = gathered.clone();
    let standing = app.attention.reported.references(app.clock.now_ms());
    let (fresh, gone) = app
        .db
        .read(move |tx| {
            let fresh: Vec<Concern> = unannounced(tx, &looking)?.into_iter().cloned().collect();
            Ok((fresh, !forgotten(tx, &looking, &standing)?.is_empty()))
        })
        .await?;
    let told = &app.attention.told;
    let waiting = |concern: &Concern| {
        matches!(
            told.get(concern.kind, &concern.reference),
            Some(Mark::Pending(_))
        )
    };
    Ok((gone || !fresh.iter().all(waiting)).then_some(fresh))
}

/// Writes only when an entry is new or gone, decided again in the write unless a newer check looked.
async fn announce(app: &Arc<App>, gathered: &Gathered) -> Result<usize> {
    forget_gone(app, gathered);
    let Some(fresh) = to_write(app, gathered).await? else {
        return Ok(0);
    };
    let chosen = Chosen::default();
    let written = match write_new(app, gathered, chosen.clone()).await {
        Ok(written) => written,
        Err(refused) => {
            if database_failed(&refused) {
                let looked = &app.attention.looked;
                send_from_memory(app, &chosen.or(fresh), || {
                    looked.load(Ordering::Acquire) <= gathered.order
                });
            }
            return Err(refused);
        }
    };
    app.attention.told.settle(&written.settled);
    if written.failed_runs > 0 {
        let (settings, at) = (app.settings.live(), app.clock.stamp());
        for _ in 0..written.failed_runs {
            app.telemetry.report_connector_failure(&settings, &at);
        }
    }
    Ok(written.raised)
}

async fn write_new(app: &Arc<App>, gathered: &Gathered, chosen: Chosen) -> Result<Written> {
    let (writing, looked) = (gathered.clone(), app.attention.looked.clone());
    let reported = app.attention.reported.clone();
    let told = app.attention.told.clone();
    app.write(&Caller::Server, WRITE_ACTION, move |unit| {
        let mut written = Written::default();
        chosen.choose(Vec::new());
        if looked.load(Ordering::Acquire) > writing.order {
            return Ok(written);
        }
        let tx = unit.tx();
        let now_ms = unit.instant.ms();
        for (kind, reference) in forgotten(tx, &writing, &reported.references(now_ms))? {
            tx.execute(
                "DELETE FROM attention_announced WHERE kind = ?1 AND reference = ?2",
                params![kind, reference],
            )?;
        }
        let marks = told.snapshot();
        // A failed commit that landed left its row, and the log delivers that entry.
        let rows: HashSet<Key> = announced(tx)?.into_iter().collect();
        for (key, mark) in &marks {
            if let Mark::Sent(serial) = mark
                && rows.contains(key)
            {
                written.settled.push((key.clone(), *serial));
            }
        }
        let new: Vec<(&Concern, Option<Mark>)> = unannounced(tx, &writing)?
            .into_iter()
            .map(|concern| (concern, marks.get(&key_of(concern)).copied()))
            .collect();
        chosen.choose(
            new.iter()
                .filter(|(_, mark)| mark.is_none())
                .map(|(concern, _)| (*concern).clone())
                .collect(),
        );
        for (concern, mark) in new {
            record_new(unit, concern, mark, &mut written)?;
        }
        Ok(written)
    })
    .await
}

fn database_failed(refused: &Refusal) -> bool {
    refused.commit_failed
        || refused.code == Code::InsufficientStorage
        || refused
            .fault
            .as_ref()
            .is_some_and(|fault| fault.kind == Kind::Database)
}

/// A failed commit may have landed, so the log can deliver an entry sent here too.
fn send_from_memory(app: &Arc<App>, concerns: &[Concern], current: impl Fn() -> bool) {
    for concern in concerns {
        if let Some(pending) = app
            .attention
            .told
            .begin(concern.kind, &concern.reference, &current)
        {
            webhooks::tell_from_memory(app, concern.to_event(), Box::new(move || pending.handed()));
        }
    }
}

fn raise_fault(app: &Arc<App>, entry: Entry) {
    let app = app.clone();
    app.attention.told.forget(FAULT, &entry.reference);
    tokio::spawn(async move {
        let concern = fault_concern(&entry);
        let chosen = Chosen::default();
        match write_fault(&app, concern.clone(), entry.first_ms, chosen.clone()).await {
            Ok(written) => app.attention.told.settle(&written.settled),
            Err(refused) if database_failed(&refused) => {
                send_from_memory(&app, &chosen.or(vec![concern]), || true);
            }
            Err(refused) => {
                tracing::warn!(error = %refused, "A fault's attention entry was not announced");
            }
        }
    });
}

async fn write_fault(
    app: &Arc<App>,
    concern: Concern,
    first_ms: i64,
    chosen: Chosen,
) -> Result<Written> {
    let told = app.attention.told.clone();
    app.write(&Caller::Server, WRITE_ACTION, move |unit| {
        let mut written = Written::default();
        chosen.choose(Vec::new());
        let tx = unit.tx();
        if let Some(at) = announced_at(tx, &concern.reference)? {
            if Stamp::read(&at)?.ms() >= first_ms {
                return Ok(written);
            }
            tx.execute(
                "DELETE FROM attention_announced WHERE kind = ?1 AND reference = ?2",
                params![FAULT, concern.reference],
            )?;
        }
        let mark = told.get(FAULT, &concern.reference);
        if mark.is_none() {
            chosen.choose(vec![concern.clone()]);
        }
        record_new(unit, &concern, mark, &mut written)?;
        Ok(written)
    })
    .await
}

impl App {
    pub fn report_fault(
        self: &Arc<App>,
        place: faults::Place<'_>,
        span: Option<RequestSpan>,
        done: &Finished<'_>,
    ) {
        if let Some(fault) = done.fault
            && let Some(entry) =
                self.attention
                    .reported
                    .record(fault.kind, &place, self.clock.now_ms())
        {
            raise_fault(self, entry);
        }
        self.telemetry.finish(span, done);
    }
}

/// When a fault's entry was announced, read in the write that decides whether to announce it.
fn announced_at(tx: &Transaction<'_>, reference: &str) -> Result<Option<String>> {
    use rusqlite::OptionalExtension;
    Ok(tx
        .query_row(
            "SELECT announced_at FROM attention_announced WHERE kind = ?1 AND reference = ?2",
            params![FAULT, reference],
            |row| row.get(0),
        )
        .optional()?)
}

/// A list that cannot announce its new entries is still answered whole.
pub async fn read(app: &Arc<App>) -> Value {
    let gathered = gather(app).await;
    if let Err(refused) = announce(app, &gathered).await {
        tracing::warn!(error = %refused, "New attention entries were not announced");
    }
    let data: Vec<Value> = gathered.concerns.iter().map(Concern::to_json).collect();
    json!({ "data": data })
}

pub async fn check(app: Arc<App>, _run: Run) -> Result<Report> {
    let raised = announce(&app, &gather(&app).await).await?;
    Ok(Report::done(json!({ "raised": raised })))
}

#[cfg(test)]
mod tests {
    use super::super::blobs::disk::Place;
    use super::*;
    use crate::settings::registry;
    use crate::settings::{Environment, Settings};

    #[test]
    fn a_reserve_the_disk_can_never_meet_asks_for_no_free_space() {
        let concern = unwell(
            "disk",
            "degraded",
            "the reserve is more than the volume holds, so it can never be met; lower \
             disk_reserve_bytes, or set it to 0",
        );
        assert_eq!(
            concern.description,
            "The reserve is more than the volume holds, so it can never be met; lower the disk \
             reserve, or set it to 0."
        );
        assert_eq!(concern.settings, ["disk_reserve_bytes"]);
    }

    #[test]
    fn a_held_signing_secret_says_to_clear_it_before_setting_a_new_one() {
        let concern = signing_secret_to_set(
            &HeldSecret {
                plugin: "demo".into(),
                source: "demo-source".into(),
                setting: "signing_secret".into(),
                held: 2,
            },
            "Signing secret",
        );
        let text = concern.description;
        let at = |words: &str| {
            text.find(words)
                .unwrap_or_else(|| panic!("{words}: {text}"))
        };
        assert!(text.contains("demo-source") && text.contains("2 deliveries are held now"));
        assert!(at("same secret, set it again") < at("clear it first"));
        assert!(at("clear it first") < at("then set the new secret"));
        assert!(text.contains("rejects every held delivery signed with the old one"));
    }

    fn backup_health(report: Value, fault: Option<StoreFault>) -> BackupHealth {
        BackupHealth {
            report,
            fault,
            turned_off: false,
            run_in_store: false,
        }
    }

    fn some_files(altered: u64, unread: u64) -> Option<Concern> {
        let hash =
            |letter: &str| blobs::Hash::parse(&format!("sha256:{}", letter.repeat(64))).unwrap();
        damaged(
            &blobs::Damaged {
                files: altered,
                named: vec![blobs::DamagedKept {
                    hash: hash("a"),
                    size: 10,
                    store_id: "disk".into(),
                    place: blobs::KeptPlace::File("/blobs/a".into()),
                    found: 9,
                }],
            },
            &blobs::Unreadable {
                files: unread,
                in_blob_folder: true,
                in_second_copies: true,
                named: vec![(hash("b"), vec!["disk".into(), "bucket".into()])],
            },
        )
    }

    #[test]
    fn altered_and_unreadable_files_share_one_entry_that_counts_each() {
        let entry = some_files(2, 5).unwrap();
        assert_eq!(entry.title, "2 files are damaged, and 5 can't be read");
        for part in [
            "bytes of 2 files altered",
            "couldn't read 5 files",
            "in store disk and bucket; and 4 more.",
        ] {
            assert!(entry.description.contains(part), "{}", entry.description);
        }
        assert_eq!(
            some_files(1, 1).unwrap().title,
            "1 file is damaged, and 1 can't be read"
        );
    }

    fn every_concern() -> Vec<Concern> {
        let dir = tempfile::tempdir().unwrap();
        let (recorded, other) = (
            uuid::Uuid::now_v7().to_string(),
            uuid::Uuid::now_v7().to_string(),
        );
        let folder = crate::app::blobs::folder::claimed_for(dir.path(), &recorded, &other);
        crate::server_lock::without_locks(|| folder.settle(Some(recorded.clone()))).unwrap();
        let area = dir.path().join("files").join("instance");
        let open =
            crate::server_lock::without_locks(|| Disk::open(&area, Place::BackupFiles, None))
                .unwrap();
        let mut all = backing(&backup_health(
            json!({ "reason": "no_backup_destination" }),
            None,
        ));
        all.extend(backing(&BackupHealth {
            turned_off: true,
            ..backup_health(
                json!({
                    "destination": "bucket",
                    "failures": 1,
                    "last_error": crate::app::backups::folder_not_there(&folder),
                    "damaged_parts": 2,
                    "archived_files": 1,
                    "archived_backups": ["one"],
                    "last_backup_files_waiting": 2,
                }),
                None,
            )
        }));
        for (fault, error) in [
            (
                StoreFault::FolderGone,
                crate::app::backups::folder_not_there(&folder),
            ),
            (
                StoreFault::Unusable,
                "The stored object_store_region, object_store_prefix settings do not read".into(),
            ),
            (
                StoreFault::Refused,
                "It has 2 MiB free, less than the disk reserve of 128 MiB (disk_reserve_bytes)"
                    .into(),
            ),
        ] {
            all.extend(backing(&backup_health(
                json!({ "destination": "folder", "store_error": error, "copies_waiting": 2 }),
                Some(fault),
            )));
        }
        all.extend([
            unwell(
                "disk",
                "degraded",
                "lower disk_reserve_bytes, or set it to 0",
            ),
            unwell("disk", "down", "100 bytes free"),
            unwell("database", "down", ""),
            unwell("database_write", "degraded", restore_running::HEALTH),
            unwell("blob_storage", "down", "the blob folder is missing"),
            webhook_secret_to_set(&other),
            sign_in_to_redo("demo", "invalid_grant"),
            shared("/backups", "nfs"),
            failed_job("backup", None),
            failed_job(
                "trash-purge",
                Some("properties pass `max_bulk_request_bytes`"),
            ),
            unsettled(&folders::Concern {
                id: other.clone(),
                title: "Notes".into(),
                problems: 1,
                paused_removals: 2,
                first_sync_waiting: true,
            }),
            expiring(&other, "Laptop", "2026-01-01T00:00:00.000Z"),
            undelivered(&other, Stamp::read("2026-01-01T00:00:00.000Z").unwrap()),
            unanswered("Health"),
            connector_secret_to_set(&UnreadableSecret {
                plugin: "demo".into(),
                name: "api_token".into(),
                label: "API token".into(),
            }),
            signing_secret_to_set(
                &HeldSecret {
                    plugin: "demo".into(),
                    source: "demo".into(),
                    setting: "signing_secret".into(),
                    held: 1,
                },
                "Signing secret",
            ),
            ailing(&connectors::Concern {
                reference: other.clone(),
                name: "demo".into(),
                reasons: vec![
                    Reason::Failed(None),
                    Reason::Quiet,
                    Reason::NotStarted {
                        host: "study".into(),
                    },
                ],
            }),
        ]);
        all.extend(
            registry::ENTRIES
                .iter()
                .filter(|entry| entry.is_secret())
                .map(|entry| secret_to_set(entry.key)),
        );
        all.extend(some_files(1, 0));
        all.extend(some_files(0, 1));
        all.extend(some_files(2, 5));
        all.extend(claim_kept(&folder));
        all.extend(unlocked(&open));
        let (early, late) = (
            Stamp::read("2026-01-01T00:00:00.000Z").unwrap(),
            Stamp::read("2026-02-01T00:00:00.000Z").unwrap(),
        );
        all.extend(clocked(Standing::Ahead {
            trusted: early,
            wall: late,
            ends: late,
        }));
        all.extend(clocked(Standing::Behind {
            trusted: late,
            wall: early,
        }));
        all
    }

    #[test]
    fn no_concern_describes_its_fix_as_a_request_a_command_or_a_settings_key() {
        let for_a_program = |text: &str| {
            ["GET /", "POST /", "PUT /", "PATCH /", "DELETE /"]
                .iter()
                .chain(&["/config", "/plugins/", "/webhooks/", "`", "marfa "])
                .any(|part| text.contains(part))
        };
        // The witness: the check sees what it is there to refuse.
        for wrong in [
            "use PATCH /config",
            "through /plugins/x",
            "`x`",
            "run marfa status",
        ] {
            assert!(for_a_program(wrong), "{wrong}");
        }
        for concern in every_concern() {
            let text = &concern.description;
            assert!(!for_a_program(text), "{}: {text}", concern.reference);
            assert!(text.ends_with('.'), "{}: {text}", concern.reference);
            assert!(!text.contains(".."), "{}: {text}", concern.reference);
            for entry in registry::ENTRIES {
                assert!(
                    !entry.key.contains('_') || !text.contains(entry.key),
                    "{}: {text}",
                    concern.reference
                );
            }
            for key in &concern.settings {
                assert!(registry::entry(key).is_some(), "{key}");
            }
        }
    }

    #[test]
    fn a_concern_lists_the_settings_that_fix_it_and_leaves_the_field_out_where_none_does() {
        let listed = |reference: &str| {
            let every = every_concern();
            let concern = every
                .iter()
                .find(|concern| concern.reference == reference)
                .unwrap();
            concern.to_json().get("settings").cloned()
        };
        assert_eq!(
            listed("no_backup_destination"),
            Some(json!([
                "backup_path",
                "object_store_bucket",
                "object_store_endpoint",
                "object_store_access_key_id",
                "object_store_secret_access_key",
            ]))
        );
        assert_eq!(
            listed("turned_off"),
            Some(json!(["backup_interval_seconds"]))
        );
        assert_eq!(listed("disk"), Some(json!(["disk_reserve_bytes"])));
        assert_eq!(listed("heartbeat_url"), Some(json!(["heartbeat_url"])));
        assert_eq!(listed("parts_damaged"), None);
    }

    #[test]
    fn a_connector_entry_names_its_problems_up_to_three() {
        let said = |problems: &[&str]| {
            reported(&problems.iter().map(|p| p.to_string()).collect::<Vec<_>>())
        };
        assert_eq!(
            said(&["Feed unavailable."]),
            "It reports a problem: Feed unavailable."
        );
        assert_eq!(
            said(&["Token expired", "Is the feed gone?"]),
            "It reports 2 problems: Token expired; Is the feed gone?"
        );
        assert_eq!(
            said(&["a.", "b", "c", "d", "e"]),
            "It reports 5 problems: a; b; c; and 2 more."
        );
        assert_eq!(
            said(&["Retrying...", "Done."]),
            "It reports 2 problems: Retrying...; Done."
        );
        assert_eq!(said(&["Retrying..."]), "It reports a problem: Retrying...");
        let long = "é".repeat(PROBLEM_CHARACTERS_NAMED + 1);
        let cut = said(&[&long]);
        assert!(cut.ends_with(&format!("{}…", "é".repeat(PROBLEM_CHARACTERS_NAMED))));
    }

    async fn started() -> (tempfile::TempDir, Arc<App>) {
        let dir = tempfile::tempdir().unwrap();
        let database = dir.path().join("marfa.db");
        let blobs = dir.path().join("blobs");
        let socket = dir.path().join("s.sock");
        let pairs = [
            ("MARFA_DATABASE_PATH", database.to_str().unwrap()),
            ("MARFA_BLOB_PATH", blobs.to_str().unwrap()),
            ("MARFA_CONTROL_SOCKET", socket.to_str().unwrap()),
        ];
        let settings = Settings::read(Environment::from_pairs(&pairs)).unwrap();
        (dir, App::start(settings).await.unwrap())
    }

    fn met_fault(app: &App) -> Entry {
        let place = faults::Place::Job("backup");
        app.attention
            .reported
            .record(Kind::Database, &place, app.clock.now_ms())
            .unwrap()
    }

    fn looking(app: &App, concerns: Vec<Concern>) -> Gathered {
        let order = app.attention.begun.fetch_add(1, Ordering::AcqRel) + 1;
        app.attention.looked.fetch_max(order, Ordering::AcqRel);
        Gathered {
            concerns,
            unknown: Vec::new(),
            order,
        }
    }

    fn health(reference: &str) -> Concern {
        Concern::new("health", reference, "", "")
    }

    fn keys(concerns: &[Concern]) -> Vec<Key> {
        concerns.iter().map(key_of).collect()
    }

    #[tokio::test]
    async fn a_failed_check_sends_from_memory_no_entry_a_fault_announced_after_its_read() {
        let (_dir, app) = started().await;
        let entry = met_fault(&app);
        let fault = fault_concern(&entry);
        let disk = health("disk");
        let gathered = looking(&app, vec![fault.clone(), disk.clone()]);
        let fresh = to_write(&app, &gathered).await.unwrap().unwrap();
        assert_eq!(keys(&fresh), keys(&[fault.clone(), disk.clone()]));

        let raised = write_fault(&app, fault.clone(), entry.first_ms, Chosen::default())
            .await
            .unwrap();
        assert_eq!(raised.raised, 1, "the fault is announced from the log");

        app.faults.set("fail:commit", Some(WRITE_ACTION)).unwrap();
        let chosen = Chosen::default();
        let refused = write_new(&app, &gathered, chosen.clone())
            .await
            .unwrap_err();
        assert!(database_failed(&refused));
        assert_eq!(keys(&chosen.or(fresh)), keys(&[disk]));
    }

    #[tokio::test]
    async fn a_fault_whose_commit_fails_after_a_check_announced_it_sends_nothing_from_memory() {
        let (_dir, app) = started().await;
        let entry = met_fault(&app);
        let fault = fault_concern(&entry);
        let gathered = looking(&app, vec![fault.clone()]);
        let written = write_new(&app, &gathered, Chosen::default()).await.unwrap();
        assert_eq!(
            written.raised, 1,
            "the check announces the fault from the log"
        );

        app.faults.set("fail:commit", Some(WRITE_ACTION)).unwrap();
        let chosen = Chosen::default();
        let refused = write_fault(&app, fault.clone(), entry.first_ms, chosen.clone())
            .await
            .unwrap_err();
        assert!(database_failed(&refused));
        assert!(chosen.or(vec![fault.clone()]).is_empty());

        // The witness: a write refused before its job sends the entry from memory.
        app.faults.set("refuse:write", None).unwrap();
        let chosen = Chosen::default();
        let refused = write_fault(&app, fault.clone(), entry.first_ms, chosen.clone())
            .await
            .unwrap_err();
        assert!(database_failed(&refused));
        assert_eq!(keys(&chosen.or(vec![fault.clone()])), keys(&[fault]));
    }

    #[test]
    fn a_backup_files_area_left_unlocked_asks_for_a_look_and_a_locked_one_does_not() {
        let dir = tempfile::tempdir().unwrap();
        let area = dir.path().join("files").join("instance");
        let open =
            crate::server_lock::without_locks(|| Disk::open(&area, Place::BackupFiles, None))
                .unwrap();
        let concern = unlocked(&open).expect("no entry for an unlocked folder");
        assert_eq!(
            (concern.kind, concern.reference.as_str()),
            ("backup", "folder_unlocked")
        );
        assert!(
            concern.description.contains(&area.display().to_string()),
            "{}",
            concern.description
        );

        let locked = dir.path().join("locked");
        let held = Disk::open(&locked, Place::BackupFiles, None).unwrap();
        assert!(unlocked(&held).is_none());
    }

    #[test]
    fn an_adopts_claim_kept_in_a_folder_without_locks_asks_for_a_look_until_it_is_removed() {
        let (recorded, other) = (
            uuid::Uuid::now_v7().to_string(),
            uuid::Uuid::now_v7().to_string(),
        );
        let dir = tempfile::tempdir().unwrap();
        let folder = crate::app::blobs::folder::claimed_for(dir.path(), &recorded, &other);
        // The witness: a locked folder removes the claim and asks for nothing.
        folder.settle(Some(recorded.clone())).unwrap();
        assert!(claim_kept(&folder).is_none());

        let dir = tempfile::tempdir().unwrap();
        let folder = crate::app::blobs::folder::claimed_for(dir.path(), &recorded, &other);
        crate::server_lock::without_locks(|| folder.settle(Some(recorded.clone()))).unwrap();
        let concern = claim_kept(&folder).expect("no entry for a kept claim");
        assert_eq!(
            (concern.kind, concern.reference.as_str()),
            ("backup", "folder_claim_kept")
        );
        let pending = folder.files().root().join(PENDING);
        assert!(
            concern.description.contains(&pending.display().to_string()),
            "{}",
            concern.description
        );
        std::fs::remove_file(&pending).unwrap();
        assert!(claim_kept(&folder).is_none());
    }

    #[test]
    fn many_damaged_files_make_one_entry_that_names_a_few() {
        let mut conn = rusqlite::Connection::open_in_memory().unwrap();
        crate::db::migrate::make_all(&conn).unwrap();
        let tx = conn.transaction().unwrap();
        let at = "2026-01-01T00:00:00.000Z";
        tx.execute(
            "INSERT INTO stores (id, kind, locator, attached_at) \
             VALUES ('disk', 'disk', '/blobs', ?1), ('bucket', 's3', 's3://files/marfa', ?1)",
            [at],
        )
        .unwrap();
        let kept = 1000;
        let hash = |n: u32| format!("sha256:{n:064x}");
        for n in 0..=kept {
            tx.execute(
                "INSERT INTO blobs (hash, mime_type, size_bytes, recorded_at) \
                 VALUES (?1, 'text/plain', 10, ?2)",
                rusqlite::params![hash(n), at],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO blob_damaged_kept (hash, store_id, object, size_bytes, kept_at) \
                 VALUES (?1, 'disk', '', 9, ?2)",
                rusqlite::params![hash(n), at],
            )
            .unwrap();
        }
        tx.execute(
            "INSERT INTO blob_damaged_kept (hash, store_id, object, size_bytes, kept_at) \
             VALUES (?1, 'bucket', ?2, 8, ?3)",
            rusqlite::params![hash(0), format!("{:064x}/0a", 0), at],
        )
        .unwrap();
        // A keep that waits for clean-up, since its blob has a copy the server wrote.
        tx.execute(
            "INSERT INTO blob_copies (hash, store_id, written, recorded_at) \
             VALUES (?1, 'disk', 1, ?2)",
            rusqlite::params![hash(kept), at],
        )
        .unwrap();

        let entry = damaged(
            &blobs::kept_damaged(&tx, PROBLEMS_NAMED).unwrap(),
            &blobs::Unreadable::default(),
        )
        .unwrap();
        assert_eq!(
            (entry.kind, entry.reference.as_str(), entry.title.as_str()),
            ("file", "damaged", "1000 files are damaged")
        );
        let text = &entry.description;
        assert!(
            text.contains(&format!(
                "file {}, of 10 bytes: object marfa/blobs/{:064x}/0a in bucket files, in store \
                 bucket, holds 8 bytes, and /blobs/0000/{:064x}, in store disk, holds 9 bytes; ",
                hash(0),
                0,
                0
            )),
            "{text}"
        );
        assert!(
            text.contains(&hash(2)) && !text.contains(&hash(3)),
            "{text}"
        );
        assert!(text.contains("; and 997 more. "), "{text}");
        assert!(!text.contains(&hash(kept)), "{text}");

        tx.execute(
            "DELETE FROM blob_damaged_kept WHERE hash != ?1",
            [hash(kept)],
        )
        .unwrap();
        assert!(
            damaged(
                &blobs::kept_damaged(&tx, PROBLEMS_NAMED).unwrap(),
                &blobs::Unreadable::default(),
            )
            .is_none()
        );
    }
}
