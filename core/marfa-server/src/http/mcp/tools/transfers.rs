use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use serde_json::{Map, Value, json};
use tokio::time::{Instant, timeout_at};

use super::{Definition, item_id, text};
use crate::app::App;
use crate::app::access::{AdminTask, Caller};
use crate::app::refusal::Refusal;
use crate::app::transfers::{self, Job};
use crate::http::mcp::results::{ANSWER_BUDGET_CHARS, Outcome, Stop, fit_list, json_length};
use crate::http::transfers::{ask_of, pull_of};

pub const IMPORT_NAME: &str = "marfa_import";
pub const TRANSFER_NAME: &str = "marfa_transfer";
pub const EXPORT_NAME: &str = "marfa_export";

const WAIT: Duration = Duration::from_secs(15);
const LISTS: [&str; 10] = [
    "columns",
    "column_hints",
    "samples",
    "records",
    "refused",
    "changed_since_preview",
    "failed",
    "unsettled",
    "links_not_written",
    "undeclared_names",
];
const UNDO_LISTS: [&str; 6] = [
    "row_batches",
    "created_items",
    "changed_items",
    "added_links",
    "moved_links",
    "removed_links",
];

fn string(description: &str) -> Value {
    json!({ "type": "string", "minLength": 1, "description": description })
}

fn strings(description: &str) -> Value {
    json!({ "type": "object", "additionalProperties": { "type": "string" }, "description": description })
}

fn output() -> Value {
    json!({
        "type": "object",
        "properties": {
            "transfer": { "type": "object" },
            "data": { "type": "array", "items": { "type": "object" } },
            "file": { "type": "object" },
            "next": { "type": "string" },
        },
    })
}

pub fn import_definition() -> Definition {
    Definition {
        name: IMPORT_NAME,
        title: "Preview a spreadsheet import",
        description: "Use to import a spreadsheet or data file as items of one type, as the rows of a table, or into a new table. It saves nothing: it reads the file and returns a preview and a transfer ID. Show the person the preview and ask before you call marfa_transfer with action confirm.",
        input: json!({
            "type": "object",
            "properties": {
                "content": string("The file's text, for csv, tsv, json or jsonl, read as UTF-8. The whole call must fit the server's request limit, 1 MiB unless the owner changed it: send a larger file as a blob. Send this or blob, not both."),
                "blob": string("The hash of an uploaded file, as POST /blobs returns it, such as sha256:9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08. Needed for a workbook. Send this or content."),
                "format": { "type": "string", "enum": ["csv", "tsv", "json", "jsonl", "xlsx"],
                    "description": "The file's format." },
                "sheet": string("The sheet of a workbook to read. A workbook with several sheets needs it."),
                "encoding": string("The text encoding of a text file sent as a blob, such as windows-1252. UTF-8 when left out. It applies to a blob only: a call that sends content and encoding is refused."),
                "type": string("The ID of the type the items have. Name type and name to import items."),
                "name": string("The import's name, which keeps its items apart from other imports. Needed with type."),
                "item": string("The ID of the item that holds a table. Name item and table to import into a table."),
                "table": string("The name of the table. Needed with item."),
                "new_table": string("The title of a new table made from the file."),
                "map": strings("Where a header of the file goes, as header and field or column name."),
                "skip": { "type": "array", "items": { "type": "string" },
                    "description": "Headers of the file to leave out." },
                "match_key": string("The header whose value identifies a record, so that importing again changes only what differs."),
                "match_id": string("The header whose value is the ID of the item or row to write."),
                "kinds": strings("The kind of each column of a new table, as header and kind."),
                "blanks": { "type": "string", "enum": ["keep", "clear"],
                    "description": "What a blank cell does: keep leaves the value Marfa holds, clear removes it. keep when left out." },
                "date_formats": strings("The date layout of a header, as header and layout, such as DD/MM/YYYY."),
                "time_zone": string("The IANA time zone for dates and times with no zone or offset, such as Europe/London. Without it such a record is refused."),
                "links": { "type": "array", "items": { "type": "string" },
                    "description": "A link to write from each item, as HEADER=EDGE_TYPE:TARGET. Only an import of items takes it." },
            },
            "required": ["format"],
            "additionalProperties": false,
        }),
        output: output(),
        annotations: json!({
            "readOnlyHint": false,
            "destructiveHint": false,
            "idempotentHint": false,
            "openWorldHint": false,
        }),
        meta: None,
    }
}

