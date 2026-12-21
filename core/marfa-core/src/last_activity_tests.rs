use serde_json::{Value, json};

use crate::scripted::{self, Answer, Then};
use crate::table_fill_waits_tests::{Copy, LEDGER, ROWS, STEPS, copy, events};
use crate::{Core, store};

const HELD: &str = "2026-01-01T00:00:00Z";

fn answer(body: Value) -> Answer {
    scripted::certified(scripted::json(200, &body.to_string()))
}

fn row_id(at: usize) -> String {
    format!("019a5b1e-7c41-7d2e-9f3a-{at:012}")
}

fn from_now(hours: i64) -> String {
    marfa_rules::time::written(store::now_millis() + hours * 3_600_000)
}

fn last_activity(core: &Core, id: &str) -> String {
    core.get(id).unwrap().unwrap().last_activity_at
}

fn named(core: &Core, cursor: &str) -> Vec<String> {
    let changes = core.changes_since(Some(cursor), 100).unwrap();
    assert!(!changes.everything);
    changes.items
}

fn cursor(core: &Core) -> String {
    core.changes_since(None, 100).unwrap().cursor
}

fn holding() -> Copy {
    let copy = copy();
    copy.server.on(
        "/items/n1/tables",
        vec![answer(
            json!({"data": [{"name": STEPS, "row_count": 1, "bytes": 20}], "next_cursor": null}),
        )],
    );
    copy.server.on(
        ROWS,
        vec![answer(json!({
            "data": [{"id": row_id(1), "values": {"a": "x"}, "updated_at": HELD, "version": 1}],
            "next_cursor": null,
        }))],
    );
    copy.core.hold_table(LEDGER, STEPS).unwrap();
    copy.server.on("/events", vec![events("10", &[], held())]);
    copy
}

fn held() -> Then {
    Then::Hold {
        keepalive: Some(std::time::Duration::from_millis(5)),
        lasting: None,
    }
}

fn rows_event(cursor: &str, item: &str, table: &str, at: &str) -> String {
    let payload = json!({
        "event_type": "rows.changed",
        "item": {"id": item},
        "table": table,
        "batch": format!("019a5b1e-9c33-7e5f-8a6b-{:0>12}", cursor),
        "last_activity_at": at,
        "rows": [{"id": row_id(1), "values": {"a": cursor}, "version": 2}],
    });
    scripted::event(cursor, "rows.changed", &payload.to_string())
}

fn stream_of(from: &str, frames: Vec<String>, live: &str) -> Answer {
    let mut all = vec![scripted::copy_marker("stream_cursor", from)];
    all.extend(frames);
    all.push(scripted::copy_marker("stream_live", live));
    scripted::stream(all, held())
}

fn taken(batch: &str, at: &str, id: &str, version: i64) -> Answer {
    answer(json!({
        "batch": batch,
        "last_activity_at": at,
        "results": [{"id": id, "outcome": "patched", "version": version, "previous_version": version - 1}],
    }))
}

#[test]
fn an_item_with_no_row_changed_holds_its_own_last_change() {
    let copy = holding();
    let item = copy.core.get("n1").unwrap().unwrap();
    assert_eq!(item.last_activity_at, item.updated_at);
}

#[test]
fn a_row_write_moves_last_activity_at_at_once_and_its_answer_moves_it_on_never_back() {
    let copy = holding();
    let before = cursor(&copy.core);
    let written = copy
        .core
        .write_rows(
            "n1",
            STEPS,
            &[json!({"op": "patch", "id": row_id(1), "values": {"a": "mine"}})],
        )
        .unwrap();
    assert_eq!(
        last_activity(&copy.core, "n1"),
        written.queued_at,
        "a row this device wrote did not move the item before the server answered"
    );
    assert!(named(&copy.core, &before).contains(&"n1".to_string()));

    let later = from_now(1);
    copy.server.on(
        ROWS,
        vec![taken(
            "019a5b1e-7c41-7d2e-9f3a-0000000000b1",
            &later,
            &row_id(1),
            2,
        )],
    );
    let answered = cursor(&copy.core);
    copy.core.drain().unwrap();
    assert_eq!(last_activity(&copy.core, "n1"), later);
    assert!(named(&copy.core, &answered).contains(&"n1".to_string()));

    copy.core
        .write_rows(
            "n1",
            STEPS,
            &[json!({"op": "patch", "id": row_id(1), "values": {"a": "again"}})],
        )
        .unwrap();
    copy.server.on(
        ROWS,
        vec![taken(
            "019a5b1e-7c41-7d2e-9f3a-0000000000b2",
            "2026-01-02T00:00:00.000Z",
            &row_id(1),
            3,
        )],
    );
    copy.core.drain().unwrap();
    assert_eq!(
        last_activity(&copy.core, "n1"),
        later,
        "an answer older than the time held moved it back"
    );
}

