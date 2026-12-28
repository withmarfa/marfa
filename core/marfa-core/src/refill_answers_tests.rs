use std::sync::Arc;

use serde_json::{Value, json};

use crate::hydrate_refill_tests::{TOO_OLD, head, hydrate, page, put, replay, row};
use crate::scripted::{self, Answer, Scripted, certified};
use crate::stop_tests::{copy, holding_a_catalog};
use crate::{Core, CoreError, store};

fn id(at: usize) -> String {
    format!("n{at:04}")
}

fn titled(at: usize, version: i64, title: &str) -> Value {
    let mut row = row(&id(at), version, &[]);
    row["item"]["properties"]["title"] = title.into();
    row
}

fn print(at: usize, version: i64, title: &str) -> String {
    let item: crate::wire::WireItem =
        serde_json::from_value(titled(at, version, title)["item"].clone()).unwrap();
    item.fingerprint().unwrap()
}

fn event(cursor: usize, kind: &str, row: &Value) -> String {
    let mut payload = row.clone();
    payload["event_type"] = kind.into();
    scripted::event(&cursor.to_string(), kind, &payload.to_string())
}

/// The folder's edits of an item, each made from the one before, that took it from version 1 to `last`.
fn saved(core: &Core, at: usize, last: i64) {
    let conn = core.conn().unwrap();
    for version in 2..=last {
        let base = match version {
            2 => "before".to_string(),
            _ => mine(version - 1),
        };
        conn.execute(
            "INSERT INTO answer_receipts
               (write_id, subject, id, version, updated_at, removal, answered_at, seen,
                fingerprint, kind, base, base_version, base_fingerprint)
             VALUES (?1, 'item', ?2, ?3, '2026-01-01T00:00:00Z', 0, ?4, 0, ?5, 'update_item',
                     'proven', ?6, ?7)",
            rusqlite::params![
                format!("{}-{version}", id(at)),
                id(at),
                version,
                store::now_millis() - 10_000 + version,
                print(at, version, &mine(version)),
                version - 1,
                print(at, version - 1, &base),
            ],
        )
        .unwrap();
    }
}

fn mine(version: i64) -> String {
    format!("mine {version}")
}

fn bound(server: &Scripted, core: &Core, at: usize) {
    let conn = core.conn().unwrap();
    conn.execute(
        "INSERT INTO folder_files (path, item_id, content_hash, links, edge_lines, seen_at)
         VALUES (?1 || '.md', ?1, 'h', '[]', '[]', '2026-01-01T00:00:00Z')",
        [id(at)],
    )
    .unwrap();
    store::pin(&conn, &id(at)).unwrap();
    let none = json!({ "data": [], "metadata": [], "listed": [] });
    server.on(
        "/items/bulk-get",
        vec![certified(scripted::json(200, &none.to_string()))],
    );
}

fn held(core: &Core, at: usize) -> bool {
    let conn = core.conn().unwrap();
    let records = crate::folder::state::records_of(&conn, &id(at)).unwrap();
    records.iter().any(|record| record.bound.unproven())
}

/// A folder's whole copy of `count` items at version 1, whose last event is 40, of an item none of them is.
fn folder(server: &Scripted, count: usize) -> Arc<Core> {
    let core = copy(server);
    holding_a_catalog(&core);
    let rows: Vec<Value> = (0..count).map(|at| titled(at, 1, "before")).collect();
    put(&core, &rows);
    let conn = core.conn().unwrap();
    store::meta_set(&conn, crate::folder::settings_file::META_FOLDER, "f").unwrap();
    store::set_cursor(&conn, "40", None).unwrap();
    drop(conn);
    core
}

fn last_taken() -> String {
    event(40, "item.updated", &titled(9_999, 1, "elsewhere"))
}

