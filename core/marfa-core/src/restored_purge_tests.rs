use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use serde_json::{Value, json};

use crate::scripted::{self, Answer, Scripted, Then};
use crate::stop_tests::{copy, holding_a_catalog};
use crate::{Core, SliceTier, WriteKind, store};

const HELD_AT: &str = "2026-01-01T00:00:00Z";

fn row(id: &str, version: i64) -> Value {
    let payload: Value = serde_json::from_str(&scripted::item_payload(
        "item.updated",
        id,
        "core.note",
        version,
    ))
    .unwrap();
    json!({"item": payload["item"], "metadata": payload["metadata"], "listed": true})
}

fn put(core: &Core, rows: &[Value]) {
    let conn = core.conn().unwrap();
    let catalog = crate::catalog::load(&conn).unwrap();
    for row in rows {
        let item: crate::wire::WireItem = serde_json::from_value(row["item"].clone()).unwrap();
        crate::reach::set_listed(&conn, &item.id, true).unwrap();
        store::put_server_item(&conn, &item, Some(&[]), &catalog).unwrap();
    }
}

fn unseen_edit(core: &Core, id: &str, version: i64) {
    unseen_write(core, id, version, WriteKind::UpdateItem);
}

// Replaces any receipt of `id` with this device's unseen `kind` answered at `version`.
fn unseen_write(core: &Core, id: &str, version: i64, kind: WriteKind) {
    let removal = kind == WriteKind::DeleteItem;
    let print = (!removal).then(|| core.get(id).unwrap().unwrap().fingerprint().unwrap());
    let conn = core.conn().unwrap();
    conn.execute("DELETE FROM answer_receipts WHERE id = ?1", [id])
        .unwrap();
    conn.execute(
        "INSERT INTO answer_receipts
           (write_id, subject, id, version, updated_at, removal, answered_at, seen,
            fingerprint, kind, base)
         VALUES (?1, 'item', ?2, ?3, ?4, ?5, ?6, 0, ?7, ?8, 'unproven')",
        rusqlite::params![
            format!("w-{id}"),
            id,
            version,
            HELD_AT,
            removal,
            store::now_millis() - 1_000,
            print,
            kind.as_str()
        ],
    )
    .unwrap();
}

fn purged_as(cursor: &str, id: &str, version: i64, updated_at: &str, created_at: &str) -> String {
    let mut payload: Value = serde_json::from_str(&scripted::item_payload(
        "item.purged",
        id,
        "core.note",
        version,
    ))
    .unwrap();
    payload["item"]["state"] = "trashed".into();
    payload["item"]["updated_at"] = updated_at.into();
    payload["item"]["created_at"] = created_at.into();
    payload["listed"] = true.into();
    scripted::event(cursor, "item.purged", &payload.to_string())
}

fn purged_at(cursor: &str, id: &str, version: i64, updated_at: &str) -> String {
    purged_as(cursor, id, version, updated_at, "2026-01-01T00:00:00Z")
}

fn purged(cursor: &str, id: &str, version: i64) -> String {
    purged_at(cursor, id, version, "2026-01-02T00:00:00Z")
}

fn last_taken() -> String {
    scripted::item_payload("item.updated", "other", "core.note", 1)
}

// The last event the copy took, at its cursor.
fn anchor_event() -> String {
    scripted::event("10", "item.updated", &last_taken())
}

fn another_at_the_anchor() -> String {
    scripted::event(
        "10",
        "item.updated",
        &scripted::item_payload("item.updated", "elsewhere", "core.note", 1),
    )
}

// The log from the event before the copy's cursor, as a read that checks the anchor sees it.
fn log(events: Vec<String>, live: &str) -> Answer {
    let mut frames = vec![scripted::copy_marker("stream_cursor", live), anchor_event()];
    frames.extend(events);
    frames.push(scripted::copy_marker("stream_live", live));
    scripted::stream(frames, Then::End)
}

// What a hydration reads of the log up to its head before it fills: nothing since the copy's last event.
fn anchored(live: &str) -> Answer {
    log(vec![], live)
}

fn page(rows: Vec<Value>) -> Answer {
    let body = json!({"data": rows, "next_cursor": null});
    scripted::certified(scripted::json(200, &body.to_string()))
}

fn head(cursor: &str) -> Answer {
    scripted::stream(
        vec![scripted::copy_marker("stream_cursor", cursor)],
        Then::End,
    )
}

fn replay(events: Vec<String>, live: &str) -> Answer {
    let mut frames = vec![scripted::copy_marker("stream_cursor", live)];
    frames.extend(events);
    frames.push(scripted::copy_marker("stream_live", live));
    scripted::stream(frames, Then::End)
}

fn aged_out(oldest: &str) -> Answer {
    scripted::stream(
        vec![format!(
            "event: catchup_too_old\ndata: {{\"event_type\":\"catchup_too_old\",\"min_retained_id\":\"{oldest}\"}}\n\n"
        )],
        Then::End,
    )
}

fn hydrate(core: &Core) -> crate::Result<crate::HydrateReport> {
    core.hydrate_until(
        &["core.note".into()],
        SliceTier::Library,
        &[],
        &AtomicBool::new(false),
    )
}

fn gone(server: &Scripted, id: &str) {
    server.on(
        &format!("/items/{id}"),
        vec![scripted::certified(scripted::refusal(
            404,
            "item_not_found",
        ))],
    );
}

fn kept(core: &Core) -> Vec<(WriteKind, String, Option<String>)> {
    core.queue()
        .unwrap()
        .into_iter()
        .map(|row| {
            (
                row.kind,
                row.item_id.clone().unwrap_or_default(),
                row.reason.clone(),
            )
        })
        .collect()
}

