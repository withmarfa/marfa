use super::testing::*;
use super::*;
use crate::model::LastFailure;

#[test]
fn a_queued_write_round_trips_through_every_column() {
    let conn = conn();
    // Every value distinct, because the reader is positional.
    conn.execute(
        "INSERT INTO queue (
                 id, kind, item_id, to_id, edge_id, namespace, tag, blob,
                 base_version, idempotency_key, payload, depends_on, verdict, reason,
                 answer, conflicted_copy_id, refusals, environmental_streak,
                 last_failure, queued_at, answered_at, seq, queued_seq, answered_after_seq
             ) VALUES (
                 'q-id', 'update_item', 'the-item', 'the-target', 'the-edge',
                 'the-namespace', 'the-tag', 'the-blob', 7, 'the-key', '{}',
                 '[\"first\",\"second\"]', 'blocked', 'key_spent',
                 '{\"error\":\"as sent\"}', 'the-sibling', 3, 2,
                 '{\"status\":413,\"text\":\"too large\"}',
                 '2026-01-01T00:00:00Z', '2026-01-02T00:00:00Z', 5, 11, 13
             )",
        [],
    )
    .unwrap();

    let writes = queued_writes(&conn).unwrap();
    assert_eq!(writes.len(), 1);
    let write = &writes[0];
    assert_eq!(write.id, "q-id");
    assert_eq!(write.kind, WriteKind::UpdateItem);
    assert_eq!(write.item_id.as_deref(), Some("the-item"));
    assert_eq!(write.to_id.as_deref(), Some("the-target"));
    assert_eq!(write.edge_id.as_deref(), Some("the-edge"));
    assert_eq!(write.namespace.as_deref(), Some("the-namespace"));
    assert_eq!(write.tag.as_deref(), Some("the-tag"));
    assert_eq!(write.blob.as_deref(), Some("the-blob"));
    assert_eq!(write.base_version, Some(7));
    assert_eq!(write.idempotency_key, "the-key");
    assert_eq!(write.depends_on, vec!["first", "second"]);
    assert_eq!(write.verdict, Some(Verdict::Blocked));
    assert_eq!(write.reason.as_deref(), Some("key_spent"));
    assert_eq!(write.answer.as_deref(), Some("{\"error\":\"as sent\"}"));
    assert_eq!(write.conflicted_copy_id.as_deref(), Some("the-sibling"));
    assert_eq!(write.refusals, 3);
    assert_eq!(write.environmental_streak, 2);
    assert_eq!(
        write.last_failure,
        Some(LastFailure {
            status: Some(413),
            text: Some("too large".into())
        })
    );
    assert_eq!(write.queued_at, "2026-01-01T00:00:00Z");
    assert_eq!(write.answered_at.as_deref(), Some("2026-01-02T00:00:00Z"));
    assert_eq!(write.seq, 11);
    assert_eq!(write.answered_after_seq, Some(13));
}

fn upload(conn: &Connection) -> QueuedWrite {
    enqueue(
        conn,
        &NewWrite {
            kind: WriteKind::UploadBlob,
            item_id: None,
            to_id: None,
            edge_id: None,
            namespace: None,
            tag: None,
            blob: Some("a-blob"),
            base_version: None,
            payload: "{}",
            depends_on: &[],
        },
    )
    .unwrap()
}

fn answer(conn: &Connection, id: &str, verdict: Verdict, reason: Option<&str>) {
    record_verdict(
        conn,
        id,
        &Answered {
            verdict,
            reason,
            answer: None,
            conflicted_copy_id: None,
        },
    )
    .unwrap();
}

fn answered_after(conn: &Connection, id: &str) -> Option<i64> {
    queued_write(conn, id).unwrap().unwrap().answered_after_seq
}

#[test]
fn a_write_queued_after_the_top_write_is_cleared_numbers_above_it() {
    let conn = conn();
    let first = upload(&conn);
    let top = upload(&conn);
    assert!(top.seq > first.seq);
    answer(&conn, &first.id, Verdict::Accepted, None);
    answer(&conn, &top.id, Verdict::Accepted, None);
    assert_eq!(forget_answered(&conn).unwrap(), 2);
    assert!(queued_writes(&conn).unwrap().is_empty());

    let next = upload(&conn);
    assert!(
        next.seq > top.seq,
        "the write took {}, a number a cleared write had",
        next.seq
    );
}

