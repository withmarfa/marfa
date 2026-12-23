use super::follow::{FollowAs, follow_paced};
use super::*;
use crate::Server;
use crate::scripted::{Answer, Scripted, Then, event};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

pub(super) fn types(entries: &[(&str, Option<&str>)]) -> Answer {
    crate::scripted::certified(crate::scripted::types(entries))
}

pub(super) fn item_payload(event: &str, id: &str, ty: &str, version: i64) -> String {
    let mut value: serde_json::Value =
        serde_json::from_str(&crate::scripted::item_payload(event, id, ty, version)).unwrap();
    value["listed"] = true.into();
    value.to_string()
}

pub(super) fn stream_cursor(cursor: &str) -> String {
    crate::scripted::copy_marker("stream_cursor", cursor)
}
pub(super) fn stream_live(cursor: Option<&str>) -> String {
    cursor.map_or_else(
        || crate::scripted::stream_live(None),
        |cursor| crate::scripted::copy_marker("stream_live", cursor),
    )
}

pub(super) fn stream(mut frames: Vec<String>, then: Then) -> Answer {
    if !frames
        .iter()
        .any(|frame| frame.contains("event: stream_cursor"))
    {
        let first = frames
            .iter()
            .find_map(|frame| frame.lines().find_map(|line| line.strip_prefix("id: ")))
            .map(str::to_string);
        if let Some(first) = first {
            frames.insert(0, stream_cursor(&first));
        }
    }
    crate::scripted::stream(frames, then)
}

pub(super) const NOTE: &str = "core.note";
pub(super) const MS: fn(u64) -> Duration = Duration::from_millis;

pub(super) const QUICK: Pace = Pace {
    stop_poll: Duration::from_millis(10),
    silence: Duration::from_millis(150),
    reconnect_first: Duration::from_millis(10),
    reconnect_most: Duration::from_millis(40),
    synced_every: Duration::from_secs(30),
    read_only_every: Duration::from_secs(15 * 60),
    read_only_page: 1_000,
    first_frame: Duration::from_secs(15),
    between_frames: Duration::from_secs(10),
    whole_stream: Duration::from_secs(120),
    clock: &frozen,
};

pub(super) fn frozen() -> Instant {
    static AT: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    *AT.get_or_init(Instant::now)
}

// With `QUICK`'s silence a slow run would end a held stream on its own.
pub(super) const STILL: Pace = Pace {
    silence: Duration::from_secs(60),
    ..QUICK
};

pub(super) fn hydrated(server: &Scripted) -> (tempfile::TempDir, Arc<Core>) {
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(
        dir.path().join("core.sqlite"),
        Some(Server {
            url: server.url(),
            key: "k".into(),
        }),
    )
    .unwrap();
    {
        let conn = core.conn().unwrap();
        server.on(
            "/edge-types",
            vec![crate::scripted::certified(crate::scripted::edge_types(&[]))],
        );
        store::meta_set(&conn, store::META_EVENT_CURSOR, "10").unwrap();
        store::meta_set(&conn, reach::FENCE, &"a".repeat(64)).unwrap();
        store::meta_set(&conn, store::META_INSTANCE_ID, crate::scripted::INSTANCE).unwrap();
        store::meta_set(&conn, store::META_SLICE_TYPES, "[\"core.note\"]").unwrap();
        store::meta_set(&conn, store::META_SLICE_TIER, "library").unwrap();
        store::mark_read_only_read(&conn).unwrap();
        store::replace_catalog(
            &conn,
            &WireCatalog {
                types: vec![store::testing::wire_type(NOTE, None, Some("title"))],
                edge_types: Vec::new(),
            },
        )
        .unwrap();
    }
    (dir, Arc::new(core))
}

pub(super) struct Run {
    pub(super) stop: Arc<AtomicBool>,
    pub(super) changes: Receiver<Change>,
    pub(super) done: Receiver<Result<FollowReport>>,
    pub(super) waits: Arc<Mutex<Vec<Duration>>>,
}

impl Run {
    pub(super) fn change(&self) -> Change {
        self.changes
            .recv_timeout(Duration::from_secs(5))
            .expect("no change was told")
    }

    pub(super) fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    pub(super) fn ended(&self) -> Result<FollowReport> {
        self.done
            .recv_timeout(Duration::from_secs(5))
            .expect("the follow did not end")
    }

    pub(super) fn waits(&self) -> Vec<Duration> {
        self.waits.lock().unwrap().clone()
    }
}

pub(super) fn follow_on(core: &Arc<Core>, pace: Pace, stop_on_wait: Option<usize>) -> Run {
    let (told, changes) = mpsc::channel();
    let mut run = follow_telling(core, pace, stop_on_wait, move |change| {
        let _ = told.send(change.clone());
    });
    run.changes = changes;
    run
}

pub(super) fn follow_telling(
    core: &Arc<Core>,
    pace: Pace,
    stop_on_wait: Option<usize>,
    on_change: impl FnMut(&Change) + Send + 'static,
) -> Run {
    follow_told(core, pace, stop_on_wait, false, on_change)
}