#[test]
fn an_undo_answer_moves_last_activity_at() {
    let copy = holding();
    let batch = "019a5b1e-7c41-7d2e-9f3a-0000000000b1";
    copy.core.undo_rows("n1", STEPS, batch).unwrap();
    assert_eq!(
        last_activity(&copy.core, "n1"),
        HELD,
        "an undo lays nothing, so the copy cannot know the time until the server answers"
    );
    let later = from_now(1);
    copy.server.on(
        &format!("/items/n1/tables/{STEPS}/batches/{batch}/undo"),
        vec![answer(json!({
            "batch": "019a5b1e-7c41-7d2e-9f3a-0000000000b2",
            "undoes": batch,
            "last_activity_at": later,
            "results": [{"id": row_id(1), "outcome": "replaced", "version": 2}],
        }))],
    );
    let before = cursor(&copy.core);
    copy.core.drain().unwrap();
    assert_eq!(last_activity(&copy.core, "n1"), later);
    assert!(named(&copy.core, &before).contains(&"n1".to_string()));
}

#[test]
fn a_rows_event_moves_last_activity_at_forward_only_for_an_item_the_copy_holds() {
    let copy = holding();
    let later = from_now(1);
    let earlier = "2026-01-02T00:00:00Z";
    copy.server.on(
        "/events",
        vec![stream_of(
            "10",
            vec![rows_event("11", "n1", STEPS, &later)],
            "11",
        )],
    );
    let before = cursor(&copy.core);
    copy.core.catch_up().unwrap();
    assert_eq!(last_activity(&copy.core, "n1"), later);
    assert!(
        named(&copy.core, &before).contains(&"n1".to_string()),
        "a live list was not told the item moved"
    );

    copy.server.on(
        "/events",
        vec![stream_of(
            "11",
            vec![
                rows_event("12", "n1", STEPS, earlier),
                rows_event("13", "elsewhere", STEPS, &from_now(2)),
            ],
            "13",
        )],
    );
    let between = cursor(&copy.core);
    copy.core.catch_up().unwrap();
    assert_eq!(
        last_activity(&copy.core, "n1"),
        later,
        "an event older than the time held moved it back"
    );
    assert!(!named(&copy.core, &between).contains(&"n1".to_string()));
    assert!(copy.core.get("elsewhere").unwrap().is_none());
}

#[test]
fn a_rows_event_for_a_table_the_copy_does_not_hold_still_moves_the_item() {
    let copy = holding();
    let later = from_now(1);
    copy.server.on(
        "/events",
        vec![stream_of(
            "10",
            vec![rows_event("11", "n1", "notes", &later)],
            "11",
        )],
    );
    copy.core.catch_up().unwrap();
    assert_eq!(last_activity(&copy.core, "n1"), later);
}

#[test]
fn an_item_event_carries_the_servers_last_activity_at_into_the_copy() {
    let copy = holding();
    let later = from_now(1);
    let mut payload: Value =
        serde_json::from_str(&scripted::item_payload("item.updated", "n1", LEDGER, 2)).unwrap();
    payload["item"]["last_activity_at"] = later.clone().into();
    payload["listed"] = true.into();
    copy.server.on(
        "/events",
        vec![stream_of(
            "10",
            vec![scripted::event("11", "item.updated", &payload.to_string())],
            "11",
        )],
    );
    copy.core.catch_up().unwrap();
    let item = copy.core.get("n1").unwrap().unwrap();
    assert_eq!((item.version, item.last_activity_at), (2, later));
}

#[test]
fn an_item_event_keeps_the_time_of_a_row_write_still_waiting() {
    let copy = holding();
    let written = copy
        .core
        .write_rows(
            "n1",
            STEPS,
            &[json!({"op": "patch", "id": row_id(1), "values": {"a": "mine"}})],
        )
        .unwrap();
    let mut payload: Value =
        serde_json::from_str(&scripted::item_payload("item.updated", "n1", LEDGER, 2)).unwrap();
    payload["item"]["last_activity_at"] = "2026-01-02T00:00:00.000Z".into();
    payload["listed"] = true.into();
    copy.server.on(
        "/events",
        vec![stream_of(
            "10",
            vec![scripted::event("11", "item.updated", &payload.to_string())],
            "11",
        )],
    );
    copy.core.catch_up().unwrap();
    let item = copy.core.get("n1").unwrap().unwrap();
    assert_eq!(
        (item.version, item.last_activity_at),
        (2, written.queued_at),
        "the server's item, laid again, dropped the time of a row write it has not answered"
    );
}

