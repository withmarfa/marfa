use super::follow::{Asked, Ended, Look, Recovery, Told, read_stream};
use super::test_support::*;
use super::*;
use crate::scripted::{Answer, Scripted, Then, event, refusal};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

#[test]
fn a_stream_that_ends_at_once_is_asked_for_again_after_a_wait_doubling_to_the_most() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    server.on("/events", vec![stream(vec![], Then::End)]);
    let (_dir, core) = hydrated(&server);
    let run = follow_on(&core, QUICK, Some(5));
    let report = run.ended().unwrap();
    assert_eq!(
        run.waits(),
        [MS(10), MS(20), MS(40), MS(40), MS(40)],
        "the wait after a stream that ended early did not double to its most and stay there"
    );
    assert_eq!(server.seen("/events").len(), 5);
    assert_eq!(
        report.reconnects, 4,
        "reconnects counts the streams asked for after the first"
    );
    assert_eq!((report.failed_opens, report.last_failure), (0, None));
}

#[test]
fn a_stream_that_cannot_be_opened_is_asked_for_again_after_a_wait_doubling_to_the_most() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    server.on("/events", vec![refusal(503, "unavailable")]);
    let (_dir, core) = hydrated(&server);
    let run = follow_on(&core, QUICK, Some(4));
    let report = run.ended().unwrap();
    assert_eq!(run.waits(), [MS(10), MS(20), MS(40), MS(40)]);
    assert_eq!(report.failed_opens, 4);
    assert_eq!(report.reconnects, 3);
    let last = report.last_failure.expect("the failure was not recorded");
    assert!(last.contains("503"), "{last}");
}

#[test]
fn a_stream_held_as_long_as_the_most_wait_resets_it() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    let ended = || stream(vec![], Then::End);
    server.on("/events", vec![ended(), ended(), ended(), ended()]);
    let (_dir, core) = hydrated(&server);
    // `follow_paced` reads the clock once when a stream opens and once after it ends, and not for a failed open, so the sixth read is the end of the third stream.
    let reads = AtomicUsize::new(0);
    let still = frozen();
    let most = QUICK.reconnect_most;
    let clock: &'static (dyn Fn() -> Instant + Sync) = Box::leak(Box::new(move || {
        match reads.fetch_add(1, Ordering::SeqCst) {
            5 => still + most,
            _ => still,
        }
    }));
    let pace = Pace { clock, ..QUICK };
    let run = follow_on(&core, pace, Some(3));
    run.ended().unwrap();
    assert_eq!(
        run.waits(),
        [MS(10), MS(20), MS(10)],
        "a stream held for the most wait was followed by a wait, or the next one did not start again from the first"
    );
}

#[test]
fn a_busy_server_is_asked_again_after_the_wait_it_names_up_to_a_bound() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    let limited = |after: &str| Answer::Json {
        status: 429,
        body: r#"{"error":{"code":"rate_limited","message":"scripted"}}"#.into(),
        headers: vec![("Retry-After".into(), after.into())],
    };
    server.on(
        "/events",
        vec![
            limited("1"),
            refusal(408, "request_timeout"),
            limited(&u64::MAX.to_string()),
        ],
    );
    let (_dir, core) = hydrated(&server);
    let run = follow_on(&core, QUICK, Some(3));
    let report = run.ended().unwrap();
    assert_eq!(
        run.waits(),
        [
            Duration::from_secs(1),
            MS(20),
            crate::error::RETRY_AFTER_MOST
        ],
        "a 429's Retry-After was not waited out, a 408 was not asked again, or a Retry-After past the bound was waited out whole"
    );
    assert_eq!(report.failed_opens, 3);
    let last = report.last_failure.expect("the failure was not recorded");
    assert!(last.contains("rate limited"), "{last}");
}

fn stopped_after(
    server: &Scripted,
    path: &str,
    stop: &AtomicBool,
    done: &Receiver<Result<FollowReport>>,
) -> (Duration, FollowReport) {
    server.wait_for(path, 1, Duration::from_secs(5));
    thread::sleep(MS(150));
    let asked = Instant::now();
    stop.store(true, Ordering::Relaxed);
    let report = done
        .recv_timeout(Duration::from_secs(10))
        .expect("the follow did not end")
        .unwrap();
    (asked.elapsed(), report)
}

