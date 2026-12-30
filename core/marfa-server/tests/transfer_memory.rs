// What the server holds is counted, so each of these runs in a process of its own.
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::task::Poll;
use std::time::Duration;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, header};
use futures_util::future::join_all;
use marfa_server::app::{App, transfers};
use marfa_server::db::Write;
use marfa_server::http::{control, public, transfer_door};
use marfa_server::settings::{Environment, Settings};
use serde_json::{Value, json};
use tempfile::TempDir;
use tower::ServiceExt;

struct Counting;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static FREED: Cell<usize> = const { Cell::new(0) };
}

// SAFETY: every call goes to the system allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let live = LIVE.fetch_add(layout.size(), Relaxed) + layout.size();
        PEAK.fetch_max(live, Relaxed);
        // SAFETY: the caller keeps the contract of `alloc`.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Relaxed);
        FREED.set(FREED.get() + layout.size());
        // SAFETY: the caller keeps the contract of `dealloc`.
        unsafe { System.dealloc(at, layout) }
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

const MIB: usize = 1 << 20;

struct Instance {
    _dir: TempDir,
    app: Arc<App>,
    public: Router,
    control: Router,
    key: String,
}

async fn send(router: &Router, request: Request<Body>) -> (Value, usize) {
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let body: Value = serde_json::from_slice(&bytes).unwrap();
    assert!(status.is_success(), "{status}: {body}");
    (body, bytes.len())
}

impl Instance {
    async fn start(links: usize) -> Instance {
        let dir = TempDir::new().unwrap();
        let at = |name: &str| dir.path().join(name).to_str().unwrap().to_string();
        let (database, blobs, socket) = (at("marfa.db"), at("blobs"), at("s.sock"));
        let settings = Settings::read(Environment::from_pairs(&[
            ("MARFA_DATABASE_PATH", database.as_str()),
            ("MARFA_BLOB_PATH", blobs.as_str()),
            ("MARFA_CONTROL_SOCKET", socket.as_str()),
            ("MARFA_RATE_LIMIT_ENABLED", "false"),
            ("MARFA_TEST_HOOKS", "true"),
        ]));
        let app: Arc<App> = App::start(settings.unwrap()).await.unwrap();
        app.transfers.attach(transfer_door(app.clone()));
        transfers::start(&app);
        let mut instance = Instance {
            public: public(app.clone()),
            control: control(app.clone()),
            app,
            _dir: dir,
            key: String::new(),
        };
        let writes = json!({ "*": "write" });
        let minted = instance
            .make(
                "/keys",
                &json!({
                    "label": "w", "source": "w", "permissions": [],
                    "type_permissions": writes, "edge_permissions": writes,
                }),
            )
            .await;
        instance.key = minted["key"].as_str().unwrap().to_string();
        let fields = json!({
            "note": { "type": "string", "max_length": 1_000_000 },
            "count": { "type": "number" },
            "list": { "type": "array", "items_type": "object" },
        });
        instance
            .make("/types", &json!({ "id": "user.note", "fields": fields }))
            .await;
        for at in 0..links {
            let edge = json!({ "id": format!("e-{at}"), "cardinality": "many-to-many" });
            instance.make("/edge-types", &edge).await;
        }
        instance
    }