#[test]
fn an_answer_records_the_highest_number_given_then_and_loses_it_when_unanswered() {
    let conn = conn();
    let first = upload(&conn);
    let second = upload(&conn);
    assert_eq!(answered_after(&conn, &first.id), None);

    answer(&conn, &first.id, Verdict::Accepted, None);
    assert_eq!(answered_after(&conn, &first.id), Some(second.seq));
    let later = upload(&conn);
    assert!(later.seq > second.seq);

    answer(
        &conn,
        &second.id,
        Verdict::Blocked,
        Some(BlockedReason::CredentialRefused.as_str()),
    );
    assert_eq!(answered_after(&conn, &second.id), Some(later.seq));
    assert_eq!(unblock_self_clearing(&conn).unwrap(), 1);
    assert_eq!(answered_after(&conn, &second.id), None);

    assert_eq!(
        block_unanswered(&conn, BlockedReason::CredentialRefused).unwrap(),
        2
    );
    let top = later.seq;
    assert_eq!(answered_after(&conn, &second.id), Some(top));
    assert_eq!(answered_after(&conn, &later.id), Some(top));
    assert_eq!(answered_after(&conn, &first.id), Some(second.seq));
}

#[test]
fn the_mark_is_raised_to_what_a_store_had_given_and_never_lowered() {
    let conn = conn();
    raise_queue_seq(&conn, Some(40)).unwrap();
    assert_eq!(upload(&conn).seq, 41);
    raise_queue_seq(&conn, Some(5)).unwrap();
    raise_queue_seq(&conn, None).unwrap();
    assert_eq!(upload(&conn).seq, 42);
}

#[test]
fn a_send_is_numbered_one_past_the_highest_and_before_that_has_no_number() {
    let conn = conn();
    let write = enqueue(
        &conn,
        &NewWrite {
            kind: WriteKind::UploadBlob,
            item_id: None,
            to_id: None,
            edge_id: None,
            namespace: None,
            tag: None,
            blob: Some("a-blob"),
            base_version: None,
            payload: "{}",
            depends_on: &[],
        },
    )
    .unwrap();
    assert_eq!(last_sent_seq(&conn, &write.id).unwrap(), None);
    assert_eq!(last_sent_seq(&conn, "no-such-write").unwrap(), None);

    mark_sent(&conn, &write.id).unwrap();
    assert_eq!(last_sent_seq(&conn, &write.id).unwrap(), Some(1));
    let other = enqueue(
        &conn,
        &NewWrite {
            kind: WriteKind::UploadBlob,
            item_id: None,
            to_id: None,
            edge_id: None,
            namespace: None,
            tag: None,
            blob: Some("another-blob"),
            base_version: None,
            payload: "{}",
            depends_on: &[],
        },
    )
    .unwrap();
    mark_sent(&conn, &other.id).unwrap();
    mark_sent(&conn, &write.id).unwrap();
    assert_eq!(
        (
            last_sent_seq(&conn, &other.id).unwrap(),
            last_sent_seq(&conn, &write.id).unwrap()
        ),
        (Some(2), Some(3)),
        "a send was not numbered after every send before it, across writes"
    );
}

/// The progress-handler ticks (one for every 100 steps of SQLite's virtual
/// machine) it takes to mark one write sent, with `queued` writes in the
/// queue, `sent` of them already sent.
fn ticks_to_mark_sent(queued: usize, sent: usize) -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static TICKS: AtomicU64 = AtomicU64::new(0);
    let mut conn = conn();
    let mut last = String::new();
    let tx = conn.unchecked_transaction().unwrap();
    for number in 0..queued {
        let write = enqueue(
            &tx,
            &NewWrite {
                kind: WriteKind::UploadBlob,
                item_id: None,
                to_id: None,
                edge_id: None,
                namespace: None,
                tag: None,
                blob: Some(&format!("blob-{number}")),
                base_version: None,
                payload: "{}",
                depends_on: &[],
            },
        )
        .unwrap();
        if number < sent {
            mark_sent(&tx, &write.id).unwrap();
        }
        last = write.id;
    }
    tx.commit().unwrap();
    TICKS.store(0, Ordering::SeqCst);
    let _ = conn.progress_handler(
        100,
        Some(|| {
            TICKS.fetch_add(1, Ordering::SeqCst);
            false
        }),
    );
    mark_sent(&conn, &last).unwrap();
    let _ = conn.progress_handler(100, None::<fn() -> bool>);
    TICKS.load(Ordering::SeqCst)
}

#[test]
fn marking_a_write_sent_costs_the_same_whatever_the_queue_holds() {
    let small = ticks_to_mark_sent(50, 49);
    let large = ticks_to_mark_sent(3_000, 2_999);
    assert!(
        large <= small + 2,
        "marking a write sent took {large} ticks with 3,000 writes queued and {small} with 50"
    );
}

