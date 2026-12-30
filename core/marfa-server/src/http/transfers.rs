//! The transfer doors, and the in-process door the runner sends its requests through.

use std::collections::BTreeMap;
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, Method, Request, StatusCode, Uri, header};
use axum::response::Response;
use marfa_rules::recurrence::Zone;
use marfa_transfer::read::{Format, values_in};
use marfa_transfer::{Answer, Method as Verb, Request as Asked, outline};
use serde_json::{Map, Value};
use tower::ServiceExt;

use super::answer::{Answer as Reply, json_answer};
use super::body::{Bag, is_over, only_declared};
use super::caller;
use super::items::{Sent, invalid_field, keyed, member, text_of};
use super::query;
use super::taken::Taken;
use crate::app::App;
use crate::app::access::Caller;
use crate::app::items::write::Done;
use crate::app::query::Among;
use crate::app::refusal::{Refusal, Result};
use crate::app::transfers::{self, Ask, Door, File, Job, Place, Pull, Replying, Selection};
use crate::app::types::missing_field;

const IMPORT_FIELDS: [&str; 17] = [
    "blob",
    "content",
    "format",
    "sheet",
    "encoding",
    "type",
    "name",
    "item",
    "table",
    "new_table",
    "map",
    "skip",
    "match_key",
    "match_id",
    "kinds",
    "blanks",
    "confirm",
];
const MORE_FIELDS: [&str; 3] = ["date_formats", "time_zone", "links"];
const EXPORT_FIELDS: [&str; 8] = [
    "format",
    "type",
    "filter",
    "time_zone",
    "view",
    "item",
    "table",
    "guard_formulas",
];
/// A reply of the server's own API is read whole, up to what a page of its answers may hold.
const REPLY_LIMIT: usize = 64 * 1024 * 1024;

fn names(sent: &Map<String, Value>, field: &str) -> Result<BTreeMap<String, String>> {
    match sent.get(field) {
        None => Ok(BTreeMap::new()),
        Some(Value::Object(pairs)) => pairs
            .iter()
            .map(|(header, to)| match to {
                Value::String(to) => Ok((header.clone(), to.clone())),
                _ => Err(invalid_field(
                    &member(field),
                    format!("{field} maps each file header to a string."),
                )),
            })
            .collect(),
        Some(_) => Err(invalid_field(
            &member(field),
            format!("{field} must be an object."),
        )),
    }
}

fn list(sent: &Map<String, Value>, field: &str) -> Result<Vec<String>> {
    let refused = || {
        invalid_field(
            &member(field),
            format!("{field} must be a list of strings."),
        )
    };
    match sent.get(field) {
        None => Ok(Vec::new()),
        Some(Value::Array(entries)) => entries
            .iter()
            .map(|entry| entry.as_str().map(str::to_string).ok_or_else(refused))
            .collect(),
        Some(_) => Err(refused()),
    }
}

fn flag(sent: &Map<String, Value>, field: &str) -> Result<bool> {
    match sent.get(field) {
        None => Ok(false),
        Some(Value::Bool(flag)) => Ok(*flag),
        Some(_) => Err(invalid_field(
            &member(field),
            format!("{field} must be a boolean."),
        )),
    }
}

fn required(sent: &Map<String, Value>, field: &str) -> Result<String> {
    text_of(sent, field)?.ok_or_else(|| missing_field(field))
}

/// The target is one of three shapes, and a field of another is refused, not dropped.
fn place_of(sent: &Map<String, Value>) -> Result<Place> {
    let items = ["type", "name"];
    let rows = ["item", "table"];
    let named = |fields: &[&str]| fields.iter().any(|field| sent.contains_key(*field));
    let shapes = [named(&items), named(&rows), sent.contains_key("new_table")];
    if shapes.iter().filter(|held| **held).count() != 1 {
        return Err(Refusal::validation(
            "Name one target: type and name for items, item and table for the rows of a table, or new_table for a table made from the file.",
        ));
    }
    Ok(if shapes[0] {
        Place::Items {
            type_id: required(sent, "type")?,
            name: required(sent, "name")?,
        }
    } else if shapes[1] {
        Place::Rows {
            item: required(sent, "item")?,
            table: required(sent, "table")?,
        }
    } else {
        Place::NewTable {
            title: required(sent, "new_table")?,
        }
    })
}

