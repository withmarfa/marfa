use super::test_support::*;
use super::*;
use crate::scripted::{Answer, Scripted, Then, event, refusal};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

fn withheld_head(live: Option<&str>) -> Answer {
    let mut frames = vec![
        stream_cursor("14"),
        event(
            "11",
            "item.created",
            &item_payload("item.created", "n1", NOTE, 1),
        ),
    ];
    if let Some(live) = live {
        frames.push(stream_live(Some(live)));
    }
    stream(
        frames,
        Then::Hold {
            keepalive: None,
            lasting: None,
        },
    )
}

fn carried(server: &Scripted, path: &str) -> Vec<String> {
    server
        .seen(path)
        .into_iter()
        .map(|seen| seen.authorization.unwrap_or_default())
        .collect()
}

fn renewing(core: &Core) -> Arc<Mutex<Vec<String>>> {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let told = Arc::clone(&asked);
    core.renew_credential_with(Box::new(move |refused| {
        let mut told = told.lock().unwrap();
        told.push(refused.to_string());
        Ok(format!("fresh-{}", told.len()))
    }));
    asked
}

#[test]
fn a_catch_up_past_its_token_goes_on_under_a_renewed_one() {
    let server = Scripted::start();
    server.on(
        "/types",
        vec![refusal(401, "unauthorized"), types(&[(NOTE, None)])],
    );
    server.on(
        "/events",
        vec![refusal(401, "unauthorized"), withheld_head(Some("14"))],
    );
    let (_dir, core) = hydrated(&server);
    let asked = renewing(&core);
    let report = core.catch_up().unwrap();
    assert_eq!(report.applied, 1);
    assert_eq!(stored_cursor(&core).as_deref(), Some("14"));
    assert_eq!(*asked.lock().unwrap(), ["k", "fresh-1"]);
    assert_eq!(carried(&server, "/types"), ["Bearer k", "Bearer fresh-1"]);
    assert_eq!(
        carried(&server, "/events"),
        ["Bearer fresh-1", "Bearer fresh-2"]
    );
}

#[test]
fn a_bearer_refused_after_its_renewal_is_the_answer() {
    let server = Scripted::start();
    server.on("/types", vec![refusal(401, "unauthorized")]);
    let (_dir, core) = hydrated(&server);
    assert!(matches!(
        core.catch_up(),
        Err(CoreError::CopyExpired { .. })
    ));
    assert_eq!(carried(&server, "/types"), ["Bearer k"]);

    {
        let conn = core.conn().unwrap();
        store::meta_set(&conn, reach::FENCE, crate::scripted::FENCE).unwrap();
        store::meta_set(&conn, store::META_EVENT_CURSOR, "10").unwrap();
    }
    let asked = renewing(&core);
    assert!(matches!(
        core.catch_up(),
        Err(CoreError::CopyExpired { .. })
    ));
    assert_eq!(*asked.lock().unwrap(), ["k"]);
    assert_eq!(
        carried(&server, "/types"),
        ["Bearer k", "Bearer k", "Bearer fresh-1"]
    );
}

fn credential_ended() -> String {
    "event: stream_incomplete\ndata: {\"event_type\":\"stream_incomplete\",\"reason\":\"credential_ended\"}\n\n"
        .into()
}

fn ended_after_two_events() -> Vec<Answer> {
    vec![
        stream(
            vec![
                stream_cursor("14"),
                created("n1", "11"),
                created("n2", "12"),
                credential_ended(),
            ],
            Then::End,
        ),
        stream(
            vec![
                stream_cursor("14"),
                created("n2", "12"),
                created("n3", "13"),
                created("n4", "14"),
                stream_live(Some("14")),
            ],
            Then::End,
        ),
    ]
}

fn asked_from(server: &Scripted) -> Vec<Option<String>> {
    server
        .seen("/events")
        .into_iter()
        .map(|seen| seen.last_event_id)
        .collect()
}

#[test]
fn a_catch_up_whose_stream_ends_for_its_credential_renews_and_reads_on() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    server.on("/events", ended_after_two_events());
    let (_dir, core) = hydrated(&server);
    let asked = renewing(&core);

    let report = core.catch_up().unwrap();

    assert_eq!(
        report.applied, 4,
        "an event was applied twice or not at all"
    );
    assert_eq!(stored_cursor(&core).as_deref(), Some("14"));
    for id in ["n1", "n2", "n3", "n4"] {
        assert!(core.get(id).unwrap().is_some(), "{id} was not applied");
    }
    assert_eq!(*asked.lock().unwrap(), ["k"]);
    assert_eq!(
        asked_from(&server),
        [Some("10".to_string()), Some("11".to_string())]
    );
    assert_eq!(carried(&server, "/events"), ["Bearer k", "Bearer fresh-1"]);
    let paths = server.paths();
    let second = paths.iter().rposition(|path| path == "/events").unwrap();
    assert_eq!(
        paths[second - 1],
        "/",
        "the stream was opened again before the instance was confirmed"
    );
}

