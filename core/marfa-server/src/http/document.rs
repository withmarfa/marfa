use std::collections::BTreeSet;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::http::{Method, Request, StatusCode, header};
use serde_json::Value;
use tempfile::TempDir;
use tower::ServiceExt;

use super::doors::Doors;
use super::root::DOCUMENT;
use super::{
    control, control_doors, count_doors, folder_setting_doors, item_doors, overview_doors,
    public_doors, type_move_doors,
};
use crate::app::App;
use crate::settings::{Environment, Settings};

/// Routes served and not published, each with why.
const UNPUBLISHED: &[(&str, &str)] = &[
    (
        "POST /inbound/{token}",
        "a sender's delivery, which its address authorizes",
    ),
    ("GET /openapi.json", "the document itself"),
    (
        "GET /connect/oauth/callback",
        "where a provider sends the owner's browser back from a connector's sign-in, which its state authorizes",
    ),
    (
        "GET /.well-known/oauth-authorization-server",
        "RFC 8414 discovery",
    ),
    (
        "GET /.well-known/oauth-protected-resource",
        "RFC 9728 resource metadata, which a bearer challenge points at",
    ),
    (
        "GET /.well-known/oauth-protected-resource/{*path}",
        "the same for the resource at a path",
    ),
    (
        "POST /mcp",
        "the Model Context Protocol endpoint, which its own protocol describes",
    ),
    ("GET /mcp", "answers 405: the endpoint opens no stream"),
    ("DELETE /mcp", "answers 405: the endpoint holds no session"),
    (
        "POST /mcp/schema",
        "the Model Context Protocol endpoint of the schema tools, which its own protocol describes",
    ),
    (
        "GET /mcp/schema",
        "answers 405: the endpoint opens no stream",
    ),
    (
        "DELETE /mcp/schema",
        "answers 405: the endpoint holds no session",
    ),
    (
        "POST /mcp/admin",
        "the Model Context Protocol endpoint of the admin tools, which its own protocol describes",
    ),
    (
        "GET /mcp/admin",
        "answers 405: the endpoint opens no stream",
    ),
    (
        "DELETE /mcp/admin",
        "answers 405: the endpoint holds no session",
    ),
    ("GET /auth/sign-in", "the sign-in page"),
    (
        "POST /auth/sign-in",
        "password sign-in, by the sign-in page's form",
    ),
    ("POST /auth/sign-out", "a browser's sign-out"),
    (
        "POST /auth/confirm",
        "the dialog's answer, which renews a stale browser session",
    ),
    (
        "POST /auth/passkeys/registration/options",
        "the owner's passkey registration challenge",
    ),
    (
        "POST /auth/passkeys/registration",
        "the owner's passkey registration",
    ),
    (
        "POST /auth/passkeys/sign-in/options",
        "a passkey sign-in challenge",
    ),
    ("POST /auth/passkeys/sign-in", "passkey sign-in"),
    ("GET /auth/owner/passkeys", "the owner's passkeys page"),
    (
        "POST /auth/owner/password",
        "the passkeys page's password change",
    ),
    (
        "GET /auth/error",
        "the OAuth failure page a redirect lands on",
    ),
    (
        "GET /auth/forgot-password",
        "how to reset the owner's password, for a person who cannot sign in",
    ),
    ("GET /i/", "the page of an item's link with no id"),
    (
        "GET /i/{*id}",
        "the page an item's link opens, which names no operation",
    ),
    ("GET /auth/consent", "the consent screen"),
    ("POST /auth/consent", "its decision"),
    (
        "OPTIONS /oauth/register",
        "the preflight of the published registration",
    ),
    ("GET /auth/device", "the device-code entry page"),
    ("POST /auth/device", "its form post"),
    (
        "GET /auth/device/check",
        "the page that shows a device code to compare",
    ),
    (
        "POST /auth/device/check",
        "its confirmation that the code matches",
    ),
    ("GET /auth/device/consent", "the device consent screen"),
    ("POST /auth/device/consent", "its decision"),
    ("GET /setup", "first-party owner setup page"),
    (
        "POST /setup/claim",
        "same-origin owner setup form submission",
    ),
    (
        "POST /setup/exchange",
        "single-use browser handoff exchange",
    ),
    (
        "POST /setup/recover",
        "the owner recovery form, proved by a code from the server's log",
    ),
    (
        "GET /blobs/{hash}/fetch",
        "the signed link GET /blobs/{hash}/url answers",
    ),
    ("HEAD /blobs/{hash}/fetch", "the headers of that link"),
    (
        "GET /_control/setup/status",
        "the private control socket, outside the HTTP contract",
    ),
    ("POST /_control/setup/claim", "the private control socket"),
    ("POST /_control/setup/code", "the private control socket"),
    ("POST /_control/setup/ticket", "the private control socket"),
    ("POST /_control/owner/recover", "the private control socket"),
    (
        "GET /_control/test/clock",
        "the private control socket, with test hooks on",
    ),
    (
        "POST /_control/test/clock",
        "the private control socket, with test hooks on",
    ),
    (
        "GET /_control/test/faults",
        "the private control socket, with test hooks on",
    ),
    (
        "PUT /_control/test/faults",
        "the private control socket, with test hooks on",
    ),
    (
        "DELETE /_control/test/faults",
        "the private control socket, with test hooks on",
    ),
    (
        "GET /_control/test/database",
        "the private control socket, with test hooks on",
    ),
    (
        "GET /_control/test/blob-stores",
        "the private control socket, with test hooks on",
    ),
];

