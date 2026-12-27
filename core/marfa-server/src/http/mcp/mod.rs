mod results;
mod rpc;
mod tools;

use std::sync::Arc;

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::header::{ALLOW, CONNECTION, ORIGIN, WWW_AUTHENTICATE};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::Response;
use marfa_rules::json_text;
use serde_json::{Map, Value, json};

use super::answer::{Unhandled, refusal_answer};
use super::auth::visit_of;
use super::body::{Arrival, JsonBody};
use super::caller::{forget, identify, refused};
use super::query;
use super::room::{BodyRoom, before_answer, until_sent};
use crate::app::App;
use crate::app::access::{Caller, unauthorized};
use crate::app::auth::Visit;
use crate::app::oauth::clients::page_approved;
use crate::app::oauth::scope::{Registries, ScopeSet};
use crate::app::provenance;
use crate::app::refusal::{Code, Refusal};
use crate::app::room::carrying;
use results::{Outcome, Stop, call_result};
use rpc::{Call, Entry, Era, Glimpse, Reply};

use tools::Group;

const SERVER_NAME: &str = "marfa";
const SERVER_TITLE: &str = "Marfa";
const GLIMPSE_BYTES: usize = 64 * 1024;
const SERVER_INFO_KEY: &str = "io.modelcontextprotocol/serverInfo";

fn resource_metadata(app: &App, group: Group) -> String {
    format!(
        "{}/.well-known/oauth-protected-resource{}",
        app.addresses().sign_in().origin(),
        group.path()
    )
}

fn challenged(mut response: Response, challenge: &str) -> Response {
    if let Ok(value) = HeaderValue::from_str(challenge) {
        response.headers_mut().insert(WWW_AUTHENTICATE, value);
    }
    response
}

fn unauthenticated(app: &App, group: Group, refusal: &Refusal) -> Response {
    challenged(
        refusal_answer(refusal),
        &format!(
            "Bearer resource_metadata=\"{}\"",
            resource_metadata(app, group)
        ),
    )
}

async fn origin_allowed(app: &Arc<App>, headers: &HeaderMap) -> bool {
    let Some(origin) = headers.get(ORIGIN) else {
        return true;
    };
    let Ok(origin) = origin.to_str() else {
        return false;
    };
    if app
        .addresses()
        .all()
        .iter()
        .any(|address| address.origin() == origin)
    {
        return true;
    }
    page_approved(app, origin).await.unwrap_or(false)
}

fn foreign_origin() -> Response {
    refusal_answer(&Refusal::new(
        Code::Forbidden,
        "This origin may not call the MCP endpoint.",
    ))
}

fn server_info(app: &App) -> Value {
    json!({
        "name": SERVER_NAME,
        "title": SERVER_TITLE,
        "version": app.release(),
    })
}

fn capabilities(caller: &Caller, group: Group) -> Value {
    if tools::any_offered(caller, group) {
        json!({ "tools": {} })
    } else {
        json!({})
    }
}

/// A result of the 2026-07-28 revision says so; an earlier revision's does not know the member.
fn complete(era: Era, mut result: Map<String, Value>) -> Value {
    if era == Era::Modern {
        result.insert("resultType".into(), "complete".into());
    }
    Value::Object(result)
}

fn initialize(app: &App, caller: &Caller, group: Group, call: &Call) -> Value {
    let asked = call.params.get("protocolVersion").and_then(Value::as_str);
    let version = asked
        .filter(|version| rpc::LEGACY.contains(version))
        .unwrap_or(rpc::LEGACY[0]);
    json!({
        "protocolVersion": version,
        "capabilities": capabilities(caller, group),
        "serverInfo": server_info(app),
        "instructions": group.instructions(),
    })
}

fn discover(app: &App, caller: &Caller, group: Group) -> Value {
    let mut result = Map::new();
    result.insert("supportedVersions".into(), json!([rpc::MODERN]));
    result.insert("capabilities".into(), capabilities(caller, group));
    result.insert("instructions".into(), group.instructions().into());
    result.insert("ttlMs".into(), 0.into());
    result.insert("cacheScope".into(), "private".into());
    result.insert("_meta".into(), json!({ SERVER_INFO_KEY: server_info(app) }));
    complete(Era::Modern, result)
}

fn listing(era: Era, caller: &Caller, group: Group) -> Value {
    let mut result = Map::new();
    result.insert("tools".into(), Value::Array(tools::listing(caller, group)));
    if era == Era::Modern {
        result.insert("ttlMs".into(), 0.into());
        result.insert("cacheScope".into(), "private".into());
    }
    complete(era, result)
}

