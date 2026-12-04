#[cfg(debug_assertions)]
use super::follow::settle_following;
use super::test_support::*;
use super::*;
use crate::scripted::{Scripted, Then, event, refusal};
#[cfg(debug_assertions)]
use std::sync::Arc;

#[cfg(debug_assertions)]
#[test]
fn a_settle_tells_the_rows_a_page_let_go_of_when_a_later_page_is_refused_busy() {
    let server = Scripted::start();
    let (dir, core) = hydrated(&server);
    {
        let conn = core.conn().unwrap();
        let catalog = crate::catalog::load(&conn).unwrap();
        for id in ["root", "leaving"] {
            store::put_server_item(
                &conn,
                &store::testing::note(id, id, "body", "2026-01-01T00:00:00Z"),
                Some(&[]),
                &catalog,
            )
            .unwrap();
        }
        store::meta_set(&conn, store::META_SLICE_QUERY, r#"{"beneath":"root"}"#).unwrap();
        store::enter_beneath_reach(&conn, &["leaving".into()]).unwrap();
        store::meta_set(&conn, store::META_BENEATH_SETTLE, "1").unwrap();
    }
    let context = Context::capture(&core.conn().unwrap()).unwrap();
    let (slice, _) = start(&core).unwrap();
    let catalog = crate::catalog::load(&core.conn().unwrap()).unwrap();
    let point = format!("settle-entering:{:p}", &*core);
    crate::fault::arm(&point);
    let worker = Arc::clone(&core);
    let run = thread::spawn(move || {
        let mut report = FollowReport::default();
        let mut changes = Vec::new();
        let ended = settle_following(
            &worker,
            &context,
            &catalog,
            &slice,
            &AtomicBool::new(false),
            &mut report,
            &mut |change| changes.push(change.clone()),
        );
        (ended, report, changes)
    });
    wait_until("the settle never reached its entering page", || {
        crate::fault::waiting(&point) > 0
    });
    let other = rusqlite::Connection::open(dir.path().join("core.sqlite")).unwrap();
    assert!(
        !store::item_held(&other, "leaving").unwrap(),
        "the leaving page did not commit"
    );
    store::meta_set(&other, "another-program", "1").unwrap();
    crate::fault::release(&point);
    let (ended, report, changes) = run.join().unwrap();
    assert_eq!(ended.unwrap(), None);
    assert_eq!(report.applied, 1, "{changes:?}");
    assert!(
        matches!(&changes[..], [Change { event: ChangeEvent::Applied(kind), .. }] if kind == "edge.updated"),
        "{changes:?}"
    );
    assert!(
        store::meta_get(&other, store::META_BENEATH_SETTLE)
            .unwrap()
            .is_none()
    );
}

#[test]
fn a_follow_told_the_server_was_unreachable_says_once_a_stream_goes_live() {
    let events = |told| {
        let server = Scripted::start();
        server.on("/types", vec![types(&[(NOTE, None)])]);
        server.on(
            "/events",
            vec![stream(
                vec![stream_cursor("10"), stream_live(Some("10"))],
                Then::End,
            )],
        );
        let (_dir, core) = hydrated(&server);
        let (sent, heard) = mpsc::channel();
        let run = follow_told(&core, QUICK, Some(2), told, move |change| {
            let _ = sent.send(change.event.clone());
        });
        run.ended().unwrap();
        heard.try_iter().collect::<Vec<_>>()
    };
    // The witness: a follow told nothing says nothing of a server it has at once.
    assert_eq!(events(false), Vec::<ChangeEvent>::new());
    assert_eq!(
        events(true),
        [ChangeEvent::ServerReachable],
        "a follow started after the server was told unreachable did not say it came back, once"
    );
}

#[test]
fn an_event_it_cannot_take_for_now_tells_the_server_lost_once_and_back_once() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    let payload = item_payload("item.updated", "n1", NOTE, 2);
    server.on(
        "/events",
        vec![stream(vec![event("11", "item.updated", &payload)], held())],
    );
    let read: serde_json::Value = serde_json::from_str(&payload).unwrap();
    let read = serde_json::json!({
        "item": read["item"], "metadata": read["metadata"], "listed": true
    });
    let busy = || crate::scripted::certified(refusal(503, "unavailable"));
    server.on(
        "/items/n1",
        vec![
            busy(),
            busy(),
            busy(),
            crate::scripted::certified(crate::scripted::json(200, &read.to_string())),
        ],
    );
    let (_dir, core) = hydrated(&server);
    let run = follow_on(&core, STILL, None);
    let told: Vec<ChangeEvent> = (0..3)
        .map(|_| match run.changes.recv_timeout(Duration::from_secs(5)) {
            Ok(change) => change.event,
            Err(_) => panic!("no change was told: {:?}", run.ended()),
        })
        .collect();
    run.stop();
    let report = run.ended().unwrap();
    assert_eq!(
        server.seen("/items/n1").len(),
        4,
        "the entering row was not read until its read was answered"
    );
    assert!(
        matches!(&told[0], ChangeEvent::ServerUnreachable(error) if error.to_string().contains("503")),
        "an event a failing server kept from being taken was told as nothing: {told:?}"
    );
    assert_eq!(
        told[1..],
        [
            ChangeEvent::ServerReachable,
            ChangeEvent::Applied("item.updated".into())
        ],
        "the server was told back before the event was taken, or lost more than once"
    );
    assert!(run.changes.try_iter().next().is_none());
    assert_eq!(report.cursor, "11");
}

#[test]
fn a_follow_restarted_while_an_event_cannot_be_taken_tells_nothing_until_it_is_taken() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    let payload = item_payload("item.updated", "n1", NOTE, 2);
    server.on(
        "/events",
        vec![stream(vec![event("11", "item.updated", &payload)], held())],
    );
    let read: serde_json::Value = serde_json::from_str(&payload).unwrap();
    let read = serde_json::json!({
        "item": read["item"], "metadata": read["metadata"], "listed": true
    });
    let busy = || crate::scripted::certified(refusal(503, "unavailable"));
    server.on(
        "/items/n1",
        vec![
            busy(),
            busy(),
            busy(),
            crate::scripted::certified(crate::scripted::json(200, &read.to_string())),
        ],
    );
    let (_dir, core) = hydrated(&server);
    let (sent, heard) = mpsc::channel();
    let run = follow_told(&core, STILL, None, true, move |change| {
        let _ = sent.send(change.clone());
    });
    let first = heard
        .recv_timeout(Duration::from_secs(5))
        .unwrap_or_else(|_| panic!("no change was told: {:?}", run.ended()));
    let second = heard.recv_timeout(Duration::from_secs(5)).unwrap();
    run.stop();
    run.ended().unwrap();
    assert_eq!(
        [first.event, second.event],
        [
            ChangeEvent::ServerReachable,
            ChangeEvent::Applied("item.updated".into())
        ],
        "a caller last told the server was lost was told so again, or told it was back before the event was taken"
    );
    assert_eq!(
        server.seen("/items/n1").len(),
        4,
        "the entering row was not refused three times before it was read"
    );
    assert!(heard.try_iter().next().is_none());
}
