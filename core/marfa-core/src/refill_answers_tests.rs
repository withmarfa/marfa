use std::sync::Arc;

use serde_json::{Value, json};

use crate::hydrate_refill_tests::{head, hydrate, page, put, replay, row};
use crate::scripted::{self, Answer, Scripted, certified};
use crate::stop_tests::{copy, holding_a_catalog};
use crate::{Core, CoreError, store};

const EDITED: &str = "n0000";

fn titled(id: &str, version: i64, title: &str) -> Value {
    let mut row = row(id, version, &[]);
    row["item"]["properties"]["title"] = title.into();
    row
}

fn wire(version: i64, title: &str) -> crate::wire::WireItem {
    serde_json::from_value(titled(EDITED, version, title)["item"].clone()).unwrap()
}

fn answered(core: &Core, id: &str, version: i64, print: &str) {
    core.conn()
        .unwrap()
        .execute(
            "INSERT INTO answer_receipts
               (write_id, subject, id, version, updated_at, removal, answered_at, seen,
                fingerprint, kind, base)
             VALUES (?1, 'item', ?1, ?2, '2026-01-01T00:00:00Z', 0, ?3, 0, ?4, 'update_item', 'unproven')",
            rusqlite::params![id, version, store::now_millis() - 1_000, print],
        )
        .unwrap();
}

/// A folder's whole copy of `count` items at version 1 that the server lists again.
fn folder(server: &Scripted, count: usize) -> (Arc<Core>, Vec<Value>) {
    let core = copy(server);
    holding_a_catalog(&core);
    let rows: Vec<Value> = (0..count)
        .map(|at| titled(&format!("n{at:04}"), 1, "before"))
        .collect();
    put(&core, &rows);
    let conn = core.conn().unwrap();
    store::meta_set(&conn, crate::folder::settings_file::META_FOLDER, "f").unwrap();
    store::set_cursor(&conn, "40", None).unwrap();
    drop(conn);
    server.on("/events", vec![head("60"), replay(vec![], "60")]);
    (core, rows)
}

/// The folder sent `EDITED` at version 2 as `mine`, and another client then left it at version 4.
fn hidden(server: &Scripted) -> Arc<Core> {
    let (core, mut rows) = folder(server, 1);
    answered(&core, EDITED, 2, &wire(2, "mine").fingerprint().unwrap());
    rows[0] = titled(EDITED, 4, "theirs");
    server.on("/items", vec![page(rows, None)]);
    core
}

fn history(versions: &[(i64, &str)]) -> Answer {
    let data: Vec<Value> = versions
        .iter()
        .map(|(version, title)| {
            let mut snapshot = titled(EDITED, *version, title)["item"].clone();
            snapshot["fingerprint"] = wire(*version, title).fingerprint().into();
            snapshot
        })
        .collect();
    certified(scripted::json(
        200,
        &json!({ "data": data, "next_cursor": null }).to_string(),
    ))
}

/// The items and the histories read alone.
fn read_alone(server: &Scripted) -> Vec<String> {
    let mut read = server.paths();
    read.retain(|path| {
        path.starts_with("/items/") && path != "/items/bulk-get" && path != "/items/stats"
    });
    read
}

fn stopped(filled: &crate::Result<crate::HydrateReport>) -> bool {
    matches!(filled, Err(CoreError::CopyExpired { reason, .. }) if reason == crate::http::SERVER_RESTORED)
}

#[test]
fn a_refill_asks_nothing_more_for_answers_its_rows_settle_and_one_read_for_one_that_moved_on() {
    let refill = |unshown: usize, moved: bool| {
        let server = Scripted::start();
        let (core, mut rows) = folder(&server, 1_000);
        let print = wire(1, "before").fingerprint().unwrap();
        for row in &rows[1..=unshown] {
            answered(&core, row["item"]["id"].as_str().unwrap(), 1, &print);
        }
        if moved {
            answered(&core, EDITED, 2, &wire(2, "mine").fingerprint().unwrap());
            rows[0] = titled(EDITED, 4, "theirs");
        }
        server.on("/items", vec![page(rows, None)]);
        server.on(
            "/items/n0000/versions",
            vec![history(&[(1, "before"), (2, "mine"), (3, "theirs")])],
        );
        hydrate(&core).unwrap();
        (server.paths().len(), read_alone(&server))
    };
    let (asked, read) = refill(0, false);
    assert_eq!(read, Vec::<String>::new());
    assert_eq!(refill(100, false), (asked, vec![]));
    // The row the copy held at version 1 is compared by the same history.
    assert_eq!(refill(100, true).1, ["/items/n0000/versions"; 2]);
}

#[test]
fn a_refill_cut_at_the_history_of_an_answer_finds_the_restore_when_it_is_made_again() {
    let server = Scripted::start();
    let core = hidden(&server);
    server.on(
        "/items/n0000/versions",
        vec![
            history(&[(1, "before")]),
            certified(scripted::refusal(503, "unavailable")),
            history(&[(1, "before"), (2, "theirs"), (3, "theirs")]),
        ],
    );
    let cut = hydrate(&core);
    assert!(
        matches!(cut, Err(CoreError::Server { status: 503, .. })),
        "{cut:?}"
    );
    let again = hydrate(&core);
    assert!(stopped(&again), "{again:?}");
}

#[test]
fn a_refill_goes_on_where_the_key_no_longer_reads_the_item_of_an_answer_or_it_was_purged() {
    for (status, code) in [(403, "forbidden"), (404, "item_not_found")] {
        let server = Scripted::start();
        let core = hidden(&server);
        server.on("/items", vec![page(vec![], None)]);
        server.on(
            "/items/n0000",
            vec![certified(scripted::refusal(status, code))],
        );
        hydrate(&core).unwrap();
        assert!(read_alone(&server).contains(&"/items/n0000".to_string()));
        assert!(!store::restored::any_unseen(&core.conn().unwrap()).unwrap());
    }
}
