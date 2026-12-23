use std::sync::atomic::{AtomicBool, Ordering};

use super::test_support::{at_head, page_of, page_then};
use crate::scripted::{self, Answer, Scripted, Then};
use crate::stop_tests::copy;
use crate::{Core, CoreError, Hydration, SliceTier};

fn hydrate_every_type(core: &Core) -> crate::Result<crate::HydrateReport> {
    core.hydrate_until(
        &["*".into()],
        SliceTier::Library,
        &[],
        &AtomicBool::new(false),
    )
}

#[test]
fn a_slice_of_every_type_reads_the_listing_naming_no_type_and_holds_every_type_but_system() {
    let server = Scripted::start();
    let core = copy(&server);
    server.on(
        "/types",
        vec![scripted::certified(scripted::types(&[
            ("core.note", None),
            ("acme.thing", None),
            ("system.connection", None),
        ]))],
    );
    server.on(
        "/items",
        vec![page_of(&[("a", "core.note"), ("b", "acme.thing")])],
    );
    at_head(&server);

    let report = hydrate_every_type(&core).unwrap();

    assert_eq!(report.items, 2);
    assert_eq!(report.types, vec!["*".to_string()]);
    let listings = server.seen("/items");
    assert_eq!(listings.len(), 1);
    assert!(
        !listings[0].query.contains("type="),
        "a slice of every type named a type: {}",
        listings[0].query
    );
    assert_eq!(core.status().unwrap().slice_types, vec!["*".to_string()]);
    assert!(core.get("b").unwrap().is_some());
}

#[test]
fn a_slice_of_every_type_refuses_the_star_beside_another_type_before_any_request() {
    for types in [
        vec!["*", "core.note"],
        vec!["core.note", "*"],
        vec!["*", "acme.*"],
    ] {
        let server = Scripted::start();
        let core = copy(&server);
        let before = server.asked();
        let refused = core
            .hydrate_until(
                &types
                    .iter()
                    .map(|name| name.to_string())
                    .collect::<Vec<_>>(),
                SliceTier::Library,
                &[],
                &AtomicBool::new(false),
            )
            .unwrap_err();
        assert!(
            matches!(refused, CoreError::Invalid(_)),
            "{types:?}: {refused:?}"
        );
        assert_eq!(server.asked(), before, "{types:?} reached the server");
    }
    let server = Scripted::start();
    let core = copy(&server);
    server.on("/items", vec![page_of(&[])]);
    at_head(&server);
    assert!(
        core.hydrate_until(
            &["*".into(), " * ".into()],
            SliceTier::Library,
            &[],
            &AtomicBool::new(false),
        )
        .is_ok()
    );
    assert!(matches!(
        core.hydrate_until(&[], SliceTier::Library, &[], &AtomicBool::new(false)),
        Err(CoreError::Invalid(_))
    ));
}

#[test]
fn a_slice_of_every_type_takes_a_named_app_type_beside_it_and_refuses_a_visible_one() {
    let server = Scripted::start();
    let core = copy(&server);
    server.on(
        "/types",
        vec![scripted::certified(scripted::types(&[
            ("core.note", None),
            ("app.acme.setting", None),
        ]))],
    );
    server.on(
        "/keys/current",
        vec![scripted::certified(scripted::refusal(403, "forbidden"))],
    );
    server.on(
        "/items",
        vec![
            page_of(&[]),
            page_of(&[("a", "core.note")]),
            page_of(&[("s", "app.acme.setting")]),
        ],
    );
    at_head(&server);
    let beside: Vec<String> = ["*", "app.acme.setting"].map(String::from).to_vec();

    core.hydrate_until(&beside, SliceTier::Library, &[], &AtomicBool::new(false))
        .unwrap();

    assert!(core.get("a").unwrap().is_some());
    assert!(
        core.get("s").unwrap().is_some(),
        "an app type named beside the star was left out"
    );
    let visible: Vec<String> = ["*", "core.note"].map(String::from).to_vec();
    assert!(
        core.hydrate_until(&visible, SliceTier::Library, &[], &AtomicBool::new(false))
            .is_err()
    );
}

