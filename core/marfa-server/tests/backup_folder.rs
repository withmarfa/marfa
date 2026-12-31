use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode, header};
use marfa_server::app::App;
use marfa_server::http::{control, public};
use marfa_server::settings::{Accepted, Environment, Settings};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

const DAY_MS: u64 = 24 * 3_600_000;

struct Instance {
    data: TempDir,
    app: Arc<App>,
    public: Router,
    control: Router,
    writer: String,
}

fn settings(data: &Path, folder: &Path, more: &[(&str, &str)]) -> Accepted {
    let database = data.join("marfa.db");
    let blobs = data.join("blobs");
    let socket = data.join("s.sock");
    let blobs_set = more.iter().any(|(name, _)| *name == "MARFA_BLOB_PATH");
    let mut pairs = vec![("MARFA_DATABASE_PATH", database.to_str().unwrap())];
    if !blobs_set {
        pairs.push(("MARFA_BLOB_PATH", blobs.to_str().unwrap()));
    }
    pairs.extend([
        ("MARFA_CONTROL_SOCKET", socket.to_str().unwrap()),
        ("MARFA_BACKUP_PATH", folder.to_str().unwrap()),
        ("MARFA_BACKUP_INTERVAL_SECONDS", "31536000"),
        ("MARFA_TEST_HOOKS", "true"),
        ("MARFA_RATE_LIMIT_ENABLED", "false"),
    ]);
    pairs.extend_from_slice(more);
    Settings::read(Environment::from_pairs(&pairs)).unwrap()
}

impl Instance {
    async fn start(folder: &Path) -> Instance {
        Instance::start_in(TempDir::new().unwrap(), folder).await
    }

