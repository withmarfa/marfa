use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Value, json};

use super::test_support::{bulk, hydrate, pinned_copy};
use crate::scripted::{self, Answer, Scripted, Then};
use crate::stop_tests::copy;
use crate::{Core, CoreError, Hydration, SliceTier, store};

#[test]
fn a_hydration_with_a_changed_catalog_repairs_unreadable_properties() {
    for damaged in [r#"{"title":"#, "[1]"] {
        let server = Scripted::start();
        let core = copy(&server);
        {
            let conn = core.conn().unwrap();
            store::replace_catalog(
                &conn,
                &marfa_rules::wire::WireCatalog {
                    types: vec![store::testing::wire_type("core.note", None, Some("title"))],
                    edge_types: vec![],
                },
            )
            .unwrap();
            store::put_server_item(
                &conn,
                &store::testing::note("damaged", "original", "body", "2026-01-01T00:00:00Z"),
                Some(&[]),
                &crate::catalog::load(&conn).unwrap(),
            )
            .unwrap();
            conn.execute(
                "UPDATE items SET properties = ?1 WHERE id = 'damaged'",
                [damaged],
            )
            .unwrap();
        }
        let before = store::catalog_version(&core.conn().unwrap()).unwrap();
        assert!(
            core.get_kept("damaged")
                .unwrap()
                .unwrap()
                .1
                .unreadable_properties
                .is_some()
        );
        server.on(
            "/types",
            vec![scripted::certified(scripted::types(&[
                ("core.note", None),
                ("user.late", Some("core.note")),
            ]))],
        );
        let payload: Value = serde_json::from_str(&scripted::item_payload(
            "item.updated",
            "damaged",
            "core.note",
            2,
        ))
        .unwrap();
        let page = json!({
            "data": [{
                "item": payload["item"],
                "metadata": payload["metadata"],
                "listed": true,
            }],
            "next_cursor": null,
        });
        server.on(
            "/items",
            vec![scripted::certified(scripted::json(200, &page.to_string()))],
        );
        server.on(
            "/events",
            vec![
                scripted::stream(
                    vec![scripted::copy_marker("stream_cursor", "10")],
                    Then::End,
                ),
                scripted::stream(
                    vec![
                        scripted::copy_marker("stream_cursor", "10"),
                        scripted::copy_marker("stream_live", "10"),
                    ],
                    Then::End,
                ),
            ],
        );

        assert_eq!(hydrate(&core).unwrap().items, 1);

        assert_ne!(
            store::catalog_version(&core.conn().unwrap()).unwrap(),
            before
        );
        assert!(core.item_type("user.late").is_ok());
        let repaired = core.get_shown("damaged").unwrap().unwrap();
        assert_eq!(repaired.0.properties["title"], "damaged");
        assert_eq!(repaired.0.version, 2);
        assert_eq!(repaired.1.unreadable_properties, None);
        assert!(!server.seen("/items").is_empty());
    }
}

fn page(ids: &[&str], next: Option<&str>) -> Answer {
    let data: Vec<Value> = ids
        .iter()
        .map(|id| {
            let payload: Value =
                serde_json::from_str(&scripted::item_payload("item.updated", id, "core.note", 1))
                    .unwrap();
            json!({"item": payload["item"], "metadata": payload["metadata"], "listed": true})
        })
        .collect();
    let body = json!({"data": data, "next_cursor": next});
    scripted::certified(scripted::json(200, &body.to_string()))
}

