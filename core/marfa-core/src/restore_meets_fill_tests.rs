use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use serde_json::{Value, json};

use crate::hydrate_refill_tests::{head, head_under, page, page_under, pinned_row, put, replay};
use crate::scripted::{self, Answer, Scripted, Then};
use crate::stop_tests::{copy, holding_a_catalog};
use crate::{Completeness, Core, CoreError, Edit, HydrateReport, HydrateRestart, SliceTier, store};

const OTHER: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn row(id: &str, version: i64, title: &str) -> Value {
    let mut row = crate::hydrate_refill_tests::row(id, version, &[]);
    row["item"]["properties"]["title"] = title.into();
    row
}

fn link(version: i64, to: &str) -> Value {
    json!({
        "id": "link", "from_id": "kept", "to_id": to, "edge_type": "core.related",
        "properties": {}, "version": version,
        "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z",
        "last_activity_at": "2026-01-01T00:00:00Z",
    })
}

fn event(cursor: &str, kind: &str, row: &Value) -> String {
    let mut payload = row.clone();
    payload["event_type"] = kind.into();
    scripted::event(cursor, kind, &payload.to_string())
}

fn edge_event(cursor: &str, kind: &str, edge: Value) -> String {
    scripted::event(
        cursor,
        kind,
        &json!({"event_type": kind, "edge": edge}).to_string(),
    )
}

/// The last event the copy took.
fn anchor() -> String {
    event("40", "item.updated", &row("kept", 1, "kept"))
}

fn answered(core: &Core, subject: &str, id: &str, version: i64, print: &str, kind: &str) {
    core.conn()
        .unwrap()
        .execute(
            "INSERT INTO answer_receipts
               (write_id, subject, id, version, updated_at, removal, answered_at, seen,
                fingerprint, kind, base)
             VALUES (?1, ?2, ?3, ?4, '2026-01-01T00:00:00Z', 0, ?5, 1, ?6, ?7, 'unproven')",
            rusqlite::params![
                format!("w-{id}"),
                subject,
                id,
                version,
                store::now_millis() - 1_000,
                print,
                kind
            ],
        )
        .unwrap();
}

/// A whole copy at event 40 of an item and an edge this device made and an item it edited, each write shown by an event.
fn written(server: &Scripted) -> Arc<Core> {
    written_on(server, copy(server))
}

fn written_on(server: &Scripted, core: Arc<Core>) -> Arc<Core> {
    holding_a_catalog(&core);
    put(
        &core,
        &[
            row("kept", 1, "kept"),
            row("made", 1, "made"),
            row("edited", 2, "mine"),
        ],
    );
    let edge: crate::wire::WireEdge = serde_json::from_value(link(1, "edited")).unwrap();
    store::put_server_edge(&core.conn().unwrap(), &edge).unwrap();
    let print = |id: &str| core.get(id).unwrap().unwrap().fingerprint().unwrap();
    answered(&core, "item", "made", 1, &print("made"), "create_item");
    answered(&core, "item", "edited", 2, &print("edited"), "update_item");
    answered(&core, "edge", "link", 1, &edge.fingerprint(), "create_edge");
    let conn = core.conn().unwrap();
    store::set_cursor(&conn, "40", None).unwrap();
    let mut payload = row("kept", 1, "kept");
    payload["event_type"] = "item.updated".into();
    let payload: crate::wire::EventPayload = serde_json::from_value(payload).unwrap();
    store::restored::set_anchor(
        &conn,
        "40",
        &store::restored::event_print("item.updated", &payload),
    )
    .unwrap();
    drop(conn);
    server.on("/items/bulk-get", vec![pinned_row()]);
    core
}

/// The server as it was before this device's writes.
fn restored(server: &Scripted) {
    for path in ["/items/made", "/edges/link"] {
        server.on(
            path,
            vec![scripted::certified(scripted::refusal(404, "not_found"))],
        );
    }
    server.on("/items/edited", vec![answer(&row("edited", 1, "before"))]);
    server.on(
        "/items",
        vec![page(
            vec![row("kept", 1, "kept"), row("edited", 1, "before")],
            None,
        )],
    );
}

fn answer(body: &Value) -> Answer {
    scripted::certified(scripted::json(200, &body.to_string()))
}