/// The server's log since the copy's last event, `None` where it let go of that event.
fn log(server: &Scripted, core: &Core, since: Option<Vec<String>>) {
    let Some(since) = since else {
        server.on("/events", vec![head("60"), replay(vec![], "60")]);
        return;
    };
    let mut taken = titled(9_999, 1, "elsewhere");
    taken["event_type"] = "item.updated".into();
    let taken: crate::wire::EventPayload = serde_json::from_value(taken).unwrap();
    let taken = store::restored::event_print("item.updated", &taken);
    store::restored::set_anchor(&core.conn().unwrap(), "40", &taken).unwrap();
    let mut events = vec![last_taken()];
    events.extend(since);
    server.on(
        "/events",
        vec![
            head("60"),
            replay(vec![last_taken()], "60"),
            replay(vec![], "60"),
            replay(events, "60"),
        ],
    );
}

fn listed(server: &Scripted, rows: Vec<Value>) {
    server.on("/items", vec![page(rows, None)]);
}

fn history(at: usize, versions: &[(i64, &str)]) -> Answer {
    let data: Vec<Value> = versions
        .iter()
        .map(|(version, title)| {
            let mut snapshot = titled(at, *version, title)["item"].clone();
            snapshot["fingerprint"] = print(at, *version, title).into();
            snapshot
        })
        .collect();
    certified(scripted::json(
        200,
        &json!({ "data": data, "next_cursor": null }).to_string(),
    ))
}

fn gone() -> Answer {
    certified(scripted::refusal(404, "item_not_found"))
}

/// The items and the histories read alone.
fn read_alone(server: &Scripted) -> Vec<String> {
    let mut read = server.paths();
    read.retain(|path| path.starts_with("/items/n"));
    read
}

fn unshown(core: &Core) -> usize {
    store::restored::unjudged_receipts(&core.conn().unwrap())
        .unwrap()
        .len()
}

fn stopped<T: std::fmt::Debug>(filled: &crate::Result<T>) -> bool {
    matches!(filled, Err(CoreError::CopyExpired { reason, .. }) if reason == crate::http::SERVER_RESTORED)
}

/// Fills the copy again of a server where another client edited every item since, after `saves` of each, and answers the requests it made and what it read alone.
fn asked(count: usize, saves: i64, logged: bool) -> (usize, Vec<String>) {
    let server = Scripted::start();
    let core = folder(&server, count);
    let mut events = Vec::new();
    for at in 0..count {
        saved(&core, at, 1 + saves);
        for version in 2..=1 + saves {
            events.push(event(
                41 + events.len(),
                "item.updated",
                &titled(at, version, &mine(version)),
            ));
        }
        let mut versions = vec![(1, "before".to_string())];
        versions.extend((2..=1 + saves).map(|version| (version, mine(version))));
        let versions: Vec<_> = versions.iter().map(|(at, text)| (*at, &**text)).collect();
        server.on(
            &format!("/items/{}/versions", id(at)),
            vec![history(at, &versions)],
        );
    }
    log(&server, &core, logged.then_some(events));
    listed(
        &server,
        (0..count)
            .map(|at| titled(at, 2 + saves, "theirs"))
            .collect(),
    );
    hydrate(&core).unwrap();
    assert_eq!(unshown(&core), 0);
    (server.asked(), read_alone(&server))
}

#[test]
fn a_refill_reads_the_log_once_for_every_unshown_save_and_a_history_for_each_item_it_let_go() {
    let (nothing, read) = asked(3, 0, true);
    assert_eq!(read, Vec::<String>::new());
    // The log, and the root the read of it is admitted by.
    assert_eq!(asked(3, 5, true), (nothing + 2, vec![]));
    assert_eq!(
        asked(3, 5, false).1,
        [0, 1, 2].map(|at| format!("/items/{}/versions", id(at)))
    );
}

