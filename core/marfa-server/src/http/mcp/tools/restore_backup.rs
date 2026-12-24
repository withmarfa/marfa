use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value, json};

use super::delete_connector::{CHANGED, changed_unpreviewable, stale};
use super::{Definition, step_up, text};
use crate::app::access::{Caller, Permission};
use crate::app::archive::restore::{NOT_RESTORED, Restoring};
use crate::app::backups::restore::{BackupPreview, restore_target};
use crate::app::faults::MCP_RESTORE_WAIT_LANE;
use crate::app::mcp::confirm::{self, Bound};
use crate::app::mcp::guard::{self, Guard, Halt};
use crate::app::mcp::restores::{Begun, Outcome as Finished, Watching};
use crate::app::refusal::Refusal;
use crate::app::{App, provenance};
use crate::http::mcp::results::{ANSWER_BUDGET_CHARS, Outcome, fit_list};

pub const NAME: &str = "marfa_restore_backup";

/// How long a confirmed call waits for its restore before it answers that the restore runs.
const WAIT: Duration = Duration::from_secs(25);

const KEPT_ROOM: usize = 4_000;
const ROOM: usize = ANSWER_BUDGET_CHARS - 6_000 - 3 * KEPT_ROOM;

const ADDS: &str = "A restore adds what this instance lacks and changes nothing it holds: an item, type, setting or file already here stays as it is.";
const PREVIEW_NEXT: &str = "Nothing has been restored. Show the person what the backup holds and what a restore adds, and ask them; only if they agree, call marfa_restore_backup again with the same instance_id, name and allow_missing_files, and confirm.";
const MISSING_NEXT: &str = "Nothing has been restored. The backup folder lacks files this backup names, listed in missing_files, so a restore with these arguments is refused. Ask the person to put them back in the backup folder, or, only if they agree to restore without them, preview again with allow_missing_files true.";
const LEFT_OUT: &str = "The files listed in missing_files are left out: their items are restored without their bytes, and blobs_missing names them in the answer.";
const RESTORED_NEXT: &str = "Restored. Tell the person what the restore added and skipped, which definitions types_kept and edge_types_kept say it kept here, which items links_taken says it left out, which files blobs_missing names, and what not_restored says they must set again.";
const RUNNING_NEXT: &str = "The restore is still running, and goes on without this call. Call marfa_restore_backup again with the same arguments and confirm to get its outcome.";
const REPEATED: &str = "This confirmation already restored the backup. This call changed nothing.";
const STALE: &str = "This confirmation does not hold for this backup. This call changed nothing. Preview again to get a new confirmation.";

pub fn definition() -> Definition {
    Definition {
        name: NAME,
        title: "Restore a backup",
        description: "Use to restore a backup that marfa_backups lists, by its instance_id and name. A restore adds what this instance lacks and changes nothing it holds. The first call only previews what the backup holds; show the person and ask. Only if they agree, call again with the same arguments and confirm. A confirmation works once, for this credential only, and needs a recent sign-in. A restore that outlasts the call answers status running: call again with confirm for its outcome.",
        input: json!({
            "type": "object",
            "properties": {
                "instance_id": { "type": "string", "minLength": 1,
                    "description": "The instance that took the backup, as marfa_backups lists it." },
                "name": { "type": "string", "minLength": 1,
                    "description": "The backup's name, as marfa_backups lists it." },
                "allow_missing_files": { "type": "boolean",
                    "description": "Restore without the files the backup folder lacks. False when left out." },
                "confirm": { "type": "string", "minLength": 1,
                    "description": "The confirm token from the preview, sent with the same arguments. Leave out to preview." },
            },
            "required": ["instance_id", "name"],
            "additionalProperties": false,
        }),
        output: json!({
            "type": "object",
            "properties": {
                "instance_id": { "type": "string" },
                "name": { "type": "string" },
                "created_at": { "type": ["string", "null"] },
                "written_by": { "type": ["string", "null"],
                    "description": "The server release that took the backup." },
                "size_bytes": { "type": "integer",
                    "description": "The backup's size: its manifest and every part it names." },
                "holds": { "type": "object",
                    "description": "How many of each kind of thing the backup holds." },
                "from_this_instance": { "type": "boolean" },
                "previous_instance": { "type": "object",
                    "description": "The instance that took the backup, where it is another." },
                "missing_files": { "type": "array", "items": { "type": "string" },
                    "description": "Files the backup names that neither this instance nor the backup folder holds whole." },
                "missing_files_left_out": { "type": "integer" },
                "types_kept": { "type": "array", "items": { "type": "string" },
                    "description": "Types this instance defines differently from the backup. A restore keeps the definition here." },
                "types_kept_left_out": { "type": "integer" },
                "edge_types_kept": { "type": "array", "items": { "type": "string" },
                    "description": "Edge types a restore leaves out, because an edge type here has the ID or one of the names." },
                "edge_types_kept_left_out": { "type": "integer" },
                "allow_missing_files": { "type": "boolean" },
                "adds": { "type": "string" },
                "not_restored": { "type": "array", "items": { "type": "object" } },
                "confirm": { "type": "string" },
                "expires_at": { "type": "string" },
                "status": { "type": "string", "enum": ["restored", "running"] },
                "restored": { "type": "boolean" },
                "backup": { "type": "object" },
                "blobs_missing": { "type": "array", "items": { "type": "string" },
                    "description": "Files the restore left out, whose items are restored without their bytes." },
                "blobs_missing_left_out": { "type": "integer" },
                "links_taken": { "type": "array", "items": { "type": "object" },
                    "description": "Items the restore left out because another item of the backup has their link: each item_id, and the item it is held_by." },
                "links_taken_left_out": { "type": "integer" },
                "already_done": { "type": "boolean" },
                "next": { "type": "string" },
            },
        }),
        annotations: json!({
            "readOnlyHint": false,
            "destructiveHint": true,
            "idempotentHint": false,
            "openWorldHint": true,
        }),
        meta: None,
    }
}