fn filling(
    server: &Scripted,
) -> (
    std::sync::Arc<Core>,
    std::sync::Arc<AtomicBool>,
    std::thread::JoinHandle<crate::Result<crate::HydrateReport>>,
) {
    let core = copy(server);
    {
        let conn = core.conn().unwrap();
        store::replace_catalog(&conn, &marfa_rules::builtin::catalog().unwrap()).unwrap();
        store::put_server_item(
            &conn,
            &store::testing::note("first", "first", "body", "2026-01-01T00:00:00Z"),
            Some(&[]),
            &crate::catalog::load(&conn).unwrap(),
        )
        .unwrap();
    }
    core.add_tag("first", "kept").unwrap();
    let ready = std::sync::Arc::new(AtomicBool::new(false));
    server.on(
        "/items",
        vec![
            page(&["first"], Some("2")),
            Answer::WaitFor {
                ready: std::sync::Arc::clone(&ready),
                answer: Box::new(page(&["second", "third"], None)),
            },
        ],
    );
    server.on(
        "/events",
        vec![
            scripted::stream(
                vec![scripted::copy_marker("stream_cursor", "10")],
                Then::End,
            ),
            scripted::stream(
                vec![
                    scripted::copy_marker("stream_cursor", "10"),
                    scripted::copy_marker("stream_live", "10"),
                ],
                Then::End,
            ),
        ],
    );
    let hydrating = {
        let core = std::sync::Arc::clone(&core);
        std::thread::spawn(move || hydrate(&core))
    };
    server.wait_for("/items", 2, std::time::Duration::from_secs(10));
    let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while core.status().unwrap().items_listed != Some(1) {
        assert!(
            std::time::Instant::now() < until,
            "the first page never reached the copy"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    (core, ready, hydrating)
}

#[test]
fn a_hydration_asks_for_the_next_page_while_it_writes_the_one_before() {
    let server = Scripted::start();
    let core = copy(&server);
    let ready = std::sync::Arc::new(AtomicBool::new(false));
    server.on(
        "/items",
        vec![
            Answer::WaitFor {
                ready: std::sync::Arc::clone(&ready),
                answer: Box::new(page(&["first"], Some("2"))),
            },
            page(&["second"], None),
        ],
    );
    server.on(
        "/events",
        vec![
            scripted::stream(
                vec![scripted::copy_marker("stream_cursor", "10")],
                Then::End,
            ),
            scripted::stream(
                vec![
                    scripted::copy_marker("stream_cursor", "10"),
                    scripted::copy_marker("stream_live", "10"),
                ],
                Then::End,
            ),
        ],
    );
    let hydrating = {
        let core = std::sync::Arc::clone(&core);
        std::thread::spawn(move || hydrate(&core))
    };
    server.wait_for("/items", 1, std::time::Duration::from_secs(10));
    let store = core.conn().unwrap();
    ready.store(true, Ordering::SeqCst);
    server.wait_for("/items", 2, std::time::Duration::from_secs(5));
    drop(store);
    assert_eq!(hydrating.join().unwrap().unwrap().items, 2);
}

#[test]
fn a_hydration_stopped_while_it_writes_a_page_ends_without_waiting_on_the_next() {
    let server = Scripted::start();
    let core = copy(&server);
    let ready = std::sync::Arc::new(AtomicBool::new(false));
    server.on(
        "/items",
        vec![
            Answer::WaitFor {
                ready: std::sync::Arc::clone(&ready),
                answer: Box::new(page(&["first"], Some("2"))),
            },
            Answer::Stall,
        ],
    );
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let hydrating = {
        let (core, stop) = (std::sync::Arc::clone(&core), std::sync::Arc::clone(&stop));
        std::thread::spawn(move || {
            core.hydrate_until(&["core.note".into()], SliceTier::Library, &[], &stop)
        })
    };
    server.wait_for("/items", 1, std::time::Duration::from_secs(10));
    let store = core.conn().unwrap();
    ready.store(true, Ordering::SeqCst);
    server.wait_for("/items", 2, std::time::Duration::from_secs(5));
    stop.store(true, Ordering::SeqCst);
    drop(store);
    let stopped = std::time::Instant::now();
    assert_eq!(hydrating.join().unwrap(), Err(CoreError::Canceled));
    assert!(
        stopped.elapsed() < std::time::Duration::from_secs(5),
        "the stop waited on the request for the next page"
    );
    assert_eq!(core.status().unwrap().items_listed, Some(1));
}

#[test]
fn a_hydration_stopped_while_it_writes_a_page_asks_for_no_more_edges_of_the_next() {
    let server = Scripted::start();
    let core = copy(&server);
    let ready = std::sync::Arc::new(AtomicBool::new(false));
    let edges_ready = std::sync::Arc::new(AtomicBool::new(false));
    let Answer::Json { body, .. } = page(&["a", "b", "c"], None) else {
        unreachable!()
    };
    let mut overflowing: Value = serde_json::from_str(&body).unwrap();
    for row in overflowing["data"].as_array_mut().unwrap() {
        row["item"]["edges"] = json!({"references": {"data": [], "next_cursor": "more"}});
    }
    server.on(
        "/items",
        vec![
            Answer::WaitFor {
                ready: std::sync::Arc::clone(&ready),
                answer: Box::new(page(&["first"], Some("2"))),
            },
            scripted::certified(scripted::json(200, &overflowing.to_string())),
        ],
    );
    let no_more = || scripted::certified(scripted::json(200, r#"{"data":[],"next_cursor":null}"#));
    server.on(
        "/items/a/edges",
        vec![Answer::WaitFor {
            ready: std::sync::Arc::clone(&edges_ready),
            answer: Box::new(no_more()),
        }],
    );
    server.on("/items/b/edges", vec![no_more()]);
    server.on("/items/c/edges", vec![no_more()]);
    let stop = std::sync::Arc::new(AtomicBool::new(false));
    let hydrating = {
        let (core, stop) = (std::sync::Arc::clone(&core), std::sync::Arc::clone(&stop));
        std::thread::spawn(move || {
            core.hydrate_until(&["core.note".into()], SliceTier::Library, &[], &stop)
        })
    };
    server.wait_for("/items", 1, std::time::Duration::from_secs(10));
    let store = core.conn().unwrap();
    ready.store(true, Ordering::SeqCst);
    server.wait_for("/items/a/edges", 1, std::time::Duration::from_secs(5));
    stop.store(true, Ordering::SeqCst);
    drop(store);
    assert_eq!(hydrating.join().unwrap(), Err(CoreError::Canceled));
    edges_ready.store(true, Ordering::SeqCst);
    let until = std::time::Instant::now() + std::time::Duration::from_millis(500);
    while std::time::Instant::now() < until {
        assert!(
            server.seen("/items/b/edges").is_empty(),
            "the page read ahead kept asking for edges after the hydration stopped"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(server.seen("/items/c/edges").is_empty());
}

#[test]
fn a_copy_filling_up_answers_what_it_holds_and_says_it_is_partial() {
    let server = Scripted::start();
    server.on(
        "/items/stats",
        vec![scripted::json(200, r#"{"core.note":3}"#)],
    );
    let (core, ready, hydrating) = filling(&server);

    let listed = core
        .list(&crate::ListFilters::default(), crate::Sort::default())
        .unwrap();
    assert_eq!(listed.completeness, crate::Completeness::Partial);
    assert_eq!(
        listed
            .rows
            .iter()
            .map(|item| item.id.as_str())
            .collect::<Vec<_>>(),
        vec!["first"]
    );
    let found = core
        .search("first", &crate::SearchFilters::default(), 10)
        .unwrap();
    assert_eq!(found.completeness, crate::Completeness::Partial);
    assert_eq!(found.rows.len(), 1);
    let held = core.get("first").unwrap().unwrap();
    assert_eq!(
        held.tags,
        vec!["kept".to_string()],
        "a row taken while the copy fills did not show the tag waiting on it"
    );
    assert_eq!(
        core.get("second"),
        Err(CoreError::HydrationIncomplete),
        "a row not given yet was answered as absent"
    );
    let status = core.status().unwrap();
    assert_eq!(status.items, 1);
    assert_eq!(status.items_listed, Some(1));
    assert_eq!(status.items_expected, Some(3));

    ready.store(true, Ordering::SeqCst);
    assert_eq!(hydrating.join().unwrap().unwrap().items, 3);

    let listed = core
        .list(&crate::ListFilters::default(), crate::Sort::default())
        .unwrap();
    assert_eq!(listed.completeness, crate::Completeness::Complete);
    assert_eq!(listed.rows.len(), 3);
    assert_eq!(
        core.get("first").unwrap().unwrap().tags,
        vec!["kept".to_string()],
        "the queue laid over the row more than once"
    );
    // The witness for the refusal above: a whole copy answers a row it does not hold as absent.
    assert_eq!(core.get("fourth"), Ok(None));
    assert_eq!(core.status().unwrap().items_expected, None);
}

#[test]
fn a_copy_filling_up_reports_the_rows_its_listings_brought_apart_from_pins_and_the_queue() {
    let server = Scripted::start();
    let core = copy(&server);
    store::replace_catalog(
        &core.conn().unwrap(),
        &marfa_rules::builtin::catalog().unwrap(),
    )
    .unwrap();
    core.create_item(&crate::Draft {
        r#type: "core.note".into(),
        properties: serde_json::from_value(json!({"title": "waiting", "body": "unsent"})).unwrap(),
        ..Default::default()
    })
    .unwrap();
    store::pin(&core.conn().unwrap(), "pinned").unwrap();
    server.on(
        "/items/stats",
        vec![scripted::json(200, r#"{"core.note":2}"#)],
    );
    server.on("/items", vec![page(&["first", "second"], None)]);
    server.on("/items/bulk-get", vec![bulk(&[("pinned", false)])]);
    let ready = std::sync::Arc::new(AtomicBool::new(false));
    server.on(
        "/events",
        vec![
            scripted::stream(
                vec![scripted::copy_marker("stream_cursor", "10")],
                Then::End,
            ),
            scripted::stream(
                vec![
                    scripted::copy_marker("stream_cursor", "10"),
                    scripted::copy_marker("stream_live", "10"),
                ],
                Then::End,
            ),
            Answer::WaitFor {
                ready: std::sync::Arc::clone(&ready),
                answer: Box::new(scripted::stream(
                    vec![
                        scripted::copy_marker("stream_cursor", "10"),
                        scripted::copy_marker("stream_live", "10"),
                    ],
                    Then::End,
                )),
            },
        ],
    );
    let hydrating = {
        let core = std::sync::Arc::clone(&core);
        std::thread::spawn(move || hydrate(&core))
    };
    server.wait_for("/events", 3, std::time::Duration::from_secs(10));

    let status = core.status().unwrap();
    assert_eq!(status.hydration, Hydration::InProgress);
    // The witness: `items` counts the pin and the waiting create, so set against the server's count it passes the whole.
    assert_eq!(status.items, 4);
    assert_eq!(
        (status.items_listed, status.items_expected),
        (Some(2), Some(2)),
        "the rows the listings brought counted a pin or a waiting create"
    );

    ready.store(true, Ordering::SeqCst);
    hydrating.join().unwrap().unwrap();
    let status = core.status().unwrap();
    assert_eq!((status.items_listed, status.items_expected), (None, None));
}

#[test]
fn a_copy_filling_up_reports_no_expected_count_where_the_server_gave_none() {
    let server = Scripted::start();
    let (core, ready, hydrating) = filling(&server);
    let status = core.status().unwrap();
    assert_eq!(status.hydration, crate::Hydration::InProgress);
    assert_eq!(status.items_expected, None);
    ready.store(true, Ordering::SeqCst);
    assert!(hydrating.join().unwrap().is_ok());
}

#[test]
fn a_finished_hydration_has_nothing_to_ask_of_read_only() {
    let server = Scripted::start();
    let (core, _) = pinned_copy(&server, 0);
    let every = std::time::Duration::from_secs(60);
    store::meta_delete(&core.conn().unwrap(), store::META_READ_ONLY_READ).unwrap();
    assert!(store::read_only_owed(&core.conn().unwrap(), every).unwrap());

    hydrate(&core).unwrap();

    assert!(!store::read_only_owed(&core.conn().unwrap(), every).unwrap());
}