#[test]
fn a_streak_of_environmental_failures_ends_with_any_other_outcome() {
    let conn = conn();
    let queue = || {
        enqueue(
            &conn,
            &NewWrite {
                kind: WriteKind::UploadBlob,
                item_id: None,
                to_id: None,
                edge_id: None,
                namespace: None,
                tag: None,
                blob: Some("a-blob"),
                base_version: None,
                payload: "{}",
                depends_on: &[],
            },
        )
        .unwrap()
    };
    let met = LastFailure::of(Some(413), b"too large");
    let state = |id: &str| {
        let write = queued_write(&conn, id).unwrap().unwrap();
        (write.environmental_streak, write.last_failure.is_some())
    };
    let began = |id: &str| -> Option<i64> {
        conn.query_row(
            "SELECT environmental_since FROM queue WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
        .unwrap()
    };
    let fail = |id: &str, times: i64| {
        for _ in 0..times {
            count_environmental(&conn, id, &met).unwrap();
        }
    };

    // A failure more than fifteen minutes after the last, or after a time
    // the clock has not reached, begins a new run.
    let set_last = |id: &str, behind_ms: i64| {
        conn.execute(
            "UPDATE queue SET environmental_since = environmental_since - ?2,
                                  environmental_last = environmental_last - ?2
                  WHERE id = ?1",
            params![id, behind_ms],
        )
        .unwrap();
    };
    let minute = 60_000;
    let old_run = queue();
    fail(&old_run.id, 2);
    set_last(&old_run.id, 14 * minute);
    let kept = count_environmental(&conn, &old_run.id, &met).unwrap();
    assert_eq!(kept.count, 3, "a gap under fifteen minutes began a new run");
    set_last(&old_run.id, 16 * minute);
    let again = count_environmental(&conn, &old_run.id, &met).unwrap();
    assert_eq!(again.count, 1, "a gap over fifteen minutes kept the run");
    assert!(
        now_millis() - again.began_ms < minute,
        "the new run did not begin at the failure"
    );

    let ahead = queue();
    fail(&ahead.id, 2);
    set_last(&ahead.id, -24 * 60 * minute);
    let restarted = count_environmental(&conn, &ahead.id, &met).unwrap();
    assert_eq!(restarted.count, 1, "a run ahead of the clock was kept");
    assert!(
        restarted.began_ms <= now_millis(),
        "the run still began ahead of the clock"
    );

    let counted = queue();
    assert_eq!(began(&counted.id), None);
    let first = count_environmental(&conn, &counted.id, &met).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(5));
    let second = count_environmental(&conn, &counted.id, &met).unwrap();
    assert_eq!(
        (first.count, second.count, second.began_ms),
        (1, 2, first.began_ms),
        "a second failure moved the start of the run"
    );
    assert_eq!(state(&counted.id), (2, true));
    assert_eq!(count_refusal(&conn, &counted.id).unwrap(), 1);
    assert_eq!(
        state(&counted.id),
        (0, false),
        "a refusal counted left the run of environmental failures standing"
    );
    assert_eq!(
        began(&counted.id),
        None,
        "a refusal left the start standing"
    );

    let answered = queue();
    fail(&answered.id, 2);
    record_verdict(
        &conn,
        &answered.id,
        &Answered {
            verdict: Verdict::Accepted,
            reason: None,
            answer: None,
            conflicted_copy_id: None,
        },
    )
    .unwrap();
    assert_eq!(state(&answered.id), (0, false));

    // The witness: set aside, the run and the last answer are what the
    // queue shows, so a verdict does not always clear them.
    let aside = queue();
    fail(&aside.id, 3);
    record_verdict(
        &conn,
        &aside.id,
        &Answered {
            verdict: Verdict::Blocked,
            reason: Some(BlockedReason::FailingAlone.as_str()),
            answer: None,
            conflicted_copy_id: None,
        },
    )
    .unwrap();
    assert_eq!(state(&aside.id), (3, true));
    assert!(began(&aside.id).is_some());
    assert!(release(&conn, &aside.id).unwrap());
    assert_eq!(
        (state(&aside.id), began(&aside.id)),
        ((0, false), None),
        "a release left the run of the write it took back"
    );

    // An answer that says nothing of the write is recorded and nothing
    // else moves.
    let limited = queue();
    fail(&limited.id, 2);
    let before = began(&limited.id);
    note_last_failure(&conn, &limited.id, &LastFailure::of(Some(429), b"slow")).unwrap();
    assert_eq!(
        (state(&limited.id), began(&limited.id)),
        ((2, true), before),
        "recording the last answer moved the streak or its start"
    );
    assert_eq!(
        queued_write(&conn, &limited.id)
            .unwrap()
            .unwrap()
            .last_failure
            .map(|failure| failure.status),
        Some(Some(429))
    );
}

