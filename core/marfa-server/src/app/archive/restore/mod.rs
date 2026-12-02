//! The restore places file bytes before committing the archive to the database.

pub mod intake;
mod untar;
mod write;

use std::collections::HashSet;
use std::sync::Arc;

use bytes::Bytes;
use marfa_rules::schema::Obj;
use rusqlite::Transaction;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::checks;
use crate::app::App;
use crate::app::access::{Caller, Permission};
use crate::app::backups::wording::{counted, first_ten};
use crate::app::blobs::Kept;
use crate::app::blobs::restore::{self as blobs, Named, Sealed};
use crate::app::catalog::{self, Catalog, Snapshot};
use crate::app::faults::HOLD_RESTORE_SETTINGS;
use crate::app::refusal::{Code, Refusal, Result};
use crate::app::{connector_settings, edge_types, plugins, stored, types};
use crate::app::{provenance, restore_running};
use crate::db::Write;
use crate::settings::registry;
use intake::{Intake, Received, Registrations};
use write::{Archive, Commit};

/// What an archive never holds, each with the kind a client reads and what the owner does.
pub const NOT_RESTORED: [(&str, &str); 9] = [
    (
        "sign_in",
        "The owner's sign-in is not restored. Sign in again on this instance.",
    ),
    (
        "keys",
        "Keys are not restored. Make new keys on this instance.",
    ),
    (
        "apps",
        "Apps are not restored. Each app signs in again and is approved again.",
    ),
    ("webhooks", "Webhooks are not restored. Make them again."),
    (
        "inbound_endpoints",
        "Inbound endpoints are not restored, and the addresses other services hold for them no longer work. Make each endpoint again and give its sender the new address.",
    ),
    (
        "connector_keys",
        "A connector's state and agreements are restored but not its key. Give each connector a new key.",
    ),
    (
        "addresses",
        "The instance's addresses are not restored. Set them on this instance.",
    ),
    (
        "name",
        "The instance's name is not restored. Set it on this instance.",
    ),
    ("logs", "The audit log and the event log are not restored."),
];
/// What the writer of an archive could not read and so left out, each with what the owner does.
const UNREADABLE: [(&str, &str); 1] = [(
    "enforcement",
    "The instance that wrote this archive could not read its enforcement settings, so the archive does not hold them. Set strict mode, the source allowlist and the source filter on this instance.",
)];
const QUEUED: usize = 8;

/// The secrets telemetry sends with, which an archive names without their values.
const TELEMETRY_SECRETS: [&str; 10] = [
    registry::OTEL_EXPORTER_OTLP_ENDPOINT.entry.key,
    registry::OTEL_EXPORTER_OTLP_TRACES_ENDPOINT.entry.key,
    registry::OTEL_EXPORTER_OTLP_LOGS_ENDPOINT.entry.key,
    registry::OTEL_EXPORTER_OTLP_METRICS_ENDPOINT.entry.key,
    registry::OTEL_EXPORTER_OTLP_HEADERS.entry.key,
    registry::OTEL_EXPORTER_OTLP_TRACES_HEADERS.entry.key,
    registry::OTEL_EXPORTER_OTLP_LOGS_HEADERS.entry.key,
    registry::OTEL_EXPORTER_OTLP_METRICS_HEADERS.entry.key,
    registry::POSTHOG_HOST.entry.key,
    registry::POSTHOG_PROJECT_TOKEN.entry.key,
];

/// The note naming the telemetry secrets a restore left to set again.
fn telemetry_note(secrets_to_set: &Value) -> Option<Value> {
    let keys: Vec<&str> = secrets_to_set
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .filter(|key| TELEMETRY_SECRETS.contains(key))
        .collect();
    (!keys.is_empty()).then(|| {
        json!({
            "kind": "telemetry",
            "message": format!(
                "Telemetry settings are not restored: the archive names {} without their values. \
                 Traces, log records, metrics and fault reports that need them stay off until you set them \
                 again.",
                keys.join(", ")
            ),
        })
    })
}