fn missing_scope(app: &App, stop: &Stop) -> Option<String> {
    let details = stop.refusal.as_ref()?.details.as_ref()?;
    let scope = match details.get("required_scope").and_then(Value::as_str) {
        Some(scope) => scope.to_string(),
        None => {
            let grant = details.get("grant")?;
            let name = grant.get("name").and_then(Value::as_str)?;
            let level = grant.get("level").and_then(Value::as_str)?;
            match grant.get("kind").and_then(Value::as_str)? {
                "type" => format!("{name}:{level}"),
                "edge_type" => format!("edge.{name}:{level}"),
                _ => return None,
            }
        }
    };
    Registries::of(&app.catalog_handle().load())
        .narrow(&ScopeSet::from_iter([scope.as_str()]))
        .dropped
        .is_empty()
        .then_some(scope)
}

fn step_up(app: &App, group: Group, scope: &str, stop: &Stop) -> Response {
    let refusal = stop.refusal.clone().unwrap_or_else(|| {
        Refusal::new(
            Code::Forbidden,
            "This credential lacks a scope this call needs.",
        )
    });
    challenged(
        refusal_answer(&refusal),
        &format!(
            "Bearer error=\"insufficient_scope\", scope=\"{scope}\", resource_metadata=\"{}\"",
            resource_metadata(app, group)
        ),
    )
}

fn faulted(mut response: Response, stop: &Stop) -> Response {
    if let Some(refusal) = stop
        .refusal
        .as_ref()
        .filter(|r| r.code == Code::InternalError)
        && let Some(fault) = &refusal.fault
    {
        response.extensions_mut().insert(Unhandled(fault.clone()));
    }
    response
}

async fn tool_call(
    app: &Arc<App>,
    caller: &Caller,
    group: Group,
    call: Call,
    visit: &Visit,
) -> Response {
    let Call {
        id,
        params,
        era,
        exact,
        ..
    } = call;
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return Reply::in_band(id, rpc::INVALID_PARAMS, "Invalid params: name is required.")
            .into_response();
    };
    let arguments = match params.get("arguments") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(arguments)) => arguments.clone(),
        Some(_) => {
            return Reply::in_band(
                id,
                rpc::INVALID_PARAMS,
                "Invalid params: arguments must be an object.",
            )
            .into_response();
        }
    };
    let Some(outcome): Option<Outcome> = provenance::through(
        "mcp",
        tools::call(app, caller, group, name, arguments, exact, visit),
    )
    .await
    else {
        return Reply::in_band(id, rpc::INVALID_PARAMS, format!("Unknown tool: {name}"))
            .into_response();
    };
    if let (Err(stop), Caller::App { .. }) = (&outcome, caller)
        && !stop.wrote
        && let Some(scope) = missing_scope(app, stop)
    {
        return step_up(app, group, &scope, stop);
    }
    let mut result = match call_result(&outcome) {
        Value::Object(result) => result,
        other => return Reply::result(id, other).into_response(),
    };
    if era == Era::Modern {
        result.insert("resultType".into(), "complete".into());
    }
    let response = Reply::result(id, Value::Object(result)).into_response();
    match &outcome {
        Err(stop) => faulted(response, stop),
        Ok(_) => response,
    }
}

async fn answer(
    app: &Arc<App>,
    caller: &Caller,
    group: Group,
    call: Call,
    visit: &Visit,
) -> Response {
    let reply = match (call.era, call.method.as_str()) {
        (_, "ping") => Reply::result(call.id, complete(call.era, Map::new())),
        (Era::Legacy, "initialize") => {
            Reply::result(call.id.clone(), initialize(app, caller, group, &call))
        }
        (Era::Modern, "server/discover") => Reply::result(call.id, discover(app, caller, group)),
        (era, "tools/list") => Reply::result(call.id, listing(era, caller, group)),
        (_, "tools/call") => return tool_call(app, caller, group, call, visit).await,
        _ => Reply::in_band(
            call.id,
            rpc::METHOD_NOT_FOUND,
            format!("Method not found: {}", call.method),
        ),
    };
    reply.into_response()
}

async fn caller_of(
    app: &Arc<App>,
    group: Group,
    parts: &mut Parts,
) -> std::result::Result<Caller, Box<Response>> {
    match identify(parts, app).await {
        Ok(Some(caller @ (Caller::Key(_) | Caller::App { .. }))) => Ok(caller),
        Ok(None) => Err(Box::new(unauthenticated(app, group, &refused(parts)))),
        Ok(Some(_)) => Err(Box::new(unauthenticated(app, group, &unauthorized()))),
        Err(refusal) => Err(Box::new(refusal_answer(&refusal))),
    }
}