struct Asked {
    instance: String,
    name: String,
    whole: bool,
}

impl Asked {
    fn of(arguments: &Map<String, Value>) -> Asked {
        Asked {
            instance: text(arguments, "instance_id").unwrap_or_default(),
            name: text(arguments, "name").unwrap_or_default(),
            whole: !arguments
                .get("allow_missing_files")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        }
    }

    fn backup(&self) -> Value {
        json!({ "name": self.name, "instance_id": self.instance })
    }
}

fn body(
    app: &App,
    caller: &Caller,
    asked: &Asked,
    preview: BackupPreview,
) -> Result<Map<String, Value>, Refusal> {
    let token = guard::issue(
        &app.mcp.signer,
        NAME,
        caller,
        &restore_target(&preview.instance_id, &preview.name),
        &preview.digest(asked.whole),
        app.clock.now_ms(),
    )?;
    let holds: Map<String, Value> = preview
        .archive
        .iter()
        .filter(|(key, _)| key.ends_with("_count"))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    let mut body = Map::new();
    body.insert("instance_id".into(), preview.instance_id.clone().into());
    body.insert("name".into(), preview.name.clone().into());
    for key in ["created_at", "written_by"] {
        let value = preview.archive.get(key).cloned().unwrap_or(Value::Null);
        body.insert(key.into(), value);
    }
    body.insert("size_bytes".into(), preview.size_bytes.into());
    body.insert("holds".into(), Value::Object(holds));
    body.insert(
        "from_this_instance".into(),
        preview.previous_instance.is_none().into(),
    );
    if let Some(previous) = preview.previous_instance {
        body.insert("previous_instance".into(), previous);
    }
    let mut lacking = false;
    if let Some(missing) = preview.missing_files {
        lacking = !missing.is_empty();
        body.insert("missing_files".into(), missing.into());
    }
    body.insert("allow_missing_files".into(), (!asked.whole).into());
    body.insert("types_kept".into(), preview.types_kept.into());
    body.insert("edge_types_kept".into(), preview.edge_types_kept.into());
    body.insert("adds".into(), ADDS.into());
    body.insert(
        "not_restored".into(),
        NOT_RESTORED
            .iter()
            .map(|(kind, message)| json!({ "kind": kind, "message": message }))
            .collect(),
    );
    body.insert("confirm".into(), token.text.into());
    body.insert("expires_at".into(), token.expires_at.text().into());
    let next = match (lacking, asked.whole) {
        (true, true) => MISSING_NEXT.to_string(),
        (true, false) => format!("{PREVIEW_NEXT} {LEFT_OUT}"),
        (false, _) => PREVIEW_NEXT.to_string(),
    };
    body.insert("next".into(), next.into());
    fit(&mut body);
    Ok(body)
}

fn fit(answer: &mut Map<String, Value>) {
    for (key, room) in [
        ("missing_files", ROOM),
        ("blobs_missing", ROOM),
        ("types_kept", KEPT_ROOM),
        ("edge_types_kept", KEPT_ROOM),
        ("links_taken", KEPT_ROOM),
    ] {
        let Some(Value::Array(names)) = answer.get_mut(key) else {
            continue;
        };
        let (listed, left_out) = fit_list(std::mem::take(names), room);
        *names = listed;
        if left_out > 0 {
            answer.insert(format!("{key}_left_out"), left_out.into());
        }
    }
}

async fn preview(
    app: &Arc<App>,
    caller: &Caller,
    asked: &Asked,
) -> Result<Map<String, Value>, Refusal> {
    let started_at = app.clock.stamp();
    let preview = app
        .backup_restore_preview(caller, &started_at, &asked.instance, &asked.name)
        .await?;
    body(app, caller, asked, preview)
}

