#[allow(dead_code)]
mod fake_s3;
mod support;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode, header};
use futures_util::StreamExt;
use marfa_server::app::access::Caller;
use marfa_server::app::{App, housekeeping};
use marfa_server::db::Write;
use marfa_server::http::{control, public};
use marfa_server::settings::registry::{
    BLOB_CLEANUP_ENABLED, BLOB_CLEANUP_GRACE_SECONDS, BLOB_MIN_COPIES,
};
use marfa_server::settings::{Accepted, Environment, Settings};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use tower::ServiceExt;

use fake_s3::{FakeS3, Mode};
use support::{commit_unpublished, remove_unpublished};

struct Instance {
    dir: TempDir,
    app: Arc<App>,
    public: Router,
    control: Router,
    writer: String,
}

struct Reply {
    status: StatusCode,
    body: Value,
    bytes: Vec<u8>,
}

impl Reply {
    fn code(&self) -> &str {
        self.body["error"]["code"].as_str().unwrap_or("")
    }
}

fn settings(dir: &Path, more: &[(&str, &str)]) -> Accepted {
    let database = dir.join("marfa.db");
    let blobs = dir.join("blobs");
    let socket = dir.join("s.sock");
    let mut pairs = vec![
        ("MARFA_DATABASE_PATH", database.to_str().unwrap()),
        ("MARFA_BLOB_PATH", blobs.to_str().unwrap()),
        ("MARFA_CONTROL_SOCKET", socket.to_str().unwrap()),
        ("MARFA_TEST_HOOKS", "true"),
        ("MARFA_RATE_LIMIT_ENABLED", "false"),
    ];
    pairs.extend_from_slice(more);
    Settings::read(Environment::from_pairs(&pairs)).unwrap()
}

fn hash_of(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

async fn send(router: &Router, request: Request<Body>) -> Reply {
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap_or_default()
        .to_vec();
    Reply {
        status,
        body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        bytes,
    }
}

fn pairs(owned: &[(String, String)]) -> Vec<(&str, &str)> {
    owned
        .iter()
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect()
}

async fn closed_endpoint() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    drop(listener);
    endpoint
}

impl Instance {
    async fn start(more: &[(&str, &str)]) -> Instance {
        let dir = TempDir::new().unwrap();
        let app = App::start(settings(dir.path(), more)).await.unwrap();
        app.clock.pause(true);
        let mut instance = Instance {
            public: public(app.clone()),
            control: control(app.clone()),
            app,
            dir,
            writer: String::new(),
        };
        let body = json!({
            "label": "writer",
            "source": "writer",
            "permissions": [],
            "type_permissions": { "*": "write" },
        });
        let minted = instance.call(Method::POST, "/keys", Some(body)).await;
        assert_eq!(minted.status, StatusCode::CREATED);
        instance.writer = minted.body["key"].as_str().unwrap().to_string();
        instance
    }

    async fn call(&self, method: Method, path: &str, body: Option<Value>) -> Reply {
        let request = Request::builder().method(method).uri(path);
        let request = match body {
            Some(body) => request
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string())),
            None => request.body(Body::empty()),
        };
        send(&self.control, request.unwrap()).await
    }

    async fn put(&self, bytes: &[u8]) -> Reply {
        let request = Request::builder()
            .method(Method::POST)
            .uri("/blobs")
            .body(Body::from(bytes.to_vec()))
            .unwrap();
        send(&self.control, request).await
    }

    async fn stored(&self, bytes: &[u8]) -> String {
        let stored = self.put(bytes).await;
        assert_eq!(stored.status, StatusCode::CREATED, "{}", stored.body);
        hash_of(bytes)
    }

    async fn fetch(&self, hash: &str) -> Reply {
        self.call(Method::GET, &format!("/blobs/{hash}"), None)
            .await
    }

    async fn note(&self, body: &str) {
        let request = Request::builder()
            .method(Method::POST)
            .uri("/items")
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::AUTHORIZATION, format!("Bearer {}", self.writer))
            .body(Body::from(
                json!({ "type": "core.note", "properties": { "body": body } }).to_string(),
            ))
            .unwrap();
        let made = send(&self.public, request).await;
        assert!(made.status.is_success(), "{} {}", made.status, made.body);
    }

    async fn run(&self, job: &str) -> Value {
        self.run_ending(job, "succeeded").await
    }

    async fn failed_run(&self, job: &str) -> Value {
        self.run_ending(job, "failed").await
    }

    async fn run_ending(&self, job: &str, outcome: &str) -> Value {
        let run = self
            .call(
                Method::POST,
                &format!("/housekeeping/{job}/run"),
                Some(json!({})),
            )
            .await;
        assert_eq!(run.body["outcome"], outcome, "{}", run.body);
        run.body["result"].clone()
    }

    async fn run_either(&self, job: &str) -> Value {
        let run = self
            .call(
                Method::POST,
                &format!("/housekeeping/{job}/run"),
                Some(json!({})),
            )
            .await;
        run.body["result"].clone()
    }

    async fn inspect(&self, hash: &str) -> Reply {
        let path = format!("/_control/test/blob-stores?hash={hash}");
        self.call(Method::GET, &path, None).await
    }

    async fn copies(&self, hash: &str) -> Vec<Value> {
        let listed = self
            .call(Method::GET, &format!("/blobs/{hash}/copies"), None)
            .await;
        assert_eq!(listed.status, StatusCode::OK, "{}", listed.body);
        listed.body["data"].as_array().unwrap().clone()
    }

    async fn disk(&self) -> String {
        let listed = self.call(Method::GET, "/blobs/stores", None).await;
        let stores = listed.body["data"].as_array().unwrap();
        let disk = stores.iter().find(|store| store["kind"] == "disk").unwrap();
        disk["id"].as_str().unwrap().to_string()
    }

    fn folder(&self) -> PathBuf {
        self.dir.path().join("blobs")
    }

    fn file(&self, hash: &str) -> PathBuf {
        let hex = hash.strip_prefix("sha256:").unwrap();
        self.folder().join(&hex[0..4]).join(hex)
    }

    fn count(&self, sql: &str) -> i64 {
        let file = self.dir.path().join("marfa.db");
        let db = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        db.query_row(sql, [], |row| row.get(0)).unwrap()
    }

    fn arm(&self, fault: &str, arg: Option<&str>) {
        self.app.faults.set(fault, arg).unwrap();
    }

    async fn when_held(&self) {
        let began = Instant::now();
        while began.elapsed() < Duration::from_secs(4) {
            if self.app.faults.list().iter().any(|fault| fault.waiting > 0) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        panic!("nothing was held");
    }
}

#[tokio::test]
async fn start_over_a_missing_or_unmarked_folder_with_recorded_copies_is_refused_and_makes_nothing()
{
    let instance = Instance::start(&[]).await;
    instance.stored(b"a copy the record names").await;
    let folder = instance.folder();
    let marker = folder.join(".marfa-store");
    instance.app.close().await;

    std::fs::remove_file(&marker).unwrap();
    let refused = App::start(settings(instance.dir.path(), &[])).await;
    let message = refused.err().map(|failure| failure.to_string()).unwrap();
    assert!(message.contains(folder.to_str().unwrap()), "{message}");
    assert!(!marker.exists());

    std::fs::remove_dir_all(&folder).unwrap();
    let refused = App::start(settings(instance.dir.path(), &[])).await;
    let message = refused.err().map(|failure| failure.to_string()).unwrap();
    assert!(message.contains(folder.to_str().unwrap()), "{message}");
    assert!(!folder.exists());
}

#[tokio::test]
async fn health_reports_a_blob_folder_holding_another_stores_marker_as_down() {
    let instance = Instance::start(&[]).await;
    let marker = instance.folder().join(".marfa-store");
    let own = std::fs::read_to_string(&marker).unwrap();

    // The witness: with its own marker the folder is ok.
    let before = instance.call(Method::GET, "/health", None).await;
    assert_eq!(before.body["components"]["blob_storage"]["status"], "ok");

    std::fs::write(&marker, "0198a3c2-7d4e-7a11-9c3b-5f2e8d1a6b40").unwrap();
    let after = instance.call(Method::GET, "/health", None).await;
    assert_eq!(
        after.body["components"]["blob_storage"]["status"], "down",
        "{}",
        after.body
    );
    assert_eq!(after.status, StatusCode::SERVICE_UNAVAILABLE);

    std::fs::write(&marker, own).unwrap();
    let back = instance.call(Method::GET, "/health", None).await;
    assert_eq!(back.body["components"]["blob_storage"]["status"], "ok");
}

#[tokio::test]
async fn start_over_a_missing_folder_with_no_recorded_copies_makes_a_fresh_store() {
    let instance = Instance::start(&[]).await;
    instance.app.close().await;
    std::fs::remove_dir_all(instance.folder()).unwrap();
    let again = App::start(settings(instance.dir.path(), &[])).await;
    assert!(again.is_ok());
    assert!(instance.folder().join(".marfa-store").is_file());
}

#[tokio::test]
async fn the_drop_door_refuses_in_order_and_never_leaves_fewer_than_min_copies() {
    let instance = Instance::start(&[]).await;
    let hash = instance.stored(b"the only copy").await;
    let disk = instance.disk().await;
    let missing = hash_of(b"never stored");
    let door = |hash: &str, store: &str| format!("/blobs/{hash}/copies/{store}");

    let malformed = instance
        .call(Method::DELETE, &door("sha256:xyz", "nowhere"), None)
        .await;
    assert_eq!(malformed.status, StatusCode::BAD_REQUEST);

    let queried = instance
        .call(
            Method::DELETE,
            &format!("{}?force=1", door(&hash, &disk)),
            None,
        )
        .await;
    assert_eq!(queried.status, StatusCode::BAD_REQUEST);

    let unknown = instance
        .call(Method::DELETE, &door(&missing, &disk), None)
        .await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    assert_eq!(unknown.code(), "blob_not_found");

    let elsewhere = instance
        .call(Method::DELETE, &door(&hash, "nowhere"), None)
        .await;
    assert_eq!(elsewhere.status, StatusCode::NOT_FOUND);
    assert_eq!(elsewhere.code(), "blob_copy_not_found");

    let last = instance
        .call(Method::DELETE, &door(&hash, &disk), None)
        .await;
    assert_eq!(last.status, StatusCode::CONFLICT);
    assert_eq!(last.code(), "copies_below_minimum");
    assert_eq!(last.body["error"]["details"]["live"], 1);
    assert_eq!(last.body["error"]["details"]["min_copies"], 1);

    assert!(instance.file(&hash).is_file());
    assert_eq!(instance.copies(&hash).await.len(), 1);
    assert_eq!(
        instance.count("SELECT count(*) FROM blob_pending_deletions"),
        0
    );
}

#[tokio::test]
async fn integrity_strikes_an_altered_copy_and_a_deleted_one_and_keeps_an_intact_one() {
    let instance = Instance::start(&[]).await;
    let altered = instance.stored(b"altered on disk").await;
    let deleted = instance.stored(b"deleted from disk").await;
    let intact = instance.stored(b"left alone").await;
    std::fs::write(instance.file(&altered), b"altered on disk!").unwrap();
    std::fs::remove_file(instance.file(&deleted)).unwrap();

    let result = instance.run("blob-integrity").await;
    assert_eq!(result["verified"], 1, "{result}");
    assert_eq!(result["struck"], 2, "{result}");
    assert_eq!(result["unreachable"], 0, "{result}");

    assert!(instance.copies(&altered).await.is_empty());
    assert!(instance.copies(&deleted).await.is_empty());
    let kept = instance.copies(&intact).await;
    assert!(kept[0]["verified_at"].is_string());
    assert_eq!(
        std::fs::read(instance.file(&altered)).unwrap(),
        b"altered on disk!"
    );
    assert_eq!(instance.count("SELECT count(*) FROM blob_damaged_kept"), 1);
    assert!(instance.file(&intact).is_file());
    assert_eq!(
        instance.count(
            "SELECT count(*) FROM audit_log WHERE action = 'blob.copy_struck' \
             AND json_extract(details, '$.kind') = 'disk'"
        ),
        2
    );
    assert_eq!(
        instance.count("SELECT count(*) FROM blob_pending_deletions"),
        0
    );
    assert_eq!(instance.fetch(&altered).await.status, StatusCode::NOT_FOUND);
    assert_eq!(instance.fetch(&intact).await.bytes, b"left alone");
}

#[tokio::test]
async fn a_blob_fault_changes_what_the_disk_reads_and_never_what_it_holds() {
    let instance = Instance::start(&[]).await;
    let lost = instance.stored(b"read as absent").await;
    let damaged = instance.stored(b"read with a changed first byte").await;
    instance.arm("lose:blob", Some(&lost));
    instance.arm("damage:blob", Some(&damaged));

    for hash in [&lost, &damaged] {
        let seen = instance.inspect(hash).await;
        assert_eq!(seen.status, StatusCode::OK, "{}", seen.body);
        assert_eq!(seen.body["stores"][0]["kind"], "disk");
        assert_eq!(seen.body["stores"][0]["holds"], true);
        assert_eq!(seen.body["stores"][0]["intact"], true);
        assert_eq!(seen.body["spool"], json!([]));
    }
    let read = instance.fetch(&damaged).await;
    assert_eq!(read.bytes.len(), 30);
    assert_eq!(read.bytes[0], b'r' ^ 0xff);
    assert_eq!(&read.bytes[1..], &b"read with a changed first byte"[1..]);

    let result = instance.run("blob-integrity").await;
    assert_eq!(result["struck"], 2, "{result}");
    for (hash, kept) in [(&lost, false), (&damaged, true)] {
        assert!(instance.copies(hash).await.is_empty());
        assert_eq!(
            instance.inspect(hash).await.body["stores"][0]["holds"],
            kept
        );
    }
    let bare = instance
        .inspect(lost.strip_prefix("sha256:").unwrap())
        .await;
    assert_eq!(bare.status, StatusCode::BAD_REQUEST);
    assert_eq!(bare.code(), "validation_error");
}