/// Published operations the router does not serve yet. An entry that becomes
/// served fails the test, so the list only shrinks.
const NOT_YET_SERVED: &[&str] = &[];

const METHODS: [&str; 8] = [
    "get", "put", "post", "delete", "options", "head", "patch", "trace",
];

const CONTROL_PREFIX: &str = "/_control/";

const LOCAL_MARK: &str = "x-marfa-local-command";

/// Doors that take no credential, which the private socket answers as it answers anyone.
const OPEN: &[&str] = &["GET /", "GET /health", "POST /owner"];

/// Doors on the shared router that the socket serves and refuses local authority, each with why.
/// The doors behind a type map are not listed: `content` finds them.
const REFUSES_LOCAL: &[(&str, &str)] = &[
    (
        "PUT /connector-hosts/self/connectors/{plugin}/sandbox",
        "a connector host's own key alone",
    ),
    (
        "POST /connectors/{id}/access-token",
        "the connector's own key alone",
    ),
    (
        "GET /connector-hosts/self",
        "a connector host's own key alone",
    ),
    (
        "POST /connector-hosts/self/connectors/{plugin}/key",
        "a connector host's own key alone",
    ),
    (
        "PUT /folders/{id}/status",
        "a report is kept under the sign-in that sent it",
    ),
    (
        "GET /keys/current",
        "describes the key that sent the request",
    ),
    (
        "POST /connectors",
        "a connector registers under the key its connector host minted for a plugin",
    ),
    (
        "POST /connectors/{id}/heartbeat",
        "the connector's own key alone",
    ),
    (
        "POST /connectors/{id}/runs",
        "the connector's own key alone",
    ),
    (
        "POST /connectors/{id}/hold",
        "the connector's own key alone",
    ),
    (
        "DELETE /connectors/{id}/hold",
        "the connector's own key alone",
    ),
    (
        "GET /connectors/{id}/state",
        "the connector's own key alone",
    ),
    (
        "PUT /connectors/{id}/state",
        "the connector's own key alone",
    ),
    (
        "GET /connectors/{id}/settings",
        "the connector's own key alone",
    ),
    (
        "POST /connectors/{id}/agreements",
        "the connector's own key alone",
    ),
    (
        "GET /connectors/{id}/agreements",
        "the connector's own key alone",
    ),
    (
        "POST /connectors/{id}/agreements/lookup",
        "the connector's own key alone",
    ),
    (
        "GET /connectors/{id}/agreements/purged",
        "the connector's own key alone",
    ),
    (
        "GET /connectors/{id}/deliveries",
        "the connector's own key alone",
    ),
    (
        "GET /connectors/{id}/deliveries/{delivery_id}/body",
        "the connector's own key alone",
    ),
    (
        "POST /connectors/{id}/deliveries/handled",
        "the connector's own key alone",
    ),
    ("POST /webhooks", "a subscription belongs to its maker"),
    (
        "PATCH /webhooks/{id}",
        "a subscription belongs to its maker",
    ),
    (
        "POST /webhooks/{id}/secret",
        "a subscription belongs to its maker",
    ),
    (
        "DELETE /webhooks/{id}",
        "a subscription belongs to its maker",
    ),
];