#[test]
fn a_catch_up_whose_stream_ends_for_its_credential_is_a_key_refusal_when_it_cannot_renew() {
    let ended = |core: &Core| core.catch_up().unwrap_err();
    let signed_out = |core: &Core| {
        core.renew_credential_with(Box::new(|_| {
            Err(CoreError::SignedOut {
                origin: "scripted".into(),
            })
        }));
    };
    let unreachable = |core: &Core| {
        core.renew_credential_with(Box::new(|_| Err(CoreError::Network("offline".into()))));
    };
    // The witness: the same script, renewed, reads on.
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    server.on("/events", ended_after_two_events());
    let (_dir, core) = hydrated(&server);
    renewing(&core);
    assert!(core.catch_up().is_ok());

    for (how, arrange) in [
        ("a key", None),
        (
            "a sign-in the renewal ended",
            Some(&signed_out as &dyn Fn(&Core)),
        ),
    ] {
        let server = Scripted::start();
        server.on("/types", vec![types(&[(NOTE, None)])]);
        server.on("/events", ended_after_two_events());
        let (_dir, core) = hydrated(&server);
        if let Some(arrange) = arrange {
            arrange(&core);
        }
        let error = ended(&core);
        assert!(
            matches!(&error, CoreError::StreamIncomplete { reason, .. } if reason == "credential_ended"),
            "{how}: {error:?}"
        );
        assert_eq!(server.seen("/events").len(), 1, "{how}");
        assert_eq!(stored_cursor(&core).as_deref(), Some("12"), "{how}");
    }

    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    server.on("/events", ended_after_two_events());
    let (_dir, core) = hydrated(&server);
    unreachable(&core);
    let error = ended(&core);
    assert!(
        matches!(&error, CoreError::RenewalFailed(cause) if matches!(**cause, CoreError::Network(_))),
        "a renewal that failed on the network ended the sign-in: {error:?}"
    );
    assert_eq!(server.seen("/events").len(), 1);
}

#[test]
fn a_stream_ended_again_for_its_credential_under_the_renewed_one_is_not_renewed_for_again() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    server.on(
        "/events",
        vec![
            stream(
                vec![stream_cursor("14"), created("n1", "11"), credential_ended()],
                Then::End,
            ),
            stream(vec![stream_cursor("14"), credential_ended()], Then::End),
        ],
    );
    let (_dir, core) = hydrated(&server);
    let asked = renewing(&core);

    let error = core.catch_up().unwrap_err();

    assert!(
        matches!(&error, CoreError::StreamIncomplete { reason, .. } if reason == "credential_ended"),
        "{error:?}"
    );
    assert_eq!(asked.lock().unwrap().len(), 1);
    assert_eq!(server.seen("/events").len(), 2);
    assert_eq!(stored_cursor(&core).as_deref(), Some("11"));
}

#[test]
fn a_catch_up_stopped_while_it_renews_or_opens_again_ends_canceled() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    server.on("/events", ended_after_two_events());
    let (_dir, core) = hydrated(&server);
    let stop = Arc::new(AtomicBool::new(false));
    let raised = Arc::clone(&stop);
    core.renew_credential_with(Box::new(move |_| {
        raised.store(true, Ordering::SeqCst);
        Ok("fresh".into())
    }));
    let http = core.http.clone().unwrap();
    assert!(matches!(
        catch_up(&core, &http, MS(200), &stop, &mut false),
        Err(CoreError::Canceled)
    ));
    assert_eq!(server.seen("/events").len(), 1);

    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    server.on("/events", ended_after_two_events());
    server.on(
        "/",
        vec![
            crate::scripted::root(crate::scripted::INSTANCE),
            Answer::Stall,
        ],
    );
    let (_dir, core) = hydrated(&server);
    renewing(&core);
    let http = core.http.clone().unwrap();
    let stop = AtomicBool::new(false);
    thread::scope(|scope| {
        scope.spawn(|| {
            server.wait_for("/", 2, Duration::from_secs(5));
            stop.store(true, Ordering::SeqCst);
        });
        assert!(matches!(
            catch_up(&core, &http, MS(200), &stop, &mut false),
            Err(CoreError::Canceled)
        ));
    });
    assert_eq!(server.seen("/events").len(), 1);
}

fn held(frames: Vec<String>) -> Answer {
    stream(
        frames,
        Then::Hold {
            keepalive: None,
            lasting: None,
        },
    )
}

fn opened_for(core: &Core, whole_stream: Duration) {
    core.watch.set_follow_pace(Pace {
        whole_stream,
        ..PACE
    });
}