fn kept_create(id: &str) -> (WriteKind, String, Option<String>) {
    (
        WriteKind::CreateItem,
        id.to_string(),
        Some("server_restored".to_string()),
    )
}

fn asked_from(server: &Scripted) -> Vec<Option<String>> {
    server
        .seen("/events")
        .into_iter()
        .map(|seen| seen.last_event_id)
        .collect()
}

fn edited(server: &Scripted, ids: &[&str]) -> Arc<Core> {
    let core = copy(server);
    holding_a_catalog(&core);
    {
        let conn = core.conn().unwrap();
        let payload: crate::wire::EventPayload = serde_json::from_str(&last_taken()).unwrap();
        store::restored::set_anchor(
            &conn,
            "10",
            &store::restored::event_print("item.updated", &payload),
        )
        .unwrap();
    }
    let mut rows: Vec<Value> = ids.iter().map(|id| row(id, 2)).collect();
    rows.push(row("other", 1));
    put(&core, &rows);
    for id in ids {
        unseen_edit(&core, id, 2);
    }
    core
}

fn owing_a_refill(server: &Scripted, ids: &[&str]) -> Arc<Core> {
    let core = edited(server, ids);
    crate::reach::owe_refill(&core.conn().unwrap()).unwrap();
    for id in ids {
        gone(server, id);
    }
    server.on("/items", vec![page(vec![row("other", 1)])]);
    core
}

fn hydrating(server: &Scripted, ids: &[&str]) -> Arc<Core> {
    let core = edited(server, ids);
    for id in ids {
        gone(server, id);
    }
    server.on("/items", vec![page(vec![row("other", 1)])]);
    core
}

fn checking(core: &Core) -> Option<String> {
    store::meta_get(&core.conn().unwrap(), "restore_check_log").unwrap()
}

fn held(core: &Core) -> usize {
    store::restored::held_back(&core.conn().unwrap())
        .unwrap()
        .0
        .len()
}

fn ended_for_its_credential() -> String {
    "event: stream_incomplete\ndata: {\"event_type\":\"stream_incomplete\",\"reason\":\"credential_ended\"}\n\n".to_string()
}

#[test]
fn a_catch_up_that_reads_the_purge_lets_the_item_go() {
    let server = Scripted::start();
    let core = edited(&server, &["purged"]);
    gone(&server, "purged");
    server.on(
        "/events",
        vec![replay(vec![purged("20", "purged", 2)], "20")],
    );

    core.catch_up().unwrap();

    assert_eq!(core.get("purged").unwrap(), None);
    assert!(kept(&core).is_empty(), "{:?}", kept(&core));
    assert!(server.seen("/items/purged").is_empty());
}

#[test]
fn a_catch_up_lets_go_of_an_item_purged_at_a_time_before_its_edit() {
    let server = Scripted::start();
    let core = edited(&server, &["purged"]);
    gone(&server, "purged");
    // The server's clock stepped back between this device's edit and the purge.
    server.on(
        "/events",
        vec![replay(
            vec![purged_at("20", "purged", 2, "2025-12-31T23:59:59Z")],
            "20",
        )],
    );

    core.catch_up().unwrap();

    assert_eq!(core.get("purged").unwrap(), None);
    assert!(kept(&core).is_empty(), "{:?}", kept(&core));
    assert!(server.seen("/items/purged").is_empty());
}

#[test]
fn a_catch_up_reads_an_item_made_again_after_the_purge_its_stream_carries() {
    let server = Scripted::start();
    let core = edited(&server, &["purged"]);
    gone(&server, "purged");
    server.on(
        "/events",
        vec![replay(
            vec![purged_as(
                "20",
                "purged",
                7,
                "2026-01-02T00:00:00Z",
                "2025-12-01T00:00:00Z",
            )],
            "20",
        )],
    );

    let error = core.catch_up().unwrap_err();

    assert!(
        matches!(error, crate::CoreError::CopyExpired { .. }),
        "{error:?}"
    );
    assert_eq!(server.seen("/items/purged").len(), 1);
}

#[test]
fn a_catch_up_whose_stream_withholds_the_purge_expires_the_copy() {
    let server = Scripted::start();
    let core = edited(&server, &["purged"]);
    gone(&server, "purged");
    server.on("/events", vec![replay(vec![], "10")]);

    let error = core.catch_up().unwrap_err();

    assert!(
        matches!(error, crate::CoreError::CopyExpired { .. }),
        "{error:?}"
    );
}

// The copy let go of the row after its read-back, as of an item outside its slice, before an event showed the write.
fn no_longer_held(server: &Scripted) -> Arc<Core> {
    let core = edited(server, &["purged"]);
    store::forget_item(&core.conn().unwrap(), "purged").unwrap();
    gone(server, "purged");
    core
}

#[test]
fn a_catch_up_lets_go_of_a_write_to_an_item_it_no_longer_holds_where_its_stream_carries_the_purge()
{
    let server = Scripted::start();
    let core = no_longer_held(&server);
    server.on(
        "/events",
        vec![replay(vec![purged("20", "purged", 2)], "20")],
    );

    core.catch_up().unwrap();

    assert!(server.seen("/items/purged").is_empty());
}

// The witness: with no purge in the stream, the same copy reads the item and expires.
#[test]
fn a_catch_up_reads_a_write_to_an_item_it_no_longer_holds_where_its_stream_withholds_the_purge() {
    let server = Scripted::start();
    let core = no_longer_held(&server);
    server.on("/events", vec![replay(vec![], "20")]);

    let error = core.catch_up().unwrap_err();

    assert!(
        matches!(error, crate::CoreError::CopyExpired { .. }),
        "{error:?}"
    );
    assert_eq!(server.seen("/items/purged").len(), 1);
}

