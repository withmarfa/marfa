use super::test_support::*;
use super::*;
use crate::drain::DrainReport;
use crate::scripted::{Answer, Scripted, Then, refusal};
use std::sync::Arc;
use std::sync::atomic::Ordering;

fn queued_note(core: &Core, server: &Scripted, title: &str) -> (String, Answer) {
    let created = core
        .create_item(&crate::Draft {
            r#type: NOTE.into(),
            properties: serde_json::json!({ "title": title })
                .as_object()
                .unwrap()
                .clone(),
            ..Default::default()
        })
        .unwrap();
    let id = created.item_id.unwrap();
    let item = serde_json::from_str::<serde_json::Value>(&crate::scripted::item_payload(
        "item.created",
        &id,
        NOTE,
        1,
    ))
    .unwrap()["item"]
        .clone();
    let current = serde_json::json!({ "item": item, "metadata": { "tags": [] }, "listed": true });
    server.on(
        &format!("/items/{id}"),
        vec![crate::scripted::certified(crate::scripted::json(
            200,
            &current.to_string(),
        ))],
    );
    server.on(
        "/items/lookup",
        vec![crate::scripted::json(200, r#"{"data":[],"tombstones":[]}"#)],
    );
    let receipt = serde_json::json!({ "item": item }).to_string();
    (id, crate::scripted::json(201, &receipt))
}

fn creates(server: &Scripted) -> Vec<serde_json::Value> {
    server
        .seen("/items")
        .iter()
        .map(|seen| serde_json::from_slice(&seen.body).unwrap())
        .collect()
}

fn drained(run: &Run) -> (Vec<ChangeEvent>, DrainReport) {
    let mut told = Vec::new();
    loop {
        let event = run.change().event;
        told.push(event.clone());
        if let ChangeEvent::QueueDrained(report) = event {
            return (told, report);
        }
    }
}

#[test]
fn a_follow_drains_what_waited_once_its_server_is_back_and_tells_what_it_answered() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    let (_dir, core) = hydrated(&server);
    let (first, took_first) = queued_note(&core, &server, "first");
    let (second, took_second) = queued_note(&core, &server, "second");
    server.on("/items", vec![took_first, took_second]);
    server.on("/events", vec![refusal(503, "unavailable"), held_open()]);
    let run = follow_on(&core, STILL, None);
    let (told, report) = drained(&run);
    assert!(
        matches!(
            told.as_slice(),
            [
                ChangeEvent::ServerUnreachable(_),
                ChangeEvent::ServerReachable,
                ChangeEvent::QueueDrained(_)
            ]
        ),
        "the server's loss and return were not told before the drain: {told:?}"
    );
    assert_eq!(
        (report.answered, report.unavailable, report.stopped),
        (2, None, None),
        "the drain did not answer both writes that waited"
    );
    let sent: Vec<_> = creates(&server)
        .iter()
        .map(|body| body["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        sent,
        [first.clone(), second.clone()],
        "each write was not sent once, in order"
    );
    let queue = core.queue().unwrap();
    assert!(
        queue
            .iter()
            .all(|row| row.verdict == Some(crate::model::Verdict::Accepted)),
        "{queue:?}"
    );
    thread::sleep(MS(100));
    assert_eq!(creates(&server).len(), 2);
    run.stop();
    run.ended().unwrap();
}

#[test]
fn a_follow_that_has_its_server_at_once_does_not_drain() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    let (_dir, core) = hydrated(&server);
    let (_, took) = queued_note(&core, &server, "waiting");
    server.on("/items", vec![took]);
    server.on("/events", vec![held_open()]);
    let run = follow_on(&core, STILL, None);
    server.wait_for("/events", 1, Duration::from_secs(5));
    thread::sleep(MS(150));
    run.stop();
    run.ended().unwrap();
    // The witness that a drain would send it is the test above.
    assert_eq!(
        creates(&server).len(),
        0,
        "a server never lost was drained to"
    );
    assert!(run.changes.try_iter().next().is_none());
}

#[test]
fn a_follow_with_nothing_queued_says_its_server_is_back_and_nothing_of_a_drain() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    let (_dir, core) = hydrated(&server);
    server.on("/events", vec![refusal(503, "unavailable"), held_open()]);
    let run = follow_on(&core, STILL, None);
    assert!(matches!(
        run.change().event,
        ChangeEvent::ServerUnreachable(_)
    ));
    assert_eq!(run.change().event, ChangeEvent::ServerReachable);
    thread::sleep(MS(150));
    run.stop();
    run.ended().unwrap();
    // The witness, a drain told with writes queued, is the first test.
    assert!(
        run.changes.try_iter().next().is_none(),
        "a queue with nothing to send was told of"
    );
}