#[test]
fn a_refill_asks_nothing_for_a_write_whose_row_it_brought_as_the_answer_gave_it() {
    let refill = |unshown: usize| {
        let server = Scripted::start();
        let core = folder(&server, 100);
        let mut rows: Vec<Value> = (0..100).map(|at| titled(at, 1, "before")).collect();
        for (at, row) in rows.iter_mut().enumerate().take(unshown) {
            saved(&core, at, 3);
            *row = titled(at, 3, &mine(3));
        }
        log(&server, &core, Some(vec![]));
        listed(&server, rows);
        hydrate(&core).unwrap();
        (server.asked(), read_alone(&server))
    };
    assert_eq!(refill(100), refill(0));
}

#[test]
fn a_refill_a_limit_ends_among_the_histories_reads_only_the_rest_when_it_is_made_again() {
    let server = Scripted::start();
    let core = folder(&server, 4);
    let texts = [(1, "before"), (2, "mine 2")];
    for at in 0..4 {
        saved(&core, at, 2);
        server.on(
            &format!("/items/{}/versions", id(at)),
            vec![history(at, &texts)],
        );
    }
    server.on(
        "/items/n0002/versions",
        vec![
            certified(scripted::refusal(429, "rate_limited")),
            history(2, &texts),
        ],
    );
    log(&server, &core, None);
    listed(&server, (0..4).map(|at| titled(at, 4, "theirs")).collect());
    let limited = hydrate(&core);
    assert!(limited.is_err_and(|error| error.is_limit_named()));
    assert_eq!(read_alone(&server).len(), 3);
    hydrate(&core).unwrap();
    assert_eq!(
        read_alone(&server)[3..],
        [2, 3].map(|at| format!("/items/{}/versions", id(at)))
    );
}

#[test]
fn a_refill_cut_at_the_history_of_an_answer_finds_the_restore_when_it_is_made_again() {
    let server = Scripted::start();
    let core = folder(&server, 1);
    saved(&core, 0, 2);
    server.on(
        "/items/n0000/versions",
        vec![
            certified(scripted::refusal(503, "unavailable")),
            history(0, &[(1, "before"), (2, "theirs"), (3, "theirs")]),
        ],
    );
    log(&server, &core, None);
    listed(&server, vec![titled(0, 4, "theirs")]);
    let cut = hydrate(&core);
    assert!(
        matches!(cut, Err(CoreError::Server { status: 503, .. })),
        "{cut:?}"
    );
    let again = hydrate(&core);
    assert!(stopped(&again), "{again:?}");
}

#[test]
fn a_refill_judges_again_what_a_cut_one_judged_where_it_starts_afresh_or_takes_a_purge() {
    let theirs = |at, version| event(at, "item.updated", &titled(0, version, "theirs"));
    let purge = event(61, "item.purged", &titled(0, 4, "theirs"));
    let goes_on = |events| vec![replay(vec![], "70"), replay(events, "70")];
    for (since, again) in [
        (goes_on(vec![theirs(61, 5)]), false),
        (goes_on(vec![purge, theirs(62, 4)]), true),
        (vec![aged("70"), replay(vec![], "70")], true),
    ] {
        let server = Scripted::start();
        let core = folder(&server, 2);
        for at in 0..2 {
            saved(&core, at, 2);
        }
        let kept = [(1, "before"), (2, "mine 2"), (3, "theirs")];
        let refused = certified(scripted::refusal(503, "unavailable"));
        server.on("/items/n0000/versions", vec![history(0, &kept)]);
        server.on("/items/n0001/versions", vec![refused, history(1, &kept)]);
        log(&server, &core, None);
        listed(&server, (0..2).map(|at| titled(at, 4, "theirs")).collect());
        hydrate(&core).unwrap_err();
        assert_eq!(unshown(&core), 1);

        let restored = history(0, &[(1, "before"), (2, "theirs"), (3, "theirs")]);
        server.on("/items/n0000/versions", vec![restored]);
        server.on("/items/n0000", vec![whole(titled(0, 4, "theirs"))]);
        let mut events = vec![head("70")];
        events.extend(since);
        server.on("/events", events);
        assert_eq!(stopped(&hydrate(&core)), again);
    }
}

