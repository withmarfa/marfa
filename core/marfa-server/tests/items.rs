use std::collections::BTreeMap;
use std::future::Future;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use marfa_rules::conflict::copy_id;
use marfa_server::app::App;
use marfa_server::db::rank::tokens_of;
use marfa_server::http::listening::Tcp;
use marfa_server::http::{Patience, control, public, serve};
use marfa_server::settings::{Environment, Settings};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tower::ServiceExt;

struct Instance {
    dir: TempDir,
    app: Arc<App>,
    public: Router,
    control: Router,
}

struct Reply {
    status: StatusCode,
    text: String,
    headers: HeaderMap,
}

impl Reply {
    fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap_or(Value::Null)
    }

    fn code(&self) -> String {
        self.json()["error"]["code"]
            .as_str()
            .unwrap_or("")
            .to_string()
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
struct Written {
    items: i64,
    versions: i64,
    events: i64,
    audits: i64,
}

async fn send(router: Router, request: Request<Body>) -> Reply {
    let response = router.oneshot(request).await.unwrap();
    let status = response.status();
    let headers = response.headers().clone();
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    Reply {
        status,
        text: String::from_utf8(bytes.to_vec()).unwrap(),
        headers,
    }
}

fn request(
    method: Method,
    path: &str,
    token: Option<&str>,
    body: Option<String>,
    idempotency_key: Option<&str>,
) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(path);
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    if let Some(key) = idempotency_key {
        builder = builder.header("idempotency-key", key);
    }
    match body {
        Some(body) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    }
}

impl Instance {
    async fn start() -> Instance {
        let dir = TempDir::new().unwrap();
        let database = dir.path().join("marfa.db");
        let blobs = dir.path().join("blobs");
        let socket = dir.path().join("s.sock");
        let pairs = vec![
            ("MARFA_DATABASE_PATH", database.to_str().unwrap()),
            ("MARFA_BLOB_PATH", blobs.to_str().unwrap()),
            ("MARFA_CONTROL_SOCKET", socket.to_str().unwrap()),
            ("MARFA_TEST_HOOKS", "true"),
            ("MARFA_RATE_LIMIT_ENABLED", "false"),
        ];
        let settings = Settings::read(Environment::from_pairs(&pairs)).unwrap();
        let app = App::start(settings).await.unwrap();
        Instance {
            public: public(app.clone()),
            control: control(app.clone()),
            app,
            dir,
        }
    }

    async fn local(&self, method: Method, path: &str, body: Value) -> Reply {
        let sent = request(method, path, None, Some(body.to_string()), None);
        send(self.control.clone(), sent).await
    }

    async fn revision(&self, type_id: &str) -> String {
        let sent = request(Method::GET, &format!("/types/{type_id}"), None, None, None);
        let read = send(self.control.clone(), sent).await;
        read.json()["revision"].as_str().unwrap().to_string()
    }

    async fn key(&self, source: &str, types: Value) -> (String, String) {
        self.key_with(source, json!({ "type_permissions": types }))
            .await
    }

    async fn key_with(&self, source: &str, grants: Value) -> (String, String) {
        let mut body = json!({ "label": source, "source": source, "permissions": [] });
        body.as_object_mut()
            .unwrap()
            .extend(grants.as_object().unwrap().clone());
        let minted = self.local(Method::POST, "/keys", body).await;
        assert_eq!(minted.status, StatusCode::CREATED, "{}", minted.text);
        let minted = minted.json();
        (
            minted["id"].as_str().unwrap().to_string(),
            minted["key"].as_str().unwrap().to_string(),
        )
    }

    async fn grant(&self, key_id: &str, types: Value) {
        let path = format!("/keys/{key_id}");
        let body = json!({ "type_permissions": types });
        let changed = self.local(Method::PATCH, &path, body).await;
        assert_eq!(changed.status, StatusCode::OK, "{}", changed.text);
    }

    async fn call(&self, token: &str, method: Method, path: &str, body: Value) -> Reply {
        self.text(token, method, path, &body.to_string()).await
    }

    async fn text(&self, token: &str, method: Method, path: &str, body: &str) -> Reply {
        let sent = request(method, path, Some(token), Some(body.to_string()), None);
        send(self.public.clone(), sent).await
    }

    async fn get(&self, token: &str, path: &str) -> Reply {
        let sent = request(Method::GET, path, Some(token), None, None);
        send(self.public.clone(), sent).await
    }

    async fn keyed(&self, token: &str, path: &str, key: &str, body: &Value) -> Reply {
        let sent = request(
            Method::POST,
            path,
            Some(token),
            Some(body.to_string()),
            Some(key),
        );
        send(self.public.clone(), sent).await
    }

    async fn note(&self, token: &str, body: &str) -> Value {
        let made = self
            .call(
                token,
                Method::POST,
                "/items",
                json!({ "type": "core.note", "properties": { "body": body } }),
            )
            .await;
        assert_eq!(made.status, StatusCode::CREATED, "{}", made.text);
        made.json()["item"].clone()
    }

    fn written(&self) -> Written {
        let file = self.dir.path().join("marfa.db");
        let db = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let count = |sql: &str| db.query_row(sql, [], |row| row.get(0)).unwrap();
        Written {
            items: count("SELECT count(*) FROM items"),
            versions: count("SELECT count(*) FROM item_versions"),
            // A fault's attention entry is an event of the instance's own, not the write's.
            events: count("SELECT count(*) FROM event_log WHERE event_type != 'attention.raised'"),
            audits: count("SELECT count(*) FROM audit_log WHERE action LIKE 'item.%'"),
        }
    }

    fn count(&self, sql: &str) -> i64 {
        let file = self.dir.path().join("marfa.db");
        let db = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        db.query_row(sql, [], |row| row.get(0)).unwrap()
    }

    /// Named from the schema so a table added later is read.
    fn tables(&self) -> BTreeMap<String, i64> {
        let file = self.dir.path().join("marfa.db");
        let db = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        let mut named = db
            .prepare(
                "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
            )
            .unwrap();
        let names: Vec<String> = named
            .query_map([], |row| row.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        names
            .into_iter()
            .map(|name| {
                let sql = format!("SELECT count(*) FROM \"{name}\"");
                let rows = db.query_row(&sql, [], |row| row.get(0)).unwrap();
                (name, rows)
            })
            .collect()
    }

    async fn held(
        self: &Arc<Self>,
        action: &str,
        token: &str,
        method: Method,
        path: &str,
        body: Value,
        between: impl Future<Output = Reply>,
    ) -> Reply {
        self.app.faults.set("hold:write", Some(action)).unwrap();
        let waiting = {
            let (instance, token, path) = (self.clone(), token.to_string(), path.to_string());
            tokio::spawn(async move { instance.call(&token, method, &path, body).await })
        };
        self.when_held().await;
        let landed = between.await;
        assert_eq!(landed.status, StatusCode::OK, "{}", landed.text);
        self.app.faults.clear(Some("hold:write"));
        waiting.await.unwrap()
    }

    async fn when_held(&self) {
        for _ in 0..500 {
            if self.app.faults.list().iter().any(|fault| fault.waiting > 0) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        panic!("no write reached the hold");
    }
}

fn notes(level: &str) -> Value {
    json!({ "core.note": level })
}

#[tokio::test]
async fn writes_racing_on_one_natural_key_land_on_one_row() {
    let instance = Arc::new(Instance::start().await);
    let (_, token) = instance.key("race", json!({ "*": "write" })).await;
    let body = json!({
        "type": "core.note",
        "source_id": "one",
        "properties": { "body": "raced" },
    });
    let mut racing = Vec::new();
    for _ in 0..8 {
        let (instance, token, body) = (instance.clone(), token.clone(), body.clone());
        racing.push(tokio::spawn(async move {
            instance.call(&token, Method::POST, "/items", body).await
        }));
    }
    let mut created = 0;
    let mut ids = Vec::new();
    for answer in racing {
        let answer = answer.await.unwrap();
        assert!(answer.status.is_success(), "{}", answer.text);
        created += i32::from(answer.status == StatusCode::CREATED);
        ids.push(answer.json()["item"]["id"].clone());
    }
    assert_eq!(created, 1);
    assert!(ids.iter().all(|id| *id == ids[0]));
    assert_eq!(instance.written().items, 1);
}

#[tokio::test]
async fn a_key_narrowed_while_its_write_waits_writes_nothing() {
    let instance = Arc::new(Instance::start().await);
    let (id, token) = instance.key("narrowed", notes("write")).await;
    let body = json!({ "type": "core.note", "properties": { "body": "held" } });
    for narrowed in [false, true] {
        let before = instance.written();
        instance
            .app
            .faults
            .set("hold:write", Some("item.create"))
            .unwrap();
        let waiting = {
            let (instance, token, body) = (instance.clone(), token.clone(), body.clone());
            tokio::spawn(async move { instance.call(&token, Method::POST, "/items", body).await })
        };
        instance.when_held().await;
        if narrowed {
            instance.grant(&id, notes("read")).await;
        }
        instance.app.faults.clear(Some("hold:write"));
        let answer = waiting.await.unwrap();
        if narrowed {
            assert_eq!(answer.status, StatusCode::FORBIDDEN, "{}", answer.text);
            assert_eq!(answer.code(), "type_not_permitted");
            assert_eq!(instance.written(), before);
        } else {
            assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.text);
            assert_eq!(instance.written().items, before.items + 1);
        }
    }
}

#[tokio::test]
async fn a_stale_write_under_another_source_is_refused_before_its_merge() {
    let instance = Instance::start().await;
    let (_, owner) = instance.key("owner", notes("write")).await;
    let (_, other) = instance.key("other", notes("write")).await;
    let item = instance.note(&owner, "first").await;
    let path = format!("/items/{}", item["id"].as_str().unwrap());
    let moved = json!({ "version": 1, "properties": { "body": "second" } });
    let answer = instance.call(&owner, Method::PATCH, &path, moved).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);

    let before = instance.written();
    let stale = json!({
        "version": 1,
        "source_id": "taken-over",
        "properties": { "title": "merged" },
    });
    let refused = instance
        .call(&other, Method::PATCH, &path, stale.clone())
        .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.text);
    assert_eq!(refused.json()["error"]["details"]["source"], "owner");
    assert_eq!(instance.written(), before);

    let merged = instance.call(&owner, Method::PATCH, &path, stale).await;
    assert_eq!(merged.status, StatusCode::OK, "{}", merged.text);
    assert_eq!(merged.json()["item"]["properties"]["title"], "merged");
    assert_eq!(merged.json()["item"]["properties"]["body"], "second");
}

