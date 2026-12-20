use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode, header};
use marfa_server::app::App;
use marfa_server::db::Write;
use marfa_server::http::{control, public};
use marfa_server::settings::{Environment, Settings};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

struct Instance {
    _dir: TempDir,
    app: Arc<App>,
    public: Router,
    control: Router,
    writer: String,
}

struct Reply {
    status: StatusCode,
    body: Value,
}

async fn send(
    router: &Router,
    token: Option<&str>,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> Reply {
    let mut builder = Request::builder().method(method).uri(path);
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let request = match body {
        Some(body) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string())),
        None => builder.body(Body::empty()),
    };
    let response = router.clone().oneshot(request.unwrap()).await.unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    Reply {
        status,
        body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    }
}

impl Instance {
    async fn start() -> Instance {
        let mut instance = Instance::open(TempDir::new().unwrap()).await;
        instance.writer = instance
            .key(json!({
                "label": "writer",
                "source": "writer",
                "permissions": ["schema.write", "items.purge"],
                "type_permissions": { "*": "write" },
                "metadata_permissions": { "types": "write" },
            }))
            .await;
        instance
    }

    // Stops the server, lets `change` write to its database as an older release would have, and starts it again.
    async fn restart(self, change: &str) -> Instance {
        self.app.close().await;
        let Instance {
            _dir: dir, writer, ..
        } = self;
        let database = rusqlite::Connection::open(dir.path().join("marfa.db")).unwrap();
        database.execute_batch(change).unwrap();
        drop(database);
        let mut instance = Instance::open(dir).await;
        instance.writer = writer;
        instance
    }

    async fn open(dir: TempDir) -> Instance {
        let database = dir.path().join("marfa.db");
        let blobs = dir.path().join("blobs");
        let socket = dir.path().join("s.sock");
        let pairs = [
            ("MARFA_DATABASE_PATH", database.to_str().unwrap()),
            ("MARFA_BLOB_PATH", blobs.to_str().unwrap()),
            ("MARFA_CONTROL_SOCKET", socket.to_str().unwrap()),
            ("MARFA_RATE_LIMIT_ENABLED", "false"),
        ];
        let settings = Settings::read(Environment::from_pairs(&pairs)).unwrap();
        let app = App::start(settings).await.unwrap();
        Instance {
            _dir: dir,
            public: public(app.clone()),
            control: control(app.clone()),
            app,
            writer: String::new(),
        }
    }

    async fn key(&self, body: Value) -> String {
        let minted = send(&self.control, None, Method::POST, "/keys", Some(body)).await;
        assert_eq!(minted.status, StatusCode::CREATED, "{}", minted.body);
        minted.body["key"].as_str().unwrap().to_string()
    }

    async fn call(&self, method: Method, path: &str, body: Option<Value>) -> Reply {
        send(&self.public, Some(&self.writer), method, path, body).await
    }

    async fn ok(&self, method: Method, path: &str, body: Option<Value>) -> Value {
        let reply = self.call(method, path, body).await;
        assert!(
            reply.status.is_success(),
            "{path}: {} {}",
            reply.status,
            reply.body
        );
        reply.body
    }

    async fn item(&self, type_id: &str, properties: Value) -> Value {
        let body = json!({ "type": type_id, "properties": properties });
        self.ok(Method::POST, "/items", Some(body)).await["item"].clone()
    }

    async fn bookmark(&self, properties: Value) -> String {
        self.item("core.bookmark", properties).await["id"]
            .as_str()
            .unwrap()
            .to_string()
    }

    async fn replace_type(&self, mut definition: Value) {
        let id = definition["id"].as_str().unwrap().to_string();
        let held = self.ok(Method::GET, &format!("/types/{id}"), None).await;
        definition["revision"] = held["revision"].clone();
        self.ok(Method::PUT, &format!("/types/{id}"), Some(definition))
            .await;
    }