    async fn start_in(data: TempDir, folder: &Path) -> Instance {
        let app = App::start(settings(data.path(), folder, &[]))
            .await
            .unwrap();
        let mut instance = Instance {
            public: public(app.clone()),
            control: control(app.clone()),
            app,
            data,
            writer: String::new(),
        };
        let (status, minted) = instance
            .local(
                Method::POST,
                "/keys",
                Some(json!({
                    "label": "writer",
                    "source": format!("writer-{}", uuid::Uuid::now_v7()),
                    "permissions": ["items.purge"],
                    "type_permissions": { "*": "write" },
                })),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{minted}");
        instance.writer = minted["key"].as_str().unwrap().to_string();
        instance
    }

    async fn send(
        &self,
        router: &Router,
        request: axum::http::request::Builder,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let (request, body) = match body {
            Some(body) => (
                request.header(header::CONTENT_TYPE, "application/json"),
                Body::from(body.to_string()),
            ),
            None => (request, Body::empty()),
        };
        let response = router
            .clone()
            .oneshot(request.body(body).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn local(&self, method: Method, path: &str, body: Option<Value>) -> (StatusCode, Value) {
        let request = Request::builder().method(method).uri(path);
        self.send(&self.control, request, body).await
    }

    async fn as_writer(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::AUTHORIZATION, format!("Bearer {}", self.writer));
        self.send(&self.public, request, body).await
    }

    fn id(&self) -> String {
        self.app.instance_id.clone()
    }

    async fn file(&self, bytes: &[u8]) -> (String, String) {
        let request = Request::builder()
            .method(Method::POST)
            .uri("/blobs")
            .header(header::CONTENT_TYPE, "text/plain")
            .header(header::AUTHORIZATION, format!("Bearer {}", self.writer))
            .body(Body::from(bytes.to_vec()))
            .unwrap();
        let response = self.public.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let uploaded: Value = serde_json::from_slice(&body).unwrap();
        let hash = uploaded["hash"].as_str().unwrap().to_string();
        let (status, made) = self
            .as_writer(
                Method::POST,
                "/items",
                Some(json!({
                    "type": "core.file",
                    "properties": { "blob_ref": hash, "mime_type": "text/plain" },
                })),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{made}");
        (hash, made["item"]["id"].as_str().unwrap().to_string())
    }

    async fn note(&self, title: &str) -> String {
        let (status, made) = self
            .as_writer(
                Method::POST,
                "/items",
                Some(json!({ "type": "core.note", "properties": { "title": title } })),
            )
            .await;
        assert_eq!(status, StatusCode::CREATED, "{made}");
        made["item"]["id"].as_str().unwrap().to_string()
    }

    async fn unname(&self, item: &str) {
        let (status, body) = self
            .as_writer(Method::DELETE, &format!("/items/{item}"), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (status, body) = self
            .as_writer(Method::POST, &format!("/items/{item}/purge"), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    async fn back_up(&self) -> (StatusCode, Value) {
        self.local(Method::POST, "/backups", None).await
    }

    async fn health(&self) -> Value {
        let (status, body) = self.local(Method::GET, "/health", None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["backups"].clone()
    }

    async fn run(&self, job: &str) -> Value {
        let (status, body) = self
            .local(Method::POST, &format!("/housekeeping/{job}/run"), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn bytes_of(&self, hash: &str) -> Option<Vec<u8>> {
        let request = Request::builder()
            .method(Method::GET)
            .uri(format!("/blobs/{hash}"))
            .header(header::AUTHORIZATION, format!("Bearer {}", self.writer))
            .body(Body::empty())
            .unwrap();
        let response = self.public.clone().oneshot(request).await.unwrap();
        if response.status() != StatusCode::OK {
            return None;
        }
        Some(
            to_bytes(response.into_body(), usize::MAX)
                .await
                .unwrap()
                .to_vec(),
        )
    }

    async fn restore(&self, instance: &str, name: &str) -> (StatusCode, Value) {
        self.local(
            Method::POST,
            &format!("/backups/{instance}/{name}/restore"),
            None,
        )
        .await
    }
}

fn copy_of(folder: &Path, instance: &str, hash: &str) -> PathBuf {
    let hex = hash.trim_start_matches("sha256:");
    let area = match instance {
        "" => folder.to_path_buf(),
        instance => folder.join("files").join(instance),
    };
    area.join(&hex[0..4]).join(hex)
}

fn manifest_of(path: &Path) -> Value {
    let backup: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(backup["format"], "marfa-backup", "{backup}");
    backup["archive"].clone()
}

fn names_in(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = match fs::read_dir(folder) {
        Ok(entries) => entries
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect(),
        Err(_) => Vec::new(),
    };
    names.sort();
    names
}

#[tokio::test]
async fn a_backup_holds_each_file_once_and_restores_whole_into_a_fresh_install_elsewhere() {
    let folder = TempDir::new().unwrap();
    let origin = Instance::start(folder.path()).await;
    let note = origin.note("kept in the folder").await;
    let (replicated, _) = origin.file(b"a file replication copied first").await;
    origin.run("blob-replicate").await;
    assert!(copy_of(folder.path(), &origin.id(), &replicated).is_file());
    let (kept, file_item) = origin.file(b"a file the backup copies itself").await;
    assert!(!copy_of(folder.path(), &origin.id(), &kept).exists());

    let (status, body) = origin.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let name = body["backup"]["name"].as_str().unwrap().to_string();
    let own = folder.path().join("backups").join(origin.id());
    assert_eq!(names_in(&own), std::slice::from_ref(&name));
    for (hash, bytes) in [
        (&kept, &b"a file the backup copies itself"[..]),
        (&replicated, &b"a file replication copied first"[..]),
    ] {
        assert_eq!(
            fs::read(copy_of(folder.path(), &origin.id(), hash)).unwrap(),
            bytes
        );
    }
    let health = origin.health().await;
    assert_eq!(health["status"], "ok", "{health}");
    assert_eq!(health["destination"], "folder", "{health}");

    let (status, body) = origin.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let area = folder.path().join("files").join(origin.id());
    let copies: usize = names_in(&area)
        .iter()
        .filter(|name| name.len() == 4)
        .map(|shard| names_in(&area.join(shard)).len())
        .sum();
    assert_eq!(copies, 2);

    let fresh = Instance::start(folder.path()).await;
    assert_ne!(fresh.id(), origin.id());
    let (status, listed) = fresh.local(Method::GET, "/backups", None).await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert!(
        listed["data"]
            .as_array()
            .unwrap()
            .iter()
            .any(|backup| backup["name"] == name.as_str() && backup["instance_id"] == origin.id()),
        "{listed}"
    );
    let origin_id = origin.id();
    drop(origin);
    let (status, answer) = fresh.restore(&origin_id, &name).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["blobs_missing"], json!([]), "{answer}");
    for item in [&note, &file_item] {
        let (status, body) = fresh
            .as_writer(Method::GET, &format!("/items/{item}"), None)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    assert_eq!(
        fresh.bytes_of(&kept).await.unwrap(),
        b"a file the backup copies itself"
    );
    assert_eq!(
        fresh.bytes_of(&replicated).await.unwrap(),
        b"a file replication copied first"
    );
}

#[tokio::test]
async fn a_folder_gone_at_a_run_fails_it_without_making_it_and_the_next_run_once_it_is_back_succeeds()
 {
    let parent = TempDir::new().unwrap();
    let folder = parent.path().join("disk");
    fs::create_dir(&folder).unwrap();
    let instance = Instance::start(&folder).await;
    instance.note("before the disk went").await;

    let away = parent.path().join("away");
    fs::rename(&folder, &away).unwrap();
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert!(!folder.exists());
    let health = instance.health().await;
    assert_eq!(health["status"], "failing", "{health}");
    assert_eq!(health["failures"], 1, "{health}");

    fs::create_dir(&folder).unwrap();
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert!(names_in(&folder).is_empty());
    let replicated = instance.run("blob-replicate").await;
    assert_eq!(replicated["result"]["copied"], 0, "{replicated}");
    assert!(names_in(&folder).is_empty());

    fs::remove_dir(&folder).unwrap();
    fs::rename(&away, &folder).unwrap();
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let health = instance.health().await;
    assert_eq!(health["status"], "ok", "{health}");
    assert_eq!(health["failures"], 0, "{health}");
}

#[tokio::test]
async fn a_full_disk_mid_archive_or_mid_file_leaves_nothing_half_written_and_the_next_run_succeeds()
{
    let folder = TempDir::new().unwrap();
    let instance = Instance::start(folder.path()).await;
    instance.note("a note").await;
    let own = folder.path().join("backups").join(instance.id());
    let tmp = folder.path().join("files").join(instance.id()).join("tmp");

    instance
        .app
        .faults
        .set("fail:backup-folder-write", None)
        .unwrap();
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert!(
        body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("No space left on device"),
        "{body}"
    );
    assert!(names_in(&own).is_empty(), "{:?}", names_in(&own));
    assert_eq!(instance.health().await["status"], "failing");

    let (file, _) = instance
        .file(&b"a file larger than one chunk ".repeat(20_000))
        .await;
    instance.app.faults.clear(None);
    instance
        .app
        .faults
        .set("fail:backup-folder-write", Some("1"))
        .unwrap();
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert!(
        body["error"]["message"].as_str().unwrap().contains(&file),
        "{body}"
    );
    assert!(names_in(&own).is_empty(), "{:?}", names_in(&own));
    // The staged copy goes on a blocking task once its write fails.
    for _ in 0..100 {
        if names_in(&tmp).is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(names_in(&tmp).is_empty(), "{:?}", names_in(&tmp));
    assert!(!copy_of(folder.path(), &instance.id(), &file).exists());
    assert_eq!(instance.health().await["failures"], 2);

    instance.app.faults.clear(None);
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(names_in(&own).len(), 1);
    assert!(copy_of(folder.path(), &instance.id(), &file).is_file());
    assert_eq!(instance.health().await["status"], "ok");
}

#[tokio::test]
async fn what_a_process_that_ended_left_half_written_is_cleared_by_the_next_run_and_never_listed() {
    let folder = TempDir::new().unwrap();
    let instance = Instance::start(folder.path()).await;
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let name = body["backup"]["name"].as_str().unwrap().to_string();
    let own = folder.path().join("backups").join(instance.id());
    let tmp = folder.path().join("files").join(instance.id()).join("tmp");
    let left = format!(".{name}.0190a1b2-c3d4-7e5f-8a9b-0c1d2e3f4a5b.partial");
    fs::write(own.join(&left), b"half a backup").unwrap();
    let staged = uuid::Uuid::new_v7(uuid::Timestamp::from_unix(
        uuid::NoContext,
        1_700_000_000,
        0,
    ));
    fs::write(tmp.join(staged.to_string()), b"half a file").unwrap();

    let (status, listed) = instance.local(Method::GET, "/backups", None).await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed["data"].as_array().unwrap().len(), 1, "{listed}");

    instance.note("a change").await;
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!own.join(&left).exists());
    assert!(names_in(&tmp).is_empty(), "{:?}", names_in(&tmp));
    assert_eq!(names_in(&own).len(), 2);
}

#[tokio::test]
async fn a_backup_being_written_is_never_listed_until_it_is_whole() {
    let folder = TempDir::new().unwrap();
    let instance = Arc::new(Instance::start(folder.path()).await);
    instance.note("a note").await;
    instance.app.faults.set("hold:backup:put", None).unwrap();
    let running = instance.clone();
    let run = tokio::spawn(async move { running.back_up().await });
    let began = std::time::Instant::now();
    while !instance
        .app
        .faults
        .list()
        .iter()
        .any(|fault| fault.waiting > 0)
    {
        assert!(began.elapsed() < std::time::Duration::from_secs(10));
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    let own = folder.path().join("backups").join(instance.id());
    let parts = folder.path().join("backup-parts").join(instance.id());
    assert!(names_in(&own).is_empty(), "{:?}", names_in(&own));
    let (writing, stored): (Vec<String>, Vec<String>) = names_in(&parts)
        .into_iter()
        .partition(|name| name.starts_with('.'));
    assert!(!stored.is_empty());
    assert!(
        stored.iter().all(|name| name.ends_with(".ndjson.gz")),
        "{stored:?}"
    );
    assert_eq!(writing.len(), 1, "{writing:?}");
    let (status, listed) = instance.local(Method::GET, "/backups", None).await;
    assert_eq!(status, StatusCode::OK, "{listed}");
    assert_eq!(listed["data"], json!([]), "{listed}");

    instance.app.faults.clear(Some("hold:backup:put"));
    let (status, body) = run.await.unwrap();
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        names_in(&own),
        [body["backup"]["name"].as_str().unwrap().to_string()]
    );
}

#[tokio::test]
async fn a_restore_missing_a_files_copy_names_it_and_restores_nothing() {
    let folder = TempDir::new().unwrap();
    let origin = Instance::start(folder.path()).await;
    let note = origin.note("not restored alone").await;
    let (lost, _) = origin.file(b"a copy someone deleted").await;
    let (status, body) = origin.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let name = body["backup"]["name"].as_str().unwrap().to_string();
    let origin_id = origin.id();
    fs::remove_file(copy_of(folder.path(), &origin_id, &lost)).unwrap();
    drop(origin);

    let fresh = Instance::start(folder.path()).await;
    let (status, refused) = fresh.restore(&origin_id, &name).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(
        refused["error"]["code"], "backup_files_missing",
        "{refused}"
    );
    assert_eq!(
        refused["error"]["details"]["missing_blobs"],
        json!([lost]),
        "{refused}"
    );
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains(&lost),
        "{refused}"
    );
    let (status, body) = fresh
        .as_writer(Method::GET, &format!("/items/{note}"), None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

#[tokio::test]
async fn a_file_deleted_after_a_backup_named_it_stays_in_the_folder_until_thinning_drops_that_backup()
 {
    let folder = TempDir::new().unwrap();
    let instance = Instance::start(folder.path()).await;
    let (status, body) = instance
        .local(
            Method::PATCH,
            "/config",
            Some(json!({ "blob_cleanup_grace_seconds": 0 })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (file, item) = instance.file(b"named only by the first backup").await;
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    instance.unname(&item).await;
    let copy = copy_of(folder.path(), &instance.id(), &file);

    let on_disk = copy_of(&instance.data.path().join("blobs"), "", &file);
    for _ in 0..2 {
        instance.run("blob-orphans").await;
    }
    assert!(copy.is_file());
    assert!(on_disk.is_file());

    instance.app.clock.pause(true);
    for day in 1..=32 {
        instance.app.clock.advance(DAY_MS).unwrap();
        let (status, body) = instance.back_up().await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["removed"], u64::from(day == 32), "{body}");
    }
    for _ in 0..2 {
        instance.run("blob-orphans").await;
    }
    assert!(!copy.exists());
    assert!(!on_disk.exists());
}

#[tokio::test]
async fn a_recorded_folder_missing_at_start_leaves_the_start_alone_and_fails_each_backup() {
    let parent = TempDir::new().unwrap();
    let folder = parent.path().join("disk");
    fs::create_dir(&folder).unwrap();
    let first = Instance::start(&folder).await;
    let (status, body) = first.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    first.app.close().await;
    let Instance { data, .. } = first;

    let away = parent.path().join("away");
    fs::rename(&folder, &away).unwrap();
    let again = Instance::start_in(data, &folder).await;
    let (status, body) = again.back_up().await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert!(!folder.exists());
    assert_eq!(again.health().await["status"], "failing");

    fs::rename(&away, &folder).unwrap();
    let (status, body) = again.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn a_seed_for_both_destinations_or_a_folder_it_would_lose_refuses_and_a_missing_folder_is_reported()
 {
    let data = TempDir::new().unwrap();
    let elsewhere = TempDir::new().unwrap();
    let database = data.path().join("marfa.db");
    let refused = |more: &[(&str, &str)]| {
        let mut pairs = vec![
            ("MARFA_TEST_HOOKS", "true"),
            ("MARFA_DATABASE_PATH", database.to_str().unwrap()),
        ];
        pairs.extend_from_slice(more);
        Settings::read(Environment::from_pairs(&pairs))
            .err()
            .map(|refused| refused.lines.join("\n"))
            .unwrap_or_default()
    };
    let both = refused(&[
        ("MARFA_BACKUP_PATH", elsewhere.path().to_str().unwrap()),
        ("MARFA_OBJECT_STORE_BUCKET", "bucket"),
    ]);
    assert!(
        both.contains("MARFA_OBJECT_STORE_BUCKET") && both.contains("MARFA_BACKUP_PATH"),
        "{both}"
    );
    assert!(!refused(&[("MARFA_BACKUP_PATH", "backups")]).is_empty());
    let inside = data.path().join("backups");
    let lost = refused(&[("MARFA_BACKUP_PATH", inside.to_str().unwrap())]);
    assert!(lost.contains("inside the data directory"), "{lost}");

    let missing = elsewhere.path().join("not mounted");
    let app = App::start(settings(data.path(), &missing, &[]))
        .await
        .unwrap();
    let trouble = app.blobs.trouble().unwrap();
    assert!(trouble.contains("does not exist"), "{trouble}");
    assert!(!missing.exists());
}

#[tokio::test]
async fn a_file_no_store_can_read_is_recorded_lost_and_the_backup_still_goes_ahead() {
    let folder = TempDir::new().unwrap();
    let origin = Instance::start(folder.path()).await;
    let note = origin.note("backed up beside a lost file").await;
    let (lost, _) = origin.file(b"a file whose only copy went").await;
    let (kept, _) = origin.file(b"a file still on the disk").await;
    origin.app.faults.set("lose:blob", Some(&lost)).unwrap();

    let (status, body) = origin.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["outcome"], "put", "{body}");
    assert_eq!(body["blobs_lost"], json!([lost]), "{body}");
    let name = body["backup"]["name"].as_str().unwrap().to_string();
    let file = folder.path().join("backups").join(origin.id()).join(&name);
    let manifest = manifest_of(&file);
    assert_eq!(manifest["file_count"], 2, "{manifest}");
    let files = files_listed(folder.path(), &origin.id(), &file);
    assert_eq!(listed(&files, &lost)["state"], "lost", "{files:?}");
    assert_eq!(listed(&files, &kept)["state"], "not_carried", "{files:?}");
    assert!(copy_of(folder.path(), &origin.id(), &kept).is_file());
    assert!(!copy_of(folder.path(), &origin.id(), &lost).exists());
    let health = origin.health().await;
    assert_eq!(health["status"], "failing", "{health}");
    assert_eq!(health["last_backup"], name.as_str(), "{health}");
    assert!(
        health["last_error"].as_str().unwrap().contains(&lost),
        "{health}"
    );

    let fresh = Instance::start(folder.path()).await;
    let (status, answer) = fresh.restore(&origin.id(), &name).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["blobs_missing"], json!([lost]), "{answer}");
    let (status, body) = fresh
        .as_writer(Method::GET, &format!("/items/{note}"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        fresh.bytes_of(&kept).await.unwrap(),
        b"a file still on the disk"
    );

    origin.app.faults.clear(None);
    let (status, body) = origin.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["blobs_lost"], json!([]), "{body}");
    assert!(copy_of(folder.path(), &origin.id(), &lost).is_file());
    assert_eq!(origin.health().await["status"], "ok");
}

#[tokio::test]
async fn a_read_that_fails_is_not_a_lost_file_but_an_altered_copy_is() {
    let folder = TempDir::new().unwrap();
    let origin = Instance::start(folder.path()).await;
    let (unread, _) = origin.file(b"a file the disk cannot read just now").await;
    origin
        .app
        .faults
        .set("damage:blob-unreadable", Some(&unread))
        .unwrap();
    let (status, body) = origin.back_up().await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert!(
        body["error"]["message"].as_str().unwrap().contains(&unread),
        "{body}"
    );
    let backups = folder.path().join("backups").join(origin.id());
    assert!(names_in(&backups).is_empty());
    origin.app.faults.clear(None);

    let (altered, _) = origin.file(b"a file whose only copy changed").await;
    origin
        .app
        .faults
        .set("damage:blob", Some(&altered))
        .unwrap();
    let (status, body) = origin.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["blobs_lost"], json!([altered]), "{body}");
    assert!(copy_of(folder.path(), &origin.id(), &unread).is_file());
    assert!(!copy_of(folder.path(), &origin.id(), &altered).exists());
}

#[tokio::test]
async fn a_restore_that_lacks_a_copy_refuses_before_it_reads_any_file() {
    let folder = TempDir::new().unwrap();
    let origin = Instance::start(folder.path()).await;
    let (gone, _) = origin.file(b"a copy someone deleted").await;
    let (other, _) = origin.file(b"a copy still in the folder").await;
    let (status, body) = origin.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let name = body["backup"]["name"].as_str().unwrap().to_string();
    fs::remove_file(copy_of(folder.path(), &origin.id(), &gone)).unwrap();

    let fresh = Instance::start(folder.path()).await;
    let (status, refused) = fresh.restore(&origin.id(), &name).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(
        refused["error"]["details"]["missing_blobs"],
        json!([gone]),
        "{refused}"
    );
    let blobs = fresh.data.path().join("blobs");
    assert!(!copy_of(&blobs, "", &other).exists());
    let tmp = blobs.join("tmp");
    for _ in 0..250 {
        if names_in(&tmp).is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(names_in(&tmp), Vec::<String>::new());
}

#[tokio::test]
async fn a_restore_that_meets_a_copy_altered_to_the_same_size_names_it_and_places_nothing() {
    let folder = TempDir::new().unwrap();
    let origin = Instance::start(folder.path()).await;
    let note = origin.note("not restored past an altered copy").await;
    let (altered, _) = origin.file(b"a copy someone changed").await;
    let (other, _) = origin.file(b"a copy still whole").await;
    let (status, body) = origin.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let name = body["backup"]["name"].as_str().unwrap().to_string();
    let copy = copy_of(folder.path(), &origin.id(), &altered);
    let mut bytes = fs::read(&copy).unwrap();
    bytes[0] ^= 0xff;
    fs::write(&copy, &bytes).unwrap();

    let fresh = Instance::start(folder.path()).await;
    let (status, refused) = fresh.restore(&origin.id(), &name).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(
        refused["error"]["code"], "backup_files_missing",
        "{refused}"
    );
    assert_eq!(
        refused["error"]["details"]["missing_blobs"],
        json!([altered]),
        "{refused}"
    );
    let blobs = fresh.data.path().join("blobs");
    assert!(copy_of(folder.path(), &origin.id(), &other).is_file());
    assert!(!copy_of(&blobs, "", &other).exists());
    assert!(!copy_of(&blobs, "", &altered).exists());
    assert!(fresh.bytes_of(&other).await.is_none());
    let (status, body) = fresh
        .as_writer(Method::GET, &format!("/items/{note}"), None)
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

#[tokio::test]
async fn a_rollback_reads_only_the_files_the_disk_lacks_and_needs_room_only_for_them() {
    let folder = TempDir::new().unwrap();
    let instance = Instance::start(folder.path()).await;
    let (status, body) = instance
        .local(
            Method::PATCH,
            "/config",
            Some(json!({ "disk_reserve_bytes": 100_000 })),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let big = vec![b'x'; 1_000_000];
    let (held, _) = instance.file(&big).await;
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let name = body["backup"]["name"].as_str().unwrap().to_string();

    instance
        .app
        .faults
        .set("free:blobs", Some("300000"))
        .unwrap();
    let (status, answer) = instance.restore(&instance.id(), &name).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["blobs_missing"], json!([]), "{answer}");
    assert_eq!(instance.bytes_of(&held).await.unwrap(), big);
}

#[tokio::test]
async fn a_folder_on_the_servers_volume_that_would_leave_less_than_the_reserve_says_so_in_health() {
    let folder = TempDir::new().unwrap();
    let instance = Instance::start(folder.path()).await;
    let (file, _) = instance.file(b"a file the folder has no room for").await;
    instance
        .app
        .faults
        .set("free:backups", Some("2097152"))
        .unwrap();

    let replicated = instance.run("blob-replicate").await;
    assert_eq!(replicated["outcome"], "failed", "{replicated}");
    assert_eq!(replicated["result"]["copied"], 0, "{replicated}");
    let health = instance.health().await;
    let told = health["store_error"].as_str().unwrap();
    assert!(told.contains("has 2 MiB free"), "{told}");
    assert!(
        told.contains("disk reserve of 128 MiB (disk_reserve_bytes)"),
        "{told}"
    );
    assert!(!copy_of(folder.path(), &instance.id(), &file).exists());

    instance
        .app
        .faults
        .set("free:backups", Some("1073741824"))
        .unwrap();
    let replicated = instance.run("blob-replicate").await;
    assert_eq!(replicated["outcome"], "succeeded", "{replicated}");
    assert!(copy_of(folder.path(), &instance.id(), &file).is_file());
}

#[tokio::test]
async fn an_archive_that_would_leave_less_than_the_reserve_on_the_servers_volume_is_not_written() {
    let folder = TempDir::new().unwrap();
    let instance = Instance::start(folder.path()).await;
    instance.note("a note").await;
    let own = folder.path().join("backups").join(instance.id());
    let parts = folder.path().join("backup-parts").join(instance.id());
    instance
        .app
        .faults
        .set("free:backups", Some("2097152"))
        .unwrap();

    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    let told = body["error"]["message"].as_str().unwrap();
    assert!(told.contains("has 2 MiB free"), "{told}");
    assert!(
        told.contains("disk reserve of 128 MiB (disk_reserve_bytes)"),
        "{told}"
    );
    assert!(names_in(&own).is_empty(), "{:?}", names_in(&own));
    assert!(names_in(&parts).is_empty(), "{:?}", names_in(&parts));
    let tmp = instance.data.path().join("blobs").join("tmp");
    for _ in 0..250 {
        if names_in(&tmp).is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(names_in(&tmp), Vec::<String>::new());

    // The witness: the same run with room puts the archive.
    instance
        .app
        .faults
        .set("free:backups", Some("1073741824"))
        .unwrap();
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(names_in(&own).len(), 1);
    assert!(!names_in(&parts).is_empty());
}

#[tokio::test]
async fn a_replaced_disk_is_refused_until_the_owner_adopts_it_and_then_backs_up_afresh() {
    let parent = TempDir::new().unwrap();
    let folder = parent.path().join("disk");
    fs::create_dir(&folder).unwrap();
    let instance = Instance::start(&folder).await;
    let (file, _) = instance.file(b"a file the old disk held").await;
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, stores) = instance.local(Method::GET, "/blobs/stores", None).await;
    assert_eq!(status, StatusCode::OK, "{stores}");
    let old = stores["data"]
        .as_array()
        .unwrap()
        .iter()
        .find(|store| store["kind"] == "folder")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();

    let (status, refused) = instance
        .local(Method::POST, "/backups/folder/adopt", None)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");

    fs::rename(&folder, parent.path().join("old disk")).unwrap();
    let (status, refused) = instance
        .local(Method::POST, "/backups/folder/adopt", None)
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{refused}");
    assert!(!folder.exists());

    fs::create_dir(&folder).unwrap();
    let (status, refused) = instance.back_up().await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{refused}");
    let says = refused["error"]["message"].as_str().unwrap();
    assert!(says.contains("marfa backups folder adopt"), "{refused}");
    let health = instance.health().await;
    assert!(
        health["last_error"]
            .as_str()
            .unwrap()
            .contains("marfa backups folder adopt"),
        "{health}"
    );

    let (status, adopted) = instance
        .local(Method::POST, "/backups/folder/adopt", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{adopted}");
    assert_eq!(adopted["replaced_store_id"], old.as_str(), "{adopted}");
    assert_eq!(adopted["backups_forgotten"], 1, "{adopted}");
    let new = adopted["store_id"].as_str().unwrap().to_string();
    assert_ne!(new, old);
    let (_, stores) = instance.local(Method::GET, "/blobs/stores", None).await;
    let of = |id: &str| {
        stores["data"]
            .as_array()
            .unwrap()
            .iter()
            .find(|store| store["id"] == id)
            .cloned()
            .unwrap()
    };
    assert!(of(&old)["detached_at"].is_string(), "{stores}");
    assert!(of(&new)["detached_at"].is_null(), "{stores}");
    assert_eq!(of(&new)["locator"], of(&old)["locator"], "{stores}");
    let (status, copies) = instance
        .local(Method::GET, &format!("/blobs/{file}/copies"), None)
        .await;
    assert_eq!(status, StatusCode::OK, "{copies}");
    assert!(
        copies["data"]
            .as_array()
            .unwrap()
            .iter()
            .all(|copy| copy["store_id"] != old.as_str()),
        "{copies}"
    );
    assert_eq!(
        instance.bytes_of(&file).await.unwrap(),
        b"a file the old disk held"
    );

    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(copy_of(&folder, &instance.id(), &file).is_file());
    assert_eq!(instance.health().await["status"], "ok");

    instance.app.close().await;
    let Instance { data, .. } = instance;
    let again = Instance::start_in(data, &folder).await;
    let (status, body) = again.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn an_adopt_that_cannot_claim_the_folder_forgets_nothing_and_adopts_once_it_is_writable() {
    use std::os::unix::fs::PermissionsExt;

    let parent = TempDir::new().unwrap();
    let folder = parent.path().join("disk");
    fs::create_dir(&folder).unwrap();
    let instance = Instance::start(&folder).await;
    let (file, _) = instance.file(b"a file the old disk held").await;
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, before) = instance.local(Method::GET, "/blobs/stores", None).await;
    fs::rename(&folder, parent.path().join("old disk")).unwrap();
    fs::create_dir(&folder).unwrap();
    let _locked = marfa_acl::testing::locked(&folder, 0o555);

    let (status, refused) = instance
        .local(Method::POST, "/backups/folder/adopt", None)
        .await;
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{refused}");
    assert_eq!(
        refused["error"]["code"], "blob_store_unavailable",
        "{refused}"
    );
    let says = refused["error"]["message"].as_str().unwrap();
    assert!(says.contains("nothing was adopted"), "{refused}");
    assert!(says.contains("writable"), "{refused}");
    assert!(!says.contains("forgotten"), "{refused}");
    let (_, after) = instance.local(Method::GET, "/blobs/stores", None).await;
    assert_eq!(after, before, "a refused claim changed the stores record");

    let (status, adopted) = instance
        .local(Method::POST, "/backups/folder/adopt", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{adopted}");
    assert_eq!(adopted["backups_forgotten"], 1, "{adopted}");
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(copy_of(&folder, &instance.id(), &file).is_file());
}

#[tokio::test]
async fn an_adopt_whose_folder_cannot_take_its_marker_says_the_old_store_was_forgotten_and_finishes_once_it_is_writable()
 {
    use std::os::unix::fs::PermissionsExt;

    let parent = TempDir::new().unwrap();
    let folder = parent.path().join("disk");
    fs::create_dir(&folder).unwrap();
    let instance = Arc::new(Instance::start(&folder).await);
    let (file, _) = instance.file(b"a file the old disk held").await;
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    fs::rename(&folder, parent.path().join("old disk")).unwrap();
    fs::create_dir(&folder).unwrap();

    instance.app.faults.set("hold:stores-swap", None).unwrap();
    let adopting = tokio::spawn({
        let instance = instance.clone();
        async move {
            instance
                .local(Method::POST, "/backups/folder/adopt", None)
                .await
        }
    });
    let began = std::time::Instant::now();
    while !instance
        .app
        .faults
        .list()
        .iter()
        .any(|fault| fault.waiting > 0)
    {
        assert!(began.elapsed() < std::time::Duration::from_secs(10));
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    let area = fs::read_dir(folder.join("files"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let _locked = marfa_acl::testing::locked(&area, 0o555);
    instance.app.faults.clear(Some("hold:stores-swap"));
    let (status, refused) = adopting.await.unwrap();
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{refused}");
    let says = refused["error"]["message"].as_str().unwrap();
    assert!(says.contains("were forgotten"), "{refused}");
    assert!(says.contains("writable"), "{refused}");
    assert!(!says.contains("marfa backups folder adopt"), "{refused}");
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");

    fs::set_permissions(&area, fs::Permissions::from_mode(0o755)).unwrap();
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(copy_of(&folder, &instance.id(), &file).is_file());
}

async fn until_held(instance: &Instance) {
    let began = std::time::Instant::now();
    while !instance
        .app
        .faults
        .list()
        .iter()
        .any(|fault| fault.waiting > 0)
    {
        assert!(began.elapsed() < std::time::Duration::from_secs(10));
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
}

async fn adopted_without_its_marker(parent: &Path) -> (Arc<Instance>, PathBuf, String) {
    let folder = parent.join("disk");
    fs::create_dir(&folder).unwrap();
    let instance = Arc::new(Instance::start(&folder).await);
    let (file, _) = instance.file(b"a file the old disk held").await;
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    fs::rename(&folder, parent.join("old disk")).unwrap();
    fs::create_dir(&folder).unwrap();

    instance.app.faults.set("hold:stores-swap", None).unwrap();
    let adopting = tokio::spawn({
        let instance = instance.clone();
        async move {
            instance
                .local(Method::POST, "/backups/folder/adopt", None)
                .await
        }
    });
    until_held(&instance).await;
    let area = fs::read_dir(folder.join("files"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let locked = marfa_acl::testing::locked(&area, 0o555);
    instance.app.faults.clear(Some("hold:stores-swap"));
    let (status, refused) = adopting.await.unwrap();
    drop(locked);
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{refused}");
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("could not take the new store's marker"),
        "{refused}"
    );
    assert!(area.join(".marfa-store.pending").is_file());
    assert!(!area.join(".marfa-store").exists());
    let taken = fs::File::open(&area).unwrap().try_lock();
    assert!(
        matches!(taken, Err(fs::TryLockError::WouldBlock)),
        "the folder's lock was let go before the adopt's claim became its marker: {taken:?}"
    );
    (instance, area, file)
}

#[tokio::test]
async fn an_adopt_whose_marker_waits_while_the_disk_is_away_settles_and_the_folder_takes_its_marker_once_it_is_back()
 {
    let parent = TempDir::new().unwrap();
    let (instance, area, file) = adopted_without_its_marker(parent.path()).await;
    let folder = parent.path().join("disk");
    let away = parent.path().join("away");
    fs::rename(&folder, &away).unwrap();
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert!(
        instance.app.blobs.settled(),
        "a files area that is not there kept the record in doubt"
    );
    let waiting = fs::read_dir(away.join("files"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert!(waiting.join(".marfa-store.pending").is_file());
    assert!(!waiting.join(".marfa-store").exists());

    fs::rename(&away, &folder).unwrap();
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(instance.app.blobs.settled());
    assert!(area.join(".marfa-store").is_file());
    assert!(!area.join(".marfa-store.pending").exists());
    assert!(copy_of(&folder, &instance.id(), &file).is_file());
}

#[tokio::test]
async fn a_held_claim_whose_marker_is_already_in_place_settles_as_taken() {
    let parent = TempDir::new().unwrap();
    let (instance, area, file) = adopted_without_its_marker(parent.path()).await;
    // A rename that landed before the sync after it failed.
    fs::rename(area.join(".marfa-store.pending"), area.join(".marfa-store")).unwrap();
    let (status, body) = instance.back_up().await;
    assert_eq!(
        status,
        StatusCode::OK,
        "a held claim whose marker was already in place was tried again for good: {body}"
    );
    assert!(instance.app.blobs.settled());
    assert!(copy_of(&parent.path().join("disk"), &instance.id(), &file).is_file());
}

#[tokio::test]
async fn a_held_claim_whose_pending_marker_went_away_lets_the_record_settle() {
    let parent = TempDir::new().unwrap();
    let (instance, area, _) = adopted_without_its_marker(parent.path()).await;
    fs::remove_file(area.join(".marfa-store.pending")).unwrap();
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert!(
        instance.app.blobs.settled(),
        "a held claim whose pending marker went away kept the record in doubt: {body}"
    );
    let (status, adopted) = instance
        .local(Method::POST, "/backups/folder/adopt", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{adopted}");
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn an_adopt_recorded_before_a_restart_with_the_disk_away_gives_the_folder_its_marker_once_it_is_back()
 {
    let parent = TempDir::new().unwrap();
    let (instance, area, file) = adopted_without_its_marker(parent.path()).await;
    let instance = Arc::into_inner(instance).unwrap();
    instance.app.close().await;
    let Instance { data, .. } = instance;
    let folder = parent.path().join("disk");
    let away = parent.path().join("away");
    fs::rename(&folder, &away).unwrap();
    let again = Instance::start_in(data, &folder).await;
    let (status, body) = again.back_up().await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");

    fs::rename(&away, &folder).unwrap();
    let (status, body) = again.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(area.join(".marfa-store").is_file());
    assert!(!area.join(".marfa-store.pending").exists());
    assert!(copy_of(&folder, &again.id(), &file).is_file());
}

#[tokio::test]
async fn a_blank_disk_put_in_place_of_one_whose_adopt_marker_waits_can_be_adopted() {
    let parent = TempDir::new().unwrap();
    let (instance, _, file) = adopted_without_its_marker(parent.path()).await;
    let folder = parent.path().join("disk");
    let away = parent.path().join("away");
    fs::rename(&folder, &away).unwrap();
    fs::create_dir(&folder).unwrap();
    let (status, refused) = instance.back_up().await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{refused}");

    let (status, adopted) = instance
        .local(Method::POST, "/backups/folder/adopt", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{adopted}");
    let waiting = fs::read_dir(away.join("files"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let claimed = fs::read_to_string(waiting.join(".marfa-store.pending")).unwrap();
    assert_eq!(adopted["replaced_store_id"], claimed.trim(), "{adopted}");
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let area = folder.join("files").join(instance.id());
    assert_eq!(
        fs::read_to_string(area.join(".marfa-store"))
            .unwrap()
            .trim(),
        adopted["store_id"].as_str().unwrap()
    );
    assert!(copy_of(&folder, &instance.id(), &file).is_file());
}

#[tokio::test]
async fn a_files_area_whose_waiting_claim_another_server_holds_says_so_and_not_that_it_is_away() {
    let parent = TempDir::new().unwrap();
    let (instance, area, file) = adopted_without_its_marker(parent.path()).await;
    let instance = Arc::into_inner(instance).unwrap();
    instance.app.close().await;
    let Instance { data, .. } = instance;
    let folder = parent.path().join("disk");
    let away = parent.path().join("away");
    fs::rename(&folder, &away).unwrap();
    let again = Instance::start_in(data, &folder).await;
    fs::rename(&away, &folder).unwrap();
    // A copy of the instance that started meanwhile took the folder's lock.
    let held = fs::File::open(&area).unwrap();
    held.try_lock().unwrap();

    let health = again.health().await;
    assert_eq!(health["status"], "failing", "{health}");
    let told = health["store_error"].as_str().unwrap();
    assert!(told.contains("open in another Marfa server"), "{health}");
    assert!(!told.contains("is not there"), "{health}");
    let concerns = again.backup_concerns().await;
    let store = concerns
        .iter()
        .find(|concern| concern["reference"] == "store")
        .unwrap();
    assert_eq!(
        store["title"], "The backup folder is open in another Marfa server",
        "{store}"
    );
    assert!(
        store["description"]
            .as_str()
            .unwrap()
            .contains("open in another Marfa server"),
        "{store}"
    );

    let (status, refused) = again.back_up().await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{refused}");
    let says = refused["error"]["message"].as_str().unwrap();
    assert!(says.contains("open in another Marfa server"), "{refused}");
    assert!(!says.contains("is not there"), "{refused}");
    assert!(area.join(".marfa-store.pending").is_file());

    drop(held);
    let health = again.health().await;
    assert!(health["store_error"].is_null(), "{health}");
    assert!(
        !again
            .backup_references()
            .await
            .contains(&"store".to_string())
    );
    let (status, body) = again.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(area.join(".marfa-store").is_file());
    assert!(copy_of(&folder, &again.id(), &file).is_file());
}

#[tokio::test]
async fn an_adopt_whose_record_outcome_is_unknown_keeps_its_claim_held_when_the_record_cannot_be_read()
 {
    let parent = TempDir::new().unwrap();
    let folder = parent.path().join("disk");
    fs::create_dir(&folder).unwrap();
    let instance = Arc::new(Instance::start(&folder).await);
    let (file, _) = instance.file(b"a file the old disk held").await;
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    fs::rename(&folder, parent.path().join("old disk")).unwrap();
    fs::create_dir(&folder).unwrap();

    instance.app.faults.set("hold:folder-settle", None).unwrap();
    instance
        .app
        .faults
        .set("fail:stores-record-lost", None)
        .unwrap();
    let adopting = tokio::spawn({
        let instance = instance.clone();
        async move {
            instance
                .local(Method::POST, "/backups/folder/adopt", None)
                .await
        }
    });
    until_held(&instance).await;
    let area = fs::read_dir(folder.join("files"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    instance.app.faults.set("refuse:read", None).unwrap();
    instance.app.faults.clear(Some("hold:folder-settle"));
    let (status, refused) = adopting.await.unwrap();
    instance.app.faults.clear(Some("refuse:read"));
    instance.app.faults.clear(Some("fail:stores-record-lost"));
    assert_ne!(status, StatusCode::OK, "{refused}");
    assert!(area.join(".marfa-store.pending").is_file());
    let taken = fs::File::open(&area).unwrap().try_lock();
    assert!(
        matches!(taken, Err(fs::TryLockError::WouldBlock)),
        "the folder's lock was let go before the adopt's claim was settled: {taken:?}"
    );
    drop(taken);

    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(area.join(".marfa-store").is_file());
    assert!(!area.join(".marfa-store.pending").exists());
    assert!(copy_of(&folder, &instance.id(), &file).is_file());
}

#[tokio::test]
async fn an_adopt_whose_record_outcome_is_unknown_holds_the_folder_until_its_claim_is_settled() {
    let parent = TempDir::new().unwrap();
    let folder = parent.path().join("disk");
    fs::create_dir(&folder).unwrap();
    let instance = Arc::new(Instance::start(&folder).await);
    let (file, _) = instance.file(b"a file the old disk held").await;
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    fs::rename(&folder, parent.path().join("old disk")).unwrap();
    fs::create_dir(&folder).unwrap();

    instance.app.faults.set("hold:folder-settle", None).unwrap();
    instance
        .app
        .faults
        .set("fail:stores-record-lost", None)
        .unwrap();
    let adopting = tokio::spawn({
        let instance = instance.clone();
        async move {
            instance
                .local(Method::POST, "/backups/folder/adopt", None)
                .await
        }
    });
    until_held(&instance).await;
    let area = fs::read_dir(folder.join("files"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert!(area.join(".marfa-store.pending").is_file());
    // A copy of the instance starting now would take the folder's lock as this does.
    let taken = fs::File::open(&area).unwrap().try_lock();
    instance.app.faults.clear(Some("hold:folder-settle"));
    let (status, refused) = adopting.await.unwrap();
    instance.app.faults.clear(Some("fail:stores-record-lost"));
    assert!(
        matches!(taken, Err(fs::TryLockError::WouldBlock)),
        "the folder's lock was let go before the adopt's claim was settled: {taken:?}"
    );
    assert_ne!(status, StatusCode::OK, "{refused}");
    assert!(area.join(".marfa-store").is_file());
    assert!(!area.join(".marfa-store.pending").exists());
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(copy_of(&folder, &instance.id(), &file).is_file());
}

#[tokio::test]
async fn an_adopt_that_records_nothing_and_cannot_take_its_claim_back_says_so_and_settles_it_later()
{
    use std::os::unix::fs::PermissionsExt;

    let parent = TempDir::new().unwrap();
    let folder = parent.path().join("disk");
    fs::create_dir(&folder).unwrap();
    let instance = Arc::new(Instance::start(&folder).await);
    let (file, _) = instance.file(b"a file the old disk held").await;
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    fs::rename(&folder, parent.path().join("old disk")).unwrap();
    fs::create_dir(&folder).unwrap();

    instance.app.faults.set("hold:stores-record", None).unwrap();
    let adopting = tokio::spawn({
        let instance = instance.clone();
        async move {
            instance
                .local(Method::POST, "/backups/folder/adopt", None)
                .await
        }
    });
    let began = std::time::Instant::now();
    while !instance
        .app
        .faults
        .list()
        .iter()
        .any(|fault| fault.waiting > 0)
    {
        assert!(began.elapsed() < std::time::Duration::from_secs(10));
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    let area = fs::read_dir(folder.join("files"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let pending = area.join(".marfa-store.pending");
    assert!(pending.is_file());
    let _locked = marfa_acl::testing::locked(&area, 0o555);
    instance.app.faults.set("fail:stores-record", None).unwrap();
    instance.app.faults.clear(Some("hold:stores-record"));
    let (status, refused) = adopting.await.unwrap();
    instance.app.faults.clear(Some("fail:stores-record"));
    assert_ne!(status, StatusCode::OK, "{refused}");
    let says = refused["error"]["message"].as_str().unwrap();
    assert!(says.contains("Nothing was adopted"), "{refused}");
    assert!(says.contains("was not undone"), "{refused}");
    assert!(pending.is_file());
    let taken = fs::File::open(&area).unwrap().try_lock();
    assert!(
        matches!(taken, Err(fs::TryLockError::WouldBlock)),
        "the folder's lock was let go before the adopt's claim was taken back: {taken:?}"
    );
    drop(taken);
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert!(
        pending.is_file(),
        "a claim was removed while its folder refused writes"
    );

    fs::set_permissions(&area, fs::Permissions::from_mode(0o755)).unwrap();
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert!(
        !pending.exists(),
        "the claim was not settled once the folder took writes"
    );
    let (status, adopted) = instance
        .local(Method::POST, "/backups/folder/adopt", None)
        .await;
    assert_eq!(status, StatusCode::OK, "{adopted}");
    assert_eq!(adopted["backups_forgotten"], 1, "{adopted}");
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(copy_of(&folder, &instance.id(), &file).is_file());
}

impl Instance {
    async fn backup_concerns(&self) -> Vec<Value> {
        let (status, body) = self.local(Method::GET, "/attention", None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["data"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|concern| concern["kind"] == "backup")
            .cloned()
            .collect()
    }

    async fn backup_references(&self) -> Vec<String> {
        self.backup_concerns()
            .await
            .iter()
            .map(|concern| concern["reference"].as_str().unwrap().to_string())
            .collect()
    }

    async fn attention_kinds(&self) -> Vec<String> {
        let (_, body) = self.local(Method::GET, "/attention", None).await;
        body["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|concern| concern["kind"].as_str().unwrap().to_string())
            .collect()
    }
}

#[tokio::test]
async fn a_folder_whose_disk_goes_away_is_said_at_once_with_the_files_that_wait_and_clears_once_it_is_back()
 {
    let parent = TempDir::new().unwrap();
    let folder = parent.path().join("disk");
    fs::create_dir(&folder).unwrap();
    let instance = Instance::start(&folder).await;
    let (file, _) = instance.file(b"a file waiting for its second copy").await;

    let health = instance.health().await;
    assert_eq!(health["status"], "ok", "{health}");
    assert_eq!(health["store_error"], Value::Null, "{health}");
    assert!(instance.backup_concerns().await.is_empty());

    let away = parent.path().join("away");
    fs::rename(&folder, &away).unwrap();
    let health = instance.health().await;
    assert_eq!(health["status"], "failing", "{health}");
    assert!(
        health["store_error"]
            .as_str()
            .unwrap()
            .contains("is not there"),
        "{health}"
    );
    let concerns = instance.backup_concerns().await;
    assert_eq!(concerns.len(), 1, "{concerns:?}");
    assert_eq!(concerns[0]["reference"], "store");
    assert_eq!(concerns[0]["title"], "The backup folder is not there");

    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(instance.backup_references().await, ["store"]);
    let concerns = instance.backup_concerns().await;
    assert!(
        concerns[0]["description"]
            .as_str()
            .unwrap()
            .contains("The last backup run failed too."),
        "{concerns:?}"
    );

    let replicated = instance.run("blob-replicate").await;
    assert_eq!(replicated["outcome"], "failed", "{replicated}");
    assert_eq!(replicated["result"]["copied"], 0, "{replicated}");
    assert_eq!(replicated["result"]["remaining"], 1, "{replicated}");
    let health = instance.health().await;
    assert_eq!(health["copies_waiting"], 1, "{health}");
    let concerns = instance.backup_concerns().await;
    assert!(
        concerns[0]["description"]
            .as_str()
            .unwrap()
            .contains("1 file waits for its second copy"),
        "{concerns:?}"
    );
    assert!(
        !instance
            .attention_kinds()
            .await
            .contains(&"job".to_string()),
        "the failed replication is told once"
    );
    let (status, body) = instance.local(Method::GET, "/health", None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["status"], "degraded", "{body}");

    fs::rename(&away, &folder).unwrap();
    let replicated = instance.run("blob-replicate").await;
    assert_eq!(replicated["outcome"], "succeeded", "{replicated}");
    assert_eq!(replicated["result"]["remaining"], 0, "{replicated}");
    assert!(copy_of(&folder, &instance.id(), &file).is_file());
    let health = instance.health().await;
    assert_eq!(health["store_error"], Value::Null, "{health}");
    assert_eq!(health["copies_waiting"], 0, "{health}");
    assert_eq!(instance.backup_references().await, ["run"]);
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let health = instance.health().await;
    assert_eq!(health["status"], "ok", "{health}");
    assert!(instance.backup_concerns().await.is_empty());
}

#[tokio::test]
async fn a_files_area_that_comes_back_without_its_staging_folder_takes_the_waiting_copy_in_the_next_run()
 {
    let parent = TempDir::new().unwrap();
    let folder = parent.path().join("disk");
    fs::create_dir(&folder).unwrap();
    let instance = Instance::start(&folder).await;
    instance.file(b"a file made before the disk went").await;

    let away = parent.path().join("away");
    fs::rename(&folder, &away).unwrap();
    let (waiting, _) = instance.file(b"a file made while the disk was away").await;
    let replicated = instance.run("blob-replicate").await;
    assert_eq!(replicated["outcome"], "failed", "{replicated}");

    // The disk returns with its files area intact but its staging folder gone.
    fs::rename(&away, &folder).unwrap();
    let staging = folder.join("files").join(instance.id()).join("tmp");
    fs::remove_dir(&staging).unwrap();

    let replicated = instance.run("blob-replicate").await;
    assert_eq!(replicated["outcome"], "succeeded", "{replicated}");
    assert_eq!(replicated["result"]["remaining"], 0, "{replicated}");
    assert!(copy_of(&folder, &instance.id(), &waiting).is_file());
    let health = instance.health().await;
    assert_eq!(health["store_error"], Value::Null, "{health}");
    assert_eq!(health["copies_waiting"], 0, "{health}");
    assert!(staging.is_dir());
}

#[cfg(debug_assertions)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_whose_mount_hangs_is_told_as_not_answering_within_the_health_deadline() {
    let folder = TempDir::new().unwrap();
    let instance = Instance::start(folder.path()).await;
    instance.app.faults.set("hold:disk-probe", None).unwrap();
    let began = std::time::Instant::now();
    let health = instance.health().await;
    assert!(began.elapsed() < std::time::Duration::from_millis(2_900));
    assert_eq!(health["status"], "failing", "{health}");
    assert!(
        health["store_error"]
            .as_str()
            .unwrap()
            .contains("did not answer in time"),
        "{health}"
    );
    let concerns = instance.backup_concerns().await;
    assert_eq!(concerns.len(), 1, "{concerns:?}");
    assert_eq!(concerns[0]["title"], "The backup folder is not answering");

    // The witness: once the mount answers, the same folder is quiet again.
    instance.app.faults.clear(Some("hold:disk-probe"));
    let mut quiet = false;
    for _ in 0..50 {
        if instance.health().await["store_error"].is_null() {
            quiet = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(quiet, "the folder was never told as answering again");
}

#[tokio::test]
async fn a_folder_with_nothing_waiting_and_a_clean_backup_says_nothing_in_attention() {
    let folder = TempDir::new().unwrap();
    let instance = Instance::start(folder.path()).await;
    instance.file(b"copied").await;
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    instance.run("blob-replicate").await;
    let health = instance.health().await;
    assert_eq!(health["status"], "ok", "{health}");
    assert!(instance.attention_kinds().await.is_empty());
}

#[tokio::test]
async fn a_backup_taken_by_hand_that_failed_is_in_attention_until_the_next_one_is_put() {
    let parent = TempDir::new().unwrap();
    let folder = parent.path().join("disk");
    fs::create_dir(&folder).unwrap();
    let instance = Instance::start(&folder).await;
    instance.note("kept").await;

    let away = parent.path().join("away");
    fs::rename(&folder, &away).unwrap();
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
    assert_eq!(instance.backup_references().await, ["store"]);

    fs::rename(&away, &folder).unwrap();
    assert_eq!(instance.backup_references().await, ["run"]);
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(instance.backup_concerns().await.is_empty());
}

#[tokio::test]
async fn a_backup_that_lost_a_file_is_in_attention_as_a_run_that_lost_files() {
    let folder = TempDir::new().unwrap();
    let instance = Instance::start(folder.path()).await;
    let (file, _) = instance.file(b"a file every store loses").await;
    for path in [
        copy_of(&instance.data.path().join("blobs"), "", &file),
        copy_of(folder.path(), &instance.id(), &file),
    ] {
        let _ = fs::remove_file(path);
    }
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let concerns = instance.backup_concerns().await;
    assert_eq!(concerns.len(), 1, "{concerns:?}");
    assert_eq!(concerns[0]["reference"], "run");
    assert!(
        concerns[0]["description"]
            .as_str()
            .unwrap()
            .contains("without 1 file"),
        "{concerns:?}"
    );
}

#[tokio::test]
async fn backups_turned_off_by_interval_are_told_apart_from_having_no_destination() {
    let folder = TempDir::new().unwrap();
    let data = TempDir::new().unwrap();
    let app = App::start(settings(
        data.path(),
        folder.path(),
        &[("MARFA_BACKUP_INTERVAL_SECONDS", "0")],
    ))
    .await
    .unwrap();
    let instance = Instance {
        public: public(app.clone()),
        control: control(app.clone()),
        app,
        data,
        writer: String::new(),
    };
    let health = instance.health().await;
    assert_eq!(health["status"], "off", "{health}");
    assert_eq!(health["reason"], "turned_off", "{health}");
    assert_eq!(health["destination"], "folder", "{health}");
    let concerns = instance.backup_concerns().await;
    assert_eq!(concerns.len(), 1, "{concerns:?}");
    assert_eq!(concerns[0]["reference"], "turned_off");
    assert_eq!(concerns[0]["title"], "Scheduled backups are turned off");
}

fn files_listed(folder: &Path, instance: &str, path: &Path) -> Vec<Value> {
    use std::io::Read;
    let backup: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    let part = backup["parts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|part| part["entry"] == "files.ndjson.gz")
        .unwrap();
    let bytes = fs::read(
        folder
            .join("backup-parts")
            .join(instance)
            .join(format!("{}.ndjson.gz", part["sha256"].as_str().unwrap())),
    )
    .unwrap();
    let mut text = String::new();
    flate2::read::GzDecoder::new(&bytes[..])
        .read_to_string(&mut text)
        .unwrap();
    text.lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn listed<'a>(files: &'a [Value], hash: &str) -> &'a Value {
    files.iter().find(|line| line["hash"] == hash).unwrap()
}

#[tokio::test]
async fn a_backup_asked_for_during_an_adopt_says_an_adopt_is_running() {
    let parent = TempDir::new().unwrap();
    let folder = parent.path().join("disk");
    fs::create_dir(&folder).unwrap();
    let instance = Arc::new(Instance::start(&folder).await);
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    fs::rename(&folder, parent.path().join("old disk")).unwrap();
    fs::create_dir(&folder).unwrap();

    instance.app.faults.set("hold:folder-claim", None).unwrap();
    let adopting = tokio::spawn({
        let instance = instance.clone();
        async move {
            instance
                .local(Method::POST, "/backups/folder/adopt", None)
                .await
        }
    });
    let began = std::time::Instant::now();
    while !instance
        .app
        .faults
        .list()
        .iter()
        .any(|fault| fault.waiting > 0)
    {
        assert!(began.elapsed() < std::time::Duration::from_secs(10));
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    let (status, busy) = instance.back_up().await;
    instance.app.faults.clear(None);
    let (adopted, answer) = adopting.await.unwrap();
    assert_eq!(status, StatusCode::CONFLICT, "{busy}");
    assert_eq!(
        busy["error"]["message"],
        "An adopt of the backup folder is running; try again once it ends."
    );
    assert_eq!(adopted, StatusCode::OK, "{answer}");
    let (status, body) = instance.back_up().await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

impl Instance {
    async fn backup_job(&self) -> Value {
        let (_, listed) = self.local(Method::GET, "/housekeeping", None).await;
        let jobs = listed["data"].as_array().unwrap();
        jobs.iter()
            .find(|job| job["name"] == "backup")
            .unwrap()
            .clone()
    }

    fn scheduled(self: &Arc<Instance>) -> tokio::task::JoinHandle<Value> {
        let instance = self.clone();
        tokio::spawn(async move { instance.run("backup").await })
    }
}

const STILL: Duration = Duration::from_secs(2);

async fn hold_the_next_read(instance: &Instance) {
    until_held(instance).await;
    instance.app.faults.clear(Some("hold:blob-read"));
    instance.app.faults.set("hold:blob-read", None).unwrap();
}

#[tokio::test]
async fn a_backup_that_goes_on_copying_past_its_deadline_is_recorded_as_it_ends() {
    let folder = TempDir::new().unwrap();
    let instance = Arc::new(Instance::start(folder.path()).await);
    for file in 0..5 {
        instance.file(format!("file {file}").as_bytes()).await;
    }
    let deadline = STILL.as_millis().to_string();
    let faults = &instance.app.faults;
    faults.set("deadline:backup", Some(&deadline)).unwrap();
    faults.set("hold:blob-read", None).unwrap();
    let began = Instant::now();
    let running = instance.scheduled();
    for _ in 0..4 {
        tokio::time::sleep(STILL * 2 / 5).await;
        hold_the_next_read(&instance).await;
    }
    until_held(&instance).await;
    assert!(began.elapsed() > STILL * 3 / 2);

    let job = instance.backup_job().await;
    assert!(job["running_since"].is_string(), "{job}");
    assert_eq!(job["last_outcome"], Value::Null, "{job}");
    assert_eq!(instance.health().await["status"], "ok");
    assert!(instance.attention_kinds().await.is_empty());
    let (status, refused) = instance
        .local(Method::POST, "/housekeeping/backup/run", None)
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");

    faults.clear(Some("hold:blob-read"));
    let ran = running.await.unwrap();
    assert_eq!(ran["outcome"], "succeeded", "{ran}");
    assert_eq!(ran["result"]["outcome"], "put", "{ran}");
    let job = instance.backup_job().await;
    assert_eq!(job["last_outcome"], "succeeded", "{job}");
    assert_eq!(job["last_started_at"], ran["started_at"]);
    assert_eq!(job["last_finished_at"], ran["finished_at"]);
    assert!(instance.attention_kinds().await.is_empty());
}

#[tokio::test]
async fn a_backup_that_fails_past_its_deadline_is_recorded_with_its_own_cause() {
    let folder = TempDir::new().unwrap();
    let instance = Arc::new(Instance::start(folder.path()).await);
    for file in 0..5 {
        instance.file(format!("file {file}").as_bytes()).await;
    }
    let deadline = STILL.as_millis().to_string();
    let faults = &instance.app.faults;
    faults.set("deadline:backup", Some(&deadline)).unwrap();
    faults.set("hold:blob-read", None).unwrap();
    let began = Instant::now();
    let running = instance.scheduled();
    for _ in 0..4 {
        tokio::time::sleep(STILL * 2 / 5).await;
        hold_the_next_read(&instance).await;
    }
    until_held(&instance).await;
    assert!(began.elapsed() > STILL * 3 / 2);
    faults.set("fail:backup-folder-write", None).unwrap();
    faults.clear(Some("hold:blob-read"));
    let ran = running.await.unwrap();
    assert_eq!(ran["outcome"], "failed", "{ran}");
    let error = ran["error"].as_str().unwrap();
    assert!(error.contains("No space left on device"), "{error}");
    assert_eq!(instance.backup_references().await, ["run"]);
}

#[tokio::test]
async fn a_backup_that_stands_still_is_failed_and_the_next_run_says_so_until_it_ends() {
    let folder = TempDir::new().unwrap();
    let instance = Arc::new(Instance::start(folder.path()).await);
    instance.note("kept").await;
    let faults = &instance.app.faults;
    faults.set("deadline:backup", Some("300")).unwrap();
    faults.set("hold:backup:read", None).unwrap();
    let ran = instance.run("backup").await;
    assert_eq!(ran["outcome"], "failed", "{ran}");
    let error = ran["error"].as_str().unwrap();
    assert!(error.contains("made no progress for 300 ms"), "{error}");
    let reported = instance.attention_kinds().await;
    assert_eq!(reported.len(), 2, "the job and its fault: {reported:?}");

    let next = instance.run("backup").await;
    assert_eq!(next["outcome"], "failed", "{next}");
    let error = next["error"].as_str().unwrap();
    assert!(error.contains("has not ended"), "{error}");
    assert_eq!(instance.attention_kinds().await, reported);

    faults.clear(None);
    let began = Instant::now();
    while instance.health().await["last_backup"].is_null() {
        assert!(began.elapsed() < Duration::from_secs(10));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let after = instance.run("backup").await;
    assert_eq!(after["outcome"], "succeeded", "{after}");
    // The fault the stalled run raised is listed for a day.
    assert_eq!(instance.attention_kinds().await, ["fault"]);
}