#[tokio::test]
async fn a_retype_its_destination_refuses_changes_nothing() {
    let instance = Instance::start().await;
    let (_, token) = instance.key("mover", json!({ "*": "write" })).await;
    let registered = instance
        .local(
            Method::POST,
            "/types",
            json!({
                "id": "user.strict",
                "version": 1,
                "fields": { "must": { "type": "string", "required": true } },
            }),
        )
        .await;
    assert_eq!(
        registered.status,
        StatusCode::CREATED,
        "{}",
        registered.text
    );
    let item = instance.note(&token, "unmoved").await;
    let path = format!("/items/{}", item["id"].as_str().unwrap());

    let before = instance.written();
    let move_to = json!({ "type": "user.strict", "retype": true, "version": 1 });
    let refused = instance.call(&token, Method::PATCH, &path, move_to).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.text);
    assert_eq!(refused.code(), "invalid_properties");
    assert_eq!(instance.written(), before);
    let read = instance.get(&token, &path).await.json();
    assert_eq!(read["item"]["type"], "core.note");
    assert_eq!(read["item"]["version"], 1);
}

#[tokio::test]
async fn a_stale_move_onto_a_row_moved_since_is_refused_naming_type() {
    let instance = Instance::start().await;
    let (_, token) = instance.key("movers", json!({ "*": "write" })).await;
    let third = json!({
        "id": "user.third",
        "version": 1,
        "fields": { "title": { "type": "string" } },
    });
    let registered = instance.local(Method::POST, "/types", third).await;
    assert_eq!(
        registered.status,
        StatusCode::CREATED,
        "{}",
        registered.text
    );
    let item = instance.note(&token, "contested").await;
    let path = format!("/items/{}", item["id"].as_str().unwrap());

    let first = json!({ "type": "core.bookmark", "retype": true, "version": 1 });
    let answer = instance.call(&token, Method::PATCH, &path, first).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);

    let before = instance.written();
    let second = json!({ "type": "user.third", "retype": true, "version": 1 });
    let answer = instance.call(&token, Method::PATCH, &path, second).await;
    assert_eq!(answer.status, StatusCode::CONFLICT, "{}", answer.text);
    assert_eq!(answer.code(), "version_conflict");
    assert!(answer.text.contains(r#""type""#), "{}", answer.text);
    assert_eq!(instance.written(), before);
    let read = instance.get(&token, &path).await.json();
    assert_eq!(read["item"]["type"], "core.bookmark");
}

#[tokio::test]
async fn a_move_to_the_type_held_steps_nothing_and_a_changed_write_steps_once() {
    let instance = Instance::start().await;
    let (_, token) = instance.key("still", notes("write")).await;
    let item = instance.note(&token, "same").await;
    let path = format!("/items/{}", item["id"].as_str().unwrap());

    let before = instance.written();
    let same_type = json!({ "type": "core.note", "retype": true, "version": 1 });
    let answer = instance.call(&token, Method::PATCH, &path, same_type).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
    assert_eq!(answer.json()["item"]["version"], 1);
    assert_eq!(instance.written().events, before.events);
    assert_eq!(instance.written().versions, before.versions);

    let changed = json!({ "version": 1, "properties": { "body": "other" } });
    let answer = instance.call(&token, Method::PATCH, &path, changed).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
    assert_eq!(answer.json()["item"]["version"], 2);
    assert_eq!(instance.written().events, before.events + 1);
}

#[tokio::test]
async fn a_failed_commit_leaves_no_row_event_audit_or_version() {
    let instance = Instance::start().await;
    let (_, token) = instance.key("failing", notes("write")).await;
    let item = instance.note(&token, "kept").await;
    let path = format!("/items/{}", item["id"].as_str().unwrap());
    let update = json!({ "version": 1, "properties": { "body": "lost" } });
    let create = json!({ "type": "core.note", "properties": { "body": "lost" } });

    for fault in ["fail:commit", "fail:audit"] {
        for (action, method, door, body) in [
            ("item.update", Method::PATCH, path.as_str(), &update),
            ("item.create", Method::POST, "/items", &create),
        ] {
            let before = instance.written();
            instance.app.faults.set(fault, Some(action)).unwrap();
            let answer = instance.call(&token, method, door, body.clone()).await;
            instance.app.faults.clear(Some(fault));
            assert!(answer.status.is_server_error(), "{}", answer.text);
            assert_eq!(instance.written(), before, "{fault} on {action}");
        }
    }
    let read = instance.get(&token, &path).await.json();
    assert_eq!(read["item"]["properties"]["body"], "kept");

    let before = instance.written();
    let answer = instance.call(&token, Method::PATCH, &path, update).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
    let after = instance.written();
    assert_eq!(after.events, before.events + 1);
    assert_eq!(after.versions, before.versions + 1);
    assert_eq!(after.audits, before.audits + 1);
}

#[tokio::test]
async fn a_replay_answers_the_first_write_while_the_key_may_still_read_it() {
    let instance = Instance::start().await;
    let (id, token) = instance.key("replay", notes("write")).await;
    let body = json!({ "type": "core.note", "properties": { "body": "first" } });

    let first = instance.keyed(&token, "/items", "one", &body).await;
    assert_eq!(first.status, StatusCode::CREATED, "{}", first.text);
    let item_id = first.json()["item"]["id"].as_str().unwrap().to_string();
    let path = format!("/items/{item_id}");
    let moved = json!({ "version": 1, "properties": { "body": "second" } });
    let answer = instance.call(&token, Method::PATCH, &path, moved).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);

    let before = instance.written();
    let again = instance.keyed(&token, "/items", "one", &body).await;
    assert_eq!(again.status, StatusCode::CREATED);
    assert_eq!(again.text, first.text);
    assert!(again.headers.contains_key("idempotency-replayed"));

    instance.grant(&id, json!({ "core.task": "read" })).await;
    let hidden = instance.keyed(&token, "/items", "one", &body).await;
    assert_eq!(hidden.status, StatusCode::NOT_FOUND, "{}", hidden.text);
    assert_eq!(hidden.code(), "item_not_found");
    assert!(!hidden.text.contains(&item_id));

    instance.grant(&id, notes("write")).await;
    let restored = instance.keyed(&token, "/items", "one", &body).await;
    assert_eq!(restored.text, first.text);
    assert_eq!(instance.written(), before);
}

#[tokio::test]
async fn a_key_whose_first_commit_failed_writes_once_when_it_is_sent_again() {
    let instance = Instance::start().await;
    let (_, token) = instance.key("retry", notes("write")).await;
    let body = json!({ "type": "core.note", "properties": { "body": "again" } });

    instance
        .app
        .faults
        .set("fail:commit", Some("item.create"))
        .unwrap();
    let failed = instance.keyed(&token, "/items", "retried", &body).await;
    instance.app.faults.clear(Some("fail:commit"));
    assert!(failed.status.is_server_error(), "{}", failed.text);
    assert_eq!(instance.written().items, 0);

    let landed = instance.keyed(&token, "/items", "retried", &body).await;
    assert_eq!(landed.status, StatusCode::CREATED, "{}", landed.text);
    let repeat = instance.keyed(&token, "/items", "retried", &body).await;
    assert_eq!(repeat.text, landed.text);
    assert_eq!(instance.written().items, 1);
}

#[tokio::test]
async fn a_value_reads_back_byte_for_byte_as_it_was_made_canonical() {
    let instance = Instance::start().await;
    let (_, token) = instance.key("numbers", notes("write")).await;
    let body = r#"{"type":"core.note","properties":{
        "body":"x","zebra":0.1,"apple":1.5e300,"big":9007199254740991,"whole":1.0,
        "nested":{"z":1,"a":[1e2,{"y":2,"b":"\u0000"}]}}}"#;
    let made = instance.text(&token, Method::POST, "/items", body).await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.text);
    let path = format!("/items/{}", made.json()["item"]["id"].as_str().unwrap());

    let first = instance.get(&token, &path).await;
    let second = instance.get(&token, &path).await;
    assert_eq!(first.text, second.text);
    let start = first.text.find(r#""properties":"#).unwrap();
    assert!(
        first.text[start..].starts_with(
            r#""properties":{"body":"x","zebra":0.1,"apple":1.5e+300,"big":9007199254740991,"whole":1,"nested":{"z":1,"a":[100,{"y":2,"b":"\u0000"}]}}"#
        ),
        "{}",
        first.text
    );
}

