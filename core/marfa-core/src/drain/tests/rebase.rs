use super::*;

fn based_on(conn: &rusqlite::Connection, id: &str) -> (Option<i64>, Option<i64>) {
    let row = store::queued_write(conn, id).unwrap().unwrap();
    let body: serde_json::Value =
        serde_json::from_str(&store::payload_of(conn, id).unwrap()).unwrap();
    (row.base_version, body["version"].as_i64())
}

const SUBJECTS: [(WriteKind, WriteKind, &str, Option<&str>); 2] = [
    (WriteKind::CreateItem, WriteKind::UpdateItem, "mine", None),
    (
        WriteKind::CreateEdge,
        WriteKind::UpdateEdge,
        "link",
        Some("link"),
    ),
];

#[test]
fn only_an_answer_about_the_row_itself_rebases_an_edit_of_it() {
    let conn = store::testing::conn();
    for (created, edited, subject, edge) in SUBJECTS {
        let create = store::enqueue(&conn, &write(created, "mine", edge, None, &[])).unwrap();
        let depends_on = [create.id.clone()];
        let edit =
            store::enqueue(&conn, &write(edited, "mine", edge, Some(0), &depends_on)).unwrap();
        let issued =
            store::enqueue(&conn, &write(edited, "mine", edge, Some(3), &depends_on)).unwrap();

        move_edits_behind(&conn, &create, Verdict::Accepted, false, "theirs", &at(5)).unwrap();
        assert_eq!(
            based_on(&conn, &edit.id),
            (Some(0), None),
            "an answer about another row rebased an edit of this one"
        );
        move_edits_behind(&conn, &create, Verdict::Accepted, false, subject, &at(5)).unwrap();
        assert_eq!(based_on(&conn, &edit.id), (Some(5), Some(5)));
        assert_eq!(based_on(&conn, &issued.id), (Some(3), None));
    }
}

fn at(version: i64) -> AnsweredAt<'static> {
    AnsweredAt {
        version,
        item: None,
        made: None,
        print: None,
        landed: None,
    }
}

#[test]
fn an_item_edit_moves_only_onto_a_later_answer_that_holds_what_it_read() {
    let conn = store::testing::conn();
    let queue = |base| {
        store::enqueue(
            &conn,
            &write(WriteKind::UpdateItem, "mine", None, Some(base), &[]),
        )
        .unwrap()
    };
    let first = queue(3);
    let read = queue(3);
    let unread = queue(3);
    let later = queue(6);
    for edit in [&read, &later] {
        store::record_read(&conn, &edit.id, &json!({ "properties": {} })).unwrap();
    }
    let answered = store::testing::note("mine", "title", "body", "2026-01-01T00:00:00Z");
    let answer = AnsweredAt {
        version: 5,
        item: Some(&answered),
        made: None,
        print: None,
        landed: None,
    };
    move_edits_behind(&conn, &first, Verdict::Accepted, false, "mine", &answer).unwrap();
    assert_eq!(based_on(&conn, &read.id), (Some(5), Some(5)));
    assert_eq!(
        based_on(&conn, &unread.id),
        (Some(3), None),
        "an edit whose reading was never recorded was moved onto an answer"
    );
    assert_eq!(
        based_on(&conn, &later.id),
        (Some(6), None),
        "an edit made on a later version was moved back onto an older answer"
    );
}

