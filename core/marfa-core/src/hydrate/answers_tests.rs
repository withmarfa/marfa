use std::sync::atomic::AtomicBool;

use serde_json::{Value, json};

use super::test_support::{bulk, bulk_body, hydrate, pinned_copy};
use crate::scripted::{self, Scripted};
use crate::stop_tests::copy;
use crate::{CoreError, SliceTier, store};

#[test]
fn a_bulk_answer_of_pinned_rows_that_cannot_be_trusted_expires_the_copy() {
    let mut short = bulk_body(&[("pin-000", true), ("pin-001", true)]);
    short["listed"] = json!([true]);
    let mut unlisted = bulk_body(&[("pin-000", true)]);
    unlisted.as_object_mut().unwrap().remove("listed");
    let mut unpaired = bulk_body(&[("pin-000", true), ("pin-001", true)]);
    unpaired["metadata"][0]["item_id"] = json!("pin-001");
    let cases = [
        (
            "listed shorter than items",
            scripted::certified(scripted::json(200, &short.to_string())),
            "reach_invalid",
        ),
        (
            "no listed",
            scripted::certified(scripted::json(200, &unlisted.to_string())),
            "reach_invalid",
        ),
        (
            "metadata of another row",
            scripted::certified(scripted::json(200, &unpaired.to_string())),
            "reach_invalid",
        ),
        (
            "a row not asked for",
            bulk(&[("stranger", true)]),
            "reach_invalid",
        ),
        (
            "a row twice",
            bulk(&[("pin-000", true), ("pin-000", true)]),
            "reach_invalid",
        ),
        (
            "no certificate",
            scripted::json(200, &bulk_body(&[("pin-000", true)]).to_string()),
            "reach_invalid",
        ),
        (
            "a changed reach",
            scripted::refusal(409, "reach_changed"),
            "reach_changed",
        ),
    ];
    for (case, answer, reason) in cases {
        let server = Scripted::start();
        let (core, pinned) = pinned_copy(&server, 2);
        server.on("/items/bulk-get", vec![answer]);
        let ended = hydrate(&core).unwrap_err();
        assert!(
            matches!(&ended, CoreError::CopyExpired { reason: said, .. } if said == reason),
            "{case}"
        );
        assert_eq!(
            ended.answer().map(|answer| answer.status),
            (reason == "reach_changed").then_some(409),
            "{case}"
        );
        let conn = core.conn().unwrap();
        assert!(crate::reach::expired(&conn).unwrap(), "{case}");
        assert_eq!(store::pins(&conn).unwrap(), pinned, "{case}");
    }
    // The witness: the same copy hydrates on an answer it can trust.
    let server = Scripted::start();
    let (core, _) = pinned_copy(&server, 2);
    server.on(
        "/items/bulk-get",
        vec![bulk(&[("pin-000", true), ("pin-001", true)])],
    );
    assert_eq!(hydrate(&core).unwrap().items, 2);
}

fn row_of(id: &str) -> Value {
    let payload: Value =
        serde_json::from_str(&scripted::item_payload("item.updated", id, "core.note", 1)).unwrap();
    payload["item"].clone()
}

fn page_body() -> Value {
    json!({
        "data": [{"item": row_of("row"), "metadata": {"tags": []}, "listed": true}],
        "next_cursor": null,
    })
}

fn cut_short(body: &Value) -> String {
    let text = body.to_string();
    text[..text.len() / 2].to_string()
}

