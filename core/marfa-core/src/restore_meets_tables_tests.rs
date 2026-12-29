use std::sync::atomic::AtomicBool;

use serde_json::{Value, json};

use crate::hydrate_refill_tests::page;
use crate::scripted::{self, Answer, Then};
use crate::table_fill_waits_tests::{Copy, LEDGER, ROWS, STEPS, copy, slice};
use crate::{BlockedReason, Core, SliceTier, store};

const R: &str = "019a5b1e-7c41-7d2e-9f3a-000000000001";
const TABLES: &str = "/items/n1/tables";
const BEFORE: &str = "2026-11-19T09:00:00.000Z";
const TEN: &str = "2026-11-19T10:00:00.000Z";
const LATER: &str = "2026-11-19T11:00:00.000Z";

/// What the restored server holds of the row: none, or the one from before this device's write.
const RESTORED: [Option<&str>; 2] = [Some("before"), None];

fn printed(cursor: &str) -> String {
    format!("{cursor:0>32}")
}

/// A `stream_cursor` that says whether the server compared the copy's cursor with its log.
fn opened(cursor: &str, compared: bool) -> String {
    scripted::copy_marker("stream_cursor", cursor).replace(
        "\"cursor_fingerprint\":null,",
        &format!(
            "\"cursor_fingerprint\":\"{}\",\"resume_checked\":{compared},",
            printed(cursor)
        ),
    )
}

fn stream(events: Vec<String>, live: &str, compared: bool) -> Answer {
    let mut frames = vec![opened(live, compared)];
    frames.extend(events);
    frames.push(
        scripted::copy_marker("stream_live", live)
            .replace("null", &format!("\"{}\"", printed(live))),
    );
    scripted::stream(frames, Then::End)
}

fn replay(events: Vec<String>, live: &str) -> Answer {
    stream(events, live, true)
}

fn head(cursor: &str) -> Answer {
    scripted::stream(vec![opened(cursor, true)], Then::End)
}

fn answer(body: Value) -> Answer {
    scripted::certified(scripted::json(200, &body.to_string()))
}

/// The server's table holds the row at `value`, or no row.
fn lists(copy: &Copy, value: Option<&str>) {
    let rows: Vec<Value> = value
        .map(|value| json!({"id": R, "values": {"a": value}, "updated_at": BEFORE, "version": 1}))
        .into_iter()
        .collect();
    copy.server.on(
        TABLES,
        vec![answer(
            json!({"data": [{"name": STEPS, "row_count": rows.len(), "bytes": 20}], "next_cursor": null}),
        )],
    );
    copy.server.on(
        ROWS,
        vec![answer(json!({"data": rows, "next_cursor": null}))],
    );
}

fn tables_fail(copy: &Copy) {
    copy.server
        .on(TABLES, vec![scripted::refusal(503, "unavailable")]);
}

fn ledger(kind: &str) -> Value {
    let mut item: Value =
        serde_json::from_str(&scripted::item_payload(kind, "n1", LEDGER, 1)).unwrap();
    item["listed"] = true.into();
    item
}

/// A whole copy at event 10 that holds the row as another client left it.
fn holding(value: Option<&str>) -> Copy {
    let copy = copy();
    crate::hydrate_refill_tests::put(&copy.core, &[ledger("item.updated")]);
    lists(&copy, value);
    copy.core.hold_table(LEDGER, STEPS).unwrap();
    copy.server
        .on("/items", vec![page(vec![ledger("item.updated")], None)]);
    copy.server.on(
        "/items/bulk-get",
        vec![answer(json!({"data": [], "metadata": [], "listed": []}))],
    );
    copy
}

fn changed(cursor: &str, batch: &str, at: &str, row: Value) -> String {
    let payload = json!({
        "event_type": "rows.changed",
        "item": {"id": "n1"},
        "table": STEPS,
        "batch": batch,
        "last_activity_at": at,
        "rows": [row],
        "event_fingerprint": printed(cursor),
    });
    scripted::event(cursor, "rows.changed", &payload.to_string())
}

/// The event of this device's write that `cursor` numbers.
fn own(cursor: &str, op: &Value, at: &str) -> String {
    let row = match op["op"].as_str() {
        Some("delete") => json!({"id": R, "deleted": true}),
        _ => json!({"id": R, "values": op["values"], "version": 2}),
    };
    changed(cursor, &batch(cursor), at, row)
}

fn batch(cursor: &str) -> String {
    format!("019a5b1e-9c33-7e5f-8a6b-{cursor:0>12}")
}

/// Sends `op` and records its answer, showing no event of it.
fn sent(copy: &Copy, cursor: &str, op: &Value, at: &str) {
    copy.core
        .write_rows("n1", STEPS, std::slice::from_ref(op))
        .unwrap();
    let outcome = match op["op"].as_str() {
        Some("put") => "replaced",
        Some("patch") => "patched",
        _ => "deleted",
    };
    let mut result = json!({"id": R, "outcome": outcome});
    if let Some(values) = op["values"].as_object() {
        result["version"] = 2.into();
        result["fingerprint"] = crate::fingerprints::of_row(values).into();
    }
    copy.server.on(
        ROWS,
        vec![answer(
            json!({"batch": batch(cursor), "last_activity_at": at, "results": [result]}),
        )],
    );
    copy.core.drain().unwrap();
    assert!(
        copy.core
            .queue()
            .unwrap()
            .iter()
            .all(|write| write.verdict == Some(crate::Verdict::Accepted)),
        "{:?}",
        copy.core.queue().unwrap()
    );
}