#[test]
fn an_edit_holds_where_the_answer_keeps_every_property_it_changed_as_read() {
    let answered = |properties: serde_json::Value| {
        let mut item = store::testing::note("mine", "title", "body", "2026-01-01T00:00:00Z");
        item.properties = properties.as_object().unwrap().clone();
        item.version = 5;
        item
    };
    for (read, sent, row, expected) in [
        (
            json!({ "body": "first", "title": "held" }),
            json!({ "body": "second", "title": "held" }),
            json!({ "body": "first", "title": "elsewhere" }),
            true,
        ),
        (
            json!({ "body": "first", "title": "held" }),
            json!({ "body": "second", "title": "mine" }),
            json!({ "body": "first", "title": "elsewhere" }),
            false,
        ),
        (
            json!({ "body": "first", "title": "held" }),
            json!({ "body": "second", "title": "mine" }),
            json!({ "body": "first", "title": "held" }),
            true,
        ),
        (
            json!({ "notes": "kept" }),
            json!({ "notes": "mine" }),
            json!({ "body": "first" }),
            false,
        ),
        (
            json!({ "notes": null }),
            json!({ "notes": "mine" }),
            json!({ "body": "first" }),
            true,
        ),
    ] {
        let conn = store::testing::conn();
        let body = json!({ "version": 3, "properties": sent }).to_string();
        let edit = store::enqueue(
            &conn,
            &store::NewWrite {
                payload: &body,
                ..write(WriteKind::UpdateItem, "mine", None, Some(3), &[])
            },
        )
        .unwrap();
        store::record_read(&conn, &edit.id, &json!({ "properties": read })).unwrap();
        let item = answered(row.clone());
        let at = AnsweredAt {
            version: 5,
            item: Some(&item),
            made: None,
            print: None,
            landed: None,
        };
        assert_eq!(
            holds(&conn, &edit.id, &at).unwrap(),
            expected,
            "an edit that read {read} and carries {sent}, against an answer holding {row}"
        );
    }
}

#[test]
fn a_first_answer_not_retained_settles_by_the_status_it_carried() {
    let not_retained = |details: serde_json::Value| {
        Ok(Answer {
            status: 422,
            code: "idempotency_result_not_retained".into(),
            body: json!({
                "error": {
                    "code": "idempotency_result_not_retained",
                    "message": "too large to keep",
                    "details": details,
                }
            })
            .to_string(),
            retry_after_seconds: None,
            replayed: false,
            contract_named: true,
            request_id: None,
        })
    };
    let succeeded = not_retained(json!({ "original_status": 201 }));
    assert_eq!(classify(&succeeded), Classified::Delivered);
    for details in [
        json!({ "original_status": 404 }),
        json!({ "original_status": "200" }),
        json!({}),
    ] {
        assert_eq!(
            classify(&not_retained(details.clone())),
            Classified::Contract,
            "{details}"
        );
    }

    let conn = store::testing::conn();
    for (payload, expected) in [
        (
            json!({ "id": "mine", "type": "core.note" }),
            Classified::Delivered,
        ),
        (
            json!({ "type": "core.note", "source": "app", "source_id": "k" }),
            Classified::Contract,
        ),
    ] {
        let body = payload.to_string();
        let create = store::enqueue(
            &conn,
            &store::NewWrite {
                payload: &body,
                ..write(WriteKind::CreateItem, "mine", None, None, &[])
            },
        )
        .unwrap();
        assert_eq!(
            refine(&create, &body, &succeeded, classify(&succeeded), false),
            expected,
            "{payload}"
        );
    }
}