fn published() -> BTreeSet<String> {
    let document: Value = serde_json::from_str(DOCUMENT).unwrap();
    let mut found = BTreeSet::new();
    for (path, item) in document["paths"].as_object().unwrap() {
        for method in METHODS {
            if item.get(method).is_some() {
                found.insert(format!("{} {path}", method.to_uppercase()));
            }
        }
    }
    found
}

struct Served {
    _dir: TempDir,
    public: BTreeSet<String>,
    control: BTreeSet<String>,
    /// The doors behind a type map or a count, which answer a credential and never the local command.
    content: BTreeSet<String>,
    /// The public writes whose `X-Marfa-Instance-Id` the server judges.
    judged: BTreeSet<String>,
    socket: Router,
}

fn routes(doors: Doors) -> BTreeSet<String> {
    doors
        .served()
        .into_iter()
        .map(|door| format!("{} {}", door.method, door.path))
        .collect()
}

fn path(route: &str) -> &str {
    route.split_once(' ').unwrap().1
}

async fn served() -> Served {
    let dir = TempDir::new().unwrap();
    let database = dir.path().join("marfa.db");
    let blobs = dir.path().join("blobs");
    let socket = dir.path().join("s.sock");
    let settings = Settings::read(Environment::from_pairs(&[
        ("MARFA_DATABASE_PATH", database.to_str().unwrap()),
        ("MARFA_BLOB_PATH", blobs.to_str().unwrap()),
        ("MARFA_CONTROL_SOCKET", socket.to_str().unwrap()),
        ("MARFA_TEST_HOOKS", "true"),
        ("RATE_LIMIT_ENABLED", "false"),
    ]))
    .unwrap();
    let app: Arc<App> = App::start(settings).await.unwrap();
    Served {
        public: routes(public_doors(app.clone())),
        control: routes(control_doors(&app)),
        content: [
            routes(item_doors(app.clone())),
            routes(overview_doors(app.clone())),
            routes(count_doors(app.clone())),
            routes(folder_setting_doors(app.clone())),
            routes(type_move_doors(app.clone())),
        ]
        .into_iter()
        .flatten()
        .collect(),
        judged: public_doors(app.clone())
            .judged_writes()
            .into_iter()
            .flat_map(|(path, doors)| {
                doors
                    .into_iter()
                    .map(move |(method, _)| format!("{method} {path}"))
            })
            .collect(),
        socket: control(app),
        _dir: dir,
    }
}

fn listed(routes: &[&str]) -> BTreeSet<String> {
    routes.iter().map(|route| (*route).to_owned()).collect()
}

fn unpublished() -> BTreeSet<String> {
    UNPUBLISHED
        .iter()
        .map(|(route, _)| (*route).to_owned())
        .collect()
}

fn controlled(route: &str) -> bool {
    path(route).starts_with(CONTROL_PREFIX)
}

fn unlisted(served: &Served, published: &BTreeSet<String>) -> Vec<String> {
    let known = unpublished();
    served
        .public
        .iter()
        .filter(|route| !published.contains(*route) && !known.contains(*route))
        .cloned()
        .collect()
}

fn unlisted_control(served: &Served) -> Vec<String> {
    let known = unpublished();
    served
        .control
        .iter()
        .filter(|route| controlled(route) && !known.contains(*route))
        .cloned()
        .collect()
}

fn strays(served: &Served) -> Vec<String> {
    served
        .control
        .iter()
        .filter(|route| !controlled(route) && !served.public.contains(*route))
        .cloned()
        .collect()
}

fn unserved(served: &Served, published: &BTreeSet<String>) -> Vec<String> {
    let waiting = listed(NOT_YET_SERVED);
    published
        .iter()
        .filter(|route| !served.public.contains(*route) && !waiting.contains(*route))
        .cloned()
        .collect()
}

#[tokio::test]
async fn every_served_route_is_published_or_listed_as_unpublished() {
    let (served, published) = (served().await, published());
    assert!(served.public.contains("GET /items/{id}") && published.contains("GET /items/{id}"));
    let exposed: Vec<_> = served.public.iter().filter(|r| controlled(r)).collect();
    assert!(
        exposed.is_empty(),
        "served on the public listener: {exposed:?}"
    );
    assert_eq!(
        unlisted(&served, &published),
        Vec::<String>::new(),
        "publish each in openapi.json, or list it in UNPUBLISHED with why"
    );
    assert_eq!(
        unlisted_control(&served),
        Vec::<String>::new(),
        "list each in UNPUBLISHED"
    );
    assert_eq!(
        strays(&served),
        Vec::<String>::new(),
        "the control listener serves only /_control/ routes and the public ones"
    );
}

