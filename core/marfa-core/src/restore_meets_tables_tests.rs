use std::sync::atomic::AtomicBool;

use serde_json::{Value, json};

use crate::hydrate_refill_tests::{head, page, replay};
use crate::scripted::{self, Answer};
use crate::table_fill_waits_tests::{Copy, LEDGER, ROWS, STEPS, copy, slice};
use crate::{BlockedReason, Core, SliceTier, store};

const R: &str = "019a5b1e-7c41-7d2e-9f3a-000000000001";
const TABLES: &str = "/items/n1/tables";
const BEFORE: &str = "2026-11-19T09:00:00.000Z";
const TEN: &str = "2026-11-19T10:00:00.000Z";
const LATER: &str = "2026-11-19T11:00:00.000Z";

/// What the restored server holds of the row: none, or the one from before this device's write.
const RESTORED: [Option<&str>; 2] = [Some("before"), None];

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
            caught_up(&copy, vec![event.clone()], "12");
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

    caught_up(&copy, vec![], "11");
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

    caught_up(&copy, vec![own_put()], "11");
    assert_eq!(aside(&copy.core), [] as [&str; 0]);
    assert_eq!(
        store::count(&copy.core.conn().unwrap(), "aside_tables").unwrap(),
        0
    );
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

#[test]
fn an_undo_answered_while_the_table_is_owed_replaces_only_the_write_it_undoes() {
    let last = batch("11");
    for (undone, outcome, values, restored, expected) in [
        (
            &last,
            "replaced",
            Some("undone"),
            Some("before"),
            vec![put("undone")],
        ),
        (&last, "replaced", Some("undone"), None, vec![put("undone")]),
        (&last, "deleted", None, None, vec![]),
        // Only a server restored to before the last write undoes an earlier one.
        (
            &batch("9"),
            "replaced",
            Some("before"),
            Some("before"),
            vec![put("mine")],
        ),
    ] {
        let copy = holding(Some("before"));
        shown(&copy, &put("mine"));
        let undo = in_flight(&copy, copy.core.undo_rows("n1", STEPS, undone).unwrap());
        dropped(&copy, "a failed read");
        let mut result = json!({"id": R, "outcome": outcome});
        if let Some(value) = values {
            let values = json!({"a": value});
            result["fingerprint"] = crate::fingerprints::of_row(values.as_object().unwrap()).into();
            result["values"] = values;
        }
        answered(&copy, &undo, result);
        assert_eq!(recovered(&copy, restored), expected, "{undone}, {outcome}");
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
