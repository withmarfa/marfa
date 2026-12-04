use std::sync::atomic::AtomicBool;

use serde_json::{Value, json};

use crate::scripted::{self, Answer, Scripted, Then};
use crate::stop_tests::copy;
use crate::{Core, SliceTier, store};

pub(super) fn pinned_copy(server: &Scripted, count: usize) -> (std::sync::Arc<Core>, Vec<String>) {
    let core = copy(server);
    let pinned: Vec<String> = (0..count).map(|at| format!("pin-{at:03}")).collect();
    {
        let conn = core.conn().unwrap();
        for id in &pinned {
            store::pin(&conn, id).unwrap();
        }
    }
    server.on(
        "/items",
        vec![scripted::certified(scripted::json(
            200,
            r#"{"data":[],"next_cursor":null}"#,
        ))],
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
                    scripted::copy_marker("stream_live", "11"),
                ],
                Then::End,
            ),
        ],
    );
    (core, pinned)
}

pub(super) fn bulk_body(rows: &[(&str, bool)]) -> Value {
    let items: Vec<Value> = rows
        .iter()
        .map(|(id, _)| {
            serde_json::from_str::<Value>(&scripted::item_payload(
                "item.updated",
                id,
                "core.note",
                1,
            ))
            .unwrap()["item"]
                .clone()
        })
        .collect();
    let metadata: Vec<Value> = rows
        .iter()
        .map(|(id, _)| json!({"item_id": id, "tags": [], "extensions": {}}))
        .collect();
    let listed: Vec<bool> = rows.iter().map(|(_, listed)| *listed).collect();
    json!({"data": items, "metadata": metadata, "listed": listed})
}

pub(super) fn bulk(rows: &[(&str, bool)]) -> Answer {
    scripted::certified(scripted::json(200, &bulk_body(rows).to_string()))
}

pub(super) fn hydrate(core: &Core) -> crate::Result<crate::HydrateReport> {
    core.hydrate_until(
        &["core.note".into()],
        SliceTier::Library,
        &[],
        &AtomicBool::new(false),
    )
}

pub(super) fn page_of(rows: &[(&str, &str)]) -> Answer {
    page_then(rows, None)
}

pub(super) fn page_then(rows: &[(&str, &str)], next: Option<&str>) -> Answer {
    let data: Vec<Value> = rows
        .iter()
        .map(|(id, row_type)| {
            let payload: Value =
                serde_json::from_str(&scripted::item_payload("item.updated", id, row_type, 1))
                    .unwrap();
            json!({"item": payload["item"], "metadata": payload["metadata"], "listed": true})
        })
        .collect();
    let body = json!({"data": data, "next_cursor": next});
    scripted::certified(scripted::json(200, &body.to_string()))
}

pub(super) fn at_head(server: &Scripted) {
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
}
