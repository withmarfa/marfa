//! A connector registers only under a key a connector host minted for an
//! installed plugin's connector. This is the one way a test gets such a key.

use std::sync::atomic::{AtomicU32, Ordering};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode, header};
use serde_json::{Value, json};
use tower::ServiceExt;

static NEXT: AtomicU32 = AtomicU32::new(1);

pub struct Hosted {
    pub id: String,
    pub key: String,
    pub plugin: String,
}

async fn send(
    router: &Router,
    method: Method,
    path: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(path);
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let request = match body {
        Some(body) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    };
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// Installs a plugin whose connector writes one type and has `source`, links a
/// connector host, assigns the connector to it and has the host mint the key.
/// `changes` is applied to the key by the owner, for a test that needs a reach
/// the mint does not give: a permission map named there is added to the one
/// the mint gave.
pub async fn mint(public: &Router, control: &Router, source: &str, changes: Value) -> Hosted {
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let plugin = format!("hosted-{n}");
    let root = format!("hosted{n}");
    let kind = format!("{root}.entry");
    let bundle = json!({
        "format": 1,
        "name": plugin,
        "title": "Entries",
        "description": "Entries a test connector writes.",
        "mark": "lucide:rss",
        "maker": "Marfa",
        "marfa": "0.0.1",
        "version": "1.0.0",
        "types": [{
            "id": kind,
            "description": "An entry a service holds.",
            "fields": { "note": { "type": "string" } },
        }],
        "edge_types": [],
        "connector": {
            "source": source,
            "source_name": "Example service",
            "source_mark": "lucide:rss",
            "kinds": [{ "name": "entry", "type": kind, "direction": "in" }],
            "runs": { "on": "host" },
        },
    });
    let (status, body) = send(control, Method::POST, "/plugins", None, Some(bundle)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let named = json!({ "name": format!("host-{n}") });
    let (status, host) = send(control, Method::POST, "/connector-hosts", None, Some(named)).await;
    assert_eq!(status, StatusCode::CREATED, "{host}");
    let host_id = host["host"]["id"].as_str().unwrap();
    let (status, redeemed) = send(
        public,
        Method::POST,
        "/connector-hosts/redeem",
        None,
        Some(json!({ "code": host["code"] })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{redeemed}");
    let host_key = redeemed["key"].as_str().unwrap();
    let assign = format!("/plugins/{plugin}/connector");
    let (status, body) = send(
        control,
        Method::PUT,
        &assign,
        None,
        Some(json!({ "host": host_id })),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let minted_at = format!("/connector-hosts/self/connectors/{plugin}/key");
    let (status, minted) = send(public, Method::POST, &minted_at, Some(host_key), None).await;
    assert_eq!(status, StatusCode::CREATED, "{minted}");
    let id = minted["key_id"].as_str().unwrap().to_string();
    let key = minted["key"].as_str().unwrap().to_string();

    if let Some(changes) = changes.as_object().filter(|changes| !changes.is_empty()) {
        let (status, held) = send(public, Method::GET, "/keys/current", Some(&key), None).await;
        assert_eq!(status, StatusCode::OK, "{held}");
        let mut body = changes.clone();
        for map in [
            "type_permissions",
            "edge_permissions",
            "extension_permissions",
            "metadata_permissions",
            "profile_permissions",
        ] {
            if let Some(named) = changes.get(map).and_then(Value::as_object) {
                let mut merged = held[map].as_object().cloned().unwrap_or_default();
                merged.extend(named.clone());
                body.insert(map.to_string(), Value::Object(merged));
            }
        }
        let path = format!("/keys/{id}");
        let (status, changed) = send(
            control,
            Method::PATCH,
            &path,
            None,
            Some(Value::Object(body)),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{changed}");
    }
    Hosted { id, key, plugin }
}
