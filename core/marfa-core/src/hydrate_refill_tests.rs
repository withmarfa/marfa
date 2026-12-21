use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use serde_json::{Value, json};

use crate::scripted::{self, Answer, Scripted, Then};
use crate::stop_tests::copy;
use crate::{Completeness, Core, CoreError, Edit, HydrateReport, SliceTier, store};

const TOO_OLD: &str = "event: catchup_too_old\ndata: {\"event_type\":\"catchup_too_old\",\"min_retained_id\":\"50\",\"requested\":\"10\"}\n\n";

pub(crate) fn row(id: &str, version: i64, edges: &[(&str, &str)]) -> Value {
    let payload: Value = serde_json::from_str(&scripted::item_payload(
        "item.updated",
        id,
        "core.note",
        version,
    ))
    .unwrap();
    let mut item = payload["item"].clone();
    if !edges.is_empty() {
        let data: Vec<Value> = edges
            .iter()
            .map(|(edge, target)| edge_of(edge, id, target))
            .collect();
        item["edges"] = json!({"core.related": {"data": data, "next_cursor": null}});
    }
    json!({"item": item, "metadata": payload["metadata"], "listed": true})
}

fn edge_of(id: &str, source: &str, target: &str) -> Value {
    json!({
        "id": id, "from_id": source, "to_id": target, "edge_type": "core.related",
        "properties": {}, "version": 1,
        "created_at": "2026-01-01T00:00:00Z", "updated_at": "2026-01-01T00:00:00Z", "last_activity_at": "2026-01-01T00:00:00Z",
    })
}

pub(crate) fn page(rows: Vec<Value>, next: Option<&str>) -> Answer {
    page_under(rows, next, scripted::FENCE)
}

fn page_under(rows: Vec<Value>, next: Option<&str>, fence: &str) -> Answer {
    let body = json!({"data": rows, "next_cursor": next});
    scripted::certified_under(scripted::json(200, &body.to_string()), fence)
}

fn no_pins() -> Answer {
    let body = json!({"data": [], "metadata": [], "listed": []});
    scripted::certified(scripted::json(200, &body.to_string()))
}

pub(crate) fn head(cursor: &str) -> Answer {
    head_under(cursor, scripted::FENCE)
}

fn head_under(cursor: &str, fence: &str) -> Answer {
    scripted::stream(
        vec![scripted::copy_marker_under("stream_cursor", cursor, fence)],
        Then::End,
    )
}

pub(crate) fn replay(events: Vec<String>, live: &str) -> Answer {
    let mut frames = vec![scripted::copy_marker("stream_cursor", live)];
    frames.extend(events);
    frames.push(scripted::copy_marker("stream_live", live));
    scripted::stream(frames, Then::End)
}

pub(crate) fn hydrate(core: &Core) -> crate::Result<HydrateReport> {
    core.hydrate_until(
        &["core.note".into()],
        SliceTier::Library,
        &[],
        &AtomicBool::new(false),
    )
}

fn listed(core: &Core) -> crate::Result<(Completeness, Vec<(String, i64)>)> {
    let rows = core.list(&crate::ListFilters::default(), crate::Sort::default())?;
    let mut held: Vec<(String, i64)> = rows
        .rows
        .into_iter()
        .map(|item| (item.id, item.version))
        .collect();
    held.sort();
    Ok((rows.completeness, held))
}

fn ids(held: &[(String, i64)]) -> Vec<&str> {
    held.iter().map(|(id, _)| id.as_str()).collect()
}

fn edge_held(core: &Core, id: &str) -> bool {
    store::edge_by_id(&core.conn().unwrap(), id)
        .unwrap()
        .is_some()
}

pub(crate) fn put(core: &Core, rows: &[Value]) {
    let conn = core.conn().unwrap();
    let catalog = crate::catalog::load(&conn).unwrap();
    for row in rows {
        let item: crate::wire::WireItem = serde_json::from_value(row["item"].clone()).unwrap();
        crate::reach::set_listed(&conn, &item.id, true).unwrap();
        store::put_server_item(&conn, &item, Some(&[]), &catalog).unwrap();
        for block in item.edges.iter().flat_map(|blocks| blocks.values()) {
            for edge in &block.data {
                store::put_server_edge(&conn, edge).unwrap();
            }
        }
    }
}

pub(crate) fn aged_out(server: &Scripted) -> Arc<Core> {
    aged_out_on(server, copy(server))
}

fn aged_out_on(server: &Scripted, core: Arc<Core>) -> Arc<Core> {
    aged_out_after(server, core, |_| {})
}

pub(crate) fn aged_out_after(
    server: &Scripted,
    core: Arc<Core>,
    before: impl FnOnce(&Core),
) -> Arc<Core> {
    crate::stop_tests::holding_a_catalog(&core);
    put(
        &core,
        &[
            row("kept", 1, &[("stays", "changed")]),
            row("changed", 1, &[("dropped", "kept")]),
            row("gone", 1, &[]),
            row("pinned", 1, &[]),
        ],
    );
    store::pin(&core.conn().unwrap(), "pinned").unwrap();
    before(&core);
    server.on(
        "/events",
        vec![scripted::stream(
            vec![scripted::copy_marker("stream_cursor", "60"), TOO_OLD.into()],
            Then::End,
        )],
    );
    assert!(matches!(
        core.catch_up(),
        Err(CoreError::CopyExpired { .. })
    ));
    assert_eq!(core.status().unwrap().hydration, crate::Hydration::Stale);
    server.on("/items/bulk-get", vec![pinned_row()]);
    core
}

pub(crate) fn refill_pages() -> Vec<Answer> {
    vec![
        page(
            vec![
                row("kept", 1, &[("stays", "changed")]),
                row("changed", 2, &[]),
            ],
            Some("2"),
        ),
        page(vec![row("added", 1, &[])], None),
    ]
}

pub(crate) fn pinned_row() -> Answer {
    pinned_row_under(scripted::FENCE)
}

fn pinned_row_under(fence: &str) -> Answer {
    let rows = [row("pinned", 1, &[])];
    let body = json!({
        "data": rows.iter().map(|row| row["item"].clone()).collect::<Vec<_>>(),
        "metadata": [{"item_id": "pinned", "tags": [], "extensions": {}}],
        "listed": [true],
    });
    scripted::certified_under(scripted::json(200, &body.to_string()), fence)
}

#[test]
fn a_copy_whose_cursor_aged_out_answers_what_it_holds_marked_stale() {
    let server = Scripted::start();
    let core = aged_out(&server);

    let (completeness, held) = listed(&core).unwrap();
    assert_eq!(completeness, Completeness::Stale);
    assert_eq!(ids(&held), ["changed", "gone", "kept", "pinned"]);
    let found = core
        .search("gone", &crate::SearchFilters::default(), 10)
        .unwrap();
    assert_eq!(found.completeness, Completeness::Stale);
    assert_eq!(found.rows.len(), 1);
    assert_eq!(core.get("gone").unwrap().unwrap().version, 1);
    assert_eq!(
        core.get("never-held").unwrap(),
        None,
        "a stale copy answers what it holds"
    );
}

