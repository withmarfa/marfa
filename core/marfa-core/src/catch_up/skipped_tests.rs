use super::test_support::*;
use super::*;
#[cfg(debug_assertions)]
use crate::Server;
use crate::scripted::{Answer, Scripted, Then, event};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

const SKIPPED_TYPE: &str = "core.task";

fn skipped_events(from: u64, to: u64) -> Vec<String> {
    (from..=to)
        .map(|id| {
            let row = item_payload("item.created", &format!("t{id}"), SKIPPED_TYPE, 1);
            event(&id.to_string(), "item.created", &row)
        })
        .collect()
}

fn skipped_server(frames: Vec<Vec<String>>) -> Scripted {
    skipped_server_answering(
        frames
            .into_iter()
            .map(|frames| stream(frames, held()))
            .collect(),
    )
}

fn skipped_server_answering(events: Vec<Answer>) -> Scripted {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None), (SKIPPED_TYPE, None)])]);
    server.on("/events", events);
    server
}

#[test]
fn a_run_of_skipped_events_commits_the_cursor_in_batches() {
    let last = 2 * SKIPPED_PER_COMMIT as u64 + 510;
    let mut frames = vec![stream_cursor(&last.to_string())];
    frames.extend(skipped_events(11, last));
    frames.push(stream_live(Some(&last.to_string())));
    let server = skipped_server(vec![frames]);
    let (_dir, core) = hydrated(&server);
    let writes = meta_writes(&core);
    let report = core.catch_up().unwrap();
    assert_eq!((report.applied, report.skipped), (0, last - 10));
    assert_eq!(stored_cursor(&core), Some(last.to_string()));
    let writes = writes.load(Ordering::Relaxed);
    assert!(
        writes <= 11,
        "{writes} writes to meta for {} skipped events",
        last - 10
    );
}

#[test]
fn a_catch_up_stopped_among_skipped_events_keeps_the_cursor_of_the_last() {
    let mut frames = vec![stream_cursor("30")];
    frames.extend(skipped_events(11, 13));
    let server = skipped_server(vec![frames]);
    let (_dir, core) = hydrated(&server);
    let stop = Arc::new(AtomicBool::new(false));
    let (ended, done) = mpsc::channel();
    {
        let (core, stop) = (Arc::clone(&core), Arc::clone(&stop));
        thread::spawn(move || {
            let _ = ended.send(core.catch_up_until(&stop));
        });
    }
    server.wait_for("/events", 1, Duration::from_secs(5));
    thread::sleep(MS(200));
    stop.store(true, Ordering::Relaxed);
    let failed = done
        .recv_timeout(Duration::from_secs(10))
        .expect("the catch-up did not end")
        .expect_err("the catch-up did not fail");
    assert!(matches!(failed.error, CoreError::Canceled));
    assert_eq!(stored_cursor(&core).as_deref(), Some("13"));
}

#[test]
fn a_catch_up_whose_stream_ends_among_skipped_events_keeps_the_cursor_of_the_last() {
    let mut frames = vec![stream_cursor("30")];
    frames.extend(skipped_events(11, 13));
    let server = skipped_server_answering(vec![stream(frames, Then::End)]);
    let (_dir, core) = hydrated(&server);
    let error = core.catch_up().unwrap_err();
    assert!(
        matches!(error, CoreError::StreamIncomplete { .. }),
        "{error}"
    );
    assert_eq!(stored_cursor(&core).as_deref(), Some("13"));
}

#[cfg(debug_assertions)]
#[test]
fn a_crash_in_a_run_of_skipped_events_replays_only_events_skipped_again() {
    if let Some(dir) = std::env::var_os("MARFA_TEST_CATCH_UP_CHILD") {
        let core = Core::open(
            std::path::Path::new(&dir).join("core.sqlite"),
            Some(Server {
                url: std::env::var("MARFA_TEST_CATCH_UP_URL").unwrap(),
                key: "k".into(),
            }),
        )
        .unwrap();
        let _ = core.catch_up();
        return;
    }
    let first = |to: u64| {
        let mut frames = vec![stream_cursor("30")];
        frames.extend(skipped_events(11, 15));
        frames.push(event(
            "16",
            "item.created",
            &item_payload("item.created", "n16", NOTE, 1),
        ));
        frames.extend(skipped_events(17, to));
        frames
    };
    let mut again = vec![
        stream_cursor("30"),
        event(
            "16",
            "item.created",
            &item_payload("item.created", "n16", NOTE, 1),
        ),
    ];
    again.extend(skipped_events(17, 30));
    again.push(stream_live(Some("30")));
    let server = skipped_server(vec![first(30), again]);
    let (dir, core) = hydrated(&server);
    drop(core);
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "catch_up::skipped_tests::a_crash_in_a_run_of_skipped_events_replays_only_events_skipped_again",
            "--nocapture",
        ])
        .env("MARFA_TEST_CATCH_UP_CHILD", dir.path())
        .env("MARFA_TEST_CATCH_UP_URL", server.url())
        .env("MARFA_TEST_FAULT", "crash-after-skipped=10")
        .output()
        .unwrap();
    assert!(!child.status.success(), "the catch-up did not crash");
    let core = Core::open(
        dir.path().join("core.sqlite"),
        Some(Server {
            url: server.url(),
            key: "k".into(),
        }),
    )
    .unwrap();
    assert_eq!(
        stored_cursor(&core).as_deref(),
        Some("16"),
        "the cursor passed events that were not yet committed as skipped"
    );
    assert!(core.get("n16").unwrap().is_some());
    let report = core.catch_up().unwrap();
    assert_eq!((report.applied, report.skipped), (0, 14));
    assert_eq!(stored_cursor(&core).as_deref(), Some("30"));
    assert_eq!(
        server.seen("/events")[1].last_event_id.as_deref(),
        Some("15")
    );
}
fn table_event(id: u64, item: &str, deleted: bool) -> String {
    let payload = serde_json::json!({
        "event_type": "rows.changed",
        "item": {"id": item},
        "table": "log",
        "batch": format!("b{id}"),
        "last_activity_at": "2026-01-01T00:00:00Z",
        "rows": [{"id": "r1", "values": {"a": 1}, "deleted": deleted}],
    });
    event(&id.to_string(), "rows.changed", &payload.to_string())
}