/// Sends `op` at event 11 and takes that event.
fn shown(copy: &Copy, op: &Value) {
    copy.server.on("/events", vec![replay(vec![], "10")]);
    sent(copy, "11", op, TEN);
    copy.server
        .on("/events", vec![replay(vec![own("11", op, TEN)], "11")]);
    copy.core.catch_up().unwrap();
    let seen: bool = copy
        .core
        .conn()
        .unwrap()
        .query_row("SELECT min(seen) FROM row_receipts", [], |row| row.get(0))
        .unwrap();
    assert!(seen, "no event showed the write");
}

fn put(value: &str) -> Value {
    json!({"op": "put", "id": R, "values": {"a": value}})
}

fn hydrate(core: &Core) -> crate::Result<crate::HydrateReport> {
    core.hydrate_until(&slice(), SliceTier::Library, &[], &AtomicBool::new(false))
}

fn state(core: &Core) -> Option<String> {
    crate::tables::state(&core.conn().unwrap(), "n1", STEPS).unwrap()
}

fn filled(copy: &Copy) {
    copy.core
        .fill_tables(&AtomicBool::new(false))
        .unwrap()
        .unwrap();
}

/// Finds the server, put back to event 5, restored, and fills the copy and its table from it.
fn recovered(copy: &Copy, value: Option<&str>) -> Vec<Value> {
    lists(copy, value);
    copy.server
        .on("/events", vec![head("5"), head("5"), replay(vec![], "5")]);
    hydrate(&copy.core).unwrap();
    filled(copy);
    assert_eq!(state(&copy.core).as_deref(), Some("whole"));
    kept(&copy.core)
}

fn kept(core: &Core) -> Vec<Value> {
    core.queue()
        .unwrap()
        .into_iter()
        .filter(|write| write.blocked_reason() == Some(BlockedReason::ServerRestored))
        .flat_map(|write| write.body["operations"].as_array().unwrap().clone())
        .collect()
}

