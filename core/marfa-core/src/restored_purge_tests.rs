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

/// This device's accepted edit of `id` at `version`, which no event or read has shown yet.
fn unseen_edit(core: &Core, id: &str, version: i64) {
    let print = core.get(id).unwrap().unwrap().fingerprint().unwrap();
    core.conn()
        .unwrap()
        .execute(
            "INSERT INTO answer_receipts
               (write_id, subject, id, version, updated_at, removal, answered_at, seen,
                fingerprint, kind, base)
             VALUES (?1, 'item', ?2, ?3, ?4, 0, ?5, 0, ?6, 'update_item', 'unproven')",
            rusqlite::params![
                format!("w-{id}"),
                id,
                version,
                HELD_AT,
                store::now_millis() - 1_000,
                print
            ],
        )
        .unwrap();
}

fn purged_at(cursor: &str, id: &str, version: i64, updated_at: &str) -> String {
    let mut payload: Value = serde_json::from_str(&scripted::item_payload(
        "item.purged",
        id,
        "core.note",
        version,
    ))
    .unwrap();
    payload["item"]["state"] = "trashed".into();
    payload["item"]["updated_at"] = updated_at.into();
    payload["listed"] = true.into();
    scripted::event(cursor, "item.purged", &payload.to_string())
}

fn purged(cursor: &str, id: &str, version: i64) -> String {
    purged_at(cursor, id, version, "2026-01-02T00:00:00Z")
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

/// A copy at cursor 10 holding `ids` at version 2 from this device's unseen edits, and `other`.
fn edited(server: &Scripted, ids: &[&str]) -> Arc<Core> {
    let core = copy(server);
    holding_a_catalog(&core);
    let mut rows: Vec<Value> = ids.iter().map(|id| row(id, 2)).collect();
    rows.push(row("other", 1));
    put(&core, &rows);
    for id in ids {
        unseen_edit(&core, id, 2);
    }
    core
}

/// A copy an upgrade left owing a refill, whose listing brings only `other`, the rest gone.
fn owing_a_refill(server: &Scripted, ids: &[&str]) -> Arc<Core> {
    let core = edited(server, ids);
    crate::reach::owe_refill(&core.conn().unwrap()).unwrap();
    for id in ids {
        gone(server, id);
    }
    server.on("/items", vec![page(vec![row("other", 1)])]);
    core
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

#[test]
fn a_refill_lets_go_of_an_item_the_log_since_the_copy_s_cursor_shows_purged() {
    let server = Scripted::start();
    let core = owing_a_refill(&server, &["purged"]);
    server.on(
        "/events",
        vec![
            head("60"),
            replay(vec![], "60"),
            replay(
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
        ],
    );

    hydrate(&core).unwrap();

    assert!(kept(&core).is_empty(), "{:?}", kept(&core));
    assert_eq!(core.get("purged").unwrap(), None);
    assert_eq!(asked_from(&server).last(), Some(&Some("10".to_string())));
    let conn = core.conn().unwrap();
    assert!(store::restored::held_back(&conn).unwrap().0.is_empty());
    assert_eq!(store::restored::purges_from(&conn).unwrap(), None);
}

// The witness for the refills that keep nothing: with no purge in the log, the same refill keeps the edit.
#[test]
fn a_refill_keeps_an_item_a_restored_server_lost() {
    let server = Scripted::start();
    let core = owing_a_refill(&server, &["purged"]);
    server.on("/events", vec![head("60"), replay(vec![], "60")]);

    hydrate(&core).unwrap();

    assert_eq!(kept(&core), [kept_create("purged")]);
    assert_eq!(asked_from(&server).last(), Some(&Some("10".to_string())));
}

#[test]
fn a_refill_whose_replay_carries_the_purge_lets_the_item_go() {
    let server = Scripted::start();
    let core = owing_a_refill(&server, &["purged"]);
    server.on(
        "/events",
        vec![head("60"), replay(vec![purged("61", "purged", 2)], "61")],
    );

    hydrate(&core).unwrap();

    assert!(kept(&core).is_empty(), "{:?}", kept(&core));
    assert_eq!(asked_from(&server).len(), 2, "{:?}", asked_from(&server));
}

#[test]
fn a_refill_reads_no_log_where_it_brought_every_row_it_set_aside() {
    let server = Scripted::start();
    let core = edited(&server, &["held"]);
    crate::reach::owe_refill(&core.conn().unwrap()).unwrap();
    server.on("/items", vec![page(vec![row("held", 2), row("other", 1)])]);
    server.on("/events", vec![head("60"), replay(vec![], "60")]);

    hydrate(&core).unwrap();

    assert!(kept(&core).is_empty(), "{:?}", kept(&core));
    assert_eq!(asked_from(&server).len(), 2, "{:?}", asked_from(&server));
}

#[test]
fn a_refill_judges_each_item_it_set_aside_alone() {
    let server = Scripted::start();
    let core = owing_a_refill(&server, &["lost", "purged"]);
    server.on(
        "/events",
        vec![
            head("60"),
            replay(vec![], "60"),
            replay(vec![purged("20", "purged", 2)], "60"),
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
        vec![head("60"), replay(vec![], "60"), aged_out("30")],
    );

    hydrate(&core).unwrap();

    assert_eq!(kept(&core), [kept_create("purged")]);
}

#[test]
fn a_refill_keeps_an_item_written_after_the_purge_the_log_holds() {
    let server = Scripted::start();
    let core = owing_a_refill(&server, &["purged"]);
    server.on(
        "/events",
        vec![
            head("60"),
            replay(vec![], "60"),
            replay(
                vec![purged_at("20", "purged", 7, "2025-12-31T00:00:00Z")],
                "60",
            ),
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
            replay(vec![], "60"),
            scripted::unnamed(503, "unavailable"),
        ],
    );

    hydrate(&core).unwrap();

    assert_eq!(kept(&core), [kept_create("purged")]);
    assert_eq!(asked_from(&server).len(), 3, "{:?}", asked_from(&server));
}

#[test]
fn a_refill_keeps_what_it_read_of_a_log_cut_off_before_the_head() {
    let server = Scripted::start();
    let core = owing_a_refill(&server, &["lost", "purged"]);
    server.on(
        "/events",
        vec![
            head("60"),
            replay(vec![], "60"),
            scripted::stream(
                vec![
                    scripted::copy_marker("stream_cursor", "60"),
                    purged("20", "purged", 2),
                ],
                Then::Break,
            ),
        ],
    );

    hydrate(&core).unwrap();

    assert_eq!(kept(&core), [kept_create("lost")]);
}