#[test]
fn failed_verdicts_restore_unsent_followers_base_without_reading_or_rewriting_sent_work() {
    for kind in [WriteKind::UpdateItem, WriteKind::UpdateEdge] {
        for code in [
            "ancestor_unavailable",
            "version_conflict",
            "idempotency_key_reused",
            "unauthorized",
            "dead",
        ] {
            let dir = tempfile::tempdir().unwrap();
            // No server and no reach: this is a correction of what a
            // queued edit read, not adoption of a server baseline.
            let core = Core::open(dir.path().join("copy.sqlite"), None).unwrap();
            let (ahead, follows, apart, sent, sent_before, key) = {
                let conn = core.conn().unwrap();
                let queue = |base, properties: serde_json::Value| {
                    let body = json!({"version": base, "properties": properties}).to_string();
                    store::enqueue(
                        &conn,
                        &store::NewWrite {
                            payload: &body,
                            ..write(
                                kind,
                                "mine",
                                (kind == WriteKind::UpdateEdge).then_some("edge"),
                                Some(base),
                                &[],
                            )
                        },
                    )
                    .unwrap()
                };
                let ahead = queue(1, json!({"body": "first"}));
                let follows = queue(2, json!({"body": "second", "title": "held"}));
                let apart = queue(2, json!({"title": "other"}));
                let sent = queue(2, json!({"body": "already sent"}));
                store::record_read(
                    &conn,
                    &follows.id,
                    &json!({"properties": {"body": "first", "title": "held"}}),
                )
                .unwrap();
                store::mark_sent(&conn, &ahead.id).unwrap();
                store::mark_sent(&conn, &sent.id).unwrap();
                if code == "dead" {
                    for _ in 1..store::CEILING {
                        store::count_refusal(&conn, &ahead.id).unwrap();
                    }
                }
                let sent_before = store::queued_write(&conn, &sent.id).unwrap().unwrap();
                let key = follows.idempotency_key.clone();
                (ahead, follows, apart, sent, sent_before, key)
            };
            let answer = if code == "dead" {
                Err(CoreError::Decoding("unreadable receipt".into()))
            } else {
                Ok(Answer {
                    status: match code {
                        "unauthorized" => 401,
                        "idempotency_key_reused" => 422,
                        _ => 409,
                    },
                    code: code.into(),
                    body: "{}".into(),
                    retry_after_seconds: None,
                    replayed: false,
                    contract_named: true,
                    request_id: None,
                })
            };
            settle(
                &core,
                &crate::NEVER_STOPPED,
                &ahead,
                &answer,
                classify(&answer),
                Shape::Item,
                &mut ReachChange::default(),
            )
            .unwrap();
            let conn = core.conn().unwrap();
            let expected = if code == "unauthorized" { 2 } else { 1 };
            assert_eq!(
                based_on(&conn, &follows.id),
                (Some(expected), Some(expected)),
                "{kind:?} {code}"
            );
            assert_eq!(based_on(&conn, &apart.id), (Some(2), Some(2)));
            assert_eq!(
                store::queued_write(&conn, &sent.id).unwrap().unwrap(),
                sent_before
            );
            let current = store::queued_write(&conn, &follows.id).unwrap().unwrap();
            assert_eq!(current.idempotency_key, key);
            let properties = if code == "unauthorized" {
                json!({"body": "second", "title": "held"})
            } else {
                json!({"body": "second"})
            };
            assert_eq!(current.body["properties"], properties);
            assert_eq!(
                store::payload_of(&conn, &ahead.id).unwrap(),
                ahead.body.to_string()
            );
            assert!(store::owed_read_backs(&conn).unwrap().is_empty());
        }
    }
}

#[test]
fn an_edit_made_against_one_that_did_not_land_goes_back_onto_its_base() {
    let conn = store::testing::conn();
    let queue = |base: i64, properties: serde_json::Value| {
        let body = json!({ "version": base, "properties": properties }).to_string();
        store::enqueue(
            &conn,
            &store::NewWrite {
                payload: &body,
                ..write(WriteKind::UpdateItem, "mine", None, Some(base), &[])
            },
        )
        .unwrap()
    };
    let ahead = queue(3, json!({ "body": "first" }));
    let shares = queue(4, json!({ "body": "second", "title": "held" }));
    let apart = queue(4, json!({ "title": "mine" }));
    let alongside = queue(3, json!({ "body": "third" }));
    store::record_read(
        &conn,
        &shares.id,
        &json!({ "properties": { "body": "first", "title": "held" } }),
    )
    .unwrap();
    move_edits_back(&conn, &ahead).unwrap();
    let moved: serde_json::Value =
        serde_json::from_str(&store::payload_of(&conn, &shares.id).unwrap()).unwrap();
    assert_eq!(
        moved,
        json!({ "version": 3, "properties": { "body": "second" } }),
        "the edit made against the first's body did not go back onto its base"
    );
    assert_eq!(
        store::queued_write(&conn, &apart.id)
            .unwrap()
            .unwrap()
            .base_version,
        Some(4),
        "an edit sharing nothing with the first went back onto its base"
    );
    assert_eq!(
        store::queued_write(&conn, &alongside.id)
            .unwrap()
            .unwrap()
            .base_version,
        Some(3)
    );
}

#[test]
fn a_move_drops_what_the_edit_carries_unchanged() {
    let conn = store::testing::conn();
    let body =
        json!({ "version": 3, "properties": { "title": "held", "body": "second" } }).to_string();
    let edit = store::enqueue(
        &conn,
        &store::NewWrite {
            payload: &body,
            ..write(WriteKind::UpdateItem, "mine", None, Some(3), &[])
        },
    )
    .unwrap();
    store::record_read(
        &conn,
        &edit.id,
        &json!({ "properties": { "title": "held", "body": "first" } }),
    )
    .unwrap();
    store::move_edit(&conn, &edit.id, 5, None).unwrap();
    let moved: serde_json::Value =
        serde_json::from_str(&store::payload_of(&conn, &edit.id).unwrap()).unwrap();
    assert_eq!(
        moved,
        json!({ "version": 5, "properties": { "body": "second" } })
    );
}