#[test]
fn a_refill_lets_go_of_an_item_the_log_since_the_copy_s_cursor_shows_purged() {
    let server = Scripted::start();
    let core = owing_a_refill(&server, &["purged"]);
    server.on(
        "/events",
        vec![
            head("60"),
            log(
                vec![
                    scripted::event(
                        "15",
                        "item.updated",
                        &scripted::item_payload("item.updated", "other", "core.note", 2),
                    ),
                    purged("20", "purged", 2),
                ],
                "60",
            ),
            replay(vec![], "60"),
        ],
    );

    hydrate(&core).unwrap();

    assert!(kept(&core).is_empty(), "{:?}", kept(&core));
    assert_eq!(core.get("purged").unwrap(), None);
    assert_eq!(
        asked_from(&server)[1..],
        [Some("9".to_string()), Some("60".to_string())]
    );
    assert_eq!(held(&core), 0);
    assert_eq!(checking(&core), None);
}

#[test]
fn a_refill_lets_go_of_an_item_purged_at_a_time_before_its_edit() {
    let server = Scripted::start();
    let core = owing_a_refill(&server, &["purged"]);
    server.on(
        "/events",
        vec![
            head("60"),
            anchored("60"),
            replay(vec![], "60"),
            log(
                vec![purged_at("80", "purged", 2, "2025-12-31T23:59:59Z")],
                "90",
            ),
        ],
    );

    hydrate(&core).unwrap();

    assert!(kept(&core).is_empty(), "{:?}", kept(&core));
}

// The witness for the refills that keep nothing: with no purge in the log, the same refill keeps the edit.
#[test]
fn a_refill_keeps_an_item_a_restored_server_lost() {
    let server = Scripted::start();
    let core = owing_a_refill(&server, &["purged"]);
    server.on(
        "/events",
        vec![
            head("60"),
            anchored("60"),
            replay(vec![], "60"),
            log(vec![], "90"),
        ],
    );

    hydrate(&core).unwrap();

    assert_eq!(kept(&core), [kept_create("purged")]);
    assert_eq!(asked_from(&server).last(), Some(&Some("9".to_string())));
}

#[test]
fn a_hydration_without_a_refill_lets_go_of_an_item_the_log_shows_purged() {
    let server = Scripted::start();
    let core = hydrating(&server, &["purged"]);
    server.on(
        "/events",
        vec![
            head("60"),
            log(vec![purged("20", "purged", 2)], "60"),
            replay(vec![], "60"),
        ],
    );

    hydrate(&core).unwrap();

    assert!(kept(&core).is_empty(), "{:?}", kept(&core));
}

#[test]
fn a_hydration_without_a_refill_keeps_an_item_when_the_log_at_the_cursor_is_not_the_one_the_copy_took()
 {
    let server = Scripted::start();
    let core = hydrating(&server, &["purged"]);
    server.on(
        "/events",
        vec![
            head("60"),
            scripted::stream(
                vec![
                    scripted::copy_marker("stream_cursor", "60"),
                    another_at_the_anchor(),
                    purged("20", "purged", 2),
                    scripted::copy_marker("stream_live", "60"),
                ],
                Then::End,
            ),
            replay(vec![], "60"),
        ],
    );

    hydrate(&core).unwrap();

    assert_eq!(kept(&core), [kept_create("purged")]);
}

#[test]
fn a_hydration_keeps_an_item_when_the_log_holds_no_event_at_the_cursor() {
    let server = Scripted::start();
    let core = hydrating(&server, &["purged"]);
    server.on(
        "/events",
        vec![
            head("60"),
            scripted::stream(
                vec![
                    scripted::copy_marker("stream_cursor", "60"),
                    purged("20", "purged", 2),
                    scripted::copy_marker("stream_live", "60"),
                ],
                Then::End,
            ),
            replay(vec![], "60"),
        ],
    );

    hydrate(&core).unwrap();

    assert_eq!(kept(&core), [kept_create("purged")]);
}

#[test]
fn a_hydration_keeps_an_item_when_the_log_holds_an_event_the_copy_would_have_taken() {
    let server = Scripted::start();
    let core = edited(&server, &["purged"]);
    store::meta_set(&core.conn().unwrap(), store::META_EVENT_CURSOR, "12").unwrap();
    gone(&server, "purged");
    server.on("/items", vec![page(vec![row("other", 1)])]);
    server.on(
        "/events",
        vec![
            head("60"),
            log(
                vec![
                    scripted::event(
                        "11",
                        "item.updated",
                        &scripted::item_payload("item.updated", "other", "core.note", 2),
                    ),
                    purged("20", "purged", 2),
                ],
                "60",
            ),
            replay(vec![], "60"),
        ],
    );

    hydrate(&core).unwrap();

    assert_eq!(kept(&core), [kept_create("purged")]);
}