pub(crate) fn ask_of(sent: &Map<String, Value>) -> Result<Ask> {
    let mut allowed = IMPORT_FIELDS.to_vec();
    allowed.extend(MORE_FIELDS);
    let sent = only_declared(sent.clone(), &allowed)?;
    let file = match (text_of(&sent, "blob")?, text_of(&sent, "content")?) {
        (Some(hash), None) => File::Blob { hash },
        (None, Some(text)) => File::Content { text },
        _ => {
            return Err(Refusal::validation(
                "Name the file by blob, a hash from POST /blobs, or send it as content, but not both.",
            ));
        }
    };
    let encoding = text_of(&sent, "encoding")?;
    if encoding.is_some() && matches!(file, File::Content { .. }) {
        return Err(invalid_field(
            "/encoding",
            "Send encoding only with a blob. The text of content is UTF-8, so content and encoding cannot be sent together.",
        ));
    }
    let format = required(&sent, "format")?;
    if Format::from_name(&format).is_none() {
        return Err(invalid_field(
            "/format",
            "format is csv, tsv, json, jsonl or xlsx.",
        ));
    }
    let blanks = text_of(&sent, "blanks")?;
    if blanks
        .as_deref()
        .is_some_and(|word| word != "clear" && word != "keep")
    {
        return Err(invalid_field("/blanks", "blanks is clear or keep."));
    }
    let target = place_of(&sent)?;
    let links = list(&sent, "links")?;
    if !links.is_empty() && !matches!(target, Place::Items { .. }) {
        return Err(invalid_field(
            "/links",
            "Only an import of items takes links.",
        ));
    }
    let kinds = names(&sent, "kinds")?;
    if !kinds.is_empty() && !matches!(target, Place::NewTable { .. }) {
        return Err(invalid_field(
            "/kinds",
            "Only an import into a new table takes kinds.",
        ));
    }
    Ok(Ask {
        file,
        format,
        sheet: text_of(&sent, "sheet")?,
        encoding,
        target,
        map: names(&sent, "map")?,
        skip: list(&sent, "skip")?,
        match_key: text_of(&sent, "match_key")?,
        match_id: text_of(&sent, "match_id")?,
        kinds,
        clear: blanks.as_deref() == Some("clear"),
        date_formats: names(&sent, "date_formats")?,
        time_zone: text_of(&sent, "time_zone")?,
        links,
        confirm: flag(&sent, "confirm")?,
    })
}

