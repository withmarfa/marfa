//! `device/set-aside-let-go`.

use super::test_support::*;
use super::*;
use crate::model::Item;
use crate::scripted::{Scripted, Then, event, refusal};
use crate::store::restored::Base;

const FIRST_TAKEN: u64 = 11;

fn printed(cursor: &str) -> String {
    format!("{cursor:0>32}")
}

fn opened(cursor: &str, compared: bool) -> String {
    stream_cursor(cursor).replace(
        "\"cursor_fingerprint\":null,",
        &format!(
            "\"cursor_fingerprint\":\"{}\",\"resume_checked\":{compared},",
            printed(cursor)
        ),
    )
}

fn live(cursor: &str) -> String {
    stream_live(Some(cursor)).replace("null", &format!("\"{}\"", printed(cursor)))
}

fn wire(version: i64, title: &str, tier: &str) -> serde_json::Value {
    let mut payload: serde_json::Value =
        serde_json::from_str(&item_payload("item.updated", "a", NOTE, version)).unwrap();
    payload["item"]["properties"]["title"] = title.into();
    payload["item"]["tier"] = tier.into();
    payload
}

fn updated(cursor: &str, mut payload: serde_json::Value) -> String {
    payload["event_fingerprint"] = printed(cursor).into();
    event(cursor, "item.updated", &payload.to_string())
}

/// Takes the events of a log that agrees with the copy, up to its head or where `cut` ends the stream before it.
fn streamed(server: &Scripted, events: Vec<String>, head: &str, cut: bool) {
    let mut frames = vec![opened(head, true)];
    frames.extend(events);
    if !cut {
        frames.push(live(head));
    }
    server.on("/events", vec![stream(frames, Then::End)]);
}

fn held(core: &Core) -> Vec<(i64, String)> {
    let (items, _) = store::restored::held_back(&core.conn().unwrap()).unwrap();
    items
        .into_iter()
        .map(|item| (item.version, title(&item)))
        .collect()
}

fn title(item: &Item) -> String {
    item.properties["title"].as_str().unwrap().to_string()
}

/// This device's edit, answered at `version` and held by the copy, that no event has shown.
fn answered(core: &Core, version: i64, title: &str, base: &Base) {
    let conn = core.conn().unwrap();
    let payload = wire(version, title, "library");
    let row: crate::wire::WireItem = serde_json::from_value(payload["item"].clone()).unwrap();
    let base_version = match base {
        Base::Proven { version, .. } => Some(*version),
        _ => None,
    };
    let write = store::enqueue(
        &conn,
        &store::NewWrite {
            kind: crate::WriteKind::UpdateItem,
            item_id: Some("a"),
            to_id: None,
            edge_id: None,
            namespace: None,
            tag: None,
            blob: None,
            base_version,
            payload: "{}",
            depends_on: &[],
        },
    )
    .unwrap();
    if let Base::Proven { fingerprint, .. } = base {
        store::set_base_fingerprint(&conn, &write.id, Some(fingerprint)).unwrap();
    }
    let write = store::queued_write(&conn, &write.id).unwrap().unwrap();
    let answer = serde_json::json!({ "item": payload["item"] }).to_string();
    store::restored::keep_receipt(&conn, &write, Some(&answer)).unwrap();
    conn.execute("DELETE FROM queue WHERE id = ?1", [&write.id])
        .unwrap();
    let catalog = crate::catalog::load(&conn).unwrap();
    reach::set_listed(&conn, "a", true).unwrap();
    store::take_server_item(&conn, &row, Some(&[]), &catalog).unwrap();
}

fn outcome(version: i64, title: &str) -> Base {
    let row: crate::wire::WireItem =
        serde_json::from_value(wire(version, title, "library")["item"].clone()).unwrap();
    Base::Proven {
        version,
        fingerprint: row.fingerprint().unwrap(),
    }
}

/// A copy at event 10 that holds this device's edit, which the server merged over another client's.
fn merged(server: &Scripted) -> (tempfile::TempDir, std::sync::Arc<Core>) {
    server.on("/types", vec![types(&[(NOTE, None)])]);
    let (dir, core) = hydrated(server);
    store::set_cursor(&core.conn().unwrap(), "10", Some(&printed("10"))).unwrap();
    answered(&core, 3, "mine", &outcome(1, "a"));
    (dir, core)
}

fn theirs() -> String {
    updated("11", wire(2, "theirs", "library"))
}

fn mine() -> String {
    updated("12", wire(3, "mine", "library"))
}

fn cut_after_theirs(server: &Scripted, core: &Core) {
    streamed(server, vec![theirs()], "12", true);
    core.catch_up().unwrap_err();
    assert_eq!(stored_cursor(core), Some(FIRST_TAKEN.to_string()));
    assert_eq!(held(core), [(3, "mine".to_string())]);
}