#[test]
fn a_hydration_keeps_an_item_when_the_log_read_after_its_fill_is_not_the_one_the_copy_took() {
    let taken_since = scripted::event(
        "11",
        "item.updated",
        &scripted::item_payload("item.updated", "other", "core.note", 2),
    );
    for (case, from_the_cursor, expected) in [
        (
            "another event at it",
            vec![another_at_the_anchor()],
            vec![kept_create("purged")],
        ),
        ("no event at it", vec![], vec![kept_create("purged")]),
        (
            "an event the copy would have taken",
            vec![anchor_event(), taken_since],
            vec![kept_create("purged")],
        ),
        // The witness.
        ("the same log", vec![anchor_event()], vec![]),
    ] {
        let server = Scripted::start();
        let core = edited(&server, &["purged"]);
        store::meta_set(&core.conn().unwrap(), store::META_EVENT_CURSOR, "12").unwrap();
        gone(&server, "purged");
        server.on("/items", vec![page(vec![row("other", 1)])]);
        let mut frames = vec![scripted::copy_marker("stream_cursor", "90")];
        frames.extend(from_the_cursor);
        frames.extend([
            purged("80", "purged", 2),
            scripted::copy_marker("stream_live", "90"),
        ]);
        server.on(
            "/events",
            vec![
                head("60"),
                anchored("60"),
                replay(vec![], "60"),
                scripted::stream(frames, Then::End),
            ],
        );

        hydrate(&core).unwrap();

        assert_eq!(kept(&core), expected, "{case}");
    }
}

// The witness to the read above: a refill compares the same event before it fills in place, and finds the restore.
#[test]
fn a_refill_keeps_an_item_when_the_log_at_the_cursor_is_not_the_one_the_copy_took() {
    let server = Scripted::start();
    let core = owing_a_refill(&server, &["purged"]);
    server.on(
        "/events",
        vec![
            head("60"),
            scripted::stream(
                vec![
                    scripted::copy_marker("stream_cursor", "60"),
                    another_at_the_anchor(),
                ],
                Then::End,
            ),
            replay(vec![], "60"),
            log(vec![purged("20", "purged", 2)], "60"),
        ],
    );

    hydrate(&core).unwrap();

    assert_eq!(kept(&core), [kept_create("purged")]);
}

#[test]
fn a_refill_that_found_a_restore_keeps_an_item_purged_during_its_replay() {
    let server = Scripted::start();
    let core = owing_a_refill(&server, &["purged"]);
    server.on(
        "/items",
        vec![page(vec![row("purged", 2), row("other", 1)])],
    );
    server.on(
        "/events",
        vec![
            head("60"),
            scripted::stream(
                vec![
                    scripted::copy_marker("stream_cursor", "60"),
                    another_at_the_anchor(),
                ],
                Then::End,
            ),
            replay(vec![purged("61", "purged", 2)], "61"),
        ],
    );

    hydrate(&core).unwrap();

    assert_eq!(kept(&core), [kept_create("purged")]);
}

#[test]
fn a_refill_lets_go_of_an_item_purged_after_its_head_through_the_read_of_the_log() {
    let server = Scripted::start();
    let core = owing_a_refill(&server, &["purged"]);
    server.on(
        "/events",
        vec![
            head("60"),
            anchored("60"),
            replay(vec![purged("61", "purged", 2)], "61"),
            log(vec![purged("61", "purged", 2)], "61"),
        ],
    );

    hydrate(&core).unwrap();

    assert!(kept(&core).is_empty(), "{:?}", kept(&core));
    assert_eq!(asked_from(&server).len(), 4, "{:?}", asked_from(&server));
}

fn brought(server: &Scripted, id: &str) -> Arc<Core> {
    let core = owing_a_refill(server, &[id]);
    server.on("/items", vec![page(vec![row(id, 2), row("other", 1)])]);
    core
}

#[cfg(debug_assertions)]
#[test]
fn a_replay_lets_go_of_an_item_the_fill_brought_as_set_aside_where_the_log_cannot_be_read() {
    let server = Scripted::start();
    let core = brought(&server, "purged");
    server.on(
        "/events",
        vec![
            head("60"),
            anchored("60"),
            replay(vec![purged("61", "purged", 2)], "61"),
        ],
    );
    let _unread = crate::fault::fail_on_this_thread("restore-check-log-read");

    hydrate(&core).unwrap();

    assert!(kept(&core).is_empty(), "{:?}", kept(&core));
    assert_eq!(asked_from(&server).len(), 3, "{:?}", asked_from(&server));
}

#[cfg(debug_assertions)]
#[test]
fn a_replay_keeps_an_item_the_fill_did_not_bring_where_the_log_cannot_be_read() {
    let server = Scripted::start();
    let core = owing_a_refill(&server, &["purged"]);
    server.on(
        "/events",
        vec![
            head("60"),
            anchored("60"),
            replay(vec![purged("61", "purged", 2)], "61"),
        ],
    );
    let _unread = crate::fault::fail_on_this_thread("restore-check-log-read");

    hydrate(&core).unwrap();

    assert_eq!(kept(&core), [kept_create("purged")]);
}

#[test]
fn a_replay_keeps_an_item_whose_purge_is_of_an_earlier_version() {
    let server = Scripted::start();
    let core = brought(&server, "purged");
    server.on(
        "/events",
        vec![
            head("60"),
            anchored("60"),
            replay(vec![purged("61", "purged", 1)], "61"),
            log(vec![purged("61", "purged", 1)], "61"),
        ],
    );

    hydrate(&core).unwrap();

    assert_eq!(kept(&core), [kept_create("purged")]);
}

#[test]
fn a_refill_keeps_an_item_whose_purge_is_of_an_earlier_version() {
    let server = Scripted::start();
    let core = owing_a_refill(&server, &["purged"]);
    server.on(
        "/events",
        vec![
            head("60"),
            anchored("60"),
            replay(vec![], "60"),
            log(vec![purged("80", "purged", 1)], "90"),
        ],
    );

    hydrate(&core).unwrap();

    assert_eq!(kept(&core), [kept_create("purged")]);
}