pub(crate) fn pull_of(sent: &Map<String, Value>) -> Result<Pull> {
    let sent = only_declared(sent.clone(), &EXPORT_FIELDS)?;
    let format = required(&sent, "format")?;
    if !["csv", "tsv", "json", "jsonl"].contains(&format.as_str()) {
        return Err(invalid_field(
            "/format",
            "format is csv, tsv, json or jsonl. A workbook cannot be written.",
        ));
    }
    let guard_formulas = flag(&sent, "guard_formulas")?;
    if guard_formulas && !["csv", "tsv"].contains(&format.as_str()) {
        return Err(invalid_field(
            "/guard_formulas",
            "guard_formulas is for csv and tsv only; json and jsonl are written as they are.",
        ));
    }
    let named = |fields: &[&str]| fields.iter().any(|field| sent.contains_key(*field));
    let one = [
        named(&["filter", "type"]) && !named(&["view"]),
        named(&["view"]),
        named(&["item", "table"]),
    ];
    if one.iter().filter(|held| **held).count() != 1 || (one[0] && named(&["item", "table"])) {
        return Err(Refusal::validation(
            "Name one selection: type with an optional filter, a view with an optional type, or item and table for the rows of a table.",
        ));
    }
    if one[1] && sent.contains_key("filter") {
        return Err(invalid_field(
            "/filter",
            "A view is exported as it is; filter is for a selection by type.",
        ));
    }
    let time_zone = text_of(&sent, "time_zone")?;
    if one[2] && time_zone.is_some() {
        return Err(invalid_field(
            "/time_zone",
            "time_zone is for a selection of items: the rows of a table are exported as they are.",
        ));
    }
    Zone::asked(time_zone.as_deref()).map_err(|message| invalid_field("/time_zone", message))?;
    let selection = if one[0] {
        Selection::Items {
            type_id: text_of(&sent, "type")?,
            filter: text_of(&sent, "filter")?,
        }
    } else if one[1] {
        Selection::View {
            view: required(&sent, "view")?,
            type_id: text_of(&sent, "type")?,
        }
    } else {
        Selection::Rows {
            item: required(&sent, "item")?,
            table: required(&sent, "table")?,
        }
    };
    Ok(Pull {
        format,
        selection,
        time_zone,
        guard_formulas,
    })
}

pub async fn start(State(app): State<Arc<App>>, caller: Caller, sent: Sent) -> Reply {
    caller.require_reach()?;
    let (door, who) = (app.clone(), caller.clone());
    keyed(&app, &caller, sent, |claim, uri, body| async move {
        query::only(&uri, &[])?;
        let top = only_declared(body.object(Bag::Whole)?, &["import", "export"])?;
        let job = match (top.get("import"), top.get("export")) {
            (Some(Value::Object(import)), None) => Job::Import(Box::new(
                ask_of(import).map_err(|refusal| refusal.within("/import"))?,
            )),
            (None, Some(Value::Object(export))) => {
                Job::Export(pull_of(export).map_err(|refusal| refusal.within("/export"))?)
            }
            (Some(_), None) => return Err(invalid_field("/import", "import must be an object.")),
            (None, Some(_)) => return Err(invalid_field("/export", "export must be an object.")),
            (Some(_), Some(_)) => {
                return Err(Refusal::validation(
                    "Send an import or an export, not both.",
                ));
            }
            (None, None) => {
                return Err(Refusal::validation("Send an import or an export."));
            }
        };
        let (status, body) = transfers::queue(&door, &who, job, claim).await?;
        Ok(Done { status, body })
    })
    .await
}

pub async fn open(State(app): State<Arc<App>>, caller: Caller, uri: Uri) -> Reply {
    query::only(&uri, &[])?;
    Ok(json_answer(
        StatusCode::OK,
        &transfers::list(&app, &caller).await?,
    ))
}

pub async fn read(
    State(app): State<Arc<App>>,
    caller: Caller,
    Path(id): Path<String>,
    uri: Uri,
) -> Reply {
    query::only(&uri, &[])?;
    Ok(json_answer(
        StatusCode::OK,
        &transfers::read(&app, &caller, id).await?,
    ))
}

pub async fn file(
    State(app): State<Arc<App>>,
    caller: Caller,
    Path(id): Path<String>,
    uri: Uri,
) -> Reply {
    query::only(&uri, &[])?;
    let exported = transfers::file(&app, &caller, id).await?;
    let (size, body) = match &exported.found {
        Some(found) => {
            let size = found.blob.size_bytes;
            let bytes = app.bytes_of(found, 0, size).await?;
            (
                size,
                super::blobs::stream(bytes, size, app.blob_read_idle()),
            )
        }
        None => (0, Body::empty()),
    };
    let mut response = Response::new(body);
    response.extensions_mut().insert(super::room::Holds(0));
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(exported.mime),
    );
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(size));
    if let Ok(disposition) =
        HeaderValue::from_str(&format!("attachment; filename=\"{}\"", exported.file_name))
    {
        headers.insert(header::CONTENT_DISPOSITION, disposition);
    }
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(super::blobs::SANDBOX),
    );
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    Ok(response)
}