#[test]
fn a_stream_cut_before_the_writes_own_event_keeps_the_row_until_a_stream_shows_it() {
    let server = Scripted::start();
    let (_dir, core) = merged(&server);
    cut_after_theirs(&server, &core);

    streamed(&server, vec![mine()], "13", true);
    core.catch_up().unwrap_err();

    assert_eq!(held(&core), []);
}

#[test]
fn an_event_whose_transaction_does_not_commit_lets_nothing_go() {
    let server = Scripted::start();
    let (_dir, core) = merged(&server);
    cut_after_theirs(&server, &core);
    // Raised after the row is let go, in the transaction that records the event.
    core.conn()
        .unwrap()
        .execute_batch(
            "CREATE TRIGGER stopped BEFORE INSERT ON event_anchor
             BEGIN SELECT RAISE(ABORT, 'stopped'); END",
        )
        .unwrap();
    streamed(&server, vec![mine()], "12", false);
    core.catch_up().unwrap_err();
    assert_eq!(held(&core), [(3, "mine".to_string())]);
    assert!(store::restored::any_unseen(&core.conn().unwrap()).unwrap());

    core.conn()
        .unwrap()
        .execute_batch("DROP TRIGGER stopped")
        .unwrap();
    core.catch_up().unwrap();
    assert_eq!(held(&core), []);
}

#[test]
fn an_edit_made_on_the_row_set_aside_takes_its_place_and_one_made_on_another_does_not() {
    for (base, expected) in [
        (outcome(3, "mine"), (4, "later")),
        (outcome(3, "another writer's"), (3, "mine")),
        (Base::Unproven, (3, "mine")),
    ] {
        for shown in [false, true] {
            let server = Scripted::start();
            let (_dir, core) = merged(&server);
            cut_after_theirs(&server, &core);
            answered(&core, 4, "later", &base);
            if shown {
                streamed(&server, vec![mine()], "13", true);
                core.catch_up().unwrap_err();
            }
            store::restored::hold_copy(&core.conn().unwrap()).unwrap();
            assert_eq!(
                held(&core),
                [(expected.0, expected.1.to_string())],
                "made on {base:?}, the first edit shown {shown}"
            );
        }
    }
}

#[test]
fn an_event_the_copy_does_not_take_lets_go_of_the_row_it_shows() {
    let server = Scripted::start();
    let (_dir, core) = merged(&server);
    cut_after_theirs(&server, &core);
    store::purge_item(&core.conn().unwrap(), "a").unwrap();
    core.conn()
        .unwrap()
        .execute("DELETE FROM meta WHERE key = 'item_listed/a'", [])
        .unwrap();
    assert!(store::holds_nothing_of(&core.conn().unwrap(), "a").unwrap());
    let print: String = core
        .conn()
        .unwrap()
        .query_row("SELECT fingerprint FROM answer_receipts", [], |row| {
            row.get(0)
        })
        .unwrap();
    let outside = wire(3, "mine", "feed");
    let row: crate::wire::WireItem = serde_json::from_value(outside["item"].clone()).unwrap();
    core.conn()
        .unwrap()
        .execute(
            "UPDATE answer_receipts SET fingerprint = ?2 WHERE fingerprint = ?1",
            [&print, &row.fingerprint().unwrap()],
        )
        .unwrap();

    streamed(&server, vec![updated("12", outside)], "13", true);
    core.catch_up().unwrap_err();

    assert_eq!(held(&core), []);
}

/// A row an earlier catch-up left set aside, older than the one the copy holds, whose write is shown.
fn left(core: &Core) {
    let conn = core.conn().unwrap();
    let row = wire(2, "older", "library")["item"].clone();
    let row = Item::from_wire(serde_json::from_value(row).unwrap(), Vec::new()).unwrap();
    conn.execute(
        "INSERT INTO held_back (subject, id, row) VALUES ('item', 'a', ?1)",
        [serde_json::to_string(&row).unwrap()],
    )
    .unwrap();
    conn.execute("UPDATE answer_receipts SET seen = 1", [])
        .unwrap();
}

#[test]
fn a_row_left_set_aside_is_let_go_at_the_head_of_a_log_the_server_compared_alone() {
    for (compared, expected) in [(true, vec![]), (false, vec![(2, "older".to_string())])] {
        let server = Scripted::start();
        let (_dir, core) = merged(&server);
        left(&core);
        if !compared {
            let conn = core.conn().unwrap();
            store::set_cursor(&conn, "10", None).unwrap();
            store::restored::forget_anchor_alone(&conn).unwrap();
        }
        server.on(
            "/events",
            vec![stream(vec![opened("10", compared), live("10")], Then::End)],
        );
        core.catch_up().unwrap();
        assert_eq!(held(&core), expected, "compared {compared}");
    }
}

