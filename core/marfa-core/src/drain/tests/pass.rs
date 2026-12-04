use super::*;

#[test]
fn a_read_reconciling_a_refusal_refused_naming_no_contract_ends_the_pass() {
    let server = crate::scripted::Scripted::start();
    let rows = ["a", "b"];
    // `a` is refused and read back; the read meets a proxy, so `b` waits.
    server.on(
        "/items/a",
        vec![
            crate::scripted::refusal(400, "invalid"),
            crate::scripted::unnamed(400, "bad_request"),
        ],
    );
    server.on(
        "/items/b",
        vec![crate::scripted::json(200, r#"{"ok":true}"#)],
    );
    let (_dir, core) = deleting(&server, &rows);
    let report = core.drain().unwrap();
    assert_eq!(
        server.seen("/items/b").len(),
        0,
        "the pass went on past a read something in front of the server refused"
    );
    assert!(
        report
            .unavailable
            .as_deref()
            .is_some_and(|why| why.contains("naming no contract")),
        "{report:?}"
    );
    assert_eq!((report.answered, report.undelivered), (1, 1));
}

#[test]
fn drains_at_once_send_each_write_once_and_count_only_their_own() {
    let server = crate::scripted::Scripted::start();
    let rows = ["a", "b", "c"];
    for id in rows {
        server.on(
            &format!("/items/{id}"),
            vec![
                crate::scripted::Answer::Slow {
                    after: std::time::Duration::from_millis(150),
                    answer: Box::new(crate::scripted::json(200, r#"{"ok":true}"#)),
                },
                crate::scripted::certified(crate::scripted::refusal(404, "item_not_found")),
            ],
        );
    }
    server.on("/items", vec![in_the_bin(&[("a", 1), ("b", 1), ("c", 1)])]);
    let (_dir, core) = deleting(&server, &rows);

    let answered: Vec<usize> = std::thread::scope(|scope| {
        let drains: Vec<_> = (0..3)
            .map(|_| scope.spawn(|| core.drain().unwrap().answered))
            .collect();
        drains
            .into_iter()
            .map(|drain| drain.join().unwrap())
            .collect()
    });

    let sent: Vec<usize> = rows
        .iter()
        .map(|id| server.seen(&format!("/items/{id}")).len())
        .collect();
    assert_eq!(
        sent,
        [2, 2, 2],
        "each write needs one original receipt and one fresh read"
    );
    assert_eq!(
        answered.iter().sum::<usize>(),
        3,
        "the drains counted writes another drain had answered: {answered:?}"
    );
    for id in rows {
        held_in_the_bin(&core, id, 1);
    }
}

#[test]
fn a_pass_ends_at_the_first_write_the_server_cannot_take() {
    for (cannot, says) in [
        (crate::scripted::refusal(503, "unavailable"), "503"),
        (
            crate::scripted::refusal(429, "rate_limited"),
            "the server is limiting requests (429)",
        ),
        (
            crate::scripted::Answer::Stall,
            "request to http://127.0.0.1:",
        ),
    ] {
        let server = crate::scripted::Scripted::start();
        let rows = ["a", "b", "c"];
        server.on("/items/a", vec![cannot]);
        for id in &rows[1..] {
            server.on(
                &format!("/items/{id}"),
                vec![crate::scripted::json(200, r#"{"ok":true}"#)],
            );
        }
        let (_dir, core) = deleting(&server, &rows);
        if says.starts_with("request to") {
            // Gone rather than waited out: a refused connection.
            drop(server);
            let report = core.drain().unwrap();
            assert!(
                report
                    .unavailable
                    .as_deref()
                    .is_some_and(|why| why.contains(says)),
                "{report:?}"
            );
            assert_eq!((report.answered, report.undelivered), (0, 3));
            continue;
        }
        let report = core.drain().unwrap();
        assert_eq!(
            (server.seen("/items/b").len(), server.seen("/items/c").len()),
            (0, 0),
            "the pass went on to the writes behind one the server could not take"
        );
        assert_eq!((report.answered, report.undelivered), (0, 3));
        assert!(
            report
                .unavailable
                .as_deref()
                .is_some_and(|why| why.contains(says)),
            "{report:?}"
        );
        assert!(
            core.queue()
                .unwrap()
                .iter()
                .all(|row| row.verdict.is_none() && row.refusals == 0),
            "a write left behind was answered or counted"
        );
    }
}

#[test]
fn local_renewal_failure_preserves_queued_intent_without_counting() {
    for error in [
        CoreError::SignedOut {
            origin: "https://marfa.example".into(),
        },
        CoreError::NoKeychain("locked".into()),
        CoreError::Invalid("unsafe credential lock".into()),
        CoreError::Decoding("malformed token".into()),
        CoreError::Redirected {
            origin: "https://marfa.example".into(),
            status: 302,
            location: Some("/elsewhere".into()),
        },
        CoreError::Server {
            status: 400,
            code: "invalid_scope".into(),
            message: "refused scope".into(),
            details: None,
            request_id: None,
        },
        CoreError::Server {
            status: 400,
            code: "invalid_scope".into(),
            message: "refused scope".into(),
            details: Some(Box::new(
                serde_json::json!({ "required_scope": "items.read" }),
            )),
            request_id: None,
        },
    ] {
        let server = crate::scripted::Scripted::start();
        let (_dir, core) = deleting(&server, &["first", "later"]);
        server.on(
            "/items/first",
            vec![crate::scripted::refusal(401, "unauthorized")],
        );
        let expected = error.clone();
        core.renew_credential_with(Box::new(move |_| Err(error.clone())));
        let before = core.queue().unwrap();
        let payloads: Vec<_> = before
            .iter()
            .map(|row| store::payload_of(&core.conn().unwrap(), &row.id).unwrap())
            .collect();
        assert_eq!(
            core.drain().unwrap_err(),
            CoreError::RenewalFailed(Box::new(expected))
        );
        let after = core.queue().unwrap();
        assert_eq!(before, after);
        for (row, payload) in after.iter().zip(payloads) {
            assert_eq!(
                store::payload_of(&core.conn().unwrap(), &row.id).unwrap(),
                payload
            );
            assert_eq!(row.refusals, 0);
            assert_eq!(row.verdict, None);
        }
        assert!(server.seen("/items/later").is_empty());
    }
}

#[test]
fn renewal_after_an_answer_preserves_progress_and_current_intent() {
    for environmental in [false, true] {
        let server = crate::scripted::Scripted::start();
        let (_dir, core) = deleting(&server, &["prior", "current", "later"]);
        server.on(
            "/items/prior",
            vec![
                crate::scripted::json(200, r#"{"ok":true}"#),
                crate::scripted::certified(crate::scripted::refusal(404, "item_not_found")),
            ],
        );
        server.on("/items", vec![in_the_bin(&[("prior", 1)])]);
        server.on(
            "/items/current",
            vec![crate::scripted::refusal(401, "unauthorized")],
        );
        let error = if environmental {
            CoreError::StorageFull("fixture disk full".into())
        } else {
            CoreError::SignedOut {
                origin: server.url(),
            }
        };
        let expected = error.clone();
        core.renew_credential_with(Box::new(move |_| Err(error.clone())));
        let before = core.queue().unwrap();
        let payloads: Vec<_> = before
            .iter()
            .map(|row| store::payload_of(&core.conn().unwrap(), &row.id).unwrap())
            .collect();
        if environmental {
            let report = core.drain().unwrap();
            assert_eq!((report.answered, report.undelivered), (1, 2));
            assert!(report.unavailable.is_some());
            assert!(report.stopped.is_none());
            assert_eq!(report.verdicts[0].verdict, Some(Verdict::Accepted));
        } else {
            assert_eq!(
                core.drain().unwrap_err(),
                CoreError::RenewalFailed(Box::new(expected))
            );
        }
        let after = core.queue().unwrap();
        assert_eq!(after[0].verdict, Some(Verdict::Accepted));
        assert!(after[0].answered_at.is_some());
        held_in_the_bin(&core, "prior", 1);
        assert_eq!(after[1..], before[1..]);
        for (row, payload) in after.iter().zip(payloads).skip(1) {
            assert_eq!(
                store::payload_of(&core.conn().unwrap(), &row.id).unwrap(),
                payload
            );
            assert_eq!(row.refusals, 0);
            assert!(row.verdict.is_none());
        }
        assert_eq!(server.seen("/items/current").len(), 1);
        assert!(server.seen("/items/later").is_empty());
    }
}

#[test]
fn rate_limited_renewal_reports_its_wait_without_counting_the_write() {
    for (requested, expected) in [
        (Some(120), Some(120)),
        (Some(86_400), Some(300)),
        (None, None),
    ] {
        let server = crate::scripted::Scripted::start();
        let (_dir, core) = deleting(&server, &["current", "later"]);
        server.on(
            "/items/current",
            vec![crate::scripted::refusal(401, "unauthorized")],
        );
        core.renew_credential_with(Box::new(move |_| {
            Err(CoreError::RateLimited {
                code: "rate_limited".into(),
                message: "wait before renewing".into(),
                retry_after_seconds: requested,
                details: None,
                request_id: None,
            })
        }));
        let before = core.queue().unwrap();
        let payload = store::payload_of(&core.conn().unwrap(), &before[0].id).unwrap();
        let report = core.drain().unwrap();
        assert_eq!(report.retry_after_seconds, expected);
        assert_eq!((report.answered, report.undelivered), (0, 2));
        assert!(report.unavailable.is_some());
        assert!(report.stopped.is_none());
        assert_eq!(core.queue().unwrap(), before);
        assert_eq!(
            store::payload_of(&core.conn().unwrap(), &before[0].id).unwrap(),
            payload
        );
        assert!(
            report
                .verdicts
                .iter()
                .all(|row| row.verdict.is_none() && row.refusals == 0)
        );
        assert!(server.seen("/items/later").is_empty());
    }
}

fn answered_with(status: u16, code: &str, wait: &str) -> crate::scripted::Answer {
    crate::scripted::Answer::Json {
        status,
        body: format!(r#"{{"error":{{"code":"{code}","message":"wait"}}}}"#),
        headers: vec![("Retry-After".into(), wait.into())],
    }
}

#[test]
fn a_wait_named_without_a_429_is_not_the_server_limiting_requests() {
    let server = crate::scripted::Scripted::start();
    let (_dir, core) = deleting(&server, &["current", "later"]);
    server.on(
        "/items/current",
        vec![answered_with(503, "service_unavailable", "30")],
    );
    let report = core.drain().unwrap();
    assert_eq!(report.retry_after_seconds, Some(30));
    assert!(!report.limited, "{report:?}");
    let unavailable = report.unavailable.unwrap();
    assert!(!unavailable.contains("limiting"), "{unavailable}");
}

#[test]
fn a_429_asking_for_longer_than_the_cap_says_the_capped_wait() {
    let server = crate::scripted::Scripted::start();
    let (_dir, core) = deleting(&server, &["current", "later"]);
    server.on(
        "/items/current",
        vec![answered_with(429, "rate_limited", "600")],
    );
    let report = core.drain().unwrap();
    assert_eq!(report.retry_after_seconds, Some(300));
    assert!(report.limited);
    assert_eq!(
        report.unavailable.as_deref(),
        Some("the server is limiting requests (429) and asked for a wait of 300s")
    );
    assert_eq!((report.answered, report.undelivered), (0, 2));
}

#[test]
fn a_429_naming_no_contract_blames_what_is_in_front_and_is_not_a_limit() {
    let server = crate::scripted::Scripted::start();
    let (_dir, core) = deleting(&server, &["current", "later"]);
    server.on(
        "/items/current",
        vec![crate::scripted::unnamed(429, "rate_limited")],
    );
    let report = core.drain().unwrap();
    assert!(!report.limited, "{report:?}");
    let unavailable = report.unavailable.unwrap();
    assert!(unavailable.contains("naming no contract"), "{unavailable}");
    assert!(!unavailable.contains("limiting"), "{unavailable}");
}

#[test]
fn a_429_on_the_instance_check_is_the_server_limiting_requests() {
    let server = crate::scripted::Scripted::start();
    let (_dir, core) = deleting(&server, &["current", "later"]);
    server.on("/", vec![answered_with(429, "rate_limited", "45")]);
    let report = core.drain().unwrap();
    assert!(report.limited, "{report:?}");
    assert_eq!(report.retry_after_seconds, Some(45));
    assert_eq!(
        report.unavailable.as_deref(),
        Some("the server is limiting requests (429) and asked for a wait of 45s")
    );
    assert!(server.seen("/items/current").is_empty());
}

#[test]
fn a_refused_renewal_parks_the_queue_and_one_the_network_stopped_waits() {
    let refused = |renewal: CoreError| {
        let server = crate::scripted::Scripted::start();
        server.on(
            "/blobs",
            vec![crate::scripted::refusal(401, "unauthorized")],
        );
        let http = Http::new(&server.url(), "k").unwrap();
        let renewal = std::sync::Mutex::new(Some(renewal));
        http.renew_with(Box::new(move |_| {
            Err(renewal.lock().unwrap().take().expect("renewed once"))
        }));
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bytes");
        std::fs::write(&path, b"hello").unwrap();
        classify(&upload(&http, File::open(&path).unwrap(), "text/plain"))
    };

    assert_eq!(
        refused(CoreError::Unauthorized {
            server: None,
            code: "signed_out".into(),
            message: "the sign-in ended".into(),
        }),
        Classified::BlockQueue(BlockedReason::CredentialRefused)
    );
    assert_eq!(
        refused(CoreError::Network(
            "the token endpoint did not answer".into()
        )),
        Classified::Environmental
    );
}

#[test]
fn an_upload_refused_for_its_token_is_sent_again_whole_under_a_renewed_one() {
    let server = crate::scripted::Scripted::start();
    server.on(
        "/blobs",
        vec![
            crate::scripted::refusal(401, "unauthorized"),
            crate::scripted::json(201, r#"{"hash":"sha256:00","size_bytes":5}"#),
        ],
    );
    let http = Http::new(&server.url(), "k").unwrap();
    http.renew_with(Box::new(|_| Ok("fresh".into())));
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("bytes");
    std::fs::write(&path, b"hello").unwrap();

    let answer = upload(&http, File::open(&path).unwrap(), "text/plain").unwrap();

    assert_eq!(answer.status, 201);
    let sent: Vec<_> = server
        .seen("/blobs")
        .into_iter()
        .map(|seen| (seen.authorization, seen.body))
        .collect();
    assert_eq!(
        sent,
        vec![
            (Some("Bearer k".into()), b"hello".to_vec()),
            (Some("Bearer fresh".into()), b"hello".to_vec()),
        ]
    );
}
#[test]
fn stop_during_instance_confirmation_sends_nothing() {
    use crate::scripted::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;
    let server = Scripted::start();
    server.on(
        "/",
        vec![Answer::Slow {
            after: Duration::from_millis(400),
            answer: Box::new(root(INSTANCE)),
        }],
    );
    server.on(
        "/items/a",
        vec![
            json(200, r#"{"ok":true}"#),
            certified(refusal(404, "item_not_found")),
        ],
    );
    let (_dir, core) = deleting(&server, &["a"]);
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let call = scope.spawn(|| core.drain_until(&stop));
        server.wait_for("/", 1, Duration::from_secs(5));
        assert!(server.seen("/items/a").is_empty());
        stop.store(true, Ordering::Relaxed);
        let result = call.join().unwrap();
        assert!(
            server.seen("/items/a").is_empty(),
            "sent after stop: {:?}; result: {result:?}",
            server.seen("/items/a")
        );
        assert_eq!(result.unwrap_err(), CoreError::Canceled);
    });
}

#[test]
fn stopped_drain_does_not_wait_for_another_drain() {
    use std::sync::atomic::AtomicBool;
    use std::time::Duration;
    let core = Core::open_in_memory(None).unwrap();
    let held = core.one_drain();
    let stop = AtomicBool::new(true);
    let (sent, received) = std::sync::mpsc::channel();
    let immediate = std::thread::scope(|scope| {
        scope.spawn(|| sent.send(core.drain_until(&stop)).unwrap());
        let immediate = received.recv_timeout(Duration::from_millis(250));
        drop(held);
        immediate
    });
    assert!(
        immediate.is_ok(),
        "already-stopped call waited for other drain: {immediate:?}"
    );
    assert_eq!(immediate.unwrap().unwrap_err(), CoreError::Canceled);
}

#[test]
fn a_later_pass_adds_what_it_sent_and_leaves_what_it_left() {
    let mut first = report(3, 1);
    first.unclaimed_sources = vec!["a".into()];
    first.retry_after_seconds = Some(5);
    let mut later = report(2, 0);
    later.unclaimed_sources = vec!["a".into(), "b".into()];
    later.unavailable = Some("the server did not answer".into());
    later.undelivered = 4;
    first.absorb(later);
    assert_eq!(first.answered, 5);
    assert_eq!(first.held, 0, "what waits is what the later pass left");
    assert_eq!(first.undelivered, 4);
    assert_eq!(
        first.unavailable.as_deref(),
        Some("the server did not answer")
    );
    assert_eq!(first.unclaimed_sources, ["a", "b"]);
    assert_eq!(first.retry_after_seconds, Some(5));
}

#[test]
fn a_write_resent_after_a_renewal_is_sent_to_no_other_instance() {
    const OTHER: &str = "00000000-0000-7000-8000-0000000000fe";
    for replaced in [false, true] {
        let server = crate::scripted::Scripted::start();
        let (_dir, core) = deleting(&server, &["first"]);
        server.on(
            "/items/first",
            vec![
                crate::scripted::refusal(401, "unauthorized"),
                crate::scripted::json(200, r#"{"ok":true}"#),
                crate::scripted::certified(crate::scripted::refusal(404, "item_not_found")),
            ],
        );
        server.on("/items", vec![in_the_bin(&[("first", 1)])]);
        let second = if replaced {
            OTHER
        } else {
            crate::scripted::INSTANCE
        };
        server.on(
            "/",
            vec![
                crate::scripted::root(crate::scripted::INSTANCE),
                crate::scripted::root(second),
            ],
        );
        core.renew_credential_with(Box::new(|_| Ok("fresh".into())));
        let row = core.queue().unwrap().remove(0);
        let drained = core.drain();
        assert_eq!(
            server.seen("/").len(),
            2,
            "replaced {replaced}: {:?}",
            server.paths()
        );
        if !replaced {
            // The witness: the write is sent again under the new credential.
            assert_eq!(drained.unwrap().answered, 1);
            assert_eq!(server.seen("/items/first").len(), 3);
            continue;
        }
        match drained {
            Err(CoreError::CopyExpired { reason, .. }) => assert_eq!(reason, INSTANCE_CHANGED),
            other => panic!("a pass that met another instance ended {other:?}"),
        }
        assert_eq!(
            server.seen("/items/first").len(),
            1,
            "the write reached the instance that replaced the copy's own"
        );
        let conn = core.conn().unwrap();
        let kept = store::queued_write(&conn, &row.id).unwrap().unwrap();
        assert_eq!(kept.verdict, None);
        assert!(store::unsent(&conn, &row.id).unwrap());
        assert!(reach::expired(&conn).unwrap());
    }
}

#[test]
fn a_key_in_flight_counts_only_once_it_has_stayed_so_past_the_servers_claim() {
    let server = crate::scripted::Scripted::start();
    server.on(
        "/items/a",
        vec![crate::scripted::refusal(409, "idempotency_key_in_flight")],
    );
    let (_dir, core) = deleting(&server, &["a"]);
    let state = || {
        let write = core.queue().unwrap().pop().unwrap();
        (write.verdict, write.refusals)
    };
    for drain in 1..=5 {
        core.drain().unwrap();
        assert_eq!(
            state(),
            (None, 0),
            "drain {drain} counted an answer the server's claim could still stand behind"
        );
    }
    assert_eq!(
        server.seen("/items/a").len(),
        5,
        "the write was not sent each drain"
    );

    core.conn()
        .unwrap()
        .execute(
            "UPDATE queue SET unanswered_sent_at = unanswered_sent_at - ?1,
                              claim_anchor = claim_anchor - ?1",
            [store::claim_lapse_millis()],
        )
        .unwrap();
    for counted in 1..=4 {
        core.drain().unwrap();
        assert_eq!(
            state(),
            (None, counted),
            "an in-flight answer after the claim lapsed was not counted"
        );
    }
    core.drain().unwrap();
    assert_eq!(
        state(),
        (Some(Verdict::Dead), 5),
        "a key held in flight for good was never marked dead"
    );
}

fn backdate_sends(core: &Core, by: i64) {
    core.conn()
        .unwrap()
        .execute(
            "UPDATE queue SET unanswered_sent_at = unanswered_sent_at - ?1,
                              claim_anchor = claim_anchor - ?1",
            [by],
        )
        .unwrap();
}

#[test]
fn a_timeout_that_took_over_a_lapsed_claim_ends_the_anchor_that_counted_it() {
    let server = crate::scripted::Scripted::start();
    server.on(
        "/items/a",
        vec![
            crate::scripted::refusal(409, "idempotency_key_in_flight"),
            crate::scripted::refusal(503, "unavailable"),
            crate::scripted::refusal(409, "idempotency_key_in_flight"),
        ],
    );
    let (_dir, core) = deleting(&server, &["a"]);
    let state = || {
        let write = core.queue().unwrap().pop().unwrap();
        (write.verdict, write.refusals)
    };
    core.drain().unwrap();
    backdate_sends(&core, store::claim_lapse_millis() + 5_000);
    core.drain().unwrap();
    assert_eq!(state(), (None, 0));
    for drain in 1..=6 {
        core.drain().unwrap();
        assert_eq!(
            state(),
            (None, 0),
            "in-flight answer {drain} after the timeout counted behind the claim that send took"
        );
    }
}

#[test]
fn a_send_whose_answer_never_came_anchors_the_claim_for_the_in_flight_answers_after_it() {
    let server = crate::scripted::Scripted::start();
    server.on(
        "/items/a",
        vec![crate::scripted::refusal(409, "idempotency_key_in_flight")],
    );
    let (_dir, core) = deleting(&server, &["a"]);
    let id = core.queue().unwrap().pop().unwrap().id;
    let state = || {
        let write = core.queue().unwrap().pop().unwrap();
        (write.verdict, write.refusals)
    };
    core.drain().unwrap();
    backdate_sends(&core, store::claim_lapse_millis() + 5_000);
    // A drain that went out and ended before it read the answer: the app was
    // killed, or an error that ends a drain came first. The send is noted and
    // no answer is recorded.
    store::mark_sent(&core.conn().unwrap(), &id).unwrap();
    for drain in 1..=6 {
        core.drain().unwrap();
        assert_eq!(
            state(),
            (None, 0),
            "in-flight answer {drain} after a lost answer counted behind the claim the lost send may hold"
        );
    }
}

#[test]
fn a_member_of_a_split_batch_sent_alone_is_not_counted_on_the_run_of_the_batchs_key() {
    const PATH: &str = "/items/item/tables/steps/rows";
    let server = crate::scripted::Scripted::start();
    let (_dir, core) = deleting(&server, &[]);
    {
        let conn = core.conn().unwrap();
        store::upsert_item(
            &conn,
            &store::testing::note("item", "T", "", "2026-11-19T09:00:00.000Z"),
            None,
            &Default::default(),
        )
        .unwrap();
        conn.execute(
            "INSERT INTO item_tables (item_id, name, state) VALUES ('item', 'steps', 'owed')",
            [],
        )
        .unwrap();
        for (seq, (id, row)) in (100_i64..).zip([
            ("w", "019a5b1e-7c41-7d2e-9f3a-5b8c2d4e6f70"),
            ("m", "019a5b1e-7c41-7d2e-9f3a-5b8c2d4e6f71"),
        ]) {
            let op = json!({ "op": "put", "id": row, "values": { "count": seq } });
            conn.execute(
                "INSERT INTO queue (seq, id, kind, item_id, row_table, idempotency_key, payload, sent, queued_at)
                 VALUES (?1, ?2, 'write_rows', 'item', 'steps', ?2, ?3, 0, 'at')",
                rusqlite::params![seq, id, json!({ "operations": [&op] }).to_string()],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO rows_laid (write_id, seq, item_id, name, id, ops, at)
                 VALUES (?1, ?2, 'item', 'steps', ?3, ?4, 'at')",
                rusqlite::params![id, seq, row, json!([op]).to_string()],
            )
            .unwrap();
        }
    }
    server.on(
        PATH,
        vec![
            crate::scripted::refusal(409, "idempotency_key_in_flight"),
            // The first request finished after all, and its answer is replayed.
            crate::scripted::certified(crate::scripted::Answer::Json {
                status: 400,
                body: r#"{"error":{"code":"validation_failed","message":"scripted","details":{"operation":0}}}"#
                    .into(),
                headers: vec![("Idempotency-Replayed".into(), "true".into())],
            }),
            crate::scripted::refusal(409, "idempotency_key_in_flight"),
        ],
    );
    core.drain().unwrap();
    let batch = server.seen(PATH);
    let sent: serde_json::Value = serde_json::from_slice(&batch[0].body).unwrap();
    assert_eq!(
        sent["operations"].as_array().map(Vec::len),
        Some(2),
        "the two writes did not go as one batch"
    );
    backdate_sends(&core, store::claim_lapse_millis() + 5_000);
    core.drain().unwrap();
    core.drain().unwrap();
    let member = store::queued_write(&core.conn().unwrap(), "m")
        .unwrap()
        .unwrap();
    assert_eq!(
        (member.verdict, member.refusals),
        (None, 0),
        "the member sent alone under its own key was counted at once, on the anchor of the batch's key"
    );
}

#[test]
fn a_write_that_joins_a_batch_takes_the_sends_of_the_batchs_key() {
    let server = crate::scripted::Scripted::start();
    let (_dir, core) = deleting(&server, &["a", "b"]);
    let queue = core.queue().unwrap();
    let (lead, member) = (queue[0].clone(), queue[1].clone());
    let (a, b) = (lead.id.clone(), member.id.clone());
    let conn = core.conn().unwrap();
    store::mark_sent(&conn, &b).unwrap();
    store::note_in_flight(&conn, &b).unwrap();
    conn.execute(
        "UPDATE queue SET claim_anchor = claim_anchor - ?1 WHERE id = ?2",
        rusqlite::params![store::claim_lapse_millis() + 5_000, b],
    )
    .unwrap();
    store::mark_sent(&conn, &a).unwrap();
    crate::drain::rows::mark_joined(&conn, &lead, &[member]).unwrap();
    let sends = |id: &str| -> (Option<i64>, Option<i64>) {
        conn.query_row(
            "SELECT unanswered_sent_at, claim_anchor FROM queue WHERE id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap()
    };
    assert_eq!(
        sends(&b),
        sends(&a),
        "a member kept the sends of a key the batch was not sent under"
    );
}

#[test]
fn a_stop_while_a_write_is_being_sent_ends_the_pass_and_counts_nothing_against_it() {
    let server = crate::scripted::Scripted::start();
    server.on("/items/a", vec![crate::scripted::Answer::Stall]);
    let (_dir, core) = deleting(&server, &["a", "b"]);
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let drain = scope.spawn(|| core.drain_until(&stop));
        server.wait_for("/items/a", 1, std::time::Duration::from_secs(10));
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(drain.join().unwrap().unwrap_err(), CoreError::Canceled);
    });
    assert_eq!(server.seen("/items/b").len(), 0);
    let queue = core.queue().unwrap();
    assert_eq!(queue.len(), 2);
    for write in queue {
        assert_eq!((write.verdict, write.refusals), (None, 0), "{write:?}");
    }
}

// Injected: reads made while taking an answer keep a failed renewal, and a passing busy store cannot be timed.
#[cfg(debug_assertions)]
fn drained_failing_to_take_an_answer(point: &str) -> (Result<DrainReport>, QueuedWrite) {
    let server = crate::scripted::Scripted::start();
    server.on(
        "/items/a",
        vec![crate::scripted::json(200, r#"{"ok":true}"#)],
    );
    let (_dir, core) = deleting(&server, &["a"]);
    let drained = {
        let _fault = crate::fault::fail_on_this_thread(point);
        core.drain()
    };
    assert_eq!(server.seen("/items/a").len(), 1);
    let write = core.queue().unwrap().remove(0);
    (drained, write)
}

#[cfg(debug_assertions)]
#[test]
fn a_store_fault_while_taking_an_answer_is_counted_against_the_write() {
    let (drained, write) = drained_failing_to_take_an_answer("store-fails-at-answer");
    drained.unwrap();
    assert_eq!((write.verdict, write.refusals), (None, 1), "{write:?}");
}

#[cfg(debug_assertions)]
#[test]
fn a_busy_store_while_taking_an_answer_is_not_counted_against_the_write() {
    let (drained, write) = drained_failing_to_take_an_answer("store-busy-at-answer");
    assert!(
        matches!(drained, Err(CoreError::StoreBusy(_))),
        "{drained:?}"
    );
    assert_eq!((write.verdict, write.refusals), (None, 0), "{write:?}");
}

#[cfg(debug_assertions)]
#[test]
fn a_renewal_failed_for_now_while_taking_an_answer_is_not_counted_against_the_write() {
    let (drained, write) = drained_failing_to_take_an_answer("renewal-fails-at-answer");
    assert_eq!(
        drained.unwrap_err(),
        CoreError::RenewalFailed(Box::new(CoreError::Network("offline".into())))
    );
    assert_eq!((write.verdict, write.refusals), (None, 0), "{write:?}");
}