#[tokio::test]
async fn a_value_the_contract_refuses_writes_nothing() {
    let instance = Instance::start().await;
    let (_, token) = instance.key("refused", notes("write")).await;
    let before = instance.written();
    let property = |value: &str| {
        format!(r#"{{"type":"core.note","properties":{{"body":"x","held":{value}}}}}"#)
    };
    for (value, code) in [
        ("9007199254740993", "invalid_properties"),
        ("-0", "invalid_properties"),
        ("1e400", "validation_error"),
        (r#""\ud800""#, "validation_error"),
        (r#""\u0000""#, "invalid_properties"),
    ] {
        let sent = property(value);
        let answer = instance.text(&token, Method::POST, "/items", &sent).await;
        assert_eq!(
            answer.status,
            StatusCode::BAD_REQUEST,
            "{value}: {}",
            answer.text
        );
        assert_eq!(answer.code(), code, "{value}: {}", answer.text);
    }
    let nested = format!(
        r#"{{"type":"core.note","properties":{{"body":"x","held":{}1{}}}}}"#,
        "[".repeat(65),
        "]".repeat(65)
    );
    let answer = instance.text(&token, Method::POST, "/items", &nested).await;
    assert_eq!(answer.status, StatusCode::BAD_REQUEST, "{}", answer.text);
    for (sent, code) in [
        ("[1]", "validation_error"),
        (r#""text""#, "validation_error"),
        (
            r#"{"type":"core.note","properties":{"body":"x"},"nope":1}"#,
            "validation_error",
        ),
    ] {
        let answer = instance.text(&token, Method::POST, "/items", sent).await;
        assert_eq!(
            answer.status,
            StatusCode::BAD_REQUEST,
            "{sent}: {}",
            answer.text
        );
        assert_eq!(answer.code(), code, "{sent}: {}", answer.text);
    }
    assert_eq!(instance.written(), before);
}

#[tokio::test]
async fn a_refused_write_names_each_fault_by_path_whatever_the_code() {
    let instance = Instance::start().await;
    let (_, token) = instance.key("named", notes("write")).await;
    let refuse = |body: &'static str| {
        let (instance, token) = (&instance, &token);
        async move { instance.text(token, Method::POST, "/items", body).await }
    };
    let wrong_shape = refuse(r#"{"type":"core.note","properties":{"body":"x","held":-0}}"#).await;
    assert_eq!(
        wrong_shape.code(),
        "invalid_properties",
        "{}",
        wrong_shape.text
    );
    let wrong_type = refuse(r#"{"type":"Not A Type","properties":{"body":"x"}}"#).await;
    assert_eq!(wrong_type.code(), "validation_error", "{}", wrong_type.text);
    for (answer, path) in [(wrong_shape, "/properties/held"), (wrong_type, "/type")] {
        let body = answer.json();
        let entry = &body["error"]["details"]["errors"][0];
        assert_eq!(entry["path"], path, "{}", answer.text);
        assert!(entry["message"].is_string(), "{}", answer.text);
        assert!(entry.get("field").is_none(), "{}", answer.text);
    }
}

#[tokio::test]
async fn each_fault_is_named_by_a_pointer_into_the_body_or_by_its_query_parameter() {
    let instance = Instance::start().await;
    let (_, token) = instance.key("pointed", notes("write")).await;
    for (sent, path) in [
        (
            r#"{"type":"core.note","properties":{"body":"x"},"tags":["ok",""]}"#,
            "/tags/1",
        ),
        (
            r#"{"type":"core.note","properties":{"body":"x","title":"\ud800"}}"#,
            "/properties/title",
        ),
        (
            r#"{"type":"core.note","properties":{"body":"x"},"occurred_at":"soon"}"#,
            "/occurred_at",
        ),
        (
            r#"{"type":"core.note","properties":{"body":"x","held":-0}}"#,
            "/properties/held",
        ),
        (r#"{"properties":{"body":"x"}}"#, "/type"),
    ] {
        let answer = instance.text(&token, Method::POST, "/items", sent).await;
        assert_eq!(
            answer.status,
            StatusCode::BAD_REQUEST,
            "{sent}: {}",
            answer.text
        );
        let paths: Vec<_> = answer.json()["error"]["details"]["errors"]
            .as_array()
            .map(|errors| errors.iter().map(|entry| entry["path"].clone()).collect())
            .unwrap_or_default();
        assert_eq!(paths, [path], "{sent}: {}", answer.text);
    }
    let listed = instance.get(&token, "/items?limit=many").await;
    assert_eq!(listed.status, StatusCode::BAD_REQUEST, "{}", listed.text);
    assert_eq!(
        listed.json()["error"]["details"]["errors"][0]["path"],
        "limit",
        "{}",
        listed.text
    );
}

#[tokio::test]
async fn a_property_of_a_million_units_is_taken_and_one_more_is_not() {
    let instance = Instance::start().await;
    let (_, token) = instance.key("long", notes("write")).await;
    for (length, status) in [
        (1_000_000, StatusCode::CREATED),
        (1_000_001, StatusCode::BAD_REQUEST),
    ] {
        let body = json!({
            "type": "core.note",
            "properties": { "body": "x".repeat(length) },
        });
        let answer = instance.call(&token, Method::POST, "/items", body).await;
        assert_eq!(answer.status, status, "{length}");
    }
}

#[tokio::test]
async fn an_item_written_before_its_type_changed_still_takes_a_write() {
    let instance = Instance::start().await;
    let (_, token) = instance.key("evolved", json!({ "*": "write" })).await;
    let first = json!({
        "id": "user.evolved",
        "version": 1,
        "fields": { "title": { "type": "string" } },
    });
    let registered = instance.local(Method::POST, "/types", first).await;
    assert_eq!(
        registered.status,
        StatusCode::CREATED,
        "{}",
        registered.text
    );
    let made = instance
        .call(
            &token,
            Method::POST,
            "/items",
            json!({ "type": "user.evolved", "properties": { "title": "old" } }),
        )
        .await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.text);
    let path = format!("/items/{}", made.json()["item"]["id"].as_str().unwrap());

    let second = json!({
        "revision": instance.revision("user.evolved").await,
        "version": 2,
        "fields": {
            "title": { "type": "string" },
            "added": { "type": "string" },
        },
    });
    let evolved = instance
        .local(Method::PUT, "/types/user.evolved", second)
        .await;
    assert_eq!(evolved.status, StatusCode::OK, "{}", evolved.text);

    let write = json!({ "version": 1, "properties": { "added": "new" } });
    let answer = instance.call(&token, Method::PATCH, &path, write).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
    assert_eq!(answer.json()["item"]["properties"]["title"], "old");
    assert_eq!(answer.json()["item"]["properties"]["added"], "new");
}

// Items past the page a type change indexes itself, the last of which holds "lastword", and the change that makes the field searchable.
async fn made_searchable(instance: &Instance, token: &str) -> Value {
    let marked = |searchable: bool, version: i64| {
        json!({
            "id": "user.paged",
            "version": version,
            "fields": { "word": { "type": "string", "searchable": searchable } },
        })
    };
    let registered = instance
        .local(Method::POST, "/types", marked(false, 1))
        .await;
    assert_eq!(
        registered.status,
        StatusCode::CREATED,
        "{}",
        registered.text
    );
    let items: Vec<Value> = (0..1_500)
        .map(|at| {
            let word = if at == 1_499 { "lastword" } else { "plain" };
            json!({ "type": "user.paged", "properties": { "word": word } })
        })
        .collect();
    let page = json!({ "atomic": false, "items": items });
    let loaded = instance
        .call(token, Method::POST, "/items/bulk", page)
        .await;
    assert_eq!(loaded.status, StatusCode::OK, "{}", loaded.text);
    assert_eq!(last_words(instance, token).await, 0);
    let mut searchable = marked(true, 2);
    searchable["revision"] = instance.revision("user.paged").await.into();
    searchable
}

async fn last_words(instance: &Instance, token: &str) -> usize {
    let found = instance.get(token, "/search?q=lastword").await;
    assert_eq!(found.status, StatusCode::OK, "{}", found.text);
    found.json()["data"].as_array().unwrap().len()
}

#[tokio::test]
async fn a_field_made_searchable_reaches_the_rows_past_the_first_page() {
    let instance = Instance::start().await;
    let (_, token) = instance.key("paged", json!({ "*": "write" })).await;
    let searchable = made_searchable(&instance, &token).await;
    let changed = instance
        .local(Method::PUT, "/types/user.paged", searchable)
        .await;
    assert_eq!(changed.status, StatusCode::OK, "{}", changed.text);
    until("the last row never reached the search index", async || {
        last_words(&instance, &token).await == 1
    })
    .await;
}

#[tokio::test]
async fn a_refusal_that_leaves_the_body_unread_still_reaches_the_client() {
    let instance = Instance::start().await;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let router = public(instance.app.clone());
    let server = tokio::spawn(serve(
        Tcp::new(listener, "public"),
        router,
        std::future::pending(),
        Patience::PUBLIC,
        None,
    ));

    let answers = tokio::task::spawn_blocking(move || {
        let body = vec![b'x'; 2 * 1024 * 1024];
        let head = format!(
            "POST /items HTTP/1.1\r\nhost: local\r\ncontent-type: application/json\r\n\
             connection: close\r\ncontent-length: {}\r\n\r\n",
            body.len()
        );
        (0..50)
            .map(|_| {
                let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
                stream.write_all(head.as_bytes()).unwrap();
                let sent = stream.write_all(&body);
                let mut answer = Vec::new();
                let read = stream.read_to_end(&mut answer);
                (sent.is_ok(), read.is_ok(), answer)
            })
            .collect::<Vec<_>>()
    })
    .await
    .unwrap();
    server.abort();
    for (sent, read, answer) in answers {
        let text = String::from_utf8_lossy(&answer);
        assert!(sent && read, "sent {sent}, read {read}: {text}");
        assert!(text.starts_with("HTTP/1.1 4"), "{text}");
    }
}

fn purger(level: &str) -> Value {
    json!({ "permissions": ["items.purge"], "type_permissions": notes(level) })
}

fn linked_doc(id: &str) -> Value {
    json!({
        "id": id,
        "fields": { "body": { "type": "string" }, "url": { "type": "string" } },
        "link_field": "url",
    })
}

fn doc(source_id: &str, url: &str) -> Value {
    json!({
        "type": "acme.doc",
        "source_id": source_id,
        "properties": { "body": "kept", "url": url },
        "tags": ["shared"],
    })
}

async fn made(instance: &Instance, token: &str, body: Value) -> (String, String) {
    let answer = instance.call(token, Method::POST, "/items", body).await;
    assert_eq!(answer.status, StatusCode::CREATED, "{}", answer.text);
    let id = answer.json()["item"]["id"].as_str().unwrap().to_string();
    let path = format!("/items/{id}");
    (id, path)
}

async fn register_doc(instance: &Instance) {
    let registered = instance
        .local(Method::POST, "/types", linked_doc("acme.doc"))
        .await;
    assert_eq!(
        registered.status,
        StatusCode::CREATED,
        "{}",
        registered.text
    );
}

async fn binned(instance: &Instance, token: &str, path: &str) {
    let answer = instance.call(token, Method::DELETE, path, json!({})).await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
}

#[tokio::test]
async fn a_bin_and_an_update_of_one_version_land_only_the_first() {
    let instance = Arc::new(Instance::start().await);
    let (_, token) = instance.key("race", notes("write")).await;
    let update = json!({ "version": 1, "properties": { "body": "moved" } });

    let (_, path) = made(
        &instance,
        &token,
        json!({ "type": "core.note", "properties": { "body": "kept" } }),
    )
    .await;
    let at_one = format!("{path}?version=1");
    let bin = instance.call(&token, Method::DELETE, &at_one, json!({}));
    let lost = instance
        .held(
            "item.update",
            &token,
            Method::PATCH,
            &path,
            update.clone(),
            bin,
        )
        .await;
    assert_eq!(lost.status, StatusCode::NOT_FOUND, "{}", lost.text);
    assert_eq!(lost.json()["error"]["details"]["trashed"], true);
    let body = instance.count("SELECT json_extract(properties, '$.body') = 'kept' FROM items");
    assert_eq!(body, 1);

    let (_, path) = made(
        &instance,
        &token,
        json!({ "type": "core.note", "properties": { "body": "kept" } }),
    )
    .await;
    let at_one = format!("{path}?version=1");
    let moved = instance.call(&token, Method::PATCH, &path, update);
    let lost = instance
        .held(
            "item.delete",
            &token,
            Method::DELETE,
            &at_one,
            json!({}),
            moved,
        )
        .await;
    assert_eq!(lost.status, StatusCode::CONFLICT, "{}", lost.text);
    let read = instance.get(&token, &path).await.json();
    assert_eq!(read["item"]["version"], 2);
    assert_eq!(read["item"]["state"], "active");
}

#[tokio::test]
async fn a_row_in_the_bin_keeps_its_keys_and_outlives_its_type() {
    let instance = Instance::start().await;
    register_doc(&instance).await;
    let (_, token) = instance
        .key_with(
            "bin",
            json!({
                "permissions": ["schema.write"],
                "type_permissions": { "acme.doc": "write" },
            }),
        )
        .await;
    let (id, path) = made(&instance, &token, doc("held", "held-url")).await;
    binned(&instance, &token, &path).await;

    let mut taker = doc("held", "other-url");
    taker["mode"] = json!("create_only");
    let refused = instance.call(&token, Method::POST, "/items", taker).await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.text);
    let body = doc("other", "held-url");
    let refused = instance.call(&token, Method::POST, "/items", body).await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.text);
    assert_eq!(refused.code(), "link_taken");
    assert_eq!(refused.json()["error"]["details"]["existing_id"], id);

    let revision = instance.revision("acme.doc").await;
    let gone = instance
        .call(
            &token,
            Method::DELETE,
            &format!("/types/acme.doc?force=true&revision={revision}"),
            json!({}),
        )
        .await;
    assert_eq!(gone.status, StatusCode::OK, "{}", gone.text);
    let back = format!("{path}/restore");
    let restored = instance.call(&token, Method::POST, &back, json!({})).await;
    assert_eq!(restored.status, StatusCode::OK, "{}", restored.text);
    let read = instance.get(&token, &path).await.json();
    assert_eq!(read["item"]["state"], "active");
    assert_eq!(read["item"]["properties"]["url"], "held-url");
}

#[tokio::test]
async fn a_purge_changes_each_table_by_what_it_removed_and_no_other() {
    let instance = Instance::start().await;
    register_doc(&instance).await;
    let (_, token) = instance
        .key_with(
            "purge",
            json!({
                "permissions": ["items.purge"],
                "type_permissions": { "acme.doc": "write" },
                "extension_permissions": { "notes-app": "write" },
            }),
        )
        .await;
    let (id, path) = made(&instance, &token, doc("gone", "gone-url")).await;
    let (_, kept) = made(&instance, &token, doc("kept", "kept-url")).await;
    for item in [&path, &kept] {
        let namespace = format!("{item}/extensions/notes-app");
        let extended = instance
            .call(&token, Method::PUT, &namespace, json!({ "pinned": true }))
            .await;
        assert_eq!(extended.status, StatusCode::OK, "{}", extended.text);
    }
    let update = json!({ "version": 1, "properties": { "body": "second" } });
    let moved = instance.call(&token, Method::PATCH, &path, update).await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.text);
    binned(&instance, &token, &path).await;

    let of_row = |table: &str| {
        instance.count(&format!(
            "SELECT count(*) FROM {table} WHERE item_seq = (SELECT seq FROM items WHERE id = '{id}')"
        ))
    };
    let (tags, extensions, versions) = (
        of_row("item_tags"),
        of_row("item_extensions"),
        of_row("item_versions"),
    );
    assert_eq!((tags, extensions, versions), (1, 1, 1));
    let mut expected = instance.tables();

    let purging = format!("{path}/purge");
    let purged = instance
        .call(&token, Method::POST, &purging, json!({}))
        .await;
    assert_eq!(purged.status, StatusCode::OK, "{}", purged.text);

    for (table, change) in [
        ("items", -1),
        ("item_tags", -tags),
        ("item_extensions", -extensions),
        ("item_versions", -versions),
        ("link_tombstones", 1),
        ("natural_key_tombstones", 1),
        ("event_log", 1),
        ("audit_log", 1),
    ] {
        *expected.get_mut(table).unwrap() += change;
    }
    assert_eq!(instance.tables(), expected);
    assert_eq!(
        instance.count("SELECT count(*) FROM pragma_foreign_key_check"),
        0
    );
    assert_eq!(instance.get(&token, &kept).await.status, StatusCode::OK);
}

#[tokio::test]
async fn a_purge_takes_a_row_once_and_only_from_the_bin() {
    let instance = Instance::start().await;
    let (_, token) = instance.key_with("purge", purger("write")).await;
    let item = instance.note(&token, "once").await;
    let path = format!("/items/{}", item["id"].as_str().unwrap());
    let (purging, back) = (format!("{path}/purge"), format!("{path}/restore"));

    let live = instance
        .call(&token, Method::POST, &purging, json!({}))
        .await;
    assert_eq!(live.status, StatusCode::BAD_REQUEST, "{}", live.text);
    assert_eq!(live.code(), "invalid_transition");
    assert_eq!(instance.get(&token, &path).await.status, StatusCode::OK);

    binned(&instance, &token, &path).await;
    let first = instance.keyed(&token, &purging, "once", &json!({})).await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.text);
    assert_eq!(instance.written().items, 0);

    let before = instance.written();
    let replay = instance.keyed(&token, &purging, "once", &json!({})).await;
    assert_eq!(replay.text, first.text);
    assert!(replay.headers.contains_key("idempotency-replayed"));

    for door in [&purging, &back] {
        let refused = instance.call(&token, Method::POST, door, json!({})).await;
        assert_eq!(refused.status, StatusCode::NOT_FOUND, "{}", refused.text);
        assert_eq!(refused.code(), "item_not_found");
    }
    assert_eq!(instance.written(), before);
}

#[tokio::test]
async fn a_digest_made_stale_after_its_preview_bins_nothing() {
    let instance = Instance::start().await;
    let (_, token) = instance.key("stale", notes("write")).await;
    let item = instance.note(&token, "previewed").await;
    let id = item["id"].as_str().unwrap();
    let path = format!("/items/{id}");
    let ids = json!({ "ids": [id] });

    let preview = instance
        .call(&token, Method::POST, "/items/trash-preview", ids.clone())
        .await;
    assert_eq!(preview.status, StatusCode::OK, "{}", preview.text);
    let digest = preview.json()["digest"].clone();
    let update = json!({ "version": 1, "properties": { "body": "moved on" } });
    let moved = instance.call(&token, Method::PATCH, &path, update).await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.text);

    let stale = json!({ "ids": [id], "digest": digest });
    let refused = instance
        .call(&token, Method::POST, "/items/trash", stale)
        .await;
    assert_eq!(refused.code(), "trash_plan_changed", "{}", refused.text);
    assert_eq!(instance.get(&token, &path).await.status, StatusCode::OK);

    let fresh = json!({ "ids": [id], "digest": refused.json()["error"]["details"]["digest"] });
    let taken = instance
        .call(&token, Method::POST, "/items/trash", fresh)
        .await;
    assert_eq!(taken.status, StatusCode::OK, "{}", taken.text);
    let hidden = instance.get(&token, &path).await;
    assert_eq!(hidden.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_write_that_fails_keeps_the_tombstone_it_would_have_cleared() {
    let instance = Instance::start().await;
    let (_, token) = instance.key_with("tomb", purger("write")).await;
    let body = json!({
        "type": "core.note",
        "source_id": "returning",
        "properties": { "body": "back" },
    });
    let (_, path) = made(&instance, &token, body.clone()).await;
    binned(&instance, &token, &path).await;
    let purging = format!("{path}/purge");
    let purged = instance
        .call(&token, Method::POST, &purging, json!({}))
        .await;
    assert_eq!(purged.status, StatusCode::OK, "{}", purged.text);
    let tombstones = "SELECT count(*) FROM natural_key_tombstones";
    assert_eq!(instance.count(tombstones), 1);

    for fault in ["fail:commit", "fail:audit"] {
        instance.app.faults.set(fault, Some("item.create")).unwrap();
        let failed = instance
            .call(&token, Method::POST, "/items", body.clone())
            .await;
        instance.app.faults.clear(Some(fault));
        assert!(failed.status.is_server_error(), "{}", failed.text);
        assert_eq!(instance.count(tombstones), 1, "{fault}");
    }

    made(&instance, &token, body).await;
    assert_eq!(instance.count(tombstones), 0);
}

fn page_of(count: usize) -> Vec<Value> {
    (0..count)
        .map(|at| json!({ "type": "core.note", "properties": { "body": format!("entry {at}") } }))
        .collect()
}

#[tokio::test]
async fn a_best_effort_page_keeps_the_entries_around_the_one_that_failed() {
    let instance = Instance::start().await;
    let (_, token) = instance.key("best", notes("write")).await;
    let mut items = page_of(600);
    items[500] = json!({ "type": "core.note", "properties": { "body": 7 } });
    let page = json!({ "atomic": false, "items": items });

    let answer = instance
        .call(&token, Method::POST, "/items/bulk", page)
        .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
    let answer = answer.json();
    let results = answer["results"].as_array().unwrap();
    assert_eq!(results.len(), 600);
    assert_eq!(results[500]["outcome"], "errored");
    assert_eq!(results[500]["index"], 500);
    assert_eq!(results[499]["outcome"], "created");
    assert_eq!(results[501]["outcome"], "created");
    let written = instance.written();
    assert_eq!((written.items, written.events), (599, 599));
}

#[tokio::test]
async fn an_atomic_page_whose_last_entry_fails_writes_nothing() {
    let instance = Instance::start().await;
    let (_, token) = instance.key("atomic", notes("write")).await;
    let mut items = page_of(50);
    let before = instance.written();
    let good = items[49].clone();
    items[49] = json!({ "type": "core.note", "properties": { "body": 7 } });

    let page = json!({ "items": items.clone() });
    let refused = instance
        .call(&token, Method::POST, "/items/bulk", page)
        .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.text);
    assert_eq!(refused.code(), "bulk_atomic_rollback");
    assert_eq!(refused.json()["error"]["details"]["index"], 49);
    assert_eq!(instance.written(), before);

    items[49] = good;
    let page = json!({ "items": items });
    let landed = instance
        .call(&token, Method::POST, "/items/bulk", page)
        .await;
    assert_eq!(landed.status, StatusCode::OK, "{}", landed.text);
    assert_eq!(instance.written().items, 50);
}

#[tokio::test]
async fn a_tag_or_property_name_the_rules_refuse_refuses_the_whole_page() {
    let instance = Instance::start().await;
    let (_, token) = instance.key("text", notes("write")).await;
    let before = instance.written();
    let long = "a".repeat(129);
    for (atomic, fields) in [
        (true, json!({ "tags": [""] })),
        (true, json!({ "tags": ["   "] })),
        (false, json!({ "tags": [long] })),
        (true, json!({ "properties": { "": 1 } })),
    ] {
        let mut entry = json!({ "type": "core.note" });
        entry
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        let page = json!({ "atomic": atomic, "items": [entry] });
        let refused = instance
            .call(&token, Method::POST, "/items/bulk", page)
            .await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.text);
        assert_eq!(refused.code(), "validation_error", "{}", refused.text);
    }
    assert_eq!(instance.written(), before);
}