pub fn transfer_definition() -> Definition {
    Definition {
        name: TRANSFER_NAME,
        title: "List, read, confirm or cancel a transfer",
        description: "Use to list your open transfers, to read an import or export by its transfer ID, to confirm a previewed import so it writes what the preview showed, or to cancel a transfer. Confirm only after the person has seen the preview and agreed. A transfer that ended as failed or expired is answered as an error that still carries the transfer and its ID. A credential that holds instance.maintain may also list and cancel transfers it did not start. It reads and confirms only its own.",
        input: json!({
            "type": "object",
            "properties": {
                "id": string("The transfer's ID. Needed for read, confirm and cancel; list takes none."),
                "action": { "type": "string", "enum": ["list", "read", "confirm", "cancel"],
                    "description": "read when left out. list answers the transfers still open: queued, reading, previewed or writing. confirm writes a previewed import and can overwrite what exists. cancel stops the transfer; what it saved stands." },
            },
            "additionalProperties": false,
        }),
        output: output(),
        annotations: json!({
            "readOnlyHint": false,
            "destructiveHint": true,
            "idempotentHint": false,
            "openWorldHint": false,
        }),
        meta: None,
    }
}

pub fn export_definition() -> Definition {
    Definition {
        name: EXPORT_NAME,
        title: "Export items or rows as a file",
        description: "Use to write items or the rows of a table as csv, tsv, json or jsonl. A file that fits in this answer comes back in it. A larger one stays with the transfer, and the answer says how to read it.",
        input: json!({
            "type": "object",
            "properties": {
                "format": { "type": "string", "enum": ["csv", "tsv", "json", "jsonl"],
                    "description": "The file's format." },
                "type": string("The ID of the type whose items to write. Alone or with filter it selects items; with view it names the view's type."),
                "filter": string("A filter expression, as marfa_find takes. Only the items it matches are written. Send it with type, or alone when every item it matches is of one type; a filter that reaches several types ends the export as failed."),
                "time_zone": string("The person's IANA time zone, such as Europe/Paris, for dates relative to today in filter or in the view's filter. UTC when left out. Not for the rows of a table."),
                "view": string("The ID of a saved view, whose items are written in its order."),
                "item": string("The ID of an item that holds a table. Send it with table."),
                "table": string("The name of the table whose rows to write."),
                "guard_formulas": { "type": "boolean",
                    "description": "true puts an apostrophe before each cell a spreadsheet may run as a formula. For csv and tsv only." },
            },
            "required": ["format"],
            "additionalProperties": false,
        }),
        output: output(),
        annotations: json!({
            "readOnlyHint": false,
            "destructiveHint": false,
            "idempotentHint": false,
            "openWorldHint": false,
        }),
        meta: None,
    }
}

fn phase_of(transfer: &Value) -> &str {
    transfer
        .get("phase")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

fn id_of(transfer: &Value) -> &str {
    transfer
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
}

fn ended(phase: &str) -> bool {
    matches!(phase, "completed" | "failed" | "canceled" | "expired")
}

fn started(phase: &str) -> bool {
    phase == "previewed" || ended(phase)
}

fn lost(refusal: Refusal, id: &str) -> Stop {
    Stop::refused(refusal)
        .wrote(true)
        .with("transfer_id", id)
        .with(
            "hint",
            format!(
                "Transfer {id} was started and may still be running. Call marfa_transfer with id {id} to see it, or with action list to see your open transfers."
            ),
        )
}

fn not_found_hint(caller: &Caller) -> &'static str {
    if caller.may_do(AdminTask::Maintain) {
        "This credential reads and confirms only the transfers it started, and may cancel any. Call marfa_transfer with action list to see which open transfers are its own."
    } else {
        "No transfer of this credential has this ID, or Marfa has removed it. Call marfa_transfer with action list to see your open transfers."
    }
}

