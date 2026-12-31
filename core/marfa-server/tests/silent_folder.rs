use std::fs;
use std::io::Write as _;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode, header};
use futures_util::future::join_all;
use marfa_server::app::App;
use marfa_server::http::{control, public};
use marfa_server::settings::{Environment, Settings};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

// The server waits 15 seconds for a folder, so what is asked of one that is known to be silent
// ends well within them.
const AT_ONCE: Duration = Duration::from_secs(10);
const MORE_THAN_ITS_THREADS: usize = 300;
const TAR: &str = "application/x-tar";
const JSON: &str = "application/json";

struct Instance {
    data: TempDir,
    app: Arc<App>,
    control: Router,
    public: Router,
    key: String,
}

struct Reply {
    status: StatusCode,
    body: Value,
    bytes: Vec<u8>,
    took: Duration,
}

impl Reply {
    fn refused(&self) -> (StatusCode, &str) {
        (
            self.status,
            self.body["error"]["code"].as_str().unwrap_or(""),
        )
    }
}

// A blob folder whose marker is a named pipe: work that looks at the marker keeps its thread.
struct Silence {
    marker: PathBuf,
    pipe: PathBuf,
    store: String,
}

impl Drop for Silence {
    fn drop(&mut self) {
        let back = self.marker.with_extension("back");
        fs::write(&back, &self.store).unwrap();
        fs::rename(&back, &self.marker).unwrap();
        // A pipe that no reader has open refuses a writer that does not wait.
        while let Ok(mut writer) = fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(&self.pipe)
        {
            std::thread::sleep(Duration::from_millis(5));
            let _ = writer.write_all(b"");
        }
    }
}

impl Instance {
    async fn start(backups: &Path) -> Arc<Instance> {
        let data = TempDir::new().unwrap();
        let database = data.path().join("marfa.db");
        let blobs = data.path().join("blobs");
        let socket = data.path().join("s.sock");
        let settings = Settings::read(Environment::from_pairs(&[
            ("MARFA_DATABASE_PATH", database.to_str().unwrap()),
            ("MARFA_BLOB_PATH", blobs.to_str().unwrap()),
            ("MARFA_CONTROL_SOCKET", socket.to_str().unwrap()),
            ("MARFA_BACKUP_PATH", backups.to_str().unwrap()),
            ("MARFA_BACKUP_INTERVAL_SECONDS", "31536000"),
            ("MARFA_TEST_HOOKS", "true"),
            ("MARFA_RATE_LIMIT_ENABLED", "false"),
        ]));
        let app = App::start(settings.unwrap()).await.unwrap();
        let mut instance = Instance {
            control: control(app.clone()),
            public: public(app.clone()),
            app,
            data,
            key: String::new(),
        };
        let writer = json!({
            "label": "writer", "source": "writer", "type_permissions": { "*": "write" },
        });
        let minted = instance.post("/keys", writer).await;
        assert_eq!(minted.status, StatusCode::CREATED, "{}", minted.body);
        instance.key = minted.body["key"].as_str().unwrap().to_string();
        Arc::new(instance)
    }