#[test]
fn a_follow_stops_at_once_while_its_stream_is_talking() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    server.on(
        "/events",
        vec![stream(
            vec![],
            Then::Hold {
                keepalive: Some(MS(20)),
                lasting: None,
            },
        )],
    );
    let (_dir, core) = hydrated(&server);
    let (stop, done) = follow_for_real(&core);
    let (took, _) = stopped_after(&server, "/events", &stop, &done);
    assert!(
        took < Duration::from_secs(1),
        "a follow told to stop went on reading its stream for {took:?}"
    );
}

#[test]
fn a_follow_stops_within_its_poll_while_its_stream_is_silent() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    server.on(
        "/events",
        vec![stream(
            vec![],
            Then::Hold {
                keepalive: None,
                lasting: None,
            },
        )],
    );
    let (_dir, core) = hydrated(&server);
    let (stop, done) = follow_for_real(&core);
    let (took, _) = stopped_after(&server, "/events", &stop, &done);
    assert!(
        took < MS(750),
        "a follow on a silent stream took {took:?} to notice it was told to stop"
    );
}

#[test]
fn a_follow_stops_at_once_while_the_type_catalog_is_still_being_asked_for() {
    let server = Scripted::start();
    server.on("/types", vec![Answer::Stall]);
    let (_dir, core) = hydrated(&server);
    let (stop, done) = follow_for_real(&core);
    let (took, report) = stopped_after(&server, "/types", &stop, &done);
    assert!(
        took < Duration::from_secs(1),
        "a follow waited {took:?} on a catalog nobody answered after it was told to stop"
    );
    assert_eq!(report.cursor, "10");
}

#[test]
fn a_stream_the_server_calls_incomplete_is_opened_again_from_the_cursor() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    server.on(
        "/events",
        vec![
            stream(vec![incomplete()], held()),
            stream(vec![created("n1", "11")], held()),
        ],
    );
    let (_dir, core) = hydrated(&server);
    let run = follow_on(&core, QUICK, None);
    let change = run.change();
    run.stop();
    let report = run.ended().unwrap();
    assert_eq!(change.cursor, "11");
    assert_eq!(
        report.cursor, "11",
        "the report does not say where the follow left the cursor"
    );
    let asked: Vec<_> = server
        .seen("/events")
        .into_iter()
        .map(|seen| seen.last_event_id)
        .collect();
    assert_eq!(asked, [Some("10".to_string()), Some("10".to_string())]);
}

#[test]
fn a_stream_silent_past_the_bound_is_opened_again() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    server.on(
        "/events",
        vec![
            stream(
                vec![],
                Then::Hold {
                    keepalive: None,
                    lasting: None,
                },
            ),
            stream(vec![created("n1", "11")], held()),
        ],
    );
    let (_dir, core) = hydrated(&server);
    let run = follow_on(&core, QUICK, None);
    assert_eq!(run.change().item_id.as_deref(), Some("n1"));
    run.stop();
    run.ended().unwrap();
}

#[derive(Clone)]
struct HeldClock {
    at: Arc<Mutex<Instant>>,
    reads: Arc<AtomicUsize>,
}

