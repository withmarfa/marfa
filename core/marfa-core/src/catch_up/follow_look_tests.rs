use super::test_support::*;
use super::*;
use crate::scripted::{Answer, Scripted, Then, event};
use std::sync::Arc;
use std::sync::atomic::Ordering;

#[test]
fn a_follow_at_the_head_learns_a_flag_no_event_brought_and_tells_it() {
    let server = Scripted::start();
    let (_dir, core) = owing_a_look(&server, None, vec![a_look(true)]);

    let run = follow_on(&core, STILL, None);

    let change = run.change();
    assert_eq!(change.event, ChangeEvent::Applied("item.updated".into()));
    assert_eq!((change.item_id, change.edge_id), (None, None));
    assert!(core.get("a").unwrap().unwrap().read_only);
    run.stop();
    let report = run.ended().unwrap();
    assert_eq!((report.applied, report.read_only_held), (0, 1));
}

#[test]
fn a_slow_look_holds_up_no_event_of_the_stream_beside_it() {
    let server = Scripted::start();
    let ready = Arc::new(AtomicBool::new(false));
    let (_dir, core) = owing_a_look(
        &server,
        None,
        vec![Answer::WaitFor {
            ready: ready.clone(),
            answer: Box::new(a_look(true)),
        }],
    );
    server.on(
        "/events",
        vec![stream(
            vec![stream_cursor("10"), stream_live(Some("10"))],
            Then::Later {
                keepalive: MS(5),
                after: MS(50),
                frames: vec![created("b", "11")],
            },
        )],
    );

    let run = follow_on(&core, STILL, None);
    server.wait_for("/items/bulk-get", 1, Duration::from_secs(5));

    let change = run.change();
    assert_eq!(change.item_id.as_deref(), Some("b"), "{change:?}");
    assert!(core.get("b").unwrap().is_some());
    assert!(
        !core.get("a").unwrap().unwrap().read_only,
        "the look answered before it was let"
    );

    ready.store(true, Ordering::Relaxed);
    let change = run.change();
    assert_eq!(change.event, ChangeEvent::Applied("item.updated".into()));
    assert_eq!(change.item_id, None);
    assert!(core.get("a").unwrap().unwrap().read_only);
    run.stop();
    let report = run.ended().unwrap();
    assert_eq!((report.applied, report.read_only_held), (1, 2));
}

#[cfg(debug_assertions)]
#[test]
fn a_look_that_ends_as_the_follow_stops_is_still_told() {
    let server = Scripted::start();
    let answer = crate::scripted::certified(crate::scripted::json(
        200,
        &serde_json::json!({
            "data": [{ "id": "a", "type": NOTE, "source": "told-late", "read_only": true }],
        })
        .to_string(),
    ));
    let (_dir, core) = owing_a_look(&server, None, vec![answer]);
    core.conn()
        .unwrap()
        .execute("UPDATE items SET source = 'told-late'", [])
        .unwrap();
    let point = "read-only-page:told-late";
    crate::fault::arm(point);

    let run = follow_on(&core, STILL, None);
    let waiting = Instant::now();
    while crate::fault::waiting(point) == 0 {
        assert!(waiting.elapsed() < Duration::from_secs(5), "no page moved");
        thread::yield_now();
    }
    run.stop();
    thread::sleep(MS(50));
    crate::fault::release(point);

    let report = run.ended().unwrap();
    assert_eq!(report.read_only_held, 1);
    assert_eq!(
        run.change().event,
        ChangeEvent::Applied("item.updated".into())
    );
}

#[test]
fn a_follow_that_does_not_drain_ending_on_an_error_lets_a_slow_look_go() {
    let server = Scripted::start();
    let ready = Arc::new(AtomicBool::new(false));
    let (_dir, core) = owing_a_look(
        &server,
        None,
        vec![Answer::WaitFor {
            ready: ready.clone(),
            answer: Box::new(a_look(true)),
        }],
    );
    server.on(
        "/events",
        vec![stream(
            vec![stream_cursor("10"), stream_live(Some("10"))],
            Then::Later {
                keepalive: MS(5),
                after: MS(50),
                frames: vec![event("11", "reach_changed", "{}")],
            },
        )],
    );

    let run = follow_drains(&core, STILL, None, false, false, |_| {});
    let ended = run.ended();
    ready.store(true, Ordering::Relaxed);

    assert!(
        matches!(ended, Err(CoreError::CopyExpired { .. })),
        "{ended:?}"
    );
}

