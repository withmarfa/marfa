use std::future::Future;
use std::sync::Arc;

use axum::extract::rejection::PathRejection;
use axum::extract::{FromRequest, FromRequestParts, Path, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::response::Response;
use marfa_rules::error::{RuleError, field_code};
use marfa_rules::fingerprint::{self, Digest};
use marfa_rules::pointer::{self, token};
use marfa_rules::{names, time, validation};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use super::answer::{Answer, Stopped, json_answer, refusal_body, sliced_answer, text_answer};
use super::body::{Bag, JsonBody, ReadBody, only_declared};
use super::listing::{Params, states_of};
use super::query;
use super::trash::named_in;
use crate::app::App;
use crate::app::access::Caller;
use crate::app::base::Base;
use crate::app::blobs::Hash;
use crate::app::edges::write::{Inline, ReadEdge, ReadEdges};
use crate::app::idempotency::{self, Claim, Entry, Kept, MAX_KEY_CHARACTERS};
use crate::app::items::write::{self, Change, Done, Put, Settle, Update, ruled};
use crate::app::items::{self, Detail, Door, Many};
use crate::app::query::{Counted, counts as run_counts};
use crate::app::refusal::{Code, Refusal, Result};
use crate::app::types::{check_id, missing_field};
use crate::app::whole::{whole_of, whole_range};

const CREATE_FIELDS: [&str; 17] = [
    "type",
    "properties",
    "id",
    "state",
    "occurred_at",
    "source",
    "source_id",
    "mode",
    "version",
    "fingerprint",
    "tier",
    "capture_latitude",
    "capture_longitude",
    "tags",
    "edges",
    "read_edges",
    "read_only_reason",
];
const UPDATE_FIELDS: [&str; 14] = [
    "properties",
    "clear_properties",
    "type",
    "properties_mode",
    "retype",
    "version",
    "fingerprint",
    "version_match",
    "tier",
    "occurred_at",
    "source_id",
    "edges",
    "read_edges",
    "read_only_reason",
];
const TAG_FIELDS: [&str; 1] = ["tags"];
const REPLACE_TAG_FIELDS: [&str; 2] = ["tags", "read_tags"];
const BULK_GET_FIELDS: [&str; 2] = ["ids", "include"];
const COUNT_FIELDS: [&str; 4] = ["ids", "backref", "edge", "table"];
const TITLE_FIELDS: [&str; 1] = ["names"];
const HOLDER_FIELDS: [&str; 1] = ["hashes"];
const ADDRESS_FIELDS: [&str; 5] = ["addresses", "state", "fields", "type", "include"];
const ADDRESS_STATES: [&str; 4] = ["active", "archived", "trashed", "revoked"];
const MAX_ADDRESSES: usize = 100;
const MAX_ADDRESS_FIELDS: usize = 20;
const MAX_BULK_IDS: usize = 100;
const MAX_TITLE_NAMES: usize = 200;
const MAX_HOLDER_HASHES: usize = 200;
const MAX_HISTORY_PAGE: i64 = 200;
const HISTORY_PAGE: i64 = 50;
const REPLAYED_HEADER: &str = "idempotency-replayed";

pub struct Named<T>(pub T);

impl<T> FromRequestParts<Arc<App>> for Named<T>
where
    T: DeserializeOwned + Send,
{
    type Rejection = Stopped;

    async fn from_request_parts(
        parts: &mut Parts,
        app: &Arc<App>,
    ) -> std::result::Result<Named<T>, Stopped> {
        let named: std::result::Result<Path<T>, PathRejection> =
            Path::from_request_parts(parts, app).await;
        match named {
            Ok(Path(value)) => Ok(Named(value)),
            Err(_) => Err(Refusal::new(Code::InvalidId, "Invalid item ID").into()),
        }
    }
}

pub struct Sent {
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: JsonBody,
}

impl FromRequest<Arc<App>> for Sent {
    type Rejection = Stopped;

    async fn from_request(request: Request, app: &Arc<App>) -> std::result::Result<Sent, Stopped> {
        let (method, uri, headers) = (
            request.method().clone(),
            request.uri().clone(),
            request.headers().clone(),
        );
        let body = JsonBody::from_request(request, app).await?;
        Ok(Sent {
            method,
            uri,
            headers,
            body,
        })
    }
}

fn idempotency_key(headers: &HeaderMap) -> Result<Option<String>> {
    let Some(value) = headers.get("idempotency-key") else {
        return Ok(None);
    };
    let refused = || {
        Refusal::validation(format!(
            "Idempotency-Key must be between 1 and {MAX_KEY_CHARACTERS} characters"
        ))
    };
    let key = String::from_utf8_lossy(value.as_bytes()).into_owned();
    if key.is_empty() || key.chars().count() > MAX_KEY_CHARACTERS {
        return Err(refused());
    }
    Ok(Some(key))
}

fn hex_value(digit: u8) -> Option<u8> {
    char::from(digit)
        .to_digit(16)
        .and_then(|value| u8::try_from(value).ok())
}

fn decoded(segment: &str) -> Option<String> {
    let bytes = segment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        if bytes[at] == b'%' {
            let high = hex_value(*bytes.get(at + 1)?)?;
            let low = hex_value(*bytes.get(at + 2)?)?;
            out.push(high * 16 + low);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn encoded(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// One spelling for each path a client can percent-encode several ways, so a
/// repeat is known whichever it sends. A segment that does not decode stands.
fn canonical_path(path: &str) -> String {
    path.split('/')
        .map(|segment| decoded(segment).map_or_else(|| segment.to_string(), |text| encoded(&text)))
        .collect::<Vec<_>>()
        .join("/")
}

fn replayed(kept: Kept) -> Response {
    let code = serde_json::from_slice::<Value>(&kept.body)
        .ok()
        .and_then(|answer| {
            answer
                .pointer("/error/code")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .and_then(|code| HeaderValue::from_str(&code).ok());
    let mut response = text_answer(kept.status, kept.body);
    let headers = response.headers_mut();
    headers.insert(REPLAYED_HEADER, HeaderValue::from_static("true"));
    if let Some(code) = code {
        headers.insert("x-error-code", code);
    }
    response
}

pub(super) fn finished(done: Done) -> Response {
    text_answer(
        StatusCode::from_u16(done.status).unwrap_or(StatusCode::OK),
        done.body,
    )
}

/// Runs `job` under the request's `Idempotency-Key`, where it carries one. The
/// write keeps its own answer; this keeps or releases a refusal's.
pub(super) async fn keyed<F, Fut>(app: &Arc<App>, caller: &Caller, sent: Sent, job: F) -> Answer
where
    F: FnOnce(Option<Claim>, Uri, ReadBody) -> Fut,
    Fut: Future<Output = Result<Done>>,
{
    let key = idempotency_key(&sent.headers)?;
    let body = sent.body.read().await?;
    let Some(key) = key else {
        return Ok(finished(job(None, sent.uri, body).await?));
    };
    let fingerprint = idempotency::fingerprint(
        sent.method.as_str(),
        &canonical_path(sent.uri.path()),
        sent.uri.query().unwrap_or_default(),
        body.declares_json(),
        body.bytes(),
    );
    let claim = match idempotency::enter(app, caller, &key, fingerprint).await? {
        Entry::Replay(kept) => return Ok(replayed(kept)),
        Entry::Fresh(claim) => claim,
    };
    match job(Some(claim.clone()), sent.uri, body).await {
        Ok(done) => Ok(finished(done)),
        Err(refusal) => {
            idempotency::settle(app, claim, refusal.code, refusal_body(&refusal)).await;
            Err(refusal.into())
        }
    }
}

pub(super) fn check_item_id(id: &str) -> Result<()> {
    validation::id("id", id).map_err(|_| Refusal::new(Code::InvalidId, "Invalid item ID"))
}

// `path` is a pointer into the body, or the bare name of a query parameter or a header.
pub(super) fn invalid_field(path: &str, message: impl Into<String>) -> Refusal {
    let message = message.into();
    Refusal::validation(message.clone())
        .with_detail("field", pointer::dotted(path))
        .with_error(path, &message)
}

pub(super) fn member(field: &str) -> String {
    format!("/{}", token(field))
}

pub(super) fn missing_member(field: &str) -> Refusal {
    missing_field(field).with_error(&member(field), "Required.")
}

pub(super) fn text_of(body: &Map<String, Value>, field: &str) -> Result<Option<String>> {
    match body.get(field) {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text.clone())),
        Some(_) => Err(invalid_field(
            &member(field),
            format!("{field} must be a string."),
        )),
    }
}

pub(super) fn one_of(
    body: &Map<String, Value>,
    field: &str,
    allowed: &[&str],
) -> Result<Option<String>> {
    let Some(text) = text_of(body, field)? else {
        return Ok(None);
    };
    if allowed.contains(&text.as_str()) {
        return Ok(Some(text));
    }
    Err(invalid_field(
        &member(field),
        format!("{field} is one of {}.", allowed.join(", ")),
    ))
}

pub(super) fn tier_of(body: &Map<String, Value>) -> Result<Option<String>> {
    one_of(body, "tier", &["library", "feed"])
}

pub(super) fn read_only_reason_of(body: &Map<String, Value>) -> Result<Option<Option<String>>> {
    match body.get("read_only_reason") {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(text)) if items::holds_reason(text) => Ok(Some(Some(text.clone()))),
        Some(_) => Err(invalid_field(
            "/read_only_reason",
            "read_only_reason is null or text of 1 to 500 characters, not only spaces.",
        )),
    }
}

fn number_of(body: &Map<String, Value>, field: &str) -> Result<Option<f64>> {
    match body.get(field) {
        None => Ok(None),
        Some(value) => value
            .as_f64()
            .map(Some)
            .ok_or_else(|| invalid_field(&member(field), format!("{field} must be a number."))),
    }
}

pub(super) fn version_of(body: &Map<String, Value>) -> Result<Option<i64>> {
    match body.get("version") {
        None => Ok(None),
        Some(value) => whole_of(value)
            .filter(|version| *version >= 0)
            .map(Some)
            .ok_or_else(|| invalid_field("/version", whole_range("version", 0))),
    }
}

const FINGERPRINT_FORM: &str =
    "is the scheme number 1, a colon and 64 lowercase hexadecimal digits.";

fn fingerprint_text(text: Option<&str>, path: &str) -> Result<Digest> {
    let field = pointer::dotted(path);
    text.and_then(fingerprint::parse)
        .ok_or_else(|| invalid_field(path, format!("{field} {FINGERPRINT_FORM}")))
}

fn needs_version(path: &str, beside: &str) -> Refusal {
    let field = pointer::dotted(path);
    invalid_field(
        path,
        format!("{field} names the content of the {beside} beside it, so it needs a {beside}."),
    )
}

pub(super) fn fingerprint_of(
    body: &Map<String, Value>,
    field: &str,
    beside: &str,
) -> Result<Option<Digest>> {
    let Some(sent) = body.get(field) else {
        return Ok(None);
    };
    let path = member(field);
    let digest = fingerprint_text(sent.as_str(), &path)?;
    match body.get(beside) {
        None => Err(needs_version(&path, beside)),
        Some(version) if version.as_i64() == Some(0) => Err(invalid_field(
            &path,
            format!(
                "{field} names the content of a {beside} that exists, so it cannot sit beside {beside} 0."
            ),
        )),
        Some(_) => Ok(Some(digest)),
    }
}

pub(super) fn base_in(
    pairs: &[(String, String)],
    version: Option<i64>,
    field: &str,
    beside: &str,
) -> Result<Option<Base>> {
    let sent = pairs.iter().find(|(name, _)| name == field);
    let fingerprint = sent
        .map(|(_, text)| fingerprint_text(Some(text), field))
        .transpose()?;
    match (version, fingerprint) {
        (None, Some(_)) => Err(needs_version(field, beside)),
        (None, None) => Ok(None),
        (Some(version), fingerprint) => Ok(Some(Base {
            version,
            fingerprint,
        })),
    }
}

pub(super) fn time_of(body: &Map<String, Value>) -> Result<Option<String>> {
    let Some(text) = text_of(body, "occurred_at")? else {
        return Ok(None);
    };
    time::rfc3339(&text, "occurred_at")
        .map(Some)
        .map_err(|error| invalid_field("/occurred_at", error.message))
}

fn edges_of(body: &Map<String, Value>) -> Result<Option<Inline>> {
    let Some(sent) = body.get("edges") else {
        return Ok(None);
    };
    let Value::Object(listed) = sent else {
        return Err(invalid_field("/edges", "edges must be an object."));
    };
    let mut inline = Inline::default();
    for (edge_type, targets) in listed {
        let path = format!("/edges/{}", token(edge_type));
        inline
            .listed
            .push((edge_type.clone(), strings_of(targets, &path)?));
    }
    Ok(Some(inline))
}

pub(super) fn inline_of(body: &Map<String, Value>) -> Result<Option<Inline>> {
    let mut edges = edges_of(body)?;
    let read = read_edges_of(body, edges.as_ref())?;
    if let Some(edges) = &mut edges {
        edges.read = read;
    }
    Ok(edges)
}

fn read_edges_of(
    body: &Map<String, Value>,
    edges: Option<&Inline>,
) -> Result<Vec<(String, ReadEdges)>> {
    let Some(sent) = body.get("read_edges") else {
        return Ok(Vec::new());
    };
    let Value::Object(named) = sent else {
        return Err(invalid_field(
            "/read_edges",
            "read_edges must be an object.",
        ));
    };
    let mut read = Vec::new();
    for (edge_type, entries) in named {
        let field = format!("read_edges.{edge_type}");
        let path = format!("/read_edges/{}", token(edge_type));
        let refused = || {
            invalid_field(
                &path,
                format!(
                    "{field} must be a list of edges, each only an id, a version of at least 1 \
                     and an optional fingerprint."
                ),
            )
        };
        let mut held = ReadEdges::new();
        for entry in entries.as_array().ok_or_else(refused)? {
            let Some(entry) = entry.as_object().filter(|entry| {
                entry
                    .keys()
                    .all(|key| ["id", "version", "fingerprint"].contains(&key.as_str()))
            }) else {
                return Err(refused());
            };
            let id = entry
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(refused)?;
            let version = entry
                .get("version")
                .and_then(whole_of)
                .filter(|version| *version >= 1)
                .ok_or_else(refused)?;
            let fingerprint = match entry.get("fingerprint") {
                None => None,
                Some(sent) => Some(
                    sent.as_str()
                        .and_then(fingerprint::parse)
                        .ok_or_else(refused)?,
                ),
            };
            held.push(ReadEdge {
                id: id.to_string(),
                base: Base {
                    version,
                    fingerprint,
                },
            });
        }
        let replaced =
            edges.is_some_and(|edges| edges.listed.iter().any(|(listed, _)| listed == edge_type));
        if !replaced {
            return Err(invalid_field(
                &path,
                format!("{field} names an edge type that edges does not replace."),
            ));
        }
        read.push((edge_type.clone(), held));
    }
    Ok(read)
}

pub(super) fn properties_of(body: &mut Map<String, Value>) -> Result<Option<Map<String, Value>>> {
    match body.remove("properties") {
        None => Ok(None),
        Some(Value::Object(properties)) => {
            validation::property_names(&properties).map_err(ruled)?;
            Ok(Some(properties))
        }
        Some(_) => Err(invalid_field(
            "/properties",
            "properties must be an object.",
        )),
    }
}

pub(super) fn strings_of(value: &Value, path: &str) -> Result<Vec<String>> {
    let field = pointer::dotted(path);
    let refused = || invalid_field(path, format!("{field} must be a list of strings."));
    value
        .as_array()
        .ok_or_else(refused)?
        .iter()
        .map(|entry| entry.as_str().map(str::to_string).ok_or_else(refused))
        .collect()
}

pub(super) fn tags_of(value: &Value) -> Result<Vec<String>> {
    let tags = strings_of(value, "/tags")?;
    validation::tags(&tags).map_err(ruled)?;
    Ok(tags)
}

pub(super) fn declared_type(body: &Map<String, Value>) -> Result<Option<String>> {
    let declared = text_of(body, "type")?;
    if let Some(type_id) = &declared {
        check_id(type_id, "/type")?;
    }
    Ok(declared)
}

const COPY_TAKEN: [&str; 6] = ["source", "source_id", "version", "mode", "state", "edges"];

fn copy_of(object: &mut Map<String, Value>) -> Result<Option<String>> {
    let Some(named) = object.shift_remove("conflicted_copy_of") else {
        return Ok(None);
    };
    let Some(original) = named.as_str() else {
        return Err(invalid_field(
            "/conflicted_copy_of",
            "conflicted_copy_of is the id of the item to keep the copy beside.",
        ));
    };
    validation::id("conflicted_copy_of", original).map_err(ruled)?;
    if let Some(field) = COPY_TAKEN.iter().find(|field| object.contains_key(**field)) {
        return Err(invalid_field(
            &member(field),
            format!(
                "A conflicted copy takes its {field} from the original, so a request for one names none."
            ),
        ));
    }
    Ok(Some(original.to_string()))
}

/// `exact` checks the original number spelling before parsing loses it.
pub(super) fn put_from(
    object: Map<String, Value>,
    exact: impl FnOnce() -> Result<()>,
) -> Result<Put> {
    let Some(type_id) = declared_type(&object)? else {
        return Err(missing_member("type"));
    };
    let mut sent = only_declared(object, &CREATE_FIELDS)?;
    exact()?;
    let properties = properties_of(&mut sent)?;
    let id = text_of(&sent, "id")?;
    if let Some(id) = &id {
        validation::id("id", id).map_err(ruled)?;
    }
    let create_only = match text_of(&sent, "mode")?.as_deref() {
        None | Some("upsert") => false,
        Some("create_only") => true,
        Some(_) => return Err(invalid_field("/mode", "mode is upsert or create_only.")),
    };
    Ok(Put {
        type_id,
        properties,
        id,
        state: text_of(&sent, "state")?,
        occurred_at: time_of(&sent)?,
        source: text_of(&sent, "source")?,
        source_id: text_of(&sent, "source_id")?,
        create_only,
        version: version_of(&sent)?,
        fingerprint: fingerprint_of(&sent, "fingerprint", "version")?,
        tier: tier_of(&sent)?,
        capture_latitude: number_of(&sent, "capture_latitude")?,
        capture_longitude: number_of(&sent, "capture_longitude")?,
        tags: sent.get("tags").map(tags_of).transpose()?,
        read_tags: None,
        edges: inline_of(&sent)?,
        read_only_reason: read_only_reason_of(&sent)?,
    })
}

pub async fn create(State(app): State<Arc<App>>, caller: Caller, sent: Sent) -> Answer {
    caller.require_reach()?;
    let (door, who) = (app.clone(), caller.clone());
    keyed(&app, &caller, sent, |claim, uri, body| async move {
        query::only(&uri, &[])?;
        let mut object = body.object(Bag::Properties)?;
        let original = copy_of(&mut object)?;
        let put = Box::new(put_from(object, || {
            body.refuse_inexact_numbers(Bag::Properties)
        })?);
        let change = match original {
            Some(original) => {
                let id = put.id.clone().ok_or_else(|| missing_member("id"))?;
                Change::Copy { original, id, put }
            }
            None => Change::Put(put),
        };
        write::run(&door, &who, claim, change).await
    })
    .await
}

fn settle_of(uri: &Uri) -> Result<Settle> {
    query::only(uri, &["conflict"])?;
    let named = query::pairs(uri)?
        .into_iter()
        .find(|(name, _)| name == "conflict");
    match named.as_ref().map(|(_, value)| value.as_str()) {
        None => Ok(Settle::Refuse),
        Some("auto") => Ok(Settle::Automatically),
        Some(_) => Err(invalid_field("conflict", "conflict must be auto.")),
    }
}

fn cleared_refusal(error: RuleError) -> Refusal {
    let both: Vec<String> = error
        .fields
        .iter()
        .filter(|field| field.code == field_code::SET_AND_CLEARED)
        .filter_map(|field| pointer::steps(&field.path).pop())
        .collect();
    let refusal = ruled(error);
    if both.is_empty() {
        refusal
    } else {
        refusal.with_detail("clear_properties", both)
    }
}

fn update_of(id: String, settle: Settle, body: &ReadBody) -> Result<Update> {
    update_from(id, settle, body.object(Bag::Properties)?, || {
        body.refuse_inexact_numbers(Bag::Properties)
    })
}

pub(super) fn update_from(
    id: String,
    settle: Settle,
    sent: Map<String, Value>,
    exact: impl FnOnce() -> Result<()>,
) -> Result<Update> {
    if !sent.contains_key("version") {
        return Err(missing_member("version"));
    }
    let version = version_of(&sent)?.unwrap_or_default();
    let fingerprint = fingerprint_of(&sent, "fingerprint", "version")?;
    let mut sent = only_declared(sent, &UPDATE_FIELDS)?;
    check_item_id(&id)?;
    exact()?;
    let properties = properties_of(&mut sent)?;
    let clear = sent
        .get("clear_properties")
        .map(|names| strings_of(names, "/clear_properties"))
        .transpose()?
        .unwrap_or_default();
    let retype = match sent.get("retype") {
        None => false,
        Some(Value::Bool(retype)) => *retype,
        Some(_) => return Err(invalid_field("/retype", "retype must be true or false.")),
    };
    let (tier, occurred, source_id) = (
        tier_of(&sent)?,
        sent.get("occurred_at").cloned(),
        text_of(&sent, "source_id")?,
    );
    let read_only_reason = read_only_reason_of(&sent)?;
    let mut edges = edges_of(&sent)?;
    if properties.is_none()
        && clear.is_empty()
        && edges.as_ref().is_none_or(|edges| edges.listed.is_empty())
        && tier.is_none()
        && occurred.is_none()
        && source_id.is_none()
        && read_only_reason.is_none()
        && !retype
    {
        return Err(Refusal::validation(
            "At least one of `properties`, `clear_properties`, `edges`, `tier`, `occurred_at`, \
             `source_id`, `read_only_reason`, or `retype` is required.",
        ));
    }
    let read = read_edges_of(&sent, edges.as_ref())?;
    if let Some(edges) = &mut edges {
        edges.read = read;
    }
    let none = Map::new();
    validation::cleared_names(&clear, properties.as_ref().unwrap_or(&none))
        .map_err(cleared_refusal)?;
    let occurred_at = time_of(&sent)?;
    let type_id = declared_type(&sent)?;
    if retype && type_id.is_none() {
        return Err(invalid_field(
            "/type",
            "retype needs the type to move the item to",
        ));
    }
    let replace = match text_of(&sent, "properties_mode")?.as_deref() {
        None | Some("merge") => false,
        Some("replace") => true,
        Some(_) => {
            return Err(invalid_field(
                "/properties_mode",
                "properties_mode is merge or replace.",
            ));
        }
    };
    let exact = match text_of(&sent, "version_match")?.as_deref() {
        None => false,
        Some("exact") => true,
        Some(_) => return Err(invalid_field("/version_match", "version_match is exact.")),
    };
    Ok(Update {
        id,
        properties,
        clear,
        replace,
        type_id,
        retype,
        version,
        fingerprint,
        exact,
        tier,
        occurred_at,
        source_id,
        settle,
        edges,
        read_only_reason,
    })
}

pub async fn update(
    State(app): State<Arc<App>>,
    caller: Caller,
    Named(id): Named<String>,
    sent: Sent,
) -> Answer {
    let (door, who) = (app.clone(), caller.clone());
    keyed(&app, &caller, sent, |claim, uri, body| async move {
        let settle = settle_of(&uri)?;
        let update = update_of(id, settle, &body)?;
        write::run(&door, &who, claim, Change::Update(Box::new(update))).await
    })
    .await
}

fn detail_of(uri: &Uri) -> Result<Detail> {
    query::only(uri, &["include", "state"])?;
    let mut detail = Detail::default();
    for (name, value) in query::pairs(uri)? {
        if name != "include" {
            continue;
        }
        for token in value.split(',').map(str::trim) {
            match token {
                // Every item read carries these, asked for or not.
                "" | "metadata" | "edges" => {}
                "versions" => detail.versions = true,
                "backrefs" => detail.backrefs = true,
                "neighbors" => detail.neighbors = true,
                "writer" => detail.writer = true,
                "reading" => detail.reading = true,
                "display" => detail.display = true,
                other => {
                    return Err(invalid_field(
                        "include",
                        format!("include does not take {other}."),
                    ));
                }
            }
        }
    }
    Ok(detail)
}

pub async fn read(
    State(app): State<Arc<App>>,
    caller: Caller,
    Named(id): Named<String>,
    uri: Uri,
) -> Answer {
    caller.require_reach()?;
    let include = detail_of(&uri)?;
    let params = Params::from_pairs(query::pairs(&uri)?, &["include", "state"])?;
    let states = params.one("state")?.map(states_of).transpose()?;
    check_item_id(&id)?;
    let answer = items::detail(&app, &caller, id, include, Door::Get(states)).await?;
    Ok(sliced_answer(answer))
}

fn limit_of(uri: &Uri) -> Result<i64> {
    let named = query::pairs(uri)?
        .into_iter()
        .find(|(name, _)| name == "limit");
    let Some((_, limit)) = named else {
        return Ok(HISTORY_PAGE);
    };
    limit
        .parse()
        .ok()
        .filter(|limit| (1..=MAX_HISTORY_PAGE).contains(limit))
        .ok_or_else(|| {
            invalid_field(
                "limit",
                format!("limit is a whole number from 1 to {MAX_HISTORY_PAGE}."),
            )
        })
}

pub async fn versions(
    State(app): State<Arc<App>>,
    caller: Caller,
    Named(id): Named<String>,
    uri: Uri,
) -> Answer {
    caller.require_reach()?;
    query::only(&uri, &["limit", "cursor"])?;
    let limit = limit_of(&uri)?;
    check_item_id(&id)?;
    let cursor = query::pairs(&uri)?
        .into_iter()
        .find(|(name, _)| name == "cursor")
        .map(|(_, cursor)| cursor);
    let answer = items::history(&app, &caller, id, limit, cursor).await?;
    Ok(text_answer(StatusCode::OK, answer))
}

fn many_of(sent: &Map<String, Value>) -> Result<Many> {
    let mut many = Many::default();
    let Some(include) = sent.get("include") else {
        return Ok(many);
    };
    for token in strings_of(include, "/include")? {
        match token.as_str() {
            "metadata" => many.metadata = true,
            "extensions" => many.extensions = true,
            "edges" => many.edges = true,
            "hidden" => many.hidden = true,
            "writer" => many.writer = true,
            "display" => many.display = true,
            other => {
                return Err(invalid_field(
                    "/include",
                    format!("include does not take {other}."),
                ));
            }
        }
    }
    Ok(many)
}

fn ids_of(sent: &Map<String, Value>) -> Result<Vec<String>> {
    let Some(ids) = sent.get("ids") else {
        return Err(missing_field("ids"));
    };
    let Some(listed) = ids.as_array() else {
        return Err(Refusal::validation("ids must be a list."));
    };
    if listed.len() > MAX_BULK_IDS {
        return Err(
            Refusal::validation(format!("Maximum {MAX_BULK_IDS} ids per call"))
                .with_detail("cap", MAX_BULK_IDS)
                .with_detail("provided", listed.len()),
        );
    }
    let ids = strings_of(ids, "/ids")?;
    for id in &ids {
        if validation::id("id", id).is_err() {
            return Err(
                Refusal::new(Code::InvalidId, format!("Invalid item id: {id}"))
                    .with_detail("id", id.as_str()),
            );
        }
    }
    Ok(ids)
}

pub async fn bulk_get(
    State(app): State<Arc<App>>,
    caller: Caller,
    uri: Uri,
    body: JsonBody,
) -> Answer {
    query::only(&uri, &[])?;
    let sent = body.object(&BULK_GET_FIELDS).await?;
    let ids = ids_of(&sent)?;
    let include = many_of(&sent)?;
    let answer = items::bulk_get(&app, &caller, ids, include).await?;
    Ok(sliced_answer(answer))
}

fn distinct(ids: Vec<String>) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    ids.into_iter()
        .filter(|id| seen.insert(id.clone()))
        .collect()
}

pub async fn counts(
    State(app): State<Arc<App>>,
    caller: Caller,
    uri: Uri,
    body: JsonBody,
) -> Answer {
    query::only(&uri, &[])?;
    let sent = body.object(&COUNT_FIELDS).await?;
    let ids = distinct(ids_of(&sent)?);
    let named: Vec<&str> = COUNT_FIELDS[1..]
        .iter()
        .copied()
        .filter(|field| sent.contains_key(*field))
        .collect();
    let [field] = named.as_slice() else {
        return Err(
            Refusal::validation("Name exactly one of backref, edge and table.")
                .with_detail("fields", json!(&COUNT_FIELDS[1..]))
                .into(),
        );
    };
    let text = text_of(&sent, field)?.unwrap_or_default();
    let counted = match *field {
        "table" => {
            if !marfa_rules::catalog::api_name(&text) {
                return Err(invalid_field(
                    "/table",
                    "table is a lowercase letter and then at most 63 lowercase letters, digits and underscores.",
                )
                .into());
            }
            Counted::Table(text)
        }
        _ => {
            if !marfa_rules::filter::edge_type_named(&text) {
                return Err(invalid_field(
                    &member(field),
                    format!("{field} names an edge type: not blank, with no space and no closing bracket."),
                )
                .into());
            }
            if *field == "backref" {
                Counted::Backref(text)
            } else {
                Counted::Edge(text)
            }
        }
    };
    let counts = run_counts(&app, &caller, ids, counted).await?;
    let counts: Vec<Value> = counts
        .into_iter()
        .map(|count| {
            let mut entry = json!({ "id": count.id, "total": count.total });
            if let Some(groups) = count.groups {
                let named: Map<String, Value> = marfa_rules::catalog::STATUS_GROUPS
                    .iter()
                    .zip(groups)
                    .map(|(group, held)| ((*group).to_string(), Value::from(held)))
                    .collect();
                entry["status_groups"] = Value::Object(named);
            }
            entry
        })
        .collect();
    Ok(json_answer(StatusCode::OK, &json!({ "counts": counts })))
}

pub async fn titles(
    State(app): State<Arc<App>>,
    caller: Caller,
    uri: Uri,
    body: JsonBody,
) -> Answer {
    query::only(&uri, &[])?;
    let sent = body.object(&TITLE_FIELDS).await?;
    let Some(listed) = sent.get("names") else {
        return Err(missing_field("names").into());
    };
    let wanted = strings_of(listed, "/names")?;
    if wanted.len() > MAX_TITLE_NAMES {
        return Err(invalid_field(
            "/names",
            format!("Maximum {MAX_TITLE_NAMES} names per call"),
        )
        .into());
    }
    if wanted
        .iter()
        .any(|name| name.chars().count() > names::MAX_NAME_LENGTH)
    {
        return Err(invalid_field(
            "/names",
            format!(
                "A name must contain at most {} characters",
                names::MAX_NAME_LENGTH
            ),
        )
        .into());
    }
    let answer = items::titles(&app, &caller, wanted).await?;
    Ok(sliced_answer(answer))
}

pub async fn holders(
    State(app): State<Arc<App>>,
    caller: Caller,
    uri: Uri,
    body: JsonBody,
) -> Answer {
    query::only(&uri, &[])?;
    let sent = body.object(&HOLDER_FIELDS).await?;
    let Some(listed) = sent.get("hashes") else {
        return Err(missing_field("hashes").into());
    };
    let wanted = strings_of(listed, "/hashes")?;
    if wanted.len() > MAX_HOLDER_HASHES {
        return Err(invalid_field(
            "/hashes",
            format!("Maximum {MAX_HOLDER_HASHES} hashes per call"),
        )
        .into());
    }
    let hashes = wanted
        .iter()
        .map(|hash| {
            Hash::parse(hash).map_err(|_| {
                invalid_field(
                    "/hashes",
                    "A hash is sha256: and 64 lowercase hexadecimal digits".to_string(),
                )
            })
        })
        .collect::<Result<Vec<_>>>()?;
    let answer = items::holders(&app, &caller, hashes).await?;
    Ok(sliced_answer(answer))
}

pub async fn addresses(
    State(app): State<Arc<App>>,
    caller: Caller,
    uri: Uri,
    body: JsonBody,
) -> Answer {
    query::only(&uri, &[])?;
    let sent = body.object(&ADDRESS_FIELDS).await?;
    let Some(listed) = sent.get("addresses") else {
        return Err(missing_field("addresses").into());
    };
    let listed = strings_of(listed, "/addresses")?;
    if listed.is_empty() || listed.len() > MAX_ADDRESSES {
        return Err(invalid_field(
            "/addresses",
            format!("Send from 1 to {MAX_ADDRESSES} addresses."),
        )
        .into());
    }
    let mut addresses = Vec::with_capacity(listed.len());
    for (at, sent) in listed.into_iter().enumerate() {
        let Some(normalized) = marfa_rules::address::normalized(&sent) else {
            return Err(invalid_field(
                &format!("/addresses/{at}"),
                format!(
                    "addresses[{at}] is not an absolute URL. Send the page's full address, such as \
                     https://example.com/page."
                ),
            )
            .into());
        };
        addresses.push(items::Address { sent, normalized });
    }
    let states = match sent.get("state") {
        None => vec!["active".to_string(), "archived".to_string()],
        Some(named) => {
            let mut states = strings_of(named, "/state")?;
            if let Some(other) = states
                .iter()
                .find(|state| !ADDRESS_STATES.contains(&state.as_str()))
            {
                return Err(invalid_field(
                    "/state",
                    format!("{other} is not a state: name active, archived, trashed or revoked."),
                )
                .into());
            }
            states.sort();
            states.dedup();
            if states.is_empty() {
                return Err(invalid_field("/state", "state names at least one state.").into());
            }
            states
        }
    };
    let fields = match sent.get("fields") {
        None => None,
        Some(named) => {
            let fields = strings_of(named, "/fields")?;
            if fields.is_empty()
                || fields.len() > MAX_ADDRESS_FIELDS
                || fields.iter().any(|field| field.trim().is_empty())
            {
                return Err(invalid_field(
                    "/fields",
                    format!("fields names from 1 to {MAX_ADDRESS_FIELDS} fields, none blank."),
                )
                .into());
            }
            Some(fields)
        }
    };
    let types = match sent.get("type") {
        None => None,
        Some(named) => {
            let named = strings_of(named, "/type")?;
            let refused =
                |error: marfa_rules::error::RuleError| invalid_field("/type", error.message);
            let entries = marfa_rules::query::type_entries(&named).map_err(refused)?;
            let types = entries
                .into_iter()
                .map(|entry| {
                    marfa_rules::query::list_entry(entry)
                        .map(str::to_string)
                        .map_err(refused)
                })
                .collect::<Result<Vec<_>>>()?;
            Some(types)
        }
    };
    let mut hidden = false;
    if let Some(include) = sent.get("include") {
        for token in strings_of(include, "/include")? {
            if token != "hidden" {
                return Err(invalid_field(
                    "/include",
                    format!("include does not take {token}: it takes hidden."),
                )
                .into());
            }
            hidden = true;
        }
    }
    let query = items::AddressQuery {
        addresses,
        states,
        fields,
        types,
        hidden,
    };
    let answer = items::find_by_address(&app, &caller, query, false).await?;
    Ok(sliced_answer(answer))
}

pub async fn set_tags(
    State(app): State<Arc<App>>,
    caller: Caller,
    Named(id): Named<String>,
    sent: Sent,
) -> Answer {
    let (door, who) = (app.clone(), caller.clone());
    keyed(&app, &caller, sent, |claim, uri, body| async move {
        query::only(&uri, &[])?;
        let sent = only_declared(body.object(Bag::Properties)?, &REPLACE_TAG_FIELDS)?;
        check_item_id(&id)?;
        let tags = sent
            .get("tags")
            .map(tags_of)
            .transpose()?
            .unwrap_or_default();
        // An archive restore can leave a tag the bound refuses, so `read_tags` is not held to it.
        let read_tags = sent
            .get("read_tags")
            .map(|read| strings_of(read, "/read_tags"))
            .transpose()?;
        let change = Change::SetTags {
            id,
            tags,
            read_tags,
        };
        write::run(&door, &who, claim, change).await
    })
    .await
}

pub(super) fn named_version(uri: &Uri) -> Result<Option<i64>> {
    query::only(uri, &["version"])?;
    version_in(&query::pairs(uri)?)
}

fn version_in(pairs: &[(String, String)]) -> Result<Option<i64>> {
    let named = pairs.iter().find(|(name, _)| name == "version");
    let Some((_, version)) = named else {
        return Ok(None);
    };
    version
        .parse()
        .ok()
        .filter(|version| *version >= 1)
        .map(Some)
        .ok_or_else(|| invalid_field("version", "version is a whole number of 1 or more."))
}

pub(super) fn named_base(uri: &Uri) -> Result<Option<Base>> {
    query::only(uri, &["version", "fingerprint"])?;
    let pairs = query::pairs(uri)?;
    base_in(&pairs, version_in(&pairs)?, "fingerprint", "version")
}

fn named_read_revision(uri: &Uri) -> Result<Option<String>> {
    query::only(uri, &["read_revision"])?;
    let named: Vec<String> = query::pairs(uri)?
        .into_iter()
        .filter(|(name, _)| name == "read_revision")
        .map(|(_, revision)| revision)
        .collect();
    match named.as_slice() {
        [] => Ok(None),
        [revision] if items::revision_form(revision) => Ok(Some(revision.clone())),
        _ => Err(invalid_field(
            "read_revision",
            "Name read_revision once, as the revision a read of the namespace answered.",
        )),
    }
}

pub async fn add_tags(
    State(app): State<Arc<App>>,
    caller: Caller,
    Named(id): Named<String>,
    sent: Sent,
) -> Answer {
    let (door, who) = (app.clone(), caller.clone());
    keyed(&app, &caller, sent, |claim, uri, body| async move {
        let base = named_base(&uri)?;
        let sent = only_declared(body.object(Bag::Properties)?, &TAG_FIELDS)?;
        check_item_id(&id)?;
        let Some(tags) = sent.get("tags") else {
            return Err(missing_member("tags"));
        };
        let tags = tags_of(tags)?;
        if tags.is_empty() {
            return Err(invalid_field(
                "/tags",
                "tags must be a non-empty array of strings",
            ));
        }
        write::run(&door, &who, claim, Change::AddTags { id, tags, base }).await
    })
    .await
}

pub async fn remove_tag(
    State(app): State<Arc<App>>,
    caller: Caller,
    Named((id, tag)): Named<(String, String)>,
    sent: Sent,
) -> Answer {
    let (door, who) = (app.clone(), caller.clone());
    keyed(&app, &caller, sent, |claim, uri, _| async move {
        let base = named_base(&uri)?;
        check_item_id(&id)?;
        write::run(&door, &who, claim, Change::RemoveTag { id, tag, base }).await
    })
    .await
}

pub async fn extensions(
    State(app): State<Arc<App>>,
    caller: Caller,
    Named(id): Named<String>,
    uri: Uri,
) -> Answer {
    query::only(&uri, &[])?;
    check_item_id(&id)?;
    let answer = items::extensions(&app, &caller, id).await?;
    Ok(text_answer(StatusCode::OK, answer))
}

pub async fn extension(
    State(app): State<Arc<App>>,
    caller: Caller,
    Named((id, namespace)): Named<(String, String)>,
    uri: Uri,
) -> Answer {
    query::only(&uri, &[])?;
    check_item_id(&id)?;
    let answer = items::extension(&app, &caller, id, namespace).await?;
    Ok(text_answer(StatusCode::OK, answer))
}

pub async fn set_extension(
    State(app): State<Arc<App>>,
    caller: Caller,
    Named((id, namespace)): Named<(String, String)>,
    sent: Sent,
) -> Answer {
    let (door, who) = (app.clone(), caller.clone());
    keyed(&app, &caller, sent, |claim, uri, body| async move {
        let read_revision = named_read_revision(&uri)?;
        let data = body.object(Bag::Whole)?;
        check_item_id(&id)?;
        body.refuse_inexact_numbers(Bag::Whole)?;
        let change = Change::SetExtension {
            id,
            namespace,
            data,
            read_revision,
        };
        write::run(&door, &who, claim, change).await
    })
    .await
}

pub async fn clear_extension(
    State(app): State<Arc<App>>,
    caller: Caller,
    Named((id, namespace)): Named<(String, String)>,
    sent: Sent,
) -> Answer {
    let (door, who) = (app.clone(), caller.clone());
    keyed(&app, &caller, sent, |claim, uri, _| async move {
        let read_revision = named_read_revision(&uri)?;
        check_item_id(&id)?;
        let change = Change::ClearExtension {
            id,
            namespace,
            read_revision,
        };
        write::run(&door, &who, claim, change).await
    })
    .await
}

pub async fn tags(State(app): State<Arc<App>>, caller: Caller, uri: Uri) -> Answer {
    query::only(&uri, &["cursor"])?;
    let answer = items::tag_counts(&app, &caller, named_in(&uri, "cursor")?).await?;
    Ok(text_answer(StatusCode::OK, answer))
}

#[cfg(test)]
mod tests {
    use super::canonical_path;

    #[test]
    fn a_path_has_one_spelling() {
        assert_eq!(canonical_path("/items/a/tags/%2d x"), "/items/a/tags/-%20x");
        assert_eq!(canonical_path("/items/a/tags/%ff"), "/items/a/tags/%ff");
        assert_eq!(canonical_path("/items/a/tags/%7E%2F"), "/items/a/tags/~%2F");
    }
}