async fn post(app: Arc<App>, group: Group, request: Request) -> Response {
    let (mut parts, body) = request.into_parts();
    if !origin_allowed(&app, &parts.headers).await {
        return foreign_origin();
    }
    let first = match caller_of(&app, group, &mut parts).await {
        Ok(caller) => caller,
        Err(refused) => return *refused,
    };
    if let Err(refusal) = query::only(&parts.uri, &[]) {
        return refusal_answer(&refusal);
    }
    let sent = JsonBody::of(&app, &parts, body);
    let sender = first.credential_handle();
    let most = sent.keeps(GLIMPSE_BYTES);
    let mut room = match BodyRoom::of(&app, &mut parts, Some(sender.clone()), most).await {
        Ok(room) => room,
        Err(refusal) => return refusal_answer(&refusal),
    };
    let read = match sent.read_or_prefix(GLIMPSE_BYTES, &mut room).await {
        Ok(Arrival::Whole(read)) => read,
        Ok(Arrival::Past { limit, prefix }) => return past_the_limit(&prefix, limit),
        Err(stopped) => return axum::response::IntoResponse::into_response(stopped),
    };
    let body_held = match room.of_json(read.bytes()).await {
        Ok(held) => held,
        Err(refusal) => return refusal_answer(&refusal),
    };
    let held = match before_answer(&app, &mut parts, &sender).await {
        Ok(held) => held,
        Err(refusal) => return refusal_answer(&refusal),
    };
    forget(&mut parts);
    let caller = match caller_of(&app, group, &mut parts).await {
        Ok(caller) => caller,
        Err(refused) => return *refused,
    };
    let visit = visit_of(&parts);
    let headers = parts.headers;
    if json_text::too_deep(read.bytes()) {
        return unreadable(false);
    }
    if json_text::ill_formed_at(read.bytes()).is_some() {
        return unreadable(true);
    }
    if !read.declares_json() {
        return rpc::not_json().into_response();
    }
    match rpc::classify(&headers, read.bytes()) {
        Entry::Rejected(reply) => reply.into_response(),
        Entry::Notification => {
            let mut accepted = Response::new(Body::empty());
            *accepted.status_mut() = StatusCode::ACCEPTED;
            accepted
        }
        Entry::Call(call) => {
            // Boxed: a tool's future is too large to nest once more on a small stack.
            let answered = Box::pin(answer(&app, &caller, group, call, &visit));
            until_sent(carrying(body_held, answered).await, held)
        }
    }
}

fn past_the_limit(prefix: &[u8], limit: usize) -> Response {
    let mut response =
        rpc::too_large(Glimpse::of(prefix), limit, tools::IMPORT_NAME).into_response();
    response
        .headers_mut()
        .insert(CONNECTION, HeaderValue::from_static("close"));
    response
}

fn unreadable(is_text: bool) -> Response {
    let (code, message) = if is_text {
        (rpc::PARSE_ERROR, "Parse error")
    } else {
        (
            rpc::INVALID_REQUEST,
            "Bad Request: the request body is not a valid JSON-RPC message",
        )
    };
    Reply::error(StatusCode::BAD_REQUEST, Value::Null, code, message, None).into_response()
}

/// Without sessions or streams, GET and DELETE have no operation.
async fn only_post() -> Response {
    let mut response = Reply::error(
        StatusCode::METHOD_NOT_ALLOWED,
        Value::Null,
        -32000,
        "Method not allowed: this endpoint takes POST only.",
        None,
    )
    .into_response();
    response
        .headers_mut()
        .insert(ALLOW, HeaderValue::from_static("POST"));
    response
}

async fn post_items(State(app): State<Arc<App>>, request: Request) -> Response {
    post(app, Group::Items, request).await
}

async fn post_schema(State(app): State<Arc<App>>, request: Request) -> Response {
    post(app, Group::Schema, request).await
}

async fn post_admin(State(app): State<Arc<App>>, request: Request) -> Response {
    post(app, Group::Admin, request).await
}

pub fn doors() -> super::Routes {
    use super::doors::{Doors, post as post_to};
    Doors::new()
        .route(
            Group::Items.path(),
            post_to(post_items).get(only_post).delete(only_post),
        )
        .refusing(axum::http::Method::DELETE, Group::Items.path())
        .route(
            Group::Schema.path(),
            post_to(post_schema).get(only_post).delete(only_post),
        )
        .refusing(axum::http::Method::DELETE, Group::Schema.path())
        .route(
            Group::Admin.path(),
            post_to(post_admin).get(only_post).delete(only_post),
        )
        .refusing(axum::http::Method::DELETE, Group::Admin.path())
}
