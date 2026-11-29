use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode, header};
use marfa_rules::update_record::{Folder, Outcome, Pending};
use marfa_server::app::App;
use marfa_server::db::Write as DbWrite;
use marfa_server::http::control;
use marfa_server::settings::{Environment, Settings};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

/// A stand-in for GitHub: answers every request with the reply it holds and counts them.
struct Feed {
    port: u16,
    hits: Arc<AtomicUsize>,
    reply: Arc<Mutex<(u16, String)>>,
}

impl Feed {
    /// A stand-in answering with `version` as GitHub's newest release.
    fn releasing(version: &str) -> Feed {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let hits = Arc::new(AtomicUsize::new(0));
        let reply = Arc::new(Mutex::new((200, String::new())));
        let (counted, held) = (hits.clone(), reply.clone());
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                counted.fetch_add(1, Ordering::SeqCst);
                let mut head = [0u8; 2048];
                let _ = stream.read(&mut head);
                let (status, body) = held.lock().unwrap().clone();
                let _ = stream.write_all(
                    format!(
                        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                );
            }
        });
        let feed = Feed { port, hits, reply };
        feed.says(200, feed.release(version));
        feed
    }

    /// GitHub's newest-release answer for `version`, its files at Marfa's address on this stand-in.
    fn release(&self, version: &str) -> String {
        let platform = match (std::env::consts::OS, std::env::consts::ARCH) {
            ("macos", _) => "darwin-arm64",
            (_, "aarch64") => "linux-aarch64",
            _ => "linux-x86_64",
        };
        let at = |name: &str| {
            format!(
                "http://127.0.0.1:{}/withmarfa/marfa/releases/download/v{version}/{name}",
                self.port
            )
        };
        let (archive, sums) = (
            format!("marfa-{version}-{platform}.tar.gz"),
            format!("marfa-{version}-checksums.txt"),
        );
        json!({
            "tag_name": format!("v{version}"),
            "draft": false,
            "prerelease": false,
            "published_at": "2026-11-16T09:30:00Z",
            "assets": [
                { "name": archive, "browser_download_url": at(&archive), "size": 10 },
                { "name": sums, "browser_download_url": at(&sums), "size": 10 },
            ],
        })
        .to_string()
    }

    fn address(&self) -> String {
        format!("http://127.0.0.1:{}/latest", self.port)
    }

    fn says(&self, status: u16, body: String) {
        *self.reply.lock().unwrap() = (status, body);
    }

    fn asked(&self) -> usize {
        self.hits.load(Ordering::SeqCst)
    }
}

struct Instance {
    _dir: TempDir,
    app: Arc<App>,
    control: Router,
}

impl Instance {
    async fn start() -> Instance {
        let dir = TempDir::new().unwrap();
        let database = dir.path().join("marfa.db");
        let blobs = dir.path().join("blobs");
        let socket = dir.path().join("s.sock");
        let pairs = [
            ("MARFA_DATABASE_PATH", database.to_str().unwrap()),
            ("MARFA_BLOB_PATH", blobs.to_str().unwrap()),
            ("MARFA_CONTROL_SOCKET", socket.to_str().unwrap()),
            ("MARFA_TEST_HOOKS", "true"),
            ("MARFA_RATE_LIMIT_ENABLED", "false"),
        ];
        let settings = Settings::read(Environment::from_pairs(&pairs)).unwrap();
        let app = App::start(settings).await.unwrap();
        Instance {
            control: control(app.clone()),
            app,
            _dir: dir,
        }
    }