impl HeldClock {
    fn new() -> HeldClock {
        HeldClock {
            at: Arc::new(Mutex::new(Instant::now())),
            reads: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn now(&self) -> Instant {
        self.reads.fetch_add(1, Ordering::SeqCst);
        *self.at.lock().unwrap()
    }

    fn pass(&self, by: Duration) {
        *self.at.lock().unwrap() += by;
    }

    /// Waits for two reads of the clock after moving it: at most one is
    /// the stamp of a frame taken before, so the other is a look at
    /// silence with the clock already moved.
    fn pass_and_be_seen(&self, by: Duration, end: &Receiver<Result<Ended>>) {
        let before = self.reads.load(Ordering::SeqCst);
        self.pass(by);
        let hung = Instant::now() + Duration::from_secs(10);
        while self.reads.load(Ordering::SeqCst) < before + 2 {
            if let Ok(read) = end.try_recv() {
                panic!("a stream saying nothing but keepalives was taken as silent: {read:?}");
            }
            assert!(
                Instant::now() < hung,
                "the stream's reader stopped looking at the time"
            );
            thread::sleep(MS(1));
        }
    }
}

#[test]
fn a_keepalive_is_hearing_from_the_server() {
    let server = Scripted::start();
    let (_dir, core) = hydrated(&server);
    let clock = HeldClock::new();
    let (fed, frames) = mpsc::sync_channel::<io::Result<Frame>>(0);
    let (ended, end) = mpsc::channel();
    let reading = clock.clone();
    thread::spawn(move || {
        let (slice, _) = start(&core).unwrap();
        let catalog = crate::catalog::load(&core.conn().unwrap()).unwrap();
        let (asked, (told, heard)) = (Mutex::new(Asked::default()), mpsc::channel());
        let still = AtomicBool::new(false);
        let context = Context::capture(&core.conn().unwrap()).unwrap();
        let http = core.http().unwrap();
        let (looked, looks) = mpsc::channel();
        let recovery = Recovery {
            scope: None,
            core: &core,
            stop: &still,
            asked: &asked,
            told,
            heard: &heard,
        };
        let read = thread::scope(|scope| {
            let mut look = Look {
                scope,
                core: &core,
                context: &context,
                http,
                pace: &QUICK,
                halt: &still,
                told: looked,
                heard: &looks,
                running: false,
                asked: None,
            };
            read_stream(
                &core,
                &context,
                &catalog,
                &slice,
                &frames,
                &AtomicBool::new(false),
                &QUICK,
                &|| reading.now(),
                &mut FollowReport::default(),
                &mut HashSet::new(),
                &mut None,
                &mut look,
                &recovery,
                &mut Told {
                    reachable: Some(true),
                    stalled: false,
                    contact: &mut || {},
                },
                &mut crate::restored::Opening::unanchored(),
                &mut |_| {},
                &mut |_| {},
            )
        });
        let _ = ended.send(read);
    });
    // A send on the rendezvous channel fails once the reader has let the
    // stream go.
    for _ in 0..8 {
        fed.send(Ok(Frame::Comment("keepalive".into())))
            .expect("a stream saying nothing but keepalives was taken as silent");
        clock.pass_and_be_seen(QUICK.silence / 2, &end);
    }
    // Two silences, not one: the last keepalive may have been stamped
    // after the clock passed it, leaving the reader exactly at the bound.
    clock.pass(QUICK.silence * 2);
    let read = end
        .recv_timeout(Duration::from_secs(10))
        .expect("a stream silent past the bound was still being read");
    assert_eq!(
        read.unwrap(),
        Ended::Over,
        "a stream silent past the bound once its keepalives stopped was not let go"
    );
}

#[test]
fn a_stream_that_fails_part_way_is_opened_again() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    server.on(
        "/events",
        vec![
            stream(vec![], Then::Break),
            stream(vec![created("n1", "11")], held()),
        ],
    );
    let (_dir, core) = hydrated(&server);
    let run = follow_on(&core, QUICK, None);
    assert_eq!(run.change().item_id.as_deref(), Some("n1"));
    run.stop();
    run.ended().unwrap();
}

#[test]
fn each_stream_opened_adopts_the_type_catalog_the_server_has_then() {
    let server = Scripted::start();
    server.on(
        "/types",
        vec![
            types(&[(NOTE, None)]),
            types(&[(NOTE, None), ("user.late", Some(NOTE))]),
        ],
    );
    server.on(
        "/events",
        vec![
            stream(vec![], Then::End),
            stream(
                vec![event(
                    "11",
                    "item.created",
                    &item_payload("item.created", "late", "user.late", 1),
                )],
                held(),
            ),
        ],
    );
    let (_dir, core) = hydrated(&server);
    let run = follow_on(&core, QUICK, None);
    let told = run.change();
    let change = run.change();
    run.stop();
    run.ended().unwrap();
    assert_eq!(
        (told.event, told.item_id, told.edge_id),
        (ChangeEvent::CatalogChanged, None, None),
        "the second stream read a changed catalog and its caller was not told"
    );
    assert_eq!(
        change.item_id.as_deref(),
        Some("late"),
        "a type registered between two streams was not learned by the second"
    );
    assert!(core.get("late").unwrap().is_some());
}

#[test]
fn a_conflicted_copy_answers_its_original_and_is_answered_by_it_after_a_reopen() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    let row = |id: &str, tags: &[&str]| {
        let mut value: serde_json::Value =
            serde_json::from_str(&item_payload("item.created", id, NOTE, 1)).unwrap();
        value["metadata"]["tags"] = serde_json::json!(tags);
        value.to_string()
    };
    let link = |id: &str, source: &str| {
        format!(
            r#"{{"event_type":"edge.created","edge":{{"id":"{id}","from_id":"{source}","to_id":"original","edge_type":"derived-from","properties":{{}},"version":1,"created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:00:00Z"}}}}"#
        )
    };
    server.on(
        "/events",
        vec![stream(
            vec![
                stream_cursor("14"),
                event(
                    "11",
                    "item.created",
                    &row("copy", &[crate::CONFLICTED_COPY_TAG]),
                ),
                event("12", "edge.created", &link("e1", "copy")),
                event("13", "item.created", &row("linked", &[])),
                event("14", "edge.created", &link("e2", "linked")),
                stream_live(Some("14")),
            ],
            Then::Hold {
                keepalive: None,
                lasting: None,
            },
        )],
    );
    let (dir, core) = hydrated(&server);
    assert_eq!(core.catch_up().unwrap().applied, 4);
    assert!(core.get("original").unwrap().is_none());
    let answers = |core: &Core| {
        (
            core.original_of_conflicted_copy("copy").unwrap(),
            core.original_of_conflicted_copy("linked").unwrap(),
            core.conflicted_copies_of("original")
                .unwrap()
                .into_iter()
                .map(|item| item.id)
                .collect::<Vec<_>>(),
        )
    };
    let expected = (Some("original".to_string()), None, vec!["copy".to_string()]);
    assert_eq!(answers(&core), expected);
    assert_eq!(
        core.edges_to("original").unwrap().len(),
        2,
        "the linked row's link was not held, so its absence above proves nothing"
    );
    drop(core);
    let reopened = Core::open(dir.path().join("core.sqlite"), None).unwrap();
    assert_eq!(
        answers(&reopened),
        expected,
        "a reopened store lost a conflicted copy's link to its original"
    );
}