pub(super) fn follow_told(
    core: &Arc<Core>,
    pace: Pace,
    stop_on_wait: Option<usize>,
    told_unreachable: bool,
    on_change: impl FnMut(&Change) + Send + 'static,
) -> Run {
    follow_drains(core, pace, stop_on_wait, told_unreachable, true, on_change)
}

pub(super) fn follow_drains(
    core: &Arc<Core>,
    pace: Pace,
    stop_on_wait: Option<usize>,
    told_unreachable: bool,
    drains: bool,
    mut on_change: impl FnMut(&Change) + Send + 'static,
) -> Run {
    let (_, changes) = mpsc::channel();
    let (ended, done) = mpsc::channel();
    let stop = Arc::new(AtomicBool::new(false));
    let waits = Arc::new(Mutex::new(Vec::new()));
    let (core, flag, recorded) = (Arc::clone(core), Arc::clone(&stop), Arc::clone(&waits));
    thread::spawn(move || {
        let http = core.http.clone().unwrap();
        let mut pause = |wait: Duration| {
            let mut recorded = recorded.lock().unwrap();
            recorded.push(wait);
            if Some(recorded.len()) == stop_on_wait {
                flag.store(true, Ordering::Relaxed);
            }
        };
        let result = follow_paced(
            &core,
            http,
            &flag,
            FollowAs {
                told_unreachable,
                owes_drain: false,
                drains,
                pace,
            },
            &mut on_change,
            &mut |_| {},
            &mut || {},
            &mut pause,
        );
        let _ = ended.send(result);
    });
    Run {
        stop,
        changes,
        done,
        waits,
    }
}

pub(super) fn owing_a_look(
    server: &Scripted,
    keepalive: Option<Duration>,
    looks: Vec<Answer>,
) -> (tempfile::TempDir, Arc<Core>) {
    server.on("/types", vec![types(&[(NOTE, None)])]);
    server.on(
        "/events",
        vec![stream(
            vec![stream_cursor("10"), stream_live(Some("10"))],
            Then::Hold {
                keepalive,
                lasting: None,
            },
        )],
    );
    server.on("/items/bulk-get", looks);
    let (dir, core) = hydrated(server);
    let row = store::testing::wire_item(
        "a",
        NOTE,
        "active",
        "2026-01-01T00:00:00Z",
        serde_json::json!({ "title": "a" }),
    );
    {
        let conn = core.conn().unwrap();
        let catalog = crate::catalog::load(&conn).unwrap();
        reach::set_listed(&conn, "a", true).unwrap();
        store::put_server_item(&conn, &row, Some(&[]), &catalog).unwrap();
        store::meta_set(&conn, store::META_READ_ONLY_READ, "0").unwrap();
    }
    (dir, core)
}

pub(super) fn a_look(read_only: bool) -> Answer {
    crate::scripted::certified(crate::scripted::json(
        200,
        &serde_json::json!({
            "data": [{ "id": "a", "type": NOTE, "source": "test", "read_only": read_only }],
            "metadata": [],
        })
        .to_string(),
    ))
}

pub(super) fn held_open() -> Answer {
    stream(vec![], held())
}

pub(super) fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(5);
    while !done() {
        assert!(Instant::now() < until, "{what}");
        thread::sleep(MS(5));
    }
}

pub(super) fn follow_for_real(
    core: &Arc<Core>,
) -> (Arc<AtomicBool>, Receiver<Result<FollowReport>>) {
    let stop = Arc::new(AtomicBool::new(false));
    let (ended, done) = mpsc::channel();
    let (core, flag) = (Arc::clone(core), Arc::clone(&stop));
    thread::spawn(move || {
        let _ = ended.send(core.follow(&flag, false, |_| {}));
    });
    (stop, done)
}

pub(super) fn incomplete() -> String {
    "event: stream_incomplete\ndata: {\"event_type\":\"stream_incomplete\",\"reason\":\"scripted\"}\n\n"
        .into()
}

pub(super) fn held() -> Then {
    Then::Hold {
        keepalive: Some(MS(5)),
        lasting: None,
    }
}

pub(super) fn created(id: &str, cursor: &str) -> String {
    event(
        cursor,
        "item.created",
        &item_payload("item.created", id, NOTE, 1),
    )
}

pub(super) fn stored_cursor(core: &Core) -> Option<String> {
    store::meta_get(&core.conn().unwrap(), store::META_EVENT_CURSOR).unwrap()
}

pub(super) fn expired(ended: Result<impl std::fmt::Debug>, core: &Core, named: &str) {
    match ended {
        Err(CoreError::CopyExpired { reason, .. }) => {
            assert!(reason.contains(named), "{reason}");
        }
        other => panic!("a server that does not continue the copy's log ended {other:?}"),
    }
    assert_eq!(stored_cursor(core), None, "the cursor was kept");
}
