use super::*;
use crate::scripted::{Answer, Scripted, refusal};
use crate::tier_tests::{keyed, library_copy};

const HELD: &str = "01a00000-0000-7000-8000-000000000000";

fn target(at: usize) -> String {
    format!("0190b000-0000-7000-8000-{at:012}")
}

fn linked(source_id: &str, targets: &[usize]) -> crate::Draft {
    crate::Draft {
        edges: [(
            "references".to_string(),
            targets.iter().map(|at| target(*at)).collect(),
        )]
        .into(),
        ..keyed(source_id, Some(crate::Tier::Library))
    }
}

/// The lookup's answer where the item under `source_id` holds an edge to each of `targets`.
fn held(source_id: &str, targets: &[usize]) -> Answer {
    let edges: Vec<serde_json::Value> = targets
        .iter()
        .map(|at| {
            json!({
                "id": format!("edge-{at}"), "from_id": HELD, "to_id": target(*at),
                "edge_type": "references", "properties": {}, "version": 1,
                "created_at": "2026-01-02T00:00:00Z", "updated_at": "2026-01-02T00:00:00Z",
            })
        })
        .collect();
    let item = json!({
        "id": HELD, "source": "reader", "source_id": source_id,
        "edges": { "references": { "data": edges, "next_cursor": null } },
    });
    crate::scripted::json(
        200,
        &json!({ "data": [item], "tombstones": [] }).to_string(),
    )
}

fn sent(server: &Scripted, path: &str) -> Vec<serde_json::Value> {
    server
        .seen(path)
        .iter()
        .map(|seen| serde_json::from_slice(&seen.body).unwrap())
        .collect()
}

fn copy(server: &Scripted) -> (tempfile::TempDir, Core) {
    let dir = tempfile::tempdir().unwrap();
    let core = library_copy(server, dir.path());
    (dir, core)
}

fn read_edges(ids: &[usize]) -> serde_json::Value {
    let named: Vec<_> = ids
        .iter()
        .map(|at| json!({ "id": format!("edge-{at}"), "version": 1 }))
        .collect();
    json!({ "references": named })
}

#[test]
fn a_create_decided_and_never_sent_is_decided_again_from_a_fresh_lookup() {
    let server = Scripted::start();
    let (_dir, core) = copy(&server);
    let queued = core.create_item(&linked("article-1", &[1, 2])).unwrap();
    server.on(
        "/items/lookup",
        vec![held("article-1", &[1]), held("article-1", &[2, 3])],
    );
    core.drain().unwrap();
    // As a device stopped between the lookup and the send leaves it.
    store::mark_unsent(&core.conn().unwrap(), &queued.id).unwrap();
    core.drain().unwrap();
    assert_eq!(
        sent(&server, "/items")[1]["read_edges"],
        read_edges(&[2]),
        "the edge to 3, which the create does not name and the copy never showed, was named as read"
    );
}

#[test]
fn a_first_sync_of_creates_with_edges_looks_up_a_hundred_keys_to_a_request() {
    let server = Scripted::start();
    let (_dir, core) = copy(&server);
    for at in 0..250 {
        core.create_item(&linked(&format!("article-{at}"), &[1]))
            .unwrap();
    }
    server.on("/items", vec![refusal(409, "idempotency_key_in_flight")]);
    server.on(
        "/items/lookup",
        vec![crate::scripted::json(200, r#"{"data":[],"tombstones":[]}"#)],
    );
    core.drain().unwrap();
    assert_eq!(sent(&server, "/items").len(), 250);
    let asked: Vec<usize> = sent(&server, "/items/lookup")
        .iter()
        .map(|body| body["source_ids"].as_array().unwrap().len())
        .collect();
    assert_eq!(asked, [100, 100, 50]);
}