#[tokio::test]
async fn a_page_naming_one_natural_key_twice_lands_on_one_row() {
    let instance = Instance::start().await;
    let (_, token) = instance.key("twice", notes("write")).await;
    for (atomic, source_id) in [(true, "atomic"), (false, "best")] {
        let entry = |body: &str| {
            json!({
                "type": "core.note",
                "source_id": source_id,
                "properties": { "body": body },
            })
        };
        let page = json!({ "atomic": atomic, "items": [entry("first"), entry("second")] });
        let answer = instance
            .call(&token, Method::POST, "/items/bulk", page)
            .await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
        let answer = answer.json();
        let results = answer["results"].as_array().unwrap();
        assert_eq!(results[0]["outcome"], "created");
        assert_eq!(results[1]["outcome"], "updated");
        assert_eq!(results[0]["id"], results[1]["id"]);
        let path = format!("/items/{}", results[0]["id"].as_str().unwrap());
        let read = instance.get(&token, &path).await.json();
        assert_eq!(read["item"]["properties"]["body"], "second");
        assert_eq!(read["item"]["version"], 2);
    }
    assert_eq!(instance.written().items, 2);
}

#[tokio::test]
async fn a_system_row_stays_out_of_the_bin_where_a_note_goes_in() {
    let instance = Instance::start().await;
    let (_, token) = instance.key("system", json!({ "*": "write" })).await;
    let id = "01900000-0000-7000-8000-000000000001";
    let file = instance.dir.path().join("marfa.db");
    Connection::open(file)
        .unwrap()
        .execute(
            "INSERT INTO items (id, type, state, tier, source, properties, version, \
             schema_version, occurred_at, created_at, updated_at, last_activity_at) \
             VALUES (?1, 'system.folder', 'active', 'library', 'system', jsonb('{}'), 1, 1, '2026-01-01T00:00:00.000Z', \
             '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z', '2026-01-01T00:00:00.000Z')",
            [id],
        )
        .unwrap();

    let path = format!("/items/{id}");
    let refused = instance
        .call(&token, Method::DELETE, &path, json!({}))
        .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.text);
    assert_eq!(refused.code(), "type_not_permitted");
    let state = format!("SELECT count(*) FROM items WHERE id = '{id}' AND state = 'active'");
    assert_eq!(instance.count(&state), 1);

    let item = instance.note(&token, "binned").await;
    binned(
        &instance,
        &token,
        &format!("/items/{}", item["id"].as_str().unwrap()),
    )
    .await;
}