pub async fn confirm(
    State(app): State<Arc<App>>,
    caller: Caller,
    Path(id): Path<String>,
    uri: Uri,
) -> Reply {
    query::only(&uri, &[])?;
    Ok(json_answer(
        StatusCode::ACCEPTED,
        &transfers::confirm(&app, &caller, id).await?,
    ))
}

pub async fn cancel(
    State(app): State<Arc<App>>,
    caller: Caller,
    Path(id): Path<String>,
    uri: Uri,
) -> Reply {
    query::only(&uri, &[])?;
    Ok(json_answer(
        StatusCode::OK,
        &transfers::cancel(&app, &caller, id).await?,
    ))
}

/// Each request carries the runner's caller instead of a key, and passes every layer an outside one does.
pub struct Internal(pub axum::Router);

const STAND_IN: &str = "Bearer transfer";

fn request_of(asked: Asked, caller: Caller, taken_ms: i64) -> Option<Request<Body>> {
    let method = match asked.method {
        Verb::Get => Method::GET,
        Verb::Post => Method::POST,
        Verb::Patch => Method::PATCH,
        Verb::Delete => Method::DELETE,
    };
    let mut target = asked.path.clone();
    if !asked.query.is_empty() {
        let pairs: Vec<String> = asked
            .query
            .iter()
            .map(|(name, value)| {
                format!(
                    "{}={}",
                    transfers::percent_encoded(name),
                    transfers::percent_encoded(value)
                )
            })
            .collect();
        target = format!("{target}?{}", pairs.join("&"));
    }
    let holds_json = asked.body.is_some();
    // The page is held once more as the API reads it, so it goes here as soon as it is written.
    let body = match asked.body {
        Some(body) => Body::from(serde_json::to_vec(&body).ok()?),
        None => Body::empty(),
    };
    let mut request = Request::builder()
        .method(method)
        .uri(target)
        .header(header::AUTHORIZATION, HeaderValue::from_static(STAND_IN))
        .body(body)
        .ok()?;
    if holds_json {
        request.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
    }
    if let Some(key) = &asked.idempotency_key
        && let Ok(value) = HeaderValue::from_str(key)
    {
        request.headers_mut().insert("idempotency-key", value);
    }
    if let Some(among) = &asked.among {
        request.extensions_mut().insert(Among {
            name: among.field.clone(),
            values: among.values.clone(),
        });
    }
    caller::vouch(request.extensions_mut(), caller);
    Taken::carry(taken_ms, request.extensions_mut());
    Some(request)
}

impl Door for Internal {
    fn send(&self, caller: Caller, asked: Asked, taken_ms: i64) -> Replying<'_> {
        Box::pin(async move {
            let most_values = asked.most_values;
            let among = asked.among.clone();
            let Some(request) = request_of(asked, caller, taken_ms) else {
                return Answer::Lost;
            };
            let Ok(response) = self.0.clone().oneshot(request).await;
            let status = response.status().as_u16();
            let retry_after = response
                .headers()
                .get(header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok())
                .and_then(|value| value.trim().parse::<u64>().ok());
            let bytes = match axum::body::to_bytes(response.into_body(), REPLY_LIMIT).await {
                Ok(bytes) => bytes,
                Err(error) if is_over(&error) => return Answer::TooLarge { outline: None },
                Err(_) => return Answer::Lost,
            };
            if most_values.is_some_and(|most| values_in(&bytes) > most) {
                return Answer::TooLarge {
                    outline: outline(&bytes, among.as_ref().map(|among| among.field.as_str())),
                };
            }
            let body = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
            Answer::Reply {
                status,
                body,
                retry_after,
                bytes: bytes.len(),
            }
        })
    }
}