    async fn find_as(&self, token: &str, body: Value) -> Reply {
        send(
            &self.public,
            Some(token),
            Method::POST,
            "/items/addresses",
            Some(body),
        )
        .await
    }

    async fn find(&self, body: Value) -> Value {
        let reply = self.find_as(&self.writer, body).await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
        reply.body
    }

    // Each item found for the one address asked, as (id, fields).
    async fn found(&self, address: &str, extra: Value) -> Vec<(String, Vec<String>)> {
        let mut body = json!({ "addresses": [address] });
        if let (Value::Object(body), Value::Object(extra)) = (&mut body, extra) {
            body.extend(extra);
        }
        let answer = self.find(body).await;
        answer["data"][0]["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| {
                let fields = item["fields"].as_array().unwrap();
                (
                    item["id"].as_str().unwrap().to_string(),
                    fields
                        .iter()
                        .map(|field| field.as_str().unwrap().to_string())
                        .collect(),
                )
            })
            .collect()
    }

    async fn ids(&self, address: &str, extra: Value) -> Vec<String> {
        let mut ids: Vec<String> = self
            .found(address, extra)
            .await
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        ids.sort();
        ids
    }

    async fn sql(&self, statements: impl Into<String>) {
        let statements = statements.into();
        self.app
            .db
            .write(Write::own(), move |tx| Ok(tx.execute_batch(&statements)?))
            .await
            .unwrap();
    }

    async fn count(&self, sql: &'static str) -> i64 {
        self.app
            .db
            .write(Write::own(), move |tx| {
                Ok(tx.query_row(sql, [], |row| row.get(0))?)
            })
            .await
            .unwrap()
    }
}

fn sorted(mut ids: Vec<String>) -> Vec<String> {
    ids.sort();
    ids
}

#[tokio::test]
async fn a_page_is_found_however_its_address_is_written_and_each_item_names_its_fields() {
    let instance = Instance::start().await;
    let saved = instance
        .bookmark(json!({
            "url": "https://www.example.com/a/?utm_source=x#top",
            "source_url": "http://example.com/a",
        }))
        .await;
    let mentions = instance.bookmark(json!({ "url": "https://example.com/other", "source_url": "https://example.com/a?fbclid=1" })).await;
    let elsewhere = instance
        .bookmark(json!({ "url": "https://example.com/a?page=2" }))
        .await;

    let answer = instance
        .find(json!({ "addresses": ["http://EXAMPLE.com:80/a"] }))
        .await;
    let entry = &answer["data"][0];
    assert_eq!(entry["address"], "http://EXAMPLE.com:80/a");
    assert_eq!(entry["normalized"], "https://example.com/a");
    assert_eq!(entry["more"], false);
    let mut found = instance.found("https://example.com/a", json!({})).await;
    found.sort();
    let mut expected = vec![
        (
            saved.clone(),
            vec!["source_url".to_string(), "url".to_string()],
        ),
        (mentions.clone(), vec!["source_url".to_string()]),
    ];
    expected.sort();
    assert_eq!(found, expected);
    assert_eq!(
        instance
            .ids("https://example.com/a", json!({ "fields": ["url"] }))
            .await,
        vec![saved.clone()]
    );
    assert_eq!(
        instance
            .ids("https://example.com/a?page=2", json!({}))
            .await,
        vec![elsewhere]
    );
    let item = &answer["data"][0]["items"][0];
    assert_eq!(item["type"], "core.bookmark");
    assert_eq!(item["state"], "active");
    assert!(item.get("title").is_some(), "{item}");
}

#[tokio::test]
async fn untidy_input_finds_the_same_page() {
    let instance = Instance::start().await;
    let id = instance
        .bookmark(json!({ "url": "https://bücher.example/caf%c3%a9/%7euser" }))
        .await;
    for asked in [
        " HTTPS://WWW.B\u{fc}CHER.example/caf%C3%A9/~user/ \n",
        "\thttps://xn--bcher-kva.example/caf\u{e9}/%7Euser#section\r\n",
    ] {
        assert_eq!(
            instance.ids(asked, json!({})).await,
            vec![id.clone()],
            "{asked:?}"
        );
    }
}