#[tokio::test]
async fn a_key_that_may_only_read_and_a_state_nothing_has_move_nothing() {
    let instance = Instance::start().await;
    let (_, writer) = instance.key("writer", notes("write")).await;
    let (_, reader) = instance.key_with("reader", purger("read")).await;
    let item = instance.note(&writer, "held").await;
    let path = format!("/items/{}", item["id"].as_str().unwrap());
    let moving = format!("{path}/transition");

    let unknown = json!({ "state": "shredded" });
    let refused = instance.call(&writer, Method::POST, &moving, unknown).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.text);
    assert_eq!(refused.code(), "validation_error");

    let before = instance.written();
    let binning = json!({ "state": "trashed" });
    for (method, door, body) in [
        (Method::DELETE, path.clone(), json!({})),
        (Method::POST, moving.clone(), binning.clone()),
        (Method::POST, format!("{path}/restore"), json!({})),
        (Method::POST, format!("{path}/purge"), json!({})),
    ] {
        let refused = instance.call(&reader, method, &door, body).await;
        assert_eq!(
            refused.status,
            StatusCode::FORBIDDEN,
            "{door}: {}",
            refused.text
        );
        assert_eq!(refused.code(), "type_not_permitted");
    }
    assert_eq!(instance.written(), before);

    let moved = instance.call(&writer, Method::POST, &moving, binning).await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.text);
}

#[tokio::test]
async fn a_row_placed_at_a_copys_id_cannot_take_the_losing_edit() {
    let marfa = Instance::start().await;
    let (key_id, token) = marfa.key("copies", json!({ "core.note": "write" })).await;
    let note = |body: &str, id: Option<&str>| {
        let mut made = json!({ "type": "core.note", "properties": { "body": body } });
        if let Some(id) = id {
            made["id"] = json!(id);
        }
        made
    };
    let made = marfa
        .call(&token, Method::POST, "/items", note("first", None))
        .await
        .json();
    let id = made["item"]["id"].as_str().unwrap().to_string();
    let path = format!("/items/{id}");
    let winner = json!({ "properties": { "body": "winner" }, "version": 1 });
    let won = marfa.call(&token, Method::PATCH, &path, winner).await;
    assert_eq!(won.status, StatusCode::OK, "{}", won.text);

    let guessed = copy_id(&id, 1, &format!("{key_id}\0retry"));
    let placed = marfa
        .call(
            &token,
            Method::POST,
            "/items",
            note("unrelated", Some(&guessed)),
        )
        .await;
    assert_eq!(placed.status, StatusCode::CREATED, "{}", placed.text);

    let loser = json!({ "properties": { "body": "the losing edit" }, "version": 1 });
    let sent = request(
        Method::PATCH,
        &format!("{path}?conflict=auto"),
        Some(&token),
        Some(loser.to_string()),
        Some("retry"),
    );
    let resolved = send(marfa.public.clone(), sent).await;
    assert_eq!(resolved.status, StatusCode::OK, "{}", resolved.text);
    let answer = resolved.json();
    let copy = answer["conflict_resolution"]["conflicted_copy_id"]
        .as_str()
        .unwrap();
    assert_ne!(copy, guessed);
    let kept = marfa.get(&token, &format!("/items/{copy}")).await.json();
    assert_eq!(kept["item"]["properties"]["body"], "the losing edit");
}