#[test]
fn a_look_the_server_says_is_for_an_expired_copy_ends_the_follow() {
    let server = Scripted::start();
    let (_dir, core) = owing_a_look(
        &server,
        None,
        vec![crate::scripted::json(
            409,
            r#"{"error":{"code":"reach_changed","message":"gone"}}"#,
        )],
    );

    let run = follow_on(&core, STILL, None);

    let ended = run.ended();
    assert!(
        matches!(ended, Err(CoreError::CopyExpired { .. })),
        "{ended:?}"
    );
}

#[test]
fn a_follow_that_stays_up_learns_a_later_flip_at_a_heartbeat() {
    let server = Scripted::start();
    let (_dir, core) = owing_a_look(
        &server,
        Some(MS(5)),
        vec![a_look(false), a_look(false), a_look(true)],
    );
    let pace = Pace {
        read_only_every: Duration::ZERO,
        ..STILL
    };

    let run = follow_on(&core, pace, None);

    run.change();
    assert!(core.get("a").unwrap().unwrap().read_only);
    assert!(server.seen("/items/bulk-get").len() >= 3);
    run.stop();
    run.ended().unwrap();
}

#[test]
fn a_follow_goes_on_past_a_failed_look_and_waits_out_the_interval_to_ask_again() {
    let server = Scripted::start();
    let (_dir, core) = owing_a_look(
        &server,
        Some(MS(5)),
        vec![crate::scripted::json(500, "{}"), a_look(true)],
    );

    let run = follow_on(&core, STILL, None);
    server.wait_for("/items/bulk-get", 1, Duration::from_secs(5));
    let before = server.seen("/events").len();
    thread::sleep(MS(100));

    assert_eq!(
        server.seen("/items/bulk-get").len(),
        1,
        "a failing server was asked at every heartbeat"
    );
    assert_eq!(
        server.seen("/events").len(),
        before,
        "the look ended the stream"
    );
    assert!(
        store::read_only_owed(&core.conn().unwrap(), QUICK.read_only_every).unwrap(),
        "a failed look was counted as made"
    );
    assert!(!core.get("a").unwrap().unwrap().read_only);
    run.stop();
    run.ended().unwrap();
}

#[test]
fn a_follow_within_the_interval_asks_nothing() {
    let server = Scripted::start();
    let (_dir, core) = owing_a_look(&server, Some(MS(5)), vec![a_look(true)]);
    store::mark_read_only_read(&core.conn().unwrap()).unwrap();

    let run = follow_on(&core, STILL, None);
    server.wait_for("/events", 1, Duration::from_secs(5));
    thread::sleep(MS(100));

    assert!(server.seen("/items/bulk-get").is_empty());
    run.stop();
    run.ended().unwrap();
}

#[test]
fn a_follow_told_to_stop_during_a_look_keeps_the_copy_as_it_was() {
    let server = Scripted::start();
    let ready = Arc::new(AtomicBool::new(false));
    let (_dir, core) = owing_a_look(
        &server,
        None,
        vec![Answer::WaitFor {
            ready: ready.clone(),
            answer: Box::new(a_look(true)),
        }],
    );

    let run = follow_on(&core, STILL, None);
    server.wait_for("/items/bulk-get", 1, Duration::from_secs(5));
    run.stop();
    let ended = run.ended();
    ready.store(true, Ordering::Relaxed);

    assert!(ended.is_ok(), "{ended:?}");
    assert!(!core.get("a").unwrap().unwrap().read_only);
    assert!(store::read_only_owed(&core.conn().unwrap(), QUICK.read_only_every).unwrap());
}