fn refused(refusal: Refusal, caller: &Caller, id: &str) -> Stop {
    let missing = refusal.code.wire() == "transfer_not_found";
    let stop = Stop::refused(refusal).with("transfer_id", id);
    if missing {
        stop.with("hint", not_found_hint(caller))
    } else {
        stop
    }
}

async fn wait_for(
    app: &Arc<App>,
    caller: &Caller,
    id: &str,
    done: fn(&str) -> bool,
) -> Result<Value, Refusal> {
    let until = Instant::now() + WAIT;
    let mut changes = app.transfers.changes();
    loop {
        changes.borrow_and_update();
        let transfer = transfers::read(app, caller, id.to_string()).await?;
        if done(phase_of(&transfer)) || app.transfers.stopping() {
            return Ok(transfer);
        }
        if !matches!(timeout_at(until, changes.changed()).await, Ok(Ok(()))) {
            return Ok(transfer);
        }
    }
}

fn cap_lists(held: &mut Map<String, Value>, names: &[&str], room: usize) {
    for name in names {
        let Some(Value::Array(entries)) = held.get_mut(*name) else {
            continue;
        };
        let (kept, left_out) = fit_list(std::mem::take(entries), room);
        *entries = kept;
        if left_out > 0 {
            held.insert(format!("{name}_left_out"), left_out.into());
        }
    }
}

fn trimmed(mut transfer: Value) -> Value {
    let room = ANSWER_BUDGET_CHARS / (2 * LISTS.len() + UNDO_LISTS.len());
    for part in ["preview", "report"] {
        let Some(Value::Object(held)) = transfer.get_mut(part) else {
            continue;
        };
        cap_lists(held, &LISTS, room);
        if let Some(Value::Object(undo)) = held.get_mut("undo") {
            cap_lists(undo, &UNDO_LISTS, room);
        }
    }
    transfer
}

fn failed_next(transfer: &Value) -> String {
    let id = id_of(transfer);
    if phase_of(transfer) == "expired" {
        return format!(
            "Transfer {id} expired: nobody read its preview for 30 minutes, so Marfa dropped it. Nothing was saved."
        );
    }
    let error = transfer
        .pointer("/error/message")
        .and_then(Value::as_str)
        .unwrap_or("it stopped");
    format!("Transfer {id} failed: {}.", error.trim_end_matches('.'))
}

fn completed_next(id: &str) -> String {
    format!(
        "The import ended. The report says what was created, updated, left unchanged or refused, and undo says how to take it back. A long undo is cut short here, with a count of what was left out: read the whole of it with GET /transfers/{id}, or marfa transfers show {id}."
    )
}

fn import_next(transfer: &Value) -> String {
    let id = id_of(transfer);
    let withheld = transfer.get("withheld").and_then(Value::as_bool) == Some(true);
    match phase_of(transfer) {
        "previewed" if withheld => format!(
            "Nothing has been saved. Marfa withheld the preview because this credential may no longer read what it holds. Do not confirm it: call marfa_transfer with id {id} and action cancel to drop it."
        ),
        "previewed" => format!(
            "Nothing has been saved. Show the person the preview and ask before you confirm: call marfa_transfer with id {id} and action confirm to write it, or action cancel to drop it. To preview again with other options, cancel this one first: an instance holds only a few open transfers. A preview that nobody reads for 30 minutes expires."
        ),
        "queued" | "reading" => format!(
            "Marfa is still reading the file. Call marfa_transfer with id {id} to see the preview. If you lose this ID, call marfa_transfer with action list before you start again."
        ),
        "canceled" => {
            format!("Transfer {id} was canceled before it was previewed. Nothing was saved.")
        }
        _ => format!(
            "{} Nothing was saved from the preview.",
            failed_next(transfer)
        ),
    }
}

fn settle(transfer: Value, next: String) -> Outcome {
    let code = match phase_of(&transfer) {
        "failed" => "transfer_failed",
        "expired" => "transfer_expired",
        _ => return Ok(json!({ "transfer": trimmed(transfer), "next": next })),
    };
    Err(Stop::coded(code, next)
        .with("transfer_id", id_of(&transfer))
        .with("transfer", trimmed(transfer)))
}

