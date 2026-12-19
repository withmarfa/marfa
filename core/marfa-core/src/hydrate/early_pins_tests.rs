use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Value, json};

use super::test_support::{bulk, bulk_body, hydrate, pinned_copy};
use crate::scripted::{self, Answer, Scripted, Then};
use crate::{CoreError, SliceTier, store};

fn bulk_typed(rows: &[(&str, &str, i64)]) -> Answer {
    let mut body = bulk_body(
        &rows
            .iter()
            .map(|(id, _, _)| (*id, true))
            .collect::<Vec<_>>(),
    );
    for (at, (id, r#type, version)) in rows.iter().enumerate() {
        let mut item: Value = serde_json::from_str::<Value>(&scripted::item_payload(
            "item.updated",
            id,
            r#type,
            *version,
        ))
        .unwrap()["item"]
            .clone();
        item["properties"] = json!({"title": format!("{id} v{version}")});
        body["data"][at] = item;
    }
    scripted::certified(scripted::json(200, &body.to_string()))
}

#[test]
fn a_hydration_reads_every_pinned_row_before_the_first_page_of_a_listing() {
    let server = Scripted::start();
    let (core, _) = pinned_copy(&server, 0);
    for id in ["sys", "other"] {
        store::pin(&core.conn().unwrap(), id).unwrap();
    }
    server.on(
        "/items/bulk-get",
        vec![bulk_typed(&[
            ("sys", "system.folder", 1),
            ("other", "core.note", 1),
        ])],
    );
    server.on("/items", vec![scripted::json(500, "{}")]);

    assert!(hydrate(&core).is_err());

    let paths = server.paths();
    let bulk_at = paths.iter().position(|path| path == "/items/bulk-get");
    let page_at = paths.iter().position(|path| path == "/items");
    assert!(
        bulk_at.zip(page_at).is_some_and(|(bulk, page)| bulk < page),
        "{paths:?}"
    );
    let body: Value = serde_json::from_slice(&server.seen("/items/bulk-get")[0].body).unwrap();
    assert_eq!(body["ids"], json!(["other", "sys"]));
    assert_eq!(core.get("sys").unwrap().unwrap().r#type, "system.folder");
    assert_eq!(core.get("other").unwrap().unwrap().r#type, "core.note");
}

#[test]
fn a_pinned_row_that_changes_after_the_early_read_ends_at_the_newer_version() {
    let server = Scripted::start();
    let (core, _) = pinned_copy(&server, 0);
    store::pin(&core.conn().unwrap(), "sys").unwrap();
    server.on(
        "/items/bulk-get",
        vec![bulk_typed(&[("sys", "system.folder", 1)])],
    );
    let mut changed: Value = serde_json::from_str(&scripted::item_payload(
        "item.updated",
        "sys",
        "system.folder",
        2,
    ))
    .unwrap();
    changed["listed"] = true.into();
    let changed = changed.to_string();
    server.on(
        "/events",
        vec![
            scripted::stream(
                vec![scripted::copy_marker("stream_cursor", "10")],
                Then::End,
            ),
            scripted::stream(
                vec![
                    scripted::copy_marker("stream_cursor", "12"),
                    scripted::event("11", "item.updated", &changed),
                    scripted::copy_marker("stream_live", "12"),
                ],
                Then::End,
            ),
        ],
    );

    hydrate(&core).unwrap();

    assert_eq!(
        server.seen("/items/bulk-get").len(),
        1,
        "each pin is read once"
    );
    assert_eq!(core.get("sys").unwrap().unwrap().version, 2);
}

#[test]
fn an_early_read_does_not_replace_a_newer_row_a_listing_brought() {
    let server = Scripted::start();
    let (core, _) = pinned_copy(&server, 0);
    store::pin(&core.conn().unwrap(), "note").unwrap();
    server.on(
        "/items/bulk-get",
        vec![bulk_typed(&[("note", "core.note", 1)]), bulk_typed(&[])],
    );
    let payload: Value = serde_json::from_str(&scripted::item_payload(
        "item.updated",
        "note",
        "core.note",
        2,
    ))
    .unwrap();
    server.on(
        "/items",
        vec![scripted::certified(scripted::json(
            200,
            &json!({"data": [{
                "item": payload["item"],
                "metadata": payload["metadata"],
                "listed": true,
            }], "next_cursor": null})
            .to_string(),
        ))],
    );

    hydrate(&core).unwrap();

    assert_eq!(core.get("note").unwrap().unwrap().version, 2);
}

#[test]
fn a_hydration_reads_pinned_rows_a_hundred_to_a_request_and_each_once() {
    let server = Scripted::start();
    let (core, pinned) = pinned_copy(&server, 250);
    let answers: Vec<Answer> = pinned
        .chunks(100)
        .map(|ids| {
            let rows: Vec<(&str, bool)> = ids
                .iter()
                .map(|id| (id.as_str(), id != "pin-001"))
                .collect();
            bulk(&rows)
        })
        .collect();
    server.on("/items/bulk-get", answers);

    let report = hydrate(&core).unwrap();

    let asked = server.seen("/items/bulk-get");
    let mut sizes = Vec::new();
    let mut named = Vec::new();
    for seen in &asked {
        assert_eq!(seen.reach.as_deref(), Some(scripted::FENCE));
        let body: Value = serde_json::from_slice(&seen.body).unwrap();
        assert_eq!(body["include"], json!(["edges", "metadata", "hidden"]));
        let ids: Vec<String> = body["ids"]
            .as_array()
            .unwrap()
            .iter()
            .map(|id| id.as_str().unwrap().to_string())
            .collect();
        sizes.push(ids.len());
        named.extend(ids);
    }
    assert_eq!(
        sizes,
        [100, 100, 50],
        "the pinned rows were not read 100 to a request, each once"
    );
    assert_eq!(named, pinned);
    assert_eq!(report.items, 250);
    let conn = core.conn().unwrap();
    assert_eq!(
        store::pins(&conn).unwrap(),
        pinned,
        "a pin left out was dropped"
    );
    for (id, held) in [
        ("pin-000", true),
        ("pin-001", true),
        ("pin-100", true),
        ("pin-249", true),
    ] {
        assert_eq!(store::item_held(&conn, id).unwrap(), held, "{id}");
    }
    assert!(crate::reach::listed(&conn, "pin-000").unwrap());
    assert!(
        !crate::reach::listed(&conn, "pin-001").unwrap(),
        "the answer's listed was not kept for the row it pairs with"
    );
}

/// ureq 3.5.2 limits `read_to_string` and `read_to_vec` to 10 MiB by default.
#[test]
fn a_hydration_takes_a_read_of_pinned_rows_over_ten_mib() {
    let server = Scripted::start();
    let (core, pinned) = pinned_copy(&server, 12);
    let mut body = bulk_body(
        &pinned
            .iter()
            .map(|id| (id.as_str(), true))
            .collect::<Vec<_>>(),
    );
    for item in body["data"].as_array_mut().unwrap() {
        item["properties"]["body"] = "x".repeat(900_000).into();
    }
    let body = body.to_string();
    assert!(body.len() > 10 * 1024 * 1024);
    server.on(
        "/items/bulk-get",
        vec![scripted::certified(scripted::json(200, &body))],
    );

    assert_eq!(hydrate(&core).unwrap().items, 12);
}

#[test]
fn a_hydration_stopped_between_reads_of_pinned_rows_asks_for_no_more() {
    let server = Scripted::start();
    let (core, _) = pinned_copy(&server, 101);
    let before = core.status().unwrap().hydration;
    server.on(
        "/items/bulk-get",
        vec![
            Answer::Slow {
                after: std::time::Duration::from_millis(400),
                answer: Box::new(bulk(&[("pin-000", true)])),
            },
            bulk(&[("pin-100", true)]),
        ],
    );
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let hydrating = scope
            .spawn(|| core.hydrate_until(&["core.note".into()], SliceTier::Library, &[], &stop));
        server.wait_for("/items/bulk-get", 1, std::time::Duration::from_secs(5));
        stop.store(true, Ordering::Relaxed);
        assert!(matches!(
            hydrating.join().unwrap(),
            Err(CoreError::Canceled)
        ));
    });
    assert_eq!(
        server.seen("/items/bulk-get").len(),
        1,
        "a read of pinned rows was sent after the stop"
    );
    assert_eq!(core.status().unwrap().hydration, before);
    assert!(core.get("pin-000").unwrap().is_none());
    assert!(core.get("pin-100").unwrap().is_none());
}

#[test]
fn a_pinned_create_whose_answer_was_lost_is_read_from_the_server() {
    let server = Scripted::start();
    let (core, _) = pinned_copy(&server, 0);
    let queued = core
        .create_item(&crate::Draft {
            r#type: "core.note".into(),
            properties: serde_json::from_value(json!({"title": "sent", "body": "kept"})).unwrap(),
            ..Default::default()
        })
        .unwrap();
    let id = queued.item_id.unwrap();
    store::pin(&core.conn().unwrap(), &id).unwrap();
    let committed: Value =
        serde_json::from_str(&scripted::item_payload("item.updated", &id, "core.note", 2)).unwrap();
    let body = json!({
        "data": [committed["item"]],
        "metadata": [{"item_id": id, "tags": [], "extensions": {}}],
        "listed": [false],
    });
    server.on(
        "/items/bulk-get",
        vec![scripted::certified(scripted::json(200, &body.to_string()))],
    );

    hydrate(&core).unwrap();

    assert_eq!(
        server.seen("/items/bulk-get").len(),
        1,
        "the pinned create was not read"
    );
    assert_eq!(core.get(&id).unwrap().unwrap().version, 2);
}