#[test]
fn a_slice_of_every_type_takes_named_system_types_beside_it() {
    for types in [vec!["*", "system.folder"], vec!["system.folder", " * "]] {
        let server = Scripted::start();
        let core = copy(&server);
        server.on(
            "/types",
            vec![scripted::certified(scripted::types(&[
                ("core.note", None),
                ("system.folder", None),
            ]))],
        );
        server.on(
            "/keys/current",
            vec![scripted::certified(scripted::refusal(403, "forbidden"))],
        );
        server.on(
            "/items",
            vec![
                page_of(&[]),
                page_of(&[("a", "core.note")]),
                page_of(&[("f", "system.folder")]),
            ],
        );
        at_head(&server);
        let types: Vec<String> = types.iter().map(|name| name.to_string()).collect();

        let report = core
            .hydrate_until(&types, SliceTier::Library, &[], &AtomicBool::new(false))
            .unwrap();

        assert_eq!(report.items, 2, "{types:?}");
        assert!(core.get("a").unwrap().is_some(), "{types:?}");
        assert!(
            core.get("f").unwrap().is_some(),
            "{types:?}: a system type named beside the star was left out"
        );
    }
}

#[test]
fn a_slice_of_every_type_expects_every_type_but_system_and_leaves_the_count_out_where_none_came() {
    let server = Scripted::start();
    server.on(
        "/items/stats",
        vec![scripted::json(
            200,
            r#"{"core.note":2,"acme.thing":3,"system.connection":7}"#,
        )],
    );
    server.on("/items", vec![page_of(&[("a", "core.note")])]);
    let core = copy(&server);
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
        std::thread::spawn(move || hydrate_every_type(&core))
    };
    server.wait_for("/events", 3, std::time::Duration::from_secs(10));
    let status = core.status().unwrap();
    assert_eq!(
        status.items_expected,
        Some(5),
        "the count of a slice of every type took a system type, or left a type out"
    );
    let asked = server.seen("/items/stats");
    assert!(
        !asked[0].query.contains("include=hidden"),
        "{}",
        asked[0].query
    );
    ready.store(true, Ordering::SeqCst);
    hydrating.join().unwrap().unwrap();

    let server = Scripted::start();
    server.on("/items/stats", vec![scripted::refusal(500, "internal")]);
    server.on("/items", vec![page_of(&[("a", "core.note")])]);
    let core = copy(&server);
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
        std::thread::spawn(move || hydrate_every_type(&core))
    };
    server.wait_for("/events", 3, std::time::Duration::from_secs(10));
    assert_eq!(core.status().unwrap().items_expected, None);
    ready.store(true, Ordering::SeqCst);
    hydrating.join().unwrap().unwrap();
}

#[test]
fn a_slice_of_every_type_stopped_part_way_resumes_naming_no_type() {
    let server = Scripted::start();
    let core = copy(&server);
    server.on(
        "/items",
        vec![
            Answer::Slow {
                after: std::time::Duration::from_millis(300),
                answer: Box::new(page_then(&[("a", "core.note")], Some("after-a"))),
            },
            page_of(&[("b", "acme.thing")]),
        ],
    );
    at_head(&server);
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        let hydrating =
            scope.spawn(|| core.hydrate_until(&["*".into()], SliceTier::Library, &[], &stop));
        server.wait_for("/items", 1, std::time::Duration::from_secs(5));
        stop.store(true, Ordering::Relaxed);
        let _ = hydrating.join().unwrap();
    });
    assert_eq!(core.status().unwrap().hydration, Hydration::InProgress);

    let report = hydrate_every_type(&core).unwrap();
    assert!(report.resumed, "the second run did not resume the first");
    assert_eq!(report.restarted, None);
    assert_eq!([report.items, report.pages, report.pages_total], [2, 1, 2]);
    assert_eq!(core.status().unwrap().hydration, Hydration::Complete);
    let seen = server.seen("/items");
    assert_eq!(seen.len(), 2, "the resumed run read a page it held");
    assert!(seen[1].query.contains("after-a"), "{}", seen[1].query);
    assert!(
        server
            .seen("/items")
            .iter()
            .all(|seen| !seen.query.contains("type=")),
        "a run named a type"
    );
}