#[test]
fn a_follow_that_does_not_drain_sends_nothing_when_its_server_is_back() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    let (_dir, core) = hydrated(&server);
    let (_, took) = queued_note(&core, &server, "waiting");
    server.on("/items", vec![took]);
    server.on("/events", vec![refusal(503, "unavailable"), held_open()]);
    let (sent, heard) = mpsc::channel();
    let run = follow_drains(&core, STILL, None, false, false, move |change| {
        let _ = sent.send(change.event.clone());
    });
    wait_until("the server's return was not told", || {
        heard
            .try_iter()
            .any(|event| event == ChangeEvent::ServerReachable)
    });
    thread::sleep(MS(150));
    run.stop();
    run.ended().unwrap();
    assert_eq!(
        creates(&server).len(),
        0,
        "a follow that does not drain sent a write"
    );
    assert!(heard.try_iter().next().is_none());
}

#[test]
fn a_follow_waits_for_a_drain_under_way_then_drains_what_it_left() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    let (_dir, core) = hydrated(&server);
    let (_, took) = queued_note(&core, &server, "waiting");
    server.on("/items", vec![took]);
    server.on("/events", vec![refusal(503, "unavailable"), held_open()]);
    let running = core.one_drain();
    let run = follow_on(&core, STILL, None);
    assert!(matches!(
        run.change().event,
        ChangeEvent::ServerUnreachable(_)
    ));
    assert_eq!(run.change().event, ChangeEvent::ServerReachable);
    thread::sleep(MS(150));
    assert_eq!(creates(&server).len(), 0, "a second drain was started");
    assert!(
        run.changes.try_iter().next().is_none(),
        "a follow told of a drain it had not run"
    );
    drop(running);
    let (_, report) = drained(&run);
    assert_eq!(
        report.answered, 1,
        "the follow did not drain what the drain under way left"
    );
    run.stop();
    run.ended().unwrap();
}

#[test]
fn a_follow_sends_nothing_a_drain_under_way_answered() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    let (_dir, core) = hydrated(&server);
    let (_, took) = queued_note(&core, &server, "waiting");
    server.on("/items", vec![took]);
    server.on("/events", vec![refusal(503, "unavailable"), held_open()]);
    let running = core.one_drain();
    let run = follow_on(&core, STILL, None);
    assert!(matches!(
        run.change().event,
        ChangeEvent::ServerUnreachable(_)
    ));
    assert_eq!(run.change().event, ChangeEvent::ServerReachable);
    assert_eq!(core.drain_held(&running).unwrap().answered, 1);
    drop(running);
    thread::sleep(MS(200));
    run.stop();
    run.ended().unwrap();
    // The witness, a follow that drains what is left once the drain under way ends, is the test above.
    assert_eq!(creates(&server).len(), 1, "a write was sent twice");
    assert!(
        run.changes.try_iter().next().is_none(),
        "a follow told of a drain with nothing left to send"
    );
}

#[test]
fn a_follow_that_ends_on_an_error_sends_no_further_write() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    let (_dir, core) = hydrated(&server);
    let (first, took_first) = queued_note(&core, &server, "first");
    let (_, took_second) = queued_note(&core, &server, "second");
    let answer = Arc::new(AtomicBool::new(false));
    server.on(
        "/items",
        vec![
            Answer::WaitFor {
                ready: Arc::clone(&answer),
                answer: Box::new(took_first),
            },
            took_second,
        ],
    );
    let in_flight = Arc::new(AtomicBool::new(false));
    server.on(
        "/events",
        vec![
            refusal(503, "unavailable"),
            stream(
                vec![],
                Then::WaitFor {
                    entered: Arc::new(AtomicBool::new(false)),
                    ready: Arc::clone(&in_flight),
                    then: Box::new(Then::End),
                },
            ),
            refusal(400, "validation_error"),
        ],
    );
    let run = follow_on(&core, STILL, None);
    server.wait_for("/items", 1, Duration::from_secs(5));
    in_flight.store(true, Ordering::SeqCst);
    server.wait_for("/events", 3, Duration::from_secs(5));
    answer.store(true, Ordering::SeqCst);
    let ended = run.ended();
    assert!(
        matches!(ended, Err(CoreError::Validation { .. })),
        "{ended:?}"
    );
    thread::sleep(MS(200));
    let sent: Vec<_> = creates(&server)
        .iter()
        .map(|body| body["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        sent,
        [first],
        "a follow that ended on an error went on sending its queue"
    );
}