#[tokio::test]
async fn every_published_operation_is_served_or_listed_as_not_yet_served() {
    let (served, published) = (served().await, published());
    assert_eq!(
        unserved(&served, &published),
        Vec::<String>::new(),
        "serve each on the public listener, or list it in NOT_YET_SERVED"
    );
}

#[tokio::test]
async fn the_lists_hold_only_what_they_say() {
    let (served, published) = (served().await, published());
    let still_waiting: Vec<_> = NOT_YET_SERVED
        .iter()
        .filter(|route| !published.contains(**route) || served.public.contains(**route))
        .collect();
    assert!(
        still_waiting.is_empty(),
        "no longer unserved, or not published: {still_waiting:?}"
    );
    let stale: Vec<_> = UNPUBLISHED
        .iter()
        .filter(|(route, _)| {
            if controlled(route) {
                !served.control.contains(*route)
            } else {
                !served.public.contains(*route) || published.contains(*route)
            }
        })
        .collect();
    assert!(
        stale.is_empty(),
        "not served on its listener, or published: {stale:?}"
    );
}

fn names_instance_header(operation: &Value) -> bool {
    operation["parameters"]
        .as_array()
        .is_some_and(|parameters| {
            parameters.iter().any(|parameter| {
                parameter["in"] == "header" && parameter["name"] == "X-Marfa-Instance-Id"
            })
        })
}

fn lists_code(document: &Value, node: &Value, code: &str, seen: &mut BTreeSet<String>) -> bool {
    match node {
        Value::Array(nodes) => nodes
            .iter()
            .any(|node| lists_code(document, node, code, seen)),
        Value::Object(members) => {
            if let Some(Value::String(at)) = members.get("$ref") {
                return seen.insert(at.clone())
                    && lists_code(
                        document,
                        document.pointer(at.trim_start_matches('#')).unwrap(),
                        code,
                        seen,
                    );
            }
            let listed = &node["properties"]["code"];
            listed["const"] == code
                || listed["enum"]
                    .as_array()
                    .is_some_and(|codes| codes.iter().any(|listed| listed == code))
                || members
                    .values()
                    .any(|node| lists_code(document, node, code, seen))
        }
        _ => false,
    }
}

#[tokio::test]
async fn every_published_write_the_server_judges_names_the_instance_header_and_its_refusal() {
    let (served, published) = (served().await, published());
    let document: Value = serde_json::from_str(DOCUMENT).unwrap();
    let operation = |route: &str| {
        let (method, path) = route.split_once(' ').unwrap();
        &document["paths"][path][method.to_lowercase()]
    };
    let judged: BTreeSet<_> = served.judged.intersection(&published).cloned().collect();
    assert!(
        judged.contains("POST /items") && !judged.contains("POST /oauth/token"),
        "the witness: {judged:?}"
    );
    let naming: BTreeSet<_> = published
        .iter()
        .filter(|route| names_instance_header(operation(route)))
        .cloned()
        .collect();
    assert_eq!(
        judged.difference(&naming).collect::<Vec<_>>(),
        Vec::<&String>::new(),
        "the server judges X-Marfa-Instance-Id on these: list it on each"
    );
    assert_eq!(
        naming.difference(&judged).collect::<Vec<_>>(),
        Vec::<&String>::new(),
        "the server ignores X-Marfa-Instance-Id on these"
    );
    let silent: Vec<_> = judged
        .iter()
        .filter(|route| {
            let refusal = &operation(route)["responses"]["409"]["content"];
            !lists_code(&document, refusal, "instance_changed", &mut BTreeSet::new())
        })
        .collect();
    assert_eq!(
        silent,
        Vec::<&String>::new(),
        "list the 409 instance_changed on each"
    );
}

fn marked(document: &Value) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for (path, item) in document["paths"].as_object().unwrap() {
        for method in METHODS {
            if item[method][LOCAL_MARK] == Value::Bool(true) {
                found.insert(format!("{} {path}", method.to_uppercase()));
            }
        }
    }
    found
}