#[test]
fn a_whole_edit_moves_as_the_answer_with_its_changes_laid_over() {
    let conn = store::testing::conn();
    let body = json!({
        "version": 3,
        "properties_mode": "replace",
        "properties": { "title": "held", "body": "second" },
    })
    .to_string();
    let edit = store::enqueue(
        &conn,
        &store::NewWrite {
            payload: &body,
            ..write(WriteKind::UpdateItem, "mine", None, Some(3), &[])
        },
    )
    .unwrap();
    store::record_read(
        &conn,
        &edit.id,
        &json!({ "properties": { "title": "held", "body": "first", "notes": "gone" } }),
    )
    .unwrap();
    let answer = json!({ "title": "theirs", "body": "first", "notes": "gone", "added": 1 });
    store::move_edit(&conn, &edit.id, 5, answer.as_object()).unwrap();
    let moved: serde_json::Value =
        serde_json::from_str(&store::payload_of(&conn, &edit.id).unwrap()).unwrap();
    assert_eq!(
        moved["properties"],
        json!({ "title": "theirs", "body": "second", "added": 1 })
    );
    assert_eq!(moved["properties_mode"], "replace");
    assert_eq!(moved["version"], 5);
}

#[test]
fn only_the_waiting_unsent_edits_queued_after_it_are_behind_it() {
    let conn = store::testing::conn();
    let queue = |item: &str| {
        store::enqueue(
            &conn,
            &write(WriteKind::UpdateItem, item, None, Some(3), &[]),
        )
        .unwrap()
    };
    let _earlier = queue("mine");
    let first = queue("mine");
    let sent = queue("mine");
    store::mark_sent(&conn, &sent.id).unwrap();
    let refused = queue("mine");
    let blocked = queue("mine");
    for (id, verdict) in [
        (&refused.id, Verdict::Refused),
        (&blocked.id, Verdict::Blocked),
    ] {
        store::record_verdict(
            &conn,
            id,
            &store::Answered {
                verdict,
                reason: (verdict == Verdict::Blocked).then_some(crate::model::AWAITING_DEPENDENCY),
                answer: None,
                conflicted_copy_id: None,
            },
        )
        .unwrap();
    }
    let waiting = queue("mine");
    let _other = queue("theirs");

    let behind = store::edits_behind(&conn, &first, "mine").unwrap();
    assert_eq!(
        behind,
        vec![(blocked.id.clone(), Some(3)), (waiting.id.clone(), Some(3))],
        "the edits behind named one queued before the answered one, one already sent, one refused by the drain, or one of another row"
    );
}

/// An exact edit and, as its witness, the same edit not queued exact, each
/// read as holding what the answer holds.
fn exact_and_not(
    conn: &rusqlite::Connection,
    base: i64,
    depends_on: &[String],
) -> (QueuedWrite, QueuedWrite) {
    let body = json!({ "version": base, "properties": { "body": "mine" } }).to_string();
    let queue = || {
        let edit = store::enqueue(
            conn,
            &store::NewWrite {
                payload: &body,
                ..write(WriteKind::UpdateItem, "mine", None, Some(base), depends_on)
            },
        )
        .unwrap();
        store::record_read(conn, &edit.id, &json!({ "properties": { "body": "mine" } })).unwrap();
        edit
    };
    let exact = queue();
    store::refuse_when_moved(conn, &exact.id).unwrap();
    (exact, queue())
}

#[test]
fn an_exact_edit_moves_only_onto_the_version_its_own_edit_ahead_made_from_its_base() {
    let answered = |version| {
        let mut item = store::testing::note("mine", "title", "body", "2026-01-01T00:00:00Z");
        item.version = version;
        item
    };
    for (verdict, acknowledged, version, moved) in [
        (Verdict::Accepted, false, 4, true),
        (Verdict::Merged, false, 4, true),
        (Verdict::Merged, false, 5, false),
        (Verdict::Accepted, true, 3, false),
    ] {
        let conn = store::testing::conn();
        let ahead = store::enqueue(
            &conn,
            &write(WriteKind::UpdateItem, "mine", None, Some(3), &[]),
        )
        .unwrap();
        let (exact, witness) = exact_and_not(&conn, 3, &[]);
        let item = answered(version);
        let at = AnsweredAt {
            version,
            item: Some(&item),
            made: None,
            print: None,
            landed: None,
        };
        move_edits_behind(&conn, &ahead, verdict, acknowledged, "mine", &at).unwrap();
        let case = format!("{verdict:?} at {version}, acknowledged {acknowledged}");
        let expected = if moved {
            (Some(4), Some(4))
        } else {
            (Some(3), Some(3))
        };
        assert_eq!(based_on(&conn, &exact.id), expected, "{case}");
        if version > 3 {
            assert_eq!(
                based_on(&conn, &witness.id),
                (Some(version), Some(version)),
                "{case}"
            );
        }
    }
}