#[test]
fn a_refill_keeps_an_item_made_again_after_the_purge_the_log_holds() {
    let server = Scripted::start();
    let core = owing_a_refill(&server, &["purged"]);
    server.on(
        "/events",
        vec![
            head("60"),
            anchored("60"),
            replay(vec![], "60"),
            log(
                vec![purged_as(
                    "80",
                    "purged",
                    7,
                    "2026-01-02T00:00:00Z",
                    "2025-12-01T00:00:00Z",
                )],
                "90",
            ),
        ],
    );

    hydrate(&core).unwrap();

    assert_eq!(kept(&core), [kept_create("purged")]);
}

#[test]
fn a_refill_reads_no_log_where_it_brought_every_row_it_set_aside() {
    let server = Scripted::start();
    let core = edited(&server, &["held"]);
    crate::reach::owe_refill(&core.conn().unwrap()).unwrap();
    server.on("/items", vec![page(vec![row("held", 2), row("other", 1)])]);
    server.on(
        "/events",
        vec![head("60"), anchored("60"), replay(vec![], "60")],
    );

    hydrate(&core).unwrap();

    assert!(kept(&core).is_empty(), "{:?}", kept(&core));
    assert_eq!(asked_from(&server).len(), 3, "{:?}", asked_from(&server));
}

#[test]
fn a_refill_judges_each_item_it_set_aside_alone() {
    let server = Scripted::start();
    let core = owing_a_refill(&server, &["lost", "purged"]);
    server.on(
        "/events",
        vec![
            head("60"),
            anchored("60"),
            replay(vec![], "60"),
            log(vec![purged("80", "purged", 2)], "90"),
        ],
    );

    hydrate(&core).unwrap();

    assert_eq!(kept(&core), [kept_create("lost")]);
}

#[test]
fn a_refill_keeps_an_item_whose_purge_has_aged_out_of_the_log() {
    let server = Scripted::start();
    let core = owing_a_refill(&server, &["purged"]);
    server.on(
        "/events",
        vec![
            head("60"),
            anchored("60"),
            replay(vec![], "60"),
            aged_out("90"),
        ],
    );

    hydrate(&core).unwrap();

    assert_eq!(kept(&core), [kept_create("purged")]);
}

#[test]
fn a_refill_keeps_an_item_when_reading_the_log_fails() {
    let server = Scripted::start();
    let core = owing_a_refill(&server, &["purged"]);
    server.on(
        "/events",
        vec![
            head("60"),
            anchored("60"),
            replay(vec![], "60"),
            scripted::unnamed(503, "unavailable"),
        ],
    );

    hydrate(&core).unwrap();

    assert_eq!(kept(&core), [kept_create("purged")]);
    assert_eq!(asked_from(&server).len(), 4, "{:?}", asked_from(&server));
}

#[test]
fn a_refill_keeps_what_it_read_of_a_log_cut_off_before_the_head() {
    let server = Scripted::start();
    let core = owing_a_refill(&server, &["lost", "purged"]);
    server.on(
        "/events",
        vec![
            head("60"),
            anchored("60"),
            replay(vec![], "60"),
            scripted::stream(
                vec![
                    scripted::copy_marker("stream_cursor", "90"),
                    anchor_event(),
                    purged("80", "purged", 2),
                ],
                Then::Break,
            ),
        ],
    );

    hydrate(&core).unwrap();

    assert_eq!(kept(&core), [kept_create("lost")]);
}

#[test]
fn a_refill_reads_the_log_again_where_its_credential_ended_the_read() {
    let server = Scripted::start();
    let core = owing_a_refill(&server, &["purged"]);
    core.renew_credential_with(Box::new(|_| Ok("fresh".to_string())));
    server.on(
        "/events",
        vec![
            head("60"),
            anchored("60"),
            replay(vec![], "60"),
            scripted::stream(
                vec![
                    scripted::copy_marker("stream_cursor", "90"),
                    anchor_event(),
                    ended_for_its_credential(),
                ],
                Then::End,
            ),
            log(vec![purged("80", "purged", 2)], "90"),
        ],
    );

    hydrate(&core).unwrap();

    assert!(kept(&core).is_empty(), "{:?}", kept(&core));
    assert_eq!(
        asked_from(&server)[3..],
        [Some("9".to_string()), Some("9".to_string())]
    );
}

fn written_as(cursor: &str, id: &str, version: i64, title: &str, created_at: &str) -> String {
    let mut payload: Value = serde_json::from_str(&scripted::item_payload(
        "item.updated",
        id,
        "core.note",
        version,
    ))
    .unwrap();
    payload["item"]["properties"]["title"] = title.into();
    payload["item"]["created_at"] = created_at.into();
    payload["listed"] = true.into();
    scripted::event(cursor, "item.updated", &payload.to_string())
}

fn written(cursor: &str, id: &str, version: i64, title: &str) -> String {
    written_as(cursor, id, version, title, "2026-01-01T00:00:00Z")
}

// A server restored after the copy's cursor but before this device's edit passes the anchor.
#[test]
fn a_refill_keeps_an_item_purged_at_a_later_version_where_the_log_does_not_show_the_version_set_aside()
 {
    for (case, events) in [
        ("no write", vec![purged("80", "purged", 3)]),
        (
            "other content at the version set aside",
            vec![
                written("75", "purged", 2, "theirs"),
                written("76", "purged", 3, "theirs, again"),
                purged("80", "purged", 3),
            ],
        ),
        (
            "the content set aside in another life",
            vec![
                written_as("75", "purged", 2, "purged", "2025-12-01T00:00:00Z"),
                written("76", "purged", 3, "theirs"),
                purged("80", "purged", 3),
            ],
        ),
        (
            "the version set aside after the purge",
            vec![
                purged("80", "purged", 3),
                written("81", "purged", 2, "purged"),
            ],
        ),
    ] {
        let server = Scripted::start();
        let core = owing_a_refill(&server, &["purged"]);
        server.on(
            "/events",
            vec![
                head("60"),
                anchored("60"),
                replay(vec![], "60"),
                log(events, "90"),
            ],
        );

        hydrate(&core).unwrap();

        assert_eq!(kept(&core), [kept_create("purged")], "{case}");
    }
}