/// The server before any restore, with this device's writes.
fn whole(server: &Scripted) {
    server.on(
        "/items",
        vec![page(
            vec![
                row("kept", 1, "kept"),
                row("made", 1, "made"),
                row("edited", 2, "mine"),
            ],
            None,
        )],
    );
}

fn unavailable(server: &Scripted) {
    server.on("/items", vec![scripted::refusal(503, "unavailable")]);
}

/// The head, then the log as the copy's cursor finds it, then `rest`.
fn unrestored(rest: Vec<Answer>) -> Vec<Answer> {
    let mut answers = vec![head("60"), replay(vec![], "60")];
    answers.extend(rest);
    answers
}

fn hydrate(core: &Core, tier: SliceTier) -> crate::Result<HydrateReport> {
    core.hydrate_until(&["core.note".into()], tier, &[], &AtomicBool::new(false))
}

type Kept = Vec<(String, String, Option<String>)>;

/// Each blocked write, with what it writes and the title it carries.
fn kept(core: &Core) -> Kept {
    let mut kept: Kept = core
        .queue()
        .unwrap()
        .into_iter()
        .filter(|write| write.blocked_reason() == Some(crate::BlockedReason::ServerRestored))
        .map(|write| {
            let title = write.body.pointer("/properties/title");
            (
                write.kind.as_str().to_string(),
                write.edge_id.or(write.item_id).unwrap_or_default(),
                title.and_then(Value::as_str).map(str::to_string),
            )
        })
        .collect();
    kept.sort();
    kept
}

fn lost(kind: &str, id: &str, title: Option<&str>) -> (String, String, Option<String>) {
    (kind.into(), id.into(), title.map(str::to_string))
}

fn all_lost() -> Kept {
    vec![
        lost("create_edge", "link", None),
        lost("create_item", "made", Some("made")),
        lost("update_item", "edited", Some("mine")),
    ]
}

fn set_aside(core: &Core) -> i64 {
    core.conn()
        .unwrap()
        .query_row("SELECT COUNT(*) FROM fill_aside", [], |row| row.get(0))
        .unwrap()
}

fn asked_from(server: &Scripted) -> Vec<Option<String>> {
    server
        .seen("/events")
        .into_iter()
        .map(|seen| seen.last_event_id)
        .collect()
}

/// Hydrates a server put back to event 30.
fn hydrated_after_restore(core: &Core, server: &Scripted) -> HydrateReport {
    restored(server);
    server.on("/events", vec![head("30"), replay(vec![], "30")]);
    let report = hydrate(core, SliceTier::Library).unwrap();
    assert_eq!(set_aside(core), 0);
    report
}

#[test]
fn a_restore_during_a_fill_keeps_what_this_device_wrote() {
    // The witness: a catch-up of the whole copy finds the same restore.
    for found_by in ["the fill's replay", "a resumed fill's replay", "a catch-up"] {
        let server = Scripted::start();
        let core = written(&server);
        restored(&server);
        match found_by {
            "the fill's replay" => {
                server.on("/events", unrestored(vec![head("30")]));
                hydrate(&core, SliceTier::Library).unwrap_err();
                hydrated_after_restore(&core, &server);
            }
            "a resumed fill's replay" => {
                interrupted(&core, &server, SliceTier::Library);
                restored(&server);
                let then = vec![head("30"), head("30"), replay(vec![], "30")];
                server.on("/events", unrestored(then));
                let report = hydrate(&core, SliceTier::Library).unwrap();
                assert_eq!(report.restarted, Some(HydrateRestart::HeadPastLog));
            }
            _ => {
                server.on("/events", vec![head("30")]);
                core.catch_up().unwrap_err();
                hydrated_after_restore(&core, &server);
            }
        }
        assert_eq!(kept(&core), all_lost(), "{found_by}");
    }
}