#[tokio::test]
async fn an_address_that_is_not_a_url_is_refused_by_its_position() {
    let instance = Instance::start().await;
    let refused = instance
        .find_as(
            &instance.writer.clone(),
            json!({ "addresses": ["https://example.com/", "example.com/page"] }),
        )
        .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    assert_eq!(refused.body["error"]["code"], "validation_error");
    let message = refused.body["error"]["message"].as_str().unwrap();
    assert!(
        message.starts_with("addresses[1] is not an absolute URL."),
        "{message}"
    );
    for body in [
        json!({ "addresses": [] }),
        json!({ "addresses": vec!["https://example.com/"; 101] }),
        json!({ "addresses": ["https://example.com/"], "state": ["gone"] }),
        json!({ "addresses": ["https://example.com/"], "include": ["edges"] }),
        json!({ "addresses": ["https://example.com/"], "fields": [] }),
        json!({ "addresses": ["https://example.com/"], "extra": true }),
    ] {
        let refused = instance
            .find_as(&instance.writer.clone(), body.clone())
            .await;
        assert_eq!(
            refused.status,
            StatusCode::BAD_REQUEST,
            "{body}: {}",
            refused.body
        );
    }
}

#[tokio::test]
async fn a_very_long_address_is_found() {
    let instance = Instance::start().await;
    let path = "p".repeat(20_000);
    let id = instance
        .bookmark(json!({ "url": format!("https://example.com/{path}") }))
        .await;
    let asked = format!("http://www.example.com/{path}/");
    assert_eq!(instance.ids(&asked, json!({})).await, vec![id]);
}

#[tokio::test]
async fn many_items_at_one_address_are_capped_and_fields_narrow_them() {
    let instance = Instance::start().await;
    for _ in 0..25 {
        instance
            .bookmark(json!({ "url": "https://example.com/x", "source_url": "https://example.com/popular" }))
            .await;
    }
    let saved = instance
        .bookmark(json!({ "url": "https://example.com/popular" }))
        .await;
    let answer = instance
        .find(json!({ "addresses": ["https://example.com/popular"] }))
        .await;
    let items = answer["data"][0]["items"].as_array().unwrap();
    assert_eq!(items.len(), 20);
    assert_eq!(answer["data"][0]["more"], true);
    let ids: Vec<&str> = items
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    assert!(ids.windows(2).all(|pair| pair[0] < pair[1]), "{ids:?}");

    let answer = instance
        .find(json!({ "addresses": ["https://example.com/popular"], "fields": ["url"] }))
        .await;
    assert_eq!(answer["data"][0]["items"].as_array().unwrap().len(), 1);
    assert_eq!(answer["data"][0]["items"][0]["id"], saved.as_str());
    assert_eq!(answer["data"][0]["more"], false);
}

#[tokio::test]
async fn the_bin_is_found_only_when_asked_and_a_purge_leaves_nothing() {
    let instance = Instance::start().await;
    let id = instance
        .bookmark(json!({ "url": "https://example.com/binned" }))
        .await;
    let asked = "https://example.com/binned";
    let every = json!({ "state": ["active", "archived", "trashed"] });
    assert_eq!(instance.ids(asked, json!({})).await, vec![id.clone()]);
    instance
        .ok(Method::DELETE, &format!("/items/{id}"), None)
        .await;
    assert!(instance.ids(asked, json!({})).await.is_empty());
    let answer = instance
        .find(json!({ "addresses": [asked], "state": ["trashed"] }))
        .await;
    assert_eq!(answer["data"][0]["items"][0]["state"], "trashed");
    assert_eq!(instance.ids(asked, every.clone()).await, vec![id.clone()]);
    instance
        .ok(
            Method::POST,
            &format!("/items/{id}/restore"),
            Some(json!({})),
        )
        .await;
    assert_eq!(instance.ids(asked, json!({})).await, vec![id.clone()]);
    instance
        .ok(Method::DELETE, &format!("/items/{id}"), None)
        .await;
    instance
        .ok(Method::POST, &format!("/items/{id}/purge"), Some(json!({})))
        .await;
    assert!(instance.ids(asked, every).await.is_empty());
    assert_eq!(
        instance.count("SELECT count(*) FROM item_addresses").await,
        0
    );
}