// The witness: the same purge lets the item go where the log first shows the version and content set aside.
#[test]
fn a_refill_lets_go_of_an_item_purged_at_a_later_version_where_the_log_shows_the_version_set_aside()
{
    let server = Scripted::start();
    let core = owing_a_refill(&server, &["purged"]);
    server.on(
        "/events",
        vec![
            head("60"),
            anchored("60"),
            replay(vec![], "60"),
            log(
                vec![
                    written("75", "purged", 2, "purged"),
                    written("76", "purged", 3, "theirs"),
                    purged("80", "purged", 3),
                ],
                "90",
            ),
        ],
    );

    hydrate(&core).unwrap();

    assert!(kept(&core).is_empty(), "{:?}", kept(&core));
    assert_eq!(held(&core), 0);
}

fn link(version: i64, note: &str, created_at: &str) -> Value {
    json!({
        "id": "link", "from_id": "other", "to_id": "peer", "edge_type": "core.related",
        "properties": {"note": note}, "version": version,
        "created_at": created_at, "updated_at": "2026-01-02T00:00:00Z",
        "last_activity_at": "2026-01-02T00:00:00Z",
    })
}

fn link_event(cursor: &str, kind: &str, version: i64, note: &str, created_at: &str) -> String {
    scripted::event(
        cursor,
        kind,
        &json!({"event_type": kind, "edge": link(version, note, created_at)}).to_string(),
    )
}

const LINKED_AT: &str = "2026-01-01T00:00:00Z";

// An edge this device edited to version 2, whose answer the copy has not yet seen, owing a refill that does not bring it.
fn edge_owing_a_refill(server: &Scripted) -> Arc<Core> {
    let core = copy(server);
    holding_a_catalog(&core);
    let conn = core.conn().unwrap();
    let payload: crate::wire::EventPayload = serde_json::from_str(&last_taken()).unwrap();
    store::restored::set_anchor(
        &conn,
        "10",
        &store::restored::event_print("item.updated", &payload),
    )
    .unwrap();
    drop(conn);
    put(&core, &[row("other", 1), row("peer", 1)]);
    let conn = core.conn().unwrap();
    let edge: crate::wire::WireEdge = serde_json::from_value(link(2, "mine", LINKED_AT)).unwrap();
    store::put_server_edge(&conn, &edge).unwrap();
    conn.execute(
        "INSERT INTO answer_receipts
           (write_id, subject, id, version, updated_at, removal, answered_at, seen,
            fingerprint, kind, base)
         VALUES ('w-link', 'edge', 'link', 2, ?1, 0, ?2, 0, ?3, 'update_edge', 'unproven')",
        rusqlite::params![HELD_AT, store::now_millis() - 1_000, edge.fingerprint()],
    )
    .unwrap();
    crate::reach::owe_refill(&conn).unwrap();
    drop(conn);
    server.on(
        "/edges/link",
        vec![scripted::certified(scripted::refusal(
            404,
            "edge_not_found",
        ))],
    );
    server.on("/items", vec![page(vec![row("other", 1), row("peer", 1)])]);
    core
}

fn edges_kept(core: &Core) -> Vec<WriteKind> {
    core.queue()
        .unwrap()
        .into_iter()
        .map(|row| row.kind)
        .filter(|kind| matches!(kind, WriteKind::CreateEdge | WriteKind::UpdateEdge))
        .collect()
}

#[test]
fn a_refill_lets_go_of_an_edge_whose_deletion_the_log_shows_of_the_row_set_aside() {
    for (case, events) in [
        (
            "the version and content set aside",
            vec![link_event("80", "edge.deleted", 2, "mine", LINKED_AT)],
        ),
        (
            "a later version over the version set aside",
            vec![
                link_event("75", "edge.updated", 2, "mine", LINKED_AT),
                link_event("76", "edge.updated", 3, "theirs", LINKED_AT),
                link_event("80", "edge.deleted", 3, "theirs", LINKED_AT),
            ],
        ),
    ] {
        let server = Scripted::start();
        let core = edge_owing_a_refill(&server);
        server.on(
            "/events",
            vec![
                head("60"),
                anchored("60"),
                replay(vec![], "60"),
                log(events, "90"),
            ],
        );

        hydrate(&core).unwrap();

        assert_eq!(edges_kept(&core), [], "{case}");
        assert!(server.seen("/edges/link").is_empty(), "{case}");
    }
}

// The witness for the edge let go: the same edge is kept wherever the log lacks part of the proof.
#[test]
fn a_refill_keeps_an_edge_whose_deletion_the_log_shows_without_proof_of_the_row_set_aside() {
    for (case, events) in [
        ("no deletion", vec![]),
        (
            "a later version alone",
            vec![link_event("80", "edge.deleted", 3, "theirs", LINKED_AT)],
        ),
        (
            "other content at the version set aside",
            vec![
                link_event("75", "edge.updated", 2, "theirs", LINKED_AT),
                link_event("80", "edge.deleted", 3, "theirs", LINKED_AT),
            ],
        ),
        (
            "another life",
            vec![link_event(
                "80",
                "edge.deleted",
                2,
                "mine",
                "2025-12-01T00:00:00Z",
            )],
        ),
    ] {
        let server = Scripted::start();
        let core = edge_owing_a_refill(&server);
        server.on(
            "/events",
            vec![
                head("60"),
                anchored("60"),
                replay(vec![], "60"),
                log(events, "90"),
            ],
        );

        hydrate(&core).unwrap();

        assert_eq!(edges_kept(&core), [WriteKind::CreateEdge], "{case}");
    }
}