    async fn make(&self, path: &str, body: &Value) -> Value {
        let request = Request::builder()
            .method(Method::POST)
            .uri(path)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()));
        send(&self.control, request.unwrap()).await.0
    }

    fn asked(&self, method: Method, path: &str, body: Body) -> Request<Body> {
        Request::builder()
            .method(method)
            .uri(path)
            .header(header::AUTHORIZATION, format!("Bearer {}", self.key))
            .header(header::CONTENT_TYPE, "application/json")
            .body(body)
            .unwrap()
    }

    async fn read(&self, id: &str) -> (Value, usize) {
        let request = self.asked(Method::GET, &format!("/transfers/{id}"), Body::empty());
        send(&self.public, request).await
    }

    async fn until(&self, id: &str, phase: &str) -> usize {
        loop {
            let (transfer, bytes) = self.read(id).await;
            let now = transfer["phase"].as_str().unwrap();
            if now == phase {
                return bytes;
            }
            let open = ["queued", "reading", "writing"].contains(&now);
            assert!(open, "{now}: {}", transfer["error"]);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn start_import(&self, type_id: &str, records: &[Value], links: &[String]) -> String {
        let file = serde_json::to_vec(records).unwrap();
        let blob = self.asked(Method::POST, "/blobs", Body::from(file));
        let (stored, _) = send(&self.public, blob).await;
        let import = json!({
            "blob": stored["hash"], "format": "json", "type": type_id, "name": "a",
            "match_key": "id", "links": links,
        });
        let body = Body::from(json!({ "import": import }).to_string());
        let request = self.asked(Method::POST, "/transfers", body);
        let started = send(&self.public, request).await.0;
        started["id"].as_str().unwrap().to_string()
    }

    // What the writer's thread has freed.
    async fn freed_on_the_writer(&self) -> usize {
        self.app
            .db
            .write(Write::own(), |_| Ok(FREED.get()))
            .await
            .unwrap()
    }

    async fn import(&self, records: &[Value], links: &[String]) -> (usize, usize) {
        self.import_into("user.note", records, links).await
    }

    // The most the server holds from the start of an import to its report, with its preview read by six callers at once, and the bytes of its largest answer.
    async fn import_into(
        &self,
        type_id: &str,
        records: &[Value],
        links: &[String],
    ) -> (usize, usize) {
        let before = LIVE.load(Relaxed);
        PEAK.store(before, Relaxed);
        let id = &self.start_import(type_id, records, links).await;
        let preview = self.until(id, "previewed").await;
        join_all((0..6).map(|_| self.read(id))).await;
        let confirm = format!("/transfers/{id}/confirm");
        send(
            &self.public,
            self.asked(Method::POST, &confirm, Body::empty()),
        )
        .await;
        let report = self.until(id, "completed").await;
        (PEAK.load(Relaxed) - before, preview.max(report))
    }
}

fn check(case: &str, (held, answer): (usize, usize), most: usize, answered: usize) {
    println!(
        "{case}: {} MiB, an answer of {} KiB",
        held / MIB,
        answer / 1024
    );
    assert!(held < most, "{case}: {} MiB", held / MIB);
    assert!(answer < answered, "{case}: an answer of {answer} bytes");
}

const LONG: usize = 250_000;

// A page of items comes to 15 MiB, which the API holds a few times over as it writes it.
const PAGE: usize = 8 * 15 * MIB;

#[tokio::test(flavor = "multi_thread")]
async fn a_long_text_is_held_once_for_its_field_and_once_for_its_key_or_its_links() {
    const LINKS: usize = 9;
    const ROWS: usize = 60;
    const TEXT: usize = ROWS * LONG;
    let instance = Instance::start(LINKS).await;
    let records = |field: &str, fill: &str| -> Vec<Value> {
        (0..ROWS)
            .map(|row| {
                let long = format!("{row:06}{}", fill.repeat(LONG - 6));
                match field {
                    "id" => json!({ "id": long, "count": row }),
                    field => json!({ "id": row.to_string(), field: long }),
                }
            })
            .collect()
    };
    // The file and its texts are both held as it is read, and the texts beside a page as it is written.
    let most = 3 * TEXT + PAGE;
    let keys = instance.import(&records("id", "k"), &[]).await;
    check("keys", keys, most, MIB);
    let texts = instance.import(&records("note", "a"), &[]).await;
    check("texts", texts, most, MIB);
    // Marfa holds as much again, and both are compared.
    let changed = instance.import(&records("note", "b"), &[]).await;
    check("changed texts", changed, most + TEXT, MIB);
    let links: Vec<String> = (0..LINKS)
        .map(|at| format!("other=e-{at}:import:user.note/a"))
        .collect();
    let linked = instance.import(&records("other", "l"), &links).await;
    check("links", linked, most, MIB);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_of_records_is_held_to_the_values_its_lists_hold() {
    const ROWS: usize = 100;
    const OBJECTS: usize = 5_000;
    let instance = Instance::start(0).await;
    let list = vec![json!({ "a": 1 }); OBJECTS];
    let records: Vec<Value> = (0..ROWS)
        .map(|row| json!({ "id": row.to_string(), "list": list }))
        .collect();
    let read = instance.import(&records, &[]).await;
    // Each object is a table of one entry, and a page has 250,000 values, two to an object.
    const OBJECT: usize = 320;
    let most = ROWS * OBJECTS * OBJECT + 8 * 125_000 * OBJECT;
    check("lists", read, most, MIB);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_lists_of_a_preview_and_a_report_end_where_their_texts_come_to_eight_mebibytes() {
    let instance = Instance::start(0).await;
    // Each value that is no number is quoted, and each quote takes six bytes a character in JSON.
    let quoted = "\u{1}".repeat(300);
    let fields: serde_json::Map<String, Value> = (0..200)
        .map(|at| (format!("n{at}"), json!({ "type": "number" })))
        .collect();
    let body = json!({ "id": "user.wide", "fields": fields });
    instance.make("/types", &body).await;
    let mut record: serde_json::Map<String, Value> = fields
        .keys()
        .map(|name| (name.clone(), json!(quoted)))
        .collect();
    let records: Vec<Value> = (0..100)
        .map(|row| {
            record.insert("id".into(), json!(row.to_string()));
            Value::Object(record.clone())
        })
        .collect();
    drop(record);
    let (held, answer) = instance.import_into("user.wide", &records, &[]).await;
    check("reasons", (held, answer), 128 * MIB, 17 * MIB);
    assert!(answer > 8 * MIB);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_import_canceled_before_it_writes_is_never_freed_on_the_writer() {
    const ROWS: usize = 40;
    let instance = Instance::start(0).await;
    let records: Vec<Value> = (0..ROWS)
        .map(|row| json!({ "id": row.to_string(), "note": "a".repeat(LONG) }))
        .collect();
    let faults = &instance.app.faults;
    let mut on_the_writer = Vec::new();
    for leaves in [true, false] {
        let id = instance.start_import("user.note", &records, &[]).await;
        instance.until(&id, "previewed").await;
        let (live, freed) = (LIVE.load(Relaxed), instance.freed_on_the_writer().await);
        let cancel = format!("/transfers/{id}/cancel");
        let request = instance.asked(Method::POST, &cancel, Body::empty());
        let mut answer = Box::pin(instance.public.clone().oneshot(request));
        if leaves {
            let (release, released) = std::sync::mpsc::channel::<()>();
            let busy = instance.app.db.write(Write::own(), move |_| {
                let _ = released.recv();
                Ok(())
            });
            let mut busy = Box::pin(busy);
            std::future::poll_fn(|context| {
                assert!(busy.as_mut().poll(context).is_pending());
                assert!(answer.as_mut().poll(context).is_pending());
                if faults.queued_writes().contains(&Some("transfers.cancel")) {
                    return Poll::Ready(());
                }
                context.waker().wake_by_ref();
                Poll::Pending
            })
            .await;
            drop(answer);
            release.send(()).unwrap();
            busy.await.unwrap();
        } else {
            faults.set("fail:commit", Some("transfers.cancel")).unwrap();
            assert!(answer.await.unwrap().status().is_server_error());
            faults.clear(None);
        }
        on_the_writer.push((instance.freed_on_the_writer().await - freed) / MIB);
        // The witness: what it held was freed all the same.
        for _ in 0..500 {
            if LIVE.load(Relaxed) + ROWS * LONG / 2 < live {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let left = LIVE.load(Relaxed);
        assert!(left + ROWS * LONG / 2 < live, "{leaves}: {left} of {live}");
    }
    assert_eq!(on_the_writer, [0, 0], "MiB freed on the writer");
}