#[tokio::test]
async fn a_search_score_says_nothing_of_rows_the_key_cannot_read() {
    let marfa = Instance::start().await;
    let (_, reader) = marfa.key("notes", json!({ "core.note": "write" })).await;
    let (_, other) = marfa.key("tasks", json!({ "core.task": "write" })).await;
    for body in ["canary", "canary and a few more words besides"] {
        let made = json!({ "type": "core.note", "properties": { "body": body } });
        let made = marfa.call(&reader, Method::POST, "/items", made).await;
        assert_eq!(made.status, StatusCode::CREATED, "{}", made.text);
    }
    for _ in 0..5 {
        let filler = json!({ "type": "core.task", "properties": { "title": "elsewhere" } });
        let filler = marfa.call(&other, Method::POST, "/items", filler).await;
        assert_eq!(filler.status, StatusCode::CREATED, "{}", filler.text);
    }
    let task = json!({ "type": "core.task", "properties": { "title": "canary" } });
    let task = marfa
        .call(&other, Method::POST, "/items", task)
        .await
        .json();
    let task_id = task["item"]["id"].as_str().unwrap().to_string();
    let scores = async || -> Vec<Value> {
        let found = marfa.get(&reader, "/search?q=canary").await;
        assert_eq!(found.status, StatusCode::OK, "{}", found.text);
        found.json()["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|hit| hit["relevance_score"].clone())
            .collect()
    };
    let before = scores().await;
    assert_eq!(before.len(), 2);
    assert!(before[0].as_f64().unwrap() > before[1].as_f64().unwrap());

    let renamed = json!({ "properties": { "title": "unrelated" }, "version": 1 });
    let renamed = marfa
        .call(&other, Method::PATCH, &format!("/items/{task_id}"), renamed)
        .await;
    assert_eq!(renamed.status, StatusCode::OK, "{}", renamed.text);
    assert_eq!(scores().await, before);
    let worst_first = marfa
        .get(&reader, "/search?q=canary&direction=asc&limit=1")
        .await;
    assert_eq!(worst_first.status, StatusCode::OK, "{}", worst_first.text);
    let shown = worst_first.json()["data"][0]["relevance_score"].clone();
    assert_eq!(shown, before[1]);
}

type Totals = BTreeMap<String, (i64, i64)>;

/// What the kept totals say, and what counting the index itself says.
fn search_totals(instance: &Instance) -> [(Totals, Totals); 2] {
    let file = instance.dir.path().join("marfa.db");
    let db = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
    let read = |sql: &str| -> Totals {
        let mut totals = Totals::new();
        let mut statement = db.prepare(sql).unwrap();
        let mut found = statement.query([]).unwrap();
        while let Some(row) = found.next().unwrap() {
            let held = totals.entry(row.get::<_, String>(0).unwrap()).or_default();
            held.0 += row.get::<_, i64>(1).unwrap();
            held.1 += match row.get_ref(2).unwrap() {
                rusqlite::types::ValueRef::Blob(sizes) => tokens_of(sizes).unwrap(),
                value => value.as_i64().unwrap(),
            };
        }
        totals.retain(|_, (entries, tokens)| (*entries, *tokens) != (0, 0));
        totals
    };
    [
        (
            read("SELECT type || ' ' || source, entries, tokens FROM items_fts_totals"),
            read(
                "SELECT i.type || ' ' || i.source, 1, d.sz FROM items_fts_docsize d \
                 JOIN items i ON i.seq = d.id",
            ),
        ),
        (
            read("SELECT CAST(seq AS TEXT), indexed, indexed_tokens FROM table_summaries"),
            read(
                "SELECT CAST(m.table_seq AS TEXT), 1, d.sz FROM rows_fts_docsize d \
                 JOIN row_search m ON m.seq = d.id \
                 JOIN table_summaries s ON s.seq = m.table_seq",
            ),
        ),
    ]
}

fn assert_totals_hold(instance: &Instance, step: &str) {
    for (kept, counted) in search_totals(instance) {
        assert_eq!(kept, counted, "after {step}");
    }
}

#[tokio::test]
async fn the_search_totals_follow_every_write_to_either_index() {
    let marfa = Instance::start().await;
    let purging = json!({ "type_permissions": { "*": "write" }, "permissions": ["items.purge"] });
    let (_, owner) = marfa.key_with("owner", purging.clone()).await;
    let (_, other) = marfa.key_with("other", purging).await;
    let chat = json!({
        "id": "user.chat",
        "version": 1,
        "fields": { "title": { "type": "string" } },
        "tables": { "messages": { "columns": {
            "text": { "type": "string", "searchable": true },
            "aside": { "type": "string", "searchable": true },
        } } },
    });
    let registered = marfa.local(Method::POST, "/types", chat.clone()).await;
    assert_eq!(
        registered.status,
        StatusCode::CREATED,
        "{}",
        registered.text
    );
    let made = |token: &str, body: Value| {
        let token = token.to_string();
        let marfa = &marfa;
        async move {
            let made = marfa.call(&token, Method::POST, "/items", body).await;
            assert_eq!(made.status, StatusCode::CREATED, "{}", made.text);
            made.json()["item"]["id"].as_str().unwrap().to_string()
        }
    };
    let note = made(
        &owner,
        json!({ "type": "core.note", "properties": { "body": "one two" } }),
    )
    .await;
    let gone = made(
        &other,
        json!({ "type": "core.note", "properties": { "body": "three" } }),
    )
    .await;
    let room = made(
        &owner,
        json!({ "type": "user.chat", "properties": { "title": "Room" } }),
    )
    .await;
    assert_totals_hold(&marfa, "creates");

    let path = format!("/items/{note}");
    let edited = json!({ "properties": { "body": "one two three four" }, "version": 1 });
    let edited = marfa.call(&owner, Method::PATCH, &path, edited).await;
    assert_eq!(edited.status, StatusCode::OK, "{}", edited.text);
    let tagged = json!({ "tags": ["alpha", "beta"] });
    let tagged = marfa
        .call(&owner, Method::POST, &format!("{path}/tags"), tagged)
        .await;
    assert!(tagged.status.is_success(), "{}", tagged.text);
    let plain =
        json!({ "id": "user.plain", "version": 1, "fields": { "body": { "type": "string" } } });
    let plain = marfa.local(Method::POST, "/types", plain).await;
    assert_eq!(plain.status, StatusCode::CREATED, "{}", plain.text);
    let version = marfa.get(&owner, &path).await.json()["item"]["version"].clone();
    let moved = json!({ "type": "user.plain", "retype": true, "version": version });
    let moved = marfa.call(&owner, Method::PATCH, &path, moved).await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.text);
    assert_totals_hold(&marfa, "an edit, tags and a retype");

    let rows = format!("/items/{room}/tables/messages/rows");
    let [a, b, c] = [(); 3].map(|()| uuid::Uuid::now_v7().to_string());
    let put = json!({ "operations": [
        { "op": "put", "id": a, "values": { "text": "hello there", "aside": "x" } },
        { "op": "put", "id": b, "values": { "text": "a much longer message than the first" } },
        { "op": "put", "id": c, "values": { "aside": "only aside" } },
    ] });
    let put = marfa.call(&owner, Method::POST, &rows, put).await;
    assert_eq!(put.status, StatusCode::OK, "{}", put.text);
    let changed = json!({ "operations": [
        { "op": "patch", "id": a, "values": { "text": "hello" } },
        { "op": "delete", "id": c },
    ] });
    let changed = marfa.call(&owner, Method::POST, &rows, changed).await;
    assert_eq!(changed.status, StatusCode::OK, "{}", changed.text);
    assert_totals_hold(&marfa, "row writes");

    let mut narrowed = chat.clone();
    narrowed["tables"]["messages"]["columns"]["aside"] = json!({ "type": "string" });
    narrowed["revision"] = marfa.revision("user.chat").await.into();
    let narrowed = marfa
        .local(Method::PUT, "/types/user.chat?force=true", narrowed)
        .await;
    assert_eq!(narrowed.status, StatusCode::OK, "{}", narrowed.text);
    assert_totals_hold(&marfa, "a column taken out of search");

    for (token, id) in [(&owner, &room), (&other, &gone)] {
        let trashed = marfa
            .call(token, Method::DELETE, &format!("/items/{id}"), json!({}))
            .await;
        assert_eq!(trashed.status, StatusCode::OK, "{}", trashed.text);
    }
    assert_totals_hold(&marfa, "trashing");
    let restored = marfa
        .call(
            &owner,
            Method::POST,
            &format!("/items/{room}/restore"),
            json!({}),
        )
        .await;
    assert_eq!(restored.status, StatusCode::OK, "{}", restored.text);
    let purged = marfa
        .call(
            &other,
            Method::POST,
            &format!("/items/{gone}/purge"),
            json!({}),
        )
        .await;
    assert_eq!(purged.status, StatusCode::OK, "{}", purged.text);
    assert_totals_hold(&marfa, "a restore and a purge");
    let [(items, _), (tables, _)] = search_totals(&marfa);
    assert!(
        items.keys().any(|key| key.starts_with("user.plain ")),
        "{items:?}"
    );
    assert!(!tables.is_empty());

    let path = format!("/items/{room}");
    let trashed = marfa.call(&owner, Method::DELETE, &path, json!({})).await;
    assert_eq!(trashed.status, StatusCode::OK, "{}", trashed.text);
    let purged = marfa
        .call(&owner, Method::POST, &format!("{path}/purge"), json!({}))
        .await;
    assert_eq!(purged.status, StatusCode::OK, "{}", purged.text);
    assert_totals_hold(&marfa, "purging an item with rows");
}

#[tokio::test]
async fn a_key_reading_part_of_the_instance_searches_words_that_hold_no_letters() {
    let marfa = Instance::start().await;
    let (_, reader) = marfa.key("notes", json!({ "core.note": "write" })).await;
    let (_, other) = marfa.key("tasks", json!({ "core.task": "write" })).await;
    for (token, body) in [(&reader, "plain words here"), (&other, "plain words there")] {
        let kind = if *token == reader {
            "core.note"
        } else {
            "core.task"
        };
        let made = json!({ "type": kind, "properties": { "title": body, "body": body } });
        let made = marfa.call(token, Method::POST, "/items", made).await;
        assert_eq!(made.status, StatusCode::CREATED, "{}", made.text);
    }
    for q in [
        "plain",
        "plain - words",
        "- plain",
        "plain words ---",
        "\u{1F600} plain",
    ] {
        let path = format!("/search?q={}", urlencoding(q));
        let found = marfa.get(&reader, &path).await;
        assert_eq!(found.status, StatusCode::OK, "{q}: {}", found.text);
        let hits = found.json()["data"].as_array().unwrap().len();
        assert_eq!(hits, 1, "{q}: {}", found.text);
    }
}

fn thing_type() -> Value {
    json!({
        "id": "acme.thing",
        "fields": {
            "title": { "type": "string" },
            "count": { "type": "number" },
            "link": { "type": "url" },
        },
    })
}

fn thing(source_id: &str) -> Value {
    json!({
        "type": "acme.thing",
        "source_id": source_id,
        "properties": { "title": "t", "count": 1, "link": "https://example.com/a" },
    })
}

async fn things() -> (Instance, String) {
    let instance = Instance::start().await;
    let registered = instance.local(Method::POST, "/types", thing_type()).await;
    assert_eq!(
        registered.status,
        StatusCode::CREATED,
        "{}",
        registered.text
    );
    let grants = json!({
        "type_permissions": { "*": "write" },
        "edge_permissions": { "*": "write" },
    });
    let (_, token) = instance.key_with("equal", grants).await;
    (instance, token)
}

impl Instance {
    async fn sent(
        &self,
        token: &str,
        method: Method,
        path: &str,
        body: &Value,
        key: Option<&str>,
    ) -> Reply {
        let sent = request(method, path, Some(token), Some(body.to_string()), key);
        send(self.public.clone(), sent).await
    }

    async fn read(&self, token: &str, path: &str) -> Value {
        let read = self.get(token, path).await;
        assert_eq!(read.status, StatusCode::OK, "{}", read.text);
        read.json()["item"].clone()
    }
}

fn unchanged(answer: &Reply, instance: &Instance, before: Written, stored: &Value) {
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
    let body = answer.json();
    assert_eq!(body["acknowledged"], true, "{}", answer.text);
    for member in ["id", "version", "updated_at", "properties", "tier"] {
        assert_eq!(body["item"][member], stored[member], "{member}");
    }
    assert_eq!(instance.written(), before);
}

fn stored_next(answer: &Reply, instance: &Instance, before: Written, version: i64) -> Value {
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
    let body = answer.json();
    assert_eq!(body["acknowledged"], Value::Null, "{}", answer.text);
    assert_eq!(body["item"]["version"], version, "{}", answer.text);
    let after = instance.written();
    assert_eq!(after.versions, before.versions + 1);
    assert_eq!(after.events, before.events + 1);
    body["item"].clone()
}