#[test]
fn the_closed_sets_agree_with_the_schema_and_the_reader_refuses_the_rest() {
    let conn = conn();
    for kind in WriteKind::ALL {
        let queued = enqueue(
            &conn,
            &NewWrite {
                kind,
                item_id: Some("an-item"),
                to_id: None,
                edge_id: None,
                namespace: None,
                tag: None,
                blob: None,
                base_version: None,
                payload: "{}",
                depends_on: &[],
            },
        )
        .unwrap_or_else(|error| panic!("{kind} is in the set and the schema refused it: {error}"));
        assert_eq!(queued.kind, kind);
    }
    // A device never queues a purge, so the kind must not be holdable at all.
    assert!("purge_item".parse::<WriteKind>().is_err());
    assert!(
        conn.execute(
            "INSERT INTO queue (id, kind, idempotency_key, payload, queued_at)
                 VALUES ('purge', 'purge_item', 'purge-key', '{}', '2026-01-01T00:00:00Z')",
            [],
        )
        .is_err(),
        "the schema holds a purge"
    );

    let verdict_row = |id: &str, verdict: &str, reason: Option<&str>| {
        conn.execute(
            "INSERT INTO queue (id, kind, idempotency_key, payload, verdict, reason, queued_at)
                 VALUES (?1, 'update_item', ?1, '{}', ?2, ?3, '2026-01-01T00:00:00Z')",
            params![id, verdict, reason],
        )
    };
    for verdict in Verdict::ALL {
        let reason = (verdict == Verdict::Blocked).then_some("key_spent");
        verdict_row(verdict.as_str(), verdict.as_str(), reason).unwrap_or_else(|error| {
            panic!("{verdict} is in the set and the schema refused it: {error}")
        });
    }
    let read = queued_writes(&conn).unwrap();
    for verdict in Verdict::ALL {
        let row = read.iter().find(|row| row.id == verdict.as_str()).unwrap();
        assert_eq!(row.verdict, Some(verdict));
    }
    let blocked = read.iter().find(|row| row.id == "blocked").unwrap();
    assert_eq!(blocked.blocked_reason(), Some(BlockedReason::KeySpent));

    verdict_row("stray", "blocked", Some("no_such_reason")).unwrap();
    assert!(matches!(queued_writes(&conn), Err(CoreError::Store(_))));
}

#[test]
fn timestamp_reprojection_preserves_the_queued_request_and_retry_key() {
    for (spelling, expected) in [
        ("2026-01-01T01:00:00.500+01:00", "2026-01-01T00:00:00.500Z"),
        ("invalid", "invalid"),
    ] {
        let conn = conn();
        let row = note("held", "server", "", "2026-01-01T00:00:00.000Z");
        upsert_item(&conn, &row, None, &Indexing::default()).unwrap();
        let payload =
            serde_json::json!({ "type": "core.note", "occurred_at": spelling, "properties": {} })
                .to_string();
        let queued = enqueue(
            &conn,
            &NewWrite {
                kind: WriteKind::CreateItem,
                item_id: Some("held"),
                to_id: None,
                edge_id: None,
                namespace: None,
                tag: None,
                blob: None,
                base_version: None,
                payload: &payload,
                depends_on: &[],
            },
        )
        .unwrap();
        for _ in 0..2 {
            lay_waiting_writes_over(&conn, "held", &|_| Indexing::default()).unwrap();
            let item = items_by_ids(&conn, &["held".into()])
                .unwrap()
                .pop()
                .unwrap();
            assert_eq!(item.occurred_at, expected);
            let waiting = waiting_writes_for_item(&conn, "held")
                .unwrap()
                .pop()
                .unwrap();
            assert_eq!(waiting.body, queued.body);
            assert_eq!(waiting.idempotency_key, queued.idempotency_key);
        }
    }
}

#[test]
fn a_drain_unblocks_the_reasons_that_clear_and_no_other() {
    let conn = conn();
    for reason in BlockedReason::ALL
        .map(BlockedReason::as_str)
        .into_iter()
        .chain([crate::model::AWAITING_DEPENDENCY])
    {
        conn.execute(
            "INSERT INTO queue (id, kind, idempotency_key, payload, verdict, reason, queued_at)
                 VALUES (?1, 'update_item', ?1, '{}', 'blocked', ?1, '2026-01-01T00:00:00Z')",
            [reason],
        )
        .unwrap();
    }
    unblock_self_clearing(&conn).unwrap();
    let mut unblocked: Vec<String> = queued_writes(&conn)
        .unwrap()
        .into_iter()
        .filter(|row| row.verdict.is_none())
        .map(|row| row.id)
        .collect();
    unblocked.sort();
    assert_eq!(unblocked, vec!["awaiting_dependency", "credential_refused"]);
}