#[tokio::test]
async fn a_folder_gone_while_running_is_unreachable_strikes_nothing_and_reads_answer_503() {
    let instance = Instance::start(&[]).await;
    let hash = instance.stored(b"kept while the folder is away").await;
    let away = instance.dir.path().join("away");
    std::fs::rename(instance.folder(), &away).unwrap();

    let result = instance.run("blob-integrity").await;
    assert_eq!(result["struck"], 0, "{result}");
    assert_eq!(result["unreachable"], 1, "{result}");
    assert_eq!(instance.copies(&hash).await.len(), 1);

    let read = instance.fetch(&hash).await;
    assert_eq!(read.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(read.code(), "blob_store_unavailable");

    std::fs::rename(&away, instance.folder()).unwrap();
    assert_eq!(
        instance.fetch(&hash).await.bytes,
        b"kept while the folder is away"
    );
}

#[tokio::test]
async fn a_blob_held_only_by_a_detached_store_answers_503_and_an_unknown_one_404() {
    let instance = Instance::start(&[]).await;
    let hash = instance.stored(b"left in a folder no longer named").await;
    instance.app.close().await;
    let elsewhere = instance.dir.path().join("elsewhere");
    let app = App::start(settings(
        instance.dir.path(),
        &[("MARFA_BLOB_PATH", elsewhere.to_str().unwrap())],
    ))
    .await
    .unwrap();
    let moved = Instance {
        public: public(app.clone()),
        control: control(app.clone()),
        app,
        dir: TempDir::new().unwrap(),
        writer: String::new(),
    };

    let copies = moved.copies(&hash).await;
    assert_eq!(copies.len(), 1);
    assert_eq!(copies[0]["detached"], true);
    let read = moved.fetch(&hash).await;
    assert_eq!(
        read.status,
        StatusCode::SERVICE_UNAVAILABLE,
        "{}",
        read.body
    );
    assert_eq!(read.code(), "blob_store_unavailable");

    let unknown = moved.fetch(&hash_of(b"never stored")).await;
    assert_eq!(unknown.status, StatusCode::NOT_FOUND);
    assert_eq!(unknown.code(), "blob_not_found");
}

#[tokio::test]
async fn the_orphan_job_keeps_what_settings_committed_before_they_are_live_keep() {
    let mut purged = Vec::new();
    for (key, value) in [
        ("blob_cleanup_grace_seconds", "86400"),
        ("blob_cleanup_enabled", "false"),
    ] {
        let instance = Instance::start(&[("MARFA_BLOB_CLEANUP_GRACE_SECONDS", "0")]).await;
        let orphan = instance.stored(b"nothing names this").await;
        let first = instance.run("blob-orphans").await;
        assert_eq!(first["purged"], 0, "{first}");

        let faults = &instance.app.faults;
        faults.set("hold:write", Some("blob.purge")).unwrap();
        let app = instance.app.clone();
        let run = tokio::spawn(async move {
            housekeeping::run_now(&app, &Caller::Server, "blob-orphans").await
        });
        instance.when_held().await;
        commit_unpublished(&instance.app, key, value).await;
        let live = instance.app.settings.live();
        assert_eq!(live.get(BLOB_CLEANUP_GRACE_SECONDS), 0);
        assert!(live.get(BLOB_CLEANUP_ENABLED));
        faults.clear(Some("hold:write"));
        let second = run.await.unwrap().unwrap();
        assert_eq!(second.outcome, "succeeded", "{:?}", second.error);
        purged.push((
            key,
            second.result.unwrap()["purged"].clone(),
            instance.file(&orphan).is_file(),
        ));
    }
    let kept = [
        ("blob_cleanup_grace_seconds", json!(0), true),
        ("blob_cleanup_enabled", json!(0), true),
    ];
    assert_eq!(purged, kept);
}

#[tokio::test]
async fn the_orphan_job_ends_in_error_and_purges_nothing_while_its_settings_do_not_read() {
    for key in ["blob_cleanup_grace_seconds", "blob_cleanup_enabled"] {
        let instance = Instance::start(&[("MARFA_BLOB_CLEANUP_GRACE_SECONDS", "0")]).await;
        let orphan = instance.stored(b"nothing names this").await;
        let first = instance.run("blob-orphans").await;
        assert_eq!(first["purged"], 0, "{first}");

        commit_unpublished(&instance.app, key, "soon").await;
        let ended = housekeeping::run_now(&instance.app, &Caller::Server, "blob-orphans")
            .await
            .unwrap();
        assert_eq!(ended.outcome, "failed", "{key}");
        assert!(ended.error.unwrap().contains(key), "{key}");
        assert!(instance.file(&orphan).is_file(), "{key}");

        remove_unpublished(&instance.app, key).await;
        let purged = instance.run("blob-orphans").await;
        assert_eq!(purged["purged"], 1, "{key}: {purged}");
        assert!(!instance.file(&orphan).is_file(), "{key}");
    }
}

#[tokio::test]
async fn the_orphan_job_reports_then_purges_after_the_grace_and_keeps_what_an_item_names() {
    let instance = Instance::start(&[("MARFA_BLOB_CLEANUP_GRACE_SECONDS", "1")]).await;
    let orphan = instance.stored(b"nothing names this").await;
    let named = instance.stored(b"an item names this").await;
    instance.note(&format!("see {named}")).await;

    let first = instance.run("blob-orphans").await;
    assert_eq!(first["purged"], 0, "{first}");
    let listed = instance.call(Method::GET, "/blobs/orphans", None).await;
    let hashes: Vec<&str> = listed.body["data"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|orphan| orphan["hash"].as_str())
        .collect();
    assert!(hashes.contains(&orphan.as_str()), "{}", listed.body);

    instance.app.clock.advance(1_001).unwrap();
    let second = instance.run("blob-orphans").await;
    assert_eq!(second["purged"], 1, "{second}");
    assert!(!instance.file(&orphan).exists());
    assert_eq!(instance.fetch(&orphan).await.status, StatusCode::NOT_FOUND);
    assert!(instance.file(&named).is_file());
    assert_eq!(instance.fetch(&named).await.bytes, b"an item names this");
    assert_eq!(
        instance.count("SELECT count(*) FROM audit_log WHERE action = 'blob.purge'"),
        1
    );
    assert_eq!(
        instance.count("SELECT count(*) FROM blob_pending_deletions"),
        0
    );
}

#[tokio::test]
async fn at_a_grace_of_zero_the_run_after_a_report_purges_within_the_same_millisecond() {
    let instance = Instance::start(&[("MARFA_BLOB_CLEANUP_GRACE_SECONDS", "0")]).await;
    let hash = instance.stored(b"reported and purged at one instant").await;

    let first = instance.run("blob-orphans").await;
    assert_eq!(first["purged"], 0, "{first}");
    let second = instance.run("blob-orphans").await;
    assert_eq!(second["purged"], 1, "{second}");
    assert_eq!(instance.fetch(&hash).await.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_purge_cut_short_leaves_its_deletion_queued_and_the_next_run_finishes_it() {
    let instance = Instance::start(&[("MARFA_BLOB_CLEANUP_GRACE_SECONDS", "0")]).await;
    let hash = instance.stored(b"purged in two runs").await;
    instance.run("blob-orphans").await;
    instance.app.clock.advance(1).unwrap();
    instance.arm("fail:blob-delete", None);

    let cut = instance.run("blob-orphans").await;
    assert_eq!(cut["purged"], 1, "{cut}");
    assert_eq!(instance.fetch(&hash).await.status, StatusCode::NOT_FOUND);
    assert!(instance.file(&hash).is_file());
    assert_eq!(
        instance.count(
            "SELECT count(*) FROM blob_pending_deletions WHERE attempts = 1 \
             AND last_error IS NOT NULL"
        ),
        1
    );

    let finished = instance.run("blob-orphans").await;
    assert_eq!(finished["purged"], 0, "{finished}");
    assert!(!instance.file(&hash).exists());
    assert_eq!(
        instance.count("SELECT count(*) FROM blob_pending_deletions"),
        0
    );
}

#[tokio::test]
async fn an_upload_waits_on_a_late_deletion_of_its_bytes_and_answers_503_until_it_ends() {
    let instance = Instance::start(&[("MARFA_BLOB_CLEANUP_GRACE_SECONDS", "0")]).await;
    let bytes = b"deleted, then uploaded again".to_vec();
    let hash = instance.stored(&bytes).await;
    instance.run("blob-orphans").await;
    instance.app.clock.advance(1).unwrap();
    instance.arm("fail:blob-delete", None);
    instance.run("blob-orphans").await;
    assert!(instance.file(&hash).is_file());

    instance.arm("store-check-deadline", Some("200"));
    instance.arm("hold:blob-delete", None);
    instance.run("blob-orphans").await;
    instance.when_held().await;
    let unfinished = instance.put(&bytes).await;
    assert_eq!(unfinished.status, StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(unfinished.code(), "blob_store_unavailable");

    instance.app.faults.clear(Some("hold:blob-delete"));
    let began = Instant::now();
    while instance.file(&hash).exists() && began.elapsed() < Duration::from_secs(4) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let landed = instance.put(&bytes).await;
    assert_eq!(landed.status, StatusCode::CREATED, "{}", landed.body);
    assert_eq!(instance.fetch(&hash).await.bytes, bytes);
    assert!(instance.file(&hash).is_file());
    assert_eq!(
        instance.count("SELECT count(*) FROM blob_pending_deletions"),
        0
    );
}

#[tokio::test]
async fn an_upload_whose_record_is_refused_has_its_file_deleted_by_the_next_clean_up() {
    let instance = Instance::start(&[]).await;
    let bytes = b"placed, then its record refused".to_vec();
    let hash = hash_of(&bytes);
    instance.arm("fail:commit", Some("blob.upload"));
    let refused = instance.put(&bytes).await;
    assert!(refused.status.is_server_error(), "{}", refused.body);
    assert!(instance.file(&hash).is_file());

    instance.run("blob-orphans").await;
    assert!(!instance.file(&hash).exists());
    assert_eq!(
        instance.count("SELECT count(*) FROM blob_pending_deletions"),
        0
    );
}

#[tokio::test]
async fn an_upload_cut_off_between_its_file_and_its_record_is_deleted_after_a_restart() {
    let instance = Instance::start(&[]).await;
    let bytes = b"placed, then the server stopped".to_vec();
    let hash = hash_of(&bytes);
    instance.arm("hold:write", Some("blob.upload"));
    let router = instance.control.clone();
    let upload = bytes.clone();
    tokio::spawn(async move {
        let request = Request::builder()
            .method(Method::POST)
            .uri("/blobs")
            .body(Body::from(upload))
            .unwrap();
        send(&router, request).await
    });
    instance.when_held().await;
    assert!(instance.file(&hash).is_file());

    instance.app.close().await;
    let restarted = App::start(settings(instance.dir.path(), &[]))
        .await
        .unwrap();
    let run = control(restarted)
        .oneshot(
            Request::builder()
                .method(Method::POST)
                .uri("/housekeeping/blob-orphans/run")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(run.status(), StatusCode::OK);
    assert!(!instance.file(&hash).exists());
    assert_eq!(
        instance.count("SELECT count(*) FROM blob_pending_deletions"),
        0
    );
}

#[tokio::test]
async fn a_clean_up_waits_for_an_upload_of_the_same_bytes_and_keeps_its_file() {
    let instance = Instance::start(&[]).await;
    let bytes = b"refused once, then uploaded again".to_vec();
    let hash = hash_of(&bytes);
    instance.arm("fail:commit", Some("blob.upload"));
    instance.put(&bytes).await;
    instance.app.faults.clear(Some("fail:commit"));

    instance.arm("hold:write", Some("blob.upload"));
    let landing = async {
        let landed = instance.put(&bytes).await;
        assert_eq!(landed.status, StatusCode::CREATED, "{}", landed.body);
    };
    let cleaning = async {
        instance.when_held().await;
        let control = instance.control.clone();
        let run = tokio::spawn(async move {
            let request = Request::builder()
                .method(Method::POST)
                .uri("/housekeeping/blob-orphans/run")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .unwrap();
            send(&control, request).await
        });
        settle().await;
        instance.app.faults.clear(Some("hold:write"));
        let run = run.await.unwrap();
        assert_eq!(run.body["outcome"], "succeeded", "{}", run.body);
    };
    tokio::join!(landing, cleaning);

    assert!(instance.file(&hash).is_file());
    let fetched = instance.fetch(&hash).await;
    assert_eq!(fetched.status, StatusCode::OK, "{}", fetched.body);
    assert_eq!(fetched.bytes, bytes);
    assert_eq!(
        instance.count("SELECT count(*) FROM blob_pending_deletions"),
        0
    );
}

const BUCKET: &str = "marfa";

fn objects_of(prefix: &str, hash: &str) -> String {
    format!(
        "/{BUCKET}/{prefix}/blobs/{}",
        hash.strip_prefix("sha256:").unwrap()
    )
}

fn object_key(s3: &FakeS3, prefix: &str, hash: &str) -> String {
    let keys = s3.objects_under(&objects_of(prefix, hash));
    assert_eq!(keys.len(), 1, "{keys:?}");
    keys[0].clone()
}

fn marker_key(prefix: &str) -> String {
    format!("/{BUCKET}/{prefix}/blobs/.marfa-store")
}

impl Instance {
    async fn phase(&self, transfer: &str) -> String {
        let request = Request::builder()
            .uri(format!("/transfers/{transfer}"))
            .header(header::AUTHORIZATION, format!("Bearer {}", self.writer))
            .body(Body::empty());
        let read = send(&self.public, request.unwrap()).await;
        read.body["phase"].as_str().unwrap().to_string()
    }

    async fn name_bucket(&self, s3: &FakeS3, prefix: &str) {
        let settings: serde_json::Map<String, Value> = s3
            .settings(BUCKET, prefix)
            .into_iter()
            .filter(|(name, _)| name != "MARFA_ALLOW_PRIVATE_ADDRESSES")
            .map(|(name, value)| {
                let key = name.strip_prefix("MARFA_").unwrap().to_lowercase();
                (key, Value::String(value))
            })
            .collect();
        let named = self
            .call(Method::PATCH, "/config", Some(Value::Object(settings)))
            .await;
        assert_eq!(named.status, StatusCode::OK, "{}", named.body);
    }

    async fn until_doubted_after(&self, fault: &str) {
        let began = Instant::now();
        loop {
            let fired = self
                .app
                .faults
                .list()
                .iter()
                .any(|listed| listed.name == fault && listed.fired > 0);
            if fired && !self.app.blobs.settled() {
                return;
            }
            assert!(began.elapsed() < Duration::from_secs(10), "{fault}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    async fn until_trouble_is(&self, trouble: bool) {
        let began = Instant::now();
        while self.app.blobs.trouble().is_some() != trouble {
            assert!(began.elapsed() < Duration::from_secs(20), "{trouble}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    async fn replicated(&self, s3: &FakeS3, bytes: &[u8]) -> String {
        let hash = self.stored(bytes).await;
        self.run("blob-replicate").await;
        object_key(s3, "blobs", &hash);
        assert_eq!(self.copies(&hash).await.len(), 2);
        hash
    }
}

#[tokio::test]
async fn an_object_store_that_answers_404_everywhere_has_nothing_struck() {
    let s3 = FakeS3::start().await;
    let env = s3.settings(BUCKET, "blobs");
    let instance = Instance::start(&pairs(&env)).await;
    let hash = instance.replicated(&s3, b"kept in two stores").await;

    s3.set_mode(Mode::AllNotFound);
    let result = instance.run("blob-integrity").await;
    assert_eq!(result["struck"], 0, "{result}");
    assert_eq!(result["unreachable"], 1, "{result}");
    assert_eq!(instance.copies(&hash).await.len(), 2);

    s3.set_mode(Mode::Normal);
    let marker = s3.object(&marker_key("blobs")).unwrap();
    s3.put_object(
        &marker_key("blobs"),
        uuid::Uuid::now_v7().to_string().as_bytes(),
    );
    s3.remove_object(&object_key(&s3, "blobs", &hash));
    let result = instance.run("blob-integrity").await;
    assert_eq!(result["struck"], 0, "{result}");
    assert_eq!(result["unreachable"], 1, "{result}");
    assert_eq!(instance.copies(&hash).await.len(), 2);

    // The witness: the store answering as itself has its missing copy struck.
    s3.put_object(&marker_key("blobs"), &marker);
    let result = instance.run("blob-integrity").await;
    assert_eq!(result["struck"], 1, "{result}");
    let copies = instance.copies(&hash).await;
    assert_eq!(copies.len(), 1);
    assert_eq!(copies[0]["kind"], "disk");
}

#[tokio::test]
async fn a_start_falls_back_to_the_recorded_object_store_when_it_is_not_reached_and_reports_one_that_refuses()
 {
    let s3 = FakeS3::start().await;
    let env = s3.settings(BUCKET, "blobs");
    let instance = Instance::start(&pairs(&env)).await;
    instance
        .replicated(&s3, b"a copy in the object store")
        .await;
    instance.app.close().await;

    s3.set_mode(Mode::AllNotFound);
    let refusing = App::start(settings(instance.dir.path(), &pairs(&env)))
        .await
        .map_err(|failure| failure.to_string())
        .unwrap();
    let trouble = refusing.blobs.trouble().unwrap();
    assert!(trouble.contains("s3://marfa/blobs"), "{trouble}");
    assert!(refusing.blobs.s3().is_none());
    refusing.close().await;

    let mut closed = env.clone();
    closed[2].1 = closed_endpoint().await;
    let again = App::start(settings(instance.dir.path(), &pairs(&closed)))
        .await
        .map_err(|failure| failure.to_string())
        .unwrap();
    assert!(again.blobs.trouble().is_none());
    assert!(again.blobs.s3().is_some());
}

#[tokio::test]
async fn a_start_whose_object_store_never_answered_serves_from_the_disk_and_reports_it() {
    let dir = TempDir::new().unwrap();
    let endpoint = closed_endpoint().await;
    let env = [
        ("MARFA_ALLOW_PRIVATE_ADDRESSES", "true"),
        ("MARFA_OBJECT_STORE_BUCKET", BUCKET),
        ("MARFA_OBJECT_STORE_ENDPOINT", endpoint.as_str()),
        ("MARFA_OBJECT_STORE_ACCESS_KEY_ID", "test-key"),
        ("MARFA_OBJECT_STORE_SECRET_ACCESS_KEY", "test-secret"),
    ];
    let app = App::start(settings(dir.path(), &env))
        .await
        .map_err(|failure| failure.to_string())
        .unwrap();
    let trouble = app.blobs.trouble().unwrap();
    assert!(trouble.contains("did not answer"), "{trouble}");
    assert!(app.blobs.s3().is_none() && !app.blobs.replicates());
}

#[tokio::test]
async fn a_missing_folder_is_filled_only_from_an_object_store_the_server_kept_copies_in() {
    let s3 = FakeS3::start().await;
    let env = s3.settings(BUCKET, "blobs");
    let instance = Instance::start(&pairs(&env)).await;
    let hash = instance.replicated(&s3, b"rebuilt from the bucket").await;
    instance.app.close().await;
    let folder = instance.folder();
    std::fs::remove_dir_all(&folder).unwrap();

    let fresh = s3.settings(BUCKET, "elsewhere");
    let refused = App::start(settings(instance.dir.path(), &pairs(&fresh))).await;
    let message = refused.err().map(|failure| failure.to_string()).unwrap();
    assert!(message.contains(folder.to_str().unwrap()), "{message}");
    assert!(!folder.exists());
    assert!(s3.object(&marker_key("elsewhere")).is_none());

    let mut closed = env.clone();
    closed[2].1 = closed_endpoint().await;
    let refused = App::start(settings(instance.dir.path(), &pairs(&closed))).await;
    let message = refused.err().map(|failure| failure.to_string()).unwrap();
    assert!(message.contains(folder.to_str().unwrap()), "{message}");
    assert!(!folder.exists());

    let rebuilt = App::start(settings(instance.dir.path(), &pairs(&env)))
        .await
        .map_err(|failure| failure.to_string())
        .unwrap();
    rebuilt.clock.pause(true);
    let control = control(rebuilt.clone());
    let run = |job: &'static str| {
        let control = control.clone();
        async move {
            let request = Request::builder()
                .method(Method::POST)
                .uri(format!("/housekeeping/{job}/run"))
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from("{}"))
                .unwrap();
            send(&control, request).await
        }
    };
    assert_eq!(run("blob-replicate").await.body["result"]["copied"], 1);
    let request = Request::builder()
        .uri(format!("/blobs/{hash}"))
        .body(Body::empty())
        .unwrap();
    let fetched = send(&control, request).await;
    assert_eq!(fetched.status, StatusCode::OK);
    assert_eq!(fetched.bytes, b"rebuilt from the bucket");
    assert!(instance.file(&hash).is_file());
}

#[tokio::test]
async fn a_head_asks_the_object_store_and_reads_no_bytes() {
    let s3 = FakeS3::start().await;
    let env = s3.settings(BUCKET, "blobs");
    let instance = Instance::start(&pairs(&env)).await;
    let hash = instance
        .replicated(&s3, b"held only by the object store")
        .await;
    std::fs::remove_file(instance.file(&hash)).unwrap();
    assert_eq!(instance.run("blob-integrity").await["struck"], 1);
    let key = object_key(&s3, "blobs", &hash);
    let before = s3.requests(&Method::GET, &key);

    let headed = instance
        .call(Method::HEAD, &format!("/blobs/{hash}"), None)
        .await;
    assert_eq!(headed.status, StatusCode::OK);
    assert_eq!(s3.requests(&Method::GET, &key), before);
    assert!(s3.requests(&Method::HEAD, &key) > 0);

    s3.remove_object(&key);
    let headed = instance
        .call(Method::HEAD, &format!("/blobs/{hash}"), None)
        .await;
    assert_eq!(headed.status, StatusCode::SERVICE_UNAVAILABLE);
    let fetched = instance.fetch(&hash).await;
    assert_eq!(fetched.status, StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn a_blob_that_never_copies_does_not_hold_back_the_others() {
    let s3 = FakeS3::start().await;
    let mut env = s3.settings(BUCKET, "blobs");
    env.push((
        "MARFA_TEST_TUNING".to_string(),
        "blob_replicate_batch=1".to_string(),
    ));
    let instance = Instance::start(&pairs(&env)).await;
    let stuck = b"refused by the object store";
    s3.refuse_writes(&objects_of("blobs", &hash_of(stuck)));
    instance.stored(stuck).await;
    instance.app.clock.advance(5).unwrap();
    let other = instance.stored(b"copied all the same").await;

    // The batch is one blob and the stuck one yields to the other, so by the third run only
    // the stuck file is left, and that run copies nothing.
    for _ in 0..2 {
        instance.run_either("blob-replicate").await;
    }
    let last = instance.failed_run("blob-replicate").await;
    assert_eq!(last["copied"], 0, "{last}");
    assert_eq!(last["remaining"], 1, "{last}");
    assert_eq!(instance.copies(&other).await.len(), 2);
    assert_eq!(instance.copies(&hash_of(stuck)).await.len(), 1);
}

#[tokio::test]
async fn a_copy_the_object_store_refuses_ends_the_run_as_failed_naming_the_store_and_no_address() {
    let s3 = FakeS3::start().await;
    let env = s3.settings(BUCKET, "blobs");
    let instance = Instance::start(&pairs(&env)).await;
    let bytes = b"refused by the object store, and told plainly";
    s3.refuse_writes(&objects_of("blobs", &hash_of(bytes)));
    instance.stored(bytes).await;

    let run = instance
        .call(
            Method::POST,
            "/housekeeping/blob-replicate/run",
            Some(json!({})),
        )
        .await;
    assert_eq!(run.body["outcome"], "failed", "{}", run.body);
    assert_eq!(run.body["result"]["copied"], 0, "{}", run.body);
    assert_eq!(run.body["result"]["remaining"], 1, "{}", run.body);
    let error = run.body["error"].as_str().unwrap();
    assert!(
        error.starts_with("The object store did not take a copy: "),
        "{error}"
    );
    assert!(
        !error.contains("127.0.0.1") && !error.contains("http"),
        "{error}"
    );

    // One refused file is told as files waiting, never as a store that is not taking copies.
    let attention = instance.call(Method::GET, "/attention", None).await;
    let told: Vec<&Value> = attention.body["data"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|concern| concern["kind"] == "backup")
        .collect();
    assert_eq!(told.len(), 1, "{}", attention.body);
    assert_eq!(told[0]["reference"], "store");
    assert_eq!(
        told[0]["title"],
        "Files are waiting for their copy in the object store"
    );
    let description = told[0]["description"].as_str().unwrap();
    assert!(
        description.starts_with("The object store did not take a copy: ")
            && description.ends_with("1 file waits for its second copy."),
        "{description}"
    );

    // The witness: the same run once the store takes writes copies the file and ends ok.
    s3.allow_writes();
    let run = instance.run("blob-replicate").await;
    assert_eq!(run["copied"], 1, "{run}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_object_store_body_that_outlasts_thirty_seconds_arrives_whole() {
    let s3 = FakeS3::start().await;
    let env = s3.settings(BUCKET, "blobs");
    let instance = Instance::start(&pairs(&env)).await;
    let bytes: Vec<u8> = (0..65_536u32).map(|at| (at % 251) as u8).collect();
    let hash = instance.replicated(&s3, &bytes).await;
    std::fs::remove_file(instance.file(&hash)).unwrap();
    assert_eq!(instance.run("blob-integrity").await["struck"], 1);

    s3.set_mode(Mode::Trickle(33));
    let began = Instant::now();
    let fetched = instance.fetch(&hash).await;
    assert_eq!(fetched.status, StatusCode::OK);
    assert!(began.elapsed() > Duration::from_secs(30));
    assert_eq!(fetched.bytes.len(), bytes.len());
    assert!(fetched.bytes == bytes);
}

#[tokio::test]
async fn a_deletion_that_lands_after_the_server_gave_it_up_leaves_the_copy_made_since() {
    let s3 = FakeS3::start().await;
    let env = s3.settings(BUCKET, "blobs");
    let instance = Instance::start(&pairs(&env)).await;
    let bytes = b"copied again while an old deletion is out".to_vec();
    let hash = instance.replicated(&s3, &bytes).await;
    let store = instance
        .copies(&hash)
        .await
        .iter()
        .find(|copy| copy["kind"] == "s3")
        .map(|copy| copy["store_id"].as_str().unwrap().to_string())
        .unwrap();

    instance.arm("store-check-deadline", Some("200"));
    let release = s3.delay_next_delete();
    let dropped = instance
        .call(
            Method::DELETE,
            &format!("/blobs/{hash}/copies/{store}"),
            None,
        )
        .await;
    assert_eq!(dropped.status, StatusCode::OK, "{}", dropped.body);
    let began = Instant::now();
    loop {
        let run = instance.run_either("blob-replicate").await;
        if run["copied"] == 1 {
            break;
        }
        assert!(began.elapsed() < Duration::from_secs(10), "{run}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(instance.copies(&hash).await.len(), 2);

    release.notify_one();
    let began = Instant::now();
    while s3.late_deletes_landed() == 0 {
        assert!(
            began.elapsed() < Duration::from_secs(4),
            "the deletion never landed"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // The late deletion took the object it named, and only that one.
    object_key(&s3, "blobs", &hash);
    instance.app.faults.clear(Some("store-check-deadline"));
    let checked = instance.run("blob-integrity").await;
    assert_eq!(checked["struck"], 0, "{checked}");
    assert_eq!(instance.copies(&hash).await.len(), 2);
    std::fs::remove_file(instance.file(&hash)).unwrap();
    let fetched = instance.fetch(&hash).await;
    assert_eq!(fetched.status, StatusCode::OK, "{}", fetched.body);
    assert_eq!(fetched.bytes, bytes);
}

#[tokio::test]
async fn an_object_store_that_stops_answering_as_itself_mid_run_has_nothing_more_struck() {
    let s3 = FakeS3::start().await;
    let env = s3.settings(BUCKET, "blobs");
    let instance = Instance::start(&pairs(&env)).await;
    let mut hashes = [
        instance.replicated(&s3, b"one copy truly gone").await,
        instance.replicated(&s3, b"one copy still there").await,
    ];
    hashes.sort();
    let (gone, kept) = (hashes[0].clone(), hashes[1].clone());
    s3.remove_object(&object_key(&s3, "blobs", &gone));

    s3.set_mode(Mode::NotFoundAfterMarkers(2));
    let result = instance.run("blob-integrity").await;
    assert_eq!(result["struck"], 1, "{result}");
    assert_eq!(result["unreachable"], 1, "{result}");
    assert_eq!(instance.copies(&gone).await.len(), 1);
    assert_eq!(instance.copies(&kept).await.len(), 2);

    // The witness: once the store answers as itself again, the copy that is there is kept.
    s3.set_mode(Mode::Normal);
    let result = instance.run("blob-integrity").await;
    assert_eq!(result["struck"], 0, "{result}");
    assert_eq!(instance.copies(&kept).await.len(), 2);
}

#[tokio::test]
async fn the_drop_door_holds_to_a_minimum_committed_before_it_is_live() {
    let s3 = FakeS3::start().await;
    let env = s3.settings(BUCKET, "blobs");
    let instance = Instance::start(&pairs(&env)).await;
    let hash = instance.stored(b"two copies, and a minimum of two").await;
    let run = instance.run("blob-replicate").await;
    assert_eq!(run["copied"], 1, "{run}");
    let disk = instance.disk().await;

    let faults = &instance.app.faults;
    faults.set("hold:write", Some("blob.copy_dropped")).unwrap();
    let door = format!("/blobs/{hash}/copies/{disk}");
    let router = instance.control.clone();
    let request = Request::builder().method(Method::DELETE).uri(&door);
    let request = request.body(Body::empty()).unwrap();
    let drop = tokio::spawn(async move { send(&router, request).await });
    instance.when_held().await;
    commit_unpublished(&instance.app, "blob_min_copies", "2").await;
    assert_eq!(instance.app.settings.live().get(BLOB_MIN_COPIES), 1);
    faults.clear(Some("hold:write"));
    let dropped = drop.await.unwrap();
    assert_eq!(dropped.status, StatusCode::CONFLICT, "{}", dropped.body);
    assert_eq!(dropped.code(), "copies_below_minimum");
    assert_eq!(instance.copies(&hash).await.len(), 2);
    assert!(instance.file(&hash).is_file());
}

#[tokio::test]
async fn the_drop_door_refuses_while_the_minimum_does_not_read() {
    let s3 = FakeS3::start().await;
    let env = s3.settings(BUCKET, "blobs");
    let instance = Instance::start(&pairs(&env)).await;
    let hash = instance
        .stored(b"two copies, and a minimum that does not read")
        .await;
    let run = instance.run("blob-replicate").await;
    assert_eq!(run["copied"], 1, "{run}");
    let door = format!("/blobs/{hash}/copies/{}", instance.disk().await);

    commit_unpublished(&instance.app, "blob_min_copies", "many").await;
    let refused = instance.call(Method::DELETE, &door, None).await;
    assert_eq!(
        refused.status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "{}",
        refused.body
    );
    remove_unpublished(&instance.app, "blob_min_copies").await;

    let faults = &instance.app.faults;
    faults.set("hold:write", Some("blob.copy_dropped")).unwrap();
    let router = instance.control.clone();
    let request = Request::builder().method(Method::DELETE).uri(&door);
    let request = request.body(Body::empty()).unwrap();
    let drop = tokio::spawn(async move { send(&router, request).await });
    instance.when_held().await;
    commit_unpublished(&instance.app, "blob_min_copies", "many").await;
    faults.clear(Some("hold:write"));
    let refused = drop.await.unwrap();
    assert_eq!(
        refused.status,
        StatusCode::INTERNAL_SERVER_ERROR,
        "{}",
        refused.body
    );
    assert_eq!(instance.copies(&hash).await.len(), 2);
    assert!(instance.file(&hash).is_file());

    remove_unpublished(&instance.app, "blob_min_copies").await;
    let dropped = instance.call(Method::DELETE, &door, None).await;
    assert_eq!(dropped.status, StatusCode::OK, "{}", dropped.body);
    assert_eq!(instance.copies(&hash).await.len(), 1);
}

#[tokio::test]
async fn an_object_store_reaching_another_bucket_takes_no_copy_and_the_blob_survives() {
    let s3 = FakeS3::start().await;
    let env = s3.settings(BUCKET, "blobs");
    let instance = Instance::start(&pairs(&env)).await;
    let bytes = b"replicated while the endpoint reached another bucket".to_vec();
    let hash = instance.stored(&bytes).await;
    let disk = instance.disk().await;
    let door = format!("/blobs/{hash}/copies/{disk}");

    s3.swap_buckets();
    let run = instance.failed_run("blob-replicate").await;
    assert_eq!(run["copied"], 0, "{run}");
    assert_eq!(instance.copies(&hash).await.len(), 1);
    let dropped = instance.call(Method::DELETE, &door, None).await;
    assert_eq!(dropped.status, StatusCode::CONFLICT, "{}", dropped.body);
    assert_eq!(dropped.code(), "copies_below_minimum");

    s3.swap_buckets();
    let checked = instance.run("blob-integrity").await;
    assert_eq!(checked["struck"], 0, "{checked}");
    assert!(instance.file(&hash).is_file());
    let fetched = instance.fetch(&hash).await;
    assert_eq!(fetched.status, StatusCode::OK, "{}", fetched.body);
    assert_eq!(fetched.bytes, bytes);

    // The witness: the store answering as itself takes the copy.
    let run = instance.run("blob-replicate").await;
    assert_eq!(run["copied"], 1, "{run}");
    object_key(&s3, "blobs", &hash);
    assert_eq!(instance.copies(&hash).await.len(), 2);
}

#[tokio::test]
async fn only_an_answer_about_the_marker_says_or_unsays_that_the_bucket_lost_it() {
    let s3 = FakeS3::start().await;
    let env = s3.settings(BUCKET, "blobs");
    let instance = Instance::start(&pairs(&env)).await;
    instance.replicated(&s3, b"kept in the first bucket").await;
    let marker = marker_key("blobs");
    let checked = async || {
        let run = instance.run("blob-integrity").await;
        assert_eq!(run["struck"], 0, "{run}");
        let health = instance.call(Method::GET, "/health", None).await;
        let error = health.body["backups"]["store_error"].as_str();
        (
            run["unreachable"] == 1,
            error.is_some_and(|error| error.contains("does not hold this store's marker")),
        )
    };
    s3.fail_gets(&marker, StatusCode::FORBIDDEN, "AccessDenied");
    assert_eq!(checked().await, (true, false));
    s3.answer_gets(&marker);
    assert_eq!(checked().await, (false, false));

    s3.swap_buckets();
    assert_eq!(checked().await, (true, true));
    s3.fail_gets(&marker, StatusCode::FORBIDDEN, "AccessDenied");
    assert_eq!(checked().await, (true, true));
    s3.answer_gets(&marker);
    s3.swap_buckets();
    assert_eq!(checked().await, (false, false));
}

#[tokio::test]
async fn a_copy_written_to_another_bucket_than_the_one_answering_after_is_not_recorded() {
    let s3 = FakeS3::start().await;
    let env = s3.settings(BUCKET, "blobs");
    let instance = Instance::start(&pairs(&env)).await;
    let hash = instance.stored(b"written where the marker is not").await;

    s3.set_mode(Mode::NextPutElsewhere);
    let run = instance.failed_run("blob-replicate").await;
    assert_eq!(run["copied"], 0, "{run}");
    assert_eq!(instance.copies(&hash).await.len(), 1);

    // The witness: the same run against one bucket throughout records the copy.
    let run = instance.run("blob-replicate").await;
    assert_eq!(run["copied"], 1, "{run}");
    assert_eq!(instance.copies(&hash).await.len(), 2);
}

#[tokio::test]
async fn a_drop_is_not_confirmed_by_an_object_this_store_did_not_write() {
    let s3 = FakeS3::start().await;
    let env = s3.settings(BUCKET, "blobs");
    let instance = Instance::start(&pairs(&env)).await;
    let bytes = b"held by the disk and by a bucket the store never wrote to";
    let hash = instance.replicated(&s3, bytes).await;
    let key = object_key(&s3, "blobs", &hash);
    let written = s3.stored(&key).unwrap();
    let disk = instance.disk().await;
    let door = format!("/blobs/{hash}/copies/{disk}");

    s3.remove_object(&key);
    s3.swap_buckets();
    s3.put_object(&key, bytes);
    s3.set_mode(Mode::SwapAfterHead);
    let refused = instance.call(Method::DELETE, &door, None).await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
    assert_eq!(refused.code(), "copies_below_minimum");
    assert!(instance.file(&hash).is_file());

    // The witness: the object the store wrote, answering at the same name, confirms the drop.
    s3.swap_buckets();
    s3.set_mode(Mode::SwapAfterHead);
    s3.restore(&key, written);
    let dropped = instance.call(Method::DELETE, &door, None).await;
    assert_eq!(dropped.status, StatusCode::OK, "{}", dropped.body);
    assert!(!instance.file(&hash).exists());
}

#[tokio::test]
async fn integrity_keeps_a_copy_whose_object_does_not_name_the_store_and_asks_the_store_no_more() {
    let s3 = FakeS3::start().await;
    let env = s3.settings(BUCKET, "blobs");
    let instance = Instance::start(&pairs(&env)).await;
    let bytes = b"overwritten by hand with the same bytes";
    let hash = instance.replicated(&s3, bytes).await;
    let key = object_key(&s3, "blobs", &hash);
    let written = s3.stored(&key).unwrap();
    let s3_stamp = |copies: Vec<Value>| {
        copies
            .into_iter()
            .find(|copy| copy["kind"] == "s3")
            .map(|copy| copy["verified_at"].clone())
    };
    let first = instance.run("blob-integrity").await;
    assert_eq!(first["verified"], 2, "{first}");
    let stamp = s3_stamp(instance.copies(&hash).await).unwrap();
    assert!(stamp.is_string(), "{stamp}");
    instance.app.clock.advance(1000).unwrap();

    s3.put_object(&key, bytes);
    let run = instance.run("blob-integrity").await;
    assert_eq!(run["struck"], 0, "{run}");
    assert_eq!(run["unreachable"], 1, "{run}");
    assert_eq!(run["verified"], 1, "{run}");
    assert_eq!(instance.copies(&hash).await.len(), 2);
    assert_eq!(s3_stamp(instance.copies(&hash).await), Some(stamp.clone()));
    assert_eq!(s3.object(&key).as_deref(), Some(bytes.as_slice()));

    // The witness: the object the store wrote, back at the same name, is stamped.
    s3.restore(&key, written);
    let run = instance.run("blob-integrity").await;
    assert_eq!(run["verified"], 2, "{run}");
    assert_eq!(run["unreachable"], 0, "{run}");
    assert_ne!(s3_stamp(instance.copies(&hash).await), Some(stamp));
}

#[tokio::test]
async fn integrity_strikes_a_copy_whose_unnamed_object_is_not_as_long_as_the_blob() {
    let s3 = FakeS3::start().await;
    let env = s3.settings(BUCKET, "blobs");
    let instance = Instance::start(&pairs(&env)).await;
    let hash = instance
        .replicated(&s3, b"overwritten by hand with fewer bytes")
        .await;
    let key = object_key(&s3, "blobs", &hash);
    s3.put_object(&key, b"fewer bytes");

    let run = instance.run("blob-integrity").await;
    assert_eq!(run["struck"], 1, "{run}");
    assert_eq!(run["unreachable"], 0, "{run}");
    let copies = instance.copies(&hash).await;
    assert_eq!(copies.len(), 1);
    assert_eq!(copies[0]["kind"], "disk");

    let run = instance.run("blob-replicate").await;
    assert_eq!(run["copied"], 1, "{run}");
    assert_eq!(instance.copies(&hash).await.len(), 2);
}

#[tokio::test]
async fn integrity_strikes_no_only_copy_in_an_object_store_that_drops_metadata() {
    let s3 = FakeS3::start().await;
    let env = s3.settings(BUCKET, "blobs");
    let instance = Instance::start(&pairs(&env)).await;
    let disk = instance.disk().await;
    let mut objects = Vec::new();
    for bytes in [b"only copy one".as_slice(), b"only copy two".as_slice()] {
        let hash = instance.replicated(&s3, bytes).await;
        let key = object_key(&s3, "blobs", &hash);
        objects.push((hash, key, bytes.to_vec()));
    }
    for (hash, _, _) in &objects {
        let door = format!("/blobs/{hash}/copies/{disk}");
        let dropped = instance.call(Method::DELETE, &door, None).await;
        assert_eq!(dropped.status, StatusCode::OK, "{}", dropped.body);
    }

    s3.set_mode(Mode::StripMetadata);
    let run = instance.run("blob-integrity").await;
    assert_eq!(run["struck"], 0, "{run}");
    assert_eq!(run["verified"], 0, "{run}");
    assert_eq!(run["unreachable"], 1, "{run}");
    for (hash, key, bytes) in &objects {
        assert_eq!(instance.copies(hash).await.len(), 1);
        assert_eq!(s3.object(key).as_ref(), Some(bytes));
        assert_eq!(instance.fetch(hash).await.bytes, *bytes);
    }

    // The witness: the same store answering with its id has both copies stamped.
    s3.set_mode(Mode::Normal);
    let run = instance.run("blob-integrity").await;
    assert_eq!(run["verified"], 2, "{run}");
    assert_eq!(run["unreachable"], 0, "{run}");
}

async fn replaced_during_integrity(kept: bool) -> (Instance, FakeS3, Value, String, String) {
    let s3 = FakeS3::start().await;
    let env = s3.settings(BUCKET, "blobs");
    let instance = Instance::start(&pairs(&env)).await;
    // The run reads both from the record, then waits at the one it checks first.
    let mut hashes = [
        instance
            .replicated(&s3, b"replaced while integrity runs")
            .await,
        instance
            .replicated(&s3, b"checked before or after it")
            .await,
    ];
    hashes.sort();
    let [first, hash] = hashes;
    let copies = instance.copies(&hash).await;
    let id = copies.iter().find(|copy| copy["kind"] == "s3").unwrap()["store_id"]
        .as_str()
        .unwrap()
        .to_string();
    let key = object_key(&s3, "blobs", &hash);
    let replaced = s3.stored(&key).unwrap();

    let (release, arrived) = s3.hold_next(&object_key(&s3, "blobs", &first));
    let control = instance.control.clone();
    let integrity = tokio::spawn(async move {
        let run = Request::builder()
            .method(Method::POST)
            .uri("/housekeeping/blob-integrity/run")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from("{}"))
            .unwrap();
        send(&control, run).await
    });
    tokio::time::timeout(Duration::from_secs(5), arrived)
        .await
        .unwrap()
        .unwrap();
    let door = format!("/blobs/{hash}/copies/{id}");
    let dropped = instance.call(Method::DELETE, &door, None).await;
    assert_eq!(dropped.status, StatusCode::OK, "{}", dropped.body);
    instance.app.clock.advance(1000).unwrap();
    let copied = instance.run("blob-replicate").await;
    assert_eq!(copied["copied"], 1, "{copied}");
    if kept {
        s3.restore(&key, replaced);
    }
    release.send(()).unwrap();
    let run = integrity.await.unwrap();
    assert_eq!(run.status, StatusCode::OK, "{}", run.body);
    let result = run.body["result"].clone();
    (instance, s3, result, hash, id)
}

async fn unchecked_until_the_next_run(instance: &Instance, hash: &str, store: &str) {
    let stamped = |copies: Vec<Value>| {
        copies
            .into_iter()
            .find(|copy| copy["store_id"] == store)
            .map(|copy| !copy["verified_at"].is_null())
    };
    assert_eq!(stamped(instance.copies(hash).await), Some(false));
    let run = instance.run("blob-integrity").await;
    assert_eq!(run["struck"], 0, "{run}");
    assert_eq!(stamped(instance.copies(hash).await), Some(true));
}

#[tokio::test]
async fn a_copy_replaced_during_an_integrity_run_is_not_struck_for_the_object_it_replaced() {
    let (instance, _s3, result, hash, id) = replaced_during_integrity(false).await;
    assert_eq!(result["struck"], 0, "{result}");
    unchecked_until_the_next_run(&instance, &hash, &id).await;
}

#[tokio::test]
async fn a_copy_replaced_during_an_integrity_run_is_not_stamped_for_the_object_it_replaced() {
    let (instance, _s3, result, hash, id) = replaced_during_integrity(true).await;
    assert_eq!(result["verified"], 3, "{result}");
    unchecked_until_the_next_run(&instance, &hash, &id).await;
}

#[tokio::test]
async fn a_drop_is_not_confirmed_by_another_bucket_holding_the_same_object() {
    let s3 = FakeS3::start().await;
    let env = s3.settings(BUCKET, "blobs");
    let instance = Instance::start(&pairs(&env)).await;
    let bytes = b"held by the store and by a copy of its bucket".to_vec();
    let hash = instance.replicated(&s3, &bytes).await;
    let disk = instance.disk().await;
    let door = format!("/blobs/{hash}/copies/{disk}");
    let key = object_key(&s3, "blobs", &hash);
    let object = s3.object(&key).unwrap();

    s3.swap_buckets();
    s3.put_object(&key, &object);
    let refused = instance.call(Method::DELETE, &door, None).await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
    assert_eq!(refused.code(), "copies_below_minimum");
    assert!(instance.file(&hash).is_file());
    assert_eq!(instance.copies(&hash).await.len(), 2);
    let checked = instance.run("blob-integrity").await;
    assert_eq!(checked["verified"], 1, "{checked}");
    assert_eq!(checked["unreachable"], 1, "{checked}");
    let stamped = |copies: &[Value]| {
        copies
            .iter()
            .filter(|copy| !copy["verified_at"].is_null())
            .count()
    };
    assert_eq!(stamped(&instance.copies(&hash).await), 1);

    // The witnesses: the store answering as itself is stamped, and confirms the same drop.
    s3.swap_buckets();
    let checked = instance.run("blob-integrity").await;
    assert_eq!(checked["verified"], 2, "{checked}");
    assert_eq!(checked["unreachable"], 0, "{checked}");
    assert_eq!(stamped(&instance.copies(&hash).await), 2);
    let dropped = instance.call(Method::DELETE, &door, None).await;
    assert_eq!(dropped.status, StatusCode::OK, "{}", dropped.body);
    assert!(!instance.file(&hash).exists());
    let fetched = instance.fetch(&hash).await;
    assert_eq!(fetched.status, StatusCode::OK, "{}", fetched.body);
    assert_eq!(fetched.bytes, bytes);
}

#[tokio::test]
async fn a_bucket_copy_a_retained_backup_names_is_not_dropped_while_the_disk_copy_is() {
    let s3 = FakeS3::start().await;
    let env = s3.settings(BUCKET, "blobs");
    let instance = Instance::start(&pairs(&env)).await;
    let held = instance.replicated(&s3, b"named by a backup").await;
    instance.note(&format!("see {held}")).await;
    let backup = instance.call(Method::POST, "/backups", None).await;
    assert_eq!(backup.status, StatusCode::OK, "{}", backup.body);
    assert_eq!(backup.body["outcome"], "put", "{}", backup.body);
    let witness = instance.replicated(&s3, b"named by no backup").await;
    let listed = instance.call(Method::GET, "/blobs/stores", None).await;
    let bucket = listed.body["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|store| store["kind"] == "s3")
        .and_then(|store| store["id"].as_str())
        .unwrap()
        .to_string();
    let door = |hash: &str, store: &str| format!("/blobs/{hash}/copies/{store}");

    let dropped = instance
        .call(Method::DELETE, &door(&witness, &bucket), None)
        .await;
    assert_eq!(dropped.status, StatusCode::OK, "{}", dropped.body);
    assert!(s3.objects_under(&objects_of("blobs", &witness)).is_empty());

    let refused = instance
        .call(Method::DELETE, &door(&held, &bucket), None)
        .await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
    assert_eq!(refused.code(), "copy_held_by_backup");
    assert_eq!(instance.copies(&held).await.len(), 2);
    object_key(&s3, "blobs", &held);

    let disk = instance.disk().await;
    let dropped = instance
        .call(Method::DELETE, &door(&held, &disk), None)
        .await;
    assert_eq!(dropped.status, StatusCode::OK, "{}", dropped.body);
    assert_eq!(instance.fetch(&held).await.bytes, b"named by a backup");
}

/// Holds the writer and keeps its heartbeat alive until the sender releases it.
fn occupy_writer(
    app: &Arc<App>,
) -> (
    std::sync::mpsc::Sender<()>,
    tokio::sync::oneshot::Receiver<()>,
) {
    let (started, began) = tokio::sync::oneshot::channel();
    let (release, released) = std::sync::mpsc::channel::<()>();
    let (app, pulse) = (app.clone(), app.db.pulse());
    tokio::spawn(async move {
        app.db
            .write(Write::own(), move |_tx| {
                let _ = started.send(());
                while let Err(RecvTimeoutError::Timeout) =
                    released.recv_timeout(Duration::from_millis(10))
                {
                    pulse.tick();
                }
                Ok(())
            })
            .await
            .unwrap();
    });
    (release, began)
}

/// Gives queued tasks an opportunity to run before the next step.
async fn settle() {
    for _ in 0..8 {
        tokio::task::yield_now().await;
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
}

#[tokio::test]
async fn an_upload_whose_client_goes_away_while_its_record_waits_behind_a_purge_keeps_its_file() {
    let instance = Instance::start(&[("MARFA_BLOB_CLEANUP_GRACE_SECONDS", "0")]).await;
    let bytes = b"uploaded again while its purge waits for the writer".to_vec();
    let hash = instance.stored(&bytes).await;
    instance.run("blob-orphans").await;
    instance.app.clock.advance(1).unwrap();

    instance.arm("hold:write", Some("blob.purge"));
    let control = instance.control.clone();
    let purge = tokio::spawn(async move {
        let request = Request::builder()
            .method(Method::POST)
            .uri("/housekeeping/blob-orphans/run")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from("{}"))
            .unwrap();
        send(&control, request).await
    });
    instance.when_held().await;

    // The writer's queue becomes: the purge, a second hold, then the upload's record.
    let (first, first_began) = occupy_writer(&instance.app);
    first_began.await.unwrap();
    instance.app.faults.clear(Some("hold:write"));
    settle().await;
    let (second, second_began) = occupy_writer(&instance.app);
    settle().await;
    let mut upload = Box::pin(instance.put(&bytes));
    let waited = tokio::time::timeout(Duration::from_millis(300), &mut upload).await;
    assert!(
        waited.is_err(),
        "the upload answered while the writer was held"
    );
    drop(upload);

    first.send(()).unwrap();
    second_began.await.unwrap();
    let began = Instant::now();
    while instance.file(&hash).exists() && began.elapsed() < Duration::from_millis(500) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    second.send(()).unwrap();
    let run = purge.await.unwrap();
    assert_eq!(run.body["outcome"], "succeeded", "{}", run.body);

    assert!(instance.file(&hash).is_file(), "{}", run.body);
    let fetched = instance.fetch(&hash).await;
    assert_eq!(fetched.status, StatusCode::OK, "{}", fetched.body);
    assert_eq!(fetched.bytes, bytes);
    assert_eq!(instance.copies(&hash).await.len(), 1);
    assert_eq!(
        instance.count("SELECT count(*) FROM blob_pending_deletions"),
        0
    );
}

/// An avatar `width` pixels wide, so each width is a different blob.
fn jpeg(width: u8) -> Vec<u8> {
    vec![
        0xff, 0xd8, 0xff, 0xc0, 0x00, 0x0b, 0x08, 0, 8, 0, width, 1, 1, 0x11, 0, 0xff, 0xda, 0x00,
        0x08, 1, 1, 0, 0, 0x3f, 0, 0, 0xff, 0xd9,
    ]
}

impl Instance {
    async fn with_owner(more: &[(&str, &str)]) -> Instance {
        let mut pairs = vec![
            ("MARFA_BLOB_CLEANUP_GRACE_SECONDS", "0"),
            ("MARFA_SIGN_IN_ADDRESS", "http://127.0.0.1:8600"),
        ];
        pairs.extend_from_slice(more);
        let instance = Instance::start(&pairs).await;
        let claim = json!({ "username": "owner", "password": "the first password" });
        let claimed = instance
            .call(Method::POST, "/_control/setup/claim", Some(claim))
            .await;
        assert_eq!(claimed.status, StatusCode::CREATED, "{}", claimed.body);
        instance
    }

    async fn avatar(&self, bytes: &[u8]) -> String {
        let request = Request::builder()
            .method(Method::PUT)
            .uri("/profile/avatar")
            .body(Body::from(bytes.to_vec()))
            .unwrap();
        let stored = send(&self.control, request).await;
        assert_eq!(stored.status, StatusCode::OK, "{}", stored.body);
        hash_of(bytes)
    }

    fn blobs_named(&self, hash: &str) -> i64 {
        self.count(&format!("SELECT count(*) FROM blobs WHERE hash = '{hash}'"))
    }
}

#[tokio::test]
async fn the_owners_avatar_is_replicated_and_purged_only_once_replaced() {
    let s3 = FakeS3::start().await;
    let env = s3.settings(BUCKET, "blobs");
    let instance = Instance::with_owner(&pairs(&env)).await;
    let first = instance.avatar(&jpeg(8)).await;
    instance.run("blob-replicate").await;
    object_key(&s3, "blobs", &first);
    assert_eq!(instance.copies(&first).await.len(), 2);
    for _ in 0..3 {
        let run = instance.run("blob-orphans").await;
        assert_eq!(run["purged"], 0, "{run}");
        instance.app.clock.advance(1).unwrap();
    }
    assert_eq!(instance.blobs_named(&first), 1);

    let second = instance.avatar(&jpeg(9)).await;
    instance.run("blob-replicate").await;
    instance.run("blob-orphans").await;
    instance.app.clock.advance(1).unwrap();
    let run = instance.run("blob-orphans").await;
    assert_eq!(run["purged"], 1, "{run}");
    assert_eq!(instance.blobs_named(&first), 0);
    assert!(!instance.file(&first).exists());
    assert!(s3.objects_under(&objects_of("blobs", &first)).is_empty());

    assert_eq!(instance.copies(&second).await.len(), 2);
    std::fs::remove_file(instance.file(&second)).unwrap();
    let served = instance.call(Method::GET, "/profile/avatar", None).await;
    assert_eq!(served.status, StatusCode::OK);
    assert_eq!(served.bytes, jpeg(9));
}

#[tokio::test]
async fn a_avatar_set_while_a_purge_waits_for_the_writer_keeps_its_bytes() {
    let instance = Instance::with_owner(&[]).await;
    let bytes = jpeg(10);
    let avatar = instance.stored(&bytes).await;
    let witness = instance.stored(b"named by nothing").await;
    instance.run("blob-orphans").await;
    instance.app.clock.advance(1).unwrap();

    instance.arm("hold:blob-orphans:purge", None);
    let set = async {
        instance.when_held().await;
        instance.avatar(&bytes).await;
        instance.app.faults.clear(Some("hold:blob-orphans:purge"));
    };
    let (run, ()) = tokio::join!(instance.run("blob-orphans"), set);
    assert_eq!(run["purged"], 1, "{run}");
    assert_eq!(instance.blobs_named(&witness), 0);
    assert_eq!(instance.blobs_named(&avatar), 1);
    let served = instance.call(Method::GET, "/profile/avatar", None).await;
    assert_eq!(served.status, StatusCode::OK);
    assert_eq!(served.bytes, bytes);
}

#[tokio::test]
async fn a_copy_that_runs_out_of_time_aborts_its_multipart_upload() {
    let s3 = FakeS3::start().await;
    let instance = Instance::start(&pairs(&s3.settings(BUCKET, "blobs"))).await;
    let bucket = instance.app.blobs.s3().unwrap();
    let whole = vec![7u8; 10 * 1024 * 1024];
    let hash = marfa_server::app::blobs::Hash::parse(&hash_of(&whole)).unwrap();
    let first = bytes::Bytes::copy_from_slice(&whole[..9 * 1024 * 1024]);
    let stalls = futures_util::stream::once(async move { Ok(first) })
        .chain(futures_util::stream::pending())
        .boxed();

    let written = bucket.write(
        "stalled/0190a1b2c3d4",
        &hash,
        "application/octet-stream",
        whole.len() as u64,
        stalls,
        Duration::from_secs(2),
    );
    let error = written.await.unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::TimedOut, "{error}");
    assert_eq!(s3.unfinished_uploads(), Vec::<String>::new());
    assert!(
        s3.objects_under(&format!("/{BUCKET}/blobs/stalled"))
            .is_empty()
    );
}

#[tokio::test]
async fn a_file_whose_grace_ends_while_a_sweep_waits_to_choose_keeps_its_object_store_copy() {
    let s3 = FakeS3::start().await;
    let mut env = s3.settings(BUCKET, "blobs");
    env.push(("MARFA_BLOB_CLEANUP_GRACE_SECONDS".into(), "1".into()));
    let instance = Instance::start(&pairs(&env)).await;
    let hash = instance
        .replicated(&s3, b"its grace ends while the sweep waits")
        .await;
    instance.run("blob-orphans").await;
    instance.app.clock.advance(999).unwrap();

    // The writer's queue becomes: a hold, the sweep's claim, a second hold, then its choice.
    let (first, first_began) = occupy_writer(&instance.app);
    first_began.await.unwrap();
    let control = instance.control.clone();
    let sweep = tokio::spawn(async move {
        let request = Request::builder()
            .method(Method::POST)
            .uri("/housekeeping/blob-orphans/run")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from("{}"))
            .unwrap();
        send(&control, request).await
    });
    settle().await;
    let (second, second_began) = occupy_writer(&instance.app);
    settle().await;
    first.send(()).unwrap();
    second_began.await.unwrap();
    settle().await;
    instance.app.clock.advance(2).unwrap();
    second.send(()).unwrap();
    let run = sweep.await.unwrap();
    assert_eq!(run.body["outcome"], "succeeded", "{}", run.body);
    assert_eq!(run.body["result"]["purged"], 0, "{}", run.body);
    assert_eq!(instance.fetch(&hash).await.status, StatusCode::OK);
    object_key(&s3, "blobs", &hash);

    // The witness: the next sweep surveys the backups and purges the file.
    let next = instance.run("blob-orphans").await;
    assert_eq!(next["purged"], 1, "{next}");
    assert_eq!(instance.fetch(&hash).await.status, StatusCode::NOT_FOUND);
    assert!(s3.objects_under(&objects_of("blobs", &hash)).is_empty());
}

fn unreadable_store_rows() -> [(&'static str, String); 7] {
    [
        ("object_store_bucket", "not a bucket".to_string()),
        ("object_store_region", "not a region".to_string()),
        ("object_store_endpoint", "not an endpoint".to_string()),
        ("object_store_path_style", "sometimes".to_string()),
        ("object_store_prefix", "not//a/prefix".to_string()),
        ("object_store_access_key_id", "k".repeat(257)),
        (
            "object_store_secret_access_key",
            "sealed elsewhere".to_string(),
        ),
    ]
}

async fn store_concerns(app: &Arc<App>) -> Vec<Value> {
    let attention = send(
        &control(app.clone()),
        Request::builder()
            .method(Method::GET)
            .uri("/attention")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    attention.body["data"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|concern| concern["kind"] == "backup" && concern["reference"] == "store")
        .cloned()
        .collect()
}

#[tokio::test]
async fn any_stored_object_store_setting_that_does_not_read_attaches_no_store_and_is_told() {
    let s3 = FakeS3::start().await;
    let env = s3.settings(BUCKET, "blobs");
    for (key, value) in unreadable_store_rows() {
        let instance = Instance::start(&pairs(&env)).await;
        assert!(instance.app.blobs.s3().is_some(), "the witness: {key}");
        commit_unpublished(&instance.app, key, &value).await;
        instance.app.close().await;

        let restarted = App::start(settings(instance.dir.path(), &pairs(&env)))
            .await
            .map_err(|failure| failure.to_string())
            .unwrap();
        assert!(restarted.blobs.s3().is_none(), "{key}");
        let told = store_concerns(&restarted).await;
        assert_eq!(told.len(), 1, "{key}: {told:?}");
        let description = told[0]["description"].as_str().unwrap();
        let to_set = match key {
            // Changing either removes the stored secret.
            "object_store_bucket" | "object_store_endpoint" => {
                json!([key, "object_store_secret_access_key"])
            }
            _ => json!([key]),
        };
        assert_eq!(told[0]["settings"], to_set, "{description}");
        assert!(!description.contains(key), "{key}: {description}");
        assert!(!description.contains(&value), "{key}: {description}");
    }
}

#[tokio::test]
async fn every_stored_object_store_setting_that_does_not_read_is_named_together() {
    let s3 = FakeS3::start().await;
    let env = s3.settings(BUCKET, "blobs");
    let instance = Instance::start(&pairs(&env)).await;
    commit_unpublished(&instance.app, "object_store_prefix", "not//a/prefix").await;
    commit_unpublished(&instance.app, "object_store_endpoint", "not an endpoint").await;
    instance.app.close().await;
    let restarted = App::start(settings(instance.dir.path(), &pairs(&env)))
        .await
        .map_err(|failure| failure.to_string())
        .unwrap();
    let trouble = restarted.blobs.trouble().unwrap();
    assert!(trouble.contains("object_store_prefix"), "{trouble}");
    assert!(trouble.contains("object_store_endpoint"), "{trouble}");
}

#[tokio::test]
async fn a_store_setting_that_does_not_read_is_no_trouble_while_no_bucket_is_named() {
    let instance = Instance::start(&[]).await;
    commit_unpublished(&instance.app, "object_store_endpoint", "not an endpoint").await;
    instance.app.close().await;
    let restarted = App::start(settings(instance.dir.path(), &[]))
        .await
        .map_err(|failure| failure.to_string())
        .unwrap();
    assert_eq!(restarted.blobs.trouble(), None);
    assert!(store_concerns(&restarted).await.is_empty());
}

async fn restarted(instance: &Instance, env: &[(&str, &str)]) -> Restarted {
    let app = App::start(settings(instance.dir.path(), env))
        .await
        .map_err(|failure| failure.to_string())
        .unwrap();
    app.clock.pause(true);
    Restarted {
        control: control(app.clone()),
        app,
    }
}

struct Restarted {
    app: Arc<App>,
    control: Router,
}

impl Restarted {
    async fn call(&self, method: Method, path: &str, body: Option<Value>) -> Reply {
        let request = Request::builder().method(method).uri(path);
        let request = match body {
            Some(body) => request
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(body.to_string())),
            None => request.body(Body::empty()),
        };
        send(&self.control, request.unwrap()).await
    }

    async fn sweep(&self) -> Value {
        let run = self
            .call(
                Method::POST,
                "/housekeeping/blob-orphans/run",
                Some(json!({})),
            )
            .await;
        assert_eq!(run.body["outcome"], "succeeded", "{}", run.body);
        run.body["result"].clone()
    }

    async fn fetch(&self, hash: &str) -> Reply {
        self.call(Method::GET, &format!("/blobs/{hash}"), None)
            .await
    }

    async fn put(&self, bytes: &[u8]) -> Reply {
        let request = Request::builder()
            .method(Method::POST)
            .uri("/blobs")
            .body(Body::from(bytes.to_vec()))
            .unwrap();
        send(&self.control, request).await
    }

    async fn attached_stores(&self) -> Vec<(String, String)> {
        let listed = self.call(Method::GET, "/blobs/stores", None).await;
        listed.body["data"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|store| store["detached_at"].is_null())
            .map(|store| {
                (
                    store["kind"].as_str().unwrap().to_string(),
                    store["id"].as_str().unwrap().to_string(),
                )
            })
            .collect()
    }

    async fn until_no_trouble(&self) {
        let began = Instant::now();
        while let Some(trouble) = self.app.blobs.trouble() {
            assert!(began.elapsed() < Duration::from_secs(10), "{trouble}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }

    async fn set(&self, change: Value) {
        let set = self.call(Method::PATCH, "/config", Some(change)).await;
        assert_eq!(set.status, StatusCode::OK, "{}", set.body);
    }

    async fn until_the_store_is_in_use(&self) {
        let began = Instant::now();
        while self.app.blobs.s3().is_none() {
            assert!(
                began.elapsed() < Duration::from_secs(10),
                "{:?}",
                self.app.blobs.trouble()
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

#[tokio::test]
async fn nothing_is_purged_while_a_store_setting_does_not_read_and_the_sweep_goes_on_after() {
    for (key, value) in unreadable_store_rows() {
        let s3 = FakeS3::start().await;
        let mut env = s3.settings(BUCKET, "blobs");
        env.push((
            "MARFA_BLOB_CLEANUP_GRACE_SECONDS".to_string(),
            "0".to_string(),
        ));
        let instance = Instance::start(&pairs(&env)).await;
        let orphan = instance.replicated(&s3, b"nothing names this").await;
        let object = object_key(&s3, "blobs", &orphan);
        assert_eq!(instance.run("blob-orphans").await["purged"], 0, "{key}");
        commit_unpublished(&instance.app, key, &value).await;
        instance.app.close().await;

        let troubled = restarted(&instance, &pairs(&env)).await;
        assert!(troubled.app.blobs.trouble().is_some(), "{key}");
        assert_eq!(troubled.sweep().await["purged"], 0, "{key}");
        assert!(instance.file(&orphan).is_file(), "{key}");
        assert_eq!(
            troubled.fetch(&orphan).await.status,
            StatusCode::OK,
            "{key}"
        );
        assert!(s3.object(&object).is_some(), "{key}");

        remove_unpublished(&troubled.app, key).await;
        troubled.app.close().await;
        let mended = restarted(&instance, &pairs(&env)).await;
        assert!(mended.app.blobs.s3().is_some(), "{key}");
        let copies = mended
            .call(Method::GET, &format!("/blobs/{orphan}/copies"), None)
            .await;
        assert_eq!(copies.body["data"].as_array().unwrap().len(), 2, "{key}");
        // The witness: with the store back, the same sweep purges the file and its object.
        assert_eq!(mended.sweep().await["purged"], 1, "{key}");
        assert!(!instance.file(&orphan).exists(), "{key}");
        assert!(s3.object(&object).is_none(), "{key}");
    }
}

#[tokio::test]
async fn nothing_is_purged_while_the_named_store_cannot_be_reached_or_refuses() {
    let s3 = FakeS3::start().await;
    s3.set_mode(Mode::AllNotFound);
    for (what, endpoint) in [
        ("unreachable", closed_endpoint().await),
        ("refusing", s3.settings(BUCKET, "refusing")[2].1.clone()),
    ] {
        let instance = Instance::start(&[
            ("MARFA_BLOB_CLEANUP_GRACE_SECONDS", "0"),
            ("MARFA_ALLOW_PRIVATE_ADDRESSES", "true"),
        ])
        .await;
        let named = instance
            .call(
                Method::PATCH,
                "/config",
                Some(json!({
                    "object_store_bucket": BUCKET,
                    "object_store_endpoint": endpoint,
                    "object_store_access_key_id": "test-key",
                    "object_store_secret_access_key": "test-secret",
                })),
            )
            .await;
        assert_eq!(named.status, StatusCode::OK, "{}", named.body);
        instance.until_trouble_is(true).await;
        let orphan = instance.stored(b"nothing names this").await;
        assert_eq!(instance.run("blob-orphans").await["purged"], 0, "{what}");
        assert_eq!(instance.run("blob-orphans").await["purged"], 0, "{what}");
        assert!(instance.file(&orphan).is_file(), "{what}");

        // The witness: once no store is named, the same sweep purges the file.
        let cleared = instance
            .call(
                Method::PATCH,
                "/config",
                Some(json!({ "object_store_bucket": "" })),
            )
            .await;
        assert_eq!(cleared.status, StatusCode::OK, "{}", cleared.body);
        instance.until_trouble_is(false).await;
        assert_eq!(instance.run("blob-orphans").await["purged"], 1, "{what}");
        assert!(!instance.file(&orphan).exists(), "{what}");
    }
}

#[tokio::test]
async fn nothing_is_purged_while_the_record_of_the_stores_is_in_doubt() {
    let s3 = FakeS3::start().await;
    let instance = Instance::start(&[
        ("MARFA_BLOB_CLEANUP_GRACE_SECONDS", "0"),
        ("MARFA_ALLOW_PRIVATE_ADDRESSES", "true"),
    ])
    .await;
    instance.name_bucket(&s3, "a").await;
    instance.run("blob-replicate").await;
    assert!(instance.app.blobs.s3().is_some());
    let orphan = instance.stored(b"nothing names this").await;
    assert_eq!(instance.run("blob-orphans").await["purged"], 0);

    // The record then names b while a is both named and in use.
    instance.arm("fail:stores-record-lost", None);
    instance.name_bucket(&s3, "b").await;
    instance
        .until_doubted_after("fail:stores-record-lost")
        .await;
    instance.arm("fail:stores-record", None);
    instance.name_bucket(&s3, "a").await;
    instance.until_doubted_after("fail:stores-record").await;
    assert_eq!(instance.app.blobs.trouble(), None);

    instance.arm("fail:stores-record", None);
    assert_eq!(instance.run("blob-orphans").await["purged"], 0);
    assert!(!instance.app.blobs.settled());
    assert!(instance.file(&orphan).is_file());

    // The witness: the same sweep writes the record, and purges the file.
    instance.app.faults.clear(None);
    assert_eq!(instance.run("blob-orphans").await["purged"], 1);
    assert!(instance.app.blobs.settled());
    assert!(!instance.file(&orphan).exists());
}

#[tokio::test]
async fn nothing_is_purged_while_the_stored_backup_folder_does_not_read() {
    let backups = TempDir::new().unwrap();
    let path = backups.path().to_str().unwrap();
    let env = [
        ("MARFA_BACKUP_PATH", path),
        ("MARFA_BLOB_CLEANUP_GRACE_SECONDS", "0"),
    ];
    let instance = Instance::start(&env).await;
    assert_eq!(instance.app.blobs.trouble(), None);
    let orphan = instance.stored(b"nothing names this").await;
    instance.run("blob-replicate").await;
    assert_eq!(instance.copies(&orphan).await.len(), 2);
    assert_eq!(instance.run("blob-orphans").await["purged"], 0);
    commit_unpublished(&instance.app, "backup_path", "not/absolute").await;
    instance.app.close().await;

    let troubled = restarted(&instance, &env).await;
    let trouble = troubled.app.blobs.trouble().unwrap();
    assert!(trouble.contains("backup_path"), "{trouble}");
    assert!(trouble.contains("backup folder"), "{trouble}");
    assert!(!trouble.contains("not/absolute"), "{trouble}");
    assert_eq!(troubled.sweep().await["purged"], 0);
    assert!(instance.file(&orphan).is_file());

    remove_unpublished(&troubled.app, "backup_path").await;
    troubled.app.close().await;
    let mended = restarted(&instance, &env).await;
    assert_eq!(mended.app.blobs.trouble(), None);
    // The witness: with the folder back, the same sweep purges the file.
    assert_eq!(mended.sweep().await["purged"], 1);
    assert!(!instance.file(&orphan).exists());
}

#[tokio::test]
async fn nothing_is_purged_while_the_store_in_use_is_not_the_one_the_settings_now_name() {
    let s3 = FakeS3::start().await;
    let mut env = s3.settings(BUCKET, "blobs");
    env.push((
        "MARFA_BLOB_CLEANUP_GRACE_SECONDS".to_string(),
        "0".to_string(),
    ));
    let instance = Instance::start(&pairs(&env)).await;
    let orphan = instance.replicated(&s3, b"nothing names this").await;
    assert_eq!(instance.run("blob-orphans").await["purged"], 0);
    commit_unpublished(&instance.app, "object_store_prefix", "elsewhere").await;
    assert_eq!(instance.run("blob-orphans").await["purged"], 0);
    assert!(instance.file(&orphan).is_file());
    remove_unpublished(&instance.app, "object_store_prefix").await;
    assert_eq!(instance.run("blob-orphans").await["purged"], 1);
    assert!(!instance.file(&orphan).exists());
}

#[tokio::test]
async fn a_start_over_an_empty_folder_with_a_store_setting_that_does_not_read_is_mended_by_config()
{
    let s3 = FakeS3::start().await;
    let env = s3.settings(BUCKET, "blobs");
    let instance = Instance::start(&pairs(&env)).await;
    let hash = instance.replicated(&s3, b"held by the bucket too").await;
    commit_unpublished(&instance.app, "object_store_region", "not a region").await;
    instance.app.close().await;
    std::fs::remove_dir_all(instance.folder()).unwrap();

    let troubled = restarted(&instance, &pairs(&env)).await;
    assert!(troubled.app.blobs.s3().is_none());
    let trouble = troubled.app.blobs.trouble().unwrap();
    assert!(trouble.contains("object_store_region"), "{trouble}");
    assert!(!trouble.contains("not a region"), "{trouble}");
    let told = store_concerns(&troubled.app).await;
    assert_eq!(told.len(), 1, "{told:?}");
    assert_eq!(told[0]["settings"], json!(["object_store_region"]));
    let absent = troubled.fetch(&hash).await;
    assert_eq!(
        absent.status,
        StatusCode::SERVICE_UNAVAILABLE,
        "{}",
        absent.body
    );
    assert_eq!(absent.code(), "blob_store_unavailable");

    troubled.set(json!({ "object_store_region": "auto" })).await;
    troubled.until_the_store_is_in_use().await;
    assert_eq!(troubled.app.blobs.trouble(), None);
    let served = troubled.fetch(&hash).await;
    assert_eq!(served.status, StatusCode::OK, "{}", served.body);
    assert_eq!(served.bytes, b"held by the bucket too");

    // The witness: the bucket that holds the copies may refill the folder at the next start.
    troubled.app.close().await;
    let rebuilt = restarted(&instance, &pairs(&env)).await;
    assert_eq!(rebuilt.fetch(&hash).await.status, StatusCode::OK);
}

async fn stopped_without_its_folder(
    instance: &Instance,
    (key, value): (&str, &str),
    mount_point: bool,
) -> PathBuf {
    commit_unpublished(&instance.app, key, value).await;
    instance.app.close().await;
    let away = instance.dir.path().join("away");
    std::fs::rename(instance.folder(), &away).unwrap();
    if mount_point {
        std::fs::create_dir(instance.folder()).unwrap();
    }
    away
}

fn assert_left_alone(instance: &Instance, mount_point: bool) {
    if mount_point {
        let held: Vec<_> = std::fs::read_dir(instance.folder())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert!(held.is_empty(), "{held:?}");
    } else {
        assert!(!instance.folder().exists());
    }
}

fn mount_back(instance: &Instance, away: &Path) {
    if instance.folder().exists() {
        std::fs::remove_dir(instance.folder()).unwrap();
    }
    std::fs::rename(away, instance.folder()).unwrap();
}

#[tokio::test]
async fn a_start_that_cannot_name_its_store_leaves_an_empty_folder_alone_until_the_disk_returns() {
    let grace = [("MARFA_BLOB_CLEANUP_GRACE_SECONDS", "0")];
    for mount_point in [false, true] {
        let instance = Instance::start(&grace).await;
        let orphan = instance.stored(b"saved before the drive went away").await;
        assert_eq!(instance.run("blob-orphans").await["purged"], 0);
        let disk = instance.disk().await;
        let away =
            stopped_without_its_folder(&instance, ("backup_path", "not/absolute"), mount_point)
                .await;

        let troubled = restarted(&instance, &grace).await;
        assert_left_alone(&instance, mount_point);
        assert_eq!(
            troubled.attached_stores().await,
            [("disk".to_string(), disk.clone())]
        );
        let absent = troubled.fetch(&orphan).await;
        assert_eq!(absent.status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(absent.code(), "blob_store_unavailable");
        let refused = troubled.put(b"sent while the drive is away").await;
        assert_eq!(refused.status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(refused.code(), "blob_store_unavailable");
        assert_eq!(troubled.sweep().await["purged"], 0);
        assert_left_alone(&instance, mount_point);
        let trouble = troubled.app.blobs.trouble().unwrap();
        assert!(trouble.contains("backup_path"), "{trouble}");
        assert!(trouble.contains("no file is purged"), "{trouble}");

        mount_back(&instance, &away);
        let served = troubled.fetch(&orphan).await;
        assert_eq!(served.status, StatusCode::OK, "{}", served.body);
        assert_eq!(served.bytes, b"saved before the drive went away");
        assert_eq!(troubled.sweep().await["purged"], 0);
        let stored = troubled.put(b"sent once the drive is back").await;
        assert_eq!(stored.status, StatusCode::CREATED, "{}", stored.body);

        // The witness: with the setting corrected, the same sweep purges the file.
        troubled.set(json!({ "backup_path": null })).await;
        troubled.until_no_trouble().await;
        assert_eq!(troubled.sweep().await["purged"], 1);
        assert!(!instance.file(&orphan).exists());
        assert_eq!(
            troubled.attached_stores().await,
            [("disk".to_string(), disk)]
        );
    }
}

#[tokio::test]
async fn an_empty_folder_left_alone_is_judged_again_at_the_next_start() {
    let instance = Instance::start(&[]).await;
    let hash = instance.stored(b"saved before the drive went away").await;
    let away = stopped_without_its_folder(&instance, ("backup_path", "not/absolute"), true).await;

    let troubled = restarted(&instance, &[]).await;
    troubled.set(json!({ "backup_path": null })).await;
    troubled.until_no_trouble().await;
    assert_eq!(
        troubled.fetch(&hash).await.status,
        StatusCode::SERVICE_UNAVAILABLE
    );
    troubled.app.close().await;

    let refused = App::start(settings(instance.dir.path(), &[])).await;
    let message = refused.err().map(|failure| failure.to_string()).unwrap();
    assert!(
        message.contains(instance.folder().to_str().unwrap()),
        "{message}"
    );
    assert_left_alone(&instance, true);

    mount_back(&instance, &away);
    let back = restarted(&instance, &[]).await;
    assert_eq!(back.fetch(&hash).await.status, StatusCode::OK);
}

#[tokio::test]
async fn an_empty_bucket_named_while_the_folder_is_away_does_not_refill_it() {
    let s3 = FakeS3::start().await;
    let env = s3.settings(BUCKET, "blobs");
    let instance = Instance::start(&pairs(&env)).await;
    let hash = instance.replicated(&s3, b"held by the bucket too").await;
    let away =
        stopped_without_its_folder(&instance, ("object_store_region", "not a region"), true).await;

    let troubled = restarted(&instance, &pairs(&env)).await;
    assert_left_alone(&instance, true);
    let refused = troubled.put(b"sent while the drive is away").await;
    assert_eq!(refused.status, StatusCode::SERVICE_UNAVAILABLE);
    troubled
        .set(json!({ "object_store_region": "auto", "object_store_prefix": "another" }))
        .await;
    troubled.until_the_store_is_in_use().await;
    assert!(s3.object(&marker_key("another")).is_some());
    assert_eq!(
        troubled.fetch(&hash).await.status,
        StatusCode::SERVICE_UNAVAILABLE
    );
    troubled.app.close().await;

    let refused = App::start(settings(instance.dir.path(), &pairs(&env))).await;
    let message = refused.err().map(|failure| failure.to_string()).unwrap();
    assert!(
        message.contains(instance.folder().to_str().unwrap()),
        "{message}"
    );
    assert_left_alone(&instance, true);

    // The witness: with the drive back, the same settings start and the file is there.
    mount_back(&instance, &away);
    let back = restarted(&instance, &pairs(&env)).await;
    assert_eq!(back.fetch(&hash).await.status, StatusCode::OK);
}

#[tokio::test]
async fn an_empty_folder_refuses_a_start_whose_unreadable_setting_does_not_name_the_store() {
    let no_store = Instance::start(&[]).await;
    no_store.stored(b"saved on the disk").await;
    let s3 = FakeS3::start().await;
    let mut closed = s3.settings(BUCKET, "blobs");
    closed[2].1 = closed_endpoint().await;
    let silent_store = Instance::start(&pairs(&closed)).await;
    silent_store.stored(b"saved on the disk").await;
    let no_env: Vec<(String, String)> = Vec::new();
    for (instance, env, key, value) in [
        (&no_store, &no_env, "object_store_region", "not a region"),
        (&silent_store, &closed, "backup_path", "not/absolute"),
    ] {
        commit_unpublished(&instance.app, key, value).await;
        instance.app.close().await;
        std::fs::remove_dir_all(instance.folder()).unwrap();
        let refused = App::start(settings(instance.dir.path(), &pairs(env))).await;
        let message = refused.err().map(|failure| failure.to_string()).unwrap();
        assert!(
            message.contains(instance.folder().to_str().unwrap()),
            "{key}: {message}"
        );
        assert!(!instance.folder().exists(), "{key}");
    }
}

#[tokio::test]
async fn a_sweep_takes_back_a_store_that_recovered_and_purges_with_no_restart() {
    let s3 = FakeS3::start().await;
    let mut env = s3.settings(BUCKET, "blobs");
    env.push((
        "MARFA_BLOB_CLEANUP_GRACE_SECONDS".to_string(),
        "0".to_string(),
    ));
    let instance = Instance::start(&pairs(&env)).await;
    let orphan = instance.replicated(&s3, b"nothing names this").await;
    let object = object_key(&s3, "blobs", &orphan);
    assert_eq!(instance.run("blob-orphans").await["purged"], 0);
    instance.app.close().await;

    s3.set_mode(Mode::AllNotFound);
    let troubled = restarted(&instance, &pairs(&env)).await;
    let trouble = troubled.app.blobs.trouble().unwrap();
    assert!(trouble.contains("no file is purged"), "{trouble}");
    assert_eq!(troubled.sweep().await["purged"], 0);
    assert!(instance.file(&orphan).is_file());
    assert!(s3.object(&object).is_some());

    s3.set_mode(Mode::Normal);
    assert_eq!(troubled.sweep().await["purged"], 1);
    assert_eq!(troubled.app.blobs.trouble(), None);
    assert!(!instance.file(&orphan).exists());
    assert!(s3.object(&object).is_none());
}

#[tokio::test]
async fn a_start_over_an_empty_folder_still_refuses_a_readable_store_it_never_used() {
    let s3 = FakeS3::start().await;
    let env = s3.settings(BUCKET, "blobs");
    let instance = Instance::start(&pairs(&env)).await;
    instance.replicated(&s3, b"held by the bucket too").await;
    instance.app.close().await;
    let folder = instance.folder();
    std::fs::remove_dir_all(&folder).unwrap();
    let other = s3.settings(BUCKET, "another");
    let refused = App::start(settings(instance.dir.path(), &pairs(&other))).await;
    let message = refused.err().map(|failure| failure.to_string()).unwrap();
    assert!(message.contains(folder.to_str().unwrap()), "{message}");
    assert!(!folder.exists());
}

#[tokio::test]
async fn a_bucket_with_a_tenant_is_reached_under_its_name_with_the_colon_escaped() {
    let s3 = FakeS3::start().await;
    let env = s3.settings("tenant:bucket", "blobs");
    let instance = Instance::start(&pairs(&env)).await;
    assert_eq!(instance.app.blobs.trouble(), None);
    assert!(
        s3.object("/tenant:bucket/blobs/blobs/.marfa-store")
            .is_some()
    );
    let hash = instance.stored(b"kept under the tenant").await;
    instance.run("blob-replicate").await;
    let hex = hash.strip_prefix("sha256:").unwrap();
    let kept = s3.objects_under(&format!("/tenant:bucket/blobs/blobs/{hex}"));
    assert_eq!(kept.len(), 1, "{kept:?}");
    // SigV4 signs the path with a colon encoded as `%3A`:
    // https://docs.aws.amazon.com/IAM/latest/UserGuide/reference_sigv.html
    let sent = s3.paths_as_sent();
    assert!(!sent.is_empty());
    assert!(
        sent.iter()
            .all(|path| path == "/tenant%3Abucket" || path.starts_with("/tenant%3Abucket/")),
        "{sent:?}"
    );
}

impl Instance {
    async fn dropped_with_its_bytes_left(&self, hash: &str, kind: &str) {
        let copies = self.copies(hash).await;
        let copy = copies.iter().find(|copy| copy["kind"] == kind).unwrap();
        let store = copy["store_id"].as_str().unwrap();
        self.arm("fail:blob-delete", None);
        let path = format!("/blobs/{hash}/copies/{store}");
        let dropped = self.call(Method::DELETE, &path, None).await;
        assert_eq!(dropped.status, StatusCode::OK, "{}", dropped.body);
        self.app.faults.clear(Some("fail:blob-delete"));
    }

    async fn backup_folder_file(&self, hash: &str) -> PathBuf {
        let listed = self.call(Method::GET, "/blobs/stores", None).await;
        let stores = listed.body["data"].as_array().unwrap();
        let folder = stores.iter().find(|store| store["kind"] == "folder");
        let hex = hash.strip_prefix("sha256:").unwrap();
        Path::new(folder.unwrap()["locator"].as_str().unwrap())
            .join(&hex[0..4])
            .join(hex)
    }

    async fn holds_only(&self, hash: &str, kind: &str) -> bool {
        let copies = self.copies(hash).await;
        copies.len() == 1 && copies[0]["kind"] == kind
    }
}

#[tokio::test]
async fn a_waiting_deletion_leaves_whole_bytes_the_backup_folder_no_longer_holds() {
    let backup = TempDir::new().unwrap();
    let path = backup.path().to_str().unwrap();
    let instance = Instance::start(&[("MARFA_BACKUP_PATH", path)]).await;
    let hash = instance.stored(b"whole on the disk alone").await;
    instance.run("blob-replicate").await;
    instance.dropped_with_its_bytes_left(&hash, "disk").await;
    std::fs::remove_file(instance.backup_folder_file(&hash).await).unwrap();

    let run = instance.run("blob-integrity").await;
    assert_eq!(run["struck"], 1, "{run}");
    assert!(instance.file(&hash).is_file());
    assert!(instance.holds_only(&hash, "disk").await);
}

#[tokio::test]
async fn a_waiting_deletion_leaves_whole_bytes_in_the_bucket_that_the_disk_no_longer_holds() {
    for job in ["blob-integrity", "blob-replicate"] {
        let s3 = FakeS3::start().await;
        let env = s3.settings(BUCKET, "blobs");
        let instance = Instance::start(&pairs(&env)).await;
        let bytes = b"whole in the bucket alone";
        let hash = instance.replicated(&s3, bytes).await;
        instance.dropped_with_its_bytes_left(&hash, "s3").await;

        std::fs::remove_file(instance.file(&hash)).unwrap();
        instance.run(job).await;
        object_key(&s3, "blobs", &hash);
        instance.run("blob-integrity").await;
        assert!(instance.holds_only(&hash, "s3").await, "{job}");
        assert_eq!(instance.fetch(&hash).await.bytes, bytes);
    }
}

#[tokio::test]
async fn copies_a_bucket_does_not_take_leave_one_object_and_one_deletion_a_file() {
    let s3 = FakeS3::start().await;
    let env = s3.settings(BUCKET, "blobs");
    let instance = Instance::start(&pairs(&env)).await;
    let hash = instance.stored(b"tried again and again").await;
    let under = objects_of("blobs", &hash);
    let waiting = "SELECT count(*) FROM blob_pending_deletions";

    s3.refuse_writes(&under);
    for _ in 0..2 {
        instance.failed_run("blob-replicate").await;
        assert_eq!(instance.count(waiting), 1);
    }
    s3.allow_writes();
    // Each write lands, and the answer about it does not name the store.
    s3.set_mode(Mode::StripMetadata);
    for _ in 0..2 {
        instance.failed_run("blob-replicate").await;
        assert_eq!(s3.objects_under(&under).len(), 1);
        assert_eq!(instance.count(waiting), 1);
    }

    s3.set_mode(Mode::Normal);
    instance.run("blob-replicate").await;
    object_key(&s3, "blobs", &hash);
    assert_eq!(instance.copies(&hash).await.len(), 2);
    assert_eq!(instance.count(waiting), 0);
}

#[tokio::test]
async fn a_waiting_deletion_keeps_altered_bytes_while_no_other_store_holds_the_file() {
    let s3 = FakeS3::start().await;
    let env = s3.settings(BUCKET, "blobs");
    let instance = Instance::start(&pairs(&env)).await;
    let hash = instance.replicated(&s3, b"altered on the disk").await;
    instance.dropped_with_its_bytes_left(&hash, "disk").await;
    std::fs::write(instance.file(&hash), b"ALTERED on the disk").unwrap();

    s3.remove_object(&object_key(&s3, "blobs", &hash));
    for _ in 0..2 {
        instance.run("blob-integrity").await;
        assert!(instance.file(&hash).is_file());
    }
    assert_eq!(instance.count("SELECT count(*) FROM blob_damaged_kept"), 1);
    assert!(instance.copies(&hash).await.is_empty());
}

#[tokio::test]
async fn an_upload_that_is_not_placed_leaves_the_bytes_whose_deletion_waits() {
    let s3 = FakeS3::start().await;
    let env = s3.settings(BUCKET, "blobs");
    let instance = Instance::start(&pairs(&env)).await;
    let bytes = b"uploaded again while its deletion waits";
    let hash = instance.replicated(&s3, bytes).await;
    instance.dropped_with_its_bytes_left(&hash, "disk").await;

    instance.arm("fail:blob-write", None);
    let refused = instance.put(bytes).await;
    assert!(refused.status.is_server_error(), "{}", refused.body);
    assert!(instance.file(&hash).is_file());
}

#[tokio::test]
async fn an_altered_file_with_no_copy_is_read_again_only_once_it_changes() {
    let instance = Instance::start(&[]).await;
    let hash = instance.stored(b"altered, then put right").await;
    let file = instance.file(&hash);
    let whole = instance.dir.path().join("whole");
    std::fs::copy(&file, &whole).unwrap();
    std::fs::write(&file, b"ALTERED, then put right").unwrap();
    let struck = instance.run("blob-integrity").await;
    assert_eq!(struck["struck"], 1, "{struck}");

    let first = instance.run("blob-integrity").await;
    assert_eq!(first["bytes"], 23, "{first}");
    let second = instance.run("blob-integrity").await;
    assert_eq!(second["bytes"], 0, "{second}");

    // The whole file comes back with the modification time the altered one had.
    let modified = std::fs::metadata(&file).unwrap().modified().unwrap();
    let back = std::fs::File::open(&whole).unwrap();
    back.set_modified(modified).unwrap();
    std::fs::rename(&whole, &file).unwrap();
    let found = instance.run("blob-integrity").await;
    assert_eq!(found["verified"], 1, "{found}");
    assert_eq!(instance.fetch(&hash).await.status, StatusCode::OK);
}

#[tokio::test]
async fn a_file_purged_while_its_bytes_are_read_is_not_said_to_be_found() {
    let instance = Instance::start(&[("MARFA_BLOB_CLEANUP_GRACE_SECONDS", "0")]).await;
    let hash = instance.stored(b"purged while it is found again").await;
    let away = instance.dir.path().join("away");
    std::fs::rename(instance.file(&hash), &away).unwrap();
    instance.run("blob-integrity").await;
    std::fs::rename(&away, instance.file(&hash)).unwrap();
    instance.run("blob-orphans").await;
    instance.app.clock.advance(1).unwrap();

    instance.arm("hold:blob-read", None);
    let looking = instance.run("blob-integrity");
    let purging = async {
        instance.when_held().await;
        let release = async {
            let began = Instant::now();
            while instance.count("SELECT count(*) FROM blobs") > 0 {
                assert!(began.elapsed() < Duration::from_secs(4), "not purged");
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            instance.app.faults.clear(Some("hold:blob-read"));
        };
        tokio::join!(instance.run("blob-orphans"), release);
    };
    tokio::join!(looking, purging);
    assert!(!instance.file(&hash).exists());
    let said = "SELECT count(*) FROM audit_log WHERE action = 'blob.copy_found'";
    assert_eq!(instance.count(said), 0);
}

#[tokio::test]
async fn a_cancel_ends_a_transfer_whose_file_a_store_sends_slowly_and_frees_the_runner() {
    let s3 = FakeS3::start().await;
    let env = s3.settings(BUCKET, "blobs");
    let instance = Instance::start(&pairs(&env)).await;
    let app = &instance.app;
    app.transfers
        .attach(marfa_server::http::transfer_door(app.clone()));
    marfa_server::app::transfers::start(app);
    let bearer = format!("Bearer {}", instance.writer);
    let request = Request::builder()
        .method(Method::POST)
        .uri("/blobs")
        .header(header::AUTHORIZATION, &bearer)
        .body(Body::from("body\nslow\n"));
    let stored = send(&instance.public, request.unwrap()).await;
    let hash = stored.body["hash"].as_str().unwrap().to_string();
    instance.run("blob-replicate").await;
    let key = object_key(&s3, "blobs", &hash);
    std::fs::remove_file(instance.file(&hash)).unwrap();

    let start = async |file: Value| {
        let mut import = json!({
            "format": "csv", "match_key": "body", "type": "core.note", "name": "slow",
        });
        import
            .as_object_mut()
            .unwrap()
            .extend(file.as_object().unwrap().clone());
        let request = Request::builder()
            .method(Method::POST)
            .uri("/transfers")
            .header(header::AUTHORIZATION, &bearer)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(json!({ "import": import }).to_string()));
        let started = send(&instance.public, request.unwrap()).await;
        assert_eq!(started.status, StatusCode::ACCEPTED, "{}", started.body);
        started.body["id"].as_str().unwrap().to_string()
    };
    let previewed = async |id: &str| {
        loop {
            let phase = instance.phase(id).await;
            if phase != "queued" && phase != "reading" {
                break phase;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    // The witness: the file reads from the store that has it.
    let read = start(json!({ "blob": hash })).await;
    assert_eq!(previewed(&read).await, "previewed");

    // A piece a second, so that the store never falls silent for long.
    s3.set_mode(Mode::Trickle(10));
    let before = s3.requests(&Method::GET, &key);
    let slow = start(json!({ "blob": hash })).await;
    while s3.requests(&Method::GET, &key) == before {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let began = Instant::now();
    let canceled = instance
        .call(Method::POST, &format!("/transfers/{slow}/cancel"), None)
        .await;
    assert_eq!(canceled.body["phase"], "canceled", "{}", canceled.body);
    assert!(began.elapsed() < Duration::from_secs(5));

    let next = start(json!({ "content": "body\nnext\n" })).await;
    assert_eq!(previewed(&next).await, "previewed");
    assert!(began.elapsed() < Duration::from_secs(5));
}

// A pipe with no writer in place of a file: an open of it for reading never ends.
struct NeverAnswers(PathBuf);

impl NeverAnswers {
    fn at(path: PathBuf) -> NeverAnswers {
        std::fs::remove_file(&path).unwrap();
        let made = std::process::Command::new("mkfifo").arg(&path).status();
        assert!(made.unwrap().success());
        NeverAnswers(path)
    }
}

impl Drop for NeverAnswers {
    // Threads of the server still wait in the pipe, and the runtime ends only once they do.
    fn drop(&mut self) {
        use std::os::unix::fs::OpenOptionsExt;
        while std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&self.0)
            .is_ok()
        {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

fn readable(path: &Path, readable: bool) {
    use std::os::unix::fs::PermissionsExt;
    let mode = if readable { 0o600 } else { 0o000 };
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

impl Instance {
    // In the order a check takes files it never read.
    async fn files(&self, count: usize) -> Vec<String> {
        let mut hashes = Vec::new();
        for at in 0..count {
            hashes.push(self.stored(format!("file {at}").as_bytes()).await);
        }
        hashes.sort();
        hashes
    }

    async fn check_later(&self) -> Value {
        self.app.clock.advance(1000).unwrap();
        self.run("blob-integrity").await
    }

    async fn unread_files(&self) -> Option<Value> {
        file_concern(self.call(Method::GET, "/attention", None).await)
    }
}

fn file_concerns(attention: &Reply) -> Vec<Value> {
    let listed = attention.body["data"].as_array().unwrap().iter();
    listed
        .filter(|entry| entry["kind"] == "file")
        .cloned()
        .collect()
}

fn file_concern(attention: Reply) -> Option<Value> {
    let mut found = file_concerns(&attention);
    assert!(found.len() < 2, "{found:?}");
    found.pop()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_check_reads_the_other_files_when_one_never_answers() {
    let instance = Instance::start(&[]).await;
    let hashes = instance.files(20).await;
    let _silent = NeverAnswers::at(instance.file(&hashes[0]));
    instance.arm("store-check-deadline", Some("200"));

    let run = instance.run("blob-integrity").await;
    let checked = json!({
        "verified": 19, "struck": 0, "bytes": run["bytes"], "unreadable": 1, "unreachable": 0,
    });
    assert_eq!(run, checked);
    assert_eq!(instance.copies(&hashes[0]).await.len(), 1);
    assert!(instance.unread_files().await.is_some());
}

#[tokio::test]
async fn a_file_that_does_not_read_goes_to_the_back_of_the_order_and_is_tried_again() {
    let instance = Instance::start(&[("MARFA_TEST_TUNING", "blob_integrity_batch=10")]).await;
    let hashes = instance.files(20).await;
    readable(&instance.file(&hashes[0]), false);

    for (verified, unreadable) in [(9, 1), (10, 0), (9, 1)] {
        let run = instance.check_later().await;
        assert_eq!(run["verified"], verified, "{run}");
        assert_eq!(run["unreadable"], unreadable, "{run}");
    }
}

#[tokio::test]
async fn a_store_whose_files_all_do_not_read_is_left_out_and_the_other_store_is_checked() {
    let s3 = FakeS3::start().await;
    let env = s3.settings(BUCKET, "blobs");
    let instance = Instance::start(&pairs(&env)).await;
    let hashes = instance.files(5).await;
    instance.run("blob-replicate").await;
    for hash in &hashes {
        readable(&instance.file(hash), false);
    }

    let mut titles = Vec::new();
    for _ in 0..2 {
        let run = instance.check_later().await;
        assert_eq!(run["verified"], 5, "{run}");
        assert_eq!(run["struck"], 0, "{run}");
        assert_eq!(run["unreadable"], 3, "{run}");
        assert_eq!(run["unreachable"], 1, "{run}");
        titles.push(instance.unread_files().await.unwrap()["title"].clone());
    }
    // The second run began with the two files that the first left.
    assert_eq!(titles, ["3 files can't be read", "5 files can't be read"]);
}

#[tokio::test]
async fn an_object_the_store_refuses_is_unreadable_and_the_store_is_still_asked() {
    let s3 = FakeS3::start().await;
    let env = s3.settings(BUCKET, "blobs");
    let instance = Instance::start(&pairs(&env)).await;
    let hashes = instance.files(4).await;
    instance.run("blob-replicate").await;
    let key = object_key(&s3, "blobs", &hashes[0]);
    s3.fail_heads(&key, Some(StatusCode::FORBIDDEN));

    let run = instance.check_later().await;
    assert_eq!(run["verified"], 7, "{run}");
    assert_eq!(run["struck"], 0, "{run}");
    assert_eq!(run["unreadable"], 1, "{run}");
    assert_eq!(run["unreachable"], 0, "{run}");
    let told = instance.unread_files().await.unwrap();
    let text = told["description"].as_str().unwrap();
    assert!(text.contains(&hashes[0]), "{text}");
    assert!(!text.contains("upload it again"), "{text}");

    s3.answer_heads();
    assert_eq!(instance.check_later().await["verified"], 8);
    assert_eq!(instance.unread_files().await, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_that_goes_away_during_a_check_makes_no_file_unreadable() {
    let instance = Instance::start(&[]).await;
    instance.files(6).await;
    instance.arm("hold:blob-read", Some("3"));
    let away = instance.dir.path().join("away");
    let (run, ()) = tokio::join!(instance.run("blob-integrity"), async {
        instance.when_held().await;
        std::fs::rename(instance.folder(), &away).unwrap();
        instance.app.faults.clear(None);
    });
    assert_eq!(run["verified"], 2, "{run}");
    assert_eq!(run["struck"], 0, "{run}");
    assert_eq!(run["unreadable"], 0, "{run}");
    assert_eq!(run["unreachable"], 1, "{run}");
    std::fs::rename(&away, instance.folder()).unwrap();
    assert_eq!(instance.unread_files().await, None);
}

#[tokio::test]
async fn a_file_deleted_while_it_is_read_is_missing_and_not_unreadable() {
    let instance = Instance::start(&[]).await;
    let hashes = instance.files(2).await;
    instance.arm("damage:blob-unreadable", Some(&hashes.join(",")));
    std::fs::remove_file(instance.file(&hashes[0])).unwrap();
    let run = instance.run("blob-integrity").await;
    assert_eq!(run["struck"], 1, "{run}");
    // The witness: the same failure of a file that is there.
    assert_eq!(run["unreadable"], 1, "{run}");
}

#[tokio::test]
async fn an_unreadable_file_is_told_until_it_reads_is_uploaded_or_is_gone() {
    let instance = Instance::start(&[]).await;
    let hashes = instance.files(4).await;
    let file = |at: usize| instance.file(&hashes[at]);
    assert_eq!(instance.check_later().await["verified"], 4);
    assert_eq!(instance.unread_files().await, None);

    readable(&file(0), false);
    readable(&file(2), false);
    assert_eq!(instance.check_later().await["unreadable"], 2);
    let told = instance.unread_files().await.unwrap();
    assert_eq!(told["reference"], "unreadable");
    assert_eq!(told["title"], "2 files can't be read");
    let text = told["description"].as_str().unwrap();
    for expected in [&hashes[0], &hashes[2], "2 files", "upload it again"] {
        assert!(text.contains(expected), "{expected}: {text}");
    }
    assert!(
        !text.contains(instance.dir.path().to_str().unwrap()),
        "{text}"
    );

    readable(&file(0), true);
    std::fs::remove_file(file(2)).unwrap();
    let run = instance.check_later().await;
    assert_eq!((&run["verified"], &run["struck"]), (&json!(3), &json!(1)));
    assert_eq!(instance.unread_files().await, None);

    let bytes = instance.fetch(&hashes[1]).await.bytes;
    readable(&file(1), false);
    assert_eq!(instance.check_later().await["unreadable"], 1);
    assert!(instance.unread_files().await.is_some());
    instance.stored(&bytes).await;
    assert_eq!(instance.unread_files().await, None);
    assert_eq!(instance.check_later().await["verified"], 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_stopped_during_a_check_still_knows_the_file_it_could_not_read() {
    let instance = Arc::new(Instance::start(&[]).await);
    let hashes = instance.files(5).await;
    readable(&instance.file(&hashes[0]), false);
    instance.arm("hold:blob-read", Some("2"));
    let checking = instance.clone();
    let run = tokio::spawn(async move { checking.run("blob-integrity").await });
    instance.when_held().await;
    run.abort();
    instance.app.close().await;

    let again = restarted(&instance, &[]).await;
    let attention = again.call(Method::GET, "/attention", None).await;
    assert_eq!(
        file_concern(attention).unwrap()["title"],
        "A file can't be read"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_with_no_copy_recorded_that_never_answers_leaves_the_others_checked() {
    let instance = Instance::start(&[]).await;
    let hashes = instance.files(5).await;
    let lost = instance.file(&hashes[0]);
    let bytes = std::fs::read(&lost).unwrap();
    std::fs::remove_file(&lost).unwrap();
    assert_eq!(instance.run("blob-integrity").await["struck"], 1);
    std::fs::write(&lost, vec![b'x'; bytes.len()]).unwrap();
    instance.arm("store-check-deadline", Some("200"));
    instance.arm("hold:blob-read", Some("1"));

    let run = instance.check_later().await;
    assert_eq!(run["verified"], 4, "{run}");
    assert_eq!(run["unreachable"], 0, "{run}");
}

#[tokio::test]
async fn files_with_no_copy_recorded_that_do_not_read_leave_the_others_checked_in_every_run() {
    let instance = Instance::start(&[]).await;
    let hashes = instance.files(6).await;
    let lost: Vec<PathBuf> = hashes[..3].iter().map(|hash| instance.file(hash)).collect();
    let bytes: Vec<Vec<u8>> = lost
        .iter()
        .map(|file| std::fs::read(file).unwrap())
        .collect();
    for file in &lost {
        std::fs::remove_file(file).unwrap();
    }
    assert_eq!(instance.run("blob-integrity").await["struck"], 3);
    for (file, bytes) in lost.iter().zip(&bytes) {
        std::fs::write(file, bytes).unwrap();
        readable(file, false);
    }

    for _ in 0..2 {
        let run = instance.check_later().await;
        assert_eq!(run["verified"], 3, "{run}");
        assert_eq!(run["unreachable"], 0, "{run}");
    }

    // The witness: they were tried, and are found once they read.
    for file in &lost {
        readable(file, true);
    }
    assert_eq!(instance.check_later().await["verified"], 6);
}

#[tokio::test(flavor = "multi_thread")]
async fn late_answers_with_a_good_one_between_them_leave_no_store_out_of_the_waiting_deletions() {
    let s3 = FakeS3::start().await;
    let env = s3.settings(BUCKET, "blobs");
    let instance = Instance::start(&pairs(&env)).await;
    let hashes = instance.files(5).await;
    instance.run("blob-replicate").await;
    // In the order the run takes them.
    for hash in &hashes {
        instance.dropped_with_its_bytes_left(hash, "disk").await;
        instance.app.clock.advance(1).unwrap();
    }
    for late in [0, 1, 3] {
        s3.fail_heads(&object_key(&s3, "blobs", &hashes[late]), None);
    }
    instance.arm("store-check-deadline", Some("200"));

    instance.run("blob-integrity").await;
    let left: Vec<bool> = hashes
        .iter()
        .map(|hash| instance.file(hash).is_file())
        .collect();
    assert_eq!(left, [true, true, false, true, false]);
}

#[tokio::test]
async fn a_drop_is_not_confirmed_by_a_copy_the_last_check_could_not_read() {
    let backup = TempDir::new().unwrap();
    let path = backup.path().to_str().unwrap();
    let instance = Instance::start(&[("MARFA_BACKUP_PATH", path)]).await;
    let hash = instance.stored(b"read from the disk alone").await;
    instance.run("blob-replicate").await;
    let second = instance.backup_folder_file(&hash).await;
    let door = format!("/blobs/{hash}/copies/{}", instance.disk().await);

    readable(&second, false);
    assert_eq!(instance.check_later().await["unreadable"], 1);
    let refused = instance.call(Method::DELETE, &door, None).await;
    assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
    assert_eq!(refused.code(), "copies_below_minimum");
    assert_eq!(refused.body["error"]["details"]["live"], 1);
    assert!(instance.file(&hash).is_file());

    // The witness: the same copy confirms the drop once a check has read it.
    readable(&second, true);
    assert_eq!(instance.check_later().await["verified"], 2);
    let dropped = instance.call(Method::DELETE, &door, None).await;
    assert_eq!(dropped.status, StatusCode::OK, "{}", dropped.body);
}

#[tokio::test]
async fn a_waiting_deletion_leaves_whole_bytes_while_the_other_copy_does_not_read() {
    let backup = TempDir::new().unwrap();
    let path = backup.path().to_str().unwrap();
    let instance = Instance::start(&[("MARFA_BACKUP_PATH", path)]).await;
    let hash = instance
        .stored(b"whole on the disk, unread in the folder")
        .await;
    instance.run("blob-replicate").await;
    instance.dropped_with_its_bytes_left(&hash, "disk").await;
    readable(&instance.backup_folder_file(&hash).await, false);
    instance.arm("fail:blob-delete", None);
    assert_eq!(instance.check_later().await["unreadable"], 1);
    instance.app.faults.clear(Some("fail:blob-delete"));

    instance.check_later().await;
    assert!(instance.file(&hash).is_file());
    assert_eq!(instance.copies(&hash).await.len(), 2);
}

#[tokio::test]
async fn a_damaged_file_and_an_unreadable_one_are_told_in_an_entry_each() {
    let instance = Instance::start(&[]).await;
    let hashes = instance.files(2).await;
    std::fs::write(instance.file(&hashes[0]), b"FILE 0").unwrap();
    readable(&instance.file(&hashes[1]), false);
    let run = instance.check_later().await;
    assert_eq!((&run["struck"], &run["unreadable"]), (&json!(1), &json!(1)));

    let told = file_concerns(&instance.call(Method::GET, "/attention", None).await);
    let named: Vec<_> = told
        .iter()
        .map(|entry| (&entry["reference"], &entry["title"]))
        .collect();
    assert_eq!(
        named,
        [
            (&json!("damaged"), &json!("A file is damaged")),
            (&json!("unreadable"), &json!("A file can't be read")),
        ]
    );
    for (entry, hash) in told.iter().zip(&hashes) {
        assert!(entry["description"].as_str().unwrap().contains(hash));
    }
}