#[test]
fn an_exact_edit_behind_its_own_create_moves_onto_the_version_the_create_made() {
    let conn = store::testing::conn();
    let create = store::enqueue(
        &conn,
        &write(WriteKind::CreateItem, "mine", None, None, &[]),
    )
    .unwrap();
    let (exact, witness) = exact_and_not(&conn, 0, std::slice::from_ref(&create.id));
    let mut item = store::testing::note("mine", "title", "body", "2026-01-01T00:00:00Z");
    item.version = 5;
    let at = AnsweredAt {
        version: 5,
        item: Some(&item),
        made: Some(1),
        print: None,
        landed: None,
    };
    move_edits_behind(&conn, &create, Verdict::Accepted, false, "mine", &at).unwrap();
    assert_eq!(based_on(&conn, &exact.id), (Some(1), Some(1)));
    assert_eq!(based_on(&conn, &witness.id), (Some(5), Some(5)));
}

#[test]
fn an_exact_edit_goes_back_onto_the_base_of_one_that_did_not_land_as_any_edit_does() {
    let conn = store::testing::conn();
    let body = json!({ "version": 3, "properties": { "body": "first" } }).to_string();
    let ahead = store::enqueue(
        &conn,
        &store::NewWrite {
            payload: &body,
            ..write(WriteKind::UpdateItem, "mine", None, Some(3), &[])
        },
    )
    .unwrap();
    let (exact, other) = exact_and_not(&conn, 4, &[]);
    move_edits_back(&conn, &ahead).unwrap();
    for edit in [exact, other] {
        assert_eq!(based_on(&conn, &edit.id), (Some(3), Some(3)));
    }
}

fn conflicted(copy: &str, strategy: &str) -> crate::wire::WireWriteAnswer {
    let mut item = store::testing::note("mine", "held", "theirs", "2026-01-01T00:00:00Z");
    item.version = 4;
    crate::wire::WireWriteAnswer {
        item,
        conflict_resolution: Some(crate::wire::WireConflictResolution {
            fields: vec!["body".into()],
            strategy: json!({ "body": strategy }).as_object().cloned().unwrap(),
            conflicted_copy_id: Some(copy.into()),
        }),
        acknowledged: false,
    }
}

/// The first edit, which conflicts, and behind it what can follow it to the
/// copy and what cannot, by its id and whether it should.
fn edits_behind_a_conflict(conn: &rusqlite::Connection) -> (QueuedWrite, Vec<(String, bool)>) {
    let queue = |payload: serde_json::Value, read: Option<serde_json::Value>| {
        let body = payload.to_string();
        let edit = store::enqueue(
            conn,
            &store::NewWrite {
                payload: &body,
                ..write(WriteKind::UpdateItem, "mine", None, Some(3), &[])
            },
        )
        .unwrap();
        if let Some(read) = read {
            store::record_read(conn, &edit.id, &json!({ "properties": read })).unwrap();
        }
        edit
    };
    let first = queue(
        json!({ "version": 3, "properties": { "body": "first" } }),
        None,
    );
    let second = queue(
        json!({ "version": 3, "properties": { "title": "held", "body": "second" } }),
        Some(json!({ "title": "held", "body": "first" })),
    );
    let third = queue(
        json!({ "version": 3, "properties": { "body": "third" } }),
        Some(json!({ "body": "second" })),
    );
    let exact = queue(
        json!({ "version": 3, "properties": { "body": "exact" } }),
        Some(json!({ "body": "third" })),
    );
    store::refuse_when_moved(conn, &exact.id).unwrap();
    let unread = queue(
        json!({ "version": 3, "properties": { "body": "unread" } }),
        None,
    );
    let titled = queue(
        json!({ "version": 3, "properties": { "title": "mine", "body": "titled" } }),
        Some(json!({ "title": "held", "body": "third" })),
    );
    let whole = queue(
        json!({
            "version": 3,
            "properties_mode": "replace",
            "properties": { "title": "held", "body": "whole" },
        }),
        Some(json!({ "title": "held", "body": "third" })),
    );
    let tiered = queue(
        json!({ "version": 3, "tier": "feed", "properties": { "body": "tiered" } }),
        Some(json!({ "body": "third" })),
    );
    let read_theirs = queue(
        json!({ "version": 3, "properties": { "body": "after" } }),
        Some(json!({ "body": "theirs" })),
    );
    (
        first,
        vec![
            (second.id, true),
            (third.id, true),
            (exact.id, false),
            (unread.id, false),
            (titled.id, false),
            (whole.id, false),
            (tiered.id, false),
            (read_theirs.id, false),
        ],
    )
}