#[tokio::test]
async fn a_write_that_changes_nothing_stores_nothing_at_each_door() {
    let (instance, token) = things().await;
    for (round, keyed) in [false, true].into_iter().enumerate() {
        let source_id = format!("equal-{round}");
        let (id, path) = made(&instance, &token, thing(&source_id)).await;
        let stored = instance.read(&token, &path).await;
        let same = json!({ "title": "t", "count": 1, "link": "https://example.com/a" });
        let doors = [
            (
                Method::PATCH,
                path.clone(),
                json!({ "version": 1, "properties": { "title": "t" } }),
            ),
            (
                Method::PATCH,
                path.clone(),
                json!({ "version": 1, "properties": {} }),
            ),
            (
                Method::PATCH,
                path.clone(),
                json!({ "version": 1, "properties": same, "tier": "library" }),
            ),
            (Method::POST, "/items".to_string(), thing(&source_id)),
        ];
        for (at, (method, door, body)) in doors.into_iter().enumerate() {
            let key = format!("equal-{round}-{at}");
            let before = instance.written();
            let sent = keyed.then_some(key.as_str());
            let answer = instance
                .sent(&token, method.clone(), &door, &body, sent)
                .await;
            unchanged(&answer, &instance, before, &stored);
            if keyed {
                let again = instance.sent(&token, method, &door, &body, sent).await;
                assert_eq!(again.text, answer.text);
                assert!(again.headers.contains_key("idempotency-replayed"));
                assert_eq!(instance.written(), before);
            }
        }
        for atomic in [true, false] {
            let before = instance.written();
            let page = json!({ "atomic": atomic, "items": [thing(&source_id)] });
            let answer = instance
                .sent(&token, Method::POST, "/items/bulk", &page, None)
                .await;
            assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
            let body = answer.json();
            assert_eq!(
                body["results"][0],
                json!({ "index": 0, "outcome": "skipped", "reason": "unchanged", "id": id }),
            );
            assert_eq!(body["counts"]["skipped"], 1, "{}", answer.text);
            assert_eq!(body["counts"]["updated"], 0, "{}", answer.text);
            assert_eq!(instance.written(), before);
        }
        assert_eq!(instance.read(&token, &path).await["version"], 1);
    }
}

#[tokio::test]
async fn a_write_equal_after_normalisation_stores_nothing() {
    let (instance, token) = things().await;
    let (_, path) = made(&instance, &token, thing("normal")).await;
    let stored = instance.read(&token, &path).await;
    let sent = json!({
        "version": 1,
        "properties": { "title": null, "count": 1.0, "link": "  https://example.com/a  " },
    });
    let before = instance.written();
    let answer = instance
        .sent(&token, Method::PATCH, &path, &sent, None)
        .await;
    unchanged(&answer, &instance, before, &stored);

    let upsert = json!({
        "type": "acme.thing",
        "source_id": "normal",
        "properties": { "count": 1.0, "link": " https://example.com/a" },
    });
    let answer = instance
        .sent(&token, Method::POST, "/items", &upsert, None)
        .await;
    unchanged(&answer, &instance, before, &stored);

    let witness = json!({ "version": 1, "properties": { "link": "https://example.com/b" } });
    let answer = instance
        .sent(&token, Method::PATCH, &path, &witness, None)
        .await;
    stored_next(&answer, &instance, before, 2);
}

#[tokio::test]
async fn a_write_equal_except_one_field_is_stored() {
    let (instance, token) = things().await;
    let mut body = thing("except");
    body["tags"] = json!(["a"]);
    let (_, path) = made(&instance, &token, body).await;
    let target = instance.note(&token, "target").await["id"]
        .as_str()
        .unwrap()
        .to_string();

    let mut upsert = thing("except");
    upsert["properties"]["title"] = json!("u");
    upsert["tier"] = json!("feed");
    let tagged = |tags: Value| {
        let mut body = upsert.clone();
        body["tags"] = tags;
        body
    };
    let steps = [
        (
            Method::PATCH,
            path.clone(),
            json!({ "version": 1, "properties": { "title": "u" } }),
        ),
        (
            Method::PATCH,
            path.clone(),
            json!({ "version": 2, "tier": "feed" }),
        ),
        (
            Method::POST,
            "/items".to_string(),
            tagged(json!(["a", "b"])),
        ),
        (
            Method::POST,
            "/items".to_string(),
            tagged(json!(["b", "a"])),
        ),
        (Method::POST, "/items".to_string(), tagged(json!(["b"]))),
        (
            Method::PATCH,
            path.clone(),
            json!({ "version": 6, "properties": { "count": 2 } }),
        ),
    ];
    for (at, (method, door, body)) in steps.into_iter().enumerate() {
        let before = instance.written();
        let answer = instance.sent(&token, method, &door, &body, None).await;
        stored_next(&answer, &instance, before, at as i64 + 2);
    }

    let before = instance.written();
    let edge = json!({ "version": 7, "edges": { "about": [target] } });
    let answer = instance
        .sent(&token, Method::PATCH, &path, &edge, None)
        .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
    assert_eq!(
        answer.json()["acknowledged"],
        Value::Null,
        "{}",
        answer.text
    );
    assert_eq!(answer.json()["item"]["version"], 7);
    assert_eq!(instance.count("SELECT count(*) FROM edges"), 1);
    assert_eq!(instance.written().versions, before.versions);
    assert!(instance.written().events > before.events);

    let stored = instance.read(&token, &path).await;
    let before = instance.written();
    let same = json!({
        "version": 7,
        "properties": { "count": 2 },
        "edges": { "about": [target] },
    });
    let answer = instance
        .sent(&token, Method::PATCH, &path, &same, None)
        .await;
    unchanged(&answer, &instance, before, &stored);

    let removed = json!({ "version": 7, "properties": { "count": 2 }, "edges": { "about": [] } });
    let answer = instance
        .sent(&token, Method::PATCH, &path, &removed, None)
        .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
    assert_eq!(
        answer.json()["acknowledged"],
        Value::Null,
        "{}",
        answer.text
    );
    assert_eq!(answer.json()["item"]["version"], 7);
    assert_eq!(instance.count("SELECT count(*) FROM edges"), 0);
    assert_eq!(instance.written().versions, before.versions);
    assert!(instance.written().events > before.events);
}

#[tokio::test]
async fn a_stale_version_is_refused_before_the_write_is_found_equal() {
    let (instance, token) = things().await;
    let (_, path) = made(&instance, &token, thing("stale")).await;
    let moved = json!({ "version": 1, "properties": { "title": "b" } });
    let answer = instance
        .sent(&token, Method::PATCH, &path, &moved, None)
        .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
    let stored = instance.read(&token, &path).await;
    let before = instance.written();

    let exact = json!({ "version": 1, "version_match": "exact", "properties": { "title": "b" } });
    let collision = json!({ "version": 1, "properties": { "title": "b" } });
    let edges = json!({ "version": 1, "edges": { "about": [] } });
    for body in [exact, collision, edges] {
        let answer = instance
            .sent(&token, Method::PATCH, &path, &body, None)
            .await;
        assert_eq!(answer.status, StatusCode::CONFLICT, "{}", answer.text);
        assert_eq!(answer.code(), "version_conflict");
    }
    assert_eq!(instance.written(), before);

    let echo = json!({ "version": 1, "properties": { "count": 1 } });
    let answer = instance
        .sent(&token, Method::PATCH, &path, &echo, None)
        .await;
    unchanged(&answer, &instance, before, &stored);
    let merging = json!({ "version": 1, "properties": { "count": 3 } });
    let answer = instance
        .sent(&token, Method::PATCH, &path, &merging, None)
        .await;
    stored_next(&answer, &instance, before, 3);
}

#[tokio::test]
async fn a_page_of_equal_and_changed_entries_counts_and_announces_the_changed() {
    let (instance, token) = things().await;
    for atomic in [true, false] {
        let name = |at: &str| format!("page-{atomic}-{at}");
        let mut ids = Vec::new();
        for at in ["same", "other", "spaced"] {
            ids.push(made(&instance, &token, thing(&name(at))).await.0);
        }
        let mut changed = thing(&name("other"));
        changed["properties"]["title"] = json!("changed");
        let mut spaced = thing(&name("spaced"));
        spaced["properties"] = json!({ "count": 1.0, "link": " https://example.com/a " });
        let items = [thing(&name("same")), changed, thing(&name("new")), spaced];
        let before = instance.written();
        let page = json!({ "atomic": atomic, "items": items });
        let answer = instance
            .sent(&token, Method::POST, "/items/bulk", &page, None)
            .await;
        assert_eq!(answer.status, StatusCode::OK, "{}", answer.text);
        let body = answer.json();
        let outcomes: Vec<&Value> = body["results"]
            .as_array()
            .unwrap()
            .iter()
            .map(|result| &result["outcome"])
            .collect();
        assert_eq!(outcomes, ["skipped", "updated", "created", "skipped"]);
        assert_eq!(body["results"][0]["reason"], "unchanged");
        assert_eq!(body["results"][0]["id"], ids[0]);
        assert_eq!(body["results"][3]["reason"], "unchanged");
        assert_eq!(
            body["counts"],
            json!({ "created": 1, "updated": 1, "skipped": 2, "errored": 0 })
        );
        let after = instance.written();
        assert_eq!(after.items, before.items + 1);
        assert_eq!(after.versions, before.versions + 1);
        assert_eq!(after.events, before.events + 2);
    }
}

fn urlencoding(text: &str) -> String {
    form_urlencoded::byte_serialize(text.as_bytes()).collect()
}

// Holds the writer while `request` queues its write, drops `request`, then lets the writer go.
async fn dropped_while_its_write_waits(instance: &Instance, action: &str, request: impl Future) {
    let (release, held) = std::sync::mpsc::channel::<()>();
    let (taken, running) = tokio::sync::oneshot::channel::<()>();
    let app = instance.app.clone();
    let blocker = tokio::spawn(async move {
        let busy = move |_: &rusqlite::Transaction<'_>| {
            let _ = taken.send(());
            let _ = held.recv();
            Ok(())
        };
        app.db.write(marfa_server::db::Write::own(), busy).await
    });
    running.await.unwrap();
    let mut request = Box::pin(request);
    std::future::poll_fn(|cx| {
        assert!(request.as_mut().poll(cx).is_pending());
        let queued = instance.app.faults.queued_writes();
        if queued.contains(&Some(action)) {
            return std::task::Poll::Ready(());
        }
        cx.waker().wake_by_ref();
        std::task::Poll::Pending
    })
    .await;
    drop(request);
    release.send(()).unwrap();
    blocker.await.unwrap().unwrap();
}

