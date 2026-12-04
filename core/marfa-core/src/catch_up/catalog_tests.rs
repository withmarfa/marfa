use super::test_support::*;
use super::*;
use crate::CatchUpFailed;
use crate::scripted::{Answer, Scripted, Then, event, refusal};
use std::sync::Arc;
use std::sync::atomic::Ordering;

#[cfg(debug_assertions)]
fn status_catalog(group: &str) -> WireCatalog {
    WireCatalog {
        types: vec![
            serde_json::from_value(serde_json::json!({
                "id": NOTE,
                "fields": {"stage": {"type": "status", "status_values": [
                    {"value": "doing", "group": group}
                ]}}
            }))
            .unwrap(),
        ],
        edge_types: vec![],
    }
}

#[cfg(debug_assertions)]
#[test]
fn a_catalog_that_moves_the_slice_commits_with_the_expiry_it_owes() {
    let server = Scripted::start();
    let (dir, core) = hydrated(&server);
    {
        let conn = core.conn().unwrap();
        store::replace_catalog(&conn, &status_catalog("in_progress")).unwrap();
        store::meta_set(
            &conn,
            store::META_SLICE_QUERY,
            r#"{"filter":"status_group eq \"in_progress\""}"#,
        )
        .unwrap();
    }
    let context = Context::capture(&core.conn().unwrap()).unwrap();
    let held_version = store::catalog_version(&core.conn().unwrap()).unwrap();
    let point = format!("catalog-adopt-expiring:{:p}", &*core);
    crate::fault::arm(&point);
    let worker = Arc::clone(&core);
    let run = thread::spawn(move || {
        let mut changed = false;
        let adopted = crate::busy::retrying(&worker.conn, &AtomicBool::new(false), || {
            adopt(&worker, &context, &status_catalog("done"), &mut changed)
        });
        (adopted, changed)
    });
    wait_until("the adoption never reached its expiry", || {
        crate::fault::waiting(&point) > 0
    });
    let other = rusqlite::Connection::open(dir.path().join("core.sqlite")).unwrap();
    other.busy_timeout(Duration::ZERO).unwrap();
    assert_eq!(
        store::catalog_version(&other).unwrap(),
        held_version,
        "the new catalog was committed before the expiry it owes"
    );
    let refused = store::meta_set(&other, "another-program", "1");
    assert!(
        matches!(refused, Err(CoreError::StoreBusy(_))),
        "another program's commit landed between the catalog and its expiry: {refused:?}"
    );
    crate::fault::release(&point);
    let (adopted, changed) = run.join().unwrap();
    assert!(
        matches!(&adopted, Err(CoreError::CopyExpired { reason, .. }) if reason == "catalog_changed"),
        "{adopted:?}"
    );
    assert!(changed);
    assert!(reach::expired(&other).unwrap());
    assert_ne!(store::catalog_version(&other).unwrap(), held_version);
}

fn at_head() -> Answer {
    stream(
        vec![stream_cursor("10"), stream_live(Some("10"))],
        Then::End,
    )
}

fn registered() -> Answer {
    types(&[(NOTE, None), ("user.late", Some(NOTE))])
}

#[test]
fn a_catch_up_says_whether_it_changed_the_catalog() {
    let server = Scripted::start();
    server.on("/types", vec![types(&[(NOTE, None)]), registered()]);
    server.on("/events", vec![at_head()]);
    let (_dir, core) = hydrated(&server);
    assert!(
        !core.catch_up().unwrap().catalog_changed,
        "a catch-up that read the catalog the copy holds said it changed"
    );
    assert!(
        core.catch_up().unwrap().catalog_changed,
        "a catch-up that changed the catalog did not say so"
    );
}