#[test]
fn a_restore_during_a_fill_in_place_keeps_an_edit_a_later_version_of_another_writer_replaced() {
    let server = Scripted::start();
    let core = written(&server);
    crate::reach::owe_refill(&core.conn().unwrap()).unwrap();
    restored(&server);
    // The restored server gave the edited item to another writer before the page was read.
    let theirs = row("edited", 3, "theirs");
    server.on(
        "/items",
        vec![page(vec![row("kept", 1, "kept"), theirs.clone()], None)],
    );
    let anchored = scripted::stream(
        vec![scripted::copy_marker("stream_cursor", "60"), anchor()],
        Then::End,
    );
    server.on("/events", vec![head("60"), anchored, head("30")]);
    hydrate(&core, SliceTier::Library).unwrap_err();
    assert_eq!(
        core.conn()
            .unwrap()
            .query_row("SELECT version FROM items WHERE id = 'edited'", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap(),
        3,
        "the page replaced the edit in place"
    );

    server.on(
        "/items/edited/versions",
        vec![answer(&json!({"data": [], "next_cursor": null}))],
    );
    server.on("/events", vec![head("30"), replay(vec![], "30")]);
    hydrate(&core, SliceTier::Library).unwrap();
    assert_eq!(kept(&core), all_lost());
}

#[test]
fn a_whole_copy_hydrated_with_another_slice_finds_a_restore_behind_it() {
    let server = Scripted::start();
    let core = written(&server);
    restored(&server);
    server.on(
        "/events",
        vec![head("30"), head("30"), replay(vec![], "30")],
    );
    let report = hydrate(&core, SliceTier::All).unwrap();
    assert_eq!(kept(&core), all_lost());
    assert_eq!(report.restarted, Some(HydrateRestart::HeadPastLog));
    assert_eq!(
        asked_from(&server)[1],
        Some("39".into()),
        "the log is read from the event before the last the copy took"
    );
    assert_eq!(set_aside(&core), 0);
}

#[test]
fn a_whole_copy_whose_log_cannot_be_compared_stays_whole() {
    let slow = scripted::stream(vec![], Then::End);
    let unchecked = head("60");
    for (case, probe) in [("no answer", slow), ("no comparison", unchecked)] {
        let server = Scripted::start();
        let core = written(&server);
        if case == "no comparison" {
            store::set_cursor(&core.conn().unwrap(), "40", Some(&"a".repeat(32))).unwrap();
        }
        whole(&server);
        server.on("/events", vec![head("60"), probe]);
        let failed = hydrate(&core, SliceTier::All).unwrap_err();
        assert!(
            matches!(failed, CoreError::StreamIncomplete { .. }),
            "{case}: {failed:?}"
        );
        assert_eq!(
            core.list(&crate::ListFilters::default(), crate::Sort::default())
                .unwrap()
                .completeness,
            Completeness::Complete,
            "{case}"
        );
        assert!(
            server
                .seen("/items")
                .iter()
                .all(|seen| seen.method != "GET" || !seen.query.contains("cursor="))
        );
    }
}

#[test]
fn a_reach_that_changes_as_the_log_is_compared_starts_the_hydration_again() {
    let server = Scripted::start();
    let core = written(&server);
    whole(&server);
    let changed = "event: reach_changed\ndata: {\"event_type\":\"reach_changed\"}\n\n";
    server.on(
        "/events",
        vec![
            head("60"),
            scripted::stream(
                vec![scripted::copy_marker("stream_cursor", "60"), changed.into()],
                Then::End,
            ),
            head("60"),
            replay(vec![], "60"),
        ],
    );
    let report = hydrate(&core, SliceTier::All).unwrap();
    assert_eq!(report.restarted, Some(HydrateRestart::ReachChanged));
    assert!(kept(&core).is_empty());
}

/// Clears the copy at head 60 and stops at its first page.
fn interrupted(core: &Core, server: &Scripted, tier: SliceTier) {
    unavailable(server);
    server.on("/events", unrestored(vec![]));
    hydrate(core, tier).unwrap_err();
}

#[test]
fn an_interrupted_fill_then_a_restore_is_found_by_a_hydration_of_any_slice() {
    // Two interrupted hydrations in a row, the second of another slice; then the first slice or another.
    for (first, second, last) in [
        (SliceTier::Library, None, SliceTier::Library),
        (SliceTier::Library, None, SliceTier::All),
        (SliceTier::All, Some(SliceTier::Library), SliceTier::All),
        (SliceTier::All, Some(SliceTier::Library), SliceTier::Library),
    ] {
        let server = Scripted::start();
        let core = written(&server);
        interrupted(&core, &server, first);
        if let Some(second) = second {
            interrupted(&core, &server, second);
        }
        restored(&server);
        server.on(
            "/events",
            vec![head("30"), head("30"), replay(vec![], "30")],
        );
        let report = hydrate(&core, last).unwrap();
        assert_eq!(kept(&core), all_lost(), "{first:?} {second:?} {last:?}");
        assert_eq!(report.restarted, Some(HydrateRestart::HeadPastLog));
        assert_eq!(set_aside(&core), 0);
    }
}

#[test]
fn an_interrupted_fill_survives_the_end_of_the_process() {
    let server = Scripted::start();
    let dir = tempfile::tempdir().unwrap();
    {
        let core = crate::stop_tests::copy_in_keyed(&server, dir.path(), "k");
        let core = written_on(&server, core);
        interrupted(&core, &server, SliceTier::Library);
    }
    let core = Core::open(
        dir.path().join("core.sqlite"),
        Some(crate::Server {
            url: server.url(),
            key: "k".into(),
        }),
    )
    .unwrap();
    restored(&server);
    server.on(
        "/events",
        vec![head("30"), head("30"), replay(vec![], "30")],
    );
    hydrate(&core, SliceTier::All).unwrap();
    assert_eq!(kept(&core), all_lost());
}

#[test]
fn a_restore_before_a_refused_page_cursor_is_found_before_the_walk_starts_again() {
    let server = Scripted::start();
    let core = written(&server);
    server.on(
        "/items",
        vec![
            page(vec![row("kept", 1, "kept")], Some("2")),
            scripted::refusal(503, "unavailable"),
        ],
    );
    server.on("/events", unrestored(vec![]));
    hydrate(&core, SliceTier::Library).unwrap_err();

    restored(&server);
    server.on(
        "/items",
        vec![
            scripted::refusal(400, "validation_error"),
            page(
                vec![row("kept", 1, "kept"), row("edited", 1, "before")],
                None,
            ),
        ],
    );
    server.on(
        "/events",
        vec![
            head("60"),
            replay(vec![], "60"),
            // Restored once the resume had compared the log.
            head("30"),
            head("30"),
            replay(vec![], "30"),
        ],
    );
    hydrate(&core, SliceTier::Library).unwrap();
    assert_eq!(kept(&core), all_lost());
}

/// This device's edit of `edited` to `title`, sent before a fill cleared the copy.
fn in_flight(core: &Core, title: &str) -> crate::QueuedWrite {
    let mut edit = Edit {
        base_version: Some(2),
        ..Default::default()
    };
    edit.properties.insert("title".into(), title.into());
    let write = core.update_item("edited", &edit).unwrap();
    store::mark_sent(&core.conn().unwrap(), &write.id).unwrap();
    write
}

fn answer_in_flight(core: &Core, write: &crate::QueuedWrite, answered: &Value) {
    store::record_verdict(
        &core.conn().unwrap(),
        &write.id,
        &store::Answered {
            verdict: crate::Verdict::Accepted,
            reason: None,
            answer: Some(&answered.to_string()),
            conflicted_copy_id: None,
        },
    )
    .unwrap();
}

#[test]
fn an_edit_answered_during_a_fill_is_the_one_a_restore_keeps() {
    let latest = row("edited", 3, "mine, later");
    for (case, brought) in [
        ("never listed", None),
        ("listed", Some(latest.clone())),
        (
            "listed under a later version of another writer",
            Some(row("edited", 4, "theirs")),
        ),
    ] {
        let server = Scripted::start();
        let core = written(&server);
        let write = in_flight(&core, "mine, later");
        interrupted(&core, &server, SliceTier::Library);
        answer_in_flight(&core, &write, &latest);
        if let Some(brought) = brought {
            server.on(
                "/items",
                vec![
                    page(vec![brought], Some("2")),
                    scripted::refusal(503, "unavailable"),
                ],
            );
            hydrate(&core, SliceTier::Library).unwrap_err();
        }
        hydrated_after_restore(&core, &server);
        let mut expected = all_lost();
        expected[2] = lost("update_item", "edited", Some("mine, later"));
        assert_eq!(kept(&core), expected, "{case}");
    }
}

#[test]
fn a_removal_answered_during_a_fill_keeps_nothing_it_removed() {
    let server = Scripted::start();
    let core = written(&server);
    let trash = core.delete_item("made").unwrap();
    let cut = core.delete_edge("link").unwrap();
    interrupted(&core, &server, SliceTier::Library);
    for write in [&trash, &cut] {
        store::mark_sent(&core.conn().unwrap(), &write.id).unwrap();
        answer_in_flight(&core, write, &json!({}));
    }
    hydrated_after_restore(&core, &server);
    assert_eq!(
        kept(&core),
        [lost("update_item", "edited", Some("mine"))],
        "a restore put back what this device removed"
    );
}

#[test]
fn an_item_purged_before_a_restore_that_keeps_the_purge_stays_purged() {
    // The witness: the same restore, where the log shows no purge.
    for purged in [true, false] {
        let server = Scripted::start();
        let core = written(&server);
        whole(&server);
        server.on("/events", unrestored(vec![head("55")]));
        hydrate(&core, SliceTier::Library).unwrap_err();

        restored(&server);
        let mut log = vec![scripted::copy_marker("stream_cursor", "55"), anchor()];
        if purged {
            log.push(event("50", "item.purged", &row("made", 1, "made")));
        }
        log.push(scripted::copy_marker("stream_live", "55"));
        server.on(
            "/events",
            vec![
                head("55"),
                replay(vec![], "55"),
                scripted::stream(log, Then::End),
            ],
        );
        hydrate(&core, SliceTier::Library).unwrap();
        let mut expected = all_lost();
        if purged {
            expected.remove(1);
        }
        assert_eq!(kept(&core), expected);
    }
}

fn under_other_reach(server: &Scripted, reads_note: bool) {
    server.on(
        "/types",
        vec![scripted::certified_under(
            scripted::types(&[("core.note", None), ("core.task", None)]),
            OTHER,
        )],
    );
    server.on(
        "/edge-types",
        vec![scripted::certified_under(
            scripted::edge_types(&[("core.related", None)]),
            OTHER,
        )],
    );
    server.on_query(
        "/edge-types",
        "include=counts",
        vec![scripted::certified_under(
            scripted::json(
                200,
                r#"{"data":[{"id":"core.related","count":1}],"next_cursor":null}"#,
            ),
            OTHER,
        )],
    );
    let listing = if reads_note {
        page_under(vec![], None, OTHER)
    } else {
        scripted::certified_under(scripted::refusal(403, "type_not_permitted"), OTHER)
    };
    server.on_query("/items", "type=core.note", vec![listing]);
    server.on_query(
        "/items",
        "type=core.task",
        vec![page_under(vec![], None, OTHER)],
    );
    server.on(
        "/keys/current",
        vec![scripted::certified_under(
            scripted::json(200, r#"{"type_permissions":{"core.task":"read"}}"#),
            OTHER,
        )],
    );
}

fn aside_ids(core: &Core) -> Vec<String> {
    core.conn()
        .unwrap()
        .prepare("SELECT id FROM fill_aside ORDER BY id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

#[test]
fn a_fill_under_another_reach_sets_aside_only_what_the_new_key_reads() {
    // Set aside by the copy's own fill, and by one that an earlier fill under the first reach left to finish.
    for earlier in [false, true] {
        for reads_note in [true, false] {
            let server = Scripted::start();
            let core = written(&server);
            if earlier {
                interrupted(&core, &server, SliceTier::Library);
                assert_eq!(aside_ids(&core), ["edited", "link", "made"]);
            }
            under_other_reach(&server, reads_note);
            server.on(
                "/events",
                vec![
                    head_under("60", OTHER),
                    scripted::stream(
                        vec![
                            scripted::copy_marker_under("stream_cursor", "60", OTHER),
                            anchor(),
                            scripted::copy_marker_under("stream_live", "60", OTHER),
                        ],
                        Then::End,
                    ),
                    scripted::refusal(503, "unavailable"),
                ],
            );
            let stopped = core
                .hydrate_until(
                    &["core.task".into()],
                    SliceTier::Library,
                    &[],
                    &AtomicBool::new(false),
                )
                .unwrap_err();
            assert!(
                matches!(stopped, CoreError::Server { status: 503, .. }),
                "{stopped:?}"
            );
            let expected: &[&str] = if reads_note {
                &["edited", "link", "made"]
            } else {
                &[]
            };
            assert_eq!(aside_ids(&core), expected, "earlier: {earlier}");
        }
    }
}

#[test]
fn a_fill_under_another_reach_sets_aside_only_the_rows_the_new_key_reads() {
    for expired in [false, true] {
        for reads_note in [true, false] {
            let server = Scripted::start();
            let core = written(&server);
            {
                let conn = core.conn().unwrap();
                // Only the row's own answer names the type.
                conn.execute_batch(
                    "DELETE FROM answer_receipts;
                     INSERT INTO item_tables (item_id, name, state) VALUES ('kept', 'steps', 'whole');
                     INSERT INTO table_rows (item_id, name, id, body, updated_at, version)
                       VALUES ('kept', 'steps', 'r1', '{}', '2026-01-01T00:00:00Z', 1);",
                )
                .unwrap();
                conn.execute(
                    "INSERT INTO row_receipts (write_id, item_id, name, id, batch, at, removal, answered_at, seen)
                     VALUES ('w', 'kept', 'steps', 'r1', 'b', '2026-01-01T00:00:00Z', 0, ?1, 1)",
                    [store::now_millis()],
                )
                .unwrap();
                if expired {
                    crate::reach::expire(&conn).unwrap();
                }
            }
            under_other_reach(&server, reads_note);
            server.on(
                "/events",
                vec![
                    head_under("60", OTHER),
                    scripted::stream(
                        vec![
                            scripted::copy_marker_under("stream_cursor", "60", OTHER),
                            anchor(),
                            scripted::copy_marker_under("stream_live", "60", OTHER),
                        ],
                        Then::End,
                    ),
                    scripted::refusal(503, "unavailable"),
                ],
            );
            core.hydrate_until(
                &["core.task".into()],
                SliceTier::Library,
                &[],
                &AtomicBool::new(false),
            )
            .unwrap_err();
            assert_eq!(
                store::count(&core.conn().unwrap(), "aside_rows").unwrap(),
                u64::from(reads_note),
                "expired: {expired}"
            );
        }
    }
}

#[test]
fn another_client_s_changes_during_a_fill_keep_nothing_without_a_restore() {
    // The witness: the same changes, with a restore behind them before the fill ends.
    for (case, change, still_lost) in [
        (
            "an edit",
            event("61", "item.updated", &row("edited", 3, "theirs")),
            all_lost(),
        ),
        (
            "an edge move",
            edge_event("61", "edge.updated", link(2, "made")),
            all_lost(),
        ),
        (
            "a purge",
            event("61", "item.purged", &row("made", 1, "made")),
            vec![
                lost("create_edge", "link", None),
                lost("update_item", "edited", Some("mine")),
            ],
        ),
        (
            "an edge's deletion",
            edge_event("61", "edge.deleted", link(1, "edited")),
            vec![
                lost("create_item", "made", Some("made")),
                lost("update_item", "edited", Some("mine")),
            ],
        ),
    ] {
        for restore in [false, true] {
            let server = Scripted::start();
            let core = written(&server);
            whole(&server);
            server.on("/items/edited", vec![answer(&row("edited", 3, "theirs"))]);
            server.on("/items/made", vec![answer(&row("made", 1, "made"))]);
            server.on(
                "/edges/link",
                vec![answer(&json!({"edge": link(2, "made")}))],
            );
            let taken = |live: bool| {
                let mut frames = vec![scripted::copy_marker("stream_cursor", "61"), change.clone()];
                if live {
                    frames.push(scripted::copy_marker("stream_live", "61"));
                }
                scripted::stream(frames, Then::End)
            };
            server.on("/events", unrestored(vec![taken(!restore)]));
            if restore {
                hydrate(&core, SliceTier::Library).unwrap_err();
                restored(&server);
                server.on(
                    "/events",
                    vec![head("30"), head("30"), replay(vec![], "30")],
                );
                hydrate(&core, SliceTier::Library).unwrap();
                assert_eq!(kept(&core), still_lost, "{case}, then a restore");
            } else {
                hydrate(&core, SliceTier::Library).unwrap();
                assert!(core.queue().unwrap().is_empty(), "{case}");
            }
            assert_eq!(set_aside(&core), 0);
        }
    }
}