#[test]
fn a_drain_that_fails_is_told_with_its_error() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    let (_dir, core) = hydrated(&server);
    queued_note(&core, &server, "waiting");
    server.on(
        "/items",
        vec![Answer::Json {
            status: 201,
            body: "{}".into(),
            headers: vec![(crate::http::CONTRACT_HEADER.into(), "999".into())],
        }],
    );
    server.on("/events", vec![refusal(503, "unavailable"), held_open()]);
    let run = follow_on(&core, STILL, None);
    let told = loop {
        match run.change().event {
            ChangeEvent::QueueNotDrained(error) => break error,
            ChangeEvent::QueueDrained(report) => panic!("{report:?}"),
            _ => {}
        }
    };
    assert_eq!(told.code(), "contract_mismatch", "{told:?}");
    run.stop();
    run.ended().unwrap();
}

#[test]
fn a_queue_of_only_dead_or_blocked_writes_is_not_drained_until_released() {
    for (verdict, reason) in [
        (crate::model::Verdict::Dead, None),
        (crate::model::Verdict::Blocked, Some("conflict_unresolved")),
        (crate::model::Verdict::Blocked, Some("key_spent")),
        (crate::model::Verdict::Blocked, Some("ancestor_unavailable")),
        (crate::model::Verdict::Blocked, Some("failing_alone")),
        (crate::model::Verdict::Blocked, Some("instance_changed")),
    ] {
        let server = Scripted::start();
        server.on("/types", vec![types(&[(NOTE, None)])]);
        let (_dir, core) = hydrated(&server);
        let (_, took) = queued_note(&core, &server, "stuck");
        server.on("/items", vec![took]);
        let row = core.queue().unwrap()[0].id.clone();
        {
            let mut conn = core.conn().unwrap();
            let tx = conn.transaction().unwrap();
            store::record_verdict(
                &tx,
                &row,
                &store::Answered {
                    verdict,
                    reason,
                    answer: None,
                    conflicted_copy_id: None,
                },
            )
            .unwrap();
            tx.commit().unwrap();
        }
        let back_again = Arc::new(AtomicBool::new(false));
        server.on(
            "/events",
            vec![
                refusal(503, "unavailable"),
                stream(
                    vec![],
                    Then::WaitFor {
                        entered: Arc::new(AtomicBool::new(false)),
                        ready: Arc::clone(&back_again),
                        then: Box::new(Then::End),
                    },
                ),
                refusal(503, "unavailable"),
                held_open(),
            ],
        );
        let run = follow_on(&core, STILL, None);
        assert!(matches!(
            run.change().event,
            ChangeEvent::ServerUnreachable(_)
        ));
        assert_eq!(run.change().event, ChangeEvent::ServerReachable);
        thread::sleep(MS(150));
        assert_eq!(creates(&server).len(), 0, "{verdict:?} {reason:?} was sent");
        assert!(
            run.changes.try_iter().next().is_none(),
            "a drain of nothing sendable was told for {verdict:?} {reason:?}"
        );
        // The witness: released, the same write is drained at the next return.
        assert!(core.release(&row).unwrap());
        back_again.store(true, Ordering::SeqCst);
        let (_, report) = drained(&run);
        assert_eq!(report.answered, 1, "{verdict:?} {reason:?}: {report:?}");
        run.stop();
        run.ended().unwrap();
    }
}

#[test]
fn a_refused_credential_is_told_and_not_tried_again_while_the_server_stays() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    let (_dir, core) = hydrated(&server);
    queued_note(&core, &server, "waiting");
    server.on("/items", vec![refusal(401, "unauthorized")]);
    server.on("/events", vec![refusal(503, "unavailable"), held_open()]);
    let run = follow_on(&core, STILL, None);
    let (_, report) = drained(&run);
    assert!(
        report
            .stopped
            .as_deref()
            .is_some_and(|why| why.contains("credential")),
        "the drain did not say the credential was refused: {report:?}"
    );
    thread::sleep(MS(200));
    assert_eq!(
        creates(&server).len(),
        1,
        "a refused credential was tried again"
    );
    assert!(run.changes.try_iter().next().is_none());
    run.stop();
    run.ended().unwrap();
}