fn sent_to(conn: &rusqlite::Connection, id: &str) -> Option<String> {
    store::queued_write(conn, id).unwrap().unwrap().item_id
}

#[test]
fn an_edit_made_over_a_conflicted_ones_kept_values_follows_it_to_the_copy() {
    let conn = store::testing::conn();
    let (first, behind) = edits_behind_a_conflict(&conn);
    move_edits_to_copy(&conn, &first, &conflicted("copy", "keep_both_copies")).unwrap();
    for (id, follows) in &behind {
        let to = sent_to(&conn, id);
        if *follows {
            assert_eq!(to.as_deref(), Some("copy"), "{id} did not follow the copy");
            assert_eq!(based_on(&conn, id), (Some(1), Some(1)));
        } else {
            assert_eq!(to.as_deref(), Some("mine"), "{id} went to the copy");
            assert_eq!(based_on(&conn, id).0, Some(3));
        }
    }
    let moved: serde_json::Value =
        serde_json::from_str(&store::payload_of(&conn, &behind[0].0).unwrap()).unwrap();
    assert_eq!(
        moved,
        json!({ "version": 1, "properties": { "body": "second" } }),
        "the moved edit kept a property it carried as read"
    );
}

#[test]
fn no_edit_follows_a_copy_where_the_server_kept_nothing_of_it() {
    // The witness: the same queue follows a copy the server kept the body on.
    let witness = store::testing::conn();
    let (first, behind) = edits_behind_a_conflict(&witness);
    move_edits_to_copy(&witness, &first, &conflicted("copy", "keep_both_copies")).unwrap();
    assert_eq!(sent_to(&witness, &behind[0].0).as_deref(), Some("copy"));

    let conn = store::testing::conn();
    let (first, behind) = edits_behind_a_conflict(&conn);
    move_edits_to_copy(&conn, &first, &conflicted("copy", "last_writer_wins")).unwrap();
    for (id, _) in &behind {
        assert_eq!(sent_to(&conn, id).as_deref(), Some("mine"));
    }
}

#[test]
fn a_folders_whole_save_follows_the_copy_as_what_it_changes() {
    let conn = store::testing::conn();
    store::meta_set(&conn, crate::folder::settings_file::META_FOLDER, "folder").unwrap();
    let (first, behind) = edits_behind_a_conflict(&conn);
    move_edits_to_copy(&conn, &first, &conflicted("copy", "keep_both_copies")).unwrap();
    let to: Vec<_> = behind.iter().map(|(id, _)| sent_to(&conn, id)).collect();
    let to: Vec<_> = to.iter().map(|to| to.as_deref() == Some("copy")).collect();
    // The witness: outside a folder, the whole save stays with the item, as the exact, unread, titled and tiered ones do here.
    assert_eq!(to, [true, true, false, false, false, true, false, false]);
    let moved = store::payload_of(&conn, &behind[5].0).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&moved).unwrap(),
        json!({ "version": 1, "properties": { "body": "whole" } })
    );
}