fn cancel_next(transfer: &Value) -> String {
    let id = id_of(transfer);
    let not_yours = transfer.get("yours").and_then(Value::as_bool) == Some(false);
    let saved = transfer.pointer("/report/saved").and_then(Value::as_bool) == Some(true);
    let kind = transfer.get("kind").and_then(Value::as_str);
    match (phase_of(transfer), kind) {
        ("canceled", _) if not_yours => format!(
            "Transfer {id} is canceled. This credential did not start it and cannot read its report, so it cannot say what the transfer saved before it stopped."
        ),
        ("canceled", Some("export")) => {
            format!("Export {id} is canceled. No file was kept.")
        }
        ("canceled", _) if saved => format!(
            "Import {id} is canceled. What it saved before then stands, and the report says what was not attempted."
        ),
        ("canceled", _) => format!("Import {id} is canceled. Nothing was saved."),
        ("completed", _) => format!("Transfer {id} had already completed, so nothing was stopped."),
        ("failed", _) => format!(
            "Transfer {id} had already failed, so nothing was stopped. {}",
            failed_next(transfer)
        ),
        ("expired", _) => {
            format!("Transfer {id} had already expired, so nothing was stopped. Nothing was saved.")
        }
        (phase @ ("reading" | "writing"), _) => format!(
            "Transfer {id} is {phase} and is stopping. What it has saved so far stands. Call marfa_transfer with id {id} to see where it ended."
        ),
        (phase, _) => format!(
            "Transfer {id} is {phase}. Call marfa_transfer with id {id} to see where it is."
        ),
    }
}

async fn started_id(app: &Arc<App>, caller: &Caller, job: Job) -> Result<String, Stop> {
    let (_, body) = transfers::queue(app, caller, job, None).await?;
    let started_as: Value = serde_json::from_str(&body)
        .map_err(|_| Stop::refused(Refusal::internal("a transfer answer did not read")))?;
    Ok(id_of(&started_as).to_string())
}

pub async fn import(app: &Arc<App>, caller: &Caller, arguments: Map<String, Value>) -> Outcome {
    let mut ask = ask_of(&arguments)?;
    ask.confirm = false;
    let id = started_id(app, caller, Job::Import(Box::new(ask))).await?;
    let transfer = wait_for(app, caller, &id, started)
        .await
        .map_err(|refusal| lost(refusal, &id))?;
    let next = import_next(&transfer);
    settle(transfer, next)
}

async fn open(app: &Arc<App>, caller: &Caller) -> Outcome {
    let listed = transfers::list(app, caller).await?;
    let data = listed.get("data").cloned().unwrap_or_else(|| json!([]));
    let next = if data.as_array().is_some_and(Vec::is_empty) {
        "No transfer is open. A transfer that has ended is not listed: read it with its ID, while Marfa keeps it."
    } else {
        "Each entry is an open transfer: read it, confirm a previewed import or cancel one with its id. A transfer that has ended is not listed. yours says whether this credential started it: it reads and confirms only its own."
    };
    Ok(json!({ "data": data, "next": next }))
}

pub async fn transfer(app: &Arc<App>, caller: &Caller, arguments: Map<String, Value>) -> Outcome {
    let action = text(&arguments, "action").unwrap_or_else(|| "read".into());
    if action == "list" {
        if arguments.contains_key("id") {
            return Err(Stop::invalid(
                "action list takes no id: it lists every transfer of yours that is still open.",
            ));
        }
        return open(app, caller).await;
    }
    let Some(id) = text(&arguments, "id") else {
        return Err(Stop::invalid(
            "Name the transfer's id, or call with action list to see your open transfers.",
        ));
    };
    item_id(&id)?;
    match action.as_str() {
        "confirm" => {
            transfers::confirm(app, caller, id.clone())
                .await
                .map_err(|refusal| refused(refusal, caller, &id))?;
            let transfer = wait_for(app, caller, &id, ended)
                .await
                .map_err(|refusal| lost(refusal, &id))?;
            let next = match phase_of(&transfer) {
                "completed" => completed_next(&id),
                phase if ended(phase) => failed_next(&transfer),
                _ => format!(
                    "It is still writing. Call marfa_transfer with id {id} to see how it is going."
                ),
            };
            settle(transfer, next)
        }
        "cancel" => {
            let transfer = transfers::cancel(app, caller, id.clone())
                .await
                .map_err(|refusal| refused(refusal, caller, &id))?;
            let next = cancel_next(&transfer);
            Ok(json!({ "transfer": trimmed(transfer), "next": next }))
        }
        _ => {
            let transfer = transfers::read(app, caller, id.clone())
                .await
                .map_err(|refusal| refused(refusal, caller, &id))?;
            let next = match (
                transfer.get("kind").and_then(Value::as_str),
                phase_of(&transfer),
            ) {
                (Some("import"), "previewed") => import_next(&transfer),
                (Some("import"), "completed") => completed_next(&id),
                (Some("export"), "completed") => {
                    return file_answer(app, caller, transfer, &id).await;
                }
                (_, "failed" | "expired") => failed_next(&transfer),
                (_, "canceled") => format!("Transfer {id} was canceled."),
                (_, phase) => {
                    format!("It is {phase}. Call again to see how it is going.")
                }
            };
            settle(transfer, next)
        }
    }
}