#[tokio::test]
async fn a_type_change_that_makes_a_field_url_or_stops_it_being_one_follows_at_once() {
    let instance = Instance::start().await;
    let string_field = json!({
        "id": "acme.page",
        "fields": {
            "link": { "type": "string" },
            "links": { "type": "array", "items_type": "url" },
        },
    });
    instance
        .ok(Method::POST, "/types", Some(string_field))
        .await;
    let linked = instance
        .item("acme.page", json!({ "link": "https://example.com/typed" }))
        .await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let listed = instance
        .item(
            "acme.page",
            json!({ "links": ["https://example.com/one", "https://example.com/typed"] }),
        )
        .await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let undeclared = instance
        .item(
            "acme.page",
            json!({ "elsewhere": "https://example.com/typed" }),
        )
        .await;
    assert!(undeclared["id"].is_string());
    let unparsed = instance
        .item("acme.page", json!({ "link": "not a web address" }))
        .await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let asked = "https://example.com/typed";
    assert_eq!(instance.ids(asked, json!({})).await, vec![listed.clone()]);

    let url_field = json!({
        "id": "acme.page",
        "fields": {
            "link": { "type": "url" },
            "links": { "type": "array", "items_type": "url" },
        },
    });
    instance.replace_type(url_field).await;
    assert_eq!(
        instance.ids(asked, json!({})).await,
        sorted(vec![linked.clone(), listed.clone()])
    );
    let kept = instance
        .ok(Method::GET, &format!("/items/{unparsed}"), None)
        .await;
    assert_eq!(kept["item"]["properties"]["link"], "not a web address");
    assert_eq!(
        instance
            .count("SELECT count(*) FROM item_addresses WHERE field = 'link'")
            .await,
        1
    );
    assert_eq!(
        instance.ids(asked, json!({ "fields": ["link"] })).await,
        vec![linked.clone()]
    );

    let none_url = json!({ "id": "acme.page", "fields": { "link": { "type": "string" } } });
    instance.replace_type(none_url).await;
    assert!(instance.ids(asked, json!({})).await.is_empty());
}