/// The instance that wrote an archive, and where the backup destination in use keeps what it
/// wrote. Nothing here is known to be unused: that instance may still run, or be restored again.
fn previous_instance(kept_here: Option<Kept>, id: &str) -> Value {
    const WHEN: &str =
        "Delete them only once that instance no longer runs and nothing else restores from them.";
    let (destination, kept, message) = match kept_here {
        Some(Kept::Bucket { prefix, .. }) => {
            let kept: Vec<String> = [crate::app::backups::FOLDER, crate::app::backups::PARTS]
                .iter()
                .map(|folder| format!("{prefix}/{folder}/{id}"))
                .collect();
            let message = format!(
                "Instance {id} wrote this archive. If it took backups to this object store, they \
                 are under {} and {}. {WHEN} The file copies under {}/{}/ are shared with this \
                 instance, so keep them.",
                kept[0],
                kept[1],
                prefix,
                crate::app::blobs::s3::BLOBS,
            );
            (json!("bucket"), kept, message)
        }
        Some(Kept::Folder(_)) => {
            use crate::app::blobs::folder::{BACKUPS, FILES, PARTS};
            let kept = vec![
                format!("{BACKUPS}/{id}"),
                format!("{PARTS}/{id}"),
                format!("{FILES}/{id}"),
            ];
            let message = format!(
                "Instance {id} wrote this archive. If it took backups to this backup folder, its \
                 backups, their parts and its file copies are in {}, {} and {}. {WHEN}",
                kept[0], kept[1], kept[2],
            );
            (json!("folder"), kept, message)
        }
        None => (
            Value::Null,
            Vec::new(),
            format!(
                "Instance {id} wrote this archive. This instance has no backup destination, so \
                 the places that instance keeps its backups are not known here. {WHEN}"
            ),
        ),
    };
    json!({
        "instance_id": id,
        "destination": destination,
        "kept_by_previous_instance": kept,
        "message": message,
    })
}
pub(crate) fn conflicting(ids: Vec<String>) -> Refusal {
    Refusal::new(
        Code::Conflict,
        format!(
            "The archive registers {} this instance holds differently: {}",
            ids.len(),
            ids.join(", ")
        ),
    )
    .with_detail("conflicting_ids", ids)
}

/// Refuses a restore of a backup that names files neither this instance nor `kept`, where the
/// backups were read from, holds whole. Of `lacking`, `archived` are held there in an archived
/// storage class, which no read answers until it is restored.
pub(crate) fn files_missing(
    lacking: Vec<String>,
    archived: Vec<String>,
    kept: Option<&Kept>,
) -> Refusal {
    let absent: Vec<String> = lacking
        .iter()
        .filter(|hash| !archived.contains(hash))
        .cloned()
        .collect();
    let (held_by, remedy) = match kept {
        Some(Kept::Bucket { .. }) => ("the object store", "Restore an earlier backup"),
        _ => ("the backup folder", "Put them back in the backup folder"),
    };
    let leave_out = "restore the backup with `marfa backups restore --allow-missing-files` to leave \
                     them out";
    let restore_there = format!(
        "{} archived by the object store, and must be restored there before a restore can read {}: \
         {}.",
        counted(archived.len(), "file is", "files are"),
        if archived.len() == 1 { "it" } else { "them" },
        first_ten(&archived),
    );
    let message = if absent.is_empty() {
        let count = counted(archived.len(), "file", "files");
        format!(
            "Nothing was restored: the backup names {count} that {held_by} keeps archived: {}. \
             Restore {} there first and try again, or {leave_out}.",
            first_ten(&archived),
            if archived.len() == 1 { "it" } else { "them" },
        )
    } else {
        let count = counted(absent.len(), "file", "files");
        let mut message = format!(
            "Nothing was restored: the backup names {count} that neither this instance nor \
             {held_by} holds whole: {}. {remedy}, or {leave_out}.",
            first_ten(&absent),
        );
        if !archived.is_empty() {
            message.push(' ');
            message.push_str(&restore_there);
        }
        message
    };
    let refusal =
        Refusal::new(Code::BackupFilesMissing, message).with_detail("missing_blobs", lacking);
    if archived.is_empty() {
        refusal
    } else {
        refusal.with_detail("archived_blobs", archived)
    }
}

/// A restore's body arriving: its parts go to a blocking thread that reads them in order.
pub struct Receiving {
    parts: Option<mpsc::Sender<Bytes>>,
    reading: JoinHandle<Result<Received>>,
}