enum Held {
    Content,
    TooLarge,
    NotText,
    Unread,
}

async fn inline(app: &Arc<App>, caller: &Caller, id: &str) -> Result<(Value, Held), Refusal> {
    let exported = transfers::file(app, caller, id.to_string()).await?;
    let size = exported
        .found
        .as_ref()
        .map_or(0, |found| found.blob.size_bytes);
    let mut file = json!({
        "name": exported.file_name,
        "mime_type": exported.mime,
        "size_bytes": size,
    });
    let fits = usize::try_from(size).is_ok_and(|size| size <= ANSWER_BUDGET_CHARS / 2);
    if !fits {
        return Ok((file, Held::TooLarge));
    }
    let mut bytes = Vec::new();
    if let Some(found) = &exported.found {
        let mut stream = app.bytes_of(found, 0, size).await?;
        while let Some(chunk) = stream.next().await {
            let Ok(chunk) = chunk else {
                return Ok((file, Held::Unread));
            };
            bytes.extend_from_slice(&chunk);
        }
    }
    let Ok(content) = String::from_utf8(bytes) else {
        return Ok((file, Held::NotText));
    };
    file["content"] = Value::String(content);
    if json_length(&file) > ANSWER_BUDGET_CHARS * 3 / 4
        && let Value::Object(held) = &mut file
    {
        held.remove("content");
        return Ok((file, Held::TooLarge));
    }
    Ok((file, Held::Content))
}

async fn file_refused(app: &Arc<App>, caller: &Caller, id: &str, refusal: Refusal) -> Stop {
    let stop = refused(refusal, caller, id);
    match transfers::read(app, caller, id.to_string()).await {
        Ok(transfer) => stop.with("transfer", trimmed(transfer)),
        Err(_) => stop,
    }
}

async fn file_answer(app: &Arc<App>, caller: &Caller, transfer: Value, id: &str) -> Outcome {
    let (file, held) = match inline(app, caller, id).await {
        Ok(read) => read,
        Err(refusal) => return Err(file_refused(app, caller, id, refusal).await),
    };
    let next = match held {
        Held::Content => "The file is in file.content.".to_string(),
        Held::TooLarge => format!(
            "The file is too large to return here. Read it with GET /transfers/{id}/file, or marfa transfers file {id}, while the transfer is kept."
        ),
        Held::NotText => format!(
            "The file is not valid UTF-8 text, so it is not returned here. Read it with GET /transfers/{id}/file, or marfa transfers file {id}, while the transfer is kept."
        ),
        Held::Unread => format!(
            "Reading the file stopped before the end, so it is not returned here. Call marfa_transfer with id {id} to try again, or read it with GET /transfers/{id}/file, or marfa transfers file {id}."
        ),
    };
    Ok(json!({ "transfer": trimmed(transfer), "file": file, "next": next }))
}