/// An item read alone.
fn whole(mut row: Value) -> Answer {
    row["item"]["edges"] = json!({});
    certified(scripted::json(200, &row.to_string()))
}

#[test]
fn an_event_shows_no_write_to_an_item_that_was_purged_after_it() {
    for purged in [false, true] {
        let server = Scripted::start();
        let core = folder(&server, 1);
        saved(&core, 0, 2);
        let mine = titled(0, 2, "mine 2");
        let mut events = vec![event(41, "item.updated", &mine)];
        if purged {
            events.push(event(42, "item.purged", &mine));
            events.push(event(43, "item.created", &titled(0, 1, "before")));
        }
        log(&server, &core, Some(events));
        listed(&server, vec![titled(0, 3, "theirs")]);
        server.on(
            "/items/n0000/versions",
            vec![history(0, &[(1, "before"), (2, "theirs")])],
        );
        assert_eq!(stopped(&hydrate(&core)), purged);
    }
}

#[test]
fn a_log_longer_than_one_opening_is_read_on_from_the_last_event() {
    let server = Scripted::start();
    let core = folder(&server, 1);
    core.watch.set_follow_pace(crate::catch_up::Pace {
        whole_stream: std::time::Duration::from_millis(300),
        ..crate::catch_up::PACE
    });
    saved(&core, 0, 2);
    log(&server, &core, Some(vec![]));
    let mine = event(41, "item.updated", &titled(0, 2, "mine 2"));
    let other = event(42, "item.updated", &titled(9_998, 1, "elsewhere"));
    let cut = scripted::stream(
        vec![
            scripted::copy_marker("stream_cursor", "60"),
            last_taken(),
            mine,
            other.clone(),
        ],
        scripted::Then::Hold {
            keepalive: None,
            lasting: None,
        },
    );
    server.on(
        "/events",
        vec![
            head("60"),
            replay(vec![last_taken()], "60"),
            replay(vec![last_taken()], "60"),
            replay(vec![], "60"),
            cut,
            replay(vec![other], "60"),
        ],
    );
    listed(&server, vec![titled(0, 3, "theirs")]);
    hydrate(&core).unwrap();
    assert_eq!(read_alone(&server), Vec::<String>::new());
    let from: Vec<_> = server.seen("/events")[4..]
        .iter()
        .map(|seen| seen.last_event_id.clone())
        .collect();
    assert_eq!(from, [Some("39".into()), Some("41".into())]);
}

#[test]
fn an_answer_to_an_item_the_server_does_not_give_waits_for_a_refill_that_brings_it() {
    let server = Scripted::start();
    let core = folder(&server, 2);
    // Only the first has a file, which its answer guards.
    bound(&server, &core, 0);
    for at in 0..2 {
        saved(&core, at, 3);
        server.on(&format!("/items/{}", id(at)), vec![gone()]);
    }
    log(&server, &core, None);
    listed(&server, vec![]);
    hydrate(&core).unwrap();
    assert_eq!(read_alone(&server), ["/items/n0000", "/items/n0001"]);
    assert_eq!(unshown(&core), 1);

    crate::reach::owe_refill(&core.conn().unwrap()).unwrap();
    log(&server, &core, None);
    hydrate(&core).unwrap();
    assert_eq!(read_alone(&server).len(), 2, "asked again");
    assert!(!store::restored::any_unseen(&core.conn().unwrap()).unwrap());

    crate::reach::owe_refill(&core.conn().unwrap()).unwrap();
    log(&server, &core, None);
    listed(&server, vec![titled(0, 4, "theirs")]);
    server.on(
        "/items/n0000/versions",
        vec![history(0, &[(1, "before"), (2, "theirs"), (3, "theirs")])],
    );
    assert!(stopped(&hydrate(&core)));
}

