use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use serde_json::{Map, Value, json};
use tokio::time::Instant;

use super::{Definition, item_id, text};
use crate::app::App;
use crate::app::access::Caller;
use crate::app::refusal::Refusal;
use crate::app::transfers::{self, Job};
use crate::http::mcp::results::{ANSWER_BUDGET_CHARS, Outcome, Stop, fit_list, json_length};
use crate::http::transfers::{ask_of, pull_of};

pub const IMPORT_NAME: &str = "marfa_import";
pub const TRANSFER_NAME: &str = "marfa_transfer";
pub const EXPORT_NAME: &str = "marfa_export";

const WAIT: Duration = Duration::from_secs(15);
const POLL: Duration = Duration::from_millis(250);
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
                "content": string("The file's text, for csv, tsv, json or jsonl that fits in the call. Send this or blob, not both."),
                "blob": string("The hash of an uploaded file, as POST /blobs returns it, such as sha256:9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08. Needed for a workbook. Send this or content."),
                "format": { "type": "string", "enum": ["csv", "tsv", "json", "jsonl", "xlsx"],
                    "description": "The file's format." },
                "sheet": string("The sheet of a workbook to read. A workbook with several sheets needs it."),
                "encoding": string("The text encoding of a text file, such as windows-1252. UTF-8 when left out."),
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
        title: "Read, confirm or cancel a transfer",
        description: "Use to read an import or export by its transfer ID, to confirm a previewed import so it writes what the preview showed, or to cancel a transfer. Confirm only after the person has seen the preview and agreed.",
        input: json!({
            "type": "object",
            "properties": {
                "id": string("The transfer's ID."),
                "action": { "type": "string", "enum": ["read", "confirm", "cancel"],
                    "description": "read when left out. confirm writes a previewed import and can overwrite what exists. cancel stops the transfer; what it saved stands." },
            },
            "required": ["id"],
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
                "filter": string("A filter expression, as marfa_find takes. Only the items it matches are written. Send it with type."),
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

fn ended(phase: &str) -> bool {
    matches!(phase, "completed" | "failed" | "canceled" | "expired")
}

async fn wait_for(
    app: &Arc<App>,
    caller: &Caller,
    id: &str,
    done: fn(&str) -> bool,
) -> Result<Value, Refusal> {
    let until = Instant::now() + WAIT;
    loop {
        let transfer = transfers::read(app, caller, id.to_string()).await?;
        if done(phase_of(&transfer)) || Instant::now() >= until {
            return Ok(transfer);
        }
        tokio::time::sleep(POLL).await;
    }
}

fn started(phase: &str) -> bool {
    phase == "previewed" || ended(phase)
}

fn cap_lists(held: &mut Map<String, Value>, names: &[&str], room: usize) {
    for name in names {
        if let Some(Value::Array(entries)) = held.remove(*name) {
            let (kept, left_out) = fit_list(entries, room);
            held.insert((*name).into(), Value::Array(kept));
            if left_out > 0 {
                held.insert(format!("{name}_left_out"), left_out.into());
            }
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
    let error = transfer
        .pointer("/error/message")
        .and_then(Value::as_str)
        .unwrap_or("it stopped");
    format!(
        "The transfer ended {}: {}.",
        phase_of(transfer),
        error.trim_end_matches('.')
    )
}

fn import_next(transfer: &Value) -> String {
    let id = transfer
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let withheld = transfer.get("withheld").and_then(Value::as_bool) == Some(true);
    match phase_of(transfer) {
        "previewed" if withheld => format!(
            "Nothing has been saved. Marfa withheld the preview because this credential may no longer read what it holds. Do not confirm it: call marfa_transfer with id {id} and action cancel to drop it."
        ),
        "previewed" => format!(
            "Nothing has been saved. Show the person the preview and ask before you confirm: call marfa_transfer with id {id} and action confirm to write it, or action cancel to drop it. To preview again with other options, cancel this one first: an instance holds only a few open transfers. A preview that nobody reads for 30 minutes expires."
        ),
        "queued" | "reading" => format!(
            "Marfa is still reading the file. Call marfa_transfer with id {id} to see the preview."
        ),
        _ => format!(
            "{} Nothing was saved from the preview.",
            failed_next(transfer)
        ),
    }
}

fn answer(transfer: Value, next: String) -> Value {
    json!({ "transfer": trimmed(transfer), "next": next })
}

pub async fn import(app: &Arc<App>, caller: &Caller, arguments: Map<String, Value>) -> Outcome {
    let mut ask = ask_of(&arguments)?;
    ask.confirm = false;
    let (_, body) = transfers::queue(app, caller, Job::Import(Box::new(ask)), None).await?;
    let started_as: Value = serde_json::from_str(&body)
        .map_err(|_| Stop::refused(Refusal::internal("a transfer answer did not read")))?;
    let id = started_as
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let transfer = wait_for(app, caller, &id, started)
        .await
        .map_err(|refusal| Stop::refused(refusal).wrote(true))?;
    let next = import_next(&transfer);
    Ok(answer(transfer, next))
}

pub async fn transfer(app: &Arc<App>, caller: &Caller, arguments: Map<String, Value>) -> Outcome {
    let Some(id) = text(&arguments, "id") else {
        return Err(Stop::invalid("Name the transfer's id."));
    };
    item_id(&id)?;
    match text(&arguments, "action").as_deref().unwrap_or("read") {
        "confirm" => {
            transfers::confirm(app, caller, id.clone()).await?;
            let transfer = wait_for(app, caller, &id, ended)
                .await
                .map_err(|refusal| Stop::refused(refusal).wrote(true))?;
            let next = match phase_of(&transfer) {
                "completed" => format!(
                    "The import ended. The report says what was created, updated, left unchanged or refused, and undo says how to take it back. A long undo is cut short here, with a count of what was left out: read the whole of it with GET /transfers/{id}, or marfa transfers show {id}."
                ),
                phase if ended(phase) => failed_next(&transfer),
                _ => format!(
                    "It is still writing. Call marfa_transfer with id {id} to see how it is going."
                ),
            };
            Ok(answer(transfer, next))
        }
        "cancel" => {
            let transfer = transfers::cancel(app, caller, id).await?;
            let next = "The transfer is stopped. What it saved before then stands, and the report says what was not attempted.".to_string();
            Ok(answer(transfer, next))
        }
        _ => {
            let transfer = transfers::read(app, caller, id.clone()).await?;
            let next = match (
                transfer.get("kind").and_then(Value::as_str),
                phase_of(&transfer),
            ) {
                (Some("import"), "previewed") => import_next(&transfer),
                (Some("export"), "completed") => {
                    return file_answer(app, caller, transfer, &id).await;
                }
                (_, phase) if ended(phase) => {
                    if phase == "failed" {
                        failed_next(&transfer)
                    } else {
                        format!("The transfer is {phase}.")
                    }
                }
                _ => format!(
                    "It is {}. Call again to see how it is going.",
                    phase_of(&transfer)
                ),
            };
            Ok(answer(transfer, next))
        }
    }
}

enum Held {
    Content,
    TooLarge,
    NotText,
    Unread,
}

async fn inline(app: &Arc<App>, caller: &Caller, id: &str) -> Result<(Value, Held), Stop> {
    let exported = transfers::file(app, caller, id.to_string())
        .await
        .map_err(|refusal| Stop::refused(refusal).wrote(true))?;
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
        let mut stream = app
            .bytes_of(found, 0, size)
            .await
            .map_err(|refusal| Stop::refused(refusal).wrote(true))?;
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

async fn file_answer(app: &Arc<App>, caller: &Caller, transfer: Value, id: &str) -> Outcome {
    let (file, held) = inline(app, caller, id).await?;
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
    let (_, body) = transfers::queue(app, caller, Job::Export(pull), None).await?;
    let started_as: Value = serde_json::from_str(&body)
        .map_err(|_| Stop::refused(Refusal::internal("a transfer answer did not read")))?;
    let id = started_as
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let transfer = wait_for(app, caller, &id, ended)
        .await
        .map_err(|refusal| Stop::refused(refusal).wrote(true))?;
    match phase_of(&transfer) {
        "completed" => file_answer(app, caller, transfer, &id).await,
        phase if ended(phase) => {
            let next = failed_next(&transfer);
            Ok(answer(transfer, next))
        }
        _ => {
            let next = format!(
                "Marfa is still writing the file. Call marfa_transfer with id {id} until it is completed: it then returns the file in file.content, or says how to read it."
            );
            Ok(answer(transfer, next))
        }
    }
}