async fn until(what: &str, mut done: impl AsyncFnMut() -> bool) {
    for _ in 0..500 {
        if done().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("{what}");
}

#[tokio::test]
async fn a_bulk_action_whose_request_is_dropped_during_the_write_still_runs() {
    let instance = Instance::start().await;
    let (_, token) = instance.key("bulk", json!({ "*": "write" })).await;
    let item = instance.note(&token, "trashed in the end").await;
    let id = item["id"].as_str().unwrap().to_string();
    let path = format!("/items?state=any&filter=id%20eq%20%22{id}%22");
    marfa_server::app::jobs::start(&instance.app);
    tokio::time::sleep(Duration::from_millis(100)).await;

    let body = json!({
        "action": "transition",
        "state": "trashed",
        "filter": { "type": "core.note" },
    });
    let request = instance.call(&token, Method::POST, "/items/bulk-actions", body);
    dropped_while_its_write_waits(&instance, "items.bulk_action", request).await;

    until("the dropped request's job never ran", async || {
        instance.get(&token, &path).await.json()["data"][0]["state"] == "trashed"
    })
    .await;
    instance.app.close().await;
}

#[tokio::test]
async fn a_type_move_whose_request_is_dropped_during_the_write_still_runs() {
    let instance = Instance::start().await;
    let (_, token) = instance.key("movers", json!({ "*": "write" })).await;
    for id in ["user.from", "user.to"] {
        let made = instance
            .local(
                Method::POST,
                "/types",
                json!({ "id": id, "version": 1, "fields": { "note": { "type": "string" } } }),
            )
            .await;
        assert_eq!(made.status, StatusCode::CREATED, "{}", made.text);
    }
    let made = instance
        .call(
            &token,
            Method::POST,
            "/items",
            json!({ "type": "user.from", "properties": { "note": "moved in the end" } }),
        )
        .await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.text);
    let path = format!("/items/{}", made.json()["item"]["id"].as_str().unwrap());
    marfa_server::app::jobs::start(&instance.app);
    tokio::time::sleep(Duration::from_millis(100)).await;

    let request = instance.call(
        &token,
        Method::POST,
        "/types/user.from/move",
        json!({ "to": "user.to" }),
    );
    dropped_while_its_write_waits(&instance, "items.bulk_action", request).await;

    until("the dropped request's move never ran", async || {
        instance.get(&token, &path).await.json()["item"]["type"] == "user.to"
    })
    .await;
    instance.app.close().await;
}

struct Queued {
    instance: Instance,
    token: String,
    jobs: Vec<String>,
}

impl Queued {
    async fn two() -> Queued {
        let instance = Instance::start().await;
        let (_, token) = instance.key("bulk", json!({ "*": "write" })).await;
        let mut jobs = Vec::new();
        for tag in ["first", "second"] {
            let item = instance.note(&token, tag).await;
            let id = item["id"].as_str().unwrap();
            let body = json!({
                "action": "update_tags",
                "add": [tag],
                "filter": { "type": "core.note", "filter": format!("id eq \"{id}\"") },
            });
            let queued = instance
                .call(&token, Method::POST, "/items/bulk-actions", body)
                .await;
            assert_eq!(queued.status, StatusCode::ACCEPTED, "{}", queued.text);
            jobs.push(queued.json()["id"].as_str().unwrap().to_string());
        }
        Queued {
            instance,
            token,
            jobs,
        }
    }

    async fn sql(&self, statement: String) {
        self.instance
            .app
            .db
            .write(marfa_server::db::Write::own(), move |tx| {
                Ok(tx.execute_batch(&statement)?)
            })
            .await
            .unwrap();
    }

    async fn unread(&self, job: usize) {
        self.sql(format!(
            "UPDATE bulk_jobs SET input = json_object('action', 'retired', 'fanout', json('true')) \
             WHERE id = '{}'",
            self.jobs[job]
        ))
        .await;
    }

    async fn job(&self, job: usize) -> Reply {
        let path = format!("/items/bulk-actions/jobs/{}", self.jobs[job]);
        self.instance.get(&self.token, &path).await
    }

    async fn ended(&self, job: usize) -> Value {
        until("the job never ended", async || {
            let read = self.job(job).await.json();
            ["completed", "failed"].contains(&read["status"].as_str().unwrap_or(""))
        })
        .await;
        self.job(job).await.json()
    }

    fn tagged(&self, tag: &str) -> bool {
        let sql = format!("SELECT count(*) FROM item_tags WHERE tag = '{tag}'");
        self.instance.count(&sql) == 1
    }
}

#[tokio::test]
async fn a_job_whose_stored_request_does_not_read_is_failed_and_the_next_job_runs() {
    for status in ["queued", "in_progress"] {
        let queued = Queued::two().await;
        queued.unread(0).await;
        queued
            .sql(format!(
                "UPDATE bulk_jobs SET status = '{status}' WHERE id = '{}'",
                queued.jobs[0]
            ))
            .await;
        assert_eq!(queued.job(0).await.json()["status"], status);
        marfa_server::app::jobs::start(&queued.instance.app);

        assert_eq!(queued.ended(1).await["status"], "completed");
        assert!(queued.tagged("second"));
        let failed = queued.ended(0).await;
        assert_eq!(failed["status"], "failed", "{failed}");
        let error = failed["error"].as_str().unwrap();
        assert!(
            error.contains("stored request could not be read"),
            "{error}"
        );
        assert_eq!(failed["result"]["action"], "update_tags");
        assert!(!queued.tagged("first"));
        queued.instance.app.close().await;
    }
}

#[tokio::test]
async fn a_job_whose_stored_request_does_not_read_is_ended_by_a_cancel() {
    let queued = Queued::two().await;
    queued.unread(0).await;
    let path = format!("/items/bulk-actions/jobs/{}/cancel", queued.jobs[0]);
    let canceled = queued
        .instance
        .call(&queued.token, Method::POST, &path, json!({}))
        .await;
    assert_eq!(canceled.status, StatusCode::OK, "{}", canceled.text);
    assert_eq!(canceled.json()["status"], "canceled");
    assert_eq!(queued.job(0).await.json()["status"], "canceled");
    queued.instance.app.close().await;
}

#[tokio::test]
async fn a_job_whose_stored_errors_do_not_read_is_failed_and_the_next_job_runs() {
    let queued = Queued::two().await;
    queued
        .sql(format!(
            "INSERT INTO bulk_job_notes (job_id, kind, name, body) \
             VALUES ('{}', 'error', 'an item', NULL)",
            queued.jobs[0]
        ))
        .await;
    marfa_server::app::jobs::start(&queued.instance.app);
    assert_eq!(queued.ended(1).await["status"], "completed");
    assert_eq!(queued.ended(0).await["status"], "failed");
    queued.instance.app.close().await;
}

#[tokio::test]
async fn a_job_the_database_could_not_read_in_time_is_not_failed() {
    let queued = Queued::two().await;
    queued
        .instance
        .app
        .faults
        .set("refuse:write", None)
        .unwrap();
    marfa_server::app::jobs::start(&queued.instance.app);
    until("the worker never tried", async || {
        let faults = queued.instance.app.faults.list();
        faults.iter().any(|fault| fault.fired > 1)
    })
    .await;
    queued.instance.app.faults.clear(Some("refuse:write"));
    assert_eq!(queued.ended(0).await["status"], "completed");
    queued.instance.app.close().await;
}

struct Importing {
    instance: Instance,
    token: String,
}

impl Importing {
    async fn start() -> Importing {
        let instance = Instance::start().await;
        let app = &instance.app;
        let door = marfa_server::http::transfer_door(app.clone());
        app.transfers.attach(door);
        marfa_server::app::transfers::start(app);
        // Time for the runner to find nothing queued and wait to be woken.
        tokio::time::sleep(Duration::from_millis(100)).await;
        let token = instance.key("imports", json!({ "*": "write" })).await.1;
        Importing { instance, token }
    }

    fn request(&self) -> impl Future<Output = Reply> {
        let import = json!({ "import": {
            "content": "id,title\n1,one\n", "format": "csv", "type": "core.note",
            "name": "a", "match_key": "id",
        } });
        self.instance
            .call(&self.token, Method::POST, "/transfers", import)
    }

    async fn previewed(&self) -> String {
        let started = self.request().await;
        assert_eq!(started.status, StatusCode::ACCEPTED, "{}", started.text);
        let path = format!("/transfers/{}", started.json()["id"].as_str().unwrap());
        self.reaches(&path, "previewed").await;
        path
    }

    async fn reaches(&self, path: &str, phase: &str) {
        until(&format!("the import never read {phase}"), async || {
            self.instance.get(&self.token, path).await.json()["phase"] == phase
        })
        .await;
    }
}

#[tokio::test]
async fn an_import_whose_start_is_dropped_during_the_write_is_still_previewed() {
    let imports = Importing::start().await;
    let instance = &imports.instance;
    dropped_while_its_write_waits(instance, "transfers.start", imports.request()).await;
    until("the import never read previewed", async || {
        let open = instance.get(&imports.token, "/transfers").await.json();
        open["data"][0]["phase"] == "previewed"
    })
    .await;
    instance.app.close().await;
}

#[tokio::test]
async fn an_import_whose_confirm_is_dropped_during_the_write_is_still_written() {
    let imports = Importing::start().await;
    let instance = &imports.instance;
    let path = imports.previewed().await;
    let confirm = format!("{path}/confirm");
    let request = instance.call(&imports.token, Method::POST, &confirm, json!({}));
    dropped_while_its_write_waits(instance, "transfers.confirm", request).await;
    imports.reaches(&path, "completed").await;
    instance.app.close().await;
}

#[tokio::test]
async fn an_import_whose_cancel_is_dropped_during_the_write_lets_go_of_what_it_read() {
    let imports = Importing::start().await;
    let instance = &imports.instance;
    let path = imports.previewed().await;
    let held = || instance.app.transfers.machines_held();
    assert_eq!(held(), 1, "the witness: a preview is held");
    let cancel = format!("{path}/cancel");
    let request = instance.call(&imports.token, Method::POST, &cancel, json!({}));
    dropped_while_its_write_waits(instance, "transfers.cancel", request).await;
    imports.reaches(&path, "canceled").await;
    assert_eq!(held(), 0);
    instance.app.close().await;
}

#[tokio::test]
async fn a_type_change_whose_request_is_dropped_during_the_write_reaches_every_row() {
    let instance = Instance::start().await;
    let (_, token) = instance.key("paged", json!({ "*": "write" })).await;
    let searchable = made_searchable(&instance, &token).await;
    let request = instance.local(Method::PUT, "/types/user.paged", searchable);
    dropped_while_its_write_waits(&instance, "type.replace", request).await;
    until("the last row never reached the search index", async || {
        last_words(&instance, &token).await == 1
    })
    .await;
    instance.app.close().await;
}