#[test]
fn every_write_to_a_row_or_an_edge_follows_the_one_ahead_of_it() {
    let conn = conn();
    let queue = |kind: WriteKind, edge: Option<&str>| {
        enqueue(
            &conn,
            &NewWrite {
                kind,
                item_id: Some("row"),
                to_id: None,
                edge_id: edge,
                namespace: None,
                tag: None,
                blob: None,
                base_version: None,
                payload: "{}",
                depends_on: &[],
            },
        )
        .unwrap()
    };
    for subject in [Subject::Item, Subject::Edge] {
        let edge = (subject == Subject::Edge).then_some("link");
        let mut ahead: Option<String> = None;
        for kind in subject.kinds() {
            let queued = queue(kind, edge);
            assert_eq!(
                queued.follows, ahead,
                "a {kind} does not follow the write to the same {subject:?} ahead of it"
            );
            ahead = Some(queued.id);
        }
        for verdict in [Verdict::Refused, Verdict::Dead] {
            let answered = ahead.clone().unwrap();
            record_verdict(
                &conn,
                &answered,
                &Answered {
                    verdict,
                    reason: None,
                    answer: None,
                    conflicted_copy_id: None,
                },
            )
            .unwrap();
            let behind = queue(subject.kinds()[0], edge);
            assert_eq!(
                behind.follows.as_deref(),
                Some(answered.as_str()),
                "a write behind a {verdict} one does not follow it"
            );
            ahead = Some(behind.id);
        }
    }
    assert_eq!(queue(WriteKind::UploadBlob, None).follows, None);
    assert_eq!(
        Subject::Item.kinds().len() + Subject::Edge.kinds().len(),
        14
    );
}

#[test]
fn a_write_follows_the_write_ahead_of_it_to_the_same_row() {
    let conn = conn();
    let queue = |kind: WriteKind, item: &str, edge: Option<&str>| {
        enqueue(
            &conn,
            &NewWrite {
                kind,
                item_id: Some(item),
                to_id: None,
                edge_id: edge,
                namespace: None,
                tag: None,
                blob: None,
                base_version: Some(1),
                payload: "{}",
                depends_on: &[],
            },
        )
        .unwrap()
    };
    let first = queue(WriteKind::UpdateItem, "row", None);
    assert_eq!(first.follows, None);
    let written = queue(WriteKind::AddTag, "row", None);
    assert_eq!(written.follows.as_deref(), Some(first.id.as_str()));
    record_verdict(
        &conn,
        &written.id,
        &Answered {
            verdict: Verdict::Accepted,
            reason: None,
            answer: None,
            conflicted_copy_id: None,
        },
    )
    .unwrap();
    let edge = queue(WriteKind::UpdateEdge, "row", Some("link"));
    assert_eq!(edge.follows, None);
    queue(WriteKind::UpdateItem, "other", None);
    let delete = queue(WriteKind::DeleteItem, "row", None);
    assert_eq!(
        delete.follows.as_deref(),
        Some(first.id.as_str()),
        "the delete follows the written tag, an edge or another row rather than the edit ahead of it"
    );
    let next_edge = queue(WriteKind::DeleteEdge, "row", Some("link"));
    assert_eq!(next_edge.follows.as_deref(), Some(edge.id.as_str()));
    let upload = queue(WriteKind::UploadBlob, "row", None);
    assert_eq!(upload.follows, None);
}

#[test]
fn waiting_writes_are_found_through_the_indexes() {
    let conn = conn();
    let waiting = |column: &str| {
        format!(
            "SELECT {QUEUE_COLUMNS} FROM queue
              WHERE {column} = ?1 AND (verdict IS NULL OR verdict = ?2) ORDER BY seq ASC"
        )
    };
    for (sql, indexes) in [
        (waiting("item_id"), &["queue_item"][..]),
        (waiting("edge_id"), &["queue_edge"]),
        (
            restored::sent_write_waiting(Subject::Item),
            &["queue_item", "queue_sent_seq"],
        ),
        (
            restored::sent_write_waiting(Subject::Edge),
            &["queue_edge", "queue_sent_seq"],
        ),
    ] {
        let plan = conn
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .unwrap()
            .query_map(["x", "blocked"], |row| row.get::<_, String>(3))
            .unwrap()
            .map(|detail| detail.unwrap())
            .collect::<Vec<_>>()
            .join("; ");
        for index in indexes {
            let search = format!("SEARCH queue USING INDEX {index} ");
            assert!(plan.contains(&search), "{plan}");
        }
    }
    // A folder's item is named by every link write beneath it.
    let activity: String = conn
        .query_row(
            "EXPLAIN QUERY PLAN SELECT max(queued_at) FROM waiting_activity WHERE item_id = 'x'",
            [],
            |row| row.get(3),
        )
        .unwrap();
    assert!(
        activity.ends_with("queue_item (item_id=? AND kind=?)"),
        "{activity}"
    );
}