async fn halted(app: &Arc<App>, caller: &Caller, asked: &Asked, halt: Halt) -> Outcome {
    match halt {
        Halt::Stale => Err(stale(STALE, None)),
        Halt::Repeated { .. } => Ok(json!({
            "status": "restored",
            "restored": true,
            "already_done": true,
            "backup": asked.backup(),
            "next": REPEATED,
        })),
        Halt::Changed => match preview(app, caller, asked).await {
            Ok(body) => Err(stale(CHANGED, Some(body))),
            Err(refused) => Err(changed_unpreviewable(refused)),
        },
    }
}

/// The record key: one per credential and confirmation.
fn key(caller: &Caller, bound: &Bound) -> String {
    format!("{}\n{}", caller.credential_handle(), bound.signature)
}

fn wait(app: &App) -> Duration {
    app.faults
        .limit(MCP_RESTORE_WAIT_LANE)
        .and_then(|ms| u64::try_from(ms).ok())
        .map_or(WAIT, Duration::from_millis)
}

/// Waits at most the bound for `watching` to finish, never ending the restore it watches.
async fn waited(app: &App, mut watching: Watching) -> Option<Finished> {
    let finished = tokio::time::timeout(wait(app), watching.wait_for(Option::is_some)).await;
    match finished {
        Ok(Ok(outcome)) => outcome.clone(),
        // The restore's task was dropped without an outcome: a panic or a shutdown.
        Ok(Err(_)) => Some(Arc::new(Err(Refusal::internal(
            "a restore ended without an outcome",
        )))),
        Err(_) => None,
    }
}

/// A restore that did not finish is forgotten once told, so its unspent token can try again.
async fn answered(
    app: &Arc<App>,
    caller: &Caller,
    asked: &Asked,
    key: &str,
    watching: Watching,
    started: bool,
) -> Outcome {
    let Some(finished) = waited(app, watching.clone()).await else {
        return Ok(json!({
            "status": "running",
            "restored": false,
            "backup": asked.backup(),
            "next": RUNNING_NEXT,
        }));
    };
    match finished.as_ref() {
        Ok(Restoring::Done(answer)) => {
            let mut answer = answer.clone();
            if let Value::Object(members) = &mut answer {
                fit(members);
            }
            answer["status"] = "restored".into();
            answer["restored"] = true.into();
            if started {
                answer["next"] = RESTORED_NEXT.into();
            } else {
                answer["already_done"] = true.into();
                answer["next"] = REPEATED.into();
            }
            Ok(answer)
        }
        Ok(Restoring::Halted(halt)) => {
            app.mcp.restores.forget(key, &watching);
            halted(app, caller, asked, *halt).await
        }
        Err(refused) => {
            app.mcp.restores.forget(key, &watching);
            Err(step_up::refused(app, caller, refused.clone()).await)
        }
    }
}

pub async fn run(app: &Arc<App>, caller: &Caller, arguments: Map<String, Value>) -> Outcome {
    let asked = Asked::of(&arguments);
    let opened = app.clock.instant();
    let started_at = opened.text();
    if let Err(refused) = caller.require_step_up(Permission::BackupsManage, &started_at) {
        return Err(step_up::refused(app, caller, refused).await);
    }
    let Some(token) = text(&arguments, "confirm") else {
        return match preview(app, caller, &asked).await {
            Ok(body) => Ok(Value::Object(body)),
            Err(refused) => Err(step_up::refused(app, caller, refused).await),
        };
    };
    let Some(bound) = confirm::parse_bound(&token) else {
        return Err(stale(STALE, None));
    };
    let target = restore_target(&asked.instance, &asked.name);
    if !app
        .mcp
        .signer
        .holds_target(NAME, &caller.credential_handle(), &target, &bound)?
    {
        return Err(stale(STALE, None));
    }
    let key = key(caller, &bound);
    if let Some(watching) = app.mcp.restores.find(&key, app.clock.now_ms()) {
        return answered(app, caller, &asked, &key, watching, false).await;
    }
    let expires_at_ms = bound.expires_at_ms;
    let guard = Guard::new(NAME, app.mcp.signer.clone(), caller, target, bound).opened_at(opened);
    let (peeked, now) = (guard.clone(), app.clock.instant());
    if let Some(halt) = app.db.read(move |tx| peeked.peek(tx, now)).await? {
        return halted(app, caller, &asked, halt).await;
    }
    let sender = match app
        .mcp
        .restores
        .begin(&key, expires_at_ms, app.clock.now_ms())
    {
        Begun::Running(watching) => {
            return answered(app, caller, &asked, &key, watching, false).await;
        }
        Begun::Started(sender) => sender,
    };
    let watching = sender.subscribe();
    let (restoring, by, held) = (app.clone(), caller.clone(), key.clone());
    let (instance, name, whole) = (asked.instance.clone(), asked.name.clone(), asked.whole);
    tokio::spawn(provenance::carried(async move {
        let outcome = restoring
            .restore_backup(&by, started_at, &instance, &name, whole, Some(guard))
            .await;
        restoring
            .mcp
            .restores
            .finished(&held, restoring.clock.now_ms());
        sender.send_replace(Some(Arc::new(outcome)));
    }));
    answered(app, caller, &asked, &key, watching, true).await
}