#[test]
fn a_restore_sets_aside_the_copys_row_in_place_of_an_older_one_left_there() {
    let server = Scripted::start();
    let (_dir, core) = merged(&server);
    left(&core);
    store::restored::hold_copy(&core.conn().unwrap()).unwrap();
    assert_eq!(held(&core), [(3, "mine".to_string())]);
}

/// The check at the head of a log the server compared with the copy's cursor, once `then` has run.
fn head_checked(core: &Core, then: impl FnOnce(&rusqlite::Connection)) -> Result<()> {
    let mut opening = crate::restored::Opening::read(&core.conn().unwrap(), "10", true).unwrap();
    let payload = crate::wire::EventPayload {
        resume_checked: Some(true),
        ..Default::default()
    };
    assert_eq!(opening.heard("stream_cursor", None, &payload), Heard::Take);
    then(&core.conn().unwrap());
    let http = core.http().unwrap();
    crate::restored::went_back(
        core,
        http,
        &AtomicBool::new(false),
        &mut opening,
        &crate::restored::LogRead::Taken,
    )
}

#[test]
fn a_restore_found_at_the_head_lets_go_of_nothing() {
    let server = Scripted::start();
    let (_dir, core) = merged(&server);
    left(&core);
    core.conn()
        .unwrap()
        .execute(
            "INSERT INTO answer_receipts (write_id, subject, id, version, removal, answered_at)
             VALUES ('lost', 'item', 'b', 1, 0, 1)",
            [],
        )
        .unwrap();
    server.on(
        "/items/b",
        vec![crate::scripted::certified(refusal(404, "item_not_found"))],
    );
    let found = head_checked(&core, |_| {}).unwrap_err();
    assert!(restored(&found), "{found:?}");
    assert_eq!(held(&core), [(2, "older".to_string())]);

    // The witness: with no write lost, the same head lets the row go.
    core.conn()
        .unwrap()
        .execute("DELETE FROM answer_receipts WHERE id = 'b'", [])
        .unwrap();
    head_checked(&core, |_| {}).unwrap();
    assert_eq!(held(&core), []);
}

#[test]
fn a_head_reached_after_a_hydration_began_lets_go_of_nothing_it_set_aside() {
    let server = Scripted::start();
    let (_dir, core) = merged(&server);
    left(&core);
    head_checked(&core, |conn| reach::advance_generation(conn).unwrap()).unwrap();
    assert_eq!(held(&core), [(2, "older".to_string())]);
}

#[test]
fn a_hydrations_replay_keeps_what_it_set_aside_for_the_comparison() {
    let server = Scripted::start();
    let (_dir, core) = merged(&server);
    {
        let conn = core.conn().unwrap();
        store::restored::hold_unseen(&conn, None).unwrap();
        store::meta_set(&conn, store::META_HYDRATE_STATE, store::HYDRATE_IN_PROGRESS).unwrap();
    }
    let context = Context::capture_build(&core.conn().unwrap()).unwrap();
    assert!(context.building());
    streamed(&server, vec![theirs(), mine()], "12", false);
    replay_build(
        &core,
        core.http().unwrap(),
        &context,
        MS(500),
        &AtomicBool::new(false),
        &mut false,
    )
    .unwrap();
    assert!(!store::restored::any_unseen(&core.conn().unwrap()).unwrap());
    assert_eq!(held(&core), [(3, "mine".to_string())]);
}

#[test]
fn a_row_read_ahead_of_the_stream_is_taken_as_shown_once_a_proven_stream_reaches_its_head() {
    for (cut, left) in [(true, 1), (false, 0)] {
        let server = Scripted::start();
        server.on("/types", vec![types(&[(NOTE, None)])]);
        let (_dir, core) = hydrated(&server);
        {
            let conn = core.conn().unwrap();
            store::set_cursor(&conn, "10", Some(&printed("10"))).unwrap();
            let row = serde_json::from_value(wire(2, "theirs", "library")["item"].clone()).unwrap();
            let catalog = crate::catalog::load(&conn).unwrap();
            store::take_server_item(&conn, &row, Some(&[]), &catalog).unwrap();
            conn.execute(
                "UPDATE meta SET value = '2 0' WHERE key LIKE 'read_ahead/%'",
                [],
            )
            .unwrap();
        }
        streamed(&server, vec![], "10", cut);
        assert_eq!(core.catch_up().is_err(), cut);

        let noted = store::meta_keys(&core.conn().unwrap(), "read_ahead/").unwrap();
        assert_eq!(noted.len(), left, "cut {cut}: {noted:?}");
    }
}
