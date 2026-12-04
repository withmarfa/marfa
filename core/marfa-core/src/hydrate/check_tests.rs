use std::sync::atomic::AtomicBool;

use super::test_support::hydrate;
use crate::scripted::{self, Scripted};
use crate::stop_tests::copy;
use crate::{CoreError, SliceTier, store};

#[test]
fn a_type_a_non_key_credential_may_not_read_is_refused_before_anything_is_cleared() {
    let server = Scripted::start();
    let core = copy(&server);
    server.on(
        "/types",
        vec![scripted::certified(scripted::types(&[
            ("core.note", None),
            ("core.bookmark", None),
        ]))],
    );
    server.on(
        "/keys/current",
        vec![scripted::certified(scripted::refusal(403, "forbidden"))],
    );
    server.on(
        "/items",
        vec![
            scripted::certified(scripted::json(200, r#"{"data":[],"next_cursor":null}"#)),
            scripted::certified(scripted::refusal(403, "type_not_permitted")),
        ],
    );
    core.create_item(&crate::Draft {
        r#type: "core.note".into(),
        properties: serde_json::from_value(serde_json::json!({
            "title": "queued before hydration",
            "body": "keep this save"
        }))
        .unwrap(),
        ..Default::default()
    })
    .unwrap();
    let queue = core.queue().unwrap();
    let before = core.status().unwrap();

    let refused = core
        .hydrate_until(
            &["core.note".into(), "core.bookmark".into()],
            SliceTier::Library,
            &[],
            &AtomicBool::new(false),
        )
        .unwrap_err();
    match refused {
        CoreError::Forbidden {
            code,
            message,
            server,
        } => {
            assert_eq!(code, "type_not_permitted");
            assert!(message.contains("core.bookmark"), "{message}");
            assert!(!message.contains("core.note,"), "{message}");
            assert_eq!(
                server.as_deref(),
                Some(&crate::error::ServerAnswer {
                    status: 403,
                    code: Some("type_not_permitted".into()),
                    details: None,
                    request_id: None,
                }),
                "the listing's refusal was a server's answer"
            );
        }
        other => panic!("expected the listing's refusal, got {other:?}"),
    }

    assert_eq!(core.queue().unwrap(), queue, "the queue was touched");
    let after = core.status().unwrap();
    assert_eq!(after.slice_types, before.slice_types);
    assert_eq!(after.hydration, before.hydration);
    let conn = core.conn().unwrap();
    assert_eq!(
        store::meta_get(&conn, store::META_HYDRATE_STATE).unwrap(),
        None,
        "the copy was left mid-hydration"
    );
    assert_eq!(
        store::meta_get(&conn, store::META_SLICE_TYPES)
            .unwrap()
            .as_deref(),
        Some("[\"core.note\"]"),
        "the slice declaration was overwritten"
    );
}

#[test]
fn a_hydration_learns_the_source_its_credential_stamps_a_write_naming_none_with() {
    let server = Scripted::start();
    let core = copy(&server);
    server.on(
        "/types",
        vec![scripted::certified(scripted::types(&[("core.note", None)]))],
    );
    server.on(
        "/keys/current",
        vec![scripted::certified(scripted::json(
            200,
            r#"{"source":"reader","type_permissions":{"core.note":"write"}}"#,
        ))],
    );
    server.on(
        "/items",
        vec![scripted::certified(scripted::json(
            200,
            r#"{"data":[],"next_cursor":null}"#,
        ))],
    );
    let _ = hydrate(&core);
    let credential = store::credential_digest(&core.http().unwrap().authorization());
    assert_eq!(
        store::learned_source(&core.conn().unwrap(), &credential).unwrap(),
        Some(Some("reader".into())),
        "a hydration read the key and did not keep its source, so a fresh copy's first create naming none cannot find the row it holds"
    );
}

#[test]
fn a_key_that_reads_only_a_descendant_of_a_declared_type_hydrates_it() {
    let server = Scripted::start();
    let catalog = || {
        server.on(
            "/types",
            vec![scripted::certified(scripted::types(&[
                ("core.note", None),
                ("core.entity", None),
                ("core.entity.person", Some("core.entity")),
                ("acme.contact", Some("core.entity")),
            ]))],
        )
    };
    for readable in ["core.entity.person", "acme.contact"] {
        let core = copy(&server);
        catalog();
        server.on(
            "/keys/current",
            vec![scripted::certified(scripted::json(
                200,
                &format!(r#"{{"type_permissions":{{"core.note":"read","{readable}":"read"}}}}"#),
            ))],
        );
        server.on(
            "/items",
            vec![scripted::certified(scripted::json(
                200,
                r#"{"data":[],"next_cursor":null}"#,
            ))],
        );
        let listed = server.seen("/items").len();
        let hydrated = core.hydrate_until(
            &["core.note".into(), "core.entity".into()],
            SliceTier::Library,
            &[],
            &AtomicBool::new(false),
        );
        assert!(
            !matches!(hydrated, Err(CoreError::Forbidden { .. })),
            "{readable}: {hydrated:?}"
        );
        assert!(
            server.seen("/items").len() > listed,
            "{readable}: no page was asked for"
        );
    }

    let core = copy(&server);
    catalog();
    server.on(
        "/keys/current",
        vec![scripted::certified(scripted::json(
            200,
            r#"{"type_permissions":{"core.note":"read"}}"#,
        ))],
    );
    match core.hydrate_until(
        &["core.note".into(), "core.entity".into()],
        SliceTier::Library,
        &[],
        &AtomicBool::new(false),
    ) {
        Err(CoreError::Forbidden {
            code,
            message,
            server,
        }) => {
            assert_eq!(code, "type_not_permitted");
            assert!(message.contains("core.entity"), "{message}");
            assert!(!message.contains("core.note,"), "{message}");
            assert_eq!(server, None, "the key's own map refused, not a server");
        }
        other => panic!("a key reading nothing under the type was not refused: {other:?}"),
    }
}