#[test]
fn a_refill_in_place_changes_adds_and_takes_out_rows_and_edges_once_done() {
    let server = Scripted::start();
    let core = aged_out(&server);
    server.on("/items", refill_pages());
    server.on("/items/bulk-get", vec![pinned_row()]);
    server.on("/events", vec![head("60"), replay(vec![], "60")]);

    let report = hydrate(&core).unwrap();

    assert!(report.in_place);
    let (completeness, held) = listed(&core).unwrap();
    assert_eq!(completeness, Completeness::Complete);
    assert_eq!(
        held,
        [
            ("added".to_string(), 1),
            ("changed".to_string(), 2),
            ("kept".to_string(), 1),
            ("pinned".to_string(), 1),
        ]
    );
    assert!(edge_held(&core, "stays"));
    assert!(
        !edge_held(&core, "dropped"),
        "an edge the walk left out stayed"
    );
    let conn = core.conn().unwrap();
    assert_eq!(store::meta_get(&conn, store::META_REFILL).unwrap(), None);
    let marks: i64 = conn
        .query_row(
            "SELECT count(*) FROM meta WHERE key LIKE 'edge_brought/%'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(marks, 0);
}

#[test]
fn a_refill_interrupted_half_way_stays_stale_and_in_place_and_sweeps_nothing_early() {
    let server = Scripted::start();
    let core = aged_out(&server);
    server.on(
        "/items",
        vec![
            page(
                vec![
                    row("kept", 1, &[("stays", "changed")]),
                    row("changed", 2, &[]),
                ],
                Some("2"),
            ),
            scripted::refusal(503, "unavailable"),
        ],
    );
    server.on("/events", vec![head("60")]);
    assert!(matches!(hydrate(&core), Err(CoreError::Server { .. })));

    let (completeness, held) = listed(&core).unwrap();
    assert_eq!(completeness, Completeness::Stale);
    assert_eq!(
        held,
        [
            ("changed".to_string(), 2),
            ("gone".to_string(), 1),
            ("kept".to_string(), 1),
            ("pinned".to_string(), 1),
        ],
        "the page taken changed rows in place, and a row the walk had not reached went"
    );
    assert!(edge_held(&core, "dropped"));

    server.on("/items", vec![page(vec![row("added", 1, &[])], None)]);
    server.on("/items/bulk-get", vec![pinned_row()]);
    server.on(
        "/events",
        vec![head("60"), replay(vec![], "60"), replay(vec![], "60")],
    );
    let report = hydrate(&core).unwrap();

    assert!(report.resumed, "{report:?}");
    assert!(report.in_place);
    let (completeness, held) = listed(&core).unwrap();
    assert_eq!(completeness, Completeness::Complete);
    assert_eq!(ids(&held), ["added", "changed", "kept", "pinned"]);
    assert!(!edge_held(&core, "dropped"));
}

#[test]
fn a_refill_on_disk_carries_on_in_place_after_the_process_ends_part_way() {
    let server = Scripted::start();
    let dir = tempfile::tempdir().unwrap();
    {
        let core = crate::stop_tests::copy_in_keyed(&server, dir.path(), "k");
        crate::stop_tests::holding_a_catalog(&core);
        put(&core, &[row("kept", 1, &[]), row("gone", 1, &[])]);
        server.on(
            "/events",
            vec![
                scripted::stream(
                    vec![scripted::copy_marker("stream_cursor", "60"), TOO_OLD.into()],
                    Then::End,
                ),
                head("60"),
            ],
        );
        assert!(matches!(
            core.catch_up(),
            Err(CoreError::CopyExpired { .. })
        ));
        server.on(
            "/items",
            vec![
                page(vec![row("kept", 2, &[])], Some("2")),
                scripted::refusal(503, "unavailable"),
            ],
        );
        assert!(hydrate(&core).is_err());
    }
    let core = Core::open(
        dir.path().join("core.sqlite"),
        Some(crate::Server {
            url: server.url(),
            key: "k".into(),
        }),
    )
    .unwrap();
    let (completeness, held) = listed(&core).unwrap();
    assert_eq!(completeness, Completeness::Stale);
    assert_eq!(
        held,
        [("gone".to_string(), 1), ("kept".to_string(), 2)],
        "a copy opened again part way through its refill lost a row or a change"
    );

    server.on("/items", vec![page(vec![row("added", 1, &[])], None)]);
    server.on(
        "/events",
        vec![head("60"), replay(vec![], "60"), replay(vec![], "60")],
    );
    let report = hydrate(&core).unwrap();
    assert!(report.resumed && report.in_place, "{report:?}");
    assert_eq!(ids(&listed(&core).unwrap().1), ["added", "kept"]);
}

#[test]
fn a_refill_keeps_a_pinned_row_and_a_row_a_waiting_write_names_that_the_walk_left_out() {
    let server = Scripted::start();
    let core = aged_out(&server);
    core.add_tag("gone", "mine").unwrap();
    server.on("/items", vec![page(vec![row("kept", 1, &[])], None)]);
    server.on("/items/bulk-get", vec![no_pins()]);
    server.on("/events", vec![head("60"), replay(vec![], "60")]);

    hydrate(&core).unwrap();

    let (_, held) = listed(&core).unwrap();
    assert_eq!(ids(&held), ["gone", "kept", "pinned"]);
    assert_eq!(core.get("gone").unwrap().unwrap().tags, ["mine"]);
    assert!(
        !held.iter().any(|(id, _)| id == "changed"),
        "the witness: a row neither pinned nor written to that the walk left out stayed"
    );
}

#[test]
fn a_refill_under_another_reach_clears_the_copy_first() {
    let server = Scripted::start();
    let core = aged_out(&server);
    let other = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    server.on(
        "/types",
        vec![scripted::certified_under(
            scripted::types(&[("core.note", None)]),
            other,
        )],
    );
    server.on(
        "/edge-types",
        vec![scripted::certified_under(scripted::edge_types(&[]), other)],
    );
    server.on(
        "/keys/current",
        vec![scripted::certified_under(
            scripted::json(200, r#"{"type_permissions":{"core.note":"read"}}"#),
            other,
        )],
    );
    server.on(
        "/items",
        vec![
            page_under(vec![row("kept", 1, &[])], Some("2"), other),
            scripted::refusal(503, "unavailable"),
        ],
    );
    server.on("/events", vec![head_under("60", other)]);
    server.on("/items/bulk-get", vec![pinned_row_under(other)]);

    assert!(hydrate(&core).is_err());

    let (completeness, held) = listed(&core).unwrap();
    assert_eq!(completeness, Completeness::Partial);
    assert_eq!(
        ids(&held),
        ["kept", "pinned"],
        "the page read and the pin read before it stayed"
    );
    assert_eq!(
        store::meta_get(&core.conn().unwrap(), store::META_REFILL).unwrap(),
        None
    );
}

#[test]
fn a_copy_expired_for_another_reason_refuses_reads_and_writes() {
    let server = Scripted::start();
    let core = aged_out(&server);
    assert!(
        listed(&core).is_ok(),
        "the witness: an aged-out copy answers"
    );
    {
        let conn = core.conn().unwrap();
        crate::reach::expire(&conn).unwrap();
    }
    assert_eq!(listed(&core), Err(CoreError::HydrationIncomplete));
    assert_eq!(
        core.add_tag("kept", "mine"),
        Err(CoreError::HydrationIncomplete)
    );
}

#[test]
fn a_write_while_the_copy_is_stale_is_queued_on_the_held_version_and_sent_after_the_refill() {
    let server = Scripted::start();
    let core = aged_out(&server);
    let mut edit = Edit {
        base_version: Some(1),
        ..Default::default()
    };
    edit.properties.insert("title".into(), json!("mine"));
    let queued = core.update_item("changed", &edit).unwrap();
    assert_eq!(queued.base_version, Some(1));
    let created = core.create_item(&crate::stop_tests::note(None)).unwrap();
    core.delete_item("gone").unwrap();
    assert_eq!(
        core.add_tag("never-held", "mine"),
        Err(CoreError::HydrationIncomplete),
        "a row a stale copy does not hold may be one the server has"
    );
    let asked = server.asked();
    assert!(core.drain().is_err());
    assert_eq!(
        server.asked(),
        asked,
        "a drain of a stale copy sent a write"
    );
    assert_eq!(core.queue().unwrap().len(), 3);

    server.on("/items", refill_pages());
    server.on("/items/bulk-get", vec![pinned_row()]);
    server.on("/events", vec![head("60"), replay(vec![], "60")]);
    hydrate(&core).unwrap();

    let held = core.get("changed").unwrap().unwrap();
    assert_eq!(held.version, 2);
    assert_eq!(
        held.properties["title"],
        json!("mine"),
        "the waiting write was not laid over the newer row"
    );
    let waiting = core.queue().unwrap();
    assert_eq!(waiting.len(), 3);
    let update = waiting.iter().find(|row| row.id == queued.id).unwrap();
    assert_eq!(
        update.base_version,
        Some(1),
        "the version the write was made against moved, so the server cannot judge it"
    );
    assert!(
        core.get(created.item_id.as_deref().unwrap())
            .unwrap()
            .is_some()
    );
    assert!(
        store::item_held(&core.conn().unwrap(), "gone").unwrap(),
        "a row a waiting delete names was taken out before the delete was sent"
    );
}

pub(crate) fn first_fill_interrupted(server: &Scripted) -> Arc<Core> {
    let core = Core::open_in_memory(Some(crate::Server {
        url: server.url(),
        key: "k".into(),
    }))
    .unwrap();
    first_fill_interrupted_on(server, core, &[("core.note", None)])
}

fn first_fill_interrupted_on(
    server: &Scripted,
    core: Core,
    types: &[(&str, Option<&str>)],
) -> Arc<Core> {
    let core = Arc::new(core);
    server.on("/types", vec![scripted::certified(scripted::types(types))]);
    server.on(
        "/edge-types",
        vec![scripted::certified(scripted::edge_types(&[]))],
    );
    server.on(
        "/keys/current",
        vec![scripted::certified(scripted::json(
            200,
            r#"{"type_permissions":{"core.note":"read"}}"#,
        ))],
    );
    server.on(
        "/items",
        vec![
            page(vec![row("held", 1, &[])], Some("2")),
            scripted::refusal(503, "unavailable"),
        ],
    );
    server.on("/events", vec![head("10")]);
    assert!(hydrate(&core).is_err());
    assert_eq!(listed(&core).unwrap().0, Completeness::Partial);
    core
}

#[test]
fn a_write_during_a_first_fill_is_taken_for_a_held_row_or_a_new_one_and_refused_for_another() {
    let server = Scripted::start();
    let core = first_fill_interrupted(&server);
    let mut edit = Edit {
        base_version: Some(1),
        ..Default::default()
    };
    edit.properties.insert("title".into(), json!("mine"));

    let updated = core.update_item("held", &edit).unwrap();
    assert_eq!(updated.base_version, Some(1));
    core.create_item(&crate::stop_tests::note(None)).unwrap();
    assert_eq!(
        core.update_item("arriving", &edit),
        Err(CoreError::HydrationIncomplete)
    );
    assert_eq!(
        core.delete_item("arriving"),
        Err(CoreError::HydrationIncomplete)
    );
    assert_eq!(
        core.add_tag("arriving", "mine"),
        Err(CoreError::HydrationIncomplete)
    );
    assert_eq!(core.queue().unwrap().len(), 2);
    let asked = server.seen("/items").len();
    assert_eq!(core.drain().unwrap_err(), CoreError::HydrationIncomplete);
    assert_eq!(server.seen("/items").len(), asked);
    assert_eq!(core.queue().unwrap().len(), 2);

    server.on(
        "/items",
        vec![page(
            vec![row("held", 3, &[]), row("arriving", 1, &[])],
            None,
        )],
    );
    server.on(
        "/events",
        vec![head("10"), replay(vec![], "10"), replay(vec![], "10")],
    );
    hydrate(&core).unwrap();
    let held = core.get("held").unwrap().unwrap();
    assert_eq!(held.version, 3);
    assert_eq!(held.properties["title"], json!("mine"));
    let waiting = core.queue().unwrap();
    assert_eq!(
        waiting
            .iter()
            .find(|row| row.id == updated.id)
            .unwrap()
            .base_version,
        Some(1)
    );
}

fn item_event(id: &str, item: &str, version: i64, listed: bool) -> String {
    let mut payload: Value = serde_json::from_str(&scripted::item_payload(
        "item.updated",
        item,
        "core.note",
        version,
    ))
    .unwrap();
    payload["listed"] = listed.into();
    scripted::event(id, "item.updated", &payload.to_string())
}

#[test]
fn a_held_row_only_the_replay_brings_keeps_the_edges_it_reads() {
    let server = Scripted::start();
    let core = aged_out(&server);
    server.on("/items", vec![page(vec![row("changed", 2, &[])], None)]);
    server.on("/items/bulk-get", vec![pinned_row()]);
    server.on(
        "/items/kept",
        vec![scripted::certified(scripted::json(
            200,
            &row("kept", 2, &[("stays", "changed")]).to_string(),
        ))],
    );
    server.on(
        "/events",
        vec![
            head("60"),
            scripted::stream(
                vec![
                    scripted::copy_marker("stream_cursor", "60"),
                    item_event("61", "kept", 2, true),
                    scripted::copy_marker("stream_live", "61"),
                ],
                Then::End,
            ),
        ],
    );

    let report = hydrate(&core).unwrap();

    assert!(report.in_place);
    assert_eq!(core.get("kept").unwrap().unwrap().version, 2);
    assert!(
        edge_held(&core, "stays"),
        "the sweep took the edges of a row only the replay brought"
    );
    assert!(
        !edge_held(&core, "dropped"),
        "the witness: an edge nothing brought stayed"
    );
}

#[test]
fn a_refill_keeps_the_rows_a_waiting_edge_write_names_as_either_end() {
    let server = Scripted::start();
    let mut aimed = None;
    // `device/write-edge-refused-incomplete`
    let core = aged_out_after(&server, copy(&server), |core| {
        put(
            core,
            &[
                row("moved-to", 1, &[]),
                row("aimed-at", 1, &[]),
                row("idle", 1, &[]),
            ],
        );
        core.update_edge(
            "stays",
            &crate::EdgeEdit {
                base_version: Some(1),
                from_id: Some("moved-to".into()),
                ..Default::default()
            },
        )
        .unwrap()
        .unwrap();
        aimed = Some(
            core.create_edge(&crate::EdgeDraft {
                from_id: "kept".into(),
                to_id: "aimed-at".into(),
                edge_type: "core.related".into(),
                ..Default::default()
            })
            .unwrap(),
        );
    });
    let aimed = aimed.unwrap();
    server.on("/items", refill_pages());
    server.on("/items/bulk-get", vec![pinned_row()]);
    server.on("/events", vec![head("60"), replay(vec![], "60")]);

    hydrate(&core).unwrap();

    let conn = core.conn().unwrap();
    assert!(
        store::item_held(&conn, "moved-to").unwrap(),
        "the moved edge's new source went"
    );
    assert!(
        store::item_held(&conn, "aimed-at").unwrap(),
        "a waiting edge's target went"
    );
    assert!(
        !store::item_held(&conn, "idle").unwrap(),
        "the witness: a row nothing names that the walk left out stayed"
    );
    drop(conn);
    let moved = store::edge_by_id(&core.conn().unwrap(), "stays")
        .unwrap()
        .unwrap();
    assert_eq!(moved.from_id, "moved-to");
    assert!(edge_held(&core, aimed.edge_id.as_deref().unwrap()));
    assert_eq!(core.queue().unwrap().len(), 2);
}

#[test]
fn a_row_leaving_the_slice_keeps_an_edge_a_waiting_write_names() {
    let server = Scripted::start();
    let core = copy(&server);
    crate::stop_tests::holding_a_catalog(&core);
    put(
        &core,
        &[
            row("leaving", 1, &[("edited", "other"), ("idle", "other")]),
            row("other", 1, &[]),
        ],
    );
    let mut edit = crate::EdgeEdit {
        base_version: Some(1),
        ..Default::default()
    };
    edit.properties.insert("note".into(), json!("mine"));
    core.update_edge("edited", &edit).unwrap().unwrap();
    server.on(
        "/events",
        vec![scripted::stream(
            vec![
                scripted::copy_marker("stream_cursor", "10"),
                item_event("11", "leaving", 2, false),
                scripted::copy_marker("stream_live", "11"),
            ],
            Then::End,
        )],
    );

    core.catch_up().unwrap();

    assert!(!store::item_held(&core.conn().unwrap(), "leaving").unwrap());
    assert!(
        !edge_held(&core, "idle"),
        "the witness: an edge of the row that left, which nothing names, stayed"
    );
    let kept = store::edge_by_id(&core.conn().unwrap(), "edited").unwrap();
    assert_eq!(
        kept.map(|edge| edge.properties["note"].clone()),
        Some(json!("mine")),
        "the row that left took an edge a waiting write names"
    );
    let beneath: i64 = core
        .conn()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM beneath WHERE subject = 'edge' AND id = 'edited'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(beneath, 1, "the edge's baseline went with the row");
}

#[test]
fn a_narrowed_reach_after_the_cursor_aged_out_ends_the_stale_copy() {
    let server = Scripted::start();
    let core = aged_out(&server);
    let narrowed = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
    server.on(
        "/types",
        vec![scripted::certified_under(
            scripted::types(&[("core.note", None)]),
            narrowed,
        )],
    );
    server.on(
        "/edge-types",
        vec![scripted::certified_under(
            scripted::edge_types(&[]),
            narrowed,
        )],
    );
    server.on(
        "/keys/current",
        vec![scripted::certified_under(
            scripted::json(200, r#"{"type_permissions":{"core.note":"none"}}"#),
            narrowed,
        )],
    );
    server.on("/events", vec![head_under("60", narrowed)]);

    match hydrate(&core) {
        Err(CoreError::Forbidden { code, .. }) => assert_eq!(code, "type_not_permitted"),
        other => panic!("{other:?}"),
    }

    assert_eq!(
        listed(&core),
        Err(CoreError::HydrationIncomplete),
        "a copy built under the old reach still answered"
    );
    assert_eq!(
        core.add_tag("kept", "mine"),
        Err(CoreError::HydrationIncomplete)
    );
    assert_eq!(
        store::meta_get(&core.conn().unwrap(), store::META_REFILL).unwrap(),
        None
    );
}

#[test]
fn a_refill_whose_server_was_restored_clears_rather_than_keep_later_versions() {
    let server = Scripted::start();
    let core = aged_out(&server);
    server.on(
        "/items",
        vec![
            page(vec![row("kept", 5, &[])], Some("2")),
            scripted::refusal(503, "unavailable"),
        ],
    );
    server.on("/events", vec![head("60")]);
    assert!(hydrate(&core).is_err());
    assert_eq!(core.get("kept").unwrap().unwrap().version, 5);

    server.on(
        "/items",
        vec![page(
            vec![row("kept", 2, &[]), row("changed", 1, &[])],
            None,
        )],
    );
    server.on("/items/bulk-get", vec![pinned_row()]);
    lost_on(&server);
    server.on(
        "/events",
        vec![
            head("2"),
            scripted::stream(vec![scripted::copy_marker("stream_cursor", "2")], Then::End),
            replay(vec![], "2"),
        ],
    );
    let report = hydrate(&core).unwrap();

    assert_eq!(report.restarted, Some(crate::HydrateRestart::HeadPastLog));
    assert!(!report.in_place, "{report:?}");
    assert_eq!(
        core.get("kept").unwrap().unwrap().version,
        2,
        "the copy kept a version the restored server never had"
    );
    assert_eq!(
        ids(&listed(&core).unwrap().1),
        ["changed", "gone", "kept", "pinned"]
    );
    assert_eq!(kept_blocked(&core), held_lost());
}

fn lost_on(server: &Scripted) {
    for path in ["/items/gone", "/edges/stays", "/edges/dropped"] {
        server.on(
            path,
            vec![scripted::certified(scripted::refusal(404, "not_found"))],
        );
    }
}

fn kept_blocked(core: &Core) -> Vec<(String, String)> {
    let queue = core.queue().unwrap();
    for write in &queue {
        assert_eq!(
            (write.verdict, write.reason.as_deref()),
            (Some(crate::Verdict::Blocked), Some("server_restored")),
            "{write:?}"
        );
    }
    let mut kept: Vec<_> = queue
        .iter()
        .map(|write| {
            (
                format!("{:?}", write.kind),
                write.subject_id().unwrap_or_default().to_string(),
            )
        })
        .collect();
    kept.sort();
    kept
}

fn held_lost() -> Vec<(String, String)> {
    let mut lost: Vec<(String, String)> = [
        ("CreateEdge", "dropped"),
        ("CreateEdge", "stays"),
        ("CreateItem", "gone"),
    ]
    .into_iter()
    .map(|(kind, id)| (kind.to_string(), id.to_string()))
    .collect();
    lost.sort();
    lost
}

#[test]
fn a_drain_or_catch_up_of_a_stale_copy_says_its_cursor_aged_out() {
    let server = Scripted::start();
    let core = aged_out(&server);
    for (call, answer) in [
        ("drain", core.drain().map(|_| ())),
        ("catch-up", core.catch_up().map(|_| ())),
    ] {
        assert_eq!(
            answer,
            Err(CoreError::CopyExpired {
                reason: "catchup_too_old".into(),
                server: None,
            }),
            "{call}"
        );
    }
    assert_eq!(listed(&core).unwrap().0, Completeness::Stale);

    server.on(
        "/items",
        vec![
            page(vec![row("kept", 1, &[])], Some("2")),
            scripted::refusal(503, "unavailable"),
        ],
    );
    server.on("/events", vec![head("60")]);
    assert!(hydrate(&core).is_err());
    for (call, answer) in [
        ("drain", core.drain().map(|_| ())),
        ("catch-up", core.catch_up().map(|_| ())),
    ] {
        assert_eq!(
            answer,
            Err(CoreError::CopyExpired {
                reason: "catchup_too_old".into(),
                server: None,
            }),
            "{call} part way through a refill"
        );
    }
}

#[test]
fn the_status_of_a_stale_copy_says_stale_until_its_refill_completes() {
    let server = Scripted::start();
    let core = aged_out(&server);
    assert_eq!(core.status().unwrap().hydration, crate::Hydration::Stale);
    server.on(
        "/items",
        vec![
            page(vec![row("kept", 1, &[])], Some("2")),
            scripted::refusal(503, "unavailable"),
        ],
    );
    server.on("/events", vec![head("60")]);
    assert!(hydrate(&core).is_err());
    let status = core.status().unwrap();
    assert_eq!(status.hydration, crate::Hydration::Stale);
    assert_eq!(status.items_listed, Some(1));

    server.on("/items", vec![page(vec![], None)]);
    server.on("/items/bulk-get", vec![pinned_row()]);
    server.on(
        "/events",
        vec![head("60"), replay(vec![], "60"), replay(vec![], "60")],
    );
    hydrate(&core).unwrap();
    assert_eq!(core.status().unwrap().hydration, crate::Hydration::Complete);

    // The witness: a copy expired for another reason reports expired.
    crate::reach::expire(&core.conn().unwrap()).unwrap();
    assert_eq!(core.status().unwrap().hydration, crate::Hydration::Expired);
}

const FILE_TYPES: &[(&str, Option<&str>)] = &[
    ("core.note", None),
    ("core.file", None),
    ("core.file.image", Some("core.file")),
];

fn files_in(dir: &std::path::Path) -> (std::path::PathBuf, std::path::PathBuf) {
    let photo = dir.join("photo.png");
    std::fs::write(&photo, b"twelve bytes").unwrap();
    let longer = dir.join("longer.png");
    std::fs::write(&longer, b"fifteen bytes!!").unwrap();
    (photo, longer)
}

fn file_writes_while_not_whole(core: &Core, dir: &std::path::Path, held: &str) -> String {
    let (photo, longer) = files_in(dir);
    let draft = crate::Draft {
        r#type: "core.file.image".into(),
        properties: json!({ "title": "photo.png" }).as_object().unwrap().clone(),
        ..Default::default()
    };
    let created = core
        .create_file_item(&photo, &draft)
        .unwrap()
        .item_id
        .unwrap();
    core.add_file(&photo, &crate::Attachment::default(), &[])
        .unwrap();
    let attached = core
        .attach(held, &longer, &crate::Attachment::default())
        .unwrap();
    let edit = Edit {
        base_version: Some(core.get(&created).unwrap().unwrap().version),
        ..Default::default()
    };
    core.update_file_item(&created, &longer, &edit, crate::Based::OnHeld)
        .unwrap();
    assert_eq!(
        core.update_file_item("never-held", &longer, &edit, crate::Based::OnHeld),
        Err(CoreError::HydrationIncomplete),
    );
    assert_eq!(
        core.attach("never-held", &longer, &crate::Attachment::default())
            .map(|_| ()),
        Err(CoreError::HydrationIncomplete),
    );
    attached.upload.blob.unwrap()
}

#[test]
fn a_stale_copy_queues_file_writes_to_held_rows_and_new_files() {
    let server = Scripted::start();
    let dir = tempfile::tempdir().unwrap();
    let core = crate::stop_tests::copy_in_keyed(&server, dir.path(), "k");
    server.on(
        "/types",
        vec![scripted::certified(scripted::types(FILE_TYPES))],
    );
    let core = aged_out_on(&server, core);
    let asked = server.asked();
    let attached = file_writes_while_not_whole(&core, dir.path(), "kept");
    assert_eq!(
        server.asked(),
        asked,
        "a file write on a stale copy reached the server"
    );
    // Four uploads, three file items, an attachment edge and an update.
    assert_eq!(core.queue().unwrap().len(), 9);
    assert!(core.blob_held(&attached).unwrap());
}

#[test]
fn a_first_fill_queues_file_writes_to_held_rows_and_new_files_and_keeps_their_bytes() {
    let server = Scripted::start();
    let dir = tempfile::tempdir().unwrap();
    let core = Core::open(
        dir.path().join("core.sqlite"),
        Some(crate::Server {
            url: server.url(),
            key: "k".into(),
        }),
    )
    .unwrap();
    let core = first_fill_interrupted_on(&server, core, FILE_TYPES);
    let attached = file_writes_while_not_whole(&core, dir.path(), "held");
    assert_eq!(core.queue().unwrap().len(), 9);

    server.on("/items", vec![page(vec![row("arriving", 1, &[])], None)]);
    server.on("/items/bulk-get", vec![no_pins()]);
    server.on(
        "/events",
        vec![head("10"), replay(vec![], "10"), replay(vec![], "10")],
    );
    hydrate(&core).unwrap();
    assert!(
        core.blob_held(&attached).unwrap(),
        "the bytes of a file attached during the fill went when it completed"
    );
}

#[test]
fn a_follow_waits_out_a_refill_begun_and_refuses_a_stale_copy_none_has_begun() {
    let server = Scripted::start();
    let core = aged_out(&server);
    let stop = AtomicBool::new(false);
    // The witness: a stale copy no refill has begun is refused at once.
    assert_eq!(
        core.follow(&stop, false, |_| {}),
        Err(CoreError::CopyExpired {
            reason: "catchup_too_old".into(),
            server: None,
        })
    );

    server.on(
        "/items",
        vec![
            page(vec![row("kept", 1, &[])], Some("2")),
            scripted::refusal(503, "unavailable"),
        ],
    );
    server.on("/events", vec![head("60")]);
    assert!(hydrate(&core).is_err());
    let asked = server.seen("/events").len();
    let stop = Arc::new(AtomicBool::new(false));
    let (done, ended) = std::sync::mpsc::channel();
    {
        let (core, stop) = (Arc::clone(&core), Arc::clone(&stop));
        std::thread::spawn(move || {
            let _ = done.send(core.follow(&stop, false, |_| {}));
        });
    }
    std::thread::sleep(std::time::Duration::from_millis(400));
    assert!(
        ended.try_recv().is_err(),
        "a follow on a copy part way through a refill ended rather than waiting"
    );
    assert_eq!(
        server.seen("/events").len(),
        asked,
        "the waiting follow asked the server"
    );
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    assert_eq!(
        ended
            .recv_timeout(std::time::Duration::from_secs(5))
            .expect("the waiting follow did not end when stopped"),
        Ok(crate::FollowReport::default())
    );
}

#[test]
fn a_refusal_of_the_credential_or_reach_before_a_refill_reads_a_page_ends_the_stale_copy() {
    // The witness: a refusal that says nothing of the credential or the reach leaves the copy stale.
    let server = Scripted::start();
    let core = aged_out(&server);
    server.on("/events", vec![scripted::refusal(503, "unavailable")]);
    assert!(hydrate(&core).is_err());
    assert_eq!(listed(&core).unwrap().0, Completeness::Stale);

    for (path, answer, reason, status) in [
        (
            "/events",
            scripted::refusal(401, "unauthorized"),
            "credential_ended",
            401,
        ),
        (
            "/types",
            scripted::refusal(409, "reach_changed"),
            "reach_changed",
            409,
        ),
    ] {
        let server = Scripted::start();
        let core = aged_out(&server);
        server.on("/events", vec![head("60")]);
        server.on(path, vec![answer]);

        let ended = hydrate(&core).unwrap_err();
        assert!(matches!(&ended, CoreError::CopyExpired { reason: said, .. } if said == reason));
        assert!(
            ended.answer().is_some_and(|answer| answer.status == status),
            "{reason}"
        );

        assert_eq!(
            listed(&core),
            Err(CoreError::HydrationIncomplete),
            "{reason}: the copy still answered stale"
        );
        assert_eq!(
            core.add_tag("kept", "mine"),
            Err(CoreError::HydrationIncomplete),
            "{reason}: the copy still took a write"
        );
        assert_eq!(core.status().unwrap().hydration, crate::Hydration::Expired);
        assert_eq!(
            store::meta_get(&core.conn().unwrap(), store::META_REFILL).unwrap(),
            None
        );
    }
}

#[test]
fn a_server_restored_before_any_refill_clears_rather_than_fill_over_later_versions() {
    let server = Scripted::start();
    let core = aged_out_after(&server, copy(&server), |core| {
        put(core, &[row("kept", 5, &[])]);
    });
    assert_eq!(core.get("kept").unwrap().unwrap().version, 5);

    server.on(
        "/items",
        vec![page(
            vec![row("kept", 2, &[]), row("changed", 1, &[])],
            None,
        )],
    );
    server.on("/items/bulk-get", vec![pinned_row()]);
    lost_on(&server);
    server.on("/events", vec![head("2"), replay(vec![], "2")]);
    let report = hydrate(&core).unwrap();

    assert!(
        !report.in_place,
        "a refill of a restored server filled over rows it may never have held"
    );
    assert_eq!(
        core.get("kept").unwrap().unwrap().version,
        2,
        "the copy kept a version the restored server never had"
    );
    assert_eq!(
        ids(&listed(&core).unwrap().1),
        ["changed", "gone", "kept", "pinned"]
    );
    assert_eq!(kept_blocked(&core), held_lost());
}

#[test]
fn a_restore_keeps_a_read_only_item_only_where_this_device_wrote_to_it() {
    for written in [false, true] {
        let server = Scripted::start();
        let core = aged_out_after(&server, copy(&server), |core| {
            core.conn()
                .unwrap()
                .execute("UPDATE items SET read_only = 1 WHERE id = 'gone'", [])
                .unwrap();
            if written {
                receipt(core, "gone", 1, false, true);
            }
        });
        server.on(
            "/items",
            vec![page(
                vec![row("kept", 2, &[]), row("changed", 1, &[])],
                None,
            )],
        );
        server.on("/items/bulk-get", vec![pinned_row()]);
        lost_on(&server);
        server.on("/events", vec![head("2"), replay(vec![], "2")]);
        hydrate(&core).unwrap();

        let gone = ("CreateItem".to_string(), "gone".to_string());
        assert_eq!(
            kept_blocked(&core).contains(&gone),
            written,
            "written here: {written}"
        );
    }
}

fn receipt(core: &Core, id: &str, version: i64, removal: bool, seen: bool) {
    receipt_of(core, "item", id, version, removal, seen);
}

fn receipt_of(core: &Core, subject: &str, id: &str, version: i64, removal: bool, seen: bool) {
    core.conn()
        .unwrap()
        .execute(
            "INSERT INTO answer_receipts
               (write_id, subject, id, version, updated_at, removal, answered_at, seen)
             VALUES (?1, ?7, ?2, ?3, '2026-01-01T00:00:00Z', ?4, ?5, ?6)",
            rusqlite::params![
                format!("w {id}"),
                id,
                version,
                removal,
                store::now_millis(),
                seen,
                subject
            ],
        )
        .unwrap();
}

fn unseen_receipts(core: &Core) -> i64 {
    core.conn()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM answer_receipts WHERE seen = 0",
            [],
            |row| row.get(0),
        )
        .unwrap()
}

#[test]
fn a_restore_comparison_sets_aside_a_removal_whose_read_says_nothing() {
    let server = Scripted::start();
    let core = aged_out_after(&server, copy(&server), |core| {
        put(core, &[row("kept", 5, &[])]);
    });
    receipt(&core, "binned", 1, true, true);
    server.on(
        "/items/binned",
        vec![scripted::certified(scripted::refusal(403, "forbidden"))],
    );
    server.on(
        "/items",
        vec![page(
            vec![row("kept", 2, &[]), row("changed", 1, &[])],
            None,
        )],
    );
    server.on("/items/bulk-get", vec![pinned_row()]);
    lost_on(&server);
    server.on("/events", vec![head("2"), replay(vec![], "2")]);
    let report = hydrate(&core).unwrap();

    assert!(!report.in_place);
    assert_eq!(
        server.seen("/items/binned").len(),
        1,
        "the comparison read the removal"
    );
    assert_eq!(kept_blocked(&core), held_lost());
    assert_eq!(
        unseen_receipts(&core),
        0,
        "the unreadable removal stayed to be read"
    );
}

#[test]
fn a_refill_of_the_same_instance_reads_no_row_it_brought_back_as_the_server_answered() {
    let server = Scripted::start();
    let core = aged_out(&server);
    receipt(&core, "kept", 1, false, false);
    server.on(
        "/items/kept",
        vec![scripted::certified(scripted::json(
            200,
            &row("kept", 1, &[]).to_string(),
        ))],
    );
    server.on("/items", refill_pages());
    server.on("/events", vec![head("60"), replay(vec![], "60")]);
    let report = hydrate(&core).unwrap();

    assert!(report.in_place);
    assert!(
        server.seen("/items/kept").is_empty(),
        "a row the refill brought at the stamp its receipt names was read again"
    );
    assert!(core.queue().unwrap().is_empty());
    assert_eq!(unseen_receipts(&core), 0);
}

#[test]
fn a_refill_of_the_same_instance_keeps_a_row_the_server_lost_that_the_walk_left_out() {
    let server = Scripted::start();
    let core = aged_out(&server);
    receipt(&core, "gone", 1, false, false);
    server.on(
        "/items/gone",
        vec![scripted::certified(scripted::refusal(404, "not_found"))],
    );
    server.on("/items", refill_pages());
    server.on("/events", vec![head("60"), replay(vec![], "60")]);
    let report = hydrate(&core).unwrap();

    assert!(report.in_place);
    assert_eq!(server.seen("/items/gone").len(), 1);
    assert_eq!(
        kept_blocked(&core),
        [("CreateItem".to_string(), "gone".to_string())],
        "the row the walk left out was judged by the copy's own stale row"
    );
}

fn row_as(id: &str, version: i64, title: &str, state: &str, updated_at: &str) -> Value {
    let mut row = row(id, version, &[]);
    row["item"]["properties"]["title"] = title.into();
    row["item"]["state"] = state.into();
    row["item"]["updated_at"] = updated_at.into();
    row
}

fn beneath_version(core: &Core, subject: crate::model::Subject, id: &str) -> Option<i64> {
    let conn = core.conn().unwrap();
    match subject {
        crate::model::Subject::Item => store::beneath_item(&conn, id)
            .unwrap()
            .map(|item| item.version),
        crate::model::Subject::Edge => store::beneath_edge(&conn, id)
            .unwrap()
            .map(|edge| edge.version),
    }
}

#[test]
fn a_refill_in_place_puts_back_an_edit_the_server_holds_at_an_earlier_version() {
    let server = Scripted::start();
    let core = aged_out_after(&server, copy(&server), |core| {
        put(
            core,
            &[row_as(
                "kept",
                2,
                "kept, edited",
                "active",
                "2026-01-01T00:00:00Z",
            )],
        );
    });
    receipt(&core, "kept", 2, false, false);
    server.on(
        "/items/kept",
        vec![scripted::certified(scripted::json(
            200,
            &row("kept", 1, &[]).to_string(),
        ))],
    );
    server.on("/items", refill_pages());
    server.on("/events", vec![head("60"), replay(vec![], "60")]);
    let report = hydrate(&core).unwrap();

    assert!(report.in_place);
    assert_eq!(
        kept_blocked(&core),
        [("UpdateItem".to_string(), "kept".to_string())],
        "the refill judged the row by the copy's own later version"
    );
    assert_eq!(server.seen("/items/kept").len(), 1);
    assert_eq!(
        core.get("kept").unwrap().unwrap().properties["title"],
        "kept, edited"
    );
    assert_eq!(
        beneath_version(&core, crate::model::Subject::Item, "kept"),
        Some(1),
        "the edit waits over a row the server does not hold"
    );
}

#[test]
fn a_refill_in_place_puts_back_an_edge_edit_the_server_holds_at_an_earlier_version() {
    let server = Scripted::start();
    let core = aged_out_after(&server, copy(&server), |core| {
        let mut edge = edge_of("stays", "kept", "changed");
        edge["version"] = 2.into();
        edge["properties"] = json!({"note": "edited"});
        let edge: crate::wire::WireEdge = serde_json::from_value(edge).unwrap();
        store::put_server_edge(&core.conn().unwrap(), &edge).unwrap();
    });
    receipt_of(&core, "edge", "stays", 2, false, false);
    server.on(
        "/edges/stays",
        vec![scripted::certified(scripted::json(
            200,
            &json!({"edge": edge_of("stays", "kept", "changed")}).to_string(),
        ))],
    );
    server.on("/items", refill_pages());
    server.on("/events", vec![head("60"), replay(vec![], "60")]);
    let report = hydrate(&core).unwrap();

    assert!(report.in_place);
    assert_eq!(
        kept_blocked(&core),
        [("UpdateEdge".to_string(), "stays".to_string())],
        "the refill judged the edge by the copy's own later version"
    );
    assert_eq!(server.seen("/edges/stays").len(), 1);
    assert_eq!(
        beneath_version(&core, crate::model::Subject::Edge, "stays"),
        Some(1),
        "the edit waits over an edge the server does not hold"
    );
}

#[test]
fn a_refill_in_place_puts_back_in_the_bin_an_item_the_server_holds_out_of_it() {
    let server = Scripted::start();
    let core = aged_out_after(&server, copy(&server), |core| {
        put(
            core,
            &[row_as("kept", 1, "kept", "trashed", "2026-01-02T00:00:00Z")],
        );
    });
    receipt(&core, "kept", 1, true, false);
    server.on(
        "/items/kept",
        vec![scripted::certified(scripted::json(
            200,
            &row("kept", 1, &[]).to_string(),
        ))],
    );
    server.on("/items", refill_pages());
    server.on("/events", vec![head("60"), replay(vec![], "60")]);
    let report = hydrate(&core).unwrap();

    assert!(report.in_place);
    assert_eq!(
        kept_blocked(&core),
        [("TransitionItem".to_string(), "kept".to_string())],
        "the refill judged the removal by the copy's own row in the bin"
    );
    assert_eq!(
        beneath_version(&core, crate::model::Subject::Item, "kept"),
        Some(1)
    );
}

#[test]
fn a_refill_in_place_puts_back_an_edit_the_stream_showed_that_the_server_holds_at_an_earlier_version()
 {
    let server = Scripted::start();
    let core = aged_out_after(&server, copy(&server), |core| {
        put(
            core,
            &[row_as(
                "kept",
                2,
                "kept, edited",
                "active",
                "2026-01-01T00:00:00Z",
            )],
        );
    });
    receipt(&core, "kept", 2, false, true);
    server.on(
        "/items/kept",
        vec![scripted::certified(scripted::json(
            200,
            &row("kept", 1, &[]).to_string(),
        ))],
    );
    server.on("/items", refill_pages());
    server.on("/events", vec![head("60"), replay(vec![], "60")]);
    let report = hydrate(&core).unwrap();

    assert!(report.in_place);
    assert_eq!(
        kept_blocked(&core),
        [("UpdateItem".to_string(), "kept".to_string())],
        "the copy kept its later row over the server's with nothing queued"
    );
    assert_eq!(server.seen("/items/kept").len(), 1);
    assert_eq!(
        core.get("kept").unwrap().unwrap().properties["title"],
        "kept, edited"
    );
    assert_eq!(
        beneath_version(&core, crate::model::Subject::Item, "kept"),
        Some(1)
    );
}

#[test]
fn a_refill_in_place_puts_back_an_edge_edit_the_stream_showed_that_the_server_holds_at_an_earlier_version()
 {
    let server = Scripted::start();
    let core = aged_out_after(&server, copy(&server), |core| {
        let mut edge = edge_of("stays", "kept", "changed");
        edge["version"] = 2.into();
        edge["properties"] = json!({"note": "edited"});
        let edge: crate::wire::WireEdge = serde_json::from_value(edge).unwrap();
        store::put_server_edge(&core.conn().unwrap(), &edge).unwrap();
    });
    receipt_of(&core, "edge", "stays", 2, false, true);
    server.on(
        "/edges/stays",
        vec![scripted::certified(scripted::json(
            200,
            &json!({"edge": edge_of("stays", "kept", "changed")}).to_string(),
        ))],
    );
    server.on("/items", refill_pages());
    server.on("/events", vec![head("60"), replay(vec![], "60")]);
    let report = hydrate(&core).unwrap();

    assert!(report.in_place);
    assert_eq!(
        kept_blocked(&core),
        [("UpdateEdge".to_string(), "stays".to_string())],
        "the copy kept its later edge over the server's with nothing queued"
    );
    assert_eq!(server.seen("/edges/stays").len(), 1);
    assert_eq!(
        beneath_version(&core, crate::model::Subject::Edge, "stays"),
        Some(1)
    );
}

fn answered_while_listed(server_row: Value) -> (Scripted, Arc<Core>) {
    let server = Scripted::start();
    let core = aged_out_after(&server, copy(&server), |core| {
        put(
            core,
            &[row_as(
                "kept",
                2,
                "kept, edited",
                "active",
                "2026-01-02T00:00:00Z",
            )],
        );
    });
    server.on(
        "/items/kept",
        vec![scripted::certified(scripted::json(
            200,
            &server_row.to_string(),
        ))],
    );
    server.on("/items", refill_pages());
    server.on("/events", vec![head("60"), replay(vec![], "60")]);
    (server, core)
}

#[test]
fn a_write_answered_while_a_refill_lists_its_row_keeps_nothing_where_the_server_holds_it() {
    let (server, core) = answered_while_listed(row_as(
        "kept",
        2,
        "kept, edited",
        "active",
        "2026-01-02T00:00:00Z",
    ));
    let report = hydrate(&core).unwrap();

    assert!(report.in_place);
    assert_eq!(
        server.seen("/items/kept").len(),
        1,
        "the row refused as older was not read"
    );
    assert!(core.queue().unwrap().is_empty());
    assert_eq!(core.get("kept").unwrap().unwrap().version, 2);
}

#[test]
fn a_write_answered_while_a_refill_lists_its_row_takes_the_later_row_the_server_holds() {
    let (server, core) = answered_while_listed(row_as(
        "kept",
        3,
        "kept, later",
        "active",
        "2026-01-03T00:00:00Z",
    ));
    // The server's history holds the version the copy holds, so another writer moved it on.
    let mut held =
        row_as("kept", 2, "kept, edited", "active", "2026-01-02T00:00:00Z")["item"].clone();
    held["fingerprint"] = Value::Null;
    server.on(
        "/items/kept/versions",
        vec![scripted::certified(scripted::json(
            200,
            &json!({"data": [held], "next_cursor": null}).to_string(),
        ))],
    );
    let report = hydrate(&core).unwrap();

    assert!(report.in_place);
    assert_eq!(server.seen("/items/kept").len(), 1);
    assert!(core.queue().unwrap().is_empty());
    let held = core.get("kept").unwrap().unwrap();
    assert_eq!(
        (held.version, held.properties["title"].clone()),
        (3, json!("kept, later")),
        "the copy kept its row over the later one the server holds"
    );
}

#[test]
fn a_restore_found_in_a_copy_with_nothing_to_set_aside_still_puts_back_a_removal() {
    let server = Scripted::start();
    let core = aged_out_after(&server, copy(&server), |core| {
        core.conn()
            .unwrap()
            .execute_batch("DELETE FROM edges; DELETE FROM items;")
            .unwrap();
    });
    receipt(&core, "binned", 1, true, true);
    server.on(
        "/items",
        vec![page(
            vec![
                row("kept", 1, &[]),
                row("changed", 1, &[]),
                row("binned", 1, &[]),
            ],
            None,
        )],
    );
    server.on("/items/bulk-get", vec![pinned_row()]);
    server.on("/events", vec![head("2"), replay(vec![], "2")]);
    let report = hydrate(&core).unwrap();

    assert!(!report.in_place);
    assert_eq!(
        kept_blocked(&core),
        [("TransitionItem".to_string(), "binned".to_string())],
        "a restore found with nothing set aside read no removal"
    );
}

#[test]
fn a_hydration_under_another_reach_keeps_nothing_its_reads_cannot_tell_lost() {
    let server = Scripted::start();
    let core = aged_out(&server);
    receipt(&core, "gone", 1, false, false);
    let other = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    server.on(
        "/types",
        vec![scripted::certified_under(
            scripted::types(&[("core.note", None)]),
            other,
        )],
    );
    server.on(
        "/edge-types",
        vec![scripted::certified_under(scripted::edge_types(&[]), other)],
    );
    server.on(
        "/keys/current",
        vec![scripted::certified_under(
            scripted::json(200, r#"{"type_permissions":{"core.note":"read"}}"#),
            other,
        )],
    );
    server.on(
        "/items/gone",
        vec![scripted::certified_under(
            scripted::refusal(404, "not_found"),
            other,
        )],
    );
    server.on(
        "/items",
        vec![page_under(vec![row("kept", 1, &[])], None, other)],
    );
    server.on("/items/bulk-get", vec![pinned_row_under(other)]);
    server.on(
        "/events",
        vec![
            head_under("60", other),
            scripted::stream(
                vec![
                    scripted::copy_marker_under("stream_cursor", "60", other),
                    scripted::copy_marker_under("stream_live", "60", other),
                ],
                Then::End,
            ),
        ],
    );
    let report = hydrate(&core).unwrap();

    assert!(!report.in_place);
    assert!(
        server.seen("/items/gone").is_empty(),
        "a hydration under another reach read a receipt"
    );
    assert!(
        core.queue().unwrap().is_empty(),
        "a row the new reach cannot read was kept as lost"
    );
}

#[test]
fn a_refill_from_a_head_level_with_the_cursor_it_held_fills_in_place() {
    let server = Scripted::start();
    let core = aged_out(&server);
    server.on("/items", refill_pages());
    server.on("/items/bulk-get", vec![pinned_row()]);
    server.on("/events", vec![head("10"), replay(vec![], "10")]);
    assert!(hydrate(&core).unwrap().in_place);
}

#[test]
fn an_edge_write_waits_for_a_whole_copy_and_an_item_write_does_not() {
    let server = Scripted::start();
    let core = aged_out(&server);
    let queued = core.queue().unwrap().len();
    let moved = crate::EdgeEdit {
        base_version: Some(1),
        to_id: Some("gone".into()),
        ..Default::default()
    };
    let created = crate::EdgeDraft {
        from_id: "kept".into(),
        to_id: "gone".into(),
        edge_type: "core.related".into(),
        ..Default::default()
    };
    let mut edited = crate::EdgeEdit {
        base_version: Some(1),
        ..Default::default()
    };
    edited.properties.insert("note".into(), json!("mine"));
    assert_eq!(
        core.create_edge(&created).map(|_| ()),
        Err(CoreError::HydrationIncomplete)
    );
    assert_eq!(
        core.update_edge("stays", &moved).map(|_| ()),
        Err(CoreError::HydrationIncomplete)
    );
    assert_eq!(
        core.update_edge("stays", &edited).map(|_| ()),
        Err(CoreError::HydrationIncomplete)
    );
    assert_eq!(
        core.delete_edge("stays").map(|_| ()),
        Err(CoreError::HydrationIncomplete)
    );
    assert_eq!(core.queue().unwrap().len(), queued);
    assert_eq!(
        store::edge_by_id(&core.conn().unwrap(), "stays")
            .unwrap()
            .map(|edge| edge.to_id),
        Some("changed".into())
    );
    core.add_tag("kept", "mine").unwrap();

    server.on("/items", refill_pages());
    server.on("/items/bulk-get", vec![pinned_row()]);
    server.on("/events", vec![head("60"), replay(vec![], "60")]);
    hydrate(&core).unwrap();

    // The witness: the whole copy takes each of them.
    core.update_edge("stays", &edited).unwrap().unwrap();
    core.create_edge(&crate::EdgeDraft {
        to_id: "added".into(),
        ..created
    })
    .unwrap();
    core.delete_edge("stays").unwrap();
}

#[test]
fn an_edge_write_part_way_through_a_first_fill_is_refused() {
    let server = Scripted::start();
    let core = first_fill_interrupted(&server);
    let new = core
        .create_item(&crate::stop_tests::note(None))
        .unwrap()
        .item_id
        .unwrap();
    assert_eq!(
        core.create_edge(&crate::EdgeDraft {
            from_id: "held".into(),
            to_id: new,
            edge_type: "core.related".into(),
            ..Default::default()
        })
        .map(|_| ()),
        Err(CoreError::HydrationIncomplete)
    );
    assert_eq!(core.queue().unwrap().len(), 1);
}

fn linking_row(id: &str, version: i64, linked: &str, edge: &str) -> Value {
    let mut row = row(id, version, &[]);
    row["item"]["properties"]["body"] = json!(format!("see [[{linked}]]"));
    let mut reference = edge_of(edge, id, linked);
    reference["edge_type"] = json!(crate::body::rule::LINK_EDGE);
    row["item"]["edges"] = json!({
        crate::body::rule::LINK_EDGE: {"data": [reference], "next_cursor": null}
    });
    row
}

#[test]
fn a_body_edit_of_a_held_note_with_links_is_queued_while_the_copy_is_stale() {
    let server = Scripted::start();
    let core = aged_out_after(&server, copy(&server), |core| {
        put(core, &[linking_row("linking", 1, "kept", "link")]);
    });
    assert!(edge_held(&core, "link"));
    let mut edit = Edit {
        base_version: Some(1),
        ..Default::default()
    };
    edit.properties
        .insert("body".into(), json!("see [[changed]] and not the other"));

    let queued = core.update_item("linking", &edit).unwrap();

    assert_eq!(
        core.get("linking").unwrap().unwrap().properties["body"],
        json!("see [[changed]] and not the other")
    );
    let waiting = core.queue().unwrap();
    assert_eq!(
        waiting
            .iter()
            .map(|row| row.id.as_str())
            .collect::<Vec<_>>(),
        [queued.id.as_str()],
        "the edit queued edge writes while the copy was not whole"
    );
    let checks: i64 = core
        .conn()
        .unwrap()
        .query_row(
            "SELECT count(*) FROM body_checks WHERE write_id = ?1",
            [&queued.id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(checks, 1, "the edit's links are not read on its answer");
    assert_eq!(
        core.body_links("linking"),
        Err(CoreError::HydrationIncomplete)
    );

    server.on(
        "/items",
        vec![page(
            vec![
                linking_row("linking", 1, "kept", "link"),
                row("kept", 1, &[]),
                row("changed", 1, &[]),
            ],
            None,
        )],
    );
    server.on("/items/bulk-get", vec![pinned_row()]);
    server.on("/events", vec![head("60"), replay(vec![], "60")]);
    hydrate(&core).unwrap();

    let links = core.body_links("linking").unwrap();
    assert_eq!(
        links
            .links
            .iter()
            .map(|link| link.name.as_str())
            .collect::<Vec<_>>(),
        ["changed"]
    );
    assert_eq!(
        core.get("linking").unwrap().unwrap().properties["body"],
        json!("see [[changed]] and not the other")
    );
}

#[test]
fn a_keyed_create_queued_while_stale_reads_its_body_on_the_row_it_lands_on() {
    let server = Scripted::start();
    let core = aged_out(&server);
    let mut draft = crate::stop_tests::note(None);
    draft.source = Some("importer".into());
    draft.source_id = Some("held-key".into());
    draft
        .properties
        .insert("body".into(), json!("see [[kept]]"));
    let created = core.create_item(&draft).unwrap();
    let minted = created.item_id.clone().unwrap();
    let host_of = |core: &Core| -> Option<String> {
        core.conn()
            .unwrap()
            .query_row(
                "SELECT item_id FROM body_checks WHERE write_id = ?1",
                [&created.id],
                |row| row.get(0),
            )
            .ok()
    };
    assert_eq!(host_of(&core).as_deref(), Some(minted.as_str()));

    let mut held = row("held", 1, &[]);
    held["item"]["properties"]["body"] = json!("see [[kept]]");
    server.on(
        "/items",
        vec![page(
            vec![
                row("kept", 1, &[("stays", "changed")]),
                row("changed", 1, &[]),
                held,
            ],
            None,
        )],
    );
    server.on("/items/bulk-get", vec![pinned_row()]);
    server.on("/events", vec![head("60"), replay(vec![], "60")]);
    hydrate(&core).unwrap();

    {
        let mut conn = core.conn().unwrap();
        let tx = conn.transaction().unwrap();
        store::adopt_answered_id(&tx, &minted, "held").unwrap();
        store::record_verdict(
            &tx,
            &created.id,
            &store::Answered {
                verdict: crate::Verdict::Accepted,
                reason: None,
                answer: None,
                conflicted_copy_id: None,
            },
        )
        .unwrap();
        tx.commit().unwrap();
    }
    assert_eq!(
        host_of(&core).as_deref(),
        Some("held"),
        "the deferred body check stayed on the minted id"
    );
    crate::body::rule::after_answers_of(&mut core.conn().unwrap(), None).unwrap();

    assert_eq!(host_of(&core), None);
    let read: Vec<(String, String)> = {
        let conn = core.conn().unwrap();
        let mut statement = conn
            .prepare("SELECT item_id, text FROM body_names WHERE write_id = ?1")
            .unwrap();
        statement
            .query_map([&created.id], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    assert_eq!(
        read,
        [("held".to_string(), "kept".to_string())],
        "the create's link was not read on the row it landed on"
    );
}

#[test]
fn a_refill_interrupted_and_resumed_under_another_instance_or_reach_says_why_it_restarted() {
    for (key, reason) in [
        (
            store::META_INSTANCE_ID,
            crate::model::HydrateRestart::InstanceChanged,
        ),
        (
            crate::reach::FENCE,
            crate::model::HydrateRestart::ReachChanged,
        ),
    ] {
        let server = Scripted::start();
        let core = aged_out(&server);
        server.on(
            "/items",
            vec![
                page(vec![row("kept", 1, &[("stays", "changed")])], Some("2")),
                scripted::refusal(503, "unavailable"),
            ],
        );
        server.on("/events", vec![head("60")]);
        assert!(matches!(hydrate(&core), Err(CoreError::Server { .. })));
        {
            let conn = core.conn().unwrap();
            assert!(
                store::meta_get(&conn, store::META_HYDRATE_RESUME)
                    .unwrap()
                    .is_some(),
                "the witness: the refill was interrupted part way"
            );
            let elsewhere = "b".repeat(64);
            let mut refill = store::refill(&conn).unwrap().unwrap();
            if key == store::META_INSTANCE_ID {
                refill.instance = elsewhere.clone();
            } else {
                refill.reach = elsewhere.clone();
            }
            store::meta_set(&conn, key, &elsewhere).unwrap();
            store::meta_set(
                &conn,
                store::META_REFILL,
                &serde_json::to_string(&refill).unwrap(),
            )
            .unwrap();
        }

        server.on("/items", vec![page(vec![row("kept", 1, &[])], None)]);
        server.on("/items/bulk-get", vec![no_pins()]);
        server.on("/events", vec![head("60"), replay(vec![], "60")]);
        let report = hydrate(&core).unwrap();

        assert_eq!(report.restarted, Some(reason), "{report:?}");
        assert!(!report.resumed && !report.in_place, "{report:?}");
        assert_eq!(
            ids(&listed(&core).unwrap().1),
            ["kept"],
            "{reason:?}: a row of the copy built elsewhere stayed"
        );
    }
}

#[test]
fn a_refill_forgets_the_removals_it_read_past_but_one_still_waiting() {
    let server = Scripted::start();
    let core = aged_out_after(&server, copy(&server), |core| {
        core.delete_edge("stays").unwrap();
        let conn = core.conn().unwrap();
        store::removal_sent(&conn, crate::model::Subject::Item, "added").unwrap();
        store::removal_accepted(&conn, crate::model::Subject::Item, "added").unwrap();
    });
    let marks = |core: &Core| -> Vec<String> {
        let conn = core.conn().unwrap();
        let mut statement = conn
            .prepare("SELECT key FROM meta WHERE key LIKE 'removal/%' ORDER BY key")
            .unwrap();
        statement
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    assert_eq!(marks(&core), ["removal/edge/stays", "removal/item/added"]);
    server.on("/items", refill_pages());
    server.on("/items/bulk-get", vec![pinned_row()]);
    let changed = scripted::item_payload("item.updated", "added", "core.note", 2);
    let mut changed: Value = serde_json::from_str(&changed).unwrap();
    changed["listed"] = true.into();
    server.on(
        "/events",
        vec![
            head("60"),
            replay(
                vec![scripted::event("61", "item.updated", &changed.to_string())],
                "61",
            ),
        ],
    );

    hydrate(&core).unwrap();

    assert_eq!(
        marks(&core),
        ["removal/edge/stays"],
        "a refill kept a removal it read past, or forgot the delete still waiting"
    );
    let (_, held) = listed(&core).unwrap();
    assert!(
        held.contains(&("added".to_string(), 2)),
        "a removal the refill read past hid a later change: {held:?}"
    );
}

fn hidden_row(id: &str, version: i64) -> Value {
    let payload: Value = serde_json::from_str(&scripted::item_payload(
        "item.updated",
        id,
        "app.thing",
        version,
    ))
    .unwrap();
    json!({"item": payload["item"], "metadata": payload["metadata"], "listed": true})
}

fn read_by_id(rows: &[Value]) -> Answer {
    let body = json!({
        "data": rows.iter().map(|row| row["item"].clone()).collect::<Vec<_>>(),
        "metadata": rows
            .iter()
            .map(|row| json!({"item_id": row["item"]["id"], "tags": [], "extensions": {}}))
            .collect::<Vec<_>>(),
        "listed": rows.iter().map(|_| true).collect::<Vec<_>>(),
    });
    scripted::certified(scripted::json(200, &body.to_string()))
}

fn holding_hidden(server: &Scripted, types: &str) -> Arc<Core> {
    server.on(
        "/types",
        vec![scripted::certified(scripted::types(&[
            ("core.note", None),
            ("app.thing", None),
        ]))],
    );
    aged_out_after(server, copy(server), |core| {
        let conn = core.conn().unwrap();
        store::meta_set(&conn, store::META_SLICE_TYPES, types).unwrap();
        drop(conn);
        put(
            core,
            &[hidden_row("app-kept", 1), hidden_row("app-purged", 1)],
        );
    })
}

fn hydrate_every_type(core: &Core) -> crate::Result<HydrateReport> {
    core.hydrate_until(
        &["*".into()],
        SliceTier::Library,
        &[],
        &AtomicBool::new(false),
    )
}

#[test]
fn a_refill_keeps_the_hidden_rows_a_catch_up_would_at_the_servers_versions() {
    let server = Scripted::start();
    let core = holding_hidden(&server, "[\"*\"]");
    server.on("/items", vec![page(vec![row("kept", 1, &[])], None)]);
    server.on(
        "/items/bulk-get",
        vec![pinned_row(), read_by_id(&[hidden_row("app-kept", 3)])],
    );
    server.on("/events", vec![head("60"), replay(vec![], "60")]);

    let report = hydrate_every_type(&core).unwrap();

    assert!(report.in_place);
    assert_eq!(
        core.get("app-kept").unwrap().map(|item| item.version),
        Some(3),
        "a held hidden row was let go, or kept at the version it held"
    );
    assert_eq!(
        core.get("app-purged").unwrap(),
        None,
        "a hidden row the server no longer answers stayed"
    );
    assert!(
        core.get("gone").unwrap().is_none(),
        "the witness: a visible row the walk left out stayed"
    );
}

#[test]
fn an_ordinary_catch_up_keeps_a_held_hidden_row_and_applies_its_update() {
    let server = Scripted::start();
    let core = copy(&server);
    crate::stop_tests::holding_a_catalog(&core);
    store::meta_set(&core.conn().unwrap(), store::META_SLICE_TYPES, "[\"*\"]").unwrap();
    put(
        &core,
        &[hidden_row("app-kept", 1), hidden_row("app-purged", 1)],
    );
    let mut payload: Value = serde_json::from_str(&scripted::item_payload(
        "item.updated",
        "app-kept",
        "app.thing",
        3,
    ))
    .unwrap();
    payload["listed"] = true.into();
    server.on(
        "/events",
        vec![scripted::stream(
            vec![
                scripted::copy_marker("stream_cursor", "10"),
                scripted::event("11", "item.updated", &payload.to_string()),
                scripted::copy_marker("stream_live", "11"),
            ],
            Then::End,
        )],
    );

    core.catch_up().unwrap();

    assert_eq!(
        core.get("app-kept").unwrap().map(|item| item.version),
        Some(3)
    );
    assert!(core.get("app-purged").unwrap().is_some());
}

#[test]
fn a_refill_lets_go_of_a_hidden_row_the_slice_no_longer_keeps() {
    let server = Scripted::start();
    let core = holding_hidden(&server, "[\"core.note\"]");
    server.on("/items", vec![page(vec![row("kept", 1, &[])], None)]);
    server.on("/items/bulk-get", vec![pinned_row()]);
    server.on("/events", vec![head("60"), replay(vec![], "60")]);

    hydrate(&core).unwrap();

    assert_eq!(core.get("app-kept").unwrap(), None);
}

fn binned_hidden_row(id: &str, version: i64) -> Value {
    let mut row = hidden_row(id, version);
    row["item"]["state"] = "trashed".into();
    row
}

fn binned_in(core: &Core, id: &str) -> Option<(i64, String)> {
    core.conn()
        .unwrap()
        .query_row(
            "SELECT version, state FROM items WHERE id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .ok()
}

#[test]
fn a_refill_keeps_a_held_hidden_row_in_the_bin_which_the_bulk_read_leaves_out() {
    let server = Scripted::start();
    let core = holding_hidden(&server, "[\"*\"]");
    put(&core, &[binned_hidden_row("app-binned", 1)]);
    server.on(
        "/items",
        vec![
            page(vec![row("kept", 1, &[])], None),
            page(vec![binned_hidden_row("app-binned", 4)], None),
        ],
    );
    server.on(
        "/items/bulk-get",
        vec![pinned_row(), read_by_id(&[hidden_row("app-kept", 3)])],
    );
    server.on("/events", vec![head("60"), replay(vec![], "60")]);

    let report = hydrate_every_type(&core).unwrap();

    assert!(report.in_place);
    assert_eq!(
        binned_in(&core, "app-binned"),
        Some((4, "trashed".to_string())),
        "a held hidden row in the bin was let go, or kept at the version it held"
    );
    assert_eq!(
        core.get("app-purged").unwrap(),
        None,
        "a hidden row the server answers nowhere, the bin included, stayed"
    );
}

#[test]
fn a_refill_asks_the_bin_for_its_held_hidden_rows_ten_to_a_read() {
    let server = Scripted::start();
    let core = holding_hidden(&server, "[\"*\"]");
    let ids: Vec<String> = (0..12)
        .map(|number| format!("app-binned-{number:02}"))
        .collect();
    let binned: Vec<Value> = ids.iter().map(|id| binned_hidden_row(id, 1)).collect();
    put(&core, &binned);
    let newer = |rows: &[String]| -> Answer {
        page(
            rows.iter().map(|id| binned_hidden_row(id, 4)).collect(),
            None,
        )
    };
    server.on(
        "/items",
        vec![
            page(vec![row("kept", 1, &[])], None),
            newer(&ids[..10]),
            newer(&ids[10..]),
        ],
    );
    server.on(
        "/items/bulk-get",
        vec![pinned_row(), read_by_id(&[hidden_row("app-kept", 3)])],
    );
    server.on("/events", vec![head("60"), replay(vec![], "60")]);

    hydrate_every_type(&core).unwrap();

    let reads: Vec<String> = server
        .seen("/items")
        .into_iter()
        .map(|seen| seen.query)
        .filter(|query| query.contains("state=trashed"))
        .collect();
    assert_eq!(
        reads.len(),
        2,
        "twelve held hidden rows in the bin were not asked for ten to a read: {reads:?}"
    );
    for query in &reads {
        assert!(
            query.matches("+OR+").count() + query.matches("%20OR%20").count() <= 9,
            "a read joined more than ten conditions, which the server refuses: {query}"
        );
    }
    for id in &ids {
        assert_eq!(
            binned_in(&core, id),
            Some((4, "trashed".to_string())),
            "{id} in the bin was not read"
        );
    }
}

#[test]
fn an_ordinary_catch_up_keeps_a_held_hidden_row_in_the_bin() {
    let server = Scripted::start();
    let core = copy(&server);
    crate::stop_tests::holding_a_catalog(&core);
    store::meta_set(&core.conn().unwrap(), store::META_SLICE_TYPES, "[\"*\"]").unwrap();
    put(&core, &[binned_hidden_row("app-binned", 1)]);
    server.on(
        "/events",
        vec![scripted::stream(
            vec![
                scripted::copy_marker("stream_cursor", "10"),
                scripted::copy_marker("stream_live", "10"),
            ],
            Then::End,
        )],
    );

    core.catch_up().unwrap();

    assert_eq!(
        binned_in(&core, "app-binned"),
        Some((1, "trashed".to_string()))
    );
}

/// A write of this device to `changed` the stream showed, answered at version 1 with `print`.
fn answered_seen(core: &Core, print: &str) {
    core.conn()
        .unwrap()
        .execute(
            "INSERT INTO answer_receipts
               (write_id, subject, id, version, updated_at, removal, answered_at, seen,
                fingerprint, kind, base)
             VALUES ('w-changed', 'item', 'changed', 1, '2026-01-01T00:00:00Z', 0, ?1, 1,
                     ?2, 'update_item', 'unproven')",
            rusqlite::params![store::now_millis(), print],
        )
        .unwrap();
}

fn held_print(core: &Core) -> String {
    core.get("changed").unwrap().unwrap().fingerprint().unwrap()
}

/// Versions of `changed`, each with its title and the fingerprint the server answers.
fn history_of_changed(versions: &[(i64, &str, &str)]) -> Answer {
    let data: Vec<Value> = versions
        .iter()
        .map(|(version, title, print)| {
            let mut snapshot = row("changed", *version, &[])["item"].clone();
            snapshot["properties"]["title"] = (*title).into();
            snapshot["fingerprint"] = (*print).into();
            snapshot
        })
        .collect();
    scripted::certified(scripted::json(
        200,
        &json!({ "data": data, "next_cursor": null }).to_string(),
    ))
}

fn refill_after_aged_cursor(server: &Scripted, receipt: impl FnOnce(&Core, String)) -> Arc<Core> {
    let core = aged_out_after(server, copy(server), |core| {
        let mut mine = row("changed", 1, &[])["item"].clone();
        mine["properties"]["title"] = "mine".into();
        let conn = core.conn().unwrap();
        let catalog = crate::catalog::load(&conn).unwrap();
        store::put_server_item(
            &conn,
            &serde_json::from_value(mine).unwrap(),
            Some(&[]),
            &catalog,
        )
        .unwrap();
        drop(conn);
        let print = held_print(core);
        receipt(core, print);
    });
    server.on("/items", refill_pages());
    server.on("/items/bulk-get", vec![pinned_row()]);
    server.on("/events", vec![head("60"), replay(vec![], "60")]);
    core
}

fn kept_for(core: &Core, id: &str) -> Vec<crate::QueuedWrite> {
    core.queue()
        .unwrap()
        .into_iter()
        .filter(|row| row.item_id.as_deref() == Some(id))
        .collect()
}

#[test]
fn an_aged_cursor_keeps_a_confirmed_edit_the_restored_server_lost_and_thinned() {
    let server = Scripted::start();
    let core = refill_after_aged_cursor(&server, |core, print| answered_seen(core, &print));
    server.on("/items/changed/versions", vec![history_of_changed(&[])]);

    hydrate(&core).unwrap();

    let kept = kept_for(&core, "changed");
    assert_eq!(kept.len(), 1, "{kept:?}");
    assert_eq!(kept[0].kind, crate::WriteKind::UpdateItem);
    assert_eq!(
        kept[0].blocked_reason(),
        Some(crate::BlockedReason::ServerRestored)
    );
    assert_eq!(server.seen("/items/changed/versions").len(), 1);
    assert_eq!(
        core.get("changed").unwrap().unwrap().properties["title"],
        "mine",
        "the copy shows the person's edit"
    );
}

#[test]
fn an_aged_cursor_takes_an_item_whose_history_holds_this_device_s_last_write() {
    let server = Scripted::start();
    let mut print = String::new();
    let core = refill_after_aged_cursor(&server, |core, held| {
        answered_seen(core, &held);
        print = held;
    });
    server.on(
        "/items/changed/versions",
        vec![history_of_changed(&[(1, "mine", &print)])],
    );

    hydrate(&core).unwrap();

    assert!(kept_for(&core, "changed").is_empty());
    assert_eq!(core.get("changed").unwrap().unwrap().version, 2);
    assert_eq!(server.seen("/items/changed/versions").len(), 1);
}

#[test]
fn an_aged_cursor_passes_over_an_item_whose_copy_holds_another_writer_s_version() {
    let server = Scripted::start();
    let core = refill_after_aged_cursor(&server, |core, _| {
        answered_seen(core, "1:another-writer-made-what-the-copy-holds-since");
    });
    server.on("/items/changed/versions", vec![history_of_changed(&[])]);

    hydrate(&core).unwrap();

    assert!(kept_for(&core, "changed").is_empty());
    assert_eq!(core.get("changed").unwrap().unwrap().version, 2);
    assert!(
        server.seen("/items/changed/versions").is_empty(),
        "nothing of the person's is held, so no history is read"
    );
}

#[test]
fn a_hydration_under_another_reach_keeps_only_what_the_log_since_the_expiry_does_not_show() {
    let other = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let anchor_event = scripted::item_payload("item.updated", "kept", "core.note", 1);
    let own_event = scripted::item_payload("item.updated", "gone", "core.note", 1);
    for shown in [true, false] {
        let server = Scripted::start();
        let core = copy(&server);
        put(&core, &[row("kept", 1, &[]), row("gone", 1, &[])]);
        receipt(&core, "gone", 1, false, false);
        {
            let conn = core.conn().unwrap();
            store::set_cursor(&conn, "40", None).unwrap();
            let payload: crate::wire::EventPayload = serde_json::from_str(&anchor_event).unwrap();
            let print = store::restored::event_print("item.updated", &payload);
            store::restored::set_anchor(&conn, "40", &print).unwrap();
            crate::reach::expire(&conn).unwrap();
        }
        server.on(
            "/types",
            vec![scripted::certified_under(
                scripted::types(&[("core.note", None)]),
                other,
            )],
        );
        server.on(
            "/edge-types",
            vec![scripted::certified_under(scripted::edge_types(&[]), other)],
        );
        server.on(
            "/keys/current",
            vec![scripted::certified_under(
                scripted::json(200, r#"{"type_permissions":{"core.note":"read"}}"#),
                other,
            )],
        );
        server.on(
            "/items/gone",
            vec![scripted::certified_under(
                scripted::refusal(404, "not_found"),
                other,
            )],
        );
        server.on(
            "/items",
            vec![page_under(vec![row("kept", 1, &[])], None, other)],
        );
        server.on("/items/bulk-get", vec![pinned_row_under(other)]);
        let mut log = vec![
            scripted::copy_marker_under("stream_cursor", "60", other),
            scripted::event("40", "item.updated", &anchor_event),
        ];
        if shown {
            log.push(scripted::event("50", "item.updated", &own_event));
        }
        log.push(scripted::copy_marker_under("stream_live", "60", other));
        server.on(
            "/events",
            vec![
                head_under("60", other),
                scripted::stream(log, Then::End),
                scripted::stream(
                    vec![
                        scripted::copy_marker_under("stream_cursor", "60", other),
                        scripted::copy_marker_under("stream_live", "60", other),
                    ],
                    Then::End,
                ),
            ],
        );
        hydrate(&core).unwrap();

        let asked = server.seen("/events");
        assert_eq!(
            asked.get(1).and_then(|seen| seen.last_event_id.as_deref()),
            Some("39"),
            "the log is read from the event before the anchor the expiry kept"
        );
        let kept: Vec<_> = core
            .queue()
            .unwrap()
            .into_iter()
            .map(|write| (write.blocked_reason(), write.item_id))
            .collect();
        if shown {
            assert!(
                server.seen("/items/gone").is_empty(),
                "a write the log showed was compared"
            );
            assert!(kept.is_empty(), "a write the log showed was kept");
        } else {
            assert_eq!(
                kept,
                [(
                    Some(crate::BlockedReason::ServerRestored),
                    Some("gone".to_string()),
                )]
            );
        }
    }
}