#[test]
fn an_event_that_brings_an_item_back_has_the_answer_that_waited_for_it_judged() {
    let server = Scripted::start();
    let core = folder(&server, 1);
    bound(&server, &core, 0);
    saved(&core, 0, 2);
    server.on("/items/n0000", vec![gone()]);
    log(&server, &core, None);
    listed(&server, vec![]);
    hydrate(&core).unwrap();
    assert_eq!(unshown(&core), 1);

    let theirs = titled(0, 3, "theirs");
    let back = event(61, "item.updated", &theirs);
    server.on("/events", vec![replay(vec![back], "61")]);
    server.on("/items/n0000", vec![whole(theirs)]);
    let restored = history(0, &[(1, "before"), (2, "theirs")]);
    server.on("/items/n0000/versions", vec![restored]);
    assert!(stopped(&core.catch_up()));
}

fn aged(at: &str) -> Answer {
    let frames = vec![scripted::copy_marker("stream_cursor", at), TOO_OLD.into()];
    scripted::stream(frames, scripted::Then::End)
}

#[test]
fn a_refill_holds_the_file_of_a_shown_edit_whose_version_the_history_does_not_show() {
    let refused = || certified(scripted::refusal(403, "forbidden"));
    for caught_up in [true, false] {
        for told in [history(0, &[(6, "theirs")]), refused()] {
            shown_edit_held(told, caught_up);
        }
    }
}

/// `caught_up`: a catch-up found that the log let go of the cursor, and not the hydration.
fn shown_edit_held(told: Answer, caught_up: bool) {
    let server = Scripted::start();
    let core = folder(&server, 1);
    bound(&server, &core, 0);
    saved(&core, 0, 2);
    put(&core, &[titled(0, 2, "mine 2")]);
    let conn = core.conn().unwrap();
    conn.execute("UPDATE answer_receipts SET seen = 1", [])
        .unwrap();
    drop(conn);
    if caught_up {
        server.on("/events", vec![aged("60")]);
        core.catch_up().unwrap_err();
        log(&server, &core, None);
    } else {
        server.on(
            "/events",
            vec![head("60"), aged("60"), replay(vec![], "60")],
        );
    }
    listed(&server, vec![titled(0, 7, "theirs")]);
    server.on("/items/n0000/versions", vec![told]);
    hydrate(&core).unwrap();
    assert!(held(&core, 0));
}

#[test]
fn a_refill_holds_no_file_where_only_the_version_before_the_edit_left_the_history() {
    let server = Scripted::start();
    let core = folder(&server, 1);
    bound(&server, &core, 0);
    saved(&core, 0, 2);
    let conn = core.conn().unwrap();
    conn.execute("UPDATE answer_receipts SET base = 'unproven'", [])
        .unwrap();
    drop(conn);
    log(&server, &core, None);
    listed(&server, vec![titled(0, 4, "theirs")]);
    let kept = history(0, &[(2, "mine 2"), (3, "theirs")]);
    server.on("/items/n0000/versions", vec![kept]);
    hydrate(&core).unwrap();
    assert!(!held(&core, 0));
    assert_eq!(read_alone(&server), ["/items/n0000/versions"]);
}

#[test]
fn a_refill_holds_a_file_for_its_shown_save_only_where_the_history_holds_no_later_one() {
    for (shown, other, held_there, holds) in [
        (2, 3, vec![(3, "mine 3")], false),
        (2, 3, vec![(4, "theirs")], true),
        (3, 2, vec![(2, "mine 2")], true),
    ] {
        let server = Scripted::start();
        let core = folder(&server, 1);
        bound(&server, &core, 0);
        saved(&core, 0, 3);
        put(&core, &[titled(0, shown, &mine(shown))]);
        let conn = core.conn().unwrap();
        conn.execute(
            "UPDATE answer_receipts SET seen = (version <> ?1), base = 'unproven'",
            [other],
        )
        .unwrap();
        drop(conn);
        log(&server, &core, None);
        listed(&server, vec![titled(0, 5, "theirs")]);
        server.on("/items/n0000/versions", vec![history(0, &held_there)]);
        hydrate(&core).unwrap();
        assert_eq!(held(&core, 0), holds, "{shown} shown, {held_there:?}");
    }
}