#[test]
fn a_changed_catalog_catches_up_past_unreadable_properties_and_repairs_them() {
    for damaged in [r#"{"title":"#, "[1]"] {
        let server = Scripted::start();
        server.on("/types", vec![registered()]);
        server.on(
            "/events",
            vec![
                stream(
                    vec![
                        event(
                            "11",
                            "item.created",
                            &item_payload("item.created", "neighbor", NOTE, 1),
                        ),
                        stream_live(Some("11")),
                    ],
                    Then::End,
                ),
                stream(
                    vec![
                        event(
                            "12",
                            "item.updated",
                            &item_payload("item.updated", "damaged", NOTE, 2),
                        ),
                        stream_live(Some("12")),
                    ],
                    Then::End,
                ),
            ],
        );
        let (_dir, core) = hydrated(&server);
        {
            let conn = core.conn().unwrap();
            let row = store::testing::note("damaged", "original", "body", "2026-01-01T00:00:00Z");
            store::put_server_item(
                &conn,
                &row,
                Some(&["genuinetag".into()]),
                &crate::catalog::load(&conn).unwrap(),
            )
            .unwrap();
            conn.execute(
                "UPDATE items SET properties = ?1 WHERE id = 'damaged'",
                [damaged],
            )
            .unwrap();
        }
        let why = core
            .get_kept("damaged")
            .unwrap()
            .unwrap()
            .1
            .unreadable_properties
            .unwrap();

        let report = core.catch_up().unwrap();

        assert!(report.catalog_changed);
        assert!(core.get("neighbor").unwrap().is_some());
        assert_eq!(stored_cursor(&core).as_deref(), Some("11"));
        assert!(core.item_type("user.late").is_ok());
        let kept = core.get_kept("damaged").unwrap().unwrap();
        assert!(kept.0.properties.is_empty());
        assert_eq!(kept.1.unreadable_properties, Some(why));
        let raw: String = core
            .conn()
            .unwrap()
            .query_row(
                "SELECT properties FROM items WHERE id = 'damaged'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(raw, damaged);

        assert!(!core.catch_up().unwrap().catalog_changed);
        let repaired = core.get_shown("damaged").unwrap().unwrap();
        assert_eq!(repaired.0.version, 2);
        assert_eq!(repaired.0.properties["title"], "damaged");
        assert_eq!(repaired.1.unreadable_properties, None);
        assert_eq!(stored_cursor(&core).as_deref(), Some("12"));
    }
}

fn failed_catch_up(types: Vec<Answer>, events: Answer, stopped: bool) -> CatchUpFailed {
    let server = Scripted::start();
    server.on("/types", types);
    server.on("/events", vec![events]);
    let (_dir, core) = hydrated(&server);
    let stop = Arc::new(AtomicBool::new(false));
    let (ended, done) = mpsc::channel();
    {
        let (core, stop) = (Arc::clone(&core), Arc::clone(&stop));
        thread::spawn(move || {
            let _ = ended.send(core.catch_up_until(&stop));
        });
    }
    if stopped {
        server.wait_for("/events", 1, Duration::from_secs(5));
        thread::sleep(MS(100));
        stop.store(true, Ordering::Relaxed);
    }
    done.recv_timeout(Duration::from_secs(10))
        .expect("the catch-up did not end")
        .expect_err("the catch-up did not fail")
}

#[test]
fn a_catch_up_that_fails_after_changing_the_catalog_says_it_changed() {
    let silent = || {
        stream(
            vec![stream_cursor("10")],
            Then::Hold {
                keepalive: Some(MS(5)),
                lasting: None,
            },
        )
    };
    let unknown_then_cut = || {
        stream(
            vec![
                stream_cursor("12"),
                event(
                    "11",
                    "item.created",
                    &item_payload("item.created", "late", "user.late", 1),
                ),
            ],
            Then::Break,
        )
    };
    let aged = || {
        stream(
            vec![
                "event: catchup_too_old\ndata: {\"event_type\":\"catchup_too_old\",\"min_retained_id\":\"50\"}\n\n".into(),
            ],
            Then::End,
        )
    };
    let unchanged = || types(&[(NOTE, None)]);
    for (path, types, events, stopped) in [
        (
            "the stream refused",
            vec![registered()],
            refusal(503, "unavailable"),
            false,
        ),
        ("stopped on the stream", vec![registered()], silent(), true),
        (
            "the log aged past the cursor",
            vec![registered()],
            aged(),
            false,
        ),
        (
            "read again for a type an event named, then cut off",
            vec![unchanged(), registered()],
            unknown_then_cut(),
            false,
        ),
    ] {
        let failed = failed_catch_up(types, events.clone(), stopped);
        assert!(
            failed.catalog_changed,
            "{path}: a catch-up that changed the catalog and then failed ({}) did not say the catalog changed",
            failed.error
        );
        // The witness: the same failure against the catalog the copy holds.
        let witness = failed_catch_up(vec![unchanged()], events, stopped);
        assert_eq!(
            (witness.error.code(), witness.catalog_changed),
            (failed.error.code(), false),
            "{path}: the same failure against an unchanged catalog"
        );
    }
}