#[test]
fn a_look_for_a_waiting_write_costs_the_same_however_many_were_sent() {
    let steps = |sent: i64, subject: Subject| {
        let conn = conn();
        conn.execute(
            "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < ?1)
             INSERT INTO queue (id, kind, item_id, idempotency_key, payload, sent, verdict,
                                last_sent_seq, queued_at)
               SELECT 'write-' || i, iif(i % 2, 'create_item', 'update_item'), 'item-' || i,
                      'key-' || i, json_object('title', 'note ' || i), 1,
                      iif(i % 3, 'accepted', NULL), i, '2026-01-01T00:00:00Z'
                 FROM n",
            [sent],
        )
        .unwrap();
        let mut look = conn
            .prepare(&restored::sent_write_waiting(subject))
            .unwrap();
        assert!(!look.exists(params!["other", None::<String>]).unwrap());
        look.get_status(rusqlite::StatementStatus::VmStep)
    };
    for subject in [Subject::Item, Subject::Edge] {
        assert_eq!(steps(10, subject), steps(2_000, subject), "{subject:?}");
    }
}

#[test]
fn an_edit_sent_as_a_conflicted_copy_waits_under_the_copy_s_id() {
    let conn = conn();
    let edit = enqueue(
        &conn,
        &NewWrite {
            kind: WriteKind::UpdateItem,
            item_id: Some("original"),
            to_id: None,
            edge_id: None,
            namespace: None,
            tag: None,
            blob: None,
            base_version: Some(1),
            payload: "{}",
            depends_on: &[],
        },
    )
    .unwrap();
    restored::keep_recovery(&conn, &edit.id, "original", None).unwrap();
    let copy: String = conn
        .query_row("SELECT copy_id FROM recoveries", [], |row| row.get(0))
        .unwrap();
    let waits = || {
        let found = conn
            .prepare(&restored::sent_write_waiting(Subject::Item))
            .unwrap()
            .exists(params![copy, None::<String>])
            .unwrap();
        assert_eq!(
            restored::asked_of_the_log(&conn).unwrap().contains(&copy),
            found
        );
        found
    };
    mark_sent(&conn, &edit.id).unwrap();
    assert!(!waits(), "sent as an edit of the original");
    restored::set_phase(&conn, &edit.id, restored::Phase::Copy).unwrap();
    assert!(waits());
    mark_unsent(&conn, &edit.id).unwrap();
    assert!(!waits(), "not sent");
}

#[test]
fn named_writes_are_found_through_the_index_on_their_id() {
    let conn = conn();
    let plan = conn
        .prepare(&format!(
            "EXPLAIN QUERY PLAN SELECT {QUEUE_COLUMNS} FROM queue
                  WHERE id IN (SELECT value FROM json_each(?1)) ORDER BY seq ASC"
        ))
        .unwrap()
        .query_map(["[\"x\"]"], |row| row.get::<_, String>(3))
        .unwrap()
        .map(|detail| detail.unwrap())
        .collect::<Vec<_>>()
        .join("; ");
    assert!(
        plan.contains("SEARCH queue USING INDEX sqlite_autoindex_queue"),
        "{plan}"
    );
}

fn in_flight_write(conn: &Connection) -> String {
    enqueue(
        conn,
        &NewWrite {
            kind: WriteKind::UploadBlob,
            item_id: None,
            to_id: None,
            edge_id: None,
            namespace: None,
            tag: None,
            blob: Some("a-blob"),
            base_version: None,
            payload: "{}",
            depends_on: &[],
        },
    )
    .unwrap()
    .id
}