    async fn send(&self, method: Method, path: &str, body: Vec<u8>, kind: &str) -> Reply {
        let began = Instant::now();
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::CONTENT_TYPE, kind);
        let keyed = path == "/blobs" || path.starts_with("/items") || path.starts_with("/export");
        let (router, request) = if keyed {
            let key = format!("Bearer {}", self.key);
            (&self.public, request.header(header::AUTHORIZATION, key))
        } else {
            (&self.control, request)
        };
        let request = request.body(Body::from(body)).unwrap();
        let response = router.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), usize::MAX).await;
        let bytes = bytes.unwrap_or_default().to_vec();
        Reply {
            status,
            body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
            bytes,
            took: began.elapsed(),
        }
    }

    async fn get(&self, path: &str) -> Reply {
        self.send(Method::GET, path, Vec::new(), JSON).await
    }

    async fn post(&self, path: &str, body: Value) -> Reply {
        let body = body.to_string().into_bytes();
        self.send(Method::POST, path, body, JSON).await
    }

    async fn note(&self, body: &str) -> Reply {
        let note = json!({ "type": "core.note", "properties": { "body": body } });
        self.post("/items", note).await
    }

    async fn unnamed(&self, bytes: Vec<u8>) -> String {
        let stored = self.send(Method::POST, "/blobs", bytes, "text/plain").await;
        assert_eq!(stored.status, StatusCode::CREATED, "{}", stored.body);
        stored.body["hash"].as_str().unwrap().to_string()
    }

    async fn file(&self, bytes: Vec<u8>) -> String {
        let hash = self.unnamed(bytes).await;
        let named = self.note(&format!("![bytes]({hash})")).await;
        assert_eq!(named.status, StatusCode::CREATED, "{}", named.body);
        hash
    }

    async fn run(&self, job: &str) -> Reply {
        self.post(&format!("/housekeeping/{job}/run"), json!({}))
            .await
    }

    fn arm(&self, fault: &str, arg: Option<&str>) {
        self.app.faults.set(fault, arg).unwrap();
    }

    async fn when_held(&self, hold: &str) {
        let began = Instant::now();
        let waits = || {
            self.app
                .faults
                .list()
                .into_iter()
                .find(|fault| fault.name == hold)
        };
        while waits().is_none_or(|fault| fault.waiting == 0) {
            assert!(began.elapsed() < AT_ONCE, "nothing was held");
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    fn silence(&self) -> Silence {
        let marker = self.data.path().join("blobs/.marfa-store");
        let pipe = self.data.path().join("pipe");
        let store = fs::read_to_string(&marker).unwrap();
        let made = std::process::Command::new("mkfifo").arg(&pipe).status();
        assert!(made.unwrap().success());
        fs::remove_file(&marker).unwrap();
        fs::hard_link(&pipe, &marker).unwrap();
        Silence {
            marker,
            pipe,
            store,
        }
    }

    // Every thread the folder may use waits for it, and the server knows that it is silent.
    async fn silenced(&self, hash: &str) -> Silence {
        let silence = self.silence();
        let path = format!("/blobs/{hash}");
        let reads = join_all((0..MORE_THAN_ITS_THREADS).map(|_| self.get(&path))).await;
        for read in reads {
            assert_eq!(read.status, StatusCode::SERVICE_UNAVAILABLE);
        }
        silence
    }

    async fn archive(&self) -> Vec<u8> {
        let exported = self.get("/export?format=archive&files=true").await;
        assert_eq!(exported.status, StatusCode::OK, "{}", exported.body);
        exported.bytes
    }
}

const SILENT: (StatusCode, &str) = (StatusCode::SERVICE_UNAVAILABLE, "blob_store_unavailable");

#[tokio::test(flavor = "multi_thread")]
async fn a_run_asks_a_silent_folder_once_and_says_which_one_it_is() {
    let backups = TempDir::new().unwrap();
    let instance = Instance::start(backups.path()).await;
    let mut dropped = Vec::new();
    for at in 0..4 {
        dropped.push(instance.file(vec![at; 100]).await);
    }
    let copied = instance.run("blob-replicate").await;
    assert_eq!(copied.body["result"]["copied"], 4, "{}", copied.body);
    let stores = instance.get("/blobs/stores").await.body;
    let disk = stores["data"].as_array().unwrap();
    let disk = disk.iter().find(|store| store["kind"] == "disk").unwrap();
    for hash in &dropped {
        instance.arm("fail:blob-delete", None);
        let path = format!("/blobs/{hash}/copies/{}", disk["id"].as_str().unwrap());
        let left = instance.send(Method::DELETE, &path, Vec::new(), JSON).await;
        assert_eq!(left.status, StatusCode::OK, "{}", left.body);
    }
    let mut uncopied = Vec::new();
    for at in 4..8 {
        uncopied.push(instance.file(vec![at; 100]).await);
    }

    let silence = instance.silenced(&uncopied[0]).await;
    let checked = instance.run("blob-integrity").await;
    assert_eq!(checked.body["result"]["unreachable"], 1, "{}", checked.body);
    let copied = instance.run("blob-replicate").await;
    assert_eq!(copied.body["result"]["remaining"], 8, "{}", copied.body);
    assert_eq!(
        copied.body["error"],
        "The backup folder did not take a copy: a store that holds it did not answer \
         The blob folder did not take a copy: the store did not answer in time"
    );
    assert!(checked.took < AT_ONCE && copied.took < AT_ONCE);

    drop(silence);
    let copied = instance.run("blob-replicate").await;
    assert_eq!(copied.body["result"]["copied"], 8, "{}", copied.body);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_copies_the_other_files_when_one_file_does_not_answer() {
    let backups = TempDir::new().unwrap();
    let instance = Instance::start(backups.path()).await;
    for at in 0..4 {
        instance.file(vec![at; 100]).await;
    }
    instance.arm("store-check-deadline", Some("500"));
    instance.arm("hold:blob-read", Some("1"));
    let copied = instance.run("blob-replicate").await;
    assert_eq!(copied.body["result"]["copied"], 3, "{}", copied.body);
    assert_eq!(copied.body["result"]["remaining"], 1, "{}", copied.body);
}

async fn caught_by_a_silence(copied: bool, asks: &[(&str, Method, &str)]) {
    let backups = TempDir::new().unwrap();
    let instance = Instance::start(backups.path()).await;
    instance.note("in the archive").await;
    let archive = instance.archive().await;
    instance.file(vec![1; 100]).await;
    if copied {
        let run = instance.run("blob-replicate").await;
        assert_eq!(run.body["result"]["copied"], 1, "{}", run.body);
    }
    let on_the_disk_alone = instance.unnamed(vec![2; 100]).await;
    let mut asked = Vec::new();
    for (hold, method, path) in asks {
        let (body, kind) = match *path {
            "/restore" => (archive.clone(), TAR),
            _ => (b"{}".to_vec(), JSON),
        };
        instance.arm(hold, None);
        let (method, path) = (method.clone(), path.to_string());
        let asking = instance.clone();
        asked.push(tokio::spawn(async move {
            asking.send(method, &path, body, kind).await
        }));
        instance.when_held(hold).await;
    }
    let silence = instance.silenced(&on_the_disk_alone).await;
    let released = Instant::now();
    instance.app.faults.clear(None);
    for (answer, (_, _, path)) in join_all(asked).await.into_iter().zip(asks) {
        let answer = answer.unwrap();
        assert_eq!(answer.refused(), SILENT, "{path}: {}", answer.body);
    }
    assert!(released.elapsed() < AT_ONCE);
    let written = instance.note("written while the folder is silent").await;
    assert_eq!(written.status, StatusCode::CREATED, "{}", written.body);

    drop(silence);
    assert!(!instance.app.backup_health().await.run_in_store);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_backup_and_an_export_a_silence_catches_are_refused_at_once_as_the_blob_folders() {
    let backup = ("hold:backup:read", Method::POST, "/backups");
    let export = ("hold:export-page", Method::GET, "/export?format=archive");
    caught_by_a_silence(true, &[backup, export]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_backup_a_silence_catches_before_it_copies_a_file_is_refused_as_the_blob_folders() {
    caught_by_a_silence(false, &[("hold:backup:read", Method::POST, "/backups")]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restore_a_silence_catches_is_refused_at_once_as_the_blob_folders() {
    caught_by_a_silence(true, &[("hold:restore:settings", Method::POST, "/restore")]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restore_whose_file_the_folder_stops_reading_lets_other_writes_through_again() {
    let backups = TempDir::new().unwrap();
    let instance = Instance::start(backups.path()).await;
    instance.file(vec![1; 100]).await;
    let archive = instance.archive().await;
    instance.arm("store-check-deadline", Some("500"));
    instance.arm("hold:restore:settings", None);
    let restoring = tokio::spawn({
        let instance = instance.clone();
        async move { instance.send(Method::POST, "/restore", archive, TAR).await }
    });
    instance.when_held("hold:restore:settings").await;
    // The witness: the restore holds every write.
    let held = instance.note("written during the restore").await;
    assert_eq!(held.status, StatusCode::SERVICE_UNAVAILABLE);

    let silence = instance.silence();
    instance.app.faults.clear(Some("hold:restore:settings"));
    let restored = tokio::time::timeout(AT_ONCE, restoring).await;
    let restored = restored.expect("the restore still waits").unwrap();
    assert_eq!(restored.refused(), SILENT, "{}", restored.body);
    let written = instance.note("written while the folder is silent").await;
    assert_eq!(written.status, StatusCode::CREATED, "{}", written.body);
    drop(silence);
}

#[tokio::test(flavor = "multi_thread")]
async fn exports_whose_clients_left_leave_readers_to_everything_else() {
    let backups = TempDir::new().unwrap();
    let instance = Instance::start(backups.path()).await;
    instance.arm("hold:export-page", None);
    for _ in 0..5 {
        let left = instance.get("/export?format=archive");
        assert!(
            tokio::time::timeout(Duration::from_millis(300), left)
                .await
                .is_err()
        );
    }
    let read = tokio::time::timeout(AT_ONCE, instance.get("/items?limit=1")).await;
    assert_eq!(read.expect("no reader was left").status, StatusCode::OK);
    instance.app.faults.clear(None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restore_waits_for_a_slow_disk_to_sync_a_large_file() {
    let (first, backups) = (TempDir::new().unwrap(), TempDir::new().unwrap());
    let origin = Instance::start(backups.path()).await;
    origin.file(vec![7; 4 * 1024 * 1024]).await;
    let archive = origin.archive().await;
    let copied = origin.run("blob-replicate").await;
    assert_eq!(copied.body["result"]["copied"], 1, "{}", copied.body);
    let taken = origin.post("/backups", json!({})).await;
    assert_eq!(taken.status, StatusCode::OK, "{}", taken.body);
    let path = |field: &str| taken.body["backup"][field].as_str().unwrap().to_string();
    let backup = format!("/backups/{}/{}/restore", path("instance_id"), path("name"));
    drop(origin);

    let restores = [
        (first.path(), "/restore", archive),
        (backups.path(), backup.as_str(), Vec::new()),
    ];
    join_all(restores.map(async |(backups, path, body)| {
        let instance = Instance::start(backups).await;
        instance.arm("hold:blob-sync", None);
        let restoring = tokio::spawn({
            let (instance, path) = (instance.clone(), path.to_string());
            async move { instance.send(Method::POST, &path, body, TAR).await }
        });
        instance.when_held("hold:blob-sync").await;
        // Longer than the server waits for a folder that is asked nothing of any size.
        tokio::time::sleep(Duration::from_secs(17)).await;
        instance.app.faults.clear(None);
        let restored = restoring.await.unwrap();
        assert_eq!(restored.status, StatusCode::OK, "{path}: {}", restored.body);
    }))
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restore_puts_a_good_file_in_place_of_one_that_does_not_read() {
    use std::os::unix::fs::PermissionsExt;
    let backups = TempDir::new().unwrap();
    let instance = Instance::start(backups.path()).await;
    let hash = instance.file(vec![7; 100]).await;
    let archive = instance.archive().await;
    let hex = hash.strip_prefix("sha256:").unwrap();
    let file = instance.data.path().join("blobs").join(&hex[..4]).join(hex);
    fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
    let told = async || {
        let attention = instance.get("/attention").await.body;
        let listed = attention["data"].as_array().unwrap().clone();
        listed.iter().any(|entry| entry["kind"] == "file")
    };
    let run = instance.run("blob-integrity").await.body;
    assert_eq!(run["result"]["unreadable"], 1, "{run}");
    assert!(told().await);

    let restored = instance.send(Method::POST, "/restore", archive, TAR).await;
    assert_eq!(restored.status, StatusCode::OK, "{}", restored.body);
    assert_eq!(fs::read(&file).unwrap(), [7; 100]);
    assert!(!told().await);
}