// Another client's frame of `kind`, stamped after this device's writes.
fn framed(cursor: &str, kind: &str, id: &str, version: i64, title: &str) -> String {
    let mut payload: Value =
        serde_json::from_str(&scripted::item_payload(kind, id, "core.note", version)).unwrap();
    payload["item"]["properties"]["title"] = title.into();
    payload["item"]["updated_at"] = "2026-01-02T00:00:00Z".into();
    if kind == "metadata.changed" {
        payload["metadata"]["tags"] = json!(["theirs"]);
    }
    payload["listed"] = true.into();
    scripted::event(cursor, kind, &payload.to_string())
}

fn refilled_with(core: &Core, server: &Scripted, events: Vec<String>) {
    server.on(
        "/events",
        vec![
            head("60"),
            anchored("60"),
            replay(vec![], "60"),
            log(events, "90"),
        ],
    );
    hydrate(core).unwrap();
}

// A transition keeps the version and fingerprint, so another client's frame matches what the copy held before it.
#[test]
fn a_refill_keeps_an_item_whose_state_this_device_moved_wherever_the_log_shows_it_purged() {
    let cases = [
        // The witness: what a refill that reads no purge of it keeps.
        ("no purge", vec![]),
        (
            "a purge at the version set aside",
            vec![purged("80", "moved", 2)],
        ),
        (
            "a purge at a later version over the version set aside",
            vec![
                framed("76", "item.state_changed", "moved", 2, "moved"),
                framed("77", "item.updated", "moved", 3, "theirs"),
                purged("80", "moved", 3),
            ],
        ),
    ];
    let mut outcomes = Vec::new();
    let mut expected = Vec::new();
    for (case, moved_purged) in cases {
        let server = Scripted::start();
        let core = owing_a_refill(&server, &["edited", "moved"]);
        unseen_write(&core, "moved", 2, WriteKind::TransitionItem);
        let mut events = moved_purged;
        events.push(purged("90", "edited", 2));

        refilled_with(&core, &server, events);

        outcomes.push((case, kept(&core)));
        // The content edit in the same refill is let go on its proof.
        expected.push((case, vec![kept_create("moved")]));
    }
    assert_eq!(outcomes, expected);
}

// A copy that binned the row keeps nothing of it either way, so the row here is held as the server last showed it.
#[test]
fn a_refill_keeps_an_item_this_device_moved_to_the_bin_where_the_log_shows_it_purged() {
    let outcome = |events: Vec<String>| {
        let server = Scripted::start();
        let core = owing_a_refill(&server, &["binned"]);
        unseen_write(&core, "binned", 2, WriteKind::DeleteItem);
        refilled_with(&core, &server, events);
        (kept(&core), held(&core))
    };

    // The witness: what a refill that reads no purge keeps.
    let unpurged = outcome(vec![]);

    assert_eq!(outcome(vec![purged("80", "binned", 2)]), unpurged);
}

#[cfg(debug_assertions)]
#[test]
fn a_replay_keeps_an_item_whose_state_this_device_moved_where_another_client_s_frame_shows_its_version()
 {
    for (kind, kept_moved) in [
        // The witness: the replay lets go of a content edit the fill brought.
        (WriteKind::UpdateItem, false),
        (WriteKind::TransitionItem, true),
    ] {
        let server = Scripted::start();
        let core = brought(&server, "moved");
        unseen_write(&core, "moved", 2, kind);
        // The state change, stamped after the transition, marks its receipt seen by time.
        server.on(
            "/events",
            vec![
                head("60"),
                anchored("60"),
                replay(
                    vec![
                        framed("61", "item.state_changed", "moved", 2, "moved"),
                        purged("62", "moved", 2),
                    ],
                    "62",
                ),
            ],
        );
        let _unread = crate::fault::fail_on_this_thread("restore-check-log-read");

        hydrate(&core).unwrap();

        assert_eq!(
            kept(&core),
            kept_moved
                .then(|| kept_create("moved"))
                .into_iter()
                .collect::<Vec<_>>(),
            "{kind:?}"
        );
    }
}

#[test]
fn a_refill_lets_go_of_an_item_purged_at_a_later_version_where_a_metadata_frame_shows_the_version_set_aside()
 {
    let server = Scripted::start();
    let core = owing_a_refill(&server, &["purged"]);

    refilled_with(
        &core,
        &server,
        vec![
            framed("75", "metadata.changed", "purged", 2, "purged"),
            framed("76", "item.updated", "purged", 3, "theirs"),
            purged("80", "purged", 3),
        ],
    );

    assert!(kept(&core).is_empty(), "{:?}", kept(&core));
    assert_eq!(held(&core), 0);
}

// The witness: a metadata frame shows the row set aside only at its content.
#[test]
fn a_refill_keeps_an_item_purged_at_a_later_version_where_a_metadata_frame_shows_other_content() {
    let server = Scripted::start();
    let core = owing_a_refill(&server, &["purged"]);

    refilled_with(
        &core,
        &server,
        vec![
            framed("75", "metadata.changed", "purged", 2, "theirs"),
            framed("76", "item.updated", "purged", 3, "theirs, again"),
            purged("80", "purged", 3),
        ],
    );

    assert_eq!(kept(&core), [kept_create("purged")]);
}

fn holding(server: &Scripted, id: &str) {
    let mut held = row(id, 2);
    held["edges"] = json!([]);
    server.on(
        &format!("/items/{id}"),
        vec![scripted::certified(scripted::json(200, &held.to_string()))],
    );
}

