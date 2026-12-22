use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use marfa_rules::folder_access::Access;
use serde_json::Value;

use super::destination::{Destination, claim_waits, folder_not_there};
use super::records::{archived_backups, files_waiting, state};
use super::{REPLICATION, stock};
use crate::app::App;
use crate::app::blobs::folder::{self as backup_folder, Folder};
use crate::app::blobs::upkeep::said_by_address;
use crate::app::blobs::{self, Wanted};
use crate::app::faults::HOLD_DISK_PROBE;
use crate::app::housekeeping;
use crate::settings::registry::BACKUP_INTERVAL_SECONDS;

#[derive(Debug, PartialEq, Eq)]
enum Look {
    There,
    Gone,
    Held(String),
    Waits(String),
    Withheld(StoreFault, String),
}

/// What a look at the folder finds. A refusal that is `ResourceBusy` is another server's lock,
/// unless the store says it waits for earlier work of this server.
fn look_at(folder: &Folder) -> Look {
    match folder.files().reach() {
        Ok(()) => Look::There,
        Err(Some(untaken)) if untaken.kind() == std::io::ErrorKind::ResourceBusy => {
            let why = format!(
                "The backup folder {} takes no copies: {}",
                folder.root().display(),
                claim_waits(&untaken)
            );
            if blobs::disk::waits(&untaken) {
                Look::Waits(why)
            } else {
                Look::Held(why)
            }
        }
        Err(_) => Look::Gone,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreFault {
    FolderGone,
    FolderHeld,
    FolderWaits,
    FolderSilent,
    FolderAsking,
    FolderRefused,
    Refused,
    Unusable,
}

impl StoreFault {
    fn of(access: Access) -> StoreFault {
        match access {
            Access::Asking => StoreFault::FolderAsking,
            Access::Refused => StoreFault::FolderRefused,
        }
    }

    fn folder_access(self) -> Option<&'static str> {
        match self {
            StoreFault::FolderAsking => Some("asking"),
            StoreFault::FolderRefused => Some("refused"),
            _ => None,
        }
    }
}

pub struct BackupHealth {
    pub report: Value,
    pub fault: Option<StoreFault>,
    pub turned_off: bool,
    pub run_in_store: bool,
}

/// What the last run of `blob-replicate` said of the store `destination`, when it refused it. What
/// it said from a refusal by the address rules stands only while the store's own refusal is set.
fn refused_by(result: &Value, destination: &str, refusal_set: bool) -> Option<String> {
    let said = result["refused"][destination].as_str()?;
    (refusal_set || !said_by_address(said)).then(|| said.to_string())
}

/// A failure copying to another store is not the destination's.
fn store_trouble(
    destination: &Destination,
    look: Option<Option<Look>>,
    refused: Option<String>,
) -> Option<(StoreFault, String)> {
    if let Destination::Folder(folder) = destination {
        match look {
            Some(Some(Look::Gone)) => {
                return Some((StoreFault::FolderGone, folder_not_there(folder)));
            }
            Some(Some(Look::Held(error))) => return Some((StoreFault::FolderHeld, error)),
            Some(Some(Look::Waits(error))) => return Some((StoreFault::FolderWaits, error)),
            Some(Some(Look::Withheld(fault, error))) => return Some((fault, error)),
            Some(None) => {
                let error = format!(
                    "The backup folder {} did not answer in time.",
                    folder.root().display()
                );
                return Some((StoreFault::FolderSilent, error));
            }
            _ => {}
        }
    }
    refused.map(|error| (StoreFault::Refused, error))
}

impl App {
    async fn folder_there(&self, folder: &Arc<Folder>) -> Option<Look> {
        let root = folder.root().to_path_buf();
        let answered = self.folder_looked_at(folder).await;
        if matches!(answered, None | Some(Look::Gone))
            && let Some(held) = backup_folder::withheld(&root).await
            && let Some(access) = held.folder_access
        {
            return Some(Look::Withheld(StoreFault::of(access), held.message));
        }
        answered
    }

    async fn folder_looked_at(&self, folder: &Arc<Folder>) -> Option<Look> {
        let looking = self.backups.looking.clone();
        if looking.swap(true, Ordering::AcqRel) {
            return None;
        }
        let (folder, faults) = (folder.clone(), self.faults.clone());
        let answered = crate::app::health::bounded(move || {
            faults.hold_blocking(HOLD_DISK_PROBE);
            let there = look_at(&folder);
            looking.store(false, Ordering::Release);
            there
        })
        .await;
        if answered.is_none() {
            tracing::warn!("The backup folder did not answer for health in time");
        }
        answered
    }

    pub async fn backup_health(&self) -> BackupHealth {
        let mut health = serde_json::Map::new();
        // While a follow is still running, the store in use is reported until it ends.
        let named = self.named_destination().ok();
        let kind = named.as_ref().and_then(Wanted::destination_kind);
        let named_destination = kind.is_some();
        if let Some(kind) = kind {
            health.insert("destination".into(), kind.into());
        }
        let attachment = named
            .as_ref()
            .map(|wanted| match self.blobs.stores_in_use(wanted) {
                Ok(attached) => Ok(attached),
                Err(unsettled) if !self.blobs.settled() => Err(unsettled.message),
                Err(_) => Ok(self.blobs.attachment()),
            });
        let destination = match &attachment {
            Some(Ok(attached)) => Destination::of(attached),
            _ => None,
        };
        // The open of a folder just named may still be waiting for an answer from macOS.
        let awaited = match &named {
            Some(wanted @ Wanted::Folder(root)) if self.blobs.stores_in_use(wanted).is_err() => {
                backup_folder::withheld(root).await
            }
            _ => None,
        }
        .and_then(|held| Some((StoreFault::of(held.folder_access?), held.message)));
        let look = async {
            match &destination {
                Some(Destination::Folder(folder)) => Some(self.folder_there(folder).await),
                _ => None,
            }
        };
        let store = destination.as_ref().map(Destination::id);
        let read = tokio::time::timeout(
            Duration::from_secs(2),
            self.db.read(move |tx| {
                let state = state(tx)?;
                let files_waiting = match (&store, &state.last_backup) {
                    (Some(store), Some(name)) => files_waiting(tx, store, name)?,
                    _ => None,
                };
                let (damaged, archived) = match &store {
                    Some(store) => (
                        Some(stock::damaged(tx, store)?),
                        Some((
                            blobs::archived_count(tx, store)?,
                            archived_backups(tx, store)?,
                        )),
                    ),
                    None => (None, None),
                };
                Ok((
                    state,
                    housekeeping::last_run(tx, REPLICATION)?,
                    files_waiting,
                    damaged,
                    archived,
                ))
            }),
        );
        let (read, looked) = tokio::join!(read, look);
        let (state, replication, files_waiting, damaged, archived) = match read {
            Ok(Ok((state, replication, files_waiting, damaged, archived))) => {
                (Some(state), replication, files_waiting, damaged, archived)
            }
            Ok(Err(error)) => {
                tracing::warn!(%error, "The backup state did not read for health");
                (None, None, None, None, None)
            }
            Err(_) => {
                tracing::warn!("The backup state did not read for health in time");
                (None, None, None, None, None)
            }
        };
        let archived_files = archived.as_ref().map(|(files, _)| *files);
        let waiting = replication
            .as_ref()
            .and_then(|run| run.result.as_ref())
            .and_then(|result| result["remaining"].as_u64())
            .unwrap_or(0);
        // The store the destination holds is the one the store list reads its refusal from.
        let refusal = match &destination {
            Some(Destination::Bucket(s3)) => s3.refusal(),
            _ => None,
        };
        let trouble = destination.as_ref().and_then(|destination| {
            let refused = replication
                .as_ref()
                .filter(|run| run.failure.is_some())
                .and_then(|run| run.result.as_ref())
                .and_then(|result| refused_by(result, &destination.id(), refusal.is_some()));
            store_trouble(destination, looked, refused)
        });
        let unusable = match (&destination, &attachment) {
            (None, Some(Ok(attached))) => attached.trouble().map(|trouble| {
                let access = attached.folder_access();
                let fault = access.map_or(StoreFault::Unusable, StoreFault::of);
                (fault, trouble.to_string())
            }),
            (None, Some(Err(unsettled))) => Some((StoreFault::Unusable, unsettled.to_string())),
            _ => None,
        };
        let refused = refusal.is_some();
        let trouble = refusal
            .map(|error| (StoreFault::Unusable, error))
            .or(awaited)
            .or(unusable)
            .or(trouble);
        let fault = trouble.as_ref().map(|(fault, _)| *fault);
        let store_error = trouble.map(|(_, error)| error);
        let run_in_store = state
            .as_ref()
            .is_some_and(|state| state.failures > 0 && state.last_error_in_store);
        let turned_off = self.settings.live().get(BACKUP_INTERVAL_SECONDS) == 0;
        let failing = state.as_ref().is_none_or(|state| state.failures > 0);
        let incomplete = files_waiting.is_some_and(|waiting| waiting > 0);
        let damage = damaged.is_some_and(|damaged| damaged > 0)
            || archived_files.is_some_and(|files| files > 0);
        if refused {
            health.insert("reason".into(), "destination_unusable".into());
        } else if destination.is_some() && turned_off {
            health.insert("reason".into(), "turned_off".into());
        }
        let status = match (&destination, turned_off, failing, &store_error) {
            (None, _, _, Some(error)) => {
                health.insert("reason".into(), "destination_unusable".into());
                health.insert("store_error".into(), error.clone().into());
                "failing"
            }
            (None, ..) => {
                health.insert("reason".into(), "no_backup_destination".into());
                "off"
            }
            (Some(_), _, _, Some(_)) => "failing",
            (Some(_), ..) if damage => "failing",
            (Some(_), _, true, None) => "failing",
            (Some(_), true, false, None) => "off",
            (Some(_), false, false, None) if incomplete => "incomplete",
            (Some(_), false, false, None) => "ok",
        };
        health.insert("status".into(), status.into());
        if kind == Some("folder") {
            let access = fault.and_then(StoreFault::folder_access);
            health.insert("folder_access".into(), access.into());
        }
        if let Some(state) = state {
            health.insert("last_backup".into(), state.last_backup.into());
            health.insert("last_backup_at".into(), state.last_backup_at.into());
            health.insert("failures".into(), state.failures.into());
            health.insert("last_error".into(), state.last_error.into());
            health.insert("last_failed_at".into(), state.last_failed_at.into());
        }
        if destination.is_some() {
            health.insert("copies_waiting".into(), waiting.into());
            health.insert("last_backup_files_waiting".into(), files_waiting.into());
            health.insert("store_error".into(), store_error.into());
            health.insert("damaged_parts".into(), damaged.into());
            health.insert("archived_files".into(), archived_files.into());
            health.insert(
                "archived_backups".into(),
                archived.map(|(_, backups)| backups).into(),
            );
        }
        BackupHealth {
            report: Value::Object(health),
            fault,
            turned_off: named_destination && turned_off,
            run_in_store,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::app::blobs::upkeep::object_store_said;

    #[test]
    fn a_claim_that_waits_for_earlier_work_is_not_called_held_by_another_server() {
        use crate::app::blobs::disk::{self, Disk, Place};
        use crate::folder_lock::{lock_dir, open_dir};
        let root = tempfile::TempDir::new().unwrap();
        let folder = backup_folder::unmounted_at(root.path());
        let area = root.path().join("files").join("instance");
        std::fs::create_dir_all(&area).unwrap();
        let id = folder.files().id().to_string();
        std::fs::write(area.join(disk::PENDING), &id).unwrap();

        // The witness: another server's lock on the folder is held by that server.
        let server = lock_dir(open_dir(&area).unwrap()).ok().unwrap();
        let look = look_at(&folder);
        assert!(matches!(look, Look::Held(_)), "{look:?}");
        let destination = Destination::Folder(folder.clone());
        let (fault, _) = store_trouble(&destination, Some(Some(look)), None).unwrap();
        assert_eq!(fault, StoreFault::FolderHeld);
        drop(server);

        // Earlier work of this server holds it, and the store waits for that work.
        let work = Disk::open(&area, Place::BackupFiles, None).unwrap();
        let held = work.hold().unwrap();
        std::fs::remove_file(area.join(disk::MARKER)).unwrap();
        let waiting = Disk::unmounted(id, area, Place::BackupFiles);
        waiting.wait_for(work.let_go());
        folder.swap(waiting);
        let look = look_at(&folder);
        let Look::Waits(said) = &look else {
            panic!("{look:?}");
        };
        assert!(!said.contains("another Marfa server"), "{said}");
        let (fault, error) = store_trouble(&destination, Some(Some(look)), None).unwrap();
        assert_eq!(fault, StoreFault::FolderWaits, "{error}");
        drop(held);
    }

    #[test]
    fn a_refusal_by_another_store_is_not_the_destinations() {
        let result = json!({
            "copied": 0,
            "remaining": 2,
            "refused": { "blob-folder": "The blob folder did not take a copy: no room." },
        });
        assert_eq!(refused_by(&result, "bucket", false), None);
        assert_eq!(
            refused_by(&result, "blob-folder", false).as_deref(),
            Some("The blob folder did not take a copy: no room.")
        );
        assert_eq!(refused_by(&json!({ "copied": 1 }), "bucket", false), None);
    }

    #[test]
    fn a_refusal_by_the_address_rules_stands_only_while_the_store_is_refused() {
        use crate::app::blobs::upkeep::refused_by_address;
        use crate::app::outbound::store::Refused;
        let by_rules = refused_by_address(Refused::Credentials);
        let result = json!({
            "copied": 0,
            "remaining": 2,
            "refused": { "bucket": by_rules },
        });
        assert_eq!(
            refused_by(&result, "bucket", true).as_deref(),
            Some(&*by_rules)
        );
        assert_eq!(refused_by(&result, "bucket", false), None);
        // The witness: a refusal the address rules did not make stands with the record clear.
        let denied = format!(
            "The object store did not take a copy: {}",
            object_store_said(&std::io::Error::from(std::io::ErrorKind::PermissionDenied))
        );
        let result = json!({ "copied": 0, "remaining": 2, "refused": { "bucket": denied } });
        assert_eq!(
            refused_by(&result, "bucket", false).as_deref(),
            Some(&*denied)
        );
    }
}