impl Receiving {
    /// Hands on a part of the body; a refusal the reader has made comes back here.
    pub async fn push(&mut self, bytes: Bytes) -> Result<()> {
        let Some(parts) = &self.parts else {
            return Err(Refusal::internal("a restore's body arrived after its end"));
        };
        if parts.send(bytes).await.is_ok() {
            return Ok(());
        }
        self.parts = None;
        match (&mut self.reading).await {
            Ok(Err(refusal)) => Err(refusal),
            Ok(Ok(_)) => Err(Refusal::internal("a restore's reader ended early")),
            Err(error) => Err(Refusal::internal(&format!(
                "a restore's reader stopped: {error}"
            ))),
        }
    }

    /// Gives up on the body, and answers once its spool is gone.
    pub async fn abandon(mut self) {
        self.parts = None;
        let _ = (&mut self.reading).await;
    }

    /// Ends the body and answers what was read.
    pub async fn finish(mut self) -> Result<Received> {
        self.parts = None;
        (&mut self.reading)
            .await
            .map_err(|error| Refusal::internal(&format!("a restore's reader stopped: {error}")))?
    }
}

fn plan_registered(
    before: &Catalog,
    types: &[types::write::Archived],
    edge_types: &[Obj],
) -> Result<(types::write::Restoring, edge_types::Restoring)> {
    let types_plan = types::write::plan_restored(before, types)?;
    let edges_plan = edge_types::plan_restored(before, edge_types)?;
    let conflicts: Vec<String> = types_plan
        .conflicts
        .iter()
        .chain(&edges_plan.conflicts)
        .cloned()
        .collect();
    if !conflicts.is_empty() {
        return Err(conflicting(conflicts));
    }
    Ok((types_plan, edges_plan))
}

/// Shares the registration checks before file placement and inside the restore write.
fn judge(
    tx: &Transaction<'_>,
    app: &App,
    caller: &Caller,
    registrations: &Registrations,
    at: &str,
) -> Result<(Arc<Catalog>, types::write::Restoring, edge_types::Restoring)> {
    caller.require_settings_restore(&stored::restoring(
        tx,
        app,
        &registrations.settings,
        &registrations.secrets,
        registrations.enforcement.as_ref(),
    )?)?;
    let (connected, named) = connector_settings::restoring(
        tx,
        &registrations.connector_settings,
        &registrations.plugins,
    )?;
    caller.require_connector_restore(&connected, &named, &registrations.mapped())?;
    let before = catalog::current(&app.catalog_handle(), tx, Snapshot::Pending)?;
    let definitions: Vec<Obj> = registrations
        .types
        .iter()
        .filter_map(|held| held.definition.as_object().cloned())
        .collect();
    plugins::judge_restored(&before, &definitions, &registrations.plugins)?;
    let (types_plan, edges_plan) =
        plan_registered(&before, &registrations.types, &registrations.edge_types)?;
    caller.require_restored_vendors(tx, types_plan.ids())?;
    types_plan.require_guidance(caller, at)?;
    Ok((before, types_plan, edges_plan))
}

/// What a restore reads of the archive before it places a file.
struct Known {
    /// The files the archive names that no entry carried.
    absent: Vec<Named>,
    /// The files a whole restore must find: those the archive's instance held.
    needed: HashSet<String>,
    /// The instance that wrote the archive, when it is not this one.
    previous: Option<String>,
    /// What the instance that wrote the archive could not read.
    unreadable: Vec<String>,
}

impl Known {
    fn of(app: &App, received: &Received, whole: bool) -> Known {
        let absent = received.absent();
        let previous = received
            .manifest
            .instance_id
            .clone()
            .filter(|id| *id != app.instance_id);
        let unreadable = received.manifest.unreadable.clone();
        let needed: HashSet<String> = if whole {
            received.manifest.held_files()
        } else {
            HashSet::new()
        };
        Known {
            absent,
            needed,
            previous,
            unreadable,
        }
    }
}

impl App {
    /// Refuses a declared size the volume has no room for.
    pub async fn begin_restore(&self, declared: Option<u64>) -> Result<Receiving> {
        self.restore_room(declared.unwrap_or(0)).await?;
        let cache = self.catalog_handle();
        let committed = self
            .db
            .read(move |tx| catalog::current(&cache, tx, Snapshot::Committed))
            .await?;
        let spool = self.restore_spool();
        let (cap, line_cap) = (self.bulk_cap(), self.archive_line_cap());
        let (parts, mut arriving) = mpsc::channel::<Bytes>(QUEUED);
        let reading = tokio::task::spawn_blocking(move || {
            let mut intake = Intake::new(spool, committed, cap, line_cap)?;
            while let Some(part) = arriving.blocking_recv() {
                intake.push(&part)?;
            }
            intake.finish()
        });
        Ok(Receiving {
            parts: Some(parts),
            reading,
        })
    }

