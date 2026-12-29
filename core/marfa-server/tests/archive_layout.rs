use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode, header};
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use marfa_server::app::App;
use marfa_server::app::archive;
use marfa_server::http::{control, public};
use marfa_server::settings::{Environment, Settings};
use serde_json::{Map, Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

const BLOCK: usize = 512;
const MEGABYTE: usize = 1_000_000;

struct Instance {
    data: TempDir,
    app: Arc<App>,
    control: Router,
    public: Router,
    writer: String,
}

struct Reply {
    status: StatusCode,
    body: Value,
    bytes: Vec<u8>,
}

impl Instance {
    async fn start(folder: &Path, more: &[(&str, &str)]) -> Instance {
        Instance::over(TempDir::new().unwrap(), folder, more).await
    }

    async fn over(data: TempDir, folder: &Path, more: &[(&str, &str)]) -> Instance {
        let database = data.path().join("marfa.db");
        let blobs = data.path().join("blobs");
        let socket = data.path().join("s.sock");
        let mut pairs = vec![
            ("MARFA_DATABASE_PATH", database.to_str().unwrap()),
            ("MARFA_BLOB_PATH", blobs.to_str().unwrap()),
            ("MARFA_CONTROL_SOCKET", socket.to_str().unwrap()),
            ("MARFA_BACKUP_PATH", folder.to_str().unwrap()),
            ("MARFA_BACKUP_INTERVAL_SECONDS", "31536000"),
            ("MARFA_TEST_HOOKS", "true"),
            ("MARFA_RATE_LIMIT_ENABLED", "false"),
        ];
        pairs.extend_from_slice(more);
        let settings = Settings::read(Environment::from_pairs(&pairs)).unwrap();
        let app = App::start(settings).await.unwrap();
        let mut instance = Instance {
            control: control(app.clone()),
            public: public(app.clone()),
            app,
            data,
            writer: String::new(),
        };
        let minted = instance
            .local(
                Method::POST,
                "/keys",
                json!({
                    "label": "writer",
                    "source": format!("writer-{}", uuid::Uuid::now_v7()),
                    "permissions": ["blobs.manage", "items.purge", "schema.write"],
                    "metadata_permissions": { "types": "write", "edge_types": "write" },
                    "type_permissions": { "*": "write" },
                    "edge_permissions": { "*": "write" },
                }),
            )
            .await;
        assert_eq!(minted.status, StatusCode::CREATED, "{}", minted.body);
        instance.writer = minted.body["key"].as_str().unwrap().to_string();
        instance
    }

    async fn call(
        &self,
        router: &Router,
        key: Option<&str>,
        method: Method,
        path: &str,
        body: Body,
        kind: &str,
    ) -> Reply {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::CONTENT_TYPE, kind);
        if let Some(key) = key {
            request = request.header(header::AUTHORIZATION, format!("Bearer {key}"));
        }
        let response = router
            .clone()
            .oneshot(request.body(body).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap()
            .to_vec();
        Reply {
            status,
            body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
            bytes,
        }
    }

    async fn local(&self, method: Method, path: &str, body: Value) -> Reply {
        let body = Body::from(body.to_string());
        self.call(&self.control, None, method, path, body, "application/json")
            .await
    }

    async fn keyed(&self, method: Method, path: &str, body: Value) -> Reply {
        let key = Some(self.writer.as_str());
        let body = Body::from(body.to_string());
        self.call(&self.public, key, method, path, body, "application/json")
            .await
    }

    async fn upload(&self, bytes: &[u8]) -> String {
        let key = Some(self.writer.as_str());
        let body = Body::from(bytes.to_vec());
        let stored = self
            .call(
                &self.public,
                key,
                Method::POST,
                "/blobs",
                body,
                "text/plain",
            )
            .await;
        assert_eq!(stored.status, StatusCode::CREATED, "{}", stored.body);
        stored.body["hash"].as_str().unwrap().to_string()
    }

    async fn note(&self, body: &str) -> String {
        let made = self
            .keyed(
                Method::POST,
                "/items",
                json!({ "type": "core.note", "properties": { "body": body } }),
            )
            .await;
        assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
        made.body["item"]["id"].as_str().unwrap().to_string()
    }

    async fn edit(&self, id: &str, version: u64, body: &str) {
        let changed = self
            .keyed(
                Method::PATCH,
                &format!("/items/{id}"),
                json!({ "version": version, "properties": { "body": body } }),
            )
            .await;
        assert_eq!(changed.status, StatusCode::OK, "{}", changed.body);
    }

    async fn versions(&self, id: &str) -> Vec<Value> {
        let mut held = Vec::new();
        let mut path = format!("/items/{id}/versions?limit=200");
        loop {
            let listed = self.keyed(Method::GET, &path, json!({})).await;
            assert_eq!(listed.status, StatusCode::OK, "{}", listed.body);
            held.extend(listed.body["data"].as_array().unwrap().iter().cloned());
            match listed.body["next_cursor"].as_str() {
                Some(cursor) => path = format!("/items/{id}/versions?limit=200&cursor={cursor}"),
                None => return held,
            }
        }
    }

    async fn export(&self) -> Reply {
        let key = Some(self.writer.as_str());
        self.call(
            &self.public,
            key,
            Method::GET,
            "/export?format=archive",
            Body::empty(),
            "application/json",
        )
        .await
    }

    async fn archive(&self) -> Vec<u8> {
        let exported = self.export().await;
        assert_eq!(exported.status, StatusCode::OK, "{}", exported.body);
        exported.bytes
    }

    async fn restore(&self, archive: Vec<u8>) -> Reply {
        self.call(
            &self.control,
            None,
            Method::POST,
            "/restore",
            Body::from(archive),
            "application/x-tar",
        )
        .await
    }

    async fn back_up(&self) -> Reply {
        self.local(Method::POST, "/backups", json!({})).await
    }

    async fn restore_backup(&self, instance: &str, name: &str) -> Reply {
        self.local(
            Method::POST,
            &format!("/backups/{instance}/{name}/restore"),
            json!({}),
        )
        .await
    }
}

fn header(name: &str, size: usize, kind: u8) -> Vec<u8> {
    let mut block = vec![0u8; BLOCK];
    block[..name.len()].copy_from_slice(name.as_bytes());
    block[100..107].copy_from_slice(b"0000644");
    block[124..135].copy_from_slice(format!("{size:011o}").as_bytes());
    block[156] = kind;
    block[257..263].copy_from_slice(b"ustar\0");
    block[263..265].copy_from_slice(b"00");
    block[148..156].copy_from_slice(b"        ");
    let sum: u32 = block.iter().map(|byte| u32::from(*byte)).sum();
    block[148..155].copy_from_slice(format!("{sum:06o}\0").as_bytes());
    block
}

fn entries(tar: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut found = Vec::new();
    let mut at = 0;
    while at + BLOCK <= tar.len() && tar[at..at + BLOCK].iter().any(|byte| *byte != 0) {
        let block = &tar[at..at + BLOCK];
        let name_end = block[..100]
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(100);
        let name = String::from_utf8(block[..name_end].to_vec()).unwrap();
        let octal = String::from_utf8_lossy(&block[124..136]);
        let size =
            usize::from_str_radix(octal.trim_matches(|c: char| c == '\0' || c == ' '), 8).unwrap();
        found.push((name, tar[at + BLOCK..at + BLOCK + size].to_vec()));
        at += BLOCK + size.div_ceil(BLOCK) * BLOCK;
    }
    found
}

fn tar(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    for (name, body) in entries {
        out.extend(header(name, body.len(), b'0'));
        out.extend_from_slice(body);
        out.resize(out.len().div_ceil(BLOCK) * BLOCK, 0);
    }
    out.resize(out.len() + 2 * BLOCK, 0);
    out
}

fn names(entries: &[(String, Vec<u8>)]) -> Vec<String> {
    entries.iter().map(|(name, _)| name.clone()).collect()
}

fn lines(gzipped: &[u8]) -> Vec<Value> {
    let mut text = String::new();
    GzDecoder::new(gzipped).read_to_string(&mut text).unwrap();
    text.lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn gzip(lines: &[Value]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    for line in lines {
        encoder.write_all(line.to_string().as_bytes()).unwrap();
        encoder.write_all(b"\n").unwrap();
    }
    encoder.finish().unwrap()
}

fn manifest_of(entries: &[(String, Vec<u8>)]) -> Map<String, Value> {
    let (name, body) = &entries[0];
    assert_eq!(name, "manifest.json");
    serde_json::from_slice(body).unwrap()
}

fn with_manifest(
    mut entries: Vec<(String, Vec<u8>)>,
    change: impl FnOnce(&mut Map<String, Value>),
) -> Vec<u8> {
    let mut manifest = manifest_of(&entries);
    change(&mut manifest);
    entries[0].1 = serde_json::to_vec(&manifest).unwrap();
    tar(&entries)
}

fn sorted_keys(value: &Value) -> Vec<String> {
    let mut keys: Vec<String> = value.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    keys
}

fn text_of(seed: usize, bytes: usize) -> String {
    let letter = char::from(b'a' + (seed % 26) as u8);
    format!("{seed:04}{}", letter.to_string().repeat(bytes - 4))
}

/// 71 versions of 1 MB, more history than one line may hold, back up and restore whole.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_item_whose_history_is_larger_than_a_line_backs_up_and_restores_whole() {
    let folder = TempDir::new().unwrap();
    let origin = Instance::start(folder.path(), &[]).await;
    let id = origin.note(&text_of(0, MEGABYTE)).await;
    for edit in 1..71u64 {
        origin
            .edit(&id, edit, &text_of(edit as usize, MEGABYTE))
            .await;
    }
    let history = origin.versions(&id).await;
    assert_eq!(history.len(), 70);

    let backed_up = origin.back_up().await;
    assert_eq!(backed_up.status, StatusCode::OK, "{}", backed_up.body);
    let name = backed_up.body["backup"]["name"]
        .as_str()
        .unwrap()
        .to_string();
    let fresh = Instance::start(folder.path(), &[]).await;
    let restored = fresh.restore_backup(&origin.app.instance_id, &name).await;
    assert_eq!(restored.status, StatusCode::OK, "{}", restored.body);
    assert_eq!(restored.body["imported"], 1, "{}", restored.body);
    let read = fresh
        .keyed(Method::GET, &format!("/items/{id}"), json!({}))
        .await;
    assert_eq!(read.body["item"]["version"], 71, "{}", read.body);
    assert_eq!(
        read.body["item"]["properties"]["body"],
        text_of(70, MEGABYTE)
    );
    assert_eq!(fresh.versions(&id).await, history);

    let again = Instance::start(folder.path(), &[]).await;
    let restored = again.restore(origin.archive().await).await;
    assert_eq!(restored.status, StatusCode::OK, "{}", restored.body);
    assert_eq!(again.versions(&id).await, history);
}

/// An item and its one earlier version, each as large as a write takes, back up and restore.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_item_whose_versions_are_each_as_large_as_a_write_takes_backs_up_and_restores() {
    let folder = TempDir::new().unwrap();
    let cap = archive::LINE_CAP / 2;
    let (cap_text, request_text) = (cap.to_string(), (2 * cap).to_string());
    let settings = [
        ("MARFA_MAX_BULK_REQUEST_BYTES", cap_text.as_str()),
        ("MARFA_MAX_REQUEST_BYTES", request_text.as_str()),
    ];
    let origin = Instance::start(folder.path(), &settings).await;
    let wrapping = json!({ "body": "large", "extra": "" }).to_string().len();
    let at_cap = |seed| json!({ "body": "large", "extra": text_of(seed, cap - wrapping) });
    assert_eq!(at_cap(1).to_string().len(), cap);
    let made = origin
        .keyed(
            Method::POST,
            "/items",
            json!({ "type": "core.note", "properties": at_cap(1) }),
        )
        .await;
    assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
    let id = made.body["item"]["id"].as_str().unwrap().to_string();
    let changed = origin
        .keyed(
            Method::PATCH,
            &format!("/items/{id}"),
            json!({ "version": 1, "properties": at_cap(2) }),
        )
        .await;
    assert_eq!(changed.status, StatusCode::OK, "{}", changed.body);

    let backed_up = origin.back_up().await;
    assert_eq!(backed_up.status, StatusCode::OK, "{}", backed_up.body);
    let name = backed_up.body["backup"]["name"]
        .as_str()
        .unwrap()
        .to_string();
    let fresh = Instance::start(folder.path(), &settings).await;
    let restored = fresh.restore_backup(&origin.app.instance_id, &name).await;
    assert_eq!(restored.status, StatusCode::OK, "{}", restored.body);
    let history = fresh.versions(&id).await;
    assert_eq!(history.len(), 1);
    assert_eq!(history[0]["properties"], at_cap(1));
}