    async fn local(&self, method: Method, path: &str, body: Value) -> (StatusCode, Value) {
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let response = self.control.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    fn point_at(&self, feed: &Feed) {
        self.app
            .faults
            .set("release-feed", Some(&feed.address()))
            .unwrap();
    }

    async fn run_check(&self) -> Value {
        let (status, run) = self
            .local(Method::POST, "/housekeeping/release-check/run", json!({}))
            .await;
        assert_eq!(status, StatusCode::OK, "{run}");
        run
    }

    async fn check(&self) -> Value {
        let run = self.run_check().await;
        assert_eq!(
            run["outcome"], "succeeded",
            "a failed check is no failed run: {run}"
        );
        run
    }

    fn record(&self) -> Folder {
        Folder::beside(&self._dir.path().join("marfa.db"))
    }

    fn keep_pending(&self, attempt: Option<&str>) -> Pending {
        let pending = Pending {
            from: "0.0.74".into(),
            to: "0.0.75".into(),
            schema: Some(1),
            starts: 1,
            programs: self._dir.path().join("bin"),
            attempt: attempt.map(str::to_string),
            limit_ended: None,
        };
        self.record().keep_pending(&pending).unwrap();
        pending
    }

    async fn update(&self) -> Value {
        let (status, update) = self.local(Method::GET, "/update", Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{update}");
        update
    }
}

#[tokio::test]
async fn a_found_release_is_read_as_available_with_the_step_a_server_that_cannot_swap_names() {
    let feed = Feed::releasing("0.0.75");
    let instance = Instance::start().await;
    instance.point_at(&feed);
    instance.check().await;
    assert_eq!(feed.asked(), 1, "the witness: the check asked");

    let update = instance.update().await;
    assert_eq!(update["release"], "0.0.0");
    assert_eq!(update["latest"]["release"], "0.0.75");
    assert_eq!(update["latest"]["published_at"], "2026-11-16T09:30:00.000Z");
    assert_eq!(update["available"], true);
    assert_eq!(update["method"], "manual");
    assert!(
        update["step"].as_str().unwrap().contains("0.0.75"),
        "{update}"
    );
    assert!(update["checked_at"].is_string());
    assert_eq!(update["check_error"], Value::Null);
    assert_eq!(update["progress"]["state"], "idle");
}

#[tokio::test]
async fn a_server_that_cannot_swap_refuses_an_update_with_the_step_and_changes_nothing() {
    let feed = Feed::releasing("0.0.75");
    let instance = Instance::start().await;
    let (status, refused) = instance.local(Method::POST, "/update", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"]["code"], "update_not_ready");

    instance.point_at(&feed);
    instance.check().await;
    let (status, refused) = instance.local(Method::POST, "/update", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"]["code"], "update_unavailable");
    assert!(
        refused["error"]["details"]["step"]
            .as_str()
            .unwrap()
            .contains("0.0.75")
    );
    assert_eq!(instance.update().await["progress"]["state"], "idle");
    assert_eq!(instance.update().await["last"], Value::Null);
}

#[tokio::test]
async fn a_release_that_is_not_newer_is_not_available_and_not_offered() {
    let feed = Feed::releasing("0.0.0");
    let instance = Instance::start().await;
    instance.point_at(&feed);
    instance.check().await;
    let update = instance.update().await;
    assert_eq!(update["latest"]["release"], "0.0.0");
    assert_eq!(update["available"], false);
    assert_eq!(update["step"], Value::Null);
    let (status, refused) = instance.local(Method::POST, "/update", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["error"]["code"], "update_not_ready");
}

#[tokio::test]
async fn a_failed_check_keeps_the_last_release_found_and_says_why() {
    let feed = Feed::releasing("0.0.75");
    let instance = Instance::start().await;
    instance.point_at(&feed);
    instance.check().await;
    let found_at = instance.update().await["checked_at"].clone();

    let prerelease = json!({ "prerelease": true });
    let mut draft: Value = serde_json::from_str(&feed.release("0.0.99")).unwrap();
    draft
        .as_object_mut()
        .unwrap()
        .extend(prerelease.as_object().unwrap().clone());
    for (status, body) in [
        (500, "boom".to_string()),
        (403, "rate limited".to_string()),
        (200, "<html>not json</html>".to_string()),
        (200, draft.to_string()),
        (200, "[]".to_string()),
    ] {
        feed.says(status, body.clone());
        instance.check().await;
        let update = instance.update().await;
        assert_eq!(update["latest"]["release"], "0.0.75", "{status} {body}");
        assert_eq!(update["checked_at"], found_at);
        assert!(
            update["check_error"]["message"].is_string(),
            "{status} {body}: {update}"
        );
        assert_eq!(update["available"], true);
    }

    feed.says(200, feed.release("0.0.80"));
    instance.check().await;
    let update = instance.update().await;
    assert_eq!(update["latest"]["release"], "0.0.80");
    assert_eq!(update["check_error"], Value::Null);
}

#[tokio::test]
async fn an_absent_github_leaves_the_last_release_and_never_fails_a_request() {
    let feed = Feed::releasing("0.0.75");
    let instance = Instance::start().await;
    instance.point_at(&feed);
    instance.check().await;
    instance
        .app
        .faults
        .set("release-feed", Some("http://127.0.0.1:9/latest"))
        .unwrap();
    instance.check().await;
    let update = instance.update().await;
    assert_eq!(update["latest"]["release"], "0.0.75");
    assert!(update["check_error"]["message"].is_string());
}

#[tokio::test]
async fn a_server_with_test_hooks_asks_nobody_until_a_fault_names_an_address() {
    let instance = Instance::start().await;
    instance.check().await;
    let update = instance.update().await;
    assert_eq!(update["latest"], Value::Null);
    assert_eq!(update["checked_at"], Value::Null);
    assert_eq!(update["available"], false);

    let feed = Feed::releasing("0.0.75");
    instance.point_at(&feed);
    instance.check().await;
    assert_eq!(
        feed.asked(),
        1,
        "the witness: the same job asks once an address is named"
    );
}

#[tokio::test]
async fn turning_the_check_off_makes_no_request_and_reports_no_release() {
    let feed = Feed::releasing("0.0.75");
    let instance = Instance::start().await;
    instance.point_at(&feed);
    instance.check().await;
    assert_eq!(feed.asked(), 1, "the witness: the check asked while on");

    let (status, config) = instance
        .local(
            Method::PATCH,
            "/config",
            json!({ "update_check_enabled": false }),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{config}");
    let (status, _) = instance
        .local(Method::POST, "/housekeeping/release-check/run", json!({}))
        .await;
    assert_eq!(
        status,
        StatusCode::NOT_FOUND,
        "the job is not run while off"
    );
    let (_, listing) = instance
        .local(Method::GET, "/housekeeping", Value::Null)
        .await;
    assert!(
        listing["data"]
            .as_array()
            .unwrap()
            .iter()
            .all(|job| job["name"] != "release-check")
    );
    let update = instance.update().await;
    assert_eq!(update["check_enabled"], false);
    assert_eq!(update["latest"], Value::Null);
    assert_eq!(update["available"], false);
    let (status, refused) = instance.local(Method::POST, "/update", json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(
        feed.asked(),
        1,
        "no request was made while the check was off"
    );

    instance
        .local(
            Method::PATCH,
            "/config",
            json!({ "update_check_enabled": true }),
        )
        .await;
    instance.check().await;
    assert_eq!(feed.asked(), 2);
}

#[tokio::test]
async fn an_update_reads_as_settling_only_until_its_outcome_is_kept() {
    let instance = Instance::start().await;
    assert_eq!(instance.update().await["progress"]["state"], "idle");

    instance.keep_pending(Some("attempt"));
    let settling = instance.update().await;
    assert_eq!(
        settling["progress"],
        json!({ "state": "settling", "release": "0.0.75" }),
        "the witness: an update that has not ended settles"
    );

    instance
        .record()
        .end(
            "2030-01-02T03:04:05.678Z",
            Outcome::Failed,
            "0.0.75",
            Some("release 0.0.74 cannot be put back".into()),
            Some("attempt"),
        )
        .unwrap();
    let ended = instance.update().await;
    assert_eq!(
        ended["progress"],
        json!({ "state": "idle", "release": null })
    );
    assert_eq!(ended["last"]["outcome"], "failed");

    instance.record().clear_pending().unwrap();
    instance.keep_pending(Some("another"));
    assert_eq!(
        instance.update().await["progress"]["state"],
        "settling",
        "an outcome of an earlier attempt does not end this one"
    );
}

#[tokio::test]
async fn a_check_that_fails_overruns_or_cannot_run_keeps_the_last_release_found() {
    let feed = Feed::releasing("0.0.75");
    let instance = Instance::start().await;
    instance.point_at(&feed);
    instance.check().await;
    let found_at = instance.update().await["checked_at"].clone();
    let kept = |update: &Value, how: &str| {
        assert_eq!(update["latest"]["release"], "0.0.75", "{how}: {update}");
        assert_eq!(update["checked_at"], found_at, "{how}");
        assert_eq!(update["available"], true, "{how}");
    };

    instance
        .app
        .faults
        .set("fail:housekeeping:release-check", None)
        .unwrap();
    assert_eq!(instance.run_check().await["outcome"], "failed");
    kept(&instance.update().await, "a failed run");
    instance
        .app
        .faults
        .clear(Some("fail:housekeeping:release-check"));

    instance
        .app
        .faults
        .set("hold:housekeeping:release-check", None)
        .unwrap();
    instance
        .app
        .faults
        .set("deadline:release-check", Some("50"))
        .unwrap();
    assert_eq!(instance.run_check().await["outcome"], "failed");
    kept(&instance.update().await, "an overrun run");
    instance
        .app
        .faults
        .clear(Some("hold:housekeeping:release-check"));
    instance.app.faults.clear(Some("deadline:release-check"));

    instance.check().await;
    let after = instance.update().await;
    assert_eq!(after["latest"]["release"], "0.0.75");
    assert_ne!(
        after["checked_at"], found_at,
        "the witness: a run that succeeds finds the release again"
    );
}

#[tokio::test]
async fn a_stored_check_result_that_does_not_read_is_refused_until_a_check_finds_a_release() {
    let feed = Feed::releasing("0.0.75");
    let instance = Instance::start().await;
    instance.point_at(&feed);
    instance.check().await;
    // A wrong type, and a release cut short: a stored release is whole or the result does not read.
    for stored in [r#"{"version": 7}"#, r#"{"version": "0.0.75"}"#] {
        feed.says(200, feed.release("0.0.75"));
        instance.check().await;
        instance
            .app
            .db
            .write(DbWrite::own(), move |tx| {
                Ok(tx.execute(
                    "UPDATE housekeeping_jobs SET last_result = ?1 WHERE name = 'release-check'",
                    [stored],
                )?)
            })
            .await
            .unwrap();

        let (status, refused) = instance.local(Method::GET, "/update", Value::Null).await;
        assert_eq!(
            status,
            StatusCode::INTERNAL_SERVER_ERROR,
            "{stored}: {refused}"
        );
        let (status, refused) = instance.local(Method::POST, "/update", json!({})).await;
        assert_eq!(
            status,
            StatusCode::INTERNAL_SERVER_ERROR,
            "{stored}: {refused}"
        );

        feed.says(500, "boom".into());
        assert_eq!(
            instance.run_check().await["outcome"],
            "failed",
            "{stored}: a failed check cannot keep what it cannot read"
        );
        let (status, _) = instance.local(Method::GET, "/update", Value::Null).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{stored}");
    }

    feed.says(200, feed.release("0.0.80"));
    instance.check().await;
    assert_eq!(instance.update().await["latest"]["release"], "0.0.80");
}