pub async fn export(app: &Arc<App>, caller: &Caller, arguments: Map<String, Value>) -> Outcome {
    let pull = pull_of(&arguments)?;
    let id = started_id(app, caller, Job::Export(pull)).await?;
    let transfer = wait_for(app, caller, &id, ended)
        .await
        .map_err(|refusal| lost(refusal, &id))?;
    match phase_of(&transfer) {
        "completed" => file_answer(app, caller, transfer, &id).await,
        phase if ended(phase) => {
            let next = match phase {
                "canceled" => format!("Export {id} was canceled. No file was kept."),
                _ => failed_next(&transfer),
            };
            settle(transfer, next)
        }
        _ => {
            let next = format!(
                "Marfa is still writing the file. Call marfa_transfer with id {id} until it is completed: it then returns the file in file.content, or says how to read it. If you lose this ID, call marfa_transfer with action list before you start again."
            );
            settle(transfer, next)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_is_cut_to_fit_and_a_count_under_the_same_name_is_kept() {
        let mut held = json!({
            "records": 3,
            "samples": [{ "a": "x".repeat(100) }, { "a": "y".repeat(100) }, { "a": "z" }],
            "refused": [],
        })
        .as_object()
        .cloned()
        .unwrap();
        cap_lists(&mut held, &LISTS, 150);
        assert_eq!(held["records"], 3);
        assert_eq!(held["samples"].as_array().unwrap().len(), 1);
        assert_eq!(held["samples_left_out"], 2);
        assert_eq!(held["refused"], json!([]));
        assert!(!held.contains_key("refused_left_out"));
    }

    #[test]
    fn a_cancel_says_what_the_phase_it_finds_means() {
        let said = |transfer: Value| cancel_next(&transfer);
        let saved = said(json!({
            "id": "t1", "kind": "import", "phase": "canceled", "report": { "saved": true },
        }));
        assert!(
            saved.contains("What it saved before then stands"),
            "{saved}"
        );
        let unsaved = said(json!({
            "id": "t1", "kind": "import", "phase": "canceled", "report": { "saved": false },
        }));
        assert!(unsaved.contains("Nothing was saved"), "{unsaved}");
        let export = said(json!({ "id": "t1", "kind": "export", "phase": "canceled" }));
        assert!(export.contains("No file was kept"), "{export}");
        let stopping = said(json!({ "id": "t1", "kind": "import", "phase": "writing" }));
        assert!(
            stopping.contains("is writing and is stopping"),
            "{stopping}"
        );
        assert!(stopping.contains("marfa_transfer with id t1"), "{stopping}");
        let failed = said(json!({
            "id": "t1", "kind": "import", "phase": "failed",
            "error": { "code": "file_unreadable", "message": "The file could not be read." },
        }));
        assert!(failed.contains("already failed"), "{failed}");
        assert!(failed.contains("The file could not be read"), "{failed}");
        let done = said(json!({ "id": "t1", "kind": "import", "phase": "completed" }));
        assert!(done.contains("already completed"), "{done}");
        let expired = said(json!({ "id": "t1", "kind": "import", "phase": "expired" }));
        assert!(expired.contains("already expired"), "{expired}");
    }

    #[test]
    fn a_status_from_a_cancel_by_a_maintainer_is_told_apart_from_a_report() {
        let status = cancel_next(&json!({
            "id": "t1", "kind": "import", "phase": "canceled", "yours": false,
        }));
        assert!(
            status.contains("cannot say what the transfer saved"),
            "{status}"
        );
    }

    #[test]
    fn a_failed_or_expired_transfer_is_an_error_that_carries_the_transfer() {
        for (phase, code) in [
            ("failed", "transfer_failed"),
            ("expired", "transfer_expired"),
        ] {
            let transfer = json!({ "id": "t1", "kind": "import", "phase": phase });
            let Err(stop) = settle(transfer, "It stopped.".into()) else {
                panic!("{phase} should be an error");
            };
            assert_eq!(stop.error["code"], code);
            assert_eq!(stop.error["transfer_id"], "t1");
            assert_eq!(stop.error["transfer"]["phase"], phase);
        }
        for phase in ["completed", "canceled", "previewed"] {
            let transfer = json!({ "id": "t1", "phase": phase });
            assert!(settle(transfer, "Fine.".into()).is_ok(), "{phase}");
        }
    }

    #[test]
    fn an_error_after_a_start_names_the_transfer() {
        let stop = lost(Refusal::internal("it broke"), "t1");
        assert_eq!(stop.error["transfer_id"], "t1");
        assert!(stop.error["hint"].as_str().unwrap().contains("t1"));
        assert!(stop.wrote);
    }
}