fn in_flight_anchor(conn: &Connection, id: &str) -> (Option<i64>, Option<i64>) {
    conn.query_row(
        "SELECT unanswered_sent_at, claim_anchor FROM queue WHERE id = ?1",
        [id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .unwrap()
}

/// Moves every send the write has noted back in time, as if made `behind_ms` earlier.
fn move_sends_back(conn: &Connection, id: &str, behind_ms: i64) {
    conn.execute(
        "UPDATE queue SET unanswered_sent_at = unanswered_sent_at - ?2,
                          claim_anchor = claim_anchor - ?2
          WHERE id = ?1",
        params![id, behind_ms],
    )
    .unwrap();
}

/// A send the server answers in flight: noted as sent, then as answered.
fn sent_and_held(conn: &Connection, id: &str) -> bool {
    mark_sent(conn, id).unwrap();
    note_in_flight(conn, id).unwrap()
}

#[test]
fn an_in_flight_answer_counts_only_once_a_claim_and_a_keyed_write_deadline_have_passed_the_send() {
    let conn = conn();
    let id = in_flight_write(&conn);
    assert!(!sent_and_held(&conn, &id));

    move_sends_back(&conn, &id, claim_lapse_millis() - 5_000);
    assert!(
        !note_in_flight(&conn, &id).unwrap(),
        "an answer inside the claim and the longest a send stays on the wire counted"
    );
    move_sends_back(&conn, &id, 10_000);
    assert!(
        note_in_flight(&conn, &id).unwrap(),
        "an answer after the claim lapsed was not counted, so a key held in flight loops for good"
    );
    assert!(
        sent_and_held(&conn, &id),
        "a further send answered in flight moved the anchor, so the count never stands"
    );
}

#[test]
fn the_keyed_write_deadline_is_part_of_the_wait_as_the_claim_comes_once_the_body_is_read() {
    let conn = conn();
    let id = in_flight_write(&conn);
    sent_and_held(&conn, &id);
    move_sends_back(&conn, &id, marfa_rules::idempotency::CLAIM_MILLIS + 1_000);
    assert!(
        !note_in_flight(&conn, &id).unwrap(),
        "an answer a claim after the send counted though the server may have claimed it as late as a keyed write's deadline"
    );
}

#[test]
fn a_send_whose_answer_was_lost_anchors_the_claim_not_the_answer_before_it() {
    let conn = conn();
    let id = in_flight_write(&conn);
    sent_and_held(&conn, &id);
    move_sends_back(&conn, &id, claim_lapse_millis() + 5_000);
    assert!(
        note_in_flight(&conn, &id).unwrap(),
        "the count did not stand once the claim had lapsed"
    );

    // The send that took the lapsed claim over, whose answer never came; then
    // another, answered in flight by the claim the first one took.
    mark_sent(&conn, &id).unwrap();
    assert!(
        !sent_and_held(&conn, &id),
        "an in-flight answer counted behind a claim a send whose answer was lost may hold"
    );
    let (unanswered, anchor) = in_flight_anchor(&conn, &id);
    assert_eq!(unanswered, None, "an answer left its send unanswered");
    assert!(
        anchor.unwrap() > now_millis() - 5_000,
        "the anchor stayed at the send before the lost one"
    );
}

#[test]
fn a_send_answered_in_flight_keeps_the_anchor_it_found() {
    let conn = conn();
    let id = in_flight_write(&conn);
    sent_and_held(&conn, &id);
    move_sends_back(&conn, &id, claim_lapse_millis() + 5_000);
    let (_, found) = in_flight_anchor(&conn, &id);
    assert!(sent_and_held(&conn, &id));
    assert_eq!(
        in_flight_anchor(&conn, &id),
        (None, found),
        "a send answered in flight took the anchor, so a key held in flight never counts"
    );
}

#[test]
fn an_anchor_ahead_of_the_clock_is_never_moved_back_to_it() {
    let conn = conn();
    let id = in_flight_write(&conn);
    sent_and_held(&conn, &id);
    move_sends_back(&conn, &id, -(claim_lapse_millis() + 60_000));
    let (_, ahead) = in_flight_anchor(&conn, &id);
    assert!(
        !note_in_flight(&conn, &id).unwrap(),
        "an anchor ahead of the clock counted"
    );
    assert_eq!(
        in_flight_anchor(&conn, &id).1,
        ahead,
        "the anchor was moved from where the send was noted"
    );
    // The clock the anchor was ahead of passes it and its lapse.
    move_sends_back(&conn, &id, 2 * (claim_lapse_millis() + 60_000));
    assert!(
        note_in_flight(&conn, &id).unwrap(),
        "an anchor kept ahead of the clock never counted once the clock passed it"
    );
}

#[test]
fn a_send_leaves_the_time_it_went_out_until_the_answer_is_recorded() {
    let conn = conn();
    let id = in_flight_write(&conn);
    mark_sent(&conn, &id).unwrap();
    let (unanswered, anchor) = in_flight_anchor(&conn, &id);
    assert!(
        unanswered.is_some(),
        "the send was not noted before its answer"
    );
    assert_eq!(anchor, None);
}

#[test]
fn a_member_of_a_batch_takes_the_lead_sends_not_its_own() {
    let conn = conn();
    let lead = in_flight_write(&conn);
    let member = in_flight_write(&conn);
    sent_and_held(&conn, &member);
    move_sends_back(&conn, &member, 10 * claim_lapse_millis());
    mark_sent(&conn, &lead).unwrap();
    mark_sent_under(&conn, &member, &lead).unwrap();
    assert_eq!(
        in_flight_anchor(&conn, &member),
        in_flight_anchor(&conn, &lead),
        "a member kept the anchor of a key it no longer sends under"
    );
    assert!(
        !note_in_flight(&conn, &member).unwrap(),
        "a member's old anchor counted an in-flight answer to the batch"
    );
}

#[test]
fn an_in_flight_anchor_ends_with_a_verdict_and_with_a_release() {
    let conn = conn();
    let held = |conn: &Connection, id: &str| in_flight_anchor(conn, id) != (None, None);

    let answered = in_flight_write(&conn);
    sent_and_held(&conn, &answered);
    assert!(held(&conn, &answered), "the anchor was never begun");
    record_verdict(
        &conn,
        &answered,
        &Answered {
            verdict: Verdict::Blocked,
            reason: Some(BlockedReason::KeySpent.as_str()),
            answer: None,
            conflicted_copy_id: None,
        },
    )
    .unwrap();
    assert!(
        !held(&conn, &answered),
        "a verdict left the anchor standing"
    );

    let spent = in_flight_write(&conn);
    sent_and_held(&conn, &spent);
    mark_sent(&conn, &spent).unwrap();
    crate::row_writes::spend_key(&conn, &spent).unwrap();
    assert!(
        !held(&conn, &spent),
        "a fresh key kept the sends of the one it replaced"
    );
}

#[test]
fn an_in_flight_anchor_ends_with_any_answer_that_is_not_in_flight() {
    let met = LastFailure::of(Some(503), b"unavailable");
    type End = fn(&Connection, &str, &LastFailure);
    let ends: [(&str, End); 3] = [
        ("an environmental failure", |conn, id, met| {
            count_environmental(conn, id, met).unwrap();
        }),
        ("an answer that counts nothing", |conn, id, met| {
            note_last_failure(conn, id, met).unwrap();
        }),
        ("a counted refusal", |conn, id, _| {
            count_refusal(conn, id).unwrap();
        }),
    ];
    for (name, end) in ends {
        let conn = conn();
        let id = in_flight_write(&conn);
        sent_and_held(&conn, &id);
        move_sends_back(&conn, &id, claim_lapse_millis() + 5_000);
        mark_sent(&conn, &id).unwrap();
        end(&conn, &id, &met);
        assert_eq!(
            in_flight_anchor(&conn, &id),
            (None, None),
            "{name} left the anchor of a claim it may have replaced"
        );
        assert!(
            !sent_and_held(&conn, &id),
            "{name} left the next in-flight answer counting at once, behind a claim that may stand"
        );
    }
}

#[test]
fn an_in_flight_answer_between_environmental_failures_does_not_end_their_streak() {
    let conn = conn();
    let id = in_flight_write(&conn);
    let met = LastFailure::of(Some(503), b"unavailable");
    for turn in 1..=4 {
        assert!(!sent_and_held(&conn, &id));
        let streak = count_environmental(&conn, &id, &met).unwrap();
        assert_eq!(
            streak.count, turn,
            "an in-flight answer between failures began the streak again, so a write that times out and is held in flight in turn is never set aside"
        );
    }
}

#[test]
fn a_write_sent_back_unsent_begins_its_in_flight_anchor_again() {
    let conn = conn();
    let id = in_flight_write(&conn);
    sent_and_held(&conn, &id);
    mark_sent(&conn, &id).unwrap();
    mark_unsent(&conn, &id).unwrap();
    assert_eq!(
        in_flight_anchor(&conn, &id),
        (None, None),
        "a write sent back unsent kept the sends of a key the answer proved took nothing"
    );
}

#[test]
fn a_natural_key_held_by_a_removal_is_found_through_the_holds_not_a_scan_of_the_items() {
    let conn = conn();
    let removals = std::sync::Arc::new(Removals::default());
    removals.serve(&conn).unwrap();
    let mut plan = conn
        .prepare(&format!("EXPLAIN QUERY PLAN {}", held_under_key()))
        .unwrap();
    let details: Vec<String> = plan
        .query_map(params!["key", "source"], |row| row.get(3))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(
        details
            .iter()
            .all(|detail| !detail.starts_with("SCAN items")),
        "{details:?}"
    );
    assert!(
        details
            .iter()
            .any(|detail| detail.starts_with("SEARCH items USING INDEX sqlite_autoindex_items")),
        "{details:?}"
    );
}
