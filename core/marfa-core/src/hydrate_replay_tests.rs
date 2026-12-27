use std::sync::Arc;
use std::time::Duration;

use crate::hydrate_refill_tests::{
    head_under, hydrate, page_under, pinned_row_under, put, receipt, row,
};
use crate::scripted::{self, Answer, Scripted, Then};
use crate::stop_tests::copy;
use crate::{BlockedReason, Core, CoreError, store};

const OTHER: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn anchor_event() -> String {
    scripted::item_payload("item.updated", "kept", "core.note", 1)
}

fn printed(id: &str) -> String {
    format!("{id:0>32}")
}

/// An `item.updated` event at `id`, carrying its event fingerprint.
fn printed_event(id: &str, item: &str, version: i64) -> String {
    let mut payload: serde_json::Value = serde_json::from_str(&scripted::item_payload(
        "item.updated",
        item,
        "core.note",
        version,
    ))
    .unwrap();
    payload["event_fingerprint"] = printed(id).into();
    scripted::event(id, "item.updated", &payload.to_string())
}

fn marker(kind: &str, cursor: &str) -> String {
    scripted::copy_marker_under(kind, cursor, OTHER)
}

/// A `stream_cursor` that says the server compared the fingerprint sent.
fn checked(cursor: &str) -> String {
    marker("stream_cursor", cursor).replace(
        "\"cursor_fingerprint\":null,",
        &format!(
            "\"cursor_fingerprint\":\"{}\",\"resume_checked\":true,",
            printed(cursor)
        ),
    )
}

fn stream(frames: Vec<String>) -> Answer {
    scripted::stream(frames, Then::End)
}

/// A copy that took event 40 and holds an unseen receipt of its own edit to `gone`, expired by a reach change.
fn expired(server: &Scripted) -> Arc<Core> {
    let core = copy(server);
    put(&core, &[row("kept", 1, &[]), row("gone", 1, &[])]);
    receipt(&core, "gone", 1, false, false);
    let conn = core.conn().unwrap();
    store::set_cursor(&conn, "40", None).unwrap();
    let payload: crate::wire::EventPayload = serde_json::from_str(&anchor_event()).unwrap();
    let print = store::restored::event_print("item.updated", &payload);
    store::restored::set_anchor(&conn, "40", &print).unwrap();
    crate::reach::expire(&conn).unwrap();
    drop(conn);
    core
}

/// The reads of a hydration under the new reach, on a server that no longer holds `gone`.
fn under_other_reach(server: &Scripted) {
    server.on(
        "/types",
        vec![scripted::certified_under(
            scripted::types(&[("core.note", None)]),
            OTHER,
        )],
    );
    server.on(
        "/edge-types",
        vec![scripted::certified_under(scripted::edge_types(&[]), OTHER)],
    );
    server.on("/keys/current", vec![permissions()]);
    server.on(
        "/items/gone",
        vec![scripted::certified_under(
            scripted::refusal(404, "not_found"),
            OTHER,
        )],
    );
    server.on(
        "/items",
        vec![page_under(vec![row("kept", 1, &[])], None, OTHER)],
    );
    server.on("/items/bulk-get", vec![pinned_row_under(OTHER)]);
}