const NOTES_ROWS: &str = "/items/n1/tables/notes/rows";

fn patch(table: &str, value: &str) -> Vec<Value> {
    let id = if table == STEPS { row_id(1) } else { row_id(2) };
    vec![json!({"op": "patch", "id": id, "values": {"a": value}})]
}

fn item_answer(version: i64, at: &str) -> Answer {
    let payload: Value = serde_json::from_str(&scripted::item_payload(
        "item.updated",
        "n1",
        LEDGER,
        version,
    ))
    .unwrap();
    let mut item = payload["item"].clone();
    item["last_activity_at"] = at.into();
    answer(json!({"item": item, "metadata": {"tags": []}, "listed": true}))
}

fn to_feed() -> crate::Edit {
    crate::Edit {
        base_version: Some(1),
        tier: Some(crate::Tier::Feed),
        ..crate::Edit::default()
    }
}

#[test]
fn a_refused_row_write_gives_back_the_servers_last_activity_at_and_its_discard_keeps_it() {
    let copy = holding();
    let written = copy
        .core
        .write_rows("n1", STEPS, &patch(STEPS, "mine"))
        .unwrap();
    assert_eq!(last_activity(&copy.core, "n1"), written.queued_at);
    copy.server.on(
        ROWS,
        vec![scripted::certified(scripted::refusal(
            422,
            "validation_failed",
        ))],
    );
    let before = cursor(&copy.core);
    copy.core.drain().unwrap();
    assert_eq!(
        last_activity(&copy.core, "n1"),
        HELD,
        "a refused row write kept its queued time"
    );
    assert!(named(&copy.core, &before).contains(&"n1".to_string()));
    assert!(copy.core.discard(&written.id).unwrap());
    assert_eq!(last_activity(&copy.core, "n1"), HELD);
}

#[test]
fn a_blocked_row_write_keeps_its_time_and_once_released_and_answered_shows_the_servers() {
    let copy = holding();
    let written = copy
        .core
        .write_rows("n1", STEPS, &patch(STEPS, "mine"))
        .unwrap();
    copy.server.on(
        ROWS,
        vec![scripted::certified(scripted::refusal(401, "unauthorized"))],
    );
    copy.core.drain().unwrap();
    let row = copy
        .core
        .queue()
        .unwrap()
        .into_iter()
        .find(|row| row.id == written.id)
        .unwrap();
    assert_eq!(row.verdict, Some(crate::model::Verdict::Blocked), "{row:?}");
    assert_eq!(last_activity(&copy.core, "n1"), written.queued_at);
    assert!(copy.core.release(&written.id).unwrap());
    assert_eq!(last_activity(&copy.core, "n1"), written.queued_at);
    let earlier = from_now(-1);
    copy.server.on(
        ROWS,
        vec![taken(
            "019a5b1e-7c41-7d2e-9f3a-0000000000b1",
            &earlier,
            &row_id(1),
            2,
        )],
    );
    copy.core.drain().unwrap();
    assert_eq!(last_activity(&copy.core, "n1"), earlier);
}

#[test]
fn a_row_write_answered_with_a_time_before_the_device_clock_shows_the_servers_time() {
    let copy = holding();
    let written = copy
        .core
        .write_rows("n1", STEPS, &patch(STEPS, "mine"))
        .unwrap();
    let earlier = from_now(-1);
    assert!(earlier < written.queued_at);
    copy.server.on(
        ROWS,
        vec![taken(
            "019a5b1e-7c41-7d2e-9f3a-0000000000b1",
            &earlier,
            &row_id(1),
            2,
        )],
    );
    copy.core.drain().unwrap();
    assert_eq!(
        last_activity(&copy.core, "n1"),
        earlier,
        "with nothing waiting, the copy kept the device's time over the server's"
    );
}

#[test]
fn a_server_time_later_than_a_waiting_row_write_shows_at_once() {
    let copy = holding();
    let written = copy
        .core
        .write_rows("n1", STEPS, &patch(STEPS, "mine"))
        .unwrap();
    let later = from_now(1);
    copy.server.on(
        "/events",
        vec![stream_of(
            "10",
            vec![rows_event("11", "n1", "notes", &later)],
            "11",
        )],
    );
    copy.core.catch_up().unwrap();
    assert!(written.queued_at < later);
    assert_eq!(last_activity(&copy.core, "n1"), later);
    copy.server
        .on("/events", vec![stream_of("11", Vec::new(), "11")]);
    let answered = from_now(2);
    copy.server.on(
        ROWS,
        vec![taken(
            "019a5b1e-7c41-7d2e-9f3a-0000000000b1",
            &answered,
            &row_id(1),
            2,
        )],
    );
    copy.core.drain().unwrap();
    assert_eq!(last_activity(&copy.core, "n1"), answered);
}