#[test]
fn a_server_that_comes_and_goes_is_drained_once_each_time_it_is_back() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    let (_dir, core) = hydrated(&server);
    let (first, took_first) = queued_note(&core, &server, "first");
    let (second, took_second) = queued_note(&core, &server, "second");
    server.on(
        "/items",
        vec![took_first, refusal(503, "unavailable"), took_second],
    );
    let gone = || refusal(503, "unavailable");
    let ended = || stream(vec![], Then::End);
    let second_back = Arc::new(AtomicBool::new(false));
    server.on(
        "/events",
        vec![
            gone(),
            stream(
                vec![],
                Then::WaitFor {
                    entered: Arc::new(AtomicBool::new(false)),
                    ready: Arc::clone(&second_back),
                    then: Box::new(Then::End),
                },
            ),
            gone(),
            ended(),
            gone(),
            held_open(),
        ],
    );
    let run = follow_on(&core, STILL, None);
    let (_, report) = drained(&run);
    assert_eq!((report.answered, report.undelivered), (1, 1), "{report:?}");
    second_back.store(true, Ordering::SeqCst);
    let (_, report) = drained(&run);
    assert_eq!((report.answered, report.undelivered), (1, 0), "{report:?}");
    wait_until("the stream was not held a third time", || {
        server.seen("/events").len() >= 6
    });
    thread::sleep(MS(150));
    run.stop();
    run.ended().unwrap();
    let told: Vec<_> = run.changes.try_iter().map(|change| change.event).collect();
    assert!(
        !told
            .iter()
            .any(|event| matches!(event, ChangeEvent::QueueDrained(_))),
        "a queue with nothing left to send was drained: {told:?}"
    );
    let sent: Vec<_> = creates(&server)
        .iter()
        .map(|body| body["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        sent,
        [first, second.clone(), second],
        "a write was sent other than once per return, or an answered one again"
    );
    let keys: Vec<_> = core
        .queue()
        .unwrap()
        .into_iter()
        .map(|row| row.verdict)
        .collect();
    assert_eq!(keys, [Some(crate::model::Verdict::Accepted); 2]);
}

#[test]
fn a_server_back_again_while_its_drain_runs_is_drained_once_more_after_it() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    let (_dir, core) = hydrated(&server);
    let (first, took_first) = queued_note(&core, &server, "first");
    let (second, took_second) = queued_note(&core, &server, "second");
    let answer = Arc::new(AtomicBool::new(false));
    server.on(
        "/items",
        vec![
            Answer::WaitFor {
                ready: Arc::clone(&answer),
                answer: Box::new(took_first),
            },
            refusal(503, "unavailable"),
            took_second,
        ],
    );
    let gone = || refusal(503, "unavailable");
    let in_flight = Arc::new(AtomicBool::new(false));
    server.on(
        "/events",
        vec![
            gone(),
            stream(
                vec![],
                Then::WaitFor {
                    entered: Arc::new(AtomicBool::new(false)),
                    ready: Arc::clone(&in_flight),
                    then: Box::new(Then::End),
                },
            ),
            gone(),
            held_open(),
        ],
    );
    let run = follow_on(&core, STILL, None);
    server.wait_for("/items", 1, Duration::from_secs(5));
    in_flight.store(true, Ordering::SeqCst);
    let mut told = Vec::new();
    while told
        .iter()
        .filter(|event| **event == ChangeEvent::ServerReachable)
        .count()
        < 2
    {
        told.push(run.change().event);
    }
    assert_eq!(
        creates(&server).len(),
        1,
        "the first drain was not still under way"
    );
    answer.store(true, Ordering::SeqCst);
    let (_, report) = drained(&run);
    assert_eq!((report.answered, report.undelivered), (1, 1), "{report:?}");
    let (_, report) = drained(&run);
    assert_eq!(
        (report.answered, report.undelivered),
        (1, 0),
        "the server's second return, while the first drain ran, was not drained after it"
    );
    let sent: Vec<_> = creates(&server)
        .iter()
        .map(|body| body["id"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(sent, [first, second.clone(), second]);
    thread::sleep(MS(100));
    assert_eq!(creates(&server).len(), 3);
    run.stop();
    run.ended().unwrap();
}

#[test]
fn a_stop_ends_the_follow_and_its_drain_before_the_next_write() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    let (_dir, core) = hydrated(&server);
    let (_, took_first) = queued_note(&core, &server, "first");
    let (_, took_second) = queued_note(&core, &server, "second");
    let answer = Arc::new(AtomicBool::new(false));
    server.on(
        "/items",
        vec![
            Answer::WaitFor {
                ready: Arc::clone(&answer),
                answer: Box::new(took_first),
            },
            took_second,
        ],
    );
    server.on("/events", vec![refusal(503, "unavailable"), held_open()]);
    let run = follow_on(&core, STILL, None);
    server.wait_for("/items", 1, Duration::from_secs(5));
    run.stop();
    answer.store(true, Ordering::SeqCst);
    run.ended().unwrap();
    assert_eq!(
        creates(&server).len(),
        1,
        "a stopped drain sent its next write"
    );
    let told: Vec<_> = run.changes.try_iter().map(|change| change.event).collect();
    assert!(
        !told
            .iter()
            .any(|event| matches!(event, ChangeEvent::QueueNotDrained(_))),
        "a stop was told as a drain that failed: {told:?}"
    );
    // The witness: unstopped, the second write goes.
    assert_eq!(core.drain().unwrap().answered, 1);
}