fn aside(core: &Core) -> Vec<String> {
    core.conn()
        .unwrap()
        .prepare("SELECT json_extract(body, '$.a') FROM aside_rows ORDER BY id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap()
}

/// Each way the copy drops a table's rows with no restore found.
fn dropped(copy: &Copy, how: &str) {
    match how {
        "nothing" => {}
        "an expiry" => crate::reach::expire(&copy.core.conn().unwrap()).unwrap(),
        "an expiry, twice" => {
            dropped(copy, "an expiry");
            dropped(copy, "an expiry");
        }
        "a failed read" => {
            crate::tables::owe_table(&copy.core.conn().unwrap(), "n1", STEPS).unwrap()
        }
        "a fill that stopped" => {
            copy.server
                .on("/items", vec![scripted::refusal(503, "unavailable")]);
            copy.server
                .on("/events", vec![head("11"), replay(vec![], "11")]);
            hydrate(&copy.core).unwrap_err();
            copy.server
                .on("/items", vec![page(vec![ledger("item.updated")], None)]);
        }
        "a fill whose table waits" => {
            tables_fail(copy);
            copy.server.on(
                "/events",
                vec![head("11"), replay(vec![], "11"), replay(vec![], "11")],
            );
            hydrate(&copy.core).unwrap();
            assert_eq!(state(&copy.core), None);
        }
        "a fill whose table failed" => {
            dropped(copy, "a fill whose table waits");
            filled(copy);
            assert_eq!(state(&copy.core).as_deref(), Some("owed"));
        }
        other => panic!("{other}"),
    }
}

const DROPS: [&str; 6] = [
    "an expiry",
    "an expiry, twice",
    "a failed read",
    "a fill that stopped",
    "a fill whose table waits",
    "a fill whose table failed",
];

#[test]
fn a_restore_after_the_copy_dropped_a_tables_rows_keeps_this_device_s_row() {
    // The witness: the same restore of a table that kept its rows.
    for how in ["nothing"].into_iter().chain(DROPS) {
        for restored in RESTORED {
            let copy = holding(Some("before"));
            shown(&copy, &put("mine"));
            dropped(&copy, how);
            assert_eq!(
                recovered(&copy, restored),
                [put("mine")],
                "{how}, restored to {restored:?}"
            );
        }
    }
}

#[test]
fn a_table_filled_whole_from_a_restored_server_does_not_hide_the_row_set_aside() {
    for how in [
        "a failed read",
        "a fill whose table waits",
        "a fill whose table failed",
    ] {
        for restored in RESTORED {
            let copy = holding(Some("before"));
            shown(&copy, &put("mine"));
            dropped(&copy, how);
            lists(&copy, restored);
            filled(&copy);
            assert_eq!(state(&copy.core).as_deref(), Some("whole"));
            assert_eq!(kept(&copy.core), [] as [Value; 0]);
            assert_eq!(
                recovered(&copy, restored),
                [put("mine")],
                "{how}, restored to {restored:?}"
            );
        }
    }
}

#[test]
fn a_row_no_event_showed_that_a_fill_found_lost_is_kept_once() {
    let copy = holding(Some("before"));
    copy.server.on("/events", vec![replay(vec![], "10")]);
    sent(&copy, "11", &put("mine"), TEN);
    dropped(&copy, "a failed read");
    lists(&copy, Some("before"));
    filled(&copy);
    assert_eq!(kept(&copy.core), [put("mine")]);
    assert_eq!(recovered(&copy, Some("before")), [put("mine")]);
}

#[test]
fn a_page_of_a_restored_server_dropped_again_does_not_replace_the_row_set_aside() {
    let copy = holding(Some("before"));
    shown(&copy, &put("mine"));
    dropped(&copy, "a failed read");
    tables_fail(&copy);
    copy.server.on("/events", vec![replay(vec![], "11")]);
    sent(&copy, "12", &put("later"), LATER);
    lists(&copy, Some("before"));
    let first = json!({
        "data": [{"id": R, "values": {"a": "before"}, "updated_at": BEFORE, "version": 1}],
        "next_cursor": "2",
    });
    copy.server.on(
        ROWS,
        vec![answer(first), scripted::refusal(503, "unavailable")],
    );
    filled(&copy);
    assert_eq!(state(&copy.core).as_deref(), Some("filling"));
    dropped(&copy, "a failed read");
    assert_eq!(recovered(&copy, Some("before")), [put("later")]);
}

#[test]
fn a_final_delete_or_patch_is_kept_after_the_copy_dropped_its_table() {
    let delete = json!({"op": "delete", "id": R});
    let patch = json!({"op": "patch", "id": R, "values": {"a": "mine"}});
    for how in ["nothing"].into_iter().chain(DROPS) {
        for (op, restored, expected) in [
            (&delete, Some("before"), vec![delete.clone()]),
            (&delete, None, vec![]),
            (&patch, Some("before"), vec![patch.clone()]),
            (&patch, None, vec![put("mine")]),
        ] {
            let copy = holding(Some("before"));
            shown(&copy, op);
            dropped(&copy, how);
            let mut kept = recovered(&copy, restored);
            for op in &mut kept {
                op.as_object_mut().unwrap().remove("version");
            }
            assert_eq!(kept, expected, "{how}, {op}, restored to {restored:?}");
        }
    }
}

#[test]
fn a_write_answered_while_the_table_is_owed_is_the_one_a_restore_keeps() {
    let delete = json!({"op": "delete", "id": R});
    let patch = json!({"op": "patch", "id": R, "values": {"a": "later"}});
    for before in [true, false] {
        for how in [
            "a failed read",
            "a fill whose table waits",
            "a fill whose table failed",
        ] {
            for (op, restored, expected) in [
                (put("later"), Some("before"), vec![put("later")]),
                (put("later"), None, vec![put("later")]),
                (patch.clone(), Some("before"), {
                    vec![if before { put("later") } else { patch.clone() }]
                }),
                (delete.clone(), Some("before"), vec![delete.clone()]),
                (delete.clone(), None, vec![]),
            ] {
                let copy = holding(Some("before"));
                if before {
                    shown(&copy, &put("mine"));
                } else {
                    copy.server.on("/events", vec![replay(vec![], "11")]);
                    copy.core.catch_up().unwrap();
                }
                dropped(&copy, how);
                tables_fail(&copy);
                copy.server.on("/events", vec![replay(vec![], "11")]);
                sent(&copy, "12", &op, LATER);
                copy.server
                    .on("/events", vec![replay(vec![own("12", &op, LATER)], "12")]);
                copy.core.catch_up().unwrap();
                assert_eq!(state(&copy.core).as_deref(), Some("owed"));
                let mut kept = recovered(&copy, restored);
                for op in &mut kept {
                    op.as_object_mut().unwrap().remove("version");
                }
                assert_eq!(
                    kept, expected,
                    "{how}, {op}, after a write: {before}, restored to {restored:?}"
                );
            }
        }
    }
}

/// Takes `frames` from a log that shows the last event the copy took, and fills what is owed.
fn caught_up(copy: &Copy, frames: Vec<String>, live: &str) {
    copy.server.on("/events", vec![replay(frames, live)]);
    copy.core.catch_up().unwrap();
}

/// [`caught_up`], by a copy that names no last event for the server to compare, which lets nothing go.
fn caught_up_uncompared(copy: &Copy, frames: Vec<String>, live: &str) {
    {
        let conn = copy.core.conn().unwrap();
        let cursor = store::meta_get(&conn, store::META_EVENT_CURSOR).unwrap();
        store::set_cursor(&conn, &cursor.unwrap(), None).unwrap();
        store::restored::forget_anchor_alone(&conn).unwrap();
    }
    copy.server.on("/events", vec![stream(frames, live, false)]);
    copy.core.catch_up().unwrap();
}

fn own_put() -> String {
    own("11", &put("mine"), TEN)
}

#[test]
fn another_client_s_later_change_keeps_nothing_without_a_restore() {
    let theirs = |at: &str| {
        let row = json!({"id": R, "values": {"a": "theirs"}, "version": 3});
        changed("12", &batch("99"), at, row)
    };
    let deleted = changed("12", &batch("99"), LATER, json!({"id": R, "deleted": true}));
    let mut purge = ledger("item.purged");
    purge["listed"] = false.into();
    let purged = scripted::event("12", "item.purged", &purge.to_string());
    // Each change, whether the table is filled before it, and what the witness, a restore before this device's write, keeps after it.
    for (case, event, lists_then, filled_first, still_lost) in [
        (
            "a change while the table is owed",
            theirs(LATER),
            Some("theirs"),
            false,
            vec![put("mine")],
        ),
        (
            "a change once it is filled",
            theirs(LATER),
            Some("theirs"),
            true,
            vec![put("theirs")],
        ),
        (
            "a change made before this device's",
            theirs(BEFORE),
            Some("mine"),
            true,
            vec![put("mine")],
        ),
        (
            "a delete while the table is owed",
            deleted.clone(),
            None,
            false,
            vec![],
        ),
        ("a delete once it is filled", deleted, None, true, vec![]),
        ("a purge", purged, None, false, vec![]),
    ] {
        for restore in [false, true] {
            let copy = holding(Some("before"));
            shown(&copy, &put("mine"));
            dropped(&copy, "a failed read");
            assert_eq!(aside(&copy.core), ["mine"]);
            if filled_first {
                lists(&copy, Some("mine"));
                filled(&copy);
            } else {
                lists(&copy, lists_then);
            }
            caught_up_uncompared(&copy, vec![event.clone()], "12");
            if case == "a change made before this device's" {
                // The page a fill reads after the restore can bring the row back.
                assert_eq!(aside(&copy.core), ["mine"]);
                crate::tables::owe_table(&copy.core.conn().unwrap(), "n1", STEPS).unwrap();
            }
            if restore {
                assert_eq!(recovered(&copy, Some("before")), still_lost, "{case}");
            } else {
                filled(&copy);
                caught_up(&copy, vec![event.clone()], "12");
                assert_eq!(kept(&copy.core), [] as [Value; 0], "{case}");
                assert_eq!(aside(&copy.core), [] as [&str; 0], "{case}");
            }
        }
    }
}

#[test]
fn rows_set_aside_are_let_go_only_once_a_stream_proves_the_log_their_table_was_filled_from() {
    let copy = holding(Some("before"));
    shown(&copy, &put("mine"));
    dropped(&copy, "a failed read");
    lists(&copy, Some("mine"));
    // The stream proves the log, and the table is filled after it opened.
    caught_up(&copy, vec![own_put()], "11");
    assert_eq!(state(&copy.core).as_deref(), Some("whole"));
    assert_eq!(
        aside(&copy.core),
        ["mine"],
        "filled after the stream opened"
    );

    caught_up_uncompared(&copy, vec![own_put()], "11");
    assert_eq!(aside(&copy.core), ["mine"], "the stream compared nothing");

    let conn = copy.core.conn().unwrap();
    let opened = crate::restored_rows::aside::whole(&conn).unwrap();
    assert_eq!(opened.len(), 1);
    drop(conn);
    dropped(&copy, "a failed read");
    filled(&copy);
    crate::restored_rows::aside::let_go_proven(&copy.core.conn().unwrap(), &opened).unwrap();
    assert_eq!(
        aside(&copy.core),
        ["mine"],
        "owed and filled again since the stream opened"
    );

    store::set_cursor(&copy.core.conn().unwrap(), "11", Some(&printed("11"))).unwrap();
    caught_up(&copy, vec![own_put()], "11");
    assert_eq!(aside(&copy.core), [] as [&str; 0]);
    assert_eq!(
        store::count(&copy.core.conn().unwrap(), "aside_tables").unwrap(),
        0
    );
}

#[test]
fn a_catch_up_between_a_hydration_and_its_table_s_fill_keeps_the_rows_set_aside() {
    // The witness: the same catch-up over a table a fill has already owed.
    for how in ["a fill whose table failed", "a fill whose table waits"] {
        for restored in RESTORED {
            let copy = holding(Some("before"));
            shown(&copy, &put("mine"));
            dropped(&copy, how);
            caught_up(&copy, vec![], "11");
            assert_eq!(state(&copy.core).as_deref(), Some("owed"));
            assert_eq!(aside(&copy.core), ["mine"], "{how}");
            assert_eq!(
                recovered(&copy, restored),
                [put("mine")],
                "{how}, restored to {restored:?}"
            );
        }
    }
}

#[test]
fn a_table_the_server_answers_gone_has_its_rows_set_aside() {
    let unnamed = json!({
        "event_type": "rows.changed",
        "item": {"id": "n1"},
        "table": STEPS,
        "batch": batch("99"),
        "last_activity_at": LATER,
        "rows": [{"id": R}],
        "values_included": false,
        "event_fingerprint": printed("12"),
    });
    let unnamed = scripted::event("12", "rows.changed", &unnamed.to_string());
    let purged = |id: &str| {
        let mut purge: Value =
            serde_json::from_str(&scripted::item_payload("item.purged", id, LEDGER, 1)).unwrap();
        purge["listed"] = false.into();
        purge["event_fingerprint"] = printed("12").into();
        scripted::event("12", "item.purged", &purge.to_string())
    };
    let gone = || {
        vec![scripted::certified(scripted::refusal(
            404,
            "item_not_found",
        ))]
    };
    for (case, event) in [
        ("a read of the row an event names", Some(unnamed)),
        (
            "a read of the rows that name a purged item",
            Some(purged("n2")),
        ),
        ("the fill of a table that still holds its rows", None),
    ] {
        for (then, expected) in [
            ("restored", vec![put("mine")]),
            ("purged", vec![]),
            ("filled again", vec![]),
        ] {
            let copy = holding(Some("before"));
            shown(&copy, &put("mine"));
            copy.server.on(TABLES, gone());
            copy.server.on(ROWS, gone());
            let conn = copy.core.conn().unwrap();
            conn.execute(
                "INSERT INTO row_refs (item_id, name, row_id, target) VALUES ('n1', 'steps', ?1, 'n2')",
                [R],
            )
            .unwrap();
            match &event {
                Some(event) => {
                    drop(conn);
                    caught_up(&copy, vec![event.clone()], "12");
                }
                None => {
                    conn.execute("UPDATE item_tables SET state = 'owed'", [])
                        .unwrap();
                    drop(conn);
                    filled(&copy);
                }
            }
            assert_eq!(state(&copy.core), None, "{case}");
            assert_eq!(aside(&copy.core), ["mine"], "{case}");
            match then {
                "restored" => {
                    assert_eq!(recovered(&copy, Some("before")), expected, "{case}, {then}");
                }
                "purged" => {
                    caught_up(&copy, vec![purged("n1").replace("id: 12", "id: 13")], "13");
                    assert_eq!(aside(&copy.core), [] as [&str; 0], "{case}, {then}");
                    assert_eq!(kept(&copy.core), expected, "{case}, {then}");
                }
                _ => {
                    lists(&copy, Some("mine"));
                    filled(&copy);
                    caught_up(&copy, vec![], "12");
                    assert_eq!(aside(&copy.core), [] as [&str; 0], "{case}, {then}");
                    assert_eq!(kept(&copy.core), expected, "{case}, {then}");
                }
            }
        }
    }
}

#[test]
fn a_held_stream_lets_go_of_the_rows_set_aside() {
    let copy = holding(Some("before"));
    shown(&copy, &put("mine"));
    dropped(&copy, "a failed read");
    lists(&copy, Some("mine"));
    filled(&copy);
    copy.server
        .on("/events", vec![replay(vec![own_put()], "11")]);
    assert_eq!(aside(&copy.core), ["mine"]);
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let following = {
        let (core, stop) = (copy.core.clone(), stop.clone());
        std::thread::spawn(move || core.follow(&stop, false, |_| {}))
    };
    let until = std::time::Instant::now() + crate::table_fill_waits_tests::LONG;
    while !aside(&copy.core).is_empty() && std::time::Instant::now() < until {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    following.join().unwrap().unwrap();
    assert_eq!(aside(&copy.core), [] as [&str; 0]);
}

#[test]
fn rows_no_fill_will_bring_again_are_not_kept_for_good() {
    for why in ["online", "not held", "answers past thirty days"] {
        let copy = holding(Some("before"));
        shown(&copy, &put("mine"));
        dropped(&copy, "a failed read");
        tables_fail(&copy);
        let conn = copy.core.conn().unwrap();
        match why {
            "online" => conn.execute("UPDATE item_tables SET state = 'online'", []),
            "not held" => conn.execute("DELETE FROM table_choices", []),
            _ => conn.execute(
                "UPDATE row_receipts SET answered_at = ?1",
                [store::restored::shown_floor(store::now_millis()) - 1],
            ),
        }
        .unwrap();
        drop(conn);
        assert_eq!(aside(&copy.core), ["mine"]);
        caught_up(&copy, vec![], "11");
        assert_eq!(aside(&copy.core), [] as [&str; 0], "{why}");
    }
}

#[test]
fn a_folder_sets_no_rows_aside_and_another_instance_clears_them() {
    let copy = holding(Some("before"));
    shown(&copy, &put("mine"));
    let conn = copy.core.conn().unwrap();
    store::meta_set(&conn, crate::folder::settings_file::META_FOLDER, "f").unwrap();
    crate::tables::owe_table(&conn, "n1", STEPS).unwrap();
    store::meta_delete(&conn, crate::folder::settings_file::META_FOLDER).unwrap();
    drop(conn);
    assert_eq!(aside(&copy.core), [] as [&str; 0]);

    lists(&copy, Some("mine"));
    filled(&copy);
    dropped(&copy, "a failed read");
    assert_eq!(aside(&copy.core), ["mine"]);
    store::restored::forget_receipts(&copy.core.conn().unwrap()).unwrap();
    assert_eq!(aside(&copy.core), [] as [&str; 0]);
}

#[test]
fn a_row_read_again_from_a_restored_server_is_kept_as_this_device_left_it() {
    let copy = holding(Some("before"));
    shown(&copy, &put("mine"));
    lists(&copy, Some("before"));
    crate::tables::take_again(
        &copy.core,
        "n1",
        STEPS,
        &[R.into()],
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(recovered(&copy, Some("before")), [put("mine")]);
}

#[test]
fn a_row_no_event_showed_read_again_from_a_restored_server_is_kept_as_this_device_left_it() {
    let copy = holding(Some("before"));
    copy.server.on("/events", vec![replay(vec![], "10")]);
    sent(&copy, "11", &put("mine"), TEN);
    lists(&copy, Some("before"));
    crate::tables::take_again(
        &copy.core,
        "n1",
        STEPS,
        &[R.into()],
        &AtomicBool::new(false),
    )
    .unwrap();
    // No restore is found: only the write no event showed has the table compared.
    dropped(&copy, "a failed read");
    filled(&copy);
    assert_eq!(kept(&copy.core), [put("mine")]);
}

/// Records the answer to a write sent before, as a drain does.
fn answered(copy: &Copy, write: &crate::QueuedWrite, result: Value) {
    let conn = copy.core.conn().unwrap();
    let results = [result];
    if write.kind == crate::model::WriteKind::WriteRows {
        crate::row_writes::taken(
            &conn,
            "n1",
            STEPS,
            Some("later"),
            &[crate::row_writes::Taken {
                write,
                results: &results,
            }],
        )
        .unwrap();
    }
    crate::restored_rows::keep_receipts(&conn, write, "later", LATER, &results, false).unwrap();
    crate::restored_rows::fold(&conn, write, Some(LATER), &results).unwrap();
    store::record_verdict(
        &conn,
        &write.id,
        &store::Answered {
            verdict: crate::Verdict::Accepted,
            reason: None,
            answer: None,
            conflicted_copy_id: None,
        },
    )
    .unwrap();
}

fn in_flight(copy: &Copy, write: crate::QueuedWrite) -> crate::QueuedWrite {
    store::mark_sent(&copy.core.conn().unwrap(), &write.id).unwrap();
    write
}

#[test]
fn a_restored_server_s_answer_to_a_write_in_flight_keeps_the_column_an_earlier_write_set() {
    for found_first in [true, false] {
        let copy = holding(Some("before"));
        shown(&copy, &put("mine"));
        let patch = json!({"op": "patch", "id": R, "values": {"b": "later"}});
        let write = in_flight(&copy, copy.core.write_rows("n1", STEPS, &[patch]).unwrap());
        if found_first {
            copy.server.on("/events", vec![head("5")]);
            copy.core.catch_up().unwrap_err();
        } else {
            dropped(&copy, "a failed read");
        }
        let left = json!({"a": "before", "b": "later"});
        let print = crate::fingerprints::of_row(left.as_object().unwrap());
        answered(
            &copy,
            &write,
            json!({"id": R, "outcome": "patched", "version": 2, "fingerprint": print}),
        );
        assert_eq!(aside(&copy.core).is_empty(), found_first);
        lists(&copy, Some("before"));
        let mut events = vec![head("5"), replay(vec![], "5")];
        if !found_first {
            events.insert(0, head("5"));
        }
        copy.server.on("/events", events);
        hydrate(&copy.core).unwrap();
        copy.server.on(
            ROWS,
            vec![answer(json!({
                "data": [{"id": R, "values": left, "updated_at": LATER, "version": 2}],
                "next_cursor": null,
            }))],
        );
        filled(&copy);
        assert_eq!(
            kept(&copy.core),
            [json!({"op": "put", "id": R, "values": {"a": "mine", "b": "later"}})],
            "the restore was found first: {found_first}"
        );
    }
}

/// An answer to an undo that left the row at `value`, or removed it.
fn left_by_undo(value: Option<&str>) -> Value {
    let Some(value) = value else {
        return json!({"id": R, "outcome": "deleted", "version": null, "fingerprint": null, "values": null});
    };
    let values = json!({"a": value});
    let print = crate::fingerprints::of_row(values.as_object().unwrap());
    json!({"id": R, "outcome": "replaced", "version": 2, "fingerprint": print, "values": values})
}

/// Undoes the batch of the event `undone` and records the answer, which leaves the row at `value`, showing no event of it.
fn undone(copy: &Copy, cursor: &str, undone: &str, value: Option<&str>) {
    copy.core.undo_rows("n1", STEPS, &batch(undone)).unwrap();
    copy.server.on(
        &format!("/items/n1/tables/steps/batches/{}/undo", batch(undone)),
        vec![answer(json!({
            "batch": batch(cursor),
            "undoes": batch(undone),
            "last_activity_at": LATER,
            "results": [left_by_undo(value)],
        }))],
    );
    copy.core.drain().unwrap();
}

/// As [`undone`], at event `cursor`, and takes that event.
fn undo(copy: &Copy, cursor: &str, batch_of: &str, value: Option<&str>) {
    undone(copy, cursor, batch_of, value);
    let row = match value {
        Some(value) => json!({"id": R, "values": {"a": value}, "version": 2}),
        None => json!({"id": R, "deleted": true}),
    };
    let event = changed(cursor, &batch(cursor), LATER, row);
    caught_up_uncompared(copy, vec![event], cursor);
}

#[test]
fn undos_and_redos_newest_first_keep_what_a_table_never_dropped_keeps() {
    let delete = json!({"op": "delete", "id": R});
    // The row before this device's first write of it, which an undo of that write leaves.
    for first in [Some("before"), None] {
        // Each undo or redo: its event, that of the batch it undoes, and the row it leaves.
        let undos = [
            ("13", "12", Some("mine")),
            ("14", "11", first),
            ("15", "14", Some("mine")),
            ("16", "13", Some("later")),
        ];
        for done in 1..=undos.len() {
            let left = undos[done - 1].2;
            for restored in [Some("before"), Some("mine"), None] {
                let after = |table: &str, dropped_before_later: bool| {
                    let copy = holding(first);
                    shown(&copy, &put("mine"));
                    let drop_rows = |held: &str| {
                        if table == "never dropped" {
                            return;
                        }
                        dropped(&copy, "a failed read");
                        if table == "whole" {
                            lists(&copy, Some(held));
                            filled(&copy);
                            assert_eq!(state(&copy.core).as_deref(), Some("whole"));
                        } else {
                            tables_fail(&copy);
                        }
                    };
                    if dropped_before_later {
                        drop_rows("mine");
                    }
                    copy.server.on("/events", vec![stream(vec![], "11", false)]);
                    sent(&copy, "12", &put("later"), LATER);
                    let later = own("12", &put("later"), LATER);
                    caught_up_uncompared(&copy, vec![later], "12");
                    if !dropped_before_later {
                        drop_rows("later");
                    }
                    for (cursor, undone, value) in &undos[..done] {
                        undo(&copy, cursor, undone, *value);
                    }
                    let mut kept = recovered(&copy, restored);
                    for op in &mut kept {
                        op.as_object_mut().unwrap().remove("version");
                    }
                    kept
                };
                let expected = after("never dropped", false);
                match (left, restored) {
                    (left, restored) if left == restored => assert!(expected.is_empty()),
                    (Some(left), _) => assert_eq!(expected, [put(left)]),
                    (None, _) => assert_eq!(expected, std::slice::from_ref(&delete)),
                }
                for (table, dropped_before_later) in [("whole", true), ("owed", false)] {
                    assert_eq!(
                        after(table, dropped_before_later),
                        expected,
                        "{table}, from {first:?}, {done} undone, restored to {restored:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_batch_undone_and_redone_twice_keeps_what_a_table_never_dropped_keeps() {
    for table in ["never dropped", "whole", "owed"] {
        for restored in RESTORED {
            let copy = holding(Some("before"));
            shown(&copy, &put("mine"));
            if table != "never dropped" {
                dropped(&copy, "a failed read");
            }
            match table {
                "whole" => {
                    lists(&copy, Some("mine"));
                    filled(&copy);
                }
                "owed" => tables_fail(&copy),
                _ => {}
            }
            copy.server.on("/events", vec![stream(vec![], "11", false)]);
            for (cursor, batch_of, value) in [
                ("12", "11", "before"),
                ("13", "12", "mine"),
                ("14", "11", "before"),
                ("15", "12", "mine"),
            ] {
                undo(&copy, cursor, batch_of, Some(value));
            }
            assert_eq!(
                recovered(&copy, restored),
                [put("mine")],
                "{table}, restored to {restored:?}"
            );
        }
    }
}

#[test]
fn an_undo_that_removes_a_row_set_aside_keeps_nothing_without_a_restore() {
    for (how, restored, expected) in [
        ("an expiry", false, vec![]),
        ("a hydration", false, vec![]),
        // The witness, and the limit: no kept answer shows the row as the other client's batch left it.
        ("a hydration", true, vec![put("before")]),
    ] {
        let copy = holding(Some("before"));
        shown(&copy, &put("mine"));
        dropped(&copy, "a failed read");
        lists(&copy, Some("mine"));
        filled(&copy);
        copy.server.on("/events", vec![stream(vec![], "11", false)]);
        undone(&copy, "12", "11", Some("before"));
        // The batch that made the row is another client's.
        undone(&copy, "13", "9", None);
        let kept = if restored {
            recovered(&copy, Some("mine"))
        } else {
            if how == "an expiry" {
                dropped(&copy, how);
            }
            lists(&copy, None);
            copy.server.on(
                "/events",
                vec![head("13"), replay(vec![], "13"), replay(vec![], "13")],
            );
            hydrate(&copy.core).unwrap();
            filled(&copy);
            assert_eq!(state(&copy.core).as_deref(), Some("whole"));
            kept(&copy.core)
        };
        assert_eq!(kept, expected, "{how}, restored: {restored}");
    }
}

#[test]
fn an_undo_a_restored_server_answers_of_an_earlier_batch_keeps_the_later_row() {
    for (undone, value, restored) in [
        ("11", Some("before"), Some("before")),
        ("11", None, None),
        // A batch no kept answer names.
        ("9", Some("before"), Some("before")),
        ("9", None, None),
    ] {
        let copy = holding(Some("before"));
        shown(&copy, &put("mine"));
        copy.server.on("/events", vec![replay(vec![], "11")]);
        sent(&copy, "12", &put("later"), LATER);
        caught_up(&copy, vec![own("12", &put("later"), LATER)], "12");
        let older = in_flight(
            &copy,
            copy.core.undo_rows("n1", STEPS, &batch(undone)).unwrap(),
        );
        dropped(&copy, "a failed read");
        answered(&copy, &older, left_by_undo(value));
        assert_eq!(aside(&copy.core), ["later"]);
        assert_eq!(
            recovered(&copy, restored),
            [put("later")],
            "{undone}, {value:?}"
        );
    }
}

#[test]
fn an_undo_is_taken_where_the_row_stands_as_its_batch_left_it() {
    enum Did {
        Put(&'static str),
        Undo(&'static str, Option<&'static str>),
        Unchanged(&'static str),
    }
    use Did::{Put, Unchanged, Undo};
    // Each batch with what it did, and the row set aside after the last.
    for (case, batches, left) in [
        (
            "writes sent together",
            vec![
                ("a", Put("mine")),
                ("b", Put("one")),
                ("b", Put("later")),
                ("c", Undo("b", Some("mine"))),
                ("d", Undo("a", Some("before"))),
            ],
            "before",
        ),
        (
            "a batch that left the row as it found it",
            vec![
                ("a", Put("mine")),
                ("b", Put("other")),
                ("b", Put("mine")),
                ("-", Unchanged("b")),
                ("c", Undo("a", Some("before"))),
            ],
            "before",
        ),
        (
            "the witness, with that batch not undone",
            vec![
                ("a", Put("mine")),
                ("b", Put("other")),
                ("b", Put("mine")),
                ("c", Undo("a", Some("before"))),
            ],
            "mine",
        ),
        (
            "another client's change between two writes, put back",
            vec![
                ("a", Put("mine")),
                ("b", Put("later")),
                ("c", Undo("b", Some("theirs"))),
                ("d", Undo("a", Some("before"))),
            ],
            "theirs",
        ),
        (
            "a redo of an undo that was not taken",
            vec![
                ("a", Put("mine")),
                ("b", Undo("older", Some("before"))),
                ("c", Undo("b", Some("oldest"))),
            ],
            "mine",
        ),
    ] {
        let copy = holding(Some("before"));
        shown(&copy, &put("start"));
        dropped(&copy, "a failed read");
        let conn = copy.core.conn().unwrap();
        for (seq, (batch, did)) in batches.iter().enumerate() {
            let (kind, body, result) = match did {
                Put(value) => {
                    let mut result = left_by_undo(Some(value));
                    result.as_object_mut().unwrap().remove("values");
                    ("write_rows", json!({"operations": [put(value)]}), result)
                }
                Undo(undone, value) => {
                    ("undo_rows", json!({"batch": undone}), left_by_undo(*value))
                }
                Unchanged(undone) => (
                    "undo_rows",
                    json!({"batch": undone}),
                    json!({"id": R, "outcome": "unchanged"}),
                ),
            };
            let id = format!("w{seq}");
            conn.execute(
                "INSERT INTO queue (id, kind, item_id, row_table, idempotency_key, payload, sent, queued_at)
                 VALUES (?1, ?2, 'n1', 'steps', ?1, ?3, 1, 'at')",
                [&id, kind, &body.to_string()],
            )
            .unwrap();
            let write = store::queued_write(&conn, &id).unwrap().unwrap();
            let results = [result];
            if !matches!(did, Unchanged(_)) {
                crate::restored_rows::keep_receipts(&conn, &write, batch, LATER, &results, true)
                    .unwrap();
            }
            crate::restored_rows::fold(&conn, &write, Some(LATER), &results).unwrap();
        }
        drop(conn);
        assert_eq!(aside(&copy.core), [left], "{case}");
    }
}

#[test]
fn a_row_write_the_log_showed_is_not_compared_under_another_reach_after_a_read_that_ended() {
    let theirs = |cursor: &str, value: &str, at: &str| {
        let row = json!({"id": R, "values": {"a": value}, "version": 3});
        changed(cursor, &batch("99"), at, row)
    };
    let mut edited = ledger("item.updated");
    edited["event_fingerprint"] = printed("20").into();
    for (how, shows, expected) in [
        ("a refill", true, vec![]),
        ("an expiry", true, vec![]),
        // The witness: another client changed the row, so only the log shows the write.
        ("an expiry", false, vec![put("mine")]),
    ] {
        let copy = holding(Some("before"));
        caught_up(&copy, vec![theirs("11", "before", BEFORE)], "11");
        sent(&copy, "12", &put("mine"), TEN);
        let conn = copy.core.conn().unwrap();
        // Under the reach the copy was built under, only a write to an item or edge has the log read on.
        conn.execute(
            "INSERT INTO answer_receipts (write_id, subject, id, version, updated_at, removal,
                                          answered_at, seen, kind, body, base)
             VALUES ('w', 'item', 'n1', 1, ?1, 0, ?2, 0, 'update_item', '{}', 'unproven')",
            rusqlite::params![edited["item"]["updated_at"].as_str(), store::now_millis()],
        )
        .unwrap();
        match how {
            "a refill" => crate::reach::owe_refill(&conn).unwrap(),
            _ => crate::reach::expire(&conn).unwrap(),
        }
        drop(conn);
        lists(&copy, Some("theirs"));
        let mut logged = vec![
            theirs("13", "theirs", LATER),
            scripted::event("20", "item.updated", &edited.to_string()),
        ];
        if shows {
            logged.insert(0, own("12", &put("mine"), TEN));
        }
        copy.server
            .on("/events", vec![head("60"), replay(logged, "60")]);
        // Asked after the log and before the copy is replaced.
        copy.server.on(
            "/keys/current",
            vec![
                scripted::unnamed(503, "unavailable"),
                answer(json!({"type_permissions": {"core.note": "read", LEDGER: "read"}})),
            ],
        );
        hydrate(&copy.core).unwrap_err();
        let conn = copy.core.conn().unwrap();
        let read_to = store::log_position(&conn).unwrap().unwrap().reading().0;
        assert_eq!(read_to, "20");
        let elsewhere = "b".repeat(64);
        match store::refill(&conn).unwrap() {
            Some(mut owed) => {
                owed.reach = elsewhere;
                let owed = serde_json::to_string(&owed).unwrap();
                store::meta_set(&conn, store::META_REFILL, &owed).unwrap();
            }
            None => store::meta_set(&conn, "reach_built_under", &elsewhere).unwrap(),
        }
        drop(conn);
        copy.server
            .on("/events", vec![head("60"), replay(vec![], "60")]);
        hydrate(&copy.core).unwrap();
        filled(&copy);

        assert_eq!(kept(&copy.core), expected, "{how}, shown: {shows}");
    }
}

#[test]
fn a_changed_reach_lets_go_only_of_rows_no_restore_found_set_aside_to_compare() {
    let copy = holding(Some("mine"));
    let conn = copy.core.conn().unwrap();
    conn.execute_batch(
        "INSERT INTO held_tables (item_id, name, restored) VALUES ('n1', 'steps', 1), ('n1', 'notes', 0);
         INSERT INTO held_rows (item_id, name, id, body, updated_at)
           VALUES ('n1', 'steps', 'r', '{}', ''), ('n1', 'notes', 'r', '{}', '');",
    )
    .unwrap();
    crate::restored_rows::release_unproven(&conn).unwrap();
    let left = |from: &str| -> Vec<String> {
        conn.prepare(&format!("SELECT name FROM {from}"))
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    };
    assert_eq!(
        (left("held_rows"), left("held_tables")),
        (vec![STEPS.into()], vec![STEPS.into()])
    );
}