#[test]
fn a_refill_compares_the_last_event_an_earlier_one_showed_a_write_by() {
    for (case, at_the_shown_edit, expected) in [
        ("the same log", written("20", "purged", 2, "purged"), vec![]),
        (
            "a server restored behind the edit",
            written("20", "elsewhere", 1, "theirs"),
            vec![kept_create("purged")],
        ),
    ] {
        let server = Scripted::start();
        let core = owing_a_refill(&server, &["purged"]);
        server.on(
            "/events",
            vec![
                head("60"),
                log(vec![written("20", "purged", 2, "purged")], "60"),
            ],
        );
        // Asked after the log and before the copy is replaced.
        let key = scripted::json(200, r#"{"type_permissions":{"core.note":"read"}}"#);
        server.on(
            "/keys/current",
            vec![
                scripted::unnamed(503, "unavailable"),
                scripted::certified(key),
            ],
        );
        hydrate(&core).unwrap_err();

        server.on(
            "/events",
            vec![
                head("60"),
                replay(vec![at_the_shown_edit], "60"),
                replay(vec![], "60"),
            ],
        );
        hydrate(&core).unwrap();

        assert_eq!(kept(&core), expected, "{case}");
    }
}

#[test]
fn a_refill_owed_under_another_reach_compares_the_last_event_an_earlier_one_showed_a_write_by() {
    let server = Scripted::start();
    let core = owing_a_refill(&server, &["purged"]);
    server.on(
        "/events",
        vec![
            head("60"),
            log(vec![written("20", "purged", 2, "purged")], "60"),
        ],
    );
    // Asked after the log and before the copy is replaced.
    let key = scripted::json(200, r#"{"type_permissions":{"core.note":"read"}}"#);
    server.on(
        "/keys/current",
        vec![
            scripted::unnamed(503, "unavailable"),
            scripted::certified(key),
        ],
    );
    hydrate(&core).unwrap_err();
    {
        let conn = core.conn().unwrap();
        let mut owed = store::refill(&conn).unwrap().unwrap();
        owed.reach = "b".repeat(64);
        let owed = serde_json::to_string(&owed).unwrap();
        store::meta_set(&conn, store::META_REFILL, &owed).unwrap();
    }

    // A server restored to between the copy's cursor and the edit.
    server.on(
        "/events",
        vec![
            head("60"),
            replay(vec![written("20", "elsewhere", 1, "theirs")], "60"),
            replay(vec![], "60"),
        ],
    );
    hydrate(&core).unwrap();

    assert_eq!(kept(&core), [kept_create("purged")]);
}

#[test]
fn a_hydration_compares_what_it_set_aside_where_the_log_ages_out_before_it_is_read_to_its_head() {
    for (case, held, expected) in [
        ("held", true, vec![]),
        ("lost", false, vec![kept_create("purged")]),
    ] {
        let server = Scripted::start();
        let core = hydrating(&server, &["purged"]);
        if held {
            holding(&server, "purged");
        }
        server.on(
            "/events",
            vec![
                head("60"),
                scripted::stream(
                    vec![
                        scripted::copy_marker("stream_cursor", "60"),
                        anchor_event(),
                        written("20", "purged", 2, "purged"),
                    ],
                    Then::Break,
                ),
                aged_out("30"),
                replay(vec![], "60"),
            ],
        );

        hydrate(&core).unwrap();

        assert_eq!(kept(&core), expected, "{case}");
    }
}

#[test]
fn a_hydration_fills_past_an_event_of_a_written_item_that_it_cannot_read() {
    let server = Scripted::start();
    let core = hydrating(&server, &["purged"]);
    holding(&server, "purged");
    let unreadable = json!({"event_type": "item.updated", "item": {"id": "purged"}});
    server.on(
        "/events",
        vec![
            head("60"),
            log(
                vec![scripted::event(
                    "20",
                    "item.updated",
                    &unreadable.to_string(),
                )],
                "60",
            ),
            replay(vec![], "60"),
        ],
    );

    hydrate(&core).unwrap();

    assert!(kept(&core).is_empty(), "{:?}", kept(&core));
}

#[test]
fn a_hydration_under_another_reach_judges_no_absence_where_an_earlier_read_met_an_event_it_could_not_read()
 {
    let unreadable = scripted::event(
        "20",
        "item.updated",
        r#"{"event_type":"item.updated","item":{}}"#,
    );
    for (case, at_20, expected) in [
        ("unreadable", unreadable, vec![]),
        // The witness.
        (
            "readable",
            written("20", "other", 1, "other"),
            vec![kept_create("unseen")],
        ),
    ] {
        let server = Scripted::start();
        let core = hydrating(&server, &["unseen", "seen"]);
        holding(&server, "seen");
        store::meta_set(&core.conn().unwrap(), crate::reach::FENCE, &"b".repeat(64)).unwrap();
        server.on("/items", vec![page(vec![row("other", 1), row("seen", 2)])]);
        let shown = written("30", "seen", 2, "seen");
        server.on(
            "/events",
            vec![head("60"), log(vec![at_20, shown.clone()], "60")],
        );
        // Asked after the log and before the copy is replaced.
        let key = scripted::json(200, r#"{"type_permissions":{"core.note":"read"}}"#);
        server.on(
            "/keys/current",
            vec![
                scripted::unnamed(503, "unavailable"),
                scripted::certified(key),
            ],
        );
        hydrate(&core).unwrap_err();

        server.on(
            "/events",
            vec![head("60"), replay(vec![shown], "60"), replay(vec![], "60")],
        );
        hydrate(&core).unwrap();

        assert_eq!(kept(&core), expected, "{case}");
    }
}