#[test]
fn a_change_to_an_edge_names_the_edge() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    let edge = r#"{"event_type":"edge.created","edge":{"id":"e1","from_id":"row","to_id":"other","edge_type":"references","properties":{},"version":1,"created_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:00:00Z"}}"#;
    server.on(
        "/events",
        vec![stream(vec![event("11", "edge.created", edge)], held())],
    );
    let (_dir, core) = hydrated(&server);
    {
        let conn = core.conn().unwrap();
        let row = store::testing::wire_item(
            "row",
            NOTE,
            "active",
            "2026-01-01T00:00:00Z",
            serde_json::json!({ "title": "row" }),
        );
        store::upsert_item(
            &conn,
            &row,
            Some(&[]),
            &marfa_rules::catalog::Indexing::default(),
        )
        .unwrap();
    }
    let run = follow_on(&core, QUICK, None);
    let change = run.change();
    run.stop();
    run.ended().unwrap();
    assert_eq!(
        (change.event, change.item_id, change.edge_id),
        (
            ChangeEvent::Applied("edge.created".into()),
            None,
            Some("e1".to_string())
        )
    );
}

#[test]
fn a_listener_told_of_a_change_can_read_the_row_it_names() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    server.on("/events", vec![stream(vec![created("n1", "11")], held())]);
    let (_dir, core) = hydrated(&server);
    let (read, rows) = mpsc::channel();
    let reader = Arc::clone(&core);
    let run = follow_telling(&core, QUICK, None, move |change| {
        let id = change.item_id.clone().unwrap();
        let _ = read.send(reader.get(&id).map(|row| row.map(|row| row.id)));
    });
    let row = rows
        .recv_timeout(Duration::from_secs(5))
        .expect("the listener could not read the row it was told of, so the follow held the store while telling it");
    run.stop();
    run.ended().unwrap();
    assert_eq!(row, Ok(Some("n1".to_string())));
}

#[test]
fn a_fault_on_the_follows_thread_ends_it_as_a_fault_and_frees_the_stream() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    server.on("/events", vec![stream(vec![created("n1", "11")], held())]);
    let (_dir, core) = hydrated(&server);
    let ended = core.follow(&AtomicBool::new(false), false, |_| {
        panic!("a listener fault")
    });
    match ended {
        Err(CoreError::Fault(said)) => assert!(
            said.contains("a fault in the core: a listener fault"),
            "{said}"
        ),
        other => panic!("a fault ended the follow as {other:?}"),
    }
    assert!(core.claim_stream(crate::Mover::CatchUp).is_ok());
    assert!(core.claim_follow().is_ok());
}