/// Lands the first of `edits`, each a body and its read, as the conflict `answer` gives, and answers where each of the others then goes and with what.
fn left_after(
    conn: &rusqlite::Connection,
    answer: &crate::wire::WireWriteAnswer,
    edits: &[(serde_json::Value, serde_json::Value)],
) -> Vec<(String, serde_json::Value)> {
    let queue = |(body, read): &(serde_json::Value, serde_json::Value)| {
        let edit = store::enqueue(
            conn,
            &store::NewWrite {
                payload: &body.to_string(),
                ..write(WriteKind::UpdateItem, "mine", None, Some(3), &[])
            },
        )
        .unwrap();
        store::record_read(conn, &edit.id, &json!({ "properties": read })).unwrap();
        edit
    };
    let queued: Vec<_> = edits.iter().map(queue).collect();
    move_edits_to_copy(conn, &queued[0], answer).unwrap();
    drop_placed(conn, &queued[0], answer).unwrap();
    let left = |edit: &QueuedWrite| {
        let edit = store::queued_write(conn, &edit.id).unwrap().unwrap();
        (edit.item_id.unwrap(), edit.body)
    };
    queued[1..].iter().map(left).collect()
}

fn sets(properties: serde_json::Value) -> serde_json::Value {
    json!({ "version": 3, "properties": properties })
}

#[test]
fn an_edit_a_conflict_keeps_apart_drops_what_the_answer_delivered() {
    let first = (sets(json!({ "body": "first" })), json!({ "body": "held" }));
    let removal = json!({ "version": 3, "properties": {}, "clear_properties": ["body"] });
    let removal = (removal, json!({ "body": "held" }));
    let named = sets(json!({ "body": "first", "title": "t" }));
    let mut whole = named.clone();
    whole["properties_mode"] = "replace".into();
    let title = sets(json!({ "title": "t" }));
    for (carries, first, body, read, left) in [
        ("the change again", &first, &named, "held", &title),
        ("a whole save", &first, &whole, "held", &title),
        ("the value as read", &first, &named, "first", &title),
        ("over another writer's", &first, &named, "theirs", &named),
        (
            "a removal alone",
            &removal,
            &removal.0,
            "held",
            &sets(json!({})),
        ),
    ] {
        let edits = [
            first.clone(),
            (body.clone(), json!({ "body": read, "title": "held" })),
        ];
        let after = |strategy| {
            let conn = store::testing::conn();
            store::meta_set(&conn, crate::folder::settings_file::META_FOLDER, "folder").unwrap();
            left_after(&conn, &conflicted("copy", strategy), &edits).remove(0)
        };
        assert_eq!(
            after("keep_both_copies"),
            ("mine".into(), left.clone()),
            "{carries}"
        );
        // The witness: where the server kept nothing of the first edit, the later one carries it all.
        assert_eq!(
            after("last_writer_wins"),
            ("mine".into(), body.clone()),
            "{carries}"
        );
    }

    // Outside a folder, a whole edit says all that its app wants the item to hold.
    let conn = store::testing::conn();
    let edits = [
        first,
        (whole.clone(), json!({ "body": "held", "title": "held" })),
    ];
    let left = left_after(&conn, &conflicted("copy", "keep_both_copies"), &edits);
    assert_eq!(left[0], ("mine".into(), whole));
}

#[test]
fn an_edit_keeps_a_property_changed_between_it_and_the_answered_edit() {
    let edit = |was: [&str; 2], is: [&str; 2]| {
        let [body, title] = was;
        let read = json!({ "body": body, "title": title });
        (sets(json!({ "body": is[0], "title": is[1] })), read)
    };
    let first = (sets(json!({ "body": "first" })), json!({ "body": "held" }));
    let back = edit(["first", "held"], ["held", "1"]);
    let again = edit(["held", "1"], ["first", "2"]);
    let answer = conflicted("copy", "keep_both_copies");
    let conn = store::testing::conn();
    let left = left_after(
        &conn,
        &answer,
        &[first.clone(), back.clone(), again.clone()],
    );
    assert_eq!(left[0], ("mine".into(), back.0));
    assert_eq!(left[1], ("mine".into(), again.0.clone()));

    // An edit that went on to the copy takes its value there, so a later one need not carry it.
    let more = (
        sets(json!({ "body": "second" })),
        json!({ "body": "first" }),
    );
    let named = edit(["second", "held"], ["second", "1"]);
    let conn = store::testing::conn();
    let left = left_after(&conn, &answer, &[first, more, named, again.clone()]);
    assert_eq!(left[0].0, "copy");
    assert_eq!(left[1], ("mine".into(), sets(json!({ "title": "1" }))));
    assert_eq!(left[2], ("mine".into(), again.0));
}