fn taken(served: &Served, published: &BTreeSet<String>) -> BTreeSet<String> {
    let refused = listed_refusals();
    served
        .control
        .iter()
        .filter(|route| published.contains(*route))
        .filter(|route| !served.content.contains(*route) && !refused.contains(*route))
        .filter(|route| !OPEN.contains(&route.as_str()))
        .cloned()
        .collect()
}

fn listed_refusals() -> BTreeSet<String> {
    REFUSES_LOCAL
        .iter()
        .map(|(route, _)| (*route).to_owned())
        .collect()
}

#[tokio::test]
async fn the_mark_is_on_exactly_the_operations_the_socket_takes() {
    let (served, published) = (served().await, published());
    let document: Value = serde_json::from_str(DOCUMENT).unwrap();
    let marks = marked(&document);
    let waiting = listed(NOT_YET_SERVED);
    let taken = taken(&served, &published);
    assert!(
        taken.contains("GET /grants") && !marks.is_empty(),
        "the witness is a door that is served and taken"
    );
    // A door the server does not serve yet cannot be asked, so its mark waits for it.
    let judged: BTreeSet<_> = marks.difference(&waiting).cloned().collect();
    assert_eq!(
        taken.difference(&judged).collect::<Vec<_>>(),
        Vec::<&String>::new(),
        "the socket takes these: mark each with x-marfa-local-command"
    );
    assert_eq!(
        judged.difference(&taken).collect::<Vec<_>>(),
        Vec::<&String>::new(),
        "marked, but the socket does not take them: remove the mark, or list the door in REFUSES_LOCAL"
    );
    for route in OPEN {
        let (method, at) = route.split_once(' ').unwrap();
        let operation = &document["paths"][at][method.to_lowercase()];
        assert!(
            operation["security"].is_null() && operation[LOCAL_MARK].is_null(),
            "{route} takes no credential, so it carries neither"
        );
    }
}

#[tokio::test]
async fn the_lists_of_refused_doors_hold_only_what_they_say() {
    let (served, published) = (served().await, published());
    let stale: Vec<_> = REFUSES_LOCAL
        .iter()
        .map(|(route, _)| *route)
        .chain(OPEN.iter().copied())
        .filter(|route| !served.control.contains(*route) || !published.contains(*route))
        .collect();
    assert!(
        stale.is_empty(),
        "not served on the socket, or not published: {stale:?}"
    );
}

const AN_ID: &str = "01890000-0000-7000-8000-000000000000";

fn concrete(route: &str) -> (Method, String) {
    let (method, path) = route.split_once(' ').unwrap();
    let mut filled = String::new();
    let mut rest = path;
    while let Some((before, after)) = rest.split_once('{') {
        let (name, tail) = after.split_once('}').unwrap();
        filled.push_str(before);
        match name {
            "hash" => filled.push_str(&"0".repeat(64)),
            "name" | "tag" | "namespace" | "store" => filled.push('x'),
            _ => filled.push_str(AN_ID),
        }
        rest = tail;
    }
    filled.push_str(rest);
    (method.parse().unwrap(), filled)
}

async fn status_of(socket: &Router, route: &str) -> StatusCode {
    let (method, path) = concrete(route);
    let mut builder = Request::builder().method(method.clone()).uri(path);
    let body = if matches!(method, Method::GET | Method::DELETE | Method::HEAD) {
        Body::empty()
    } else {
        builder = builder.header(header::CONTENT_TYPE, "application/json");
        Body::from("{}")
    };
    let response = socket
        .clone()
        .oneshot(builder.body(body).unwrap())
        .await
        .unwrap();
    response.status()
}

#[tokio::test]
async fn the_socket_refuses_the_doors_behind_a_map_and_no_door_it_takes() {
    let (served, published) = (served().await, published());
    let witness = status_of(&served.socket, "GET /items").await;
    assert_eq!(witness, StatusCode::UNAUTHORIZED);
    let mut wrong = Vec::new();
    for route in served.content.iter().filter(|r| published.contains(*r)) {
        let status = status_of(&served.socket, route).await;
        if status != StatusCode::UNAUTHORIZED {
            wrong.push(format!("{route} answered {status}"));
        }
    }
    for route in taken(&served, &published) {
        let status = status_of(&served.socket, &route).await;
        if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
            wrong.push(format!("{route} answered {status}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "a door behind a map takes local authority, or a taken door refuses it: {wrong:?}"
    );
}