#[tokio::test]
async fn the_bulk_limit_may_not_be_set_above_what_one_line_holds() {
    let folder = TempDir::new().unwrap();
    let instance = Instance::start(folder.path(), &[]).await;
    let half = archive::LINE_CAP / 2;
    let set = |value: usize| json!({ "max_bulk_request_bytes": value });
    let refused = instance
        .local(Method::PATCH, "/config", set(half + 1))
        .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    let taken = instance.local(Method::PATCH, "/config", set(half)).await;
    assert_eq!(taken.status, StatusCode::OK, "{}", taken.body);
}

/// The layout of archive version 6. A change to any of it raises `VERSION`, and this pin with it.
#[tokio::test]
async fn the_layout_is_pinned_to_its_version() {
    assert_eq!(archive::VERSION, 6);
    let folder = TempDir::new().unwrap();
    let origin = Instance::start(folder.path(), &[]).await;
    let hash = origin.upload(b"a file the archive carries").await;
    let file = origin
        .keyed(
            Method::POST,
            "/items",
            json!({ "type": "core.file", "properties": { "blob_ref": hash, "mime_type": "text/plain" } }),
        )
        .await;
    assert_eq!(file.status, StatusCode::CREATED, "{}", file.body);
    let note = origin.note("first").await;
    origin.edit(&note, 1, "second").await;
    let conversation = origin
        .keyed(
            Method::POST,
            "/items",
            json!({ "type": "core.conversation", "properties": {} }),
        )
        .await;
    let conversation = conversation.body["item"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let row = json!({ "operations": [{ "op": "put", "id": uuid::Uuid::now_v7().to_string(),
        "values": { "author": "ada", "sent_at": "2026-01-01T10:00:00Z" } }] });
    let rows = origin
        .keyed(
            Method::POST,
            &format!("/items/{conversation}/tables/messages/rows"),
            row,
        )
        .await;
    assert_eq!(rows.status, StatusCode::OK, "{}", rows.body);
    let edge = origin
        .keyed(
            Method::POST,
            "/edges",
            json!({ "from_id": note, "to_id": conversation, "edge_type": "references" }),
        )
        .await;
    assert_eq!(edge.status, StatusCode::CREATED, "{}", edge.body);
    let registered = origin
        .local(
            Method::POST,
            "/types",
            json!({ "id": "user.pinned", "fields": { "title": { "type": "string" } } }),
        )
        .await;
    assert_eq!(
        registered.status,
        StatusCode::CREATED,
        "{}",
        registered.body
    );

    let held = entries(&origin.archive().await);
    assert_eq!(
        names(&held),
        [
            "manifest.json".to_string(),
            "files.ndjson.gz".to_string(),
            "instance.ndjson.gz".to_string(),
            "items.ndjson.gz".to_string(),
            "versions.ndjson.gz".to_string(),
            "edges.ndjson.gz".to_string(),
            "rows.ndjson.gz".to_string(),
            format!("blobs/{}", hash.strip_prefix("sha256:").unwrap()),
        ]
    );
    assert_eq!(
        sorted_keys(&Value::Object(manifest_of(&held))),
        [
            "app_vendor_count",
            "blob_count",
            "connector_agreement_count",
            "connector_mapping_count",
            "connector_purged_link_count",
            "connector_setting_count",
            "connector_state_count",
            "created_at",
            "edge_count",
            "edge_type_count",
            "enforcement_count",
            "file_count",
            "format",
            "instance_id",
            "item_count",
            "plugin_count",
            "row_count",
            "setting_count",
            "source_count",
            "type_count",
            "type_icon_count",
            "version",
            "version_count",
            "written_by",
        ]
    );
    assert_eq!(manifest_of(&held)["format"], "marfa-archive");
    let line = |name: &str| {
        let (_, body) = held.iter().find(|(held, _)| held == name).unwrap();
        lines(body)
    };
    assert_eq!(
        sorted_keys(&line("files.ndjson.gz")[0]),
        ["hash", "mime_type", "size_bytes", "state"]
    );
    assert_eq!(line("files.ndjson.gz")[0]["state"], "carried");
    let instance = line("instance.ndjson.gz");
    assert!(
        instance
            .iter()
            .any(|held| held["type"]["id"] == "user.pinned")
    );
    let kinds = [
        "app_vendor",
        "connector_agreement",
        "connector_setting",
        "connector_state",
        "edge_type",
        "enforcement",
        "plugin",
        "setting",
        "source",
        "type",
        "type_icon",
    ];
    for held in &instance {
        let mut keys = sorted_keys(held);
        keys.retain(|key| key != "provenance");
        assert!(
            keys.len() == 1 && kinds.contains(&keys[0].as_str()),
            "{held}"
        );
    }
    assert_eq!(
        sorted_keys(&line("items.ndjson.gz")[0]),
        [
            "item",
            "lending_blobs",
            "lending_extensions",
            "metadata",
            "restored_at",
            "state_writer",
            "trashed_by",
            "writer"
        ]
    );
    let version = &line("versions.ndjson.gz")[0];
    assert_eq!(
        sorted_keys(version),
        [
            "created_at",
            "id",
            "item_id",
            "occurred_at",
            "properties",
            "source_id",
            "tier",
            "type",
            "version",
            "writer"
        ]
    );
    assert_eq!(version["item_id"], note.as_str());
    assert_eq!(
        sorted_keys(&line("edges.ndjson.gz")[0]),
        ["edge", "lending_blobs"]
    );
    assert_eq!(
        sorted_keys(&line("rows.ndjson.gz")[0]),
        ["id", "item_id", "table", "updated_at", "values", "version"]
    );
}

#[tokio::test]
async fn an_entry_a_tar_tool_adds_is_skipped_and_named_in_the_answer() {
    let folder = TempDir::new().unwrap();
    let origin = Instance::start(folder.path(), &[]).await;
    let note = origin.note("kept past the strays").await;
    let mut held = entries(&origin.archive().await);
    let strays = ["._manifest.json", "PaxHeaders.4242/items.ndjson.gz"];
    held.insert(0, (strays[0].to_string(), b"\x00\x05\x16\x07".to_vec()));
    let items = names(&held)
        .iter()
        .position(|name| name == "items.ndjson.gz")
        .unwrap();
    held.insert(items, (strays[1].to_string(), b"path=items\n".to_vec()));
    let mut archive = tar(&held);
    // A pax extended header is no entry at all, so the answer does not name it.
    let mut pax = header("PaxHeaders.4242/manifest.json", 11, b'x');
    pax.extend_from_slice(b"path=x\n\0\0\0\0");
    pax.resize(2 * BLOCK, 0);
    archive.splice(0..0, pax);

    let fresh = Instance::start(folder.path(), &[]).await;
    let restored = fresh.restore(archive).await;
    assert_eq!(restored.status, StatusCode::OK, "{}", restored.body);
    assert_eq!(restored.body["entries_skipped"], json!(strays));
    let read = fresh
        .keyed(Method::GET, &format!("/items/{note}"), json!({}))
        .await;
    assert_eq!(read.status, StatusCode::OK, "{}", read.body);

    let plain = Instance::start(folder.path(), &[]).await;
    let restored = plain.restore(origin.archive().await).await;
    assert_eq!(restored.status, StatusCode::OK, "{}", restored.body);
    assert_eq!(restored.body["entries_skipped"], json!([]));
}

#[tokio::test]
async fn a_manifest_with_no_format_is_refused_naming_the_build_that_wrote_it() {
    let folder = TempDir::new().unwrap();
    let origin = Instance::start(folder.path(), &[]).await;
    origin.note("written with no format").await;
    let archive = with_manifest(entries(&origin.archive().await), |manifest| {
        manifest.remove("format");
        manifest.insert("written_by".into(), "marfa-server 0.0.70".into());
    });
    let fresh = Instance::start(folder.path(), &[]).await;
    let refused = fresh.restore(archive).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    assert_eq!(
        refused.body["error"]["message"],
        "This archive was written by marfa-server 0.0.70, and its manifest.json names no format, \
         which only releases before 0.0.72 left out, so this build cannot read it."
    );
    assert_eq!(
        refused.body["error"]["details"]["written_by"],
        "marfa-server 0.0.70"
    );
    let listed = fresh.keyed(Method::GET, "/items", json!({})).await;
    assert_eq!(listed.body["data"], json!([]), "{}", listed.body);
}

#[tokio::test]
async fn a_manifest_at_a_later_version_is_refused_naming_the_build_that_wrote_it() {
    let folder = TempDir::new().unwrap();
    let origin = Instance::start(folder.path(), &[]).await;
    origin.note("written by a later build").await;
    let archive = with_manifest(entries(&origin.archive().await), |manifest| {
        manifest.insert("version".into(), 7.into());
        manifest.insert("written_by".into(), "marfa-server 9.0.0".into());
    });
    let fresh = Instance::start(folder.path(), &[]).await;
    let refused = fresh.restore(archive).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    let message = refused.body["error"]["message"].as_str().unwrap();
    assert!(message.contains("version 7"), "{message}");
    assert!(message.contains("marfa-server 9.0.0"), "{message}");
    assert!(message.contains("up to version 6"), "{message}");
    let details = &refused.body["error"]["details"];
    assert_eq!(details["version"], 7, "{details}");
    assert_eq!(details["written_by"], "marfa-server 9.0.0", "{details}");
}

#[tokio::test]
async fn an_export_or_backup_with_a_line_past_the_readers_limit_is_refused_naming_the_item() {
    let folder = TempDir::new().unwrap();
    let origin = Instance::start(folder.path(), &[]).await;
    let small = origin.note("short").await;
    let large = origin.note(&"x".repeat(4096)).await;
    // The witness: at the full limit both lines go.
    assert_eq!(origin.export().await.status, StatusCode::OK);
    origin
        .app
        .faults
        .set("limit:archive-line", Some("2048"))
        .unwrap();

    let refused = origin.export().await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
    let error = &refused.body["error"];
    assert_eq!(error["code"], "export_entry_unrestorable", "{error}");
    assert_eq!(error["details"]["entry"]["kind"], "item", "{error}");
    assert_eq!(error["details"]["entry"]["id"], large.as_str(), "{error}");
    assert!(
        error["message"].as_str().unwrap().contains("2048"),
        "{error}"
    );
    assert_ne!(error["details"]["entry"]["id"], small.as_str());

    let refused = origin.back_up().await;
    assert!(!refused.status.is_success(), "{}", refused.body);
    assert!(
        refused.body.to_string().contains(large.as_str()),
        "{}",
        refused.body
    );
}

#[tokio::test]
async fn a_version_past_the_readers_limit_refuses_the_export_naming_its_item() {
    let folder = TempDir::new().unwrap();
    let origin = Instance::start(folder.path(), &[]).await;
    let id = origin.note(&"y".repeat(4096)).await;
    origin.edit(&id, 1, "short now").await;
    origin
        .app
        .faults
        .set("limit:archive-line", Some("2048"))
        .unwrap();
    let refused = origin.export().await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
    let entry = &refused.body["error"]["details"]["entry"];
    assert_eq!(entry["id"], id.as_str(), "{entry}");
    assert_eq!(entry["field"], "versions.1", "{entry}");
}

#[tokio::test]
async fn a_version_whose_item_the_archive_does_not_hold_is_refused() {
    let folder = TempDir::new().unwrap();
    let origin = Instance::start(folder.path(), &[]).await;
    let id = origin.note("first").await;
    origin.edit(&id, 1, "second").await;
    let mut held = entries(&origin.archive().await);
    let at = names(&held)
        .iter()
        .position(|name| name == "versions.ndjson.gz")
        .unwrap();
    let mut versions = lines(&held[at].1);
    let other = uuid::Uuid::now_v7().to_string();
    versions[0]["item_id"] = Value::from(other.clone());
    held[at].1 = gzip(&versions);
    let fresh = Instance::start(folder.path(), &[]).await;
    let refused = fresh.restore(tar(&held)).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    assert_eq!(refused.body["error"]["details"]["item_id"], other.as_str());
    assert_eq!(
        refused.body["error"]["details"]["entry"],
        "versions.ndjson.gz"
    );
}

fn at(held: &[(String, Vec<u8>)], name: &str) -> usize {
    names(held).iter().position(|held| held == name).unwrap()
}

#[tokio::test]
async fn an_item_on_two_lines_is_refused_naming_it() {
    let folder = TempDir::new().unwrap();
    let origin = Instance::start(folder.path(), &[]).await;
    let id = origin.note("first").await;
    origin.edit(&id, 1, "second").await;
    let held = entries(&origin.archive().await);

    // The witness: the archive as written restores.
    let plain = Instance::start(folder.path(), &[]).await;
    let restored = plain.restore(tar(&held)).await;
    assert_eq!(restored.status, StatusCode::OK, "{}", restored.body);

    let mut held = held;
    let items = at(&held, "items.ndjson.gz");
    let mut lines_held = lines(&held[items].1);
    let mut later = lines_held[0].clone();
    later["item"]["version"] = Value::from(10);
    lines_held.push(later);
    held[items].1 = gzip(&lines_held);
    let archive = with_manifest(held, |manifest| {
        manifest.insert("item_count".into(), 2.into());
    });
    let fresh = Instance::start(folder.path(), &[]).await;
    let refused = fresh.restore(archive).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    let details = &refused.body["error"]["details"];
    assert_eq!(details["item_id"], id.as_str(), "{details}");
    assert_eq!(details["entry"], "items.ndjson.gz", "{details}");
    assert_eq!(details["line"], 2, "{details}");
    let read = fresh
        .keyed(Method::GET, &format!("/items/{id}"), json!({}))
        .await;
    assert_eq!(read.status, StatusCode::NOT_FOUND, "{}", read.body);
}

#[tokio::test]
async fn a_blob_before_the_file_list_is_refused_as_out_of_order() {
    let folder = TempDir::new().unwrap();
    let origin = Instance::start(folder.path(), &[]).await;
    let hash = origin.upload(b"a file the archive carries").await;
    let file = origin
        .keyed(
            Method::POST,
            "/items",
            json!({ "type": "core.file", "properties": { "blob_ref": hash, "mime_type": "text/plain" } }),
        )
        .await;
    assert_eq!(file.status, StatusCode::CREATED, "{}", file.body);
    let held = entries(&origin.archive().await);
    let blob = format!("blobs/{}", hash.strip_prefix("sha256:").unwrap());

    // The witness: in its place, the blob restores.
    let plain = Instance::start(folder.path(), &[]).await;
    let restored = plain.restore(tar(&held)).await;
    assert_eq!(restored.status, StatusCode::OK, "{}", restored.body);
    assert_eq!(restored.body["blobs_imported"], 1, "{}", restored.body);

    for before in ["files.ndjson.gz", "rows.ndjson.gz"] {
        let mut moved = held.clone();
        let entry = moved.remove(at(&moved, &blob));
        moved.insert(at(&moved, before), entry);
        let fresh = Instance::start(folder.path(), &[]).await;
        let refused = fresh.restore(tar(&moved)).await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
        let error = &refused.body["error"];
        assert_eq!(error["details"]["entry"], blob.as_str(), "{error}");
        assert!(
            error["message"].as_str().unwrap().contains("out of order"),
            "{error}"
        );
    }
}

#[tokio::test]
async fn a_line_kind_or_field_a_restore_does_not_know_is_skipped_and_the_kind_named() {
    let folder = TempDir::new().unwrap();
    let origin = Instance::start(folder.path(), &[]).await;
    let id = origin.note("kept past a later kind").await;
    let held = entries(&origin.archive().await);

    let plain = Instance::start(folder.path(), &[]).await;
    let restored = plain.restore(tar(&held)).await;
    assert_eq!(restored.status, StatusCode::OK, "{}", restored.body);
    assert_eq!(restored.body["line_kinds_skipped"], json!([]));

    let mut held = held;
    let instance = at(&held, "instance.ndjson.gz");
    let mut kinds = lines(&held[instance].1);
    kinds.push(json!({ "later_kind": { "name": "a" } }));
    kinds.push(json!({ "later_kind": { "name": "b" }, "provenance": {} }));
    kinds.push(json!({ "another_kind": {} }));
    held[instance].1 = gzip(&kinds);
    let items = at(&held, "items.ndjson.gz");
    let mut item_lines = lines(&held[items].1);
    item_lines[0]["later_field"] = json!({ "held": true });
    item_lines[0]["item"]["later_field"] = Value::from(1);
    held[items].1 = gzip(&item_lines);
    let archive = with_manifest(held, |manifest| {
        manifest.insert("later_kind_count".into(), 2.into());
    });

    let fresh = Instance::start(folder.path(), &[]).await;
    let restored = fresh.restore(archive).await;
    assert_eq!(restored.status, StatusCode::OK, "{}", restored.body);
    assert_eq!(
        restored.body["line_kinds_skipped"],
        json!(["later_kind", "another_kind"])
    );
    assert_eq!(restored.body["imported"], 1, "{}", restored.body);
    let read = fresh
        .keyed(Method::GET, &format!("/items/{id}"), json!({}))
        .await;
    assert_eq!(read.status, StatusCode::OK, "{}", read.body);
    assert!(
        read.body["item"].get("later_field").is_none(),
        "{}",
        read.body
    );
}

impl Instance {
    async fn local_archive(&self) -> Vec<u8> {
        let exported = self.manager_export().await;
        assert_eq!(exported.status, StatusCode::OK, "{}", exported.body);
        exported.bytes
    }

    async fn manager_export(&self) -> Reply {
        let minted = self
            .local(
                Method::POST,
                "/keys",
                json!({
                    "label": "manager",
                    "source": format!("manager-{}", uuid::Uuid::now_v7()),
                    "permissions": ["config.manage"],
                    "type_permissions": { "*": "read" },
                }),
            )
            .await;
        assert_eq!(minted.status, StatusCode::CREATED, "{}", minted.body);
        self.call(
            &self.public,
            minted.body["key"].as_str(),
            Method::GET,
            "/export?format=archive",
            Body::empty(),
            "application/json",
        )
        .await
    }

    async fn levers(&self) -> Value {
        let config = self.local(Method::GET, "/config", json!({})).await;
        assert_eq!(config.status, StatusCode::OK, "{}", config.body);
        config.body["enforcement"].clone()
    }

    async fn set_levers(&self, levers: Value) {
        let set = self
            .local(Method::PATCH, "/config", json!({ "enforcement": levers }))
            .await;
        assert_eq!(set.status, StatusCode::OK, "{}", set.body);
    }
}

#[tokio::test]
async fn a_restore_stores_each_enforcement_setting_the_instance_lacks_and_keeps_each_it_has() {
    let folder = TempDir::new().unwrap();
    let origin = Instance::start(folder.path(), &[]).await;
    let allowlist = json!({ "types": ["core.note"], "sources": ["origin"] });
    let filter = json!({ "types": ["core.note"], "sources": ["origin", "other"] });
    origin
        .set_levers(json!({
            "strict_mode": { "types": ["core.task"] },
            "source_allowlist": allowlist,
            "source_filter": filter,
        }))
        .await;
    let archive = origin.local_archive().await;

    let empty = Instance::start(folder.path(), &[]).await;
    empty.set_levers(json!({})).await;
    let restored = empty.restore(archive.clone()).await;
    assert_eq!(restored.status, StatusCode::OK, "{}", restored.body);
    assert_eq!(
        restored.body["enforcement_added"],
        json!(["strict_mode", "source_allowlist", "source_filter"])
    );
    assert_eq!(restored.body["enforcement_skipped"], json!([]));
    assert_eq!(empty.levers().await, origin.levers().await);
    let again = empty.restore(archive.clone()).await;
    assert_eq!(again.status, StatusCode::OK, "{}", again.body);
    assert_eq!(again.body["enforcement_added"], json!([]));
    assert_eq!(
        again.body["enforcement_skipped"],
        json!(["strict_mode", "source_allowlist", "source_filter"])
    );

    let partial = Instance::start(folder.path(), &[]).await;
    let own = json!({ "types": ["core.note"] });
    partial.set_levers(json!({ "strict_mode": own })).await;
    let restored = partial.restore(archive).await;
    assert_eq!(restored.status, StatusCode::OK, "{}", restored.body);
    assert_eq!(
        restored.body["enforcement_added"],
        json!(["source_allowlist", "source_filter"])
    );
    assert_eq!(restored.body["enforcement_skipped"], json!(["strict_mode"]));
    assert_eq!(
        partial.levers().await,
        json!({ "strict_mode": own, "source_allowlist": allowlist, "source_filter": filter })
    );
}

#[tokio::test]
async fn unreadable_enforcement_settings_refuse_an_export_and_a_backup_names_them() {
    let folder = TempDir::new().unwrap();
    let origin = Instance::start(folder.path(), &[]).await;
    origin
        .set_levers(json!({ "strict_mode": { "types": ["core.task"] } }))
        .await;
    let task = origin
        .keyed(
            Method::POST,
            "/items",
            json!({ "type": "core.task", "properties": { "title": "kept" } }),
        )
        .await;
    assert_eq!(task.status, StatusCode::CREATED, "{}", task.body);
    // The witness: a row that reads travels, and an export holds the item.
    let readable = manifest_of(&entries(&origin.local_archive().await));
    assert_eq!(readable["enforcement_count"], 1);
    assert!(readable.get("unreadable").is_none(), "{readable:?}");
    let held = readable["item_count"].clone();
    assert!(held.as_u64().unwrap() >= 1, "{readable:?}");
    assert_eq!(origin.export().await.status, StatusCode::OK);

    origin
        .app
        .db
        .write(marfa_server::db::Write::own(), |tx| {
            tx.execute(
                "UPDATE settings SET value = '{ not levers' WHERE key = 'enforcement'",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    for refused in [origin.export().await, origin.manager_export().await] {
        assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
        assert_eq!(refused.body["error"]["code"], "enforcement_unreadable");
        assert!(refused.bytes.len() < 1024, "{}", refused.body);
    }

    let backed_up = origin.back_up().await;
    assert_eq!(backed_up.status, StatusCode::OK, "{}", backed_up.body);
    let name = backed_up.body["backup"]["name"].as_str().unwrap();
    let backup: Value = serde_json::from_slice(
        &std::fs::read(
            folder
                .path()
                .join("backups")
                .join(&origin.app.instance_id)
                .join(name),
        )
        .unwrap(),
    )
    .unwrap();
    let manifest = &backup["archive"];
    assert_eq!(manifest["item_count"], held, "{manifest:?}");
    assert_eq!(manifest["enforcement_count"], 0);
    assert_eq!(manifest["unreadable"], json!(["enforcement"]));

    let fresh = Instance::start(folder.path(), &[]).await;
    let restored = fresh.restore_backup(&origin.app.instance_id, name).await;
    assert_eq!(restored.status, StatusCode::OK, "{}", restored.body);
    assert_eq!(restored.body["imported"], held, "{}", restored.body);
    let named = restored.body["not_restored"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["kind"] == "enforcement")
        .cloned()
        .expect("the unreadable settings named");
    assert!(
        named["message"].as_str().unwrap().contains("strict mode"),
        "{named}"
    );
    assert_eq!(restored.body["enforcement_added"], json!([]));
    assert_eq!(fresh.levers().await, Value::Null);
}

#[tokio::test]
async fn a_restore_from_another_instance_names_its_backup_folders_and_calls_none_safe() {
    let folder = TempDir::new().unwrap();
    let origin = Instance::start(folder.path(), &[]).await;
    let archive = origin.local_archive().await;
    let id = manifest_of(&entries(&archive))["instance_id"]
        .as_str()
        .unwrap()
        .to_string();

    let fresh = Instance::start(folder.path(), &[]).await;
    let restored = fresh.restore(archive).await;
    assert_eq!(restored.status, StatusCode::OK, "{}", restored.body);
    let previous = &restored.body["previous_instance"];
    assert_eq!(previous["instance_id"], id.as_str());
    assert_eq!(previous["destination"], "folder");
    assert_eq!(
        previous["kept_by_previous_instance"],
        json!([
            format!("backups/{id}"),
            format!("backup-parts/{id}"),
            format!("files/{id}")
        ])
    );
    assert!(previous.get("safe_to_delete").is_none(), "{previous}");
    let message = previous["message"].as_str().unwrap();
    assert!(message.contains("no longer runs"), "{message}");
    assert!(message.contains(&format!("backups/{id}")), "{message}");
}

impl Instance {
    async fn edge(&self, source: &str, target: &str) {
        let made = self
            .keyed(
                Method::POST,
                "/edges",
                json!({ "from_id": source, "to_id": target, "edge_type": "parent-of" }),
            )
            .await;
        assert_eq!(made.status, StatusCode::CREATED, "{}", made.body);
    }

    async fn archive_all(&self) -> Vec<u8> {
        let key = Some(self.writer.as_str());
        let exported = self
            .call(
                &self.public,
                key,
                Method::GET,
                "/export?format=archive&state=any",
                Body::empty(),
                "application/json",
            )
            .await;
        assert_eq!(exported.status, StatusCode::OK, "{}", exported.body);
        exported.bytes
    }

    async fn trash(&self, id: &str) {
        let trashed = self
            .keyed(Method::DELETE, &format!("/items/{id}"), json!({}))
            .await;
        assert_eq!(trashed.status, StatusCode::OK, "{}", trashed.body);
    }

    async fn bring_back(&self, id: &str) {
        let back = self
            .keyed(Method::POST, &format!("/items/{id}/restore"), json!({}))
            .await;
        assert_eq!(back.status, StatusCode::OK, "{}", back.body);
    }

    async fn item(&self, id: &str) -> Value {
        let read = self
            .keyed(Method::GET, &format!("/items/{id}?state=any"), json!({}))
            .await;
        assert_eq!(read.status, StatusCode::OK, "{}", read.body);
        read.body["item"].clone()
    }
}

struct Bin {
    parent: String,
    child: String,
    grandchild: String,
    alone: String,
}

impl Instance {
    async fn bin(&self) -> Bin {
        let parent = self.note("parent").await;
        let child = self.note("child").await;
        let grandchild = self.note("grandchild").await;
        let alone = self.note("alone").await;
        self.edge(&parent, &child).await;
        self.edge(&child, &grandchild).await;
        self.trash(&alone).await;
        self.trash(&parent).await;
        Bin {
            parent,
            child,
            grandchild,
            alone,
        }
    }
}

#[tokio::test]
async fn a_restore_keeps_what_a_cascade_trashed_so_the_parent_brings_its_children_back() {
    let folder = TempDir::new().unwrap();
    let origin = Instance::start(folder.path(), &[]).await;
    let bin = origin.bin().await;
    let child = origin.item(&bin.child).await;
    assert_eq!(child["trashed_with"], bin.parent.as_str(), "{child}");

    let fresh = Instance::start(folder.path(), &[]).await;
    let restored = fresh.restore(origin.archive_all().await).await;
    assert_eq!(restored.status, StatusCode::OK, "{}", restored.body);
    assert_eq!(restored.body["imported"], 4, "{}", restored.body);

    for (id, state) in [(&bin.child, "trashed"), (&bin.grandchild, "trashed")] {
        let held = fresh.item(id).await;
        assert_eq!(held["state"], state, "{held}");
        assert_eq!(held["trashed_by_cascade"], true, "{held}");
        assert_eq!(held["trashed_with"], bin.parent.as_str(), "{held}");
    }
    let alone = fresh.item(&bin.alone).await;
    assert!(alone.get("trashed_with").is_none(), "{alone}");
    assert!(alone.get("trashed_by_cascade").is_none(), "{alone}");

    fresh.bring_back(&bin.parent).await;
    for id in [&bin.parent, &bin.child, &bin.grandchild] {
        assert_eq!(fresh.item(id).await["state"], "active", "{id}");
    }
    let alone = fresh.item(&bin.alone).await;
    assert_eq!(alone["state"], "trashed", "{alone}");
    let back = fresh.item(&bin.child).await;
    assert!(back.get("trashed_with").is_none(), "{back}");
    assert!(back.get("trashed_by_cascade").is_none(), "{back}");
}

#[tokio::test]
async fn a_restore_skips_a_live_item_and_leaves_it_unmarked() {
    let folder = TempDir::new().unwrap();
    let origin = Instance::start(folder.path(), &[]).await;
    let parent = origin.note("parent").await;
    let child = origin.note("child").await;
    origin.edge(&parent, &child).await;
    let whole = origin.archive_all().await;
    origin.trash(&parent).await;
    let binned = origin.archive_all().await;

    let fresh = Instance::start(folder.path(), &[]).await;
    assert_eq!(fresh.restore(whole).await.status, StatusCode::OK);
    let skipped = fresh.restore(binned).await;
    assert_eq!(skipped.status, StatusCode::OK, "{}", skipped.body);
    assert_eq!(skipped.body["imported"], 0, "{}", skipped.body);
    assert_eq!(skipped.body["duplicates"], 2, "{}", skipped.body);
    for id in [&parent, &child] {
        let held = fresh.item(id).await;
        assert_eq!(held["state"], "active", "{held}");
        assert!(held.get("trashed_with").is_none(), "{held}");
    }
}

async fn marked_archive(origin: &Instance, change: impl Fn(&mut Value)) -> Vec<u8> {
    let mut held = entries(&origin.archive_all().await);
    let items = at(&held, "items.ndjson.gz");
    let mut lines_held = lines(&held[items].1);
    for line in &mut lines_held {
        change(line);
    }
    held[items].1 = gzip(&lines_held);
    tar(&held)
}

#[tokio::test]
async fn an_archive_whose_cascade_marks_do_not_read_is_refused() {
    let folder = TempDir::new().unwrap();
    let origin = Instance::start(folder.path(), &[]).await;
    let bin = origin.bin().await;
    let child = bin.child.as_str();
    let marked = |line: &Value| line["item"]["id"] == child;

    // The witness: the archive as written restores.
    let plain = Instance::start(folder.path(), &[]).await;
    assert_eq!(
        plain.restore(origin.archive_all().await).await.status,
        StatusCode::OK
    );

    let cases: [(&str, Value, &str); 4] = [
        ("trashed_with", json!("not an id"), "trashed_with"),
        ("trashed_with", json!(7), "trashed_with"),
        ("trashed_by_cascade", json!("yes"), "trashed_by_cascade"),
        ("trashed_by_cascade", json!(false), "trashed_by_cascade"),
    ];
    for (key, value, field) in cases {
        let archive = marked_archive(&origin, |line| {
            if marked(line) {
                line["item"][key] = value.clone();
            }
        })
        .await;
        let fresh = Instance::start(folder.path(), &[]).await;
        let refused = fresh.restore(archive).await;
        assert_eq!(
            refused.status,
            StatusCode::BAD_REQUEST,
            "{key} {value}: {}",
            refused.body
        );
        let details = &refused.body["error"]["details"];
        assert_eq!(details["field"], field, "{key} {value}: {details}");
        assert_eq!(details["item_id"], child, "{key} {value}: {details}");
        let read = fresh
            .keyed(Method::GET, &format!("/items/{child}"), json!({}))
            .await;
        assert_eq!(read.status, StatusCode::NOT_FOUND, "{key} {value}");
    }

    // A mark on an item outside the bin, or one that names itself, cannot be real.
    let archive = marked_archive(&origin, |line| {
        if line["item"]["id"] == bin.parent.as_str() {
            line["item"]["trashed_by_cascade"] = json!(true);
            line["item"]["trashed_with"] = json!(bin.child);
            line["item"]["state"] = json!("active");
            line["item"]["trashed_at"] = Value::Null;
        }
    })
    .await;
    let fresh = Instance::start(folder.path(), &[]).await;
    let refused = fresh.restore(archive).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    assert_eq!(
        refused.body["error"]["details"]["field"],
        "trashed_by_cascade"
    );
    let archive = marked_archive(&origin, |line| {
        if marked(line) {
            line["item"]["trashed_with"] = json!(bin.child);
        }
    })
    .await;
    let fresh = Instance::start(folder.path(), &[]).await;
    let refused = fresh.restore(archive).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    assert_eq!(refused.body["error"]["details"]["field"], "trashed_with");
}

#[tokio::test]
async fn a_cascade_mark_names_an_item_whose_line_comes_later_in_the_archive() {
    let folder = TempDir::new().unwrap();
    let origin = Instance::start(folder.path(), &[]).await;
    let bin = origin.bin().await;
    let mut held = entries(&origin.archive_all().await);
    let items = at(&held, "items.ndjson.gz");
    let mut reversed = lines(&held[items].1);
    reversed.reverse();
    let position = |id: &str| reversed.iter().position(|line| line["item"]["id"] == id);
    // The witness: the child's line now comes before the parent's.
    assert!(position(&bin.child) < position(&bin.parent));
    held[items].1 = gzip(&reversed);

    let fresh = Instance::start(folder.path(), &[]).await;
    let restored = fresh.restore(tar(&held)).await;
    assert_eq!(restored.status, StatusCode::OK, "{}", restored.body);
    let child = fresh.item(&bin.child).await;
    assert_eq!(child["trashed_with"], bin.parent.as_str(), "{child}");
    fresh.bring_back(&bin.parent).await;
    assert_eq!(fresh.item(&bin.child).await["state"], "active");
    assert_eq!(fresh.item(&bin.grandchild).await["state"], "active");
}

#[tokio::test]
async fn a_cascade_mark_naming_an_item_the_archive_lacks_leaves_the_item_its_own_trash() {
    let folder = TempDir::new().unwrap();
    let origin = Instance::start(folder.path(), &[]).await;
    let bin = origin.bin().await;
    let purged = origin
        .keyed(
            Method::POST,
            &format!("/items/{}/purge", bin.parent),
            json!({}),
        )
        .await;
    assert_eq!(purged.status, StatusCode::OK, "{}", purged.body);
    let archive = origin.archive_all().await;
    let held = entries(&archive);
    let lines_held = lines(&held[at(&held, "items.ndjson.gz")].1);
    // The witness: the child's line names a parent that no line holds.
    let child_line = lines_held
        .iter()
        .find(|line| line["item"]["id"] == bin.child.as_str())
        .unwrap();
    assert_eq!(child_line["item"]["trashed_with"], bin.parent.as_str());
    assert!(
        lines_held
            .iter()
            .all(|line| line["item"]["id"] != bin.parent.as_str())
    );

    let fresh = Instance::start(folder.path(), &[]).await;
    let restored = fresh.restore(archive).await;
    assert_eq!(restored.status, StatusCode::OK, "{}", restored.body);
    let child = fresh.item(&bin.child).await;
    assert_eq!(child["state"], "trashed", "{child}");
    assert!(child.get("trashed_with").is_none(), "{child}");
    assert!(child.get("trashed_by_cascade").is_none(), "{child}");
    let grandchild = fresh.item(&bin.grandchild).await;
    assert!(grandchild.get("trashed_with").is_none(), "{grandchild}");
    fresh.bring_back(&bin.child).await;
    assert_eq!(fresh.item(&bin.child).await["state"], "active");
    assert_eq!(fresh.item(&bin.grandchild).await["state"], "trashed");
}

const DAY_MS: u64 = 24 * 60 * 60 * 1000;

impl Instance {
    // The clock stands still, so a time a test reads is the time the server stamped.
    async fn still() -> Instance {
        let instance = Instance::start(TempDir::new().unwrap().path(), &[]).await;
        instance.app.clock.pause(true);
        instance
    }

    async fn ok(&self, method: Method, path: &str, body: Value) -> Value {
        let answered = self.local(method, path, body).await;
        assert!(answered.status.is_success(), "{path}: {}", answered.body);
        answered.body
    }

    async fn configure(&self, change: Value) {
        self.ok(Method::PATCH, "/config", change).await;
    }

    async fn configured(&self, key: &str) -> Value {
        self.ok(Method::GET, "/config", Value::Null).await[key].clone()
    }

    async fn binned(&self, title: &str) -> String {
        let id = self.note(title).await;
        self.act(&id, "trash").await;
        id
    }

    async fn act(&self, id: &str, action: &str) {
        let version: i64 = self.read("SELECT version FROM items WHERE id = ?1", id);
        let (method, path) = match action {
            "trash" => (Method::DELETE, format!("/items/{id}")),
            _ => (Method::POST, format!("/items/{id}/{action}")),
        };
        self.ok(method, &format!("{path}?version={version}"), json!({}))
            .await;
    }

    async fn everything(&self) -> Vec<u8> {
        let source = format!("everything-{}", uuid::Uuid::now_v7());
        let asked = json!({ "label": "reaches everything", "source": source });
        let key = self.ok(Method::POST, "/keys", asked).await["key"].clone();
        let path = "/export?format=archive&state=any";
        let (body, kind) = (Body::empty(), "application/json");
        let exported = self
            .call(&self.public, key.as_str(), Method::GET, path, body, kind)
            .await;
        assert_eq!(exported.status, StatusCode::OK, "{}", exported.body);
        exported.bytes
    }

    async fn restored(&self, archive: &[u8]) -> Value {
        let restored = self.restore(archive.to_vec()).await;
        assert_eq!(restored.status, StatusCode::OK, "{}", restored.body);
        restored.body
    }

    async fn run(&self, job: &str) {
        self.ok(Method::POST, &format!("/housekeeping/{job}/run"), json!({}))
            .await;
    }

    fn forward_days(&self, days: u64) {
        self.app.clock.advance(days * DAY_MS).unwrap();
    }

    fn read<T: rusqlite::types::FromSql>(&self, sql: &str, id: &str) -> T {
        rusqlite::Connection::open(self.data.path().join("marfa.db"))
            .unwrap()
            .query_row(sql, [id], |row| row.get(0))
            .unwrap()
    }

    fn sql(&self, sql: &str, value: &str) {
        rusqlite::Connection::open(self.data.path().join("marfa.db"))
            .unwrap()
            .execute(sql, [value])
            .unwrap();
    }

    fn holds(&self, id: &str) -> bool {
        self.read("SELECT EXISTS (SELECT 1 FROM items WHERE id = ?1)", id)
    }

    async fn in_bin(&self, id: &str) -> Value {
        self.ok(Method::GET, "/trash", Value::Null).await["data"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == id)
            .unwrap_or_else(|| panic!("{id} is not in the bin"))
            .clone()
    }

    fn days_on(&self, days: i64) -> String {
        let day = DAY_MS as i64;
        self.app.clock.instant().plus_ms(days * day).unwrap().text()
    }
}

fn without_bin_time(archive: &[u8], id: &str) -> Vec<u8> {
    let mut held = entries(archive);
    let items = at(&held, "items.ndjson.gz");
    let mut changed = lines(&held[items].1);
    let line = changed.iter_mut().find(|line| line["item"]["id"] == id);
    let line = line.unwrap().as_object_mut().unwrap();
    line["item"]["trashed_at"] = Value::Null;
    line.remove("trashed_by");
    held[items].1 = gzip(&changed);
    tar(&held)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_item_a_restore_puts_in_the_bin_stays_for_a_full_retention_and_keeps_when_it_went_there()
{
    let instance = Instance::still().await;
    let old = instance.binned("binned long ago").await;
    let unrecorded = instance.binned("binned at no recorded time").await;
    let before = instance.in_bin(&old).await;
    instance.forward_days(20);
    let recent = instance.binned("binned lately").await;
    let archive = without_bin_time(&instance.everything().await, &unrecorded);
    for id in [&old, &unrecorded, &recent] {
        instance.act(id, "purge").await;
    }
    instance.forward_days(50);
    // The witness: an item of the same age that no restore brought back is purged.
    let witness = instance.note("the witness").await;
    instance.act(&witness, "trash").await;
    let aged = "UPDATE items SET trashed_at = ?1 WHERE state = 'trashed'";
    let trashed_at = before["trashed_at"].as_str().unwrap();
    instance.sql(aged, trashed_at);

    assert_eq!(instance.restored(&archive).await["imported"], 3);
    let (restored_on, due) = (instance.app.clock.stamp(), instance.days_on(60));
    instance.run("trash-purge").await;
    assert!(!instance.holds(&witness));
    let held = instance.in_bin(&old).await;
    assert_eq!(held["trashed_at"], before["trashed_at"]);
    assert_eq!(held["trashed_by"], before["trashed_by"]);
    assert_eq!(held["eligible_for_deletion_at"], due);
    assert_eq!(
        instance.in_bin(&recent).await["eligible_for_deletion_at"],
        due
    );
    let bare = instance.in_bin(&unrecorded).await;
    assert_eq!(bare["trashed_at"], Value::Null);
    assert_eq!(bare["eligible_for_deletion_at"], due);

    instance.forward_days(1);
    let again = instance.restored(&archive).await;
    assert_eq!(
        (&again["imported"], &again["duplicates"]),
        (&json!(0), &json!(3))
    );
    let from = "SELECT retained_from FROM items WHERE id = ?1";
    assert_eq!(instance.read::<String>(from, &old), restored_on);

    // Out of the bin and in again, an item counts from the later move.
    instance.act(&recent, "restore").await;
    instance.act(&recent, "trash").await;
    assert_eq!(
        instance.in_bin(&recent).await["eligible_for_deletion_at"],
        instance.days_on(60)
    );

    instance.forward_days(58);
    instance.run("trash-purge").await;
    assert!(instance.holds(&old) && instance.holds(&unrecorded));
    instance.forward_days(2);
    instance.run("trash-purge").await;
    assert!(!instance.holds(&old) && !instance.holds(&unrecorded));
    assert!(instance.holds(&recent));
}

const WINDOWS: [&str; 3] = [
    "version_recent_days",
    "version_daily_snapshot_days",
    "version_weekly_snapshot_days",
];

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_setting_cleared_since_a_backup_stays_cleared_and_what_it_kept_is_kept() {
    let instance = Instance::still().await;
    let binned = instance.binned("in the backup").await;
    instance
        .configure(
            json!({ "trash_retention_days": 1, WINDOWS[0]: 1, WINDOWS[1]: 1, WINDOWS[2]: 1 }),
        )
        .await;
    instance
        .configure(json!({ "event_log_retention_days": 500, "enforcement": {
            "strict_mode": { "types": ["core.task"] },
            "source_filter": { "types": ["core.task"], "sources": ["elsewhere"] },
        } }))
        .await;
    instance
        .configure(json!({ "heartbeat_url": "https://example.com/beat" }))
        .await;
    let archive = instance.everything().await;

    // The clock stands still, so each clear carries the very time of the export.
    instance
        .configure(json!({
            "trash_retention_days": null, WINDOWS[0]: null, WINDOWS[1]: null, WINDOWS[2]: null,
            "heartbeat_url": null,
            "enforcement": { "strict_mode": { "types": ["core.event"] } },
        }))
        .await;
    instance.act(&binned, "purge").await;
    let since = instance.binned("binned since").await;
    let edited = instance.note("draft 0").await;
    for draft in 1..=10 {
        instance.forward_days(1);
        instance
            .edit(&edited, draft, &format!("draft {draft}"))
            .await;
    }
    let drafts = instance.versions(&edited).await.len();
    assert!(drafts > 5, "{drafts}");

    let restored = instance.restored(&archive).await;
    assert_eq!(restored["imported"], 1);
    assert_eq!(restored["settings_added"], 0, "{restored}");
    assert_eq!(restored["settings_stored"], json!([]));
    assert_eq!(restored["secrets_to_set"], json!([]));
    assert_eq!(restored["enforcement_added"], json!([]));
    assert_eq!(
        restored["enforcement_skipped"],
        json!(["strict_mode", "source_filter"])
    );
    assert_eq!(
        instance.configured("trash_retention_days").await,
        Value::Null
    );
    assert_eq!(
        instance.configured("enforcement").await,
        json!({ "strict_mode": { "types": ["core.event"] } })
    );

    // Two days on, the restored item and the one binned since are both past the day the backup held.
    instance.forward_days(2);
    instance.run("trash-purge").await;
    instance.run("version-thinning").await;
    assert!(instance.holds(&binned) && instance.holds(&since));
    assert_eq!(instance.versions(&edited).await.len(), drafts);

    // The witness: the same archive stores them all where the instance never had them.
    let fresh = Instance::still().await;
    let restored = fresh.restored(&archive).await;
    let mut stored: Vec<&str> = restored["settings_stored"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    stored.sort_unstable();
    let mut expected = vec!["trash_retention_days", "event_log_retention_days"];
    expected.extend(WINDOWS);
    expected.sort_unstable();
    assert_eq!(stored, expected);
    assert_eq!(restored["settings_added"], 5);
    assert_eq!(restored["secrets_to_set"], json!(["heartbeat_url"]));
    assert_eq!(
        restored["enforcement_added"],
        json!(["strict_mode", "source_filter"])
    );
    let audited: String = fresh.read(
        "SELECT json_extract(details, '$.settings_stored') FROM audit_log WHERE action = ?1",
        "restore_archive",
    );
    assert_eq!(
        serde_json::from_str::<Value>(&audited).unwrap(),
        restored["settings_stored"]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_setting_chosen_again_after_its_clear_comes_back_from_an_archive_newer_than_the_database()
{
    let instance = Instance::still().await;
    let strict = json!({ "strict_mode": { "types": ["core.task"] } });
    instance
        .configure(
            json!({ "trash_retention_days": 7, "audit_retention_days": 7, "enforcement": strict }),
        )
        .await;
    instance
        .configure(
            json!({ "trash_retention_days": null, "audit_retention_days": null, "enforcement": null }),
        )
        .await;
    let copy = TempDir::new().unwrap();
    let file = copy.path().join("marfa.db");
    instance.sql("VACUUM INTO ?1", file.to_str().unwrap());

    instance.app.clock.advance(1).unwrap();
    instance
        .configure(json!({ "trash_retention_days": 9, "enforcement": strict }))
        .await;
    let archive = instance.everything().await;

    let older = Instance::over(copy, TempDir::new().unwrap().path(), &[]).await;
    let restored = older.restored(&archive).await;
    assert_eq!(restored["settings_stored"], json!(["trash_retention_days"]));
    assert_eq!(restored["enforcement_added"], json!(["strict_mode"]));
    assert_eq!(older.configured("trash_retention_days").await, 9);
    assert_eq!(older.configured("audit_retention_days").await, Value::Null);

    // Setting it took its clear away, so clearing it again is what counts from here.
    older
        .configure(json!({ "trash_retention_days": null }))
        .await;
    let undated = with_manifest(entries(&archive), |manifest| {
        manifest.remove("created_at");
    });
    for archive in [&archive, &undated] {
        let kept = older.restored(archive).await;
        assert_eq!(kept["settings_stored"], json!([]));
        assert_eq!(kept["settings_skipped"], 1);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restore_while_the_clock_is_behind_keeps_its_items_and_a_clear_after_a_clock_ahead_stays()
{
    let instance = Instance::still().await;
    let wanted = instance.binned("wanted").await;
    let archive = instance.everything().await;
    instance.act(&wanted, "purge").await;
    instance.forward_days(5);
    let due = instance.days_on(60);
    instance.app.clock.jump(-90 * DAY_MS as i64).unwrap();
    assert_eq!(instance.restored(&archive).await["imported"], 1);
    instance.app.clock.jump(90 * DAY_MS as i64).unwrap();
    assert_eq!(
        instance.in_bin(&wanted).await["eligible_for_deletion_at"],
        due
    );
    instance.run("trash-purge").await;
    assert!(instance.holds(&wanted));

    instance
        .configure(json!({ "file_fetch_timeout_seconds": 30 }))
        .await;
    instance.app.clock.jump(3 * DAY_MS as i64).unwrap();
    let ahead = instance.everything().await;
    instance.app.clock.jump(-3 * DAY_MS as i64).unwrap();
    instance.forward_days(1);
    instance
        .configure(json!({ "file_fetch_timeout_seconds": null }))
        .await;
    let restored = instance.restored(&ahead).await;
    assert_eq!(restored["settings_stored"], json!([]));
    assert_eq!(
        restored["settings_kept"],
        json!(["file_fetch_timeout_seconds"])
    );
}

// Each setting that decides what is deleted, but the daily and weekly version windows, with a value
// that keeps more and one that keeps less.
fn keeping() -> [(&'static str, Value, Value); 14] {
    [
        ("audit_retention_days", json!(365), json!(1)),
        ("blob_cleanup_enabled", json!(false), json!(true)),
        ("blob_cleanup_grace_seconds", json!(90_000), json!(0)),
        ("blob_min_copies", json!(2), json!(1)),
        ("event_log_retention_days", json!(0), json!(500)),
        ("grant_inactivity_days", json!(0), json!(30)),
        ("inbound_handled_retention_days", json!(0), json!(7)),
        ("inbound_pending_retention_days", json!(60), json!(1)),
        ("revoked_grant_retention_days", json!(0), json!(30)),
        ("row_log_retention_days", json!(90), json!(1)),
        ("trash_retention_days", json!(365), json!(1)),
        ("unapproved_app_retention_hours", json!(0), json!(1)),
        ("version_max_versions", json!(600), json!(100)),
        ("version_recent_days", json!(40), json!(0)),
    ]
}

fn sorted(names: &Value) -> Vec<&str> {
    let mut names: Vec<&str> = names
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .collect();
    names.sort_unstable();
    names
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restore_shortens_nothing_an_instance_that_holds_items_keeps() {
    let settings = |shorter: bool| -> Value {
        keeping()
            .into_iter()
            .map(|(key, more, less)| (key.to_string(), if shorter { less } else { more }))
            .collect::<Map<_, _>>()
            .into()
    };
    let origin = Instance::still().await;
    origin.configure(settings(true)).await;
    let shorter = origin.everything().await;
    origin.configure(settings(false)).await;
    let longer = origin.everything().await;
    let names: Vec<&str> = keeping().iter().map(|(key, ..)| *key).collect();

    let seeds: Vec<(String, String)> = keeping()
        .iter()
        .map(|(key, more, _)| (format!("MARFA_{}", key.to_uppercase()), more.to_string()))
        .collect();
    let seeds: Vec<(&str, &str)> = seeds
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let folder = TempDir::new().unwrap();
    let seeded = Instance::start(folder.path(), &seeds).await;
    let binned = seeded.binned("here already").await;
    let restored = seeded.restored(&shorter).await;
    assert_eq!(restored["settings_stored"], json!([]));
    assert_eq!(sorted(&restored["settings_kept"]), names);
    seeded.forward_days(2);
    seeded.run("trash-purge").await;
    assert!(seeded.holds(&binned));
    let audited: String = seeded.read(
        "SELECT json_extract(details, '$.settings_kept') FROM audit_log WHERE action = ?1",
        "restore_archive",
    );
    assert_eq!(
        serde_json::from_str::<Value>(&audited).unwrap(),
        restored["settings_kept"]
    );

    // The witness: an instance that holds no items takes them all.
    let fresh = Instance::start(folder.path(), &seeds).await;
    let restored = fresh.restored(&shorter).await;
    assert_eq!(sorted(&restored["settings_stored"]), names);
    assert_eq!(restored["settings_kept"], json!([]));

    let holding = Instance::still().await;
    holding.note("here already").await;
    let restored = holding.restored(&longer).await;
    assert_eq!(sorted(&restored["settings_stored"]), names);
    assert_eq!(restored["settings_kept"], json!([]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_shorter_retention_stays_out_whichever_way_the_instance_came_to_keep_longer() {
    let instance = Instance::still().await;
    instance
        .configure(json!({ "trash_retention_days": 1 }))
        .await;
    let older = instance.everything().await;
    let copy = TempDir::new().unwrap();
    let file = copy.path().join("marfa.db");
    instance.sql("VACUUM INTO ?1", file.to_str().unwrap());
    instance.forward_days(1);
    instance
        .configure(json!({ "trash_retention_days": null }))
        .await;
    let id = instance.binned("binned since").await;

    // A new instance that took a newer archive first has no clear of its own.
    let moved = Instance::still().await;
    moved.forward_days(1);
    let newer = instance.everything().await;
    assert_eq!(moved.restored(&newer).await["imported"], 1);
    // A clear made before the server kept a record of it.
    instance.sql("DELETE FROM cleared_settings WHERE name <> ?1", "");
    for held in [&instance, &moved] {
        let restored = held.restored(&older).await;
        assert_eq!(restored["settings_stored"], json!([]));
        assert_eq!(restored["settings_kept"], json!(["trash_retention_days"]));
        held.forward_days(2);
        held.run("trash-purge").await;
        assert!(held.holds(&id));
    }

    // An older copy of the database that holds items takes a period chosen since only where it is
    // the longer one.
    let older = Instance::over(copy, TempDir::new().unwrap().path(), &[]).await;
    older.app.clock.pause(true);
    older
        .configure(json!({ "trash_retention_days": null }))
        .await;
    older.note("in the copy").await;
    for (chosen, stored, kept) in [
        (30, json!([]), json!(["trash_retention_days"])),
        (60, json!(["trash_retention_days"]), json!([])),
    ] {
        instance.forward_days(1);
        instance
            .configure(json!({ "trash_retention_days": chosen }))
            .await;
        let restored = older.restored(&instance.everything().await).await;
        assert_eq!(restored["settings_stored"], stored, "{chosen}");
        assert_eq!(restored["settings_kept"], kept, "{chosen}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn archived_windows_that_do_not_fit_what_the_instance_holds_stay_out_and_the_rest_restores() {
    let origin = Instance::still().await;
    let wanted = origin.note("wanted back").await;
    origin
        .configure(json!({
            WINDOWS[0]: 100, WINDOWS[1]: 400, WINDOWS[2]: 500, "heartbeat_enabled": false,
        }))
        .await;
    let archive = origin.everything().await;

    // One of the three cleared here, or held here.
    for cleared in [true, false] {
        let here = Instance::still().await;
        here.forward_days(1);
        here.configure(json!({ WINDOWS[2]: 300 })).await;
        if cleared {
            here.configure(json!({ WINDOWS[2]: null })).await;
        }
        let restored = here.restored(&archive).await;
        assert!(here.holds(&wanted));
        assert_eq!(restored["settings_stored"], json!(["heartbeat_enabled"]));
        assert_eq!(sorted(&restored["settings_kept"]), {
            let mut windows = WINDOWS;
            windows.sort_unstable();
            windows
        });
        assert_eq!(here.configured(WINDOWS[0]).await, Value::Null);
    }

    // The witness: where nothing of the three is held, windows the archive holds out of order refuse it.
    let mut held = entries(&archive);
    let at = at(&held, "instance.ndjson.gz");
    let mut changed = lines(&held[at].1);
    let recent = changed
        .iter_mut()
        .find(|line| line["setting"]["key"] == WINDOWS[0]);
    recent.unwrap()["setting"]["value"] = json!(450);
    held[at].1 = gzip(&changed);
    let refused = Instance::still().await.restore(tar(&held)).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    assert_eq!(
        refused.body["error"]["details"]["errors"][0]["path"],
        "/version_daily_snapshot_days"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn enforcement_settings_cleared_because_they_did_not_read_come_back_from_a_backup() {
    let instance = Instance::still().await;
    let strict = json!({ "strict_mode": { "types": ["core.task"] } });
    instance.configure(json!({ "enforcement": strict })).await;
    let archive = instance.everything().await;
    let damage = "UPDATE settings SET value = '{ not levers' WHERE key = ?1";
    instance.sql(damage, "enforcement");
    let kept = instance.restored(&archive).await;
    assert_eq!(kept["enforcement_added"], json!([]));
    assert_eq!(kept["settings_kept"], json!(["strict_mode"]));

    instance.configure(json!({ "enforcement": null })).await;
    let restored = instance.restored(&archive).await;
    assert_eq!(restored["enforcement_added"], json!(["strict_mode"]));
    assert_eq!(restored["settings_kept"], json!([]));
    assert_eq!(instance.configured("enforcement").await, strict);
}

impl Instance {
    async fn wrote(&self, method: Method, path: &str, body: Value) -> Value {
        let answered = self.keyed(method, path, body).await;
        assert!(answered.status.is_success(), "{path}: {}", answered.body);
        answered.body
    }

    async fn register(&self, id: &str, more: Value) {
        let mut definition = json!({ "id": id, "fields": { "title": { "type": "string" } } });
        let members = definition.as_object_mut().unwrap();
        members.extend(more.as_object().unwrap().clone());
        self.wrote(Method::POST, "/types", definition).await;
    }

    async fn typed(&self, type_id: &str, properties: Value) -> String {
        let body = json!({ "type": type_id, "properties": properties });
        let made = self.wrote(Method::POST, "/items", body).await;
        made["item"]["id"].as_str().unwrap().to_string()
    }

    async fn definition(&self, id: &str) -> Value {
        self.wrote(Method::GET, &format!("/types/{id}"), Value::Null)
            .await
    }

    // No request to this build can leave the database so.
    fn left_by_an_earlier_release(&self, statements: &str) {
        let db = rusqlite::Connection::open(self.data.path().join("marfa.db")).unwrap();
        db.execute_batch(statements).unwrap();
        db.execute(
            "UPDATE instance SET value = CAST(value AS INTEGER) + 1 WHERE key = 'catalog_generation'",
            [],
        )
        .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_type_whose_field_name_a_later_release_reserved_restores_with_its_items() {
    let origin = Instance::still().await;
    origin
        .register(
            "user.meter",
            json!({ "fields": { "title": { "type": "string" }, "earlier": { "type": "string" } },
                "description": "A meter." }),
        )
        .await;
    let item = origin
        .typed("user.meter", json!({ "title": "gas", "earlier": "mine" }))
        .await;
    origin.left_by_an_earlier_release(&format!(
        "UPDATE types SET definition = replace(replace(definition, '\"earlier\"', '\"read_only\"'), 'A meter.', '{}'); \
         UPDATE items SET properties = jsonb(replace(json(properties), '\"earlier\"', '\"read_only\"'));",
        "m".repeat(5_000)
    ));
    let archive = origin.archive().await;
    let held = origin.definition("user.meter").await;
    assert_eq!(held["fields"]["read_only"]["type"], "string", "{held}");

    let fresh = Instance::still().await;
    let refused = fresh
        .keyed(
            Method::POST,
            "/types",
            json!({ "id": "user.meter", "fields": held["fields"] }),
        )
        .await;
    assert_eq!(refused.body["error"]["code"], "property_shadows_field");
    let restored = fresh.restored(&archive).await;
    assert_eq!(restored["types_registered"], 1);
    assert_eq!(restored["imported"], 1);
    let read = fresh.definition("user.meter").await;
    assert_eq!(read["fields"], held["fields"]);
    assert_eq!(read["description"], held["description"]);

    let version = fresh.item(&item).await["version"].clone();
    let changed = fresh
        .wrote(
            Method::PATCH,
            &format!("/items/{item}"),
            json!({ "version": version, "properties": { "read_only": "still mine" } }),
        )
        .await;
    assert_eq!(changed["item"]["read_only"], false, "{changed}");
    assert_eq!(changed["item"]["properties"]["read_only"], "still mine");

    let again = fresh.restored(&archive).await;
    assert_eq!(again["types_skipped"], 1);
    assert_eq!(again["duplicates"], 1);
    assert_eq!(
        fresh.definition("user.meter").await["fields"],
        held["fields"]
    );
}

impl Instance {
    async fn replace(&self, id: &str, more: Value) {
        let mut definition = self.definition(id).await;
        let members = definition.as_object_mut().unwrap();
        members.extend(more.as_object().unwrap().clone());
        self.wrote(Method::PUT, &format!("/types/{id}?force=true"), definition)
            .await;
    }

    async fn unname(&self, id: &str) {
        self.wrote(Method::DELETE, &format!("/items/{id}"), json!({}))
            .await;
        self.wrote(Method::POST, &format!("/items/{id}/purge"), json!({}))
            .await;
    }

    async fn rows(&self, item: &str, table: &str) -> Vec<Value> {
        let path = format!("/items/{item}/tables/{table}/rows");
        self.wrote(Method::GET, &path, Value::Null).await["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["values"].clone())
            .collect()
    }

    async fn linked(&self, edge_type: &str, from: &str, to: &str) -> String {
        let body = json!({ "from_id": from, "to_id": to, "edge_type": edge_type });
        let made = self.wrote(Method::POST, "/edges", body).await;
        made["edge"]["id"].as_str().unwrap().to_string()
    }

    async fn edge_types(&self) -> Vec<Value> {
        self.wrote(Method::GET, "/edge-types", Value::Null).await["data"]
            .as_array()
            .unwrap()
            .clone()
    }
}

fn with_instance_lines(archive: &[u8], change: impl Fn(&mut Vec<Value>)) -> Vec<u8> {
    let mut held = entries(archive);
    let instance = at(&held, "instance.ndjson.gz");
    let mut changed = lines(&held[instance].1);
    change(&mut changed);
    held[instance].1 = gzip(&changed);
    with_manifest(held, |manifest| {
        for (kind, count) in [
            ("type", "type_count"),
            ("edge_type", "edge_type_count"),
            ("plugin", "plugin_count"),
            ("connector_mapping", "connector_mapping_count"),
        ] {
            let lines = changed.iter().filter(|line| line.get(kind).is_some());
            manifest.insert(count.into(), lines.count().into());
        }
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_backup_restores_after_its_types_changed_and_the_instance_keeps_its_own() {
    let origin = Instance::still().await;
    let table = |columns: Value| json!({ "lines": { "columns": columns } });
    let fields = json!({ "title": { "type": "string" }, "size": { "type": "string" },
        "gone": { "type": "string" } });
    let columns = json!({ "a": { "type": "string" }, "b": { "type": "string" } });
    origin
        .register(
            "user.box",
            json!({ "fields": fields, "tables": table(columns) }),
        )
        .await;
    origin
        .register("user.crate", json!({ "parent": "user.box" }))
        .await;
    let properties = json!({ "title": "one", "size": "large", "gone": "kept" });
    let boxed = origin.typed("user.box", properties.clone()).await;
    let crated = origin.typed("user.crate", properties.clone()).await;
    let row = json!({ "a": "1", "b": "2" });
    let operations = json!({ "operations": [
        { "op": "put", "id": uuid::Uuid::now_v7().to_string(), "values": row }] });
    let path = format!("/items/{boxed}/tables/lines/rows");
    origin.wrote(Method::POST, &path, operations).await;
    let plain = origin.note("of a type that did not change").await;
    let archive = origin.archive().await;

    let changed = json!({
        "fields": { "title": { "type": "string" }, "size": { "type": "integer" },
            "added": { "type": "string", "required": true } },
        "tables": table(json!({ "b": { "type": "number" }, "c": { "type": "date" } })),
    });
    for id in [&boxed, &crated, &plain] {
        origin.unname(id).await;
    }
    origin.replace("user.box", changed.clone()).await;
    let newer = Instance::still().await;
    newer.register("user.box", changed.clone()).await;
    for instance in [&origin, &newer] {
        instance
            .configure(json!({ "enforcement": { "strict_mode": { "types": ["user.box", "user.crate"] } } }))
            .await;
        let held = instance.definition("user.box").await;
        let restored = instance.restored(&archive).await;
        assert_eq!(restored["types_kept"], json!(["user.box"]), "{restored}");
        assert_eq!(restored["edge_types_kept"], json!([]));
        assert_eq!(restored["imported"], 3, "{restored}");
        assert_eq!(restored["rows_imported"], 1);
        assert_eq!(instance.definition("user.box").await, held);
        for id in [&boxed, &crated] {
            assert_eq!(instance.item(id).await["properties"], properties);
        }
        assert_eq!(instance.rows(&boxed, "lines").await, vec![row.clone()]);
        let audited: String = instance.read(
            "SELECT json_extract(details, '$.types_kept') AS kept FROM audit_log \
             WHERE action = ?1 AND kept IS NOT NULL",
            "restore_archive",
        );
        assert_eq!(audited, r#"["user.box"]"#);

        let again = instance.restored(&archive).await;
        assert_eq!(again["types_kept"], json!(["user.box"]));
        assert_eq!(again["duplicates"], 3);
        let own = instance.restored(&instance.archive().await).await;
        assert_eq!(
            own["types_kept"],
            json!([]),
            "its own archive differs in nothing"
        );
        assert_eq!(own["types_skipped"], 2);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn strict_mode_takes_only_what_the_archives_definition_of_a_kept_type_declares() {
    let origin = Instance::still().await;
    let declaring =
        json!({ "fields": { "title": { "type": "string" }, "gone": { "type": "string" } } });
    origin.register("user.box", declaring).await;
    let item = origin
        .typed(
            "user.box",
            json!({ "title": "one", "stray": "never declared" }),
        )
        .await;
    let archive = origin.archive().await;
    let fresh = Instance::still().await;
    fresh.register("user.box", json!({})).await;
    fresh
        .configure(
            json!({ "enforcement": { "strict_mode": { "types": ["user.box", "user.crate"] } } }),
        )
        .await;
    let refused = fresh.restore(archive).await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    let details = &refused.body["error"]["details"];
    assert_eq!(details["item_id"], item.as_str());
    assert_eq!(details["errors"][0]["path"], "/properties/stray");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_type_restores_under_a_parent_the_instance_holds_deeper_than_registration_allows() {
    let origin = Instance::still().await;
    origin.register("user.base", json!({})).await;
    let mut above = "user.base".to_string();
    for level in 1..=5 {
        let id = format!("user.low{level}");
        origin.register(&id, json!({ "parent": above })).await;
        above = id;
    }
    let item = origin.typed(&above, json!({ "title": "deep" })).await;
    let archive = origin.archive().await;

    let fresh = Instance::still().await;
    fresh.register("user.high0", json!({})).await;
    for level in 1..=8 {
        let parent = format!("user.high{}", level - 1);
        fresh
            .register(&format!("user.high{level}"), json!({ "parent": parent }))
            .await;
    }
    fresh
        .register("user.base", json!({ "parent": "user.high8" }))
        .await;
    let restored = fresh.restored(&archive).await;
    assert_eq!(restored["types_registered"], 5, "{restored}");
    assert_eq!(restored["types_kept"], json!(["user.base"]));
    assert_eq!(fresh.definition("user.low5").await["parent"], "user.low4");
    assert_eq!(fresh.item(&item).await["properties"]["title"], "deep");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_definition_that_does_not_read_is_kept_and_named() {
    let origin = Instance::still().await;
    origin.register("user.box", json!({})).await;
    origin
        .register("user.crate", json!({ "parent": "user.box" }))
        .await;
    let edge =
        json!({ "id": "user.holds", "cardinality": "many-to-many", "reverse_name": "user.held" });
    origin.wrote(Method::POST, "/edge-types", edge).await;
    let archive = origin.archive().await;

    let fresh = Instance::still().await;
    fresh.register("user.box", json!({})).await;
    let other =
        json!({ "id": "user.other", "cardinality": "many-to-many", "reverse_name": "user.held" });
    fresh.wrote(Method::POST, "/edge-types", other).await;
    fresh.left_by_an_earlier_release(
        "UPDATE types SET definition = '[]' WHERE id = 'user.box'; \
         UPDATE edge_types SET definition = '[]';",
    );
    let restored = fresh.restored(&archive).await;
    assert_eq!(restored["types_kept"], json!(["user.box"]));
    assert_eq!(restored["types_registered"], 1);
    assert_eq!(restored["edge_types_kept"], json!(["user.holds"]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_edge_type_whose_id_or_name_is_held_is_left_out_and_its_edges_restore() {
    let origin = Instance::still().await;
    let edge_type = |id: &str, more: Value| {
        let mut body = json!({ "id": id, "cardinality": "many-to-many" });
        let members = body.as_object_mut().unwrap();
        members.extend(more.as_object().unwrap().clone());
        body
    };
    for (id, more) in [
        ("user.cites", json!({ "reverse_name": "user.cited" })),
        ("user.same", json!({})),
        ("user.changed", json!({})),
        ("user.later", json!({})),
    ] {
        origin
            .wrote(Method::POST, "/edge-types", edge_type(id, more))
            .await;
    }
    let (from, to) = (origin.note("from").await, origin.note("to").await);
    let mut edges = Vec::new();
    for id in ["user.cites", "user.same", "user.changed", "user.later"] {
        edges.push(origin.linked(id, &from, &to).await);
    }
    // An edge type registered before a release shipped one of its ID.
    let archive = with_instance_lines(&origin.archive().await, |lines| {
        for line in lines {
            if line["edge_type"]["id"] == "user.later" {
                line["edge_type"]["id"] = json!("about");
            }
        }
    });

    let fresh = Instance::still().await;
    for (id, more) in [
        ("user.cited", json!({})),
        ("user.same", json!({})),
        ("user.changed", json!({ "description": "changed since" })),
    ] {
        fresh
            .wrote(Method::POST, "/edge-types", edge_type(id, more))
            .await;
    }
    let held = fresh.edge_types().await;
    let restored = fresh.restored(&archive).await;
    assert_eq!(restored["edge_types_registered"], 0, "{restored}");
    assert_eq!(restored["edge_types_skipped"], 1);
    let mut kept: Vec<&str> = restored["edge_types_kept"]
        .as_array()
        .unwrap()
        .iter()
        .map(|id| id.as_str().unwrap())
        .collect();
    kept.sort_unstable();
    assert_eq!(kept, ["about", "user.changed", "user.cites"]);
    assert_eq!(fresh.edge_types().await, held);
    assert_eq!(restored["edges_imported"], 4, "{restored}");
    for edge in &edges {
        let read = fresh
            .wrote(Method::GET, &format!("/edges/{edge}"), Value::Null)
            .await;
        assert_eq!(read["edge"]["from_id"], from.as_str(), "{read}");
    }
    let again = fresh.restored(&archive).await;
    assert_eq!(again["edge_types_kept"], restored["edge_types_kept"]);
    assert_eq!(
        again["edges_skipped_reasons"],
        json!({ "already_present": 4 })
    );
}

fn plugin(version: &str, fields: Value) -> Value {
    json!({
        "format": 1, "name": "tickets", "title": "Tickets", "description": "Tickets.",
        "mark": "lucide:ticket", "maker": "Marfa", "marfa": "0.0.1", "version": version,
        "types": [{ "id": "common.ticket", "description": "A ticket.", "fields": fields }],
        "edge_types": [],
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_backup_restores_where_its_plugin_is_newer_or_its_bundle_is_one_an_install_now_refuses() {
    let title = json!({ "type": "string" });
    let origin = Instance::still().await;
    let earlier = plugin("1.0.0", json!({ "title": title, "earlier": title }));
    origin.ok(Method::POST, "/plugins", earlier).await;
    let ticket = origin
        .typed(
            "common.ticket",
            json!({ "title": "one", "earlier": "mine" }),
        )
        .await;
    origin.left_by_an_earlier_release(&format!(
        "UPDATE plugins SET manifest = replace(replace(manifest, 'earlier', 'read_only'), 'A ticket.', '{0}'); \
         UPDATE types SET definition = replace(definition, 'earlier', 'read_only');",
        "t".repeat(5_000)
    ));
    let archive = origin.archive().await;
    let bundle = origin
        .ok(Method::GET, "/plugins/tickets", Value::Null)
        .await;

    let empty = Instance::still().await;
    let restored = empty.restored(&archive).await;
    assert_eq!(restored["plugins_added"], 1, "{restored}");
    assert_eq!(restored["types_kept"], json!([]));
    let read = empty.ok(Method::GET, "/plugins/tickets", Value::Null).await;
    assert_eq!(read, bundle);

    let newer = plugin("1.1.0", json!({ "title": title, "added": title }));
    let ahead = Instance::still().await;
    ahead.ok(Method::POST, "/plugins", newer.clone()).await;
    empty.ok(Method::POST, "/plugins", newer).await;
    for instance in [&origin, &empty, &ahead] {
        let changed = !std::ptr::eq(instance, &origin);
        let restored = instance.restored(&archive).await;
        assert_eq!(restored["plugins_skipped"], 1, "{restored}");
        let kept = if changed {
            json!(["common.ticket"])
        } else {
            json!([])
        };
        assert_eq!(restored["types_kept"], kept);
        assert_eq!(
            instance.item(&ticket).await["properties"],
            json!({ "title": "one", "earlier": "mine" })
        );
        if changed {
            let fields = instance.definition("common.ticket").await["fields"].clone();
            assert_eq!(sorted_keys(&fields), ["added", "title"]);
        }
    }
}