fn meta_writes(core: &Core) -> Arc<AtomicUsize> {
    let writes = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&writes);
    core.conn()
        .unwrap()
        .update_hook(Some(
            move |_: rusqlite::hooks::Action, _: &str, table: &str, _| {
                if table == "meta" {
                    counted.fetch_add(1, Ordering::Relaxed);
                }
            },
        ))
        .unwrap();
    writes
}

#[test]
fn a_run_of_table_events_for_an_item_the_copy_does_not_hold_commits_in_batches() {
    let last = 2_500 + 10;
    let mut frames = vec![stream_cursor(&last.to_string())];
    frames.extend((11..=last).map(|id| table_event(id, "elsewhere", false)));
    frames.push(stream_live(Some(&last.to_string())));
    let server = skipped_server(vec![frames]);
    let (_dir, core) = hydrated(&server);
    let writes = meta_writes(&core);
    let report = core.catch_up().unwrap();
    assert_eq!((report.applied, report.skipped), (0, last - 10));
    assert_eq!(stored_cursor(&core), Some(last.to_string()));
    let writes = writes.load(Ordering::Relaxed);
    assert!(
        writes <= 11,
        "{writes} writes to meta for {} table events that changed nothing",
        last - 10
    );
}

#[test]
fn a_table_event_that_moves_a_table_commits_the_cursor_among_events_that_change_nothing() {
    let mut frames = vec![stream_cursor("20")];
    frames.push(table_event(11, "elsewhere", false));
    frames.push(table_event(12, "n1", true));
    frames.push(table_event(13, "elsewhere", false));
    frames.push(incomplete());
    let ledger = serde_json::json!({
        "id": "app.acme.ledger",
        "fields": {},
        "tables": {"log": {"columns": {"a": {"type": "string"}}}},
    });
    let server = Scripted::start();
    server.on(
        "/types",
        vec![crate::scripted::certified(crate::scripted::json(
            200,
            &serde_json::json!({
                "data": [
                    {"id": NOTE, "display_hints": {"title_field": "title"}},
                    ledger,
                ],
                "next_cursor": null,
            })
            .to_string(),
        ))],
    );
    server.on("/events", vec![stream(frames, held())]);
    let (_dir, core) = hydrated(&server);
    {
        let conn = core.conn().unwrap();
        let ledger: marfa_rules::wire::WireType = serde_json::from_value(ledger).unwrap();
        store::replace_catalog(
            &conn,
            &WireCatalog {
                types: vec![store::testing::wire_type(NOTE, None, Some("title")), ledger],
                edge_types: Vec::new(),
            },
        )
        .unwrap();
        let catalog = crate::catalog::load(&conn).unwrap();
        let held = store::testing::wire_item(
            "n1",
            "app.acme.ledger",
            "active",
            "2026-01-01T00:00:00Z",
            serde_json::json!({}),
        );
        store::put_server_item(&conn, &held, Some(&[]), &catalog).unwrap();
        conn.execute(
            "INSERT INTO table_choices (type, name) VALUES ('app.acme.ledger', 'log')",
            [],
        )
        .unwrap();
        crate::tables::reconcile_item(&conn, "n1").unwrap();
        conn.execute(
            "UPDATE item_tables SET state = 'online' WHERE item_id = 'n1'",
            [],
        )
        .unwrap();
    }
    let error = core.catch_up().unwrap_err();
    assert!(matches!(error, CoreError::StreamIncomplete { .. }));
    let state: String = core
        .conn()
        .unwrap()
        .query_row(
            "SELECT state FROM item_tables WHERE item_id = 'n1'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        state, "owed",
        "the event was not taken, so the control says nothing"
    );
    assert_eq!(
        stored_cursor(&core).as_deref(),
        Some("13"),
        "the cursor was left behind the events the catch-up took, the table event that moved a table among them"
    );
}

#[test]
fn a_held_row_retyped_out_of_the_slice_leaves_among_events_skipped_around_it() {
    let retyped = item_payload("item.updated", "n1", SKIPPED_TYPE, 2);
    let mut frames = vec![stream_cursor("13")];
    frames.extend(skipped_events(11, 11));
    frames.push(event("12", "item.updated", &retyped));
    frames.extend(skipped_events(13, 13));
    frames.push(stream_live(Some("13")));
    let server = skipped_server(vec![frames]);
    let (_dir, core) = hydrated(&server);
    {
        let conn = core.conn().unwrap();
        let catalog = crate::catalog::load(&conn).unwrap();
        let held = store::testing::note("n1", "n1", "body", "2026-01-01T00:00:00Z");
        store::put_server_item(&conn, &held, Some(&[]), &catalog).unwrap();
    }
    assert!(core.get("n1").unwrap().is_some());
    let report = core.catch_up().unwrap();
    assert_eq!((report.applied, report.skipped), (1, 2));
    assert!(core.get("n1").unwrap().is_none());
    assert_eq!(stored_cursor(&core).as_deref(), Some("13"));
}