    /// A whole restore requires every file the archive records as held.
    pub async fn restore(
        self: &Arc<App>,
        caller: &Caller,
        started_at: String,
        received: Received,
        whole: bool,
        kept_here: Option<Kept>,
    ) -> Result<Value> {
        caller.require_step_up(Permission::BackupsManage, &started_at)?;
        let holding = self.db.hold_writes(restore_running::refusal())?;
        let permit = holding.permit();
        let app = self.clone();
        let caller = caller.clone();
        let task = async move {
            let Known {
                absent,
                needed,
                previous,
                unreadable,
            } = Known::of(&app, &received, whole);
            let (archive, carried) = Archive::split(received);
            app.judge_before_placing(&caller, &archive.registrations, &started_at)
                .await?;
            let placed = app
                .place_files(carried, absent, &needed, kept_here.as_ref())
                .await?;
            let commit = Commit::new(&app, started_at, archive, &placed);
            let written = app
                .write(&caller, "restore_archive", move |unit| commit.write(unit))
                .await;
            drop(placed);
            drop(holding);
            let (answer, staged) = written?;
            Ok(app
                .finish_restore(answer, staged, &unreadable, previous, kept_here)
                .await)
        };
        tokio::spawn(provenance::carried(permit.run(task)))
            .await
            .map_err(|error| Refusal::internal(&format!("a restore did not finish: {error}")))?
    }

    /// Judges the archive's registrations on the writer, before any file is placed.
    async fn judge_before_placing(
        self: &Arc<App>,
        caller: &Caller,
        registrations: &Arc<Registrations>,
        started_at: &str,
    ) -> Result<()> {
        let judging = (self.clone(), caller.clone(), registrations.clone());
        self.faults.hold(HOLD_RESTORE_SETTINGS, None).await;
        let judged_at = started_at.to_string();
        // On the writer, so every write admitted before the hold has landed.
        self.db
            .write(Write::own().unsynced(), move |tx| {
                let (app, caller, registrations) = judging;
                let caller = caller.current(tx, &app.clock.stamp())?;
                judge(tx, &app, &caller, &registrations, &judged_at).map(drop)
            })
            .await?;
        Ok(())
    }

    /// Places the archive's files, refusing a whole restore that lacks a file the archive records
    /// as held.
    async fn place_files(
        &self,
        carried: Vec<(Sealed, String)>,
        absent: Vec<Named>,
        needed: &HashSet<String>,
        kept_here: Option<&Kept>,
    ) -> Result<blobs::Placed> {
        let placed = self.place_restored(carried, absent).await?;
        let lacking: Vec<String> = placed
            .missing
            .iter()
            .filter(|hash| needed.contains(*hash))
            .cloned()
            .collect();
        if !lacking.is_empty() {
            let archived = placed
                .archived
                .iter()
                .filter(|hash| lacking.contains(hash))
                .cloned()
                .collect();
            return Err(files_missing(lacking, archived, kept_here));
        }
        Ok(placed)
    }

    /// What a restore does once its write has committed: the settings and catalog it changed take
    /// effect, and the answer lists what the archive does not restore.
    async fn finish_restore(
        self: &Arc<App>,
        mut answer: Value,
        staged: Option<stored::Staged>,
        unreadable: &[String],
        previous: Option<String>,
        kept_here: Option<Kept>,
    ) -> Value {
        let emptying = self.clone();
        tokio::spawn(async move { emptying.db.empty_log().await });
        if let Some(staged) = staged {
            staged.publish(self);
        }
        self.publish_catalog().await;
        answer["not_restored"] = NOT_RESTORED
            .iter()
            .chain(
                UNREADABLE
                    .iter()
                    .filter(|(kind, _)| unreadable.iter().any(|named| named == kind)),
            )
            .map(|(kind, message)| json!({ "kind": kind, "message": message }))
            .chain(telemetry_note(&answer["secrets_to_set"]))
            .collect();
        if let Some(id) = previous {
            answer["previous_instance"] = previous_instance(kept_here, &id);
        }
        answer
    }
}