#[test]
fn of_two_waiting_row_writes_the_one_still_waiting_keeps_its_time() {
    let copy = holding();
    copy.core
        .write_rows("n1", STEPS, &patch(STEPS, "first"))
        .unwrap();
    let second = copy
        .core
        .write_rows("n1", "notes", &patch("notes", "second"))
        .unwrap();
    let earlier = from_now(-2);
    copy.server.on(
        ROWS,
        vec![taken(
            "019a5b1e-7c41-7d2e-9f3a-0000000000b1",
            &earlier,
            &row_id(1),
            2,
        )],
    );
    copy.server.on(
        NOTES_ROWS,
        vec![scripted::certified(scripted::refusal(503, "unavailable"))],
    );
    copy.core.drain().unwrap();
    assert_eq!(
        last_activity(&copy.core, "n1"),
        second.queued_at,
        "the answer to one row write dropped the time of another still waiting"
    );
    let last = from_now(-1);
    copy.server.on(
        NOTES_ROWS,
        vec![taken(
            "019a5b1e-7c41-7d2e-9f3a-0000000000b2",
            &last,
            &row_id(2),
            2,
        )],
    );
    copy.core.drain().unwrap();
    assert_eq!(last_activity(&copy.core, "n1"), last);
}

#[test]
fn an_item_write_shows_its_time_while_waiting_and_the_servers_once_answered() {
    let copy = holding();
    let written = copy.core.update_item("n1", &to_feed()).unwrap();
    assert_eq!(last_activity(&copy.core, "n1"), written.queued_at);
    let earlier = from_now(-1);
    copy.server.on("/items/n1", vec![item_answer(2, &earlier)]);
    copy.core.drain().unwrap();
    let item = copy.core.get("n1").unwrap().unwrap();
    assert_eq!((item.version, item.last_activity_at), (2, earlier));
}

#[test]
fn an_item_write_and_a_row_write_waiting_together_show_the_later_until_both_are_answered() {
    let copy = holding();
    copy.core.update_item("n1", &to_feed()).unwrap();
    let rows = copy
        .core
        .write_rows("n1", STEPS, &patch(STEPS, "mine"))
        .unwrap();
    assert_eq!(last_activity(&copy.core, "n1"), rows.queued_at);
    copy.server
        .on("/items/n1", vec![item_answer(2, &from_now(-2))]);
    copy.server.on(
        ROWS,
        vec![scripted::certified(scripted::refusal(503, "unavailable"))],
    );
    copy.core.drain().unwrap();
    assert_eq!(
        last_activity(&copy.core, "n1"),
        rows.queued_at,
        "the item write's answer dropped the time of a row write still waiting"
    );
    {
        let conn = copy.core.conn().unwrap();
        let beneath = store::beneath_item(&conn, "n1").unwrap();
        assert!(
            beneath.is_none_or(|held| held.last_activity_at != rows.queued_at),
            "beneath holds the device's time, not the server's"
        );
    }
    let last = from_now(-1);
    copy.server.on(
        ROWS,
        vec![taken(
            "019a5b1e-7c41-7d2e-9f3a-0000000000b1",
            &last,
            &row_id(1),
            2,
        )],
    );
    copy.core.drain().unwrap();
    assert_eq!(last_activity(&copy.core, "n1"), last);
}

#[test]
fn beneath_an_item_write_the_copy_holds_the_servers_last_activity_at() {
    let copy = holding();
    copy.core
        .write_rows("n1", STEPS, &patch(STEPS, "mine"))
        .unwrap();
    copy.core.update_item("n1", &to_feed()).unwrap();
    let conn = copy.core.conn().unwrap();
    let beneath = store::beneath_item(&conn, "n1").unwrap().unwrap();
    assert_eq!(beneath.last_activity_at, HELD);
}

#[test]
fn a_server_item_at_the_same_version_never_moves_last_activity_at_back() {
    let copy = holding();
    let later = from_now(1);
    let mut payload: Value =
        serde_json::from_str(&scripted::item_payload("item.updated", "n1", LEDGER, 1)).unwrap();
    payload["listed"] = true.into();
    copy.server.on(
        "/events",
        vec![stream_of(
            "10",
            vec![
                rows_event("11", "n1", STEPS, &later),
                scripted::event("12", "item.updated", &payload.to_string()),
            ],
            "12",
        )],
    );
    copy.core.catch_up().unwrap();
    assert_eq!(
        last_activity(&copy.core, "n1"),
        later,
        "an item read at the version held moved the time back"
    );
}