/// The row writes taken to move `edits` chained edits from `mine` to the copy.
fn row_writes_moving(edits: usize) -> usize {
    use rusqlite::trace::{TraceEvent, TraceEventCodes};
    thread_local!(static WRITES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });
    let mut conn = store::testing::conn();
    for id in ["mine", "copy"] {
        let row = store::testing::note(id, "held", "theirs", "2026-01-01T00:00:00Z");
        store::upsert_item(&conn, &row, None, &Default::default()).unwrap();
    }
    let queue = |body: String, read: Option<String>| {
        let payload = json!({ "version": 3, "properties": { "body": body } }).to_string();
        let edit = store::enqueue(
            &conn,
            &store::NewWrite {
                payload: &payload,
                ..write(WriteKind::UpdateItem, "mine", None, Some(3), &[])
            },
        )
        .unwrap();
        if let Some(read) = read {
            let read = json!({ "properties": { "body": read } });
            store::record_read(&conn, &edit.id, &read).unwrap();
        }
        edit
    };
    let first = queue("0".into(), None);
    let mut last = first.clone();
    for n in 1..=edits {
        last = queue(n.to_string(), Some((n - 1).to_string()));
    }
    WRITES.with(|writes| writes.set(0));
    conn.trace_v2(
        TraceEventCodes::SQLITE_TRACE_STMT,
        Some(|event: TraceEvent<'_>| {
            if let TraceEvent::Stmt(_, sql) = event
                && sql.trim_start().starts_with("INSERT INTO items (")
            {
                WRITES.with(|writes| writes.set(writes.get() + 1));
            }
        }),
    )
    .unwrap();
    move_edits_to_copy(&conn, &first, &conflicted("copy", "keep_both_copies")).unwrap();
    conn.trace_v2(TraceEventCodes::empty(), None::<fn(TraceEvent<'_>)>)
        .unwrap();
    assert_eq!(sent_to(&conn, &last.id).as_deref(), Some("copy"));
    WRITES.with(std::cell::Cell::get)
}

#[test]
fn moving_edits_to_a_copy_rewrites_each_row_once_however_many_move() {
    let few = row_writes_moving(3);
    assert!(few > 0, "the trace saw no row written");
    assert_eq!(
        row_writes_moving(60),
        few,
        "each moved edit rewrote the rows again, so the cost grows with the square of the queue"
    );
}

#[test]
fn an_edit_that_changes_the_link_follows_no_copy_the_server_gave_no_link() {
    let moved = |type_id: &str, link: &str| {
        let conn = store::testing::conn();
        let mut linked = store::testing::wire_type("acme.linked", None, None);
        linked.rest.insert("link_field".into(), json!("ref"));
        store::replace_types(&conn, &[linked]).unwrap();
        let queue = |properties: serde_json::Value, read: Option<serde_json::Value>| {
            let payload = json!({ "version": 3, "properties": properties }).to_string();
            let edit = store::enqueue(
                &conn,
                &store::NewWrite {
                    payload: &payload,
                    ..write(WriteKind::UpdateItem, "mine", None, Some(3), &[])
                },
            )
            .unwrap();
            if let Some(read) = read {
                store::record_read(&conn, &edit.id, &json!({ "properties": read })).unwrap();
            }
            edit
        };
        let first = queue(json!({ "body": "first", "ref": "a" }), None);
        let later = queue(
            json!({ "body": "second", "ref": link }),
            Some(json!({ "body": "first", "ref": "a" })),
        );
        let mut answer = conflicted("copy", "keep_both_copies");
        answer.item.r#type = type_id.into();
        if let Some(resolution) = &mut answer.conflict_resolution {
            resolution
                .strategy
                .insert("ref".into(), json!("keep_both_copies"));
        }
        move_edits_to_copy(&conn, &first, &answer).unwrap();
        sent_to(&conn, &later.id).as_deref() == Some("copy")
    };
    assert!(
        moved("core.note", "b"),
        "the witness: where `ref` is no link, the edit follows the copy"
    );
    assert!(
        !moved("acme.linked", "b"),
        "an edit made over a link the copy does not hold followed it there"
    );
    assert!(
        moved("acme.linked", "a"),
        "an edit that leaves the link as it read it did not follow the copy"
    );
}