fn permissions() -> Answer {
    scripted::certified_under(
        scripted::json(200, r#"{"type_permissions":{"core.note":"read"}}"#),
        OTHER,
    )
}

fn kept(core: &Core) -> Vec<(Option<BlockedReason>, Option<String>)> {
    core.queue()
        .unwrap()
        .into_iter()
        .map(|write| (write.blocked_reason(), write.item_id))
        .collect()
}

fn lost() -> Vec<(Option<BlockedReason>, Option<String>)> {
    vec![(Some(BlockedReason::ServerRestored), Some("gone".into()))]
}

fn gone_seen(core: &Core) -> bool {
    core.conn()
        .unwrap()
        .query_row(
            "SELECT seen FROM answer_receipts WHERE id = 'gone'",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

fn asked_from(server: &Scripted) -> Vec<(Option<String>, Option<String>)> {
    server
        .seen("/events")
        .into_iter()
        .map(|seen| (seen.last_event_id, seen.cursor_fingerprint))
        .collect()
}

fn from(cursor: &str, fingerprint: Option<String>) -> (Option<String>, Option<String>) {
    (Some(cursor.into()), fingerprint.or(Some("none".into())))
}

#[test]
fn a_hydration_under_another_reach_keeps_only_what_the_log_since_the_expiry_does_not_show() {
    let own_event = scripted::item_payload("item.updated", "gone", "core.note", 1);
    for shown in [true, false] {
        let server = Scripted::start();
        let core = expired(&server);
        under_other_reach(&server);
        let mut log = vec![
            marker("stream_cursor", "60"),
            scripted::event("40", "item.updated", &anchor_event()),
        ];
        if shown {
            log.push(scripted::event("50", "item.updated", &own_event));
        }
        log.push(marker("stream_live", "60"));
        server.on(
            "/events",
            vec![
                head_under("60", OTHER),
                stream(log),
                stream(vec![
                    marker("stream_cursor", "60"),
                    marker("stream_live", "60"),
                ]),
            ],
        );
        hydrate(&core).unwrap();

        assert_eq!(
            asked_from(&server).get(1),
            Some(&from("39", None)),
            "the log is read from the event before the anchor the expiry kept"
        );
        if shown {
            assert!(
                server.seen("/items/gone").is_empty(),
                "a write the log showed was compared"
            );
            assert!(kept(&core).is_empty(), "a write the log showed was kept");
        } else {
            assert_eq!(kept(&core), lost());
        }
    }
}

#[test]
fn a_write_the_log_shows_past_the_head_the_hydration_read_stays_unseen() {
    // The witness is the test above: the same write shown at or before the head is let go.
    let server = Scripted::start();
    let core = expired(&server);
    under_other_reach(&server);
    let own_event = scripted::item_payload("item.updated", "gone", "core.note", 1);
    server.on(
        "/events",
        vec![
            head_under("60", OTHER),
            stream(vec![
                marker("stream_cursor", "60"),
                scripted::event("40", "item.updated", &anchor_event()),
                scripted::event("70", "item.updated", &own_event),
                marker("stream_live", "70"),
            ]),
            stream(vec![
                marker("stream_cursor", "60"),
                marker("stream_live", "60"),
            ]),
        ],
    );
    hydrate(&core).unwrap();
    assert_eq!(
        kept(&core),
        lost(),
        "a server restored between the head and the write lost it"
    );
}

#[test]
fn a_restore_behind_what_a_failed_hydration_replayed_is_found_by_the_next() {
    let server = Scripted::start();
    let core = expired(&server);
    under_other_reach(&server);
    server.on(
        "/keys/current",
        vec![scripted::refusal(400, "invalid_request"), permissions()],
    );
    let own_event = scripted::item_payload("item.updated", "gone", "core.note", 1);
    server.on(
        "/events",
        vec![
            head_under("60", OTHER),
            stream(vec![
                marker("stream_cursor", "60"),
                scripted::event("40", "item.updated", &anchor_event()),
                scripted::event("50", "item.updated", &own_event),
                marker("stream_live", "60"),
            ]),
        ],
    );
    hydrate(&core).unwrap_err();
    assert!(gone_seen(&core), "the replay showed the write");

    // Put back to a point between the kept position and the replayed write.
    server.on(
        "/events",
        vec![
            head_under("40", OTHER),
            stream(vec![
                marker("stream_cursor", "40"),
                scripted::event("40", "item.updated", &anchor_event()),
                marker("stream_live", "40"),
            ]),
        ],
    );
    hydrate(&core).unwrap();
    assert_eq!(kept(&core), lost());
    assert_eq!(
        asked_from(&server).get(3),
        Some(&from("49", None)),
        "the check compares the last event the replay took"
    );
}

fn held_rows(core: &Core) -> i64 {
    core.conn()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM held_rows", [], |row| row.get(0))
        .unwrap()
}

/// `expired`, with an unseen receipt of a row write to the table `steps` of `kept`, whose row the expiry set aside.
fn with_row(server: &Scripted) -> Arc<Core> {
    let core = copy(server);
    put(&core, &[row("kept", 1, &[]), row("gone", 1, &[])]);
    receipt(&core, "gone", 1, false, false);
    let conn = core.conn().unwrap();
    conn.execute(
        "INSERT INTO item_tables (item_id, name, state) VALUES ('kept', 'steps', 'whole')",
        [],
    )
    .unwrap();
    crate::tables::hold_row(
        &conn,
        "kept",
        "steps",
        "r1",
        &crate::tables::RowState {
            values: serde_json::json!({ "count": 1 }).as_object().unwrap(),
            withheld: &[],
            updated_at: "2026-11-19T10:00:00.000Z",
            version: Some(1),
        },
    )
    .unwrap();
    conn.execute(
        "INSERT INTO row_receipts (write_id, item_id, name, id, batch, at, removal, answered_at, seen)
         VALUES ('w-r1', 'kept', 'steps', 'r1', 'b-r1', '2026-11-19T10:00:00.000Z', 0, ?1, 0)",
        [store::now_millis()],
    )
    .unwrap();
    store::set_cursor(&conn, "40", None).unwrap();
    let payload: crate::wire::EventPayload = serde_json::from_str(&anchor_event()).unwrap();
    let print = store::restored::event_print("item.updated", &payload);
    store::restored::set_anchor(&conn, "40", &print).unwrap();
    crate::reach::expire(&conn).unwrap();
    drop(conn);
    assert_eq!(held_rows(&core), 1, "the expiry set the row aside");
    core
}

fn rows_event() -> String {
    let payload = serde_json::json!({
        "event_type": "rows.changed",
        "item": { "id": "kept" },
        "table": "steps",
        "batch": "b-r1",
        "last_activity_at": "2026-11-19T10:00:00.000Z",
        "rows": [{ "id": "r1", "values": { "count": 1 }, "deleted": false }],
    });
    scripted::event("50", "rows.changed", &payload.to_string())
}

fn kept_rows(core: &Core) -> Vec<serde_json::Value> {
    core.conn()
        .unwrap()
        .prepare(
            "SELECT payload FROM queue WHERE kind = 'write_rows' AND reason = 'server_restored'",
        )
        .unwrap()
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .map(|payload| serde_json::from_str(&payload.unwrap()).unwrap())
        .collect()
}

#[test]
fn a_row_the_replay_showed_is_kept_where_the_server_is_restored_before_the_fill_ends() {
    for older in [true, false] {
        let server = Scripted::start();
        let core = with_row(&server);
        under_other_reach(&server);
        server.on(
            "/events",
            vec![
                head_under("60", OTHER),
                stream(vec![
                    marker("stream_cursor", "60"),
                    scripted::event("40", "item.updated", &anchor_event()),
                    rows_event(),
                    marker("stream_live", "60"),
                ]),
                stream(vec![marker("stream_cursor", "45")]),
            ],
        );
        hydrate(&core).unwrap_err();
        assert_eq!(held_rows(&core), 1, "the restore found is compared");
        server.on(
            "/events",
            vec![
                head_under("45", OTHER),
                stream(vec![
                    marker("stream_cursor", "45"),
                    marker("stream_live", "45"),
                ]),
            ],
        );
        hydrate(&core).unwrap();
        let conn = core.conn().unwrap();
        if older {
            conn.execute(
                "INSERT INTO table_rows (item_id, name, id, body, updated_at, version)
                 VALUES ('kept', 'steps', 'r1', '{\"count\":0}', '2026-11-19T09:00:00.000Z', 1)",
                [],
            )
            .unwrap();
        }
        crate::restored_rows::keep_lost(
            &conn,
            "kept",
            "steps",
            &crate::restored_rows::Log::default(),
        )
        .unwrap();
        drop(conn);
        assert_eq!(
            kept_rows(&core),
            [serde_json::json!({
                "operations": [{ "op": "put", "id": "r1", "values": { "count": 1 } }]
            })],
            "the server holds an older row: {older}"
        );
    }
}

#[test]
fn a_row_the_replay_showed_is_let_go_when_the_hydration_commits() {
    let server = Scripted::start();
    let core = with_row(&server);
    under_other_reach(&server);
    server.on(
        "/events",
        vec![
            head_under("60", OTHER),
            stream(vec![
                marker("stream_cursor", "60"),
                scripted::event("40", "item.updated", &anchor_event()),
                rows_event(),
                marker("stream_live", "60"),
            ]),
            stream(vec![
                marker("stream_cursor", "60"),
                marker("stream_live", "60"),
            ]),
        ],
    );
    hydrate(&core).unwrap();
    assert_eq!(held_rows(&core), 0);
}

#[test]
fn a_row_write_a_failed_hydration_replayed_is_kept_when_the_next_finds_a_restore_behind_it() {
    let server = Scripted::start();
    let core = with_row(&server);
    under_other_reach(&server);
    server.on(
        "/keys/current",
        vec![scripted::refusal(400, "invalid_request"), permissions()],
    );
    server.on(
        "/events",
        vec![
            head_under("60", OTHER),
            stream(vec![
                marker("stream_cursor", "60"),
                scripted::event("40", "item.updated", &anchor_event()),
                rows_event(),
                marker("stream_live", "60"),
            ]),
        ],
    );
    hydrate(&core).unwrap_err();
    assert_eq!(
        held_rows(&core),
        1,
        "a hydration that failed let go of the row"
    );

    // Put back to a point between the kept position and the replayed write.
    server.on(
        "/events",
        vec![
            head_under("40", OTHER),
            stream(vec![
                marker("stream_cursor", "40"),
                scripted::event("40", "item.updated", &anchor_event()),
                marker("stream_live", "40"),
            ]),
        ],
    );
    hydrate(&core).unwrap();
    // The table fills whole from a server that lacks the row.
    crate::restored_rows::keep_lost(
        &core.conn().unwrap(),
        "kept",
        "steps",
        &crate::restored_rows::Log::default(),
    )
    .unwrap();
    let rows = kept_rows(&core);
    assert_eq!(
        rows,
        [serde_json::json!({
            "operations": [{ "op": "put", "id": "r1", "values": { "count": 1 } }]
        })]
    );
}

#[test]
fn a_row_a_failed_hydration_replayed_is_let_go_when_the_next_proves_the_log_from_its_progress() {
    let server = Scripted::start();
    let core = with_row(&server);
    under_other_reach(&server);
    server.on(
        "/keys/current",
        vec![scripted::refusal(400, "invalid_request"), permissions()],
    );
    server.on(
        "/events",
        vec![
            head_under("60", OTHER),
            stream(vec![
                marker("stream_cursor", "60"),
                scripted::event("40", "item.updated", &anchor_event()),
                printed_event("45", "gone", 1),
                rows_event(),
                marker("stream_live", "60"),
            ]),
        ],
    );
    hydrate(&core).unwrap_err();
    assert_eq!(held_rows(&core), 1);

    // Not restored: nothing is unseen, so the retry only checks the log from the progress.
    server.on(
        "/events",
        vec![
            head_under("60", OTHER),
            stream(vec![
                marker("stream_cursor", "60"),
                rows_event(),
                marker("stream_live", "60"),
            ]),
            stream(vec![
                marker("stream_cursor", "60"),
                marker("stream_live", "60"),
            ]),
        ],
    );
    hydrate(&core).unwrap();
    assert_eq!(held_rows(&core), 0, "the retry kept a row the log showed");
    crate::restored_rows::keep_lost(
        &core.conn().unwrap(),
        "kept",
        "steps",
        &crate::restored_rows::Log::default(),
    )
    .unwrap();
    let kept: i64 = core
        .conn()
        .unwrap()
        .query_row(
            "SELECT COUNT(*) FROM queue WHERE kind = 'write_rows' AND reason = 'server_restored'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(kept, 0);
}

#[test]
fn a_replay_that_drops_starts_again_from_the_last_event_it_took() {
    let server = Scripted::start();
    let core = expired(&server);
    under_other_reach(&server);
    server.on(
        "/events",
        vec![
            head_under("60", OTHER),
            stream(vec![
                marker("stream_cursor", "60"),
                scripted::event("40", "item.updated", &anchor_event()),
                printed_event("50", "gone", 1),
            ]),
            stream(vec![checked("60")]),
        ],
    );
    let failed = hydrate(&core).unwrap_err();
    assert!(
        matches!(&failed, CoreError::StreamIncomplete { reason, .. } if reason == "read_failed"),
        "{failed:?}"
    );
    let resumed = from("50", Some(printed("50")));
    assert_eq!(
        asked_from(&server)[1..],
        [
            from("39", None),
            resumed.clone(),
            resumed.clone(),
            resumed.clone()
        ],
        "three reads in a row that take no event end the hydration"
    );

    server.on(
        "/events",
        vec![
            head_under("60", OTHER),
            stream(vec![checked("60"), marker("stream_live", "60")]),
            stream(vec![
                marker("stream_cursor", "60"),
                marker("stream_live", "60"),
            ]),
        ],
    );
    hydrate(&core).unwrap();
    assert_eq!(asked_from(&server)[6], resumed);
    assert!(kept(&core).is_empty());
}

#[test]
fn a_replay_that_drops_after_a_malformed_fingerprint_starts_again_from_the_event_before_it() {
    let server = Scripted::start();
    let core = expired(&server);
    under_other_reach(&server);
    let mut malformed: serde_json::Value = serde_json::from_str(&scripted::item_payload(
        "item.updated",
        "gone",
        "core.note",
        1,
    ))
    .unwrap();
    malformed["event_fingerprint"] = "NOT-A-FINGERPRINT".into();
    server.on(
        "/events",
        vec![
            head_under("60", OTHER),
            stream(vec![
                marker("stream_cursor", "60"),
                scripted::event("40", "item.updated", &anchor_event()),
                scripted::event("50", "item.updated", &malformed.to_string()),
            ]),
            stream(vec![
                marker("stream_cursor", "60"),
                scripted::event("50", "item.updated", &malformed.to_string()),
                marker("stream_live", "60"),
            ]),
            stream(vec![
                marker("stream_cursor", "60"),
                marker("stream_live", "60"),
            ]),
        ],
    );
    hydrate(&core).unwrap();
    let asked = asked_from(&server);
    assert_eq!(asked[2], from("49", None), "{asked:?}");
    assert!(
        asked
            .iter()
            .all(|(_, print)| print.as_deref() != Some("NOT-A-FINGERPRINT")),
        "{asked:?}"
    );
    assert!(kept(&core).is_empty());
}

#[test]
fn a_replay_longer_than_one_read_finishes_across_reads_that_each_take_an_event() {
    let server = Scripted::start();
    let core = expired(&server);
    core.watch.set_follow_pace(crate::catch_up::Pace {
        first_frame: Duration::from_millis(300),
        between_frames: Duration::from_millis(300),
        ..crate::catch_up::PACE
    });
    under_other_reach(&server);
    let stalled = |frames: Vec<String>| {
        scripted::stream(
            frames,
            Then::Hold {
                keepalive: None,
                lasting: Some(Duration::from_secs(5)),
            },
        )
    };
    server.on(
        "/events",
        vec![
            head_under("60", OTHER),
            stalled(vec![
                marker("stream_cursor", "60"),
                scripted::event("40", "item.updated", &anchor_event()),
                printed_event("45", "kept", 1),
            ]),
            stalled(vec![checked("60"), printed_event("50", "gone", 1)]),
            stalled(vec![checked("60"), printed_event("55", "kept", 1)]),
            stalled(vec![checked("60"), printed_event("58", "kept", 1)]),
            stream(vec![checked("60"), marker("stream_live", "60")]),
            stream(vec![
                marker("stream_cursor", "60"),
                marker("stream_live", "60"),
            ]),
        ],
    );
    hydrate(&core).unwrap();
    let asked: Vec<_> = asked_from(&server)
        .into_iter()
        .skip(1)
        .take(5)
        .map(|(cursor, _)| cursor)
        .collect();
    assert_eq!(
        asked,
        [Some("39"), Some("45"), Some("50"), Some("55"), Some("58")].map(|at| at.map(String::from))
    );
    assert!(kept(&core).is_empty());
}