#[test]
fn a_catch_up_longer_than_one_opening_goes_on_from_the_last_event_it_took() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    server.on(
        "/events",
        vec![
            held(vec![
                stream_cursor("14"),
                created("n1", "11"),
                created("n2", "12"),
            ]),
            held(vec![stream_cursor("14")]),
            held(vec![stream_cursor("14"), created("n3", "13")]),
            stream(
                vec![
                    stream_cursor("14"),
                    created("n4", "14"),
                    stream_live(Some("14")),
                ],
                Then::End,
            ),
        ],
    );
    let (_dir, core) = hydrated(&server);
    opened_for(&core, MS(300));

    let report = core.catch_up().unwrap();

    assert_eq!(report.applied, 4);
    assert_eq!(stored_cursor(&core).as_deref(), Some("14"));
    // Each from the event before the last taken, which the copy compares (`device/fingerprint-missing-resumes-before-last`).
    assert_eq!(
        asked_from(&server),
        ["10", "11", "11", "12"].map(|cursor| Some(cursor.to_string()))
    );
}

#[test]
fn a_catch_up_whose_openings_bring_nothing_new_ends_after_three_and_says_so() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    server.on(
        "/events",
        vec![
            held(vec![stream_cursor("14"), created("n1", "11")]),
            // The event taken already, sent again, is no progress.
            held(vec![stream_cursor("14"), created("n1", "11")]),
        ],
    );
    let (_dir, core) = hydrated(&server);
    opened_for(&core, MS(300));

    let error = core.catch_up().unwrap_err();

    assert!(
        matches!(&error, CoreError::Network(said) if said.contains("no new event in 3 openings")),
        "{error:?}"
    );
    assert_eq!(stored_cursor(&core).as_deref(), Some("11"));
    assert_eq!(server.seen("/events").len(), 4);
}

#[test]
fn a_catch_up_without_the_marker_stops_on_silence_at_the_last_row_applied() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    server.on("/events", vec![withheld_head(None)]);
    let (_dir, core) = hydrated(&server);
    let http = core.http.clone().unwrap();
    assert!(matches!(
        catch_up(&core, &http, MS(200), &AtomicBool::new(false), &mut false),
        Err(CoreError::StreamIncomplete { .. })
    ));
    assert_eq!(stored_cursor(&core).as_deref(), Some("11"));
}

#[test]
fn a_catch_up_and_a_follow_each_let_go_of_a_reread_left_behind() {
    let staged = |core: &Core| {
        let conn = core.conn().unwrap();
        conn.execute(
            "INSERT INTO rows_reread (item_id, name, id, answer) VALUES ('i', 't', 'r', NULL)",
            [],
        )
        .unwrap();
    };
    let left = |core: &Core| -> i64 {
        core.conn()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM rows_reread", [], |row| row.get(0))
            .unwrap()
    };
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    server.on("/events", vec![withheld_head(None)]);
    let (_dir, core) = hydrated(&server);
    staged(&core);
    assert_eq!(left(&core), 1);
    let http = core.http.clone().unwrap();
    let _ = catch_up(&core, &http, MS(200), &AtomicBool::new(false), &mut false);
    assert_eq!(
        left(&core),
        0,
        "a catch-up kept a re-read no purge it takes made"
    );

    server.on("/events", vec![held_open()]);
    staged(&core);
    let seen = server.seen("/events").len();
    let run = follow_on(&core, STILL, None);
    wait_until("the follow never held a stream", || {
        server.seen("/events").len() > seen
    });
    wait_until("a follow kept a re-read no purge it takes made", || {
        left(&core) == 0
    });
    run.stop();
    run.ended().unwrap();
}

#[test]
fn a_catch_up_waits_through_comments_for_a_marker_later_than_its_idle() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    server.on(
        "/events",
        vec![stream(
            vec![
                stream_cursor("14"),
                event(
                    "11",
                    "item.created",
                    &item_payload("item.created", "n1", NOTE, 1),
                ),
            ],
            Then::Later {
                keepalive: MS(50),
                after: MS(2500),
                frames: vec![stream_live(Some("14"))],
            },
        )],
    );
    let (_dir, core) = hydrated(&server);
    let http = core.http.clone().unwrap();
    let report = catch_up(&core, &http, MS(1000), &AtomicBool::new(false), &mut false).unwrap();
    assert_eq!(report.cursor, "14");
}

#[test]
fn a_catch_up_ends_on_silence_before_a_marker_later_than_its_idle() {
    // Witness for the test above: no comment while it reads.
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)])]);
    server.on(
        "/events",
        vec![stream(
            vec![
                stream_cursor("14"),
                event(
                    "11",
                    "item.created",
                    &item_payload("item.created", "n1", NOTE, 1),
                ),
            ],
            Then::Later {
                keepalive: Duration::from_secs(60),
                after: MS(2500),
                frames: vec![stream_live(Some("14"))],
            },
        )],
    );
    let (_dir, core) = hydrated(&server);
    let http = core.http.clone().unwrap();
    assert!(matches!(
        catch_up(&core, &http, MS(1000), &AtomicBool::new(false), &mut false),
        Err(CoreError::StreamIncomplete { .. })
    ));
    assert_eq!(stored_cursor(&core).as_deref(), Some("11"));
}