#[tokio::test]
async fn answers_are_exact_while_existing_items_are_indexed_and_after() {
    let instance = Instance::start().await;
    let first = instance
        .bookmark(json!({ "url": "https://example.com/kept" }))
        .await;
    let second = instance
        .bookmark(json!({ "source_url": "https://www.example.com/kept/" }))
        .await;
    let other = instance
        .bookmark(json!({ "url": "https://example.com/other" }))
        .await;
    let asked = "https://example.com/kept";
    let expected = sorted(vec![first.clone(), second.clone()]);
    assert_eq!(instance.ids(asked, json!({})).await, expected);

    // As an upgrade leaves a database: no rows, and every type and state queued.
    instance
        .sql(
            "DELETE FROM item_addresses; \
             INSERT OR IGNORE INTO item_addresses_stale (type, state) \
             SELECT DISTINCT type, state FROM items;",
        )
        .await;
    assert_eq!(
        instance
            .count("SELECT count(*) FROM item_addresses_stale")
            .await,
        1
    );
    assert_eq!(instance.ids(asked, json!({})).await, expected);
    assert_eq!(
        instance.ids(asked, json!({ "fields": ["url"] })).await,
        vec![first.clone()]
    );
    assert_eq!(
        instance.ids("https://example.com/other", json!({})).await,
        vec![other]
    );

    instance.app.publish_catalog().await;
    let began = Instant::now();
    while instance
        .count("SELECT count(*) FROM item_addresses_stale")
        .await
        > 0
    {
        assert!(
            began.elapsed() < Duration::from_secs(10),
            "the reindex did not finish"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(
        instance.count("SELECT count(*) FROM item_addresses").await,
        3
    );
    assert_eq!(instance.ids(asked, json!({})).await, expected);
}

#[tokio::test]
async fn the_last_of_many_concurrent_writes_to_one_item_is_what_is_found() {
    let instance = Arc::new(Instance::start().await);
    let id = instance
        .bookmark(json!({ "url": "https://example.com/v0" }))
        .await;
    let mut writes = Vec::new();
    for at in 1..=50 {
        let instance = instance.clone();
        let id = id.clone();
        writes.push(tokio::spawn(async move {
            // Each write reads the version it changes, and reads again when another write landed first.
            loop {
                let held = instance
                    .ok(Method::GET, &format!("/items/{id}"), None)
                    .await;
                let body = json!({
                    "version": held["item"]["version"],
                    "properties": { "url": format!("https://example.com/v{at}") },
                });
                let written = instance
                    .call(Method::PATCH, &format!("/items/{id}"), Some(body))
                    .await;
                if written.status != StatusCode::CONFLICT {
                    return written.status;
                }
            }
        }));
    }
    for write in writes {
        assert_eq!(write.await.unwrap(), StatusCode::OK);
    }
    let item = instance
        .ok(Method::GET, &format!("/items/{id}"), None)
        .await;
    let last = item["item"]["properties"]["url"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(instance.ids(&last, json!({})).await, vec![id.clone()]);
    let mut found = 0;
    for at in 0..=50 {
        found += instance
            .ids(&format!("https://example.com/v{at}"), json!({}))
            .await
            .len();
    }
    assert_eq!(found, 1);
    assert_eq!(
        instance.count("SELECT count(*) FROM item_addresses").await,
        1
    );
}

#[tokio::test]
async fn a_key_finds_only_what_it_may_read_and_type_and_hidden_types_narrow() {
    let instance = Instance::start().await;
    let bookmark = instance
        .bookmark(json!({ "url": "https://example.com/shared" }))
        .await;
    let task = instance
        .item(
            "core.task",
            json!({ "title": "Read it", "url": "https://example.com/shared" }),
        )
        .await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let asked = "https://example.com/shared";
    assert_eq!(
        instance.ids(asked, json!({})).await,
        sorted(vec![bookmark.clone(), task.clone()])
    );
    assert_eq!(
        instance.ids(asked, json!({ "type": ["core.task"] })).await,
        vec![task.clone()]
    );

    let tasks_only = instance
        .key(json!({ "label": "tasks", "source": "tasks", "permissions": [], "type_permissions": { "core.task": "read" } }))
        .await;
    let answer = instance
        .find_as(&tasks_only, json!({ "addresses": [asked] }))
        .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    let ids: Vec<&str> = answer.body["data"][0]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec![task.as_str()]);

    let nothing = instance
        .key(json!({ "label": "nothing", "source": "nothing", "permissions": [], "type_permissions": {} }))
        .await;
    let refused = instance
        .find_as(&nothing, json!({ "addresses": [asked] }))
        .await;
    assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.body);
    assert_eq!(refused.body["error"]["code"], "type_not_permitted");
}

#[tokio::test]
async fn a_type_that_is_mistyped_or_unreadable_is_refused_as_a_listing_refuses_it() {
    let instance = Instance::start().await;
    instance
        .bookmark(json!({ "url": "https://example.com/typed" }))
        .await;
    let tasks_only = instance
        .key(json!({ "label": "tasks", "source": "tasks", "permissions": [], "type_permissions": { "core.task": "read" } }))
        .await;
    for (token, type_id) in [
        (&instance.writer, "core.bookmrk"),
        (&tasks_only, "core.bookmark"),
    ] {
        let listed = send(
            &instance.public,
            Some(token),
            Method::GET,
            &format!("/items?type={type_id}"),
            None,
        )
        .await;
        assert!(listed.status.is_client_error(), "{}", listed.body);
        let found = instance
            .find_as(
                token,
                json!({ "addresses": ["https://example.com/typed"], "type": [type_id] }),
            )
            .await;
        assert_eq!(
            (found.status, &found.body["error"]["code"]),
            (listed.status, &listed.body["error"]["code"]),
            "{type_id}: {}",
            found.body
        );
    }
}

#[tokio::test]
async fn rows_of_a_type_queued_and_not_yet_walked_do_not_answer() {
    let instance = Instance::start().await;
    let page = json!({ "id": "acme.page", "fields": { "link": { "type": "url" } } });
    instance.ok(Method::POST, "/types", Some(page)).await;
    let linked = instance
        .item("acme.page", json!({ "link": "https://example.com/queued" }))
        .await["id"]
        .as_str()
        .unwrap()
        .to_string();
    let asked = "https://example.com/queued";
    assert_eq!(instance.ids(asked, json!({})).await, vec![linked]);

    // The type's field stops being `url` with its rows still in place and the type queued, as a reindex
    // leaves a type between pages. Nothing wakes the reindex, so the queue stays as written.
    instance
        .sql(
            "UPDATE types SET definition = json_set(definition, '$.fields.link.type', 'string') \
               WHERE id = 'acme.page'; \
             UPDATE instance SET value = CAST(CAST(value AS INTEGER) + 1 AS TEXT) \
               WHERE key = 'catalog_generation'; \
             INSERT INTO item_addresses_stale (type, state) VALUES ('acme.page', 'active');",
        )
        .await;
    assert_eq!(
        instance
            .count("SELECT count(*) FROM item_addresses WHERE field = 'link'")
            .await,
        1
    );
    assert!(instance.ids(asked, json!({})).await.is_empty());
}

#[tokio::test]
async fn rows_written_under_older_address_rules_never_answer_after_an_upgrade() {
    use sha2::{Digest as _, Sha256};
    let instance = Instance::start().await;
    let sheet = instance
        .bookmark(json!({ "url": "https://example.com/sheet#gid=0" }))
        .await;
    // Rules that dropped every fragment keyed this item by the page without it.
    let older = hex::encode(Sha256::digest(b"https://example.com/sheet"));
    instance
        .sql(format!(
            "DELETE FROM item_addresses; \
             INSERT INTO item_addresses (digest, field, seq) \
               SELECT X'{older}', 'url', seq FROM items WHERE type = 'core.bookmark'; \
             UPDATE instance SET value = '0' WHERE key = 'address_rules_version';"
        ))
        .await;
    assert_eq!(
        instance.ids("https://example.com/sheet", json!({})).await,
        vec![sheet.clone()],
        "the older row answers until the server starts again"
    );

    let instance = instance.restart("").await;
    assert!(
        instance
            .ids("https://example.com/sheet", json!({}))
            .await
            .is_empty()
    );
    assert_eq!(
        instance
            .ids("https://example.com/sheet#gid=0", json!({}))
            .await,
        vec![sheet]
    );
}

#[tokio::test]
async fn a_shipped_type_whose_field_becomes_url_at_start_is_found_by_it() {
    let instance = Instance::start().await;
    let bookmark = instance
        .bookmark(json!({ "url": "https://example.com/shipped" }))
        .await;
    let asked = "https://example.com/shipped";
    assert_eq!(instance.ids(asked, json!({})).await, vec![bookmark.clone()]);

    // What an older release wrote: `url` held as a string, so no address rows.
    let instance = instance
        .restart(
            "UPDATE types SET definition = json_set(definition, '$.fields.url.type', 'string') \
               WHERE id = 'core.bookmark'; \
             DELETE FROM item_addresses;",
        )
        .await;
    assert_eq!(instance.ids(asked, json!({})).await, vec![bookmark]);
}