#[test]
fn an_answer_that_is_not_json_ends_a_hydration_decoding_and_keeps_the_copy() {
    let page = page_body();
    let bulk_json = bulk_body(&[("pin-000", true)]);
    let edge_types = json!({"data": [{"id": "link"}], "next_cursor": null});
    let cases = [
        (
            "an items page",
            "/items",
            cut_short(&page),
            scripted::certified(scripted::json(200, &page.to_string())),
        ),
        (
            "a bulk read",
            "/items/bulk-get",
            cut_short(&bulk_json),
            bulk(&[("pin-000", true)]),
        ),
        (
            "the edge types",
            "/edge-types",
            cut_short(&edge_types),
            scripted::certified(scripted::edge_types(&[("link", None)])),
        ),
    ];
    for (case, path, cut, witness) in cases {
        let server = Scripted::start();
        let (core, pinned) = pinned_copy(&server, 1);
        server.on("/items/bulk-get", vec![bulk(&[("pin-000", true)])]);
        server.on(path, vec![scripted::certified(scripted::json(200, &cut))]);
        match hydrate(&core) {
            Err(CoreError::Decoding(message)) => {
                assert!(message.starts_with(path), "{case}: {message}");
            }
            other => panic!("{case}: ended {other:?}"),
        }
        let conn = core.conn().unwrap();
        assert!(!crate::reach::expired(&conn).unwrap(), "{case}");
        assert_eq!(store::pins(&conn).unwrap(), pinned, "{case}");
        drop(conn);

        // The witness: the whole answer is read.
        let server = Scripted::start();
        let (core, _) = pinned_copy(&server, 1);
        server.on(path, vec![witness]);
        if path != "/items/bulk-get" {
            server.on("/items/bulk-get", vec![bulk(&[("pin-000", true)])]);
        }
        assert!(hydrate(&core).is_ok(), "{case}: the witness");
    }
}

#[test]
fn an_answer_that_is_json_and_does_not_fit_expires_the_copy() {
    let edges_without_cursor = |mut row: Value| {
        row["edges"] = json!({"link": {"data": []}});
        row
    };
    let mut pages = Vec::new();
    for listed in [json!("yes"), json!(1), json!(false), json!(null)] {
        let mut page = page_body();
        page["data"][0]["listed"] = listed;
        pages.push(page);
    }
    let mut page = page_body();
    page.as_object_mut().unwrap().remove("next_cursor");
    pages.push(page);
    let mut page = page_body();
    page["data"][0]["item"] = edges_without_cursor(row_of("row"));
    pages.push(page);

    let mut bulks = Vec::new();
    let mut bulk = bulk_body(&[("pin-000", true)]);
    bulk["listed"] = json!([true, "yes"]);
    bulks.push(bulk);
    let mut bulk = bulk_body(&[("pin-000", true)]);
    bulk["listed"] = json!("yes");
    bulks.push(bulk);
    let mut bulk = bulk_body(&[("pin-000", true)]);
    bulk["data"][0] = edges_without_cursor(bulk["data"][0].clone());
    bulks.push(bulk);

    let cases = pages
        .into_iter()
        .map(|body| ("/items", body))
        .chain(bulks.into_iter().map(|body| ("/items/bulk-get", body)))
        .chain([(
            "/edge-types",
            json!({"data": [{"unexpected": 1}], "next_cursor": null}),
        )]);
    for (path, body) in cases {
        let server = Scripted::start();
        let (core, _) = pinned_copy(&server, 1);
        server.on(
            path,
            vec![scripted::certified(scripted::json(200, &body.to_string()))],
        );
        if path != "/items/bulk-get" {
            server.on("/items/bulk-get", vec![self::bulk(&[("pin-000", true)])]);
        }
        assert_eq!(
            hydrate(&core).unwrap_err(),
            CoreError::CopyExpired {
                reason: "reach_invalid".into(),
                server: None,
            },
            "{path}: {body}"
        );
        assert!(crate::reach::expired(&core.conn().unwrap()).unwrap());
    }
}

#[test]
fn a_refused_listing_carries_the_request_id_the_server_sent() {
    let server = Scripted::start();
    let core = copy(&server);
    server.on(
        "/types",
        vec![scripted::certified(scripted::types(&[("core.note", None)]))],
    );
    server.on(
        "/items",
        vec![scripted::with_request_id(
            scripted::certified(scripted::refusal(403, "type_not_permitted")),
            "req-hydrate-1",
        )],
    );
    let refused = core
        .hydrate_until(
            &["core.note".into()],
            SliceTier::Library,
            &[],
            &AtomicBool::new(false),
        )
        .unwrap_err();
    assert_eq!(
        refused
            .answer()
            .and_then(|answer| answer.request_id)
            .as_deref(),
        Some("req-hydrate-1"),
        "{refused:?}"
    );
}
